// Audly 설치 / 제거 프로그램
// 실행 파일 구조: [화면 프로그램(이 exe)] [zstd 압축 앱 파일] [메타 JSON] [푸터 28바이트]
//  - 푸터가 있으면 설치 모드, 없으면 제거 모드 (설치 폴더의 uninstall.exe = 앞부분만 복사한 것)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

const MAGIC: &[u8; 8] = b"AUDLYPK1";
const PAY_MAGIC: &[u8; 8] = b"AUDLPAY1";
const FOOTER: u64 = 28;
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Audly";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Deserialize, Serialize, Clone, Default)]
struct Meta {
    version: String,
}

struct Payload {
    offset: u64,
    comp_len: u64,
    total: u64,
    meta: Meta,
}

fn read_payload(exe: &Path) -> Option<Payload> {
    let mut f = File::open(exe).ok()?;
    let len = f.metadata().ok()?.len();
    if len < FOOTER {
        return None;
    }
    f.seek(SeekFrom::End(-(FOOTER as i64))).ok()?;
    let mut ft = [0u8; 28];
    f.read_exact(&mut ft).ok()?;
    if &ft[20..28] != MAGIC {
        return None;
    }
    let comp_len = u64::from_le_bytes(ft[0..8].try_into().ok()?);
    let total = u64::from_le_bytes(ft[8..16].try_into().ok()?);
    let meta_len = u32::from_le_bytes(ft[16..20].try_into().ok()?) as u64;
    let meta_start = len.checked_sub(FOOTER + meta_len)?;
    let offset = meta_start.checked_sub(comp_len)?;
    f.seek(SeekFrom::Start(meta_start)).ok()?;
    let mut mb = vec![0u8; meta_len as usize];
    f.read_exact(&mut mb).ok()?;
    let meta = serde_json::from_slice(&mb).ok()?;
    Some(Payload { offset, comp_len, total, meta })
}

// ---------- 상태 ----------
struct Ctx {
    mode: &'static str, // install | uninstall
    payload: Option<Payload>,
    uninstall_dir: Option<PathBuf>, // 제거 모드: 설치 폴더
    self_delete: bool,              // 제거 모드(임시 복사본): 끝나면 자신 삭제
    wv_dir: PathBuf,
}

#[derive(Default)]
struct Cleanup(Mutex<Vec<PathBuf>>);

fn local_app_data() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
}
fn app_data() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into()))
}
fn start_menu_lnk() -> PathBuf {
    app_data().join(r"Microsoft\Windows\Start Menu\Programs\Audly.lnk")
}
fn desktop_lnk() -> Option<PathBuf> {
    dirs::desktop_dir().map(|d| d.join("Audly.lnk"))
}

fn installed() -> Option<(PathBuf, String)> {
    let k = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
    let loc: String = k.get_value("InstallLocation").ok()?;
    let ver: String = k.get_value("DisplayVersion").unwrap_or_default();
    let p = PathBuf::from(loc.trim_matches('"'));
    if p.join("Audly.exe").is_file() {
        Some((p, ver))
    } else {
        None
    }
}

fn free_space(dir: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    let mut p = dir.to_path_buf();
    while !p.exists() {
        match p.parent() {
            Some(q) => p = q.to_path_buf(),
            None => return 0,
        }
    }
    let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free: u64 = 0;
    unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            w.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
    free
}

// ---------- 화면에 줄 정보 ----------
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    mode: String,
    version: String,
    lang: String,
    default_dir: String,
    installed_version: Option<String>,
    required: u64,
}

#[tauri::command]
fn setup_info(ctx: State<'_, Ctx>) -> Info {
    let lang = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    let inst = installed();
    let default_dir = match (&ctx.uninstall_dir, &inst) {
        (Some(d), _) => d.clone(),
        (None, Some((d, _))) => d.clone(),
        _ => local_app_data().join("Audly"),
    };
    Info {
        mode: ctx.mode.into(),
        version: ctx.payload.as_ref().map(|p| p.meta.version.clone()).unwrap_or_default(),
        lang: if lang.starts_with("ko") { "ko".into() } else { "en".into() },
        default_dir: default_dir.to_string_lossy().to_string(),
        installed_version: inst.map(|(_, v)| v),
        required: ctx.payload.as_ref().map(|p| p.total).unwrap_or(0),
    }
}

#[tauri::command]
fn disk_free(dir: String) -> u64 {
    free_space(Path::new(&dir))
}

#[tauri::command]
async fn pick_dir(app: AppHandle, title: String, current: String) -> Option<String> {
    let mut b = app.dialog().file().set_title(title);
    let cur = PathBuf::from(&current);
    if let Some(p) = cur.parent() {
        if p.exists() {
            b = b.set_directory(p);
        }
    }
    if let Some(w) = app.get_webview_window("setup") {
        b = b.set_parent(&w);
    }
    b.blocking_pick_folder().and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().to_string())
}

// ---------- 실행 중인 Audly ----------
fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[tauri::command]
fn audly_running() -> bool {
    let out = hidden(std::process::Command::new("tasklist").args(["/FI", "IMAGENAME eq Audly.exe", "/NH", "/FO", "CSV"]))
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_lowercase().contains("\"audly.exe\""),
        Err(_) => false,
    }
}

#[tauri::command]
fn close_audly() {
    let _ = hidden(std::process::Command::new("taskkill").args(["/F", "/T", "/IM", "Audly.exe"])).status();
    std::thread::sleep(std::time::Duration::from_millis(600));
}

/// 설치/제거하는 동안에는 창을 닫지 못하게
static BUSY: AtomicBool = AtomicBool::new(false);
struct Busy;
impl Busy {
    fn new() -> Self {
        BUSY.store(true, Ordering::SeqCst);
        Busy
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

// ---------- 설치 ----------
#[derive(Serialize, Clone)]
struct Progress {
    step: &'static str,
    pct: f64,
}

fn safe_rel(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.components().all(|c| matches!(c, Component::Normal(_))) {
        Some(p)
    } else {
        None
    }
}

fn make_lnk(target: &Path, lnk: &Path) -> Result<(), String> {
    if let Some(d) = lnk.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::remove_file(lnk);
    let mut sl = mslnk::ShellLink::new(target).map_err(|e| e.to_string())?;
    if let Some(dir) = target.parent() {
        sl.set_working_dir(Some(dir.to_string_lossy().to_string()));
    }
    sl.set_icon_location(Some(target.to_string_lossy().to_string()));
    sl.create_lnk(lnk).map_err(|e| e.to_string())
}

fn notify_shell() {
    unsafe {
        windows_sys::Win32::UI::Shell::SHChangeNotify(
            0x0800_0000, // SHCNE_ASSOCCHANGED
            0,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

/// Audly.exe를 창 없이 실행해 탐색기 우클릭 메뉴 등록/해제 (Audly 설정과 같은 로직)
fn run_shell_task(app_exe: &Path, register: bool) {
    let arg = if register { "--register-shell" } else { "--unregister-shell" };
    let Ok(mut child) = hidden(&mut std::process::Command::new(app_exe))
        .arg(arg)
        .current_dir(app_exe.parent().unwrap_or(Path::new(".")))
        .spawn()
    else {
        return;
    };
    for _ in 0..300 {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.kill();
}

/// 새 파일 만들기. 쓰는 중이라 덮어쓸 수 없는 파일(탐색기가 물고 있는 AudlyShell.dll)은 이름을 바꿔 비켜 둠
fn create_over(out: &Path) -> std::io::Result<File> {
    File::create(out).or_else(|e| {
        let ms = std::time::UNIX_EPOCH.elapsed().map(|d| d.as_millis()).unwrap_or(0);
        let mut old = out.as_os_str().to_owned();
        old.push(format!(".old-{ms}"));
        std::fs::rename(out, old).map_err(|_| e)?;
        File::create(out)
    })
}
/// 지난번에 비켜 둔 파일 지우기 (아직 쓰는 중이면 다음에)
fn remove_old(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().contains(".old-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// 앱 파일 풀기 → 푼 크기
fn extract(exe: &Path, pay: &Payload, dir: &Path, mut progress: impl FnMut(f64)) -> Result<u64, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    remove_old(dir);
    let mut f = File::open(exe).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(pay.offset)).map_err(|e| e.to_string())?;
    let mut dec = zstd::stream::read::Decoder::new(BufReader::new(f.take(pay.comp_len))).map_err(|e| e.to_string())?;
    dec.window_log_max(31).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 8];
    dec.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != PAY_MAGIC {
        return Err("broken payload".into());
    }
    let total = pay.total.max(1) as f64;
    let mut done: u64 = 0;
    let mut last = 0.0;
    let mut buf = vec![0u8; 1 << 20];
    let mut size_sum: u64 = 0;
    loop {
        let mut nl = [0u8; 4];
        dec.read_exact(&mut nl).map_err(|e| e.to_string())?;
        let name_len = u32::from_le_bytes(nl) as usize;
        if name_len == 0 {
            break;
        }
        let mut nb = vec![0u8; name_len];
        dec.read_exact(&mut nb).map_err(|e| e.to_string())?;
        let name = String::from_utf8(nb).map_err(|e| e.to_string())?;
        let mut sz = [0u8; 8];
        dec.read_exact(&mut sz).map_err(|e| e.to_string())?;
        let mut left = u64::from_le_bytes(sz);
        size_sum += left;
        let rel = safe_rel(&name).ok_or("bad path")?;
        let out = dir.join(rel);
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = create_over(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        while left > 0 {
            let n = (left as usize).min(buf.len());
            dec.read_exact(&mut buf[..n]).map_err(|e| e.to_string())?;
            w.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            left -= n as u64;
            done += n as u64;
            let pct = done as f64 / total;
            if pct - last > 0.005 {
                last = pct;
                progress(pct);
            }
        }
    }
    // 제거 프로그램: 이 exe의 화면 부분만 복사
    let mut src = File::open(exe).map_err(|e| e.to_string())?;
    let mut dst = create_over(&dir.join("uninstall.exe")).map_err(|e| e.to_string())?;
    std::io::copy(&mut (&mut src).take(pay.offset), &mut dst).map_err(|e| e.to_string())?;
    Ok(size_sum + pay.offset)
}

fn do_install(ctx: &Ctx, dir: &Path, desktop: bool, shell: bool, ch: &Channel<Progress>) -> Result<(), String> {
    let pay = ctx.payload.as_ref().ok_or("no payload")?;
    let _ = ch.send(Progress { step: "prepare", pct: 0.0 });
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let size_sum = extract(&exe, pay, dir, |p| {
        let _ = ch.send(Progress { step: "extract", pct: p * 0.95 });
    })?;
    let _ = ch.send(Progress { step: "finish", pct: 0.96 });

    // 바로가기
    let app_exe = dir.join("Audly.exe");
    make_lnk(&app_exe, &start_menu_lnk())?;
    if let Some(d) = desktop_lnk() {
        if desktop {
            make_lnk(&app_exe, &d)?;
        } else {
            let _ = std::fs::remove_file(d);
        }
    }

    // Windows '설치된 앱' 목록
    let (k, _) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .create_subkey(UNINSTALL_KEY)
        .map_err(|e| e.to_string())?;
    let un = format!("\"{}\"", dir.join("uninstall.exe").display());
    let _ = k.set_value("DisplayName", &"Audly");
    let _ = k.set_value("DisplayVersion", &pay.meta.version);
    let _ = k.set_value("Publisher", &"Onliy");
    let _ = k.set_value("URLInfoAbout", &"https://github.com/onliys");
    let _ = k.set_value("HelpLink", &"https://github.com/onliys");
    let _ = k.set_value("Comments", &"가볍고 빠른 오디오 편집 도구");
    let _ = k.set_value("DisplayIcon", &format!("{},0", app_exe.display()));
    let _ = k.set_value("InstallLocation", &dir.to_string_lossy().to_string());
    let _ = k.set_value("UninstallString", &un);
    let _ = k.set_value("QuietUninstallString", &un);
    let _ = k.set_value("EstimatedSize", &((size_sum / 1024) as u32));
    let _ = k.set_value("NoModify", &1u32);
    let _ = k.set_value("NoRepair", &1u32);

    // 탐색기 우클릭 메뉴
    let _ = ch.send(Progress { step: "shell", pct: 0.98 });
    run_shell_task(&app_exe, shell);
    notify_shell();
    let _ = ch.send(Progress { step: "done", pct: 1.0 });
    Ok(())
}

#[tauri::command]
async fn install(
    app: AppHandle,
    dir: String,
    desktop: bool,
    shell: bool,
    on_progress: Channel<Progress>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = Busy::new();
        let ctx = app.state::<Ctx>();
        do_install(&ctx, Path::new(&dir), desktop, shell, &on_progress)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn launch(dir: String) {
    let exe = Path::new(&dir).join("Audly.exe");
    let _ = std::process::Command::new(&exe)
        .current_dir(Path::new(&dir))
        .creation_flags(DETACHED_PROCESS)
        .spawn();
}

// ---------- 제거 ----------
/// 설치 폴더 지우기. 아직 쓰는 중인 메뉴 DLL은 임시 폴더로 옮기고, 옮긴 파일을 돌려줌 (나중에 지움)
fn remove_app_dir(dir: &Path) -> Vec<PathBuf> {
    let mut moved = vec![];
    for i in 0..6 {
        if !dir.exists() || std::fs::remove_dir_all(dir).is_ok() {
            break;
        }
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().starts_with("AudlyShell.dll") {
                let to = std::env::temp_dir().join(format!("audly-old-{}-{i}-{}.dll", std::process::id(), moved.len()));
                if std::fs::rename(f.path(), &to).is_ok() {
                    moved.push(to);
                }
            }
        }
        // 방금 끈 프로그램이 파일을 늦게 놓을 수 있어 몇 번 다시 해 봄
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    moved
}

fn do_uninstall(dir: &Path, remove_data: bool, later: &Cleanup, ch: &Channel<Progress>) -> Result<(), String> {
    let _ = ch.send(Progress { step: "prepare", pct: 0.1 });
    // 탐색기 우클릭 메뉴 정리 (Audly.exe가 담당)
    let app_exe = dir.join("Audly.exe");
    if app_exe.is_file() {
        let _ = hidden(&mut std::process::Command::new(&app_exe)).arg("--uninstall-cleanup").status();
    }
    let _ = ch.send(Progress { step: "remove", pct: 0.4 });
    let _ = std::fs::remove_file(start_menu_lnk());
    if let Some(d) = desktop_lnk() {
        let _ = std::fs::remove_file(d);
    }
    let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
    later.0.lock().unwrap().extend(remove_app_dir(dir));
    if remove_data {
        let _ = std::fs::remove_dir_all(app_data().join("Audly"));
        let _ = std::fs::remove_dir_all(local_app_data().join("com.audly.app"));
    }
    notify_shell();
    let _ = ch.send(Progress { step: "done", pct: 1.0 });
    if dir.exists() {
        return Err(format!("{}", dir.display()));
    }
    Ok(())
}

#[tauri::command]
async fn uninstall(app: AppHandle, remove_data: bool, on_progress: Channel<Progress>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = Busy::new();
        let ctx = app.state::<Ctx>();
        let dir = ctx.uninstall_dir.clone().ok_or("no install dir")?;
        do_uninstall(&dir, remove_data, &app.state::<Cleanup>(), &on_progress)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- 종료: 임시 파일은 잠시 뒤 지움 ----------
fn schedule_delete(paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let mut script = String::from("ping 127.0.0.1 -n 4 >nul");
    for p in paths {
        if p.is_dir() {
            script.push_str(&format!(" & rmdir /s /q \"{}\"", p.display()));
        } else {
            script.push_str(&format!(" & del /f /q \"{}\"", p.display()));
        }
    }
    let _ = std::process::Command::new("cmd.exe")
        .raw_arg(format!("/d /c \"{script}\""))
        // DETACHED_PROCESS와 같이 쓰면 ping이 새 콘솔 창을 띄우므로 CREATE_NO_WINDOW만 사용
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

// ---------- WebView2 확인 ----------
fn webview2_installed() -> bool {
    use winreg::enums::*;
    const ID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let keys = [
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{ID}")),
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{ID}")),
        (HKEY_CURRENT_USER, format!(r"Software\Microsoft\EdgeUpdate\Clients\{ID}")),
    ];
    keys.iter().any(|(root, path)| {
        winreg::RegKey::predef(*root)
            .open_subkey(path)
            .and_then(|k| k.get_value::<String, _>("pv"))
            .map(|v| !v.is_empty() && v != "0.0.0.0")
            .unwrap_or(false)
    })
}

fn message_box(text: &str, title: &str) {
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            w(text).as_ptr(),
            w(title).as_ptr(),
            0x40, // MB_ICONINFORMATION
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let payload = std::env::current_exe().ok().and_then(|p| read_payload(&p));
    let mut self_delete = false;
    let mut uninstall_dir = None;

    if payload.is_none() {
        // 제거 모드: 설치 폴더 밖(임시 폴더)에서 다시 실행해야 폴더를 지울 수 있음
        if let Some(i) = args.iter().position(|a| a == "--uninstall-temp") {
            uninstall_dir = args.get(i + 1).map(PathBuf::from);
            self_delete = true;
        } else {
            let exe = std::env::current_exe().unwrap_or_default();
            let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let tmp = std::env::temp_dir().join(format!("audly-uninstall-{}.exe", std::process::id()));
            if std::fs::copy(&exe, &tmp).is_ok() {
                let _ = std::process::Command::new(&tmp).arg("--uninstall-temp").arg(&dir).spawn();
            }
            return;
        }
    }

    if !webview2_installed() {
        let ko = sys_locale::get_locale().unwrap_or_default().to_lowercase().starts_with("ko");
        message_box(
            if ko {
                "Audly를 사용하려면 Microsoft Edge WebView2 런타임이 필요합니다.\n확인을 누르면 다운로드 페이지를 엽니다."
            } else {
                "Audly needs the Microsoft Edge WebView2 Runtime.\nPress OK to open the download page."
            },
            "Audly",
        );
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", "https://go.microsoft.com/fwlink/p/?LinkId=2124703"])
            .spawn();
        return;
    }

    let wv_dir = std::env::temp_dir().join(format!("audly-setup-wv-{}", std::process::id()));
    let installing = payload.is_some();
    let ctx = Ctx {
        mode: if installing { "install" } else { "uninstall" },
        payload,
        uninstall_dir,
        self_delete,
        wv_dir: wv_dir.clone(),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(ctx)
        .manage(Cleanup::default())
        .setup(move |app| {
            tauri::WebviewWindowBuilder::new(app, "setup", tauri::WebviewUrl::App("index.html".into()))
                .title(if installing { "Audly Setup" } else { "Audly" })
                .inner_size(500.0, 340.0)
                .resizable(false)
                .maximizable(false)
                .center()
                .visible(false)
                .data_directory(wv_dir.clone())
                .build()?;
            Ok(())
        })
        .on_window_event(|_, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                if BUSY.load(Ordering::SeqCst) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            setup_info,
            disk_free,
            pick_dir,
            audly_running,
            close_audly,
            install,
            launch,
            uninstall,
        ])
        .build(tauri::generate_context!())
        .expect("setup failed")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                let ctx = app.state::<Ctx>();
                let mut del = vec![ctx.wv_dir.clone()];
                if ctx.self_delete {
                    if let Ok(exe) = std::env::current_exe() {
                        del.push(exe);
                    }
                }
                del.extend(app.state::<Cleanup>().0.lock().unwrap().drain(..));
                schedule_delete(&del);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" {
        fn LoadLibraryW(name: *const u16) -> isize;
        fn FreeLibrary(h: isize) -> i32;
    }
    fn load(p: &Path) -> isize {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe { LoadLibraryW(w.as_ptr()) }
    }
    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("audly-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn dll() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("native").join("out").join("AudlyShell.dll")
    }

    /// 탐색기가 메뉴 DLL을 쓰고 있어도 업데이트되고, 다음 설치 때 옛 파일이 지워짐
    #[test]
    fn replaces_a_dll_in_use() {
        let d = temp("update");
        let f = d.join("AudlyShell.dll");
        std::fs::copy(dll(), &f).unwrap();
        let h = load(&f);
        assert_ne!(h, 0);
        assert!(File::create(&f).is_err(), "쓰는 중이라 그냥은 덮어쓸 수 없어야 이 검사가 의미 있음");
        create_over(&f).unwrap().write_all(b"new").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        remove_old(&d); // 아직 쓰는 중이면 그대로 둠
        unsafe { FreeLibrary(h) };
        remove_old(&d);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 메뉴 DLL을 쓰는 중이어도 설치 폴더가 남지 않음
    #[test]
    fn removes_the_folder_while_a_dll_is_in_use() {
        let d = temp("remove");
        let f = d.join("AudlyShell.dll");
        std::fs::copy(dll(), &f).unwrap();
        std::fs::write(d.join("Audly.exe"), b"x").unwrap();
        let h = load(&f);
        assert_ne!(h, 0);
        let moved = remove_app_dir(&d);
        assert!(!d.exists());
        assert_eq!(moved.len(), 1);
        unsafe { FreeLibrary(h) };
        for m in moved {
            std::fs::remove_file(m).unwrap();
        }
    }

    /// 만든 설치 파일이 제대로 풀리는지: AUDLY_SETUP=설치 파일 경로 cargo test -- --ignored
    #[test]
    #[ignore]
    fn unpacks_the_real_setup() {
        let exe = PathBuf::from(std::env::var("AUDLY_SETUP").unwrap());
        let pay = read_payload(&exe).unwrap();
        let d = temp("unpack");
        let mut last = 0.0;
        extract(&exe, &pay, &d, |p| last = p).unwrap();
        assert!(last > 0.9);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for (name, src) in [
            ("Audly.exe", "src-tauri/target/release/Audly.exe"),
            ("AudlyShell.dll", "native/out/AudlyShell.dll"),
            ("audly-shell.msix", "native/out/audly-shell.msix"),
            ("audly.cer", "native/out/audly.cer"),
            ("bin/ffmpeg.exe", "src-tauri/bin/ffmpeg.exe"),
            ("locales/ko.json", "locales/ko.json"),
            ("locales/en.json", "locales/en.json"),
        ] {
            assert!(std::fs::read(d.join(name)).unwrap() == std::fs::read(root.join(src)).unwrap(), "{name}");
        }
        assert!(read_payload(&d.join("uninstall.exe")).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
