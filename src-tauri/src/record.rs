// 녹음: 프로그램 하나의 소리(프로세스 루프백) / 스피커로 나오는 소리 전부(루프백) / 마이크
// 받는 즉시 WAV(24비트)로 디스크에 쓰므로 길게 녹음해도 메모리를 쓰지 않고, 중간에 꺼져도 파일이 남습니다.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use serde::Serialize;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

#[derive(Serialize)]
pub struct Dev {
    id: String,
    name: String,
    default: bool,
}
#[derive(Serialize)]
pub struct Devs {
    outputs: Vec<Dev>,
    inputs: Vec<Dev>,
}

fn dev_id(d: &cpal::Device) -> String {
    d.id().map(|i| i.to_string()).unwrap_or_default()
}
fn dev_name(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "?".into())
}

#[tauri::command]
pub async fn rec_devices() -> Result<Devs, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let h = cpal::default_host();
        let list = |it: Vec<cpal::Device>, def: Option<cpal::Device>| {
            let def = def.map(|d| dev_id(&d)).unwrap_or_default();
            it.iter().map(|d| Dev { id: dev_id(d), name: dev_name(d), default: dev_id(d) == def }).collect::<Vec<_>>()
        };
        Devs {
            outputs: list(h.output_devices().map(|d| d.collect()).unwrap_or_default(), h.default_output_device()),
            inputs: list(h.input_devices().map(|d| d.collect()).unwrap_or_default(), h.default_input_device()),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

// ---------- WAV 쓰기 ----------
struct Wav {
    w: BufWriter<File>,
    path: PathBuf,
    ch: u16,
    rate: u32,
    bytes: u64,
}
impl Wav {
    fn create(path: &Path, rate: u32, ch: u16) -> std::io::Result<Self> {
        let mut w = Wav { w: BufWriter::with_capacity(1 << 16, File::create(path)?), path: path.into(), ch, rate, bytes: 0 };
        w.header()?;
        Ok(w)
    }
    fn header(&mut self) -> std::io::Result<()> {
        let n = self.bytes.min(u32::MAX as u64 - 44) as u32;
        let ba = self.ch * 3;
        self.w.seek(SeekFrom::Start(0))?;
        self.w.write_all(b"RIFF")?;
        self.w.write_all(&(n + 36).to_le_bytes())?;
        self.w.write_all(b"WAVEfmt ")?;
        self.w.write_all(&16u32.to_le_bytes())?;
        self.w.write_all(&1u16.to_le_bytes())?;
        self.w.write_all(&self.ch.to_le_bytes())?;
        self.w.write_all(&self.rate.to_le_bytes())?;
        self.w.write_all(&(self.rate * ba as u32).to_le_bytes())?;
        self.w.write_all(&ba.to_le_bytes())?;
        self.w.write_all(&24u16.to_le_bytes())?;
        self.w.write_all(b"data")?;
        self.w.write_all(&n.to_le_bytes())?;
        self.w.seek(SeekFrom::End(0))?;
        Ok(())
    }
    fn add(&mut self, x: &[f32]) -> std::io::Result<()> {
        for v in x {
            let i = (v.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            self.w.write_all(&i.to_le_bytes()[..3])?;
        }
        self.bytes += x.len() as u64 * 3;
        Ok(())
    }
    fn full(&self) -> bool {
        self.bytes > 4_200_000_000 // WAV 크기 한계(4GB) 직전
    }
}

// ---------- 녹음 스트림 하나 ----------
struct Shared {
    paused: AtomicBool,
    level: AtomicU32, // 최근 최대 레벨 (f32 비트)
    frames: AtomicU64,
    error: Mutex<Option<String>>,
}
impl Shared {
    fn new() -> Arc<Self> {
        Arc::new(Shared {
            paused: AtomicBool::new(false),
            level: AtomicU32::new(0),
            frames: AtomicU64::new(0),
            error: Mutex::new(None),
        })
    }
    fn count(&self, frames: usize, peak: f32) {
        self.frames.fetch_add(frames as u64, Ordering::Relaxed);
        if peak > f32::from_bits(self.level.load(Ordering::Relaxed)) {
            self.level.store(peak.to_bits(), Ordering::Relaxed);
        }
    }
    fn fail(&self, e: String) {
        self.error.lock().unwrap().get_or_insert(e);
    }
}
struct Take {
    path: PathBuf,
    rate: u32,
    sh: Arc<Shared>,
    streams: Vec<cpal::Stream>,
    program: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>, // 프로그램 소리를 받는 스레드 (끄는 신호, 핸들)
    writer: std::thread::JoinHandle<Result<(), String>>,
}

fn make_input<T>(d: &cpal::Device, cfg: cpal::StreamConfig, tx: Sender<Vec<f32>>, sh: Arc<Shared>) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    let out = ch.min(2);
    let e = sh.clone();
    d.build_input_stream(
        cfg,
        move |data: &[T], _: &_| {
            if sh.paused.load(Ordering::Relaxed) {
                return;
            }
            let mut v = Vec::with_capacity(data.len() / ch * out);
            let mut pk = 0f32;
            for f in data.chunks_exact(ch) {
                for s in &f[..out] {
                    let x: f32 = cpal::Sample::from_sample(*s);
                    pk = pk.max(x.abs());
                    v.push(x);
                }
            }
            sh.count(v.len() / out, pk);
            let _ = tx.send(v);
        },
        move |err| {
            use cpal::ErrorKind::*;
            if !matches!(err.kind(), Xrun | RealtimeDenied | DeviceChanged) {
                *e.error.lock().unwrap() = Some(err.to_string());
            }
        },
        None,
    )
}

fn writer(path: PathBuf, rate: u32, ch: u16, rx: Receiver<Vec<f32>>, sh: Arc<Shared>) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut w = Wav::create(&path, rate, ch).map_err(e)?;
    let mut last = Instant::now();
    while let Ok(v) = rx.recv() {
        if w.full() {
            sh.fail("FULL".into());
            continue;
        }
        if let Err(x) = w.add(&v) {
            sh.fail(x.to_string());
        }
        if last.elapsed() > Duration::from_secs(2) {
            last = Instant::now();
            w.header().map_err(e)?; // 도중에 꺼져도 여기까지는 열 수 있게
        }
    }
    w.header().map_err(e)?;
    w.w.flush().map_err(e)?;
    if w.bytes == 0 {
        let _ = std::fs::remove_file(&w.path);
    }
    Ok(())
}

/// 스피커 소리 / 마이크. dev가 비었거나 없는 장치면 기본 장치
fn start_device(system: bool, dev: &str, path: PathBuf) -> Result<Take, String> {
    let h = cpal::default_host();
    let d = dev.parse().ok().and_then(|id| h.device_by_id(&id));
    let d = d.or_else(|| if system { h.default_output_device() } else { h.default_input_device() });
    let d = d.ok_or(if system { "NO_OUTPUT" } else { "NO_INPUT" })?;
    let es = |e: cpal::Error| format!("{}: {e}", dev_name(&d));
    let sc = if system { d.default_output_config() } else { d.default_input_config() }.map_err(es)?;
    let cfg = sc.config();
    let (rate, ch) = (cfg.sample_rate, cfg.channels.min(2));
    let sh = Shared::new();
    let mut streams = vec![];
    if system {
        // 아무 소리도 안 날 때는 루프백 데이터가 오지 않아 길이가 어긋남 → 무음을 같이 재생해 둠
        if let Ok(s) = d.build_output_stream_raw(cfg, sc.sample_format(), |b, _: &_| b.bytes_mut().fill(0), |_| {}, None) {
            let _ = s.play();
            streams.push(s);
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let s = match sc.sample_format() {
        SampleFormat::F32 => make_input::<f32>(&d, cfg, tx, sh.clone()),
        SampleFormat::I16 => make_input::<i16>(&d, cfg, tx, sh.clone()),
        SampleFormat::I32 => make_input::<i32>(&d, cfg, tx, sh.clone()),
        SampleFormat::I24 => make_input::<cpal::I24>(&d, cfg, tx, sh.clone()),
        SampleFormat::U8 => make_input::<u8>(&d, cfg, tx, sh.clone()),
        f => return Err(format!("sample format {f}")),
    }
    .map_err(es)?;
    let (p2, s2) = (path.clone(), sh.clone());
    let writer = std::thread::spawn(move || writer(p2, rate, ch, rx, s2));
    s.play().map_err(es)?;
    streams.push(s);
    Ok(Take { path, rate, sh, streams, program: None, writer })
}

// ---------- 프로그램 하나의 소리 ----------
const PROG_RATE: u32 = 48000;

fn start_program(pid: u32, path: PathBuf) -> Result<Take, String> {
    let sh = Shared::new();
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    let (ready, wait) = std::sync::mpsc::channel();
    let (s2, st) = (sh.clone(), stop.clone());
    let h = std::thread::spawn(move || {
        let r = unsafe { capture_program(pid, &tx, &s2, &st, &ready) };
        if let Err(e) = r {
            let _ = ready.send(Err(e.clone()));
            s2.fail(e);
        }
    });
    if let Err(e) = wait.recv().unwrap_or_else(|_| Err("capture".into())) {
        let _ = h.join();
        return Err(e);
    }
    let (p2, s2) = (path.clone(), sh.clone());
    let writer = std::thread::spawn(move || writer(p2, PROG_RATE, 2, rx, s2));
    Ok(Take { path, rate: PROG_RATE, sh, streams: vec![], program: Some((stop, h)), writer })
}

/// 대상 프로그램과 그 하위 프로세스가 내는 소리만 받음 (Windows 10 2004 이상)
unsafe fn capture_program(
    pid: u32,
    tx: &Sender<Vec<f32>>,
    sh: &Shared,
    stop: &AtomicBool,
    ready: &Sender<Result<(), String>>,
) -> Result<(), String> {
    use windows::core::{implement, Interface, Ref, HRESULT};
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::StructuredStorage::*;
    use windows::Win32::System::Com::{CoInitializeEx, BLOB, COINIT_MULTITHREADED};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::*;
    use windows::Win32::System::Variant::VT_BLOB;

    #[implement(IActivateAudioInterfaceCompletionHandler)]
    struct Done(Sender<windows::core::Result<IAudioClient>>);
    impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
        fn ActivateCompleted(&self, op: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
            let r = op.ok().and_then(|op| unsafe {
                let mut hr = HRESULT::default();
                let mut out = None;
                op.GetActivateResult(&mut hr, &mut out)?;
                hr.ok()?;
                out.ok_or_else(windows::core::Error::empty)?.cast()
            });
            let _ = self.0.send(r);
            Ok(())
        }
    }

    let es = |e: windows::core::Error| e.message();
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let proc = match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
        Ok(h) => Some(h),
        Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Err("NO_PROGRAM".into()), // 그런 pid가 없음
        Err(_) => None, // 권한이 높은 프로그램: 꺼졌는지는 알 수 없지만 녹음은 해 봄
    };
    if let Some(h) = proc.filter(|h| WaitForSingleObject(*h, 0) == WAIT_OBJECT_0) {
        let _ = CloseHandle(h);
        return Err("NO_PROGRAM".into());
    }
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // params를 가리키기만 하므로 PROPVARIANT가 해제하지 않게 ManuallyDrop으로 감쌈
    let mut pv = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    {
        let v = &mut *pv.Anonymous.Anonymous;
        v.vt = VT_BLOB;
        v.Anonymous.blob = BLOB { cbSize: std::mem::size_of_val(&params) as u32, pBlobData: &params as *const _ as *mut u8 };
    }
    let (dtx, drx) = std::sync::mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Done(dtx).into();
    let _op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*pv), &handler)
        .map_err(|_| "UNSUPPORTED".to_string())?;
    let client = drx.recv_timeout(Duration::from_secs(5)).map_err(|_| "UNSUPPORTED".to_string())?.map_err(es)?;
    let fmt = WAVEFORMATEX {
        wFormatTag: 3, // IEEE float
        nChannels: 2,
        nSamplesPerSec: PROG_RATE,
        nAvgBytesPerSec: PROG_RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    client
        .Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 2_000_000, 0, &fmt, None)
        .map_err(es)?;
    let ev = CreateEventW(None, false, false, None).map_err(es)?;
    client.SetEventHandle(ev).map_err(es)?;
    let cap: IAudioCaptureClient = client.GetService().map_err(es)?;
    client.Start().map_err(es)?;
    let _ = ready.send(Ok(()));

    // 소리가 없는 동안에는 데이터가 오지 않을 수 있어, 시각(100ns)을 보고 빈 만큼 무음을 채움
    let mut freq = 0;
    let _ = QueryPerformanceFrequency(&mut freq);
    let now = || {
        let mut c = 0;
        let _ = QueryPerformanceCounter(&mut c);
        (c as f64 * 1e7 / freq as f64) as i64
    };
    let frames_of = |t: i64| (t as f64 / 1e7 * PROG_RATE as f64) as usize;
    let mut end = now(); // 여기까지 기록했음
    let silence = |n: usize| {
        sh.count(n, 0.0);
        let _ = tx.send(vec![0.0; n * 2]);
    };
    let mut check = Instant::now();
    let mut res = Ok(());
    while !stop.load(Ordering::Relaxed) {
        WaitForSingleObject(ev, 50);
        let paused = sh.paused.load(Ordering::Relaxed);
        loop {
            match cap.GetNextPacketSize() {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    res = Err(es(e));
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let (mut p, mut n, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
            if cap.GetBuffer(&mut p, &mut n, &mut flags, None, Some(&mut qpc)).is_err() {
                break;
            }
            if !paused {
                let t = now();
                let len = (n as f64 * 1e7 / PROG_RATE as f64) as i64;
                let at = if (qpc as i64 - t).abs() < 20_000_000 { qpc as i64 } else { t - len };
                if at - end > 300_000 {
                    silence(frames_of(at - end));
                }
                let mut v = vec![0f32; n as usize * 2];
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && !p.is_null() {
                    std::ptr::copy_nonoverlapping(p as *const f32, v.as_mut_ptr(), v.len());
                }
                sh.count(n as usize, v.iter().fold(0f32, |m, x| m.max(x.abs())));
                let _ = tx.send(v);
                end = at.max(end) + len;
            }
            let _ = cap.ReleaseBuffer(n);
        }
        let t = now();
        if paused {
            end = t;
        } else if t - end > 2_000_000 {
            let n = frames_of(t - end - 1_000_000);
            silence(n);
            end = t - 1_000_000;
        }
        if check.elapsed() > Duration::from_millis(500) {
            check = Instant::now();
            if proc.is_some_and(|h| WaitForSingleObject(h, 0) == WAIT_OBJECT_0) {
                sh.fail("PROGRAM_EXIT".into()); // 받은 데까지는 그대로 저장됨
                break;
            }
        }
    }
    let _ = client.Stop();
    let _ = CloseHandle(ev);
    if let Some(h) = proc {
        let _ = CloseHandle(h);
    }
    res
}

// ---------- 명령 ----------
struct Running {
    take: Take,
    alive: Arc<AtomicBool>,
}
#[derive(Default)]
pub struct Rec(Mutex<Option<Running>>);

#[derive(Serialize, Clone)]
struct Level {
    level: f32,
    time: f64,
    error: Option<String>,
}

/// source: program(target = pid) | speaker | mic (target = 장치 id, 비우면 기본 장치)
#[tauri::command]
pub async fn rec_start(app: AppHandle, rec: State<'_, Rec>, source: String, target: String, path: String) -> Result<(), String> {
    if rec.0.lock().unwrap().is_some() {
        return Err("busy".into());
    }
    let take = tauri::async_runtime::spawn_blocking(move || -> Result<Take, String> {
        let p = PathBuf::from(path);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        match source.as_str() {
            "program" => start_program(target.parse().map_err(|_| "NO_PROGRAM")?, p),
            s => start_device(s == "speaker", &target, p),
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    let alive = Arc::new(AtomicBool::new(true));
    let (al, sh, rate) = (alive.clone(), take.sh.clone(), take.rate as f64);
    std::thread::spawn(move || {
        while al.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            let _ = app.emit(
                "rec-level",
                Level {
                    level: f32::from_bits(sh.level.swap(0, Ordering::Relaxed)),
                    time: sh.frames.load(Ordering::Relaxed) as f64 / rate,
                    error: sh.error.lock().unwrap().clone(),
                },
            );
        }
    });
    *rec.0.lock().unwrap() = Some(Running { take, alive });
    Ok(())
}

#[tauri::command]
pub fn rec_pause(rec: State<'_, Rec>, paused: bool) {
    if let Some(r) = rec.0.lock().unwrap().as_ref() {
        r.take.sh.paused.store(paused, Ordering::SeqCst);
    }
}

#[derive(Serialize)]
pub struct TakeOut {
    path: String,
    seconds: f64,
}

/// 녹음 끝내기 → 저장된 파일. 아무 소리도 받지 못했으면 null
#[tauri::command]
pub async fn rec_stop(rec: State<'_, Rec>) -> Result<Option<TakeOut>, String> {
    let Some(r) = rec.0.lock().unwrap().take() else { return Ok(None) };
    r.alive.store(false, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        let t = r.take;
        t.sh.paused.store(true, Ordering::SeqCst);
        if let Some((stop, h)) = t.program {
            stop.store(true, Ordering::SeqCst);
            let _ = h.join();
        }
        drop(t.streams);
        t.writer.join().map_err(|_| "writer".to_string())??;
        let secs = t.sh.frames.load(Ordering::SeqCst) as f64 / t.rate as f64;
        Ok((secs > 0.0).then(|| TakeOut { path: t.path.to_string_lossy().into(), seconds: secs }))
    })
    .await
    .map_err(|e| e.to_string())?
}
