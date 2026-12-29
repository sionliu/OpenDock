//! Dock window: layered window state, message handling, animation tick.

use crate::app::AppArc;
use crate::gfx::text::Text;
use crate::monitors::MonitorInfo;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, BeginPaint, ClientToScreen, CreateCompatibleDC,
    CreateDIBSection, DeleteDC, DeleteObject, EndPaint, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    DIB_RGB_COLORS, GetDC, HBITMAP, HDC, HGDIOBJ, PAINTSTRUCT, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, APPBARDATA, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, ABE_BOTTOM, ABE_TOP, ABN_POSCHANGED, HDROP, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu, CreateWindowExW, CS_DBLCLKS,
    CS_HREDRAW, CS_VREDRAW, DefWindowProcW, DestroyMenu, GetClientRect, GetWindowLongPtrW,
    GWLP_USERDATA, GWLP_WNDPROC, IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE, MF_SEPARATOR,
    MF_STRING,
    MSGFLT_ALLOW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SWP_NOACTIVATE,
    SWP_NOZORDER,
    SW_SHOWNOACTIVATE, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WM_APP, WM_DPICHANGED, WM_DESTROY,
    WM_DROPFILES, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE,
    WM_TIMER,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub const WM_APP_ICON_READY: u32 = WM_APP + 1;
pub const WM_APP_SETTINGS_CHANGED: u32 = WM_APP + 2;
pub const WM_APP_REPOSITION: u32 = WM_APP + 3;
pub const WM_APPBAR_CALLBACK: u32 = WM_APP + 4;

const FRAME_TIMER: usize = 1;
const FRAME_MS: u32 = 16;
const HOVER_TOOLTIP_MS: u64 = 500;

pub struct DragState {
    pub idx: usize,
    pub grab_dx: f32,
    pub moved: bool,
    pub start_x: i32,
}

pub struct DockWin {
    pub hwnd: isize,
    pub app: AppArc,
    pub mon: MonitorInfo,
    pub dpi: u32,
    pub sc: f32,
    // frame
    pub hdc_mem: HDC,
    pub hbm: HBITMAP,
    pub old_hbm: HGDIOBJ,
    pub w: i32,
    pub h: i32,
    pub pix: *mut u8,
    // geometry
    pub bar_h: i32,
    pub headroom: i32,
    pub pad: f32,
    pub icon_base: f32,
    pub spacing: f32,
    pub arrow_zone: f32,
    pub refl_zone: f32,
    pub growth: f32,
    pub edge_top: bool,
    /// AppBar registration state: Some(edge_top) once claimed with the system.
    pub appbar_edge: Option<bool>,
    /// Re-entrancy guard: the shell may echo notifications back during SETPOS.
    pub appbar_busy: bool,
    // layout results
    pub rects: Vec<(f32, f32, f32, f32)>,
    pub base_centers: Vec<f32>,
    pub overflow: bool,
    pub max_scroll: f32,
    pub scroll: f32,
    pub scroll_target: f32,
    pub arrow_hover: i8,
    // animation state (parallel to items)
    pub scales: Vec<f32>,
    pub x_smooth: Vec<f32>,
    pub bounce: Vec<Option<Instant>>,
    pub paths: Vec<String>,
    pub tip_shown: bool,
    // input
    pub mouse_in: bool,
    pub cursor: (i32, i32),
    pub hover_idx: Option<usize>,
    pub hover_since: Option<Instant>,
    pub press_idx: Option<usize>,
    pub drag: Option<DragState>,
    /// While dragging (and briefly after), icon x positions slide smoothly.
    pub reorder_anim_until: Instant,
    pub timer_on: bool,
    pub last_tick: Instant,
    /// Last monitor-topology re-sync (self-heal sweep).
    pub last_mon_sync: Instant,
    pub text: Text,
}

impl Drop for DockWin {
    fn drop(&mut self) {
        unsafe {
            if !self.hbm.is_invalid() {
                let _ = SelectObject(self.hdc_mem, self.old_hbm);
                let _ = DeleteObject(self.hbm.into());
            }
            let _ = DeleteDC(self.hdc_mem);
        }
    }
}

static CLASS_REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Per-process class name: force-killed runs can leak the old class-name
/// atom in the desktop atom table, which makes same-name windows fail with
/// ERROR_ALREADY_EXISTS forever. A PID suffix makes collisions impossible.
fn class_name() -> String {
    format!("OpenDockDock-{}", std::process::id())
}

pub fn create(hinstance: windows::Win32::Foundation::HMODULE, app: &AppArc, mon: &MonitorInfo) {
    if CLASS_REGISTERED.get().is_none() {
        CLASS_REGISTERED.get_or_init(|| unsafe {
            let hi = GetModuleHandleW(None).unwrap_or_default();
            let name = class_name();
            let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                // Register a minimal passthrough wndproc: on this machine,
                // creating a window with the full dock_proc registered makes
                // CreateWindowExW fail inside WM_NCCREATE (DefWindowProc
                // returns FALSE, GetLastError left stale/garbage). The real
                // message handling is installed via GWLP_WNDPROC subclassing
                // right after the window is created — creation-time messages
                // (WM_NCCREATE/WM_NCCALCSIZE/WM_CREATE) only ever need
                // DefWindowProc anyway.
                lpfnWndProc: Some(creation_proc),
                hInstance: hi.into(),
                lpszClassName: PCWSTR(name_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
    }
    let hinstance = unsafe {
        if hinstance.is_invalid() {
            GetModuleHandleW(None).unwrap_or_default()
        } else {
            hinstance
        }
    };
    unsafe {
        let class_name = class_name();
        let class_w: Vec<u16> = class_name.encode_utf16().chain(std::iter::once(0)).collect();
        // CreateWindowExW occasionally returns NULL with a stale/zero
        // GetLastError on this machine (transient interference). Retry a few
        // times before giving up; each attempt reuses the PID-suffixed class.
        let hwnd = {
            let mut hwnd: HWND = HWND::default();
            crate::logging::info(&format!(
                "create: rect work=({},{})-({},{}) mon=({},{})-({},{})",
                mon.rc_work.left, mon.rc_work.top, mon.rc_work.right, mon.rc_work.bottom,
                mon.rc_monitor.left, mon.rc_monitor.top, mon.rc_monitor.right, mon.rc_monitor.bottom,
            ));
            for attempt in 0..8 {
                let created = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(class_w.as_ptr()),
                    windows::core::w!("OpenDock"),
                    WS_POPUP,
                    mon.rc_work.left,
                    mon.rc_work.bottom - 40,
                    100,
                    40,
                    None,
                    None,
                    Some(hinstance.into()),
                    None,
                );
                match created {
                    Ok(h) => {
                        crate::logging::info(&format!(
                            "create OK {} attempt={} gle={}",
                            mon.device,
                            attempt,
                            windows::Win32::Foundation::GetLastError().0
                        ));
                        hwnd = h;
                        break;
                    }
                    Err(e) => {
                        let le = windows::Win32::Foundation::GetLastError();
                        crate::logging::error(&format!(
                            "CreateWindowExW failed [{}] attempt={}/8 : {e:?} getlasterror={} class_registered={}",
                            mon.device,
                            attempt,
                            le.0,
                            CLASS_REGISTERED.get().is_some()
                        ));
                        if attempt == 7 {
                            panic!("CreateWindowExW(dock) failed after 8 attempts: {e:?}");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                }
            }
            hwnd
        };
        // Install the real message handling via subclassing (see the class
        // registration note for why the class itself gets a passthrough).
        let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, dock_proc as usize as isize);
        crate::logging::info(&format!(
            "subclass installed prev={prev:#x} readback={:#x}",
            GetWindowLongPtrW(hwnd, GWLP_WNDPROC)
        ));

        let win = Box::new(DockWin {
            hwnd: hwnd.0 as isize,
            app: app.clone(),
            mon: mon.clone(),
            dpi: mon.dpi,
            sc: crate::monitors::scale(mon.dpi),
            hdc_mem: HDC::default(),
            hbm: HBITMAP::default(),
            old_hbm: HGDIOBJ::default(),
            w: 0,
            h: 0,
            pix: std::ptr::null_mut(),
            bar_h: 0,
            headroom: 0,
            pad: 0.0,
            icon_base: 0.0,
            spacing: 0.0,
            arrow_zone: 0.0,
            refl_zone: 0.0,
            growth: 0.0,
            edge_top: false,
            appbar_edge: None,
            appbar_busy: false,
            rects: Vec::new(),
            base_centers: Vec::new(),
            overflow: false,
            max_scroll: 0.0,
            scroll: 0.0,
            scroll_target: 0.0,
            arrow_hover: 0,
            scales: Vec::new(),
            x_smooth: Vec::new(),
            bounce: Vec::new(),
            paths: Vec::new(),
            tip_shown: false,
            mouse_in: false,
            cursor: (0, 0),
            hover_idx: None,
            hover_since: None,
            press_idx: None,
            drag: None,
            reorder_anim_until: Instant::now() - Duration::from_secs(1),
            timer_on: false,
            last_tick: Instant::now(),
            last_mon_sync: Instant::now(),
            text: Text::load(12.0 * crate::monitors::scale(mon.dpi)),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(win) as isize);
        app.dock_hwnds.lock().unwrap().push(hwnd.0 as isize);
        DragAcceptFiles(hwnd, true.into());
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_DROPFILES, MSGFLT_ALLOW, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Apply current settings (sizes, items, position) and draw.
        if let Some(w) = win_from(hwnd) {
            relayout(w);
            crate::dock::view::render(w);
        }
    }
}

pub fn win_from(hwnd: HWND) -> Option<&'static mut DockWin> {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if p == 0 {
            None
        } else {
            Some(&mut *(p as *mut DockWin))
        }
    }
}

fn from_isize(h: isize) -> HWND {
    HWND(h as *mut _)
}

pub unsafe extern "system" fn dock_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Unknown messages (including WM_NCCREATE/WM_CREATE) fall through to
    // DefWindowProc inside dock_proc_impl. Do NOT call DefWindowProc twice
    // for the same message — double-handling WM_NCCREATE/WM_CREATE makes
    // CreateWindowExW fail with NULL + GetLastError()=0.
    unsafe { dock_proc_impl(hwnd, msg, wparam, lparam) }
}

/// Creation-time window procedure: everything during CreateWindowExW only
/// ever needs DefWindowProc (see class registration note).
pub unsafe extern "system" fn creation_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn dock_proc_impl(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT { unsafe {
    let r = match msg {
        WM_MOUSEMOVE => on_mouse_move(hwnd, lparam),
        WM_MOUSELEAVE => {
            if let Some(w) = win_from(hwnd) {
                w.mouse_in = false;
                w.hover_idx = None;
                w.hover_since = None;
                w.press_idx = None;
                w.arrow_hover = 0;
                ensure_timer(w);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            on_button(hwnd, true, lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            on_button(hwnd, false, lparam);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            on_context_menu(hwnd, lparam);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            // Double click: always open a NEW instance of the app.
            if let Some(w) = win_from(hwnd) {
                let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                if let Some(idx) = crate::dock::view::hit_index(w, x as f32, y as f32) {
                    let path = w.app.settings.lock().unwrap().items.get(idx).map(|i| i.path.clone());
                    if let Some(path) = path {
                        crate::launch::open(&path);
                        if let Some(b) = w.bounce.get_mut(idx) {
                            *b = Some(Instant::now());
                        }
                        ensure_timer(w);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(w) = win_from(hwnd) {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                w.scroll_target = (w.scroll_target - delta as f32 * w.sc).clamp(0.0, w.max_scroll);
                ensure_timer(w);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => DefWindowProcW(hwnd, msg, wparam, lparam),
        WM_TIMER => {
            if wparam.0 == FRAME_TIMER {
                if let Some(w) = win_from(hwnd) {
                    tick(w);
                }
                LRESULT(0)
            } else {
                LRESULT(0)
            }
        }
        WM_PAINT => {
            // Layered windows paint via ULW; validate the region.
            let mut ps = PAINTSTRUCT::default();
            let _hdc = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            if let Some(w) = win_from(hwnd) {
                crate::dock::view::render(w);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(w) = win_from(hwnd) {
                resize_dib(w);
                crate::dock::view::render(w);
            }
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE => {
            if let Some(w) = win_from(hwnd) {
                w.app.refresh_monitors();
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(w) = win_from(hwnd) {
                w.app.refresh_monitors();
            }
            LRESULT(0)
        }
        m if m == WM_APP_ICON_READY => {
            if let Some(w) = win_from(hwnd) {
                ensure_timer(w);
                crate::dock::view::render(w);
            }
            LRESULT(0)
        }
        m if m == WM_APP_SETTINGS_CHANGED => {
            if let Some(w) = win_from(hwnd) {
                relayout(w);
                crate::dock::view::render(w);
            }
            LRESULT(0)
        }
        m if m == WM_APP_REPOSITION => {
            if let Some(w) = win_from(hwnd) {
                update_monitor(w);
                relayout(w);
            }
            LRESULT(0)
        }
        m if m == WM_APPBAR_CALLBACK => {
            // ABN_POSCHANGED: another appbar appeared/moved. Re-claim ours
            // asynchronously to avoid synchronous re-entry into SETPOS.
            if wparam.0 == ABN_POSCHANGED as usize {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_APPBAR_CALLBACK,
                    WPARAM(2),
                    LPARAM(0),
                );
            } else if wparam.0 == 2 {
                if let Some(w) = win_from(hwnd) {
                    unsafe {
                        // Only re-claim when something actually squeezed our
                        // rect; a plain re-SETPOS would notify the other
                        // appbars and ping-pong forever between monitors.
                        let edge_top = w.edge_top;
                        let desired = bar_rect_for(w);
                        let mut data = APPBARDATA {
                            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                            hWnd: hwnd,
                            uEdge: if edge_top { ABE_TOP } else { ABE_BOTTOM },
                            rc: desired,
                            ..Default::default()
                        };
                        SHAppBarMessage(ABM_QUERYPOS, &mut data);
                        if data.rc != desired {
                            appbar_setpos(w, hwnd, edge_top, desired);
                        }
                        let _ = (edge_top, desired);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            on_drop(hwnd, wparam);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(w) = win_from(hwnd) {
                if w.appbar_edge.is_some() {
                    unsafe { appbar_remove(hwnd) };
                }
                let id = w.hwnd;
                w.app.dock_hwnds.lock().unwrap().retain(|&x| x != id);
                let empty = w.app.dock_hwnds.lock().unwrap().is_empty();
                drop(Box::from_raw(w as *mut DockWin));
                if empty {
                    PostQuitMessage(0);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    r
}}

// ---- AppBar (work-area reservation, taskbar-like behavior) ---------------

// Registry spot for the hwnds whose AppBar claims the previous process made.
// On startup we ABM_REMOVE them so a force-killed run (taskkill/crash, where
// WM_DESTROY never ran appbar_remove) doesn't leave ghost reservations that
// stack a new strip on every restart until the shell gets around to reaping.
const APPBAR_REG_KEY: PCWSTR = windows::core::w!("Software\\OpenDock");
const APPBAR_HWND_VALUES: [PCWSTR; 2] = [
    windows::core::w!("AppBarHwnd1"),
    windows::core::w!("AppBarHwnd2"),
];

/// Best-effort cleanup of the previous run's AppBar claims.
pub fn sweep_prev_appbars() {
    unsafe {
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
            KEY_QUERY_VALUE, KEY_SET_VALUE, RRF_RT_REG_DWORD,
        };
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            APPBAR_REG_KEY,
            Some(0),
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut hkey,
        ) != windows::Win32::Foundation::ERROR_SUCCESS
        {
            return;
        }
        for name in APPBAR_HWND_VALUES {
            let mut val: u32 = 0;
            let mut size = 4u32;
            if RegGetValueW(
                hkey,
                PCWSTR::null(),
                name,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut val as *mut u32 as *mut _),
                Some(&mut size),
            ) == windows::Win32::Foundation::ERROR_SUCCESS
                && val != 0
            {
                let mut data = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: HWND(val as *mut _),
                    ..Default::default()
                };
                SHAppBarMessage(ABM_REMOVE, &mut data);
                let _ = RegDeleteValueW(hkey, name);
            }
        }
        let _ = RegCloseKey(hkey);
    }
}

fn save_appbar_hwnd(slot: usize, hwnd: isize) {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    };
    unsafe {
        // Ensure the key exists.
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            APPBAR_REG_KEY,
            Some(0),
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &mut hkey,
        ) != windows::Win32::Foundation::ERROR_SUCCESS
        {
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                APPBAR_REG_KEY,
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            ) != windows::Win32::Foundation::ERROR_SUCCESS
            {
                return;
            }
        }
        if slot < APPBAR_HWND_VALUES.len() {
            let _ = RegSetValueExW(
                hkey,
                APPBAR_HWND_VALUES[slot],
                Some(0),
                REG_DWORD,
                Some(&(hwnd as u32).to_le_bytes()),
            );
        }
        let _ = RegCloseKey(hkey);
    }
}

/// Claim the bar strip on the current monitor edge so maximized windows stop
/// above the dock instead of sliding under it.
fn bar_rect_for(win: &DockWin) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(from_isize(win.hwnd), &mut r);
    }
    let bar_h = win.bar_h;
    if win.edge_top {
        RECT { left: r.left, top: r.top, right: r.right, bottom: r.top + bar_h }
    } else {
        RECT { left: r.left, top: r.bottom - bar_h, right: r.right, bottom: r.bottom }
    }
}

/// Claim (or refresh) the bar reservation. `desired` is the bar rect we
/// want; returns the rect the system actually assigned (it sits above the
/// taskbar).
unsafe fn appbar_ensure(win: &mut DockWin, desired: RECT) -> Option<RECT> {
    let hwnd = from_isize(win.hwnd);
    let edge_top = win.edge_top;
    match win.appbar_edge {
        Some(e) if e == edge_top => Some(appbar_setpos(win, hwnd, edge_top, desired)),
        maybe => {
            if maybe.is_some() {
                appbar_remove(hwnd);
            }
            let mut data = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                uCallbackMessage: WM_APPBAR_CALLBACK,
                ..Default::default()
            };
            let new_r = SHAppBarMessage(ABM_NEW, &mut data);
            crate::logging::info(&format!(
                "appbar ABM_NEW {} -> {:#x}",
                win.mon.device, new_r
            ));
            if new_r != 0 {
                use std::sync::atomic::{AtomicUsize, Ordering};
                static SLOT: AtomicUsize = AtomicUsize::new(0);
                save_appbar_hwnd(SLOT.fetch_add(1, Ordering::Relaxed), win.hwnd);
            }
            let rc = appbar_setpos(win, hwnd, edge_top, desired);
            win.appbar_edge = Some(edge_top);
            Some(rc)
        }
    }
}

unsafe fn appbar_setpos(win: &mut DockWin, hwnd: HWND, edge_top: bool, rc: RECT) -> RECT {
    if win.appbar_busy {
        return rc;
    }
    win.appbar_busy = true;
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: if edge_top { ABE_TOP } else { ABE_BOTTOM },
        rc,
        ..Default::default()
    };
    let q = SHAppBarMessage(ABM_QUERYPOS, &mut data);
    let s = SHAppBarMessage(ABM_SETPOS, &mut data);
    win.appbar_busy = false;
    crate::logging::info(&format!(
        "appbar {} edge={} query={q} set={s} want=({},{})-({},{}) got=({},{})-({},{})",
        win.mon.device,
        if edge_top { "top" } else { "bottom" },
        rc.left, rc.top, rc.right, rc.bottom,
        data.rc.left, data.rc.top, data.rc.right, data.rc.bottom,
    ));
    data.rc
}

unsafe fn appbar_remove(hwnd: HWND) {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    SHAppBarMessage(ABM_REMOVE, &mut data);
}

fn on_mouse_move(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    unsafe {
    if let Some(w) = win_from(hwnd) {
        let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        w.cursor = (x, y);
        if !w.mouse_in {
            w.mouse_in = true;
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
        }
        // Hover state (tooltip/magnify target) and the hover sound are both
        // derived from the cursor in tick(), sampled every frame.
        ensure_timer(w);
    }
    LRESULT(0)
    }
}

fn on_button(hwnd: HWND, down: bool, lparam: LPARAM) {
    unsafe {
    if let Some(w) = win_from(hwnd) {
        let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        if down {
            if let Some(idx) = crate::dock::view::hit_index(w, x as f32, y as f32) {
                let rect = w.rects.get(idx).copied().unwrap_or((0.0, 0.0, 0.0, 0.0));
                w.press_idx = Some(idx);
                w.drag = Some(DragState {
                    idx,
                    grab_dx: x as f32 - rect.0,
                    moved: false,
                    start_x: x,
                });
                unsafe {
                    SetCapture(hwnd);
                }
            }
        } else {
            let drag = w.drag.take();
            let pressed = w.press_idx.take();
            unsafe {
                let _ = ReleaseCapture();
            }
            if let Some(d) = drag {
                if d.moved {
                    // Reorder finished: persist the new order.
                    w.app.save();
                } else if Some(d.idx) == pressed {
                    // Plain click: activate a running window, or launch.
                    let path = w.app.settings.lock().unwrap().items.get(d.idx).map(|i| i.path.clone());
                    if let Some(path) = path {
                        if let Some(b) = w.bounce.get_mut(d.idx) {
                            if b.is_none() {
                                *b = Some(Instant::now());
                            }
                        }
                        crate::launch::activate_or_launch(&path);
                    }
                }
            }
            ensure_timer(w);
        }
    }
    }
}

fn on_context_menu(hwnd: HWND, lparam: LPARAM) {
    crate::logging::info("arm: WM_RBUTTONUP context menu");
    unsafe {
    if let Some(w) = win_from(hwnd) {
        let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        let idx = crate::dock::view::hit_index(w, x as f32, y as f32);
        unsafe {
            let Some(menu) = CreatePopupMenu().ok() else { return };
            if let Some(_i) = idx {
                let _ = AppendMenuW(menu, MF_STRING, 102usize, windows::core::w!("打开(&O)"));
                let _ = AppendMenuW(menu, MF_STRING, 103usize, windows::core::w!("打开所在位置"));
                let is_program = w
                    .app
                    .settings
                    .lock()
                    .unwrap()
                    .items
                    .get(idx.unwrap_or(usize::MAX))
                    .map(|i| {
                        let p = i.path.to_ascii_lowercase();
                        p.ends_with(".exe") || p.ends_with(".lnk")
                    })
                    .unwrap_or(false);
                if is_program {
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        105usize,
                        windows::core::w!("打开新窗口(&N)"),
                    );
                }
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0usize, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, 104usize, windows::core::w!("从 Dock 移除"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0usize, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, 100usize, windows::core::w!("设置…"));
                let _ = AppendMenuW(menu, MF_STRING, 101usize, windows::core::w!("退出"));
            } else {
                let _ = AppendMenuW(menu, MF_STRING, 100usize, windows::core::w!("设置…"));
                let _ = AppendMenuW(menu, MF_STRING, 101usize, windows::core::w!("退出"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0usize, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, 101usize, windows::core::w!("退出"));
            }
            let mut pt = POINT { x, y };
            let _ = ClientToScreen(hwnd, &mut pt);
            // Robust foreground acquisition: a background thread can't set
            // foreground outright, so attach to the foreground thread first.
            unsafe {
                let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
                let mut fg_pid = 0u32;
                let fg_tid = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                let cur_tid = windows::Win32::System::Threading::GetCurrentThreadId();
                let _ = windows::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, true);
                SetForegroundWindow(hwnd);
                let _ = windows::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, false);
            }
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            match id.0 as u32 {
                _ if (id.0 as u32) == 100 => crate::settings::open(w.app.clone()),
                _ if (id.0 as u32) == 101 => {
                    w.app.save();
                    PostQuitMessage(0);
                }
                _ if (id.0 as u32) == 102 => {
                    let path = w.app.settings.lock().unwrap().items.get(idx.unwrap_or(0)).map(|i| i.path.clone());
                    if let Some(path) = path {
                        if let Some(b) = w.bounce.get_mut(idx.unwrap_or(0)) {
                            *b = Some(Instant::now());
                        }
                        crate::launch::open(&path);
                        ensure_timer(w);
                    }
                }
                _ if (id.0 as u32) == 103 => {
                    let path = w.app.settings.lock().unwrap().items.get(idx.unwrap_or(0)).map(|i| i.path.clone());
                    if let Some(p) = path {
                        let parent = std::path::Path::new(&p)
                            .parent()
                            .map(|d| d.to_path_buf())
                            .unwrap_or_default();
                        if parent.exists() {
                            crate::launch::open(&parent.to_string_lossy());
                        } else {
                            crate::launch::open(&p);
                        }
                    }
                }
                _ if (id.0 as u32) == 105 => {
                    let path = w.app.settings.lock().unwrap().items.get(idx.unwrap_or(0)).map(|i| i.path.clone());
                    if let Some(path) = path {
                        if let Some(b) = w.bounce.get_mut(idx.unwrap_or(0)) {
                            *b = Some(Instant::now());
                        }
                        crate::launch::open(&path);
                        ensure_timer(w);
                    }
                }
                _ if (id.0 as u32) == 104 => {
                    if let Some(i) = idx {
                        w.app.settings.lock().unwrap().items.remove(i);
                        w.app.save();
                        w.app.broadcast_settings_changed();
                    }
                }
                _ => {}
            }
        }
        ensure_timer(w);
    }
    }
}

fn on_drop(hwnd: HWND, wparam: WPARAM) {
    unsafe {
    if let Some(w) = win_from(hwnd) {
        let hdrop = HDROP(wparam.0 as *mut _);
        unsafe {
            let count = DragQueryFileW(hdrop, 0xFFFFFFFFu32, None);
            let mut added = false;
            let mut buf = [0u16; 1024];
            for i in 0..count {
                let n = DragQueryFileW(hdrop, i, Some(&mut buf));
                if n == 0 {
                    continue;
                }
                let path = String::from_utf16_lossy(&buf[..n as usize]);
                if add_item(w, &path) {
                    added = true;
                }
            }
            DragFinish(hdrop);
            if added {
                w.app.save();
                w.app.broadcast_settings_changed();
            }
        }
    }
    }
}

fn add_item(w: &mut DockWin, path: &str) -> bool {
    let p = path.trim().trim_matches('"');
    if p.is_empty() {
        return false;
    }
    let meta = match std::fs::metadata(p) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let is_prog = p.to_ascii_lowercase().ends_with(".exe") || p.to_ascii_lowercase().ends_with(".lnk");
    if !(is_prog || meta.is_dir()) {
        return false;
    }
    let mut settings = w.app.settings.lock().unwrap();
    if settings.items.iter().any(|i| i.path.eq_ignore_ascii_case(p)) {
        return false;
    }
    settings.items.push(crate::config::ItemCfg {
        path: p.to_string(),
        label: crate::util::label_from_path(p),
    });
    true
}

// ---- layout / animation -------------------------------------------------

pub fn update_monitor(w: &mut DockWin) {
    let mons = w.app.mons.lock().unwrap().clone();
    if let Some(m) = mons.iter().find(|m| m.device.eq_ignore_ascii_case(&w.mon.device)) {
        w.mon = m.clone();
        let old_dpi = w.dpi;
        w.dpi = m.dpi;
        w.sc = crate::monitors::scale(m.dpi);
        if old_dpi != w.dpi {
            w.text.set_size(12.0 * w.sc);
        }
    }
}

/// Re-read settings, resize + reposition the window, rebuild anim state.
pub fn relayout(win: &mut DockWin) {
    unsafe { relayout_impl(win) }
}

unsafe fn relayout_impl(win: &mut DockWin) {
    let settings = win.app.settings.lock().unwrap().clone();
    let n = settings.items.len();
    let g = crate::dock::view::geometry(&settings, &win.mon, n);

    win.edge_top = settings.position.edge == "top";
    win.bar_h = g.bar_h;
    win.headroom = g.headroom;
    win.pad = g.pad;
    win.icon_base = g.icon;
    win.spacing = g.spacing;
    win.arrow_zone = g.arrow;
    win.refl_zone = g.refl_zone;
    win.growth = g.growth;

    let reserve = settings.position.reserve_work_area;
    let margin_px = (settings.position.margin as f32 * win.sc).round() as i32;
    unsafe {
        if reserve {
            // Claim a strip touching the current work-area edge (the AppBar
            // system rejects/clips rects overlapping the taskbar or floating
            // above the edge), sized bar_h + margin so the reservation top
            // equals the dock's top edge. The window then sits at the TOP of
            // the claimed strip, leaving the margin gap below it — margin
            // keeps working while reserve is on.
            let strip_h = g.bar_h + margin_px;
            let desired = if win.edge_top {
                RECT {
                    left: win.mon.rc_work.left,
                    top: win.mon.rc_work.top,
                    right: win.mon.rc_work.right,
                    bottom: win.mon.rc_work.top + strip_h,
                }
            } else {
                RECT {
                    left: win.mon.rc_work.left,
                    top: win.mon.rc_work.bottom - strip_h,
                    right: win.mon.rc_work.right,
                    bottom: win.mon.rc_work.bottom,
                }
            };
            let claimed = appbar_ensure(win, desired);
            if let Some(rc) = claimed {
                let final_y = if win.edge_top {
                    rc.top + margin_px
                } else {
                    rc.bottom - margin_px - g.height
                };
                let _ = SetWindowPos(
                    from_isize(win.hwnd),
                    None,
                    g.x,
                    final_y,
                    g.width,
                    g.height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        } else {
            if win.appbar_edge.is_some() {
                appbar_remove(from_isize(win.hwnd));
                win.appbar_edge = None;
            }
            if g.width != win.w
                || g.height != win.h
                || g.x != cur_x(win)
                || g.y != cur_y(win)
            {
                let _ = SetWindowPos(
                    from_isize(win.hwnd),
                    None,
                    g.x,
                    g.y,
                    g.width,
                    g.height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }

    // Preserve per-item animation state by path identity.
    let new_paths: Vec<String> = settings.items.iter().map(|i| i.path.clone()).collect();
    let mut scales = Vec::with_capacity(n);
    let mut x_smooth = Vec::with_capacity(n);
    let mut bounce = Vec::with_capacity(n);
    for p in &new_paths {
        if let Some(old) = win.paths.iter().position(|o| o == p) {
            scales.push(win.scales.get(old).copied().unwrap_or(1.0));
            x_smooth.push(win.x_smooth.get(old).copied().unwrap_or(0.0));
            bounce.push(win.bounce.get(old).copied().flatten());
        } else {
            scales.push(1.0);
            x_smooth.push(-1.0); // triggers a settle-in
            bounce.push(None);
        }
    }
    win.scales = scales;
    win.x_smooth = x_smooth;
    win.bounce = bounce;
    win.paths = new_paths;
    win.scroll = win.scroll.min(g.max_scroll_hint());
    win.scroll_target = win.scroll_target.min(g.max_scroll_hint());
    if n == 0 {
        win.scroll = 0.0;
        win.scroll_target = 0.0;
    }
    if win.w != g.width || win.h != g.height {
        resize_dib(win);
    }
    // Icons may need requesting.
    for item in &settings.items {
        crate::icons::request(&item.path);
    }
    ensure_timer(win);
}

fn cur_x(w: &DockWin) -> i32 {
    let mut r = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(from_isize(w.hwnd), &mut r);
    }
    r.left
}

fn cur_y(w: &DockWin) -> i32 {
    let mut r = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(from_isize(w.hwnd), &mut r);
    }
    r.top
}



pub fn resize_dib(win: &mut DockWin) {
    unsafe {
        let mut rect = RECT::default();
        let _ = GetClientRect(from_isize(win.hwnd), &mut rect);
        let cw = rect.right - rect.left;
        let ch = rect.bottom - rect.top;
        if cw == win.w && ch == win.h && !win.pix.is_null() {
            return;
        }
        if !win.hbm.is_invalid() {
            let _ = SelectObject(win.hdc_mem, win.old_hbm);
            let _ = DeleteObject(win.hbm.into());
        }
        let hwnd = from_isize(win.hwnd);
        let hdc_screen = GetDC(Some(hwnd));
        let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = cw;
        bmi.bmiHeader.biHeight = -ch;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        bmi.bmiHeader.biSizeImage = (cw * ch * 4) as u32;
        let mut ppv: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm) = CreateDIBSection(Some(hdc_mem), &bmi, DIB_RGB_COLORS, &mut ppv, None, 0)
        else {
            let _ = ReleaseDC(Some(hwnd), hdc_screen);
            return;
        };
        let old = SelectObject(hdc_mem, hbm.into());
        let _ = ReleaseDC(Some(hwnd), hdc_screen);
        win.hdc_mem = hdc_mem;
        win.hbm = hbm;
        win.old_hbm = old;
        win.w = cw;
        win.h = ch;
        win.pix = ppv as *mut u8;
    }
}

pub fn ensure_timer(win: &mut DockWin) {
    if !win.timer_on {
        win.timer_on = true;
        win.last_tick = Instant::now();
        unsafe {
            // Raise the system timer resolution so the animation clock is
            // smooth (default ~15.6ms granularity makes frames stutter).
            let _ = windows::Win32::Media::timeBeginPeriod(1);
            SetTimer(Some(from_isize(win.hwnd)), FRAME_TIMER, FRAME_MS, None);
        }
    }
}



fn kill_timer(win: &mut DockWin) {
    win.timer_on = false;
    win.tip_shown = false;
    unsafe {
        let _ = KillTimer(Some(from_isize(win.hwnd)), FRAME_TIMER);
        let _ = windows::Win32::Media::timeEndPeriod(1);
    }
}

/// 16ms tick: advance animations, decide whether a redraw is needed.
fn tick(win: &mut DockWin) {
    unsafe { tick_impl(win) }
}

unsafe fn tick_impl(win: &mut DockWin) {
    let now = Instant::now();
    let dt = now.duration_since(win.last_tick).as_secs_f32().min(0.1);
    win.last_tick = now;
    let settings = win.app.settings.lock().unwrap().clone();

    // Topology self-heal: WM_DISPLAYCHANGE during a wake/RDP-reconnect storm
    // can carry a TRANSIENT layout (taskbar not yet back, mode mid-switch),
    // and after things settle no further broadcast arrives — the dock would
    // then position by that stale snapshot forever. Re-enumerate every 10s
    // and re-sync the docks whenever reality differs from our cached view.
    if win.last_mon_sync.elapsed() >= Duration::from_secs(10) {
        win.last_mon_sync = now;
        let fresh = crate::monitors::enumerate();
        let drifted = {
            let cached = win.app.mons.lock().unwrap();
            cached.len() != fresh.len()
                || cached.iter().zip(fresh.iter()).any(|(a, b)| {
                    a.device != b.device
                        || a.rc_monitor != b.rc_monitor
                        || a.rc_work != b.rc_work
                        || a.dpi != b.dpi
                })
        };
        if drifted {
            crate::logging::info("monitor topology drift; re-syncing docks");
            win.app.refresh_monitors();
            ensure_timer(win);
            return; // dock windows may have been created/destroyed; next tick continues
        }
    }

    // Layout targets from the current cursor & scales.
    let cursor_x = if win.mouse_in { Some(win.cursor.0 as f32) } else { None };
    crate::dock::view::update_arrow_hover(win);
    crate::dock::view::update_layout(win, &settings, cursor_x);

    // Hover sound + discrete hover state, sampled every frame: the queue
    // coalesces WM_MOUSEMOVE, so the icon-under-cursor (hit test) is
    // re-derived here at 60fps. When the hovered icon changes to a new one,
    // play once (MCI `play from 0` interrupts the still-playing sound —
    // exactly the interrupt-previous semantics). Per-icon flags would
    // double-fire because the magnify radius spans several neighbours; the
    // discrete hit test matches what the user perceives as "arrived at the
    // icon" (it is also the click/tooltip target).
    let hover = if win.mouse_in {
        crate::dock::view::hit_index(win, win.cursor.0 as f32, win.cursor.1 as f32)
    } else {
        None
    };
    if win.mouse_in && hover != win.hover_idx {
        if hover.is_some() {
            crate::sound::play();
        }
        win.hover_idx = hover;
        win.hover_since = hover.map(|_| now);
        win.tip_shown = false;
    } else if !win.mouse_in && win.hover_idx.is_some() {
        win.hover_idx = None;
        win.hover_since = None;
    }

    let mut need_frame = false;

    // Drag reorder: swap items live so the dragged icon slides between its
    // neighbours (order changes propagate to every dock via broadcast).
    if win.drag.is_some() && win.mouse_in {
        let cx = win.cursor.0 as f32;
        let (old_idx, start_x, grab_moved) = {
            let d = win.drag.as_ref().unwrap();
            (d.idx, d.start_x, d.moved)
        };
        let mut target = old_idx;
        for (i, r) in win.rects.iter().enumerate() {
            if cx < r.0 + r.2 * 0.5 {
                target = i;
                break;
            }
            target = i;
        }
        let moved_now = grab_moved || (cx - start_x as f32).abs() > 6.0 * win.sc;
        if let Some(d) = win.drag.as_mut() {
            d.moved = moved_now;
        }
        if moved_now && target != old_idx && target < win.rects.len() {
            {
                let mut st = win.app.settings.lock().unwrap();
                if old_idx < st.items.len() {
                    let item = st.items.remove(old_idx);
                    let t = target.min(st.items.len());
                    st.items.insert(t, item);
                }
            }
            win.app.broadcast_settings_changed();
            // Re-derive local anim arrays for the new order (preserves
            // per-icon state by path), then keep dragging.
            relayout(win);
            if let Some(d) = win.drag.as_mut() {
                d.idx = target;
            }
            win.reorder_anim_until = now + Duration::from_millis(350);
            need_frame = true;
        }
    }

    // Arrow hover scrolling.
    if win.overflow && win.mouse_in && win.arrow_hover != 0 {
        let speed = settings.animation.scroll_speed as f32 * win.sc;
        win.scroll = (win.scroll + win.arrow_hover as f32 * speed * dt).clamp(0.0, win.max_scroll);
        win.scroll_target = win.scroll;
        need_frame = true;
    }
    // Smooth scroll toward the wheel target.
    let ds = win.scroll_target - win.scroll;
    if ds.abs() > 0.5 {
        win.scroll += ds * (dt * 14.0).min(1.0);
        need_frame = true;
    }

    // Magnification targets.
    let mag = settings.animation.magnify_scale;
    let radius = win.icon_base * 2.2;
    let tau = settings.animation.magnify_duration_ms as f32 / 4000.0; // ~98% at duration
    let bounce_h = settings.animation.bounce_height as f32 * win.sc;
    let bounce_t = settings.animation.bounce_duration_ms as f32 / 1000.0;
    let dir: f32 = if win.edge_top { 1.0 } else { -1.0 };

    for i in 0..win.scales.len().min(settings.items.len()) {
        let mut target = 1.0f32;
        if let Some(cx) = cursor_x {
            if mag > 1.0 {
                if let Some(rect) = win.base_centers.get(i) {
                    target = crate::dock::layout::magnify_target((cx - *rect).abs(), radius, mag);
                }
            }
        }
        if win.drag.is_some() && win.drag.as_ref().unwrap().idx == i {
            // slightly shrunk while dragging
            target = target.min(1.08);
        } else if win.press_idx == Some(i) && win.drag.as_ref().map(|d| !d.moved).unwrap_or(true) {
            target *= 0.92;
        }
        let cur = win.scales[i];
        let next = cur + (target - cur) * (1.0 - (-dt / tau.max(0.001)).exp());
        if (next - target).abs() > 0.002 {
            need_frame = true;
        }
        win.scales[i] = next;

        // x smoothing: track the layout tightly (no jelly while hovering);
        // the exponential slide only runs for drag-reorder animations.
        if let Some(rect) = win.rects.get(i) {
            if !(win.drag.as_ref().map(|d| d.idx == i).unwrap_or(false)) {
                let tx = rect.0;
                let c = win.x_smooth[i];
                let nx = if c < 0.0 {
                    tx
                } else if now < win.reorder_anim_until {
                    c + (tx - c) * (dt * 14.0).min(1.0)
                } else {
                    tx
                };
                if (nx - tx).abs() > 0.4 {
                    need_frame = true;
                }
                win.x_smooth[i] = nx;
            }
        }

        // Bounce.
        if let Some(Some(start)) = win.bounce.get(i).copied() {
            let t = now.duration_since(start).as_secs_f32() / bounce_t.max(0.01);
            if t >= 1.0 {
                win.bounce[i] = None;
            }
            need_frame = true;
            let _ = dir;
            let _ = bounce_h;
        }
    }

    // Tooltip transitions.
    let want_tip = win.mouse_in
        && win.hover_idx.is_some()
        && win.drag.is_none()
        && win
            .hover_since
            .map(|s| now.duration_since(s) >= Duration::from_millis(HOVER_TOOLTIP_MS))
            .unwrap_or(false);
    if want_tip != win.tip_shown {
        win.tip_shown = want_tip;
        need_frame = true;
    }
    if win.drag.is_some() {
        need_frame = true;
    }

    if need_frame {
        crate::dock::view::render(win);
        ensure_timer(win);
    } else if !win.mouse_in {
        kill_timer(win);
    }
}

// present() used by view.rs
pub(crate) fn present(win: &mut DockWin) {
    unsafe {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE {
            cx: win.w,
            cy: win.h,
        };
        let hwnd = from_isize(win.hwnd);
        let hdc_screen = GetDC(Some(hwnd));
        let _r = UpdateLayeredWindow(
            hwnd,
            Some(hdc_screen),
            None,
            Some(&size),
            Some(win.hdc_mem),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = ReleaseDC(Some(hwnd), hdc_screen);
    }
}

// used by app.rs refresh_monitors
pub fn win_from_isize(h: isize) -> Option<&'static mut DockWin> {
    win_from(HWND(h as *mut _))
}
