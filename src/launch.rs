//! Launching dock items (exe / lnk / folder) via the shell, plus
//! taskbar-style window management: single click activates a running
//! instance, "open new window" always starts a fresh copy.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_NAME_WIN32, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId, GetWindowTextW,
    GWL_EXSTYLE, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    SW_SHOWNORMAL, SW_SHOW, WS_EX_TOOLWINDOW,
};
use windows::core::{PWSTR, PCWSTR};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Launch `path` with the shell. Returns true on success.
pub fn open(path: &str) -> bool {
    let wpath: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(wpath.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns a value > 32 on success.
    let ok = h.0 as isize > 32;
    if !ok {
        crate::logging::error(&format!("launch failed ({}) for {}", h.0 as isize, path));
    }
    ok
}

fn file_name_lower(p: &str) -> Option<String> {
    let n = p.trim().rsplit(['\\', '/']).next()?;
    if n.is_empty() {
        None
    } else {
        Some(n.to_ascii_lowercase())
    }
}

/// The process executable file name a dock item would launch (exe directly,
/// or via lnk target). None for folders and non-executable items.
pub fn exe_file_name(path: &str) -> Option<String> {
    let p = path.trim();
    let lower = p.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        return file_name_lower(p);
    }
    if lower.ends_with(".lnk") {
        let target = crate::icons::resolve_lnk_target(p)?;
        let t = target.trim();
        if t.to_ascii_lowercase().ends_with(".exe") {
            return file_name_lower(t);
        }
        return None;
    }
    None
}

static MATCH_TARGET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static MATCHED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

unsafe extern "system" fn enum_app_windows(
    hwnd: HWND,
    _lparam: LPARAM,
) -> windows::core::BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return true.into();
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
    if ex & WS_EX_TOOLWINDOW.0 as i32 != 0 {
        return true.into();
    }
    let mut title = [0u16; 64];
    if GetWindowTextW(hwnd, &mut title) == 0 {
        return true.into();
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return true.into();
    }
    let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return true.into();
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        HANDLE(proc_h.0),
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    );
    let _ = CloseHandle(proc_h);
    if ok.is_err() {
        return true.into();
    }
    let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
    let exe_name = exe_path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    let target = MATCH_TARGET.lock().unwrap();
    if let Some(t) = target.as_deref() {
        if exe_name == *t {
            MATCHED.lock().unwrap().push(hwnd.0 as isize);
        }
    }
    true.into()
}

/// Top-level windows belonging to the given process executable name.
pub fn find_app_windows(exe_name: &str) -> Vec<isize> {
    {
        *MATCH_TARGET.lock().unwrap() = Some(exe_name.to_ascii_lowercase());
        MATCHED.lock().unwrap().clear();
    }
    unsafe {
        let _ = EnumWindows(Some(enum_app_windows), LPARAM(0));
    }
    let found = MATCHED.lock().unwrap().clone();
    *MATCH_TARGET.lock().unwrap() = None;
    found
}

/// Bring a window to the foreground, restoring it first when minimized.
pub fn activate_window(hwnd: isize) {
    let h = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        } else {
            let _ = ShowWindow(h, SW_SHOW);
        }
        // Foreground dance: a background thread may only set foreground when
        // attached to the current foreground thread.
        let fg = GetForegroundWindow();
        let mut fg_pid = 0u32;
        let fg_tid = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        let cur_tid = GetCurrentThreadId();
        let _ = AttachThreadInput(cur_tid, fg_tid, true);
        let _ = SetForegroundWindow(h);
        let _ = AttachThreadInput(cur_tid, fg_tid, false);
    }
}

/// Left-click behavior: activate a running window, or launch the app.
pub fn activate_or_launch(path: &str) {
    if let Some(exe) = exe_file_name(path) {
        let wins = find_app_windows(&exe);
        if let Some(&h) = wins.first() {
            activate_window(h);
            return;
        }
    }
    open(path);
}
