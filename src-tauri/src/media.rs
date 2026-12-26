// 파일 ↔ PCM: ffmpeg로 읽으면서 파형(피크)까지 한 번에 만들고, 렌더링 결과를 ffmpeg로 저장
use crate::render::{self, Spec};
use crate::{ffmpeg_path, ffmpeg_std};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, State};

pub const PEAK: usize = 256; // 파형 한 칸의 샘플 수

/// 취소할 수 있는 작업 (읽기, 내보내기)
#[derive(Default)]
pub struct Jobs(Mutex<HashMap<u32, Arc<AtomicBool>>>);
impl Jobs {
    fn add(&self, id: u32) -> Arc<AtomicBool> {
        let f = Arc::new(AtomicBool::new(false));
        self.0.lock().unwrap().insert(id, f.clone());
        f
    }
    fn done(&self, id: u32) {
        self.0.lock().unwrap().remove(&id);
    }
}

#[tauri::command]
pub fn job_cancel(jobs: State<'_, Jobs>, id: u32) {
    if let Some(f) = jobs.0.lock().unwrap().get(&id) {
        f.store(true, Ordering::SeqCst);
    }
}

#[derive(Serialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct Track {
    codec: String,
    lang: String,
    desc: String,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Decoded {
    rate: u32,
    ch: u32,
    frames: u64,
    codec: String,
    container: String,
    bitrate: u32,
    desc: String,
    tracks: Vec<Track>,
}

/// ffmpeg가 표준 오류에 찍는 파일 정보에서 형식·코덱·트랙 읽기
fn parse_info(log: &str, d: &mut Decoded, track: usize) {
    for line in log.lines() {
        let l = line.trim();
        if l.starts_with("Output #") {
            break;
        }
        if let Some(r) = l.strip_prefix("Input #0, ") {
            d.container = r.split(", from").next().unwrap_or("").to_string();
        } else if let Some(i) = l.find("bitrate: ") {
            if l.starts_with("Duration") {
                d.bitrate = l[i + 9..].split(' ').next().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        } else if l.starts_with("Stream #0:") {
            if let Some(i) = l.find("Audio: ") {
                let desc = &l[i + 7..];
                let codec = desc.split([' ', ',']).next().unwrap_or("").to_string();
                let lang = l[..i].split('(').nth(1).and_then(|x| x.split(')').next()).filter(|x| *x != "und").unwrap_or("").to_string();
                d.tracks.push(Track { codec, lang, desc: desc.trim_end_matches(" (default)").to_string() });
            }
        }
    }
    if let Some(t) = d.tracks.get(track) {
        d.codec = t.codec.clone();
        d.desc = t.desc.clone();
    }
}

fn tail_lines(s: &str) -> String {
    let v: Vec<&str> = s.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    v[v.len().saturating_sub(3)..].join("\n")
}

fn read_wav_header(r: &mut impl Read) -> Result<(u32, u32), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut h = [0u8; 12];
    r.read_exact(&mut h).map_err(e)?;
    let (mut ch, mut rate) = (0, 0);
    loop {
        let mut c = [0u8; 8];
        r.read_exact(&mut c).map_err(e)?;
        if &c[0..4] == b"data" {
            return Ok((rate, ch));
        }
        let n = u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize;
        if n > 1 << 20 {
            return Err("bad wav".into());
        }
        let mut b = vec![0u8; n + (n & 1)];
        r.read_exact(&mut b).map_err(e)?;
        if &c[0..4] == b"fmt " && n >= 16 {
            ch = u16::from_le_bytes([b[2], b[3]]) as u32;
            rate = u32::from_le_bytes(b[4..8].try_into().unwrap());
        }
    }
}

fn decode(
    app: &AppHandle,
    path: &str,
    track: usize,
    rate: Option<u32>,
    out: &Path,
    cancel: &AtomicBool,
    progress: &Channel<f64>,
) -> Result<Vec<u8>, String> {
    let mut cmd = ffmpeg_std(app);
    cmd.args(["-hide_banner", "-nostdin", "-i", path, "-map", &format!("0:a:{track}"), "-vn", "-sn", "-dn"]);
    cmd.args(["-map_metadata", "-1", "-af", "aformat=sample_fmts=flt:channel_layouts=stereo|mono", "-c:a", "pcm_f32le"]);
    if let Some(r) = rate {
        cmd.args(["-ar", &r.to_string()]);
    }
    cmd.args(["-f", "wav", "-bitexact", "pipe:1"]);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", ffmpeg_path(app).display()))?;
    crate::attach_job_std(&child);
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let dur = Arc::new(Mutex::new(0f64));
    let dur2 = dur.clone();
    let log = std::thread::spawn(move || {
        let mut s = String::new();
        let mut b = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut b) {
            if n == 0 {
                break;
            }
            if s.len() < 200_000 {
                s.push_str(&String::from_utf8_lossy(&b[..n]));
            }
            let mut d = dur2.lock().unwrap();
            if *d == 0.0 {
                if let Some(i) = s.find("Duration: ") {
                    if let Some(t) = s[i + 10..].split(',').next() {
                        let p: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
                        if p.len() == 3 {
                            *d = p[0] * 3600.0 + p[1] * 60.0 + p[2];
                        }
                    }
                }
            }
        }
        s
    });
    let fail = |child: &mut std::process::Child, msg: String| {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(out);
        msg
    };

    let (rate, ch) = match read_wav_header(&mut stdout) {
        Ok(v) if v.0 > 0 && v.1 > 0 => v,
        _ => {
            let _ = child.wait();
            let l = log.join().unwrap_or_default();
            let mut d = Decoded::default();
            parse_info(&l, &mut d, track);
            return Err(if l.contains("Input #0") && d.tracks.is_empty() { "NO_AUDIO".into() } else { tail_lines(&l) });
        }
    };
    let file = std::fs::File::create(out).map_err(|e| fail(&mut child, e.to_string()))?;
    let mut w = BufWriter::with_capacity(1 << 20, file);
    let nch = ch as usize;
    let mut buf = vec![0u8; 1 << 18];
    let mut have = 0;
    let mut frames = 0u64;
    let mut peaks: Vec<i16> = Vec::new();
    let mut mm = vec![(f32::MAX, f32::MIN); nch];
    let mut cnt = 0;
    let mut last = 0u64;
    let q = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
    let mut flush = |mm: &mut Vec<(f32, f32)>| {
        for m in mm.iter_mut() {
            peaks.push(q(m.0));
            peaks.push(q(m.1));
            *m = (f32::MAX, f32::MIN);
        }
    };
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(fail(&mut child, "CANCELED".into()));
        }
        let n = match stdout.read(&mut buf[have..]) {
            Ok(n) => n,
            Err(e) => return Err(fail(&mut child, e.to_string())),
        };
        if n == 0 {
            break;
        }
        have += n;
        let use_n = have - have % (4 * nch);
        for f in buf[..use_n].chunks_exact(4 * nch) {
            for (c, m) in mm.iter_mut().enumerate() {
                let v = f32::from_le_bytes([f[c * 4], f[c * 4 + 1], f[c * 4 + 2], f[c * 4 + 3]]);
                m.0 = m.0.min(v);
                m.1 = m.1.max(v);
            }
            cnt += 1;
            if cnt == PEAK {
                flush(&mut mm);
                cnt = 0;
            }
        }
        if let Err(e) = w.write_all(&buf[..use_n]) {
            return Err(fail(&mut child, e.to_string()));
        }
        buf.copy_within(use_n..have, 0);
        have -= use_n;
        frames += (use_n / (4 * nch)) as u64;
        if frames - last > rate as u64 * 20 {
            last = frames;
            let d = *dur.lock().unwrap();
            if d > 0.0 {
                let _ = progress.send((frames as f64 / rate as f64 / d).min(1.0));
            }
        }
    }
    if cnt > 0 {
        flush(&mut mm);
    }
    w.flush().map_err(|e| fail(&mut child, e.to_string()))?;
    let _ = child.wait();
    let l = log.join().unwrap_or_default();
    if frames == 0 {
        let _ = std::fs::remove_file(out);
        return Err(tail_lines(&l));
    }
    let mut d = Decoded { rate, ch, frames, ..Default::default() };
    parse_info(&l, &mut d, track);
    let js = serde_json::to_vec(&d).map_err(|e| e.to_string())?;
    // [JSON 길이 u32][JSON][0~1바이트 맞춤][피크 i16…]
    let mut res = Vec::with_capacity(8 + js.len() + peaks.len() * 2);
    res.extend((js.len() as u32).to_le_bytes());
    res.extend(&js);
    if res.len() % 2 == 1 {
        res.push(b' ');
    }
    for p in peaks {
        res.extend(p.to_le_bytes());
    }
    Ok(res)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn audio_decode(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    id: u32,
    path: String,
    track: usize,
    rate: Option<u32>,
    out: String,
    on_progress: Channel<f64>,
) -> Result<Response, String> {
    let cancel = jobs.add(id);
    let r = tauri::async_runtime::spawn_blocking(move || {
        decode(&app, &path, track, rate, Path::new(&out), &cancel, &on_progress)
    })
    .await
    .map_err(|e| e.to_string());
    jobs.done(id);
    r?.map(Response::new)
}

#[tauri::command(async)]
pub fn pcm_read(path: String, ch: usize, start: u64, frames: usize) -> Result<Response, String> {
    render::read_raw(&path, ch.clamp(1, 2), start, frames.min(4_000_000)).map(Response::new)
}

/// 효과까지 적용한 피크/라우드니스 (화면 표시용)
#[tauri::command]
pub async fn audio_measure(clip: render::ClipSpec) -> Result<(f64, f64), String> {
    tauri::async_runtime::spawn_blocking(move || render::measure(&clip)).await.map_err(|e| e.to_string())?
}

/// 점점 빠르게/느리게: 결과를 WAV(32비트 실수)로 만듦 → 길이(샘플)
#[tauri::command]
pub async fn audio_slide(clip: render::ClipSpec, speed: (f64, f64), semi: (f64, f64), out: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ok = |a: f64, lo: f64, hi: f64| if a.is_finite() { a.clamp(lo, hi) } else { 1.0 };
        let speed = (ok(speed.0, 0.1, 8.0), ok(speed.1, 0.1, 8.0));
        let v = render::slide(&clip, speed, (ok(semi.0, -36.0, 36.0), ok(semi.1, -36.0, 36.0)))?;
        write_wav(Path::new(&out), clip.rate, &v).map_err(|e| e.to_string())?;
        Ok(v.len())
    })
    .await
    .map_err(|e| e.to_string())?
}
fn write_wav(p: &Path, rate: u32, v: &[[f32; 2]]) -> std::io::Result<()> {
    let n = (v.len() * 8) as u32;
    let mut w = BufWriter::new(std::fs::File::create(p)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(n + 36).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&3u16.to_le_bytes())?;
    w.write_all(&2u16.to_le_bytes())?;
    w.write_all(&rate.to_le_bytes())?;
    w.write_all(&(rate * 8).to_le_bytes())?;
    w.write_all(&8u16.to_le_bytes())?;
    w.write_all(&32u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&n.to_le_bytes())?;
    for f in v {
        w.write_all(&f[0].to_le_bytes())?;
        w.write_all(&f[1].to_le_bytes())?;
    }
    w.flush()
}

// ---------- 내보내기 ----------
fn export(app: &AppHandle, spec: &Spec, args: &[String], out: &Path, cancel: &AtomicBool, ch: &Channel<f64>) -> Result<(), String> {
    let mut r = render::open(spec, 0, render::spec_gain(spec)?, false)?;
    let total = r.total().max(1) as f64;
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // 끝까지 성공했을 때만 진짜 이름으로 바꿈 (도중에 실패해도 기존 파일이 망가지지 않게)
    let mut name = out.file_name().ok_or("bad path")?.to_os_string();
    name.push(".audly-part");
    let tmp: PathBuf = out.with_file_name(name);
    let mut child = ffmpeg_std(app)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "f32le"])
        .args(["-ar", &render::spec_rate(spec).to_string(), "-ac", "2", "-i", "pipe:0"])
        .args(args)
        .arg(&tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    crate::attach_job_std(&child);
    let mut err = child.stderr.take().unwrap();
    let log = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        String::from_utf8_lossy(&v).into_owned()
    });
    let mut stdin = child.stdin.take().unwrap();
    let mut b = vec![[0f32; 2]; 16384];
    let mut done = 0f64;
    let mut last = 0f64;
    let mut fail: Option<String> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            fail = Some("CANCELED".into());
            break;
        }
        let n = match r.pull(&mut b) {
            Ok(n) => n,
            Err(e) => {
                fail = Some(e);
                break;
            }
        };
        if n == 0 {
            break;
        }
        let bytes = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, n * 8) };
        if stdin.write_all(bytes).is_err() {
            break; // ffmpeg가 먼저 끝남 → 아래에서 오류 내용 확인
        }
        done += n as f64;
        if done / total - last > 0.01 {
            last = done / total;
            let _ = ch.send(last);
        }
    }
    if fail.is_some() {
        let _ = child.kill();
    }
    drop(stdin);
    let st = child.wait().map_err(|e| e.to_string())?;
    let log = log.join().unwrap_or_default();
    if fail.is_none() && !st.success() {
        fail = Some(tail_lines(&log));
    }
    if fail.is_none() {
        if let Err(e) = std::fs::rename(&tmp, out) {
            fail = Some(e.to_string());
        }
    }
    if let Some(e) = fail {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[tauri::command]
pub async fn audio_export(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    id: u32,
    spec: Spec,
    args: Vec<String>,
    out: String,
    on_progress: Channel<f64>,
) -> Result<(), String> {
    let cancel = jobs.add(id);
    let r = tauri::async_runtime::spawn_blocking(move || export(&app, &spec, &args, Path::new(&out), &cancel, &on_progress))
        .await
        .map_err(|e| e.to_string());
    jobs.done(id);
    r?
}

// ---------- 미리듣기 ----------
struct Session {
    r: Box<dyn render::Render>,
    spec: Spec,
    repeat: bool,
}
#[derive(Default)]
pub struct Previews(Mutex<HashMap<u32, Arc<Mutex<Session>>>>);


/// 미리듣기 시작 → 전체 길이(샘플). repeat면 끝나고 처음부터 계속
#[tauri::command]
pub async fn preview_open(pv: State<'_, Previews>, id: u32, spec: Spec, start: i64, repeat: bool) -> Result<i64, String> {
    let s = tauri::async_runtime::spawn_blocking(move || -> Result<Session, String> {
        let r = render::open(&spec, start, render::spec_gain(&spec)?, repeat)?;
        Ok(Session { r, spec, repeat })
    })
    .await
    .map_err(|e| e.to_string())??;
    let total = s.r.total();
    pv.0.lock().unwrap().insert(id, Arc::new(Mutex::new(s)));
    Ok(total)
}

/// 다음 소리 조각: [이 조각이 시작하는 위치(샘플) f64][f32 스테레오…]. 끝나면 소리 없이 위치만
#[tauri::command(async)]
pub fn preview_pull(pv: State<'_, Previews>, id: u32, frames: usize) -> Result<Response, String> {
    let Some(s) = pv.0.lock().unwrap().get(&id).cloned() else { return Ok(Response::new(vec![0; 8])) };
    let mut s = s.lock().unwrap();
    let mut b = vec![[0f32; 2]; frames.min(1 << 18)];
    let mut at = s.r.pos();
    let mut n = s.r.pull(&mut b)?;
    while s.repeat && n < b.len() {
        if !render::is_loop(&s.spec) {
            if n > 0 {
                break; // 한 조각 안에 끝과 처음이 섞이지 않게 (위치를 정확히 알 수 있도록)
            }
            at = 0;
            let g = render::spec_gain(&s.spec)?;
            s.r = render::open(&s.spec, 0, g, true)?;
        }
        let m = s.r.pull(&mut b[n..])?;
        if m == 0 {
            break;
        }
        n += m;
    }
    let bytes = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, n * 8) };
    let mut out = Vec::with_capacity(8 + bytes.len());
    out.extend((at as f64).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(Response::new(out))
}

/// 재생하면서 설정 바꾸기. 새 전체 길이, 이어서 재생할 수 없으면 null
#[tauri::command]
pub async fn preview_update(pv: State<'_, Previews>, id: u32, spec: Spec) -> Result<Option<i64>, String> {
    let Some(s) = pv.0.lock().unwrap().get(&id).cloned() else { return Ok(None) };
    tauri::async_runtime::spawn_blocking(move || {
        let g = render::spec_gain(&spec)?; // 오래 걸릴 수 있어 재생을 막지 않게 잠그기 전에 계산
        let mut s = s.lock().unwrap();
        if !s.r.update(&spec, g) {
            return Ok(None);
        }
        s.spec = spec;
        Ok(Some(s.r.total()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn preview_close(pv: State<'_, Previews>, id: u32) {
    pv.0.lock().unwrap().remove(&id);
}
