// 녹음할 프로그램 목록: 소리를 내는 프로그램(오디오 세션) + 창이 떠 있는 프로그램
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use windows::core::{Interface, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, S_OK};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    pid: u32,
    name: String,
    title: String,
    exe: String,
    sounding: bool, // 지금 소리가 나는 중
    session: bool,  // 소리를 낸 적이 있음
    icon: Option<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// pid → (부모 pid, exe 이름)
fn processes() -> HashMap<u32, (u32, String)> {
    let mut m = HashMap::new();
    unsafe {
        if let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(s, &mut e).is_ok();
            while ok {
                m.insert(e.th32ProcessID, (e.th32ParentProcessID, from_wide(&e.szExeFile).to_lowercase()));
                ok = Process32NextW(s, &mut e).is_ok();
            }
            let _ = CloseHandle(s);
        }
    }
    m
}

/// 브라우저처럼 여러 프로세스로 나뉜 프로그램은 맨 위 프로세스로 (녹음은 그 아래 전부를 담음)
fn root(ps: &HashMap<u32, (u32, String)>, mut pid: u32) -> u32 {
    for _ in 0..32 {
        let Some((pp, name)) = ps.get(&pid) else { break };
        match ps.get(pp) {
            Some((_, pn)) if *pp != 0 && pn == name => pid = *pp,
            // WebView2로 만든 프로그램은 소리가 msedgewebview2.exe에서 남
            Some((_, pn)) if name == "msedgewebview2.exe" && pn != "svchost.exe" && pn != "explorer.exe" => pid = *pp,
            _ => break,
        }
    }
    pid
}

fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&b[..n as usize]))
    }
}

/// 파일 속성의 '파일 설명' (예: Google Chrome). 없으면 파일 이름
fn describe(path: &str) -> String {
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    unsafe {
        let w = wide(path);
        let n = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if n == 0 {
            return stem;
        }
        let mut buf = vec![0u8; n as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, n, buf.as_mut_ptr() as _).is_err() {
            return stem;
        }
        let mut p = std::ptr::null_mut();
        let mut len = 0u32;
        let q = wide(r"\VarFileInfo\Translation");
        let mut langs = vec![];
        if VerQueryValueW(buf.as_ptr() as _, PCWSTR(q.as_ptr()), &mut p, &mut len).as_bool() && len >= 4 {
            let l = std::slice::from_raw_parts(p as *const u16, 2);
            langs.push(format!("{:04x}{:04x}", l[0], l[1]));
        }
        langs.push("040904b0".into());
        for l in langs {
            let q = wide(&format!(r"\StringFileInfo\{l}\FileDescription"));
            if VerQueryValueW(buf.as_ptr() as _, PCWSTR(q.as_ptr()), &mut p, &mut len).as_bool() && len > 1 {
                let s = from_wide(std::slice::from_raw_parts(p as *const u16, len as usize));
                if !s.trim().is_empty() {
                    return s.trim().to_string();
                }
            }
        }
    }
    stem
}

fn base64(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len() * 4 / 3 + 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// 프로그램 아이콘 → ICO data URL
fn icon(path: &str) -> Option<String> {
    unsafe {
        let w = wide(path);
        let mut fi = SHFILEINFOW::default();
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut fi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if fi.hIcon.is_invalid() {
            return None;
        }
        let mut ii = ICONINFO::default();
        let r = GetIconInfo(fi.hIcon, &mut ii);
        let _ = DestroyIcon(fi.hIcon);
        r.ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(ii.hbmColor.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as _));
        let (cw, ch) = (bm.bmWidth, bm.bmHeight);
        let mut px = vec![0u8; (cw * ch * 4).max(0) as usize];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: cw,
                biHeight: ch,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(None);
        let n = GetDIBits(dc, ii.hbmColor, 0, ch as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(ii.hbmColor.into());
        let _ = DeleteObject(ii.hbmMask.into());
        if n == 0 || cw <= 0 || cw > 256 {
            return None;
        }
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        let mask = vec![0u8; (((cw + 31) / 32) * 4 * ch) as usize];
        let size = 40 + px.len() + mask.len();
        let mut o: Vec<u8> = vec![0, 0, 1, 0, 1, 0, cw as u8, ch as u8, 0, 0, 1, 0, 32, 0];
        o.extend((size as u32).to_le_bytes());
        o.extend(22u32.to_le_bytes());
        for v in [40u32, cw as u32, ch as u32 * 2, 1 | 32 << 16, 0, (px.len() + mask.len()) as u32, 0, 0, 0, 0] {
            o.extend(v.to_le_bytes());
        }
        o.extend(px);
        o.extend(mask);
        Some(format!("data:image/x-icon;base64,{}", base64(&o)))
    }
}

/// 소리를 내는 프로그램: pid → 지금 소리가 나는지
unsafe fn sessions() -> windows::core::Result<HashMap<u32, bool>> {
    let mut m = HashMap::new();
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let devs = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    for i in 0..devs.GetCount()? {
        let Ok(mgr) = devs.Item(i).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
        let Ok(list) = mgr.GetSessionEnumerator() else { continue };
        for k in 0..list.GetCount().unwrap_or(0) {
            let Ok(c) = list.GetSession(k).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
            if c.IsSystemSoundsSession() == S_OK {
                continue;
            }
            let pid = c.GetProcessId().unwrap_or(0);
            if pid == 0 || c.GetState() == Ok(AudioSessionStateExpired) {
                continue;
            }
            let peak = c.cast::<IAudioMeterInformation>().and_then(|x| x.GetPeakValue()).unwrap_or(0.0);
            *m.entry(pid).or_default() |= peak > 1e-5;
        }
    }
    Ok(m)
}

unsafe extern "system" fn on_window(h: HWND, l: LPARAM) -> BOOL {
    let list = &mut *(l.0 as *mut Vec<(u32, String)>);
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
    let tool = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
    if IsWindowVisible(h).as_bool() && cloaked == 0 && !tool && GetWindow(h, GW_OWNER).is_err() {
        let mut b = [0u16; 512];
        let n = GetWindowTextW(h, &mut b);
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if n > 0 && pid != 0 {
            list.push((pid, String::from_utf16_lossy(&b[..n as usize])));
        }
    }
    true.into()
}

// 창은 있지만 소리를 녹음할 일이 없는 Windows 구성 요소
const SKIP: &[&str] = &[
    "applicationframehost.exe",
    "textinputhost.exe",
    "systemsettings.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "explorer.exe",
];

/// exe 경로 → (이름, 아이콘). 목록을 새로 고칠 때마다 다시 읽지 않게
type Looks = HashMap<String, (String, Option<String>)>;
static LOOKS: LazyLock<Mutex<Looks>> = LazyLock::new(Default::default);

fn list() -> Vec<Program> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let ps = processes();
    let me = std::process::id();
    let mut v: Vec<Program> = vec![];
    let mut add = |pid: u32, title: &str, sounding: bool, session: bool| {
        let pid = root(&ps, pid);
        let name = ps.get(&pid).map(|p| p.1.as_str()).unwrap_or("");
        if pid == me || (!session && SKIP.contains(&name)) {
            return;
        }
        if let Some(p) = v.iter_mut().find(|p| p.pid == pid) {
            p.sounding |= sounding;
            p.session |= session;
            if p.title.is_empty() {
                p.title = title.into();
            }
            return;
        }
        let Some(exe) = exe_path(pid) else { return };
        let mut looks = LOOKS.lock().unwrap();
        let (name, icon) = looks.entry(exe.clone()).or_insert_with(|| (describe(&exe), icon(&exe))).clone();
        v.push(Program { pid, name, title: title.into(), exe, sounding, session, icon });
    };
    for (pid, on) in unsafe { sessions() }.unwrap_or_default() {
        add(pid, "", on, true);
    }
    let mut wins: Vec<(u32, String)> = vec![];
    unsafe {
        let _ = EnumWindows(Some(on_window), LPARAM(&mut wins as *mut _ as isize));
    }
    for (pid, title) in &wins {
        add(*pid, title, false, false);
    }
    v.sort_by_key(|p| (!p.sounding, !p.session, p.name.to_lowercase()));
    v
}

#[tauri::command]
pub async fn rec_programs() -> Result<Vec<Program>, String> {
    tauri::async_runtime::spawn_blocking(list).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_standard() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(super::base64(a.as_bytes()), b);
        }
    }

    #[test]
    fn child_processes_map_to_the_program() {
        let ps = [(1, 0, "wininit.exe"), (10, 1, "explorer.exe"), (20, 10, "chrome.exe"), (21, 20, "chrome.exe"), (30, 10, "app.exe"), (31, 30, "msedgewebview2.exe"), (32, 31, "msedgewebview2.exe"), (40, 20, "game.exe")]
            .into_iter()
            .map(|(p, pp, n)| (p, (pp, n.to_string())))
            .collect();
        for (pid, want) in [(21, 20), (20, 20), (32, 30), (40, 40), (99, 99)] {
            assert_eq!(super::root(&ps, pid), want);
        }
    }
}