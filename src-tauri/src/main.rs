// Audly 네이티브 호스트 (Tauri)
// 화면과 설정·번역 등은 src/*.js에 있고, 여기서는 운영체제 기능과 소리 엔진을 제공합니다.
//   dsp.rs 효과 · render.rs 편집 결과 만들기 · media.rs 읽기/미리듣기/내보내기 · record.rs 녹음 · programs.rs 녹음할 프로그램 목록
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dsp;
mod media;
mod programs;
mod record;
mod render;

use serde::Serialize;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::Notify;

const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "flac", "ogg", "oga", "opus", "m4a", "aac", "wma", "aif", "aiff", "ac3", "amr", "caf", "ape", "wv", "mka", "mp2",
];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "flv", "ts", "mts", "m2ts", "3gp", "mpg", "mpeg",
];
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn is_media(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    AUDIO_EXTS.contains(&ext.as_str()) || VIDEO_EXTS.contains(&ext.as_str())
}

// ---------- 실행 인자에서 파일 찾기 ----------
fn files_from_argv(argv: &[String], cwd: &str) -> Vec<String> {
    argv.iter()
        .skip(1)
        .filter(|a| !a.is_empty() && !a.starts_with('-'))
        .map(|a| Path::new(cwd).join(a))
        .filter(|p| is_media(p) && p.is_file())
        .map(|p| strip_unc(&std::fs::canonicalize(&p).unwrap_or(p)))
        .collect()
}

/// 끌어다 놓은 폴더는 그 안의 오디오/비디오 파일로 풀기
#[tauri::command(async)]
fn expand_paths(paths: Vec<String>) -> Vec<String> {
    let mut out = vec![];
    for p in paths {
        if Path::new(&p).is_dir() {
            let mut v: Vec<String> = std::fs::read_dir(&p)
                .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|x| x.is_file() && is_media(x)))
                .map(|it| it.map(|x| x.to_string_lossy().to_string()).collect())
                .unwrap_or_default();
            v.sort_by_key(|s| s.to_lowercase());
            out.extend(v);
        } else {
            out.push(p);
        }
    }
    out
}
/// canonicalize가 붙이는 \\?\ 접두사 제거
fn strip_unc(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

fn user_data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Audly")
}

// ---------- 자식 프로세스: Audly가 꺼지면 함께 종료되도록 Job 객체에 묶음 ----------
static JOB: AtomicUsize = AtomicUsize::new(0);

fn init_job() {
    use windows_sys::Win32::System::JobObjects::*;
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        JOB.store(job as usize, Ordering::SeqCst);
    }
}

fn attach_job(child: &tokio::process::Child) {
    let job = JOB.load(Ordering::SeqCst);
    if job == 0 {
        return;
    }
    if let Some(h) = child.raw_handle() {
        unsafe {
            windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job as _, h as _);
        }
    }
}

/// 소리 엔진용 ffmpeg 프로세스 (창 없이)
pub fn ffmpeg_path(app: &AppHandle) -> PathBuf {
    resolve_exe(app, "ffmpeg")
}
pub fn ffmpeg_std(app: &AppHandle) -> std::process::Command {
    let mut c = std::process::Command::new(ffmpeg_path(app));
    c.creation_flags(CREATE_NO_WINDOW);
    c
}
pub fn attach_job_std(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    let job = JOB.load(Ordering::SeqCst);
    if job != 0 {
        unsafe {
            windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
}

#[derive(Default)]
struct Procs(Mutex<HashMap<u32, Arc<Notify>>>);

#[derive(Default)]
struct Pending(Mutex<Vec<String>>);

#[derive(Serialize)]
struct RunOut {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    killed: bool,
}

fn resolve_exe(app: &AppHandle, exe: &str) -> PathBuf {
    match exe {
        "ffmpeg" => app
            .path()
            .resource_dir()
            .map(|d| d.join("bin").join(format!("{exe}.exe")))
            .unwrap_or_else(|_| PathBuf::from(exe)),
        _ => PathBuf::from(exe),
    }
}

/// 프로세스 실행. stream=true면 표준 출력을 줄 단위로 on_line에 보냄(진행률), 아니면 모아서 반환.
#[tauri::command]
async fn proc_run(
    app: AppHandle,
    procs: State<'_, Procs>,
    id: u32,
    exe: String,
    args: Vec<String>,
    stream: bool,
    timeout_ms: Option<u64>,
    on_line: Channel<String>,
) -> Result<RunOut, String> {
    let path = resolve_exe(&app, &exe);
    let mut cmd = tokio::process::Command::new(&path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("{}: {}", path.display(), e))?;
    attach_job(&child);
    let notify = Arc::new(Notify::new());
    procs.0.lock().unwrap().insert(id, notify.clone());

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out_task = tokio::spawn(async move {
        let mut r = BufReader::new(stdout);
        if stream {
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                        let _ = on_line.send(line);
                    }
                }
            }
            String::new()
        } else {
            let mut v = Vec::new();
            let _ = r.read_to_end(&mut v).await;
            String::from_utf8_lossy(&v).into_owned()
        }
    });
    let err_task = tokio::spawn(async move {
        let mut r = stderr;
        let mut keep: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    keep.extend_from_slice(&chunk[..n]);
                    if keep.len() > 12000 {
                        keep.drain(..keep.len() - 6000);
                    }
                }
            }
        }
        if keep.len() > 6000 {
            keep.drain(..keep.len() - 6000);
        }
        String::from_utf8_lossy(&keep).into_owned()
    });

    let timeout = async {
        match timeout_ms {
            Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            None => std::future::pending::<()>().await,
        }
    };
    let (status, killed) = tokio::select! {
        s = child.wait() => (s.ok(), false),
        _ = notify.notified() => { let _ = child.kill().await; (None, true) }
        _ = timeout => { let _ = child.kill().await; (None, true) }
    };
    procs.0.lock().unwrap().remove(&id);
    let stdout = out_task.await.unwrap_or_default();
    let stderr = err_task.await.unwrap_or_default();
    Ok(RunOut { code: status.and_then(|s| s.code()), stdout, stderr, killed })
}

#[tauri::command]
fn proc_kill(procs: State<'_, Procs>, id: u32) {
    if let Some(n) = procs.0.lock().unwrap().get(&id) {
        n.notify_one();
    }
}

// ---------- 파일 ----------
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatOut {
    size: u64,
    is_file: bool,
    is_dir: bool,
    mtime_ms: f64,
}

#[tauri::command]
fn fs_stat(path: String) -> Option<StatOut> {
    let m = std::fs::metadata(&path).ok()?;
    let mtime_ms = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    Some(StatOut { size: m.len(), is_file: m.is_file(), is_dir: m.is_dir(), mtime_ms })
}

#[tauri::command]
fn fs_read_text(path: String) -> Result<String, String> {
    let s = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    Ok(s.strip_prefix('\u{feff}').map(|x| x.to_string()).unwrap_or(s))
}

#[tauri::command]
fn fs_read_bytes(path: String) -> Result<tauri::ipc::Response, String> {
    std::fs::read(&path).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

/// utf16=true면 UTF-16LE로 저장 (.reg 파일용)
#[tauri::command]
fn fs_write_text(path: String, text: String, utf16: Option<bool>) -> Result<(), String> {
    if let Some(dir) = Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let bytes: Vec<u8> = if utf16.unwrap_or(false) {
        text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    } else {
        text.into_bytes()
    };
    std::fs::write(&path, bytes).map_err(|e| e.to_string())
}

#[tauri::command]
fn fs_mkdir(path: String) -> Result<(), String> {
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())
}

#[tauri::command]
fn fs_rm(path: String) {
    let p = Path::new(&path);
    if p.is_dir() {
        let _ = std::fs::remove_dir_all(p);
    } else {
        let _ = std::fs::remove_file(p);
    }
}

#[tauri::command]
fn fs_readdir(path: String) -> Vec<String> {
    std::fs::read_dir(&path)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default()
}

static TMP_SEQ: AtomicU32 = AtomicU32::new(0);

#[tauri::command]
fn fs_mkdtemp(prefix: String) -> Result<String, String> {
    let base = std::env::temp_dir();
    for _ in 0..100 {
        let n = TMP_SEQ.fetch_add(1, Ordering::SeqCst);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let p = base.join(format!("{prefix}{:x}{:x}{n}", std::process::id(), t));
        if std::fs::create_dir(&p).is_ok() {
            return Ok(p.to_string_lossy().to_string());
        }
    }
    Err("mkdtemp failed".into())
}

// ---------- 환경 정보 ----------
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnvOut {
    pid: u32,
    tmpdir: String,
    user_data: String,
    app_data: String,
    music: String,
    cores: usize,
    exe_path: String,
    exe_dir: String,
    resource_dir: String,
    packaged: bool,
    os_build: u32,
    locale: String,
    version: String,
    webview: String,
    /// 설치 프로그램이 부르는 작업 (창 없이 실행 후 종료): register-shell | unregister-shell
    task: Option<String>,
}

fn task_from_argv() -> Option<String> {
    std::env::args().find_map(|a| match a.as_str() {
        "--register-shell" => Some("register-shell".to_string()),
        "--unregister-shell" => Some("unregister-shell".to_string()),
        _ => None,
    })
}

#[tauri::command]
fn app_exit(app: AppHandle) {
    app.exit(0);
}

fn os_build() -> u32 {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

#[tauri::command]
fn app_env(app: AppHandle) -> EnvOut {
    let exe = std::env::current_exe().unwrap_or_default();
    let exe_dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let tmp = std::env::temp_dir();
    EnvOut {
        pid: std::process::id(),
        tmpdir: tmp.to_string_lossy().trim_end_matches('\\').to_string(),
        user_data: user_data_dir().to_string_lossy().to_string(),
        app_data: std::env::var("APPDATA").unwrap_or_default(),
        music: app.path().audio_dir().unwrap_or_else(|_| user_data_dir()).to_string_lossy().to_string(),
        cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        exe_path: exe.to_string_lossy().to_string(),
        exe_dir: exe_dir.to_string_lossy().to_string(),
        resource_dir: app
            .path()
            .resource_dir()
            .map(|p| strip_unc(&p))
            .unwrap_or_else(|_| exe_dir.to_string_lossy().to_string()),
        packaged: !cfg!(debug_assertions),
        os_build: os_build(),
        locale: sys_locale::get_locale().unwrap_or_else(|| "en".into()),
        version: app.package_info().version.to_string(),
        webview: tauri::webview_version().unwrap_or_else(|_| "?".into()),
        task: task_from_argv(),
    }
}

/// 탐색기 등에서 열어 달라고 한 파일들 (실행 인자, 두 번째 실행)
#[tauri::command]
fn take_files(pending: State<'_, Pending>) -> Vec<String> {
    std::mem::take(&mut *pending.0.lock().unwrap())
}

// ---------- 대화상자 / 셸 ----------
#[derive(serde::Deserialize)]
struct Filter {
    name: String,
    extensions: Vec<String>,
}

fn with_filters<R: tauri::Runtime>(
    mut b: tauri_plugin_dialog::FileDialogBuilder<R>,
    filters: &[Filter],
) -> tauri_plugin_dialog::FileDialogBuilder<R> {
    for f in filters {
        let exts: Vec<&str> = f.extensions.iter().map(|s| s.as_str()).collect();
        b = b.add_filter(&f.name, &exts);
    }
    b
}

fn dialog_parent(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window("main")
}

#[tauri::command]
async fn dlg_open(app: AppHandle, title: String, filters: Vec<Filter>) -> Vec<String> {
    let mut b = with_filters(app.dialog().file().set_title(title), &filters);
    if let Some(w) = dialog_parent(&app) {
        b = b.set_parent(&w);
    }
    b.blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

#[tauri::command]
async fn dlg_folder(app: AppHandle, title: String, dir: Option<String>) -> Option<String> {
    let mut b = app.dialog().file().set_title(title);
    if let Some(d) = dir {
        b = b.set_directory(d);
    }
    if let Some(w) = dialog_parent(&app) {
        b = b.set_parent(&w);
    }
    b.blocking_pick_folder().and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().to_string())
}

/// Windows의 '다른 이름으로 저장' 창. 같은 이름이 있으면 덮어쓸지도 이 창이 물어봄
#[tauri::command]
async fn dlg_save(app: AppHandle, dir: String, name: String, filters: Vec<Filter>) -> Option<String> {
    let mut b = with_filters(app.dialog().file(), &filters).set_directory(dir).set_file_name(name);
    if let Some(w) = dialog_parent(&app) {
        b = b.set_parent(&w);
    }
    b.blocking_save_file().and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
async fn dlg_confirm(app: AppHandle, text: String, ok: String, cancel: String) -> bool {
    use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogKind};
    let mut b = app.dialog().message(text).title("Audly").kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::OkCancelCustom(ok, cancel));
    if let Some(w) = dialog_parent(&app) {
        b = b.parent(&w);
    }
    b.blocking_show()
}

/// 기본 프로그램으로 열기. 성공하면 빈 문자열 (Electron shell.openPath와 같음)
#[tauri::command]
fn open_path(app: AppHandle, path: String) -> String {
    match app.opener().open_path(&path, None::<&str>) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    }
}

/// 웹 링크는 https만 기본 브라우저로 엶
#[tauri::command]
fn open_url(app: AppHandle, url: String) {
    if url.starts_with("https://") {
        let _ = app.opener().open_url(&url, None::<&str>);
    }
}

#[tauri::command]
fn reveal(app: AppHandle, path: String) {
    let _ = app.opener().reveal_item_in_dir(&path);
}

// ---------- 제거 프로그램이 부르는 정리 모드: 탐색기 메뉴만 지우고 종료 ----------
fn uninstall_cleanup() {
    use winreg::enums::*;
    let hk = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let classes = r"Software\Classes";
    let _ = hk.delete_subkey_all(r"Software\Audly");
    let _ = hk.delete_subkey_all(format!(r"{classes}\Audly.Audio"));
    for ext in AUDIO_EXTS {
        let _ = hk.delete_subkey_all(format!(r"{classes}\SystemFileAssociations\.{ext}\shell\Audly"));
        if let Ok(k) = hk.open_subkey_with_flags(format!(r"{classes}\.{ext}\OpenWithProgids"), KEY_ALL_ACCESS) {
            let _ = k.delete_value("Audly.Audio");
        }
    }
    // Windows 11 새 메뉴 (native/ 참고)
    let _ = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg("$ProgressPreference='SilentlyContinue'; Get-AppxPackage -Name 'Audly.ShellMenu' | Remove-AppxPackage")
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = std::fs::remove_file(user_data_dir().join("shell-menu.json"));
}

// ---------- WebView 설정: 브라우저 단축키(F5 새로고침, Ctrl+F 찾기 등) 끄기 ----------
fn tune_webview(win: &tauri::WebviewWindow) {
    let _ = win.with_webview(|wv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface;
        if let Ok(core) = wv.controller().CoreWebView2() {
            if let Ok(s) = core.Settings() {
                let _ = s.SetIsStatusBarEnabled(false);
                let _ = s.SetAreDefaultContextMenusEnabled(false);
                if let Ok(s3) = s.cast::<ICoreWebView2Settings3>() {
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
                if let Ok(s5) = s.cast::<ICoreWebView2Settings5>() {
                    let _ = s5.SetIsPinchZoomEnabled(false);
                }
                if let Ok(s6) = s.cast::<ICoreWebView2Settings6>() {
                    let _ = s6.SetIsSwipeNavigationEnabled(false);
                }
            }
        }
    });
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--uninstall-cleanup") {
        uninstall_cleanup();
        return;
    }
    init_job();
    let cwd = std::env::current_dir().unwrap_or_default().to_string_lossy().to_string();
    let pending = files_from_argv(&argv, &cwd);
    let task = task_from_argv().is_some();

    let mut builder = tauri::Builder::default();
    // 설치 프로그램 작업 모드에서는 단일 인스턴스를 쓰지 않음 (항상 직접 실행)
    if !task {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            app.state::<Pending>().0.lock().unwrap().extend(files_from_argv(&argv, &cwd));
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
                let _ = app.emit("open-files", ());
            }
        }));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Procs::default())
        .manage(Pending(Mutex::new(pending)))
        .manage(media::Jobs::default())
        .manage(media::Previews::default())
        .manage(record::Rec::default())
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                tune_webview(&w);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            proc_run,
            proc_kill,
            fs_stat,
            fs_read_text,
            fs_read_bytes,
            fs_write_text,
            fs_mkdir,
            fs_rm,
            fs_readdir,
            fs_mkdtemp,
            app_env,
            take_files,
            expand_paths,
            dlg_open,
            dlg_folder,
            dlg_save,
            dlg_confirm,
            open_path,
            open_url,
            reveal,
            app_exit,
            media::job_cancel,
            media::audio_decode,
            media::pcm_read,
            media::audio_measure,
            media::audio_slide,
            media::audio_export,
            media::preview_open,
            media::preview_pull,
            media::preview_update,
            media::preview_close,
            programs::rec_programs,
            record::rec_devices,
            record::rec_start,
            record::rec_pause,
            record::rec_stop,
        ])
        .build(tauri::generate_context!())
        .expect("Audly 실행 실패")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                // 자식 프로세스는 Job 객체로 함께 종료됨. 임시 폴더 정리
                let _ = std::fs::remove_dir_all(std::env::temp_dir().join("audly"));
            }
        });
}
