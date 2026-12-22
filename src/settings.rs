//! Settings window: WeChat-style layout — left navigation sidebar, right
//! content rows (label left / control right) with hairline dividers.
//! Text is drawn with GDI (ClearType-grade hinting) straight onto the DIB,
//! so it renders exactly as crisp as native windows.

use crate::app::AppArc;
use crate::config::{ItemCfg, Settings};
use crate::gfx::canvas::Canvas;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DeleteObject, EndPaint, GetDC, GetTextExtentPoint32W, HBITMAP, HDC, HGDIOBJ, HFONT,
    InvalidateRect, ReleaseDC, SelectObject, SRCCOPY, SetBkMode, SetTextColor, TextOutW,
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DIB_RGB_COLORS, DEFAULT_CHARSET, FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, CS_HREDRAW, CS_VREDRAW, DefWindowProcW,
    DestroyMenu, GetWindowLongPtrW, GWLP_USERDATA, IDC_ARROW, KillTimer, LoadCursorW,
    MF_STRING, PostMessageW, RegisterClassW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_CLOSE, WM_DESTROY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_PAINT, WM_SIZE, WM_TIMER,
    WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

fn class_name() -> String {
    format!("OpenDockSettings-{}", std::process::id())
}
const SAVE_TIMER: usize = 2;
const SAVE_DEBOUNCE_MS: u32 = 400;
const FACE: PCWSTR = windows::core::w!("Microsoft YaHei UI");

// Widget ids.
const W_BG_SWATCH: u32 = 100;
const W_R: u32 = 110;
const W_G: u32 = 111;
const W_B: u32 = 112;
const W_OPACITY: u32 = 113;
const W_RADIUS: u32 = 114;
const W_HEIGHT: u32 = 115;
const W_ICON: u32 = 116;
const W_SPACING: u32 = 117;
const W_REFL: u32 = 118;
const W_REFL_A: u32 = 119;
const W_MONITOR: u32 = 120;
const W_EDGE: u32 = 121;
const W_ALIGN: u32 = 122;
const W_MARGIN: u32 = 123;
const W_MAXW: u32 = 124;
const W_MAG: u32 = 125;
const W_MAGT: u32 = 126;
const W_BOUNCE_H: u32 = 127;
const W_BOUNCE_T: u32 = 128;
const W_SCROLL: u32 = 129;
const W_AUTOSTART: u32 = 130;
const W_ADD: u32 = 131;
const W_RESET: u32 = 132;
const W_CLOSE: u32 = 133;
const W_RESERVE: u32 = 134;

const TABS: [&str; 5] = ["外观", "位置", "动画", "程序", "其他"];

/// Named colors (RGB). GDI text consumes RGB directly; canvas fills convert
/// to BGRA via `bgra()`.
mod col {
    pub const PAGE_BG: (u8, u8, u8) = (24, 24, 26);
    pub const SIDEBAR_BG: (u8, u8, u8) = (31, 31, 33);
    pub const SIDEBAR_ACTIVE: (u8, u8, u8) = (64, 140, 255);
    pub const ROW_HOVER: (u8, u8, u8) = (40, 40, 44);
    pub const TEXT: (u8, u8, u8) = (232, 232, 236);
    pub const TEXT_DIM: (u8, u8, u8) = (150, 150, 158);
    pub const ACCENT: (u8, u8, u8) = (64, 140, 255);
    pub const TRACK: (u8, u8, u8) = (58, 58, 62);
    pub const BTN_BG: (u8, u8, u8) = (52, 52, 56);
}

fn colorref(c: (u8, u8, u8)) -> COLORREF {
    COLORREF(c.0 as u32 | ((c.1 as u32) << 8) | ((c.2 as u32) << 16))
}

fn bgra(c: (u8, u8, u8)) -> [u8; 4] {
    [c.2, c.1, c.0, 255]
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Fonts {
    reg: HFONT,
    bold: HFONT,
}

impl Fonts {
    unsafe fn new(px: i32) -> Fonts {
        let mk = |weight: u32| -> HFONT {
            CreateFontW(
                -px,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                FACE,
            )
        };
        Fonts {
            reg: mk(FW_NORMAL.0),
            bold: mk(FW_BOLD.0),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.reg.into());
            let _ = DeleteObject(self.bold.into());
        }
    }
}

#[derive(Clone)]
enum Widget {
    Slider {
        id: u32,
        label: String,
        frac: f32,
        value_text: String,
        rect: (i32, i32, i32, i32), // control zone (right part of the row)
    },
    Swatch(u32, (i32, i32, i32, i32), [u8; 3], bool),
    Value {
        id: u32,
        label: String,
        text: String,
        row: (i32, i32, i32, i32),
        combo: (i32, i32, i32, i32),
    },
    Check {
        id: u32,
        label: String,
        row: (i32, i32, i32, i32),
        toggle: (i32, i32, i32, i32),
        on: bool,
    },
    ItemRow(usize, (i32, i32, i32, i32), String, (i32, i32, i32, i32)),
    Button(u32, (i32, i32, i32, i32), String),
    Hint((i32, i32, i32, i32), String),
}

struct SettingsWin {
    app: AppArc,
    hwnd: isize,
    hdc_mem: HDC,
    hbm: HBITMAP,
    old_hbm: HGDIOBJ,
    w: i32,
    h: i32,
    pix: *mut u8,
    fonts: Fonts,
    font_px: f32,
    widgets: Vec<Widget>,
    scroll: f32,
    max_scroll: f32,
    content_h: i32,
    drag_slider: Option<u32>,
    last_mouse: (i32, i32),
    dirty: bool,
    active_tab: usize,
    nav_rects: Vec<(i32, i32, i32, i32)>,
    footer_btns: Vec<(u32, (i32, i32, i32, i32))>,
}

static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub fn open(app: AppArc) {
    if let Some(h) = *app.settings_hwnd.lock().unwrap() {
        unsafe {
            let _ = ShowWindow(HWND(h as *mut _), SW_SHOW);
            SetForegroundWindow(HWND(h as *mut _));
        }
        return;
    }
    unsafe {
        REGISTERED.get_or_init(|| {
            let hi = GetModuleHandleW(None).unwrap_or_default();
            let name = class_name();
            let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                hInstance: hi.into(),
                lpszClassName: PCWSTR(name_w.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        let hi = GetModuleHandleW(None).unwrap_or_default();
        let class_dyn = class_name();
        let class_w: Vec<u16> = class_dyn.encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            PCWSTR(class_w.as_ptr()),
            windows::core::w!("OpenDock 设置"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            200,
            200,
            None,
            None,
            Some(hi.into()),
            None,
        )
        .expect("CreateWindowExW(settings)");
        // Low-DPI screens get a readable floor on top of the DPI scale.
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        let base_px = ((15.0 * dpi as f32 / 96.0).max(17.0)).round() as i32;
        let eff = base_px as f32 / 15.0;
        let w = (860.0 * eff).round() as i32;
        let h = (620.0 * eff).round() as i32;
        let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
            hwnd,
            None,
            100,
            100,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let win = Box::new(SettingsWin {
            app: app.clone(),
            hwnd: hwnd.0 as isize,
            hdc_mem: HDC::default(),
            hbm: HBITMAP::default(),
            old_hbm: HGDIOBJ::default(),
            w: 0,
            h: 0,
            pix: std::ptr::null_mut(),
            fonts: Fonts::new(base_px),
            font_px: base_px as f32,
            widgets: Vec::new(),
            scroll: 0.0,
            max_scroll: 0.0,
            content_h: 0,
            drag_slider: None,
            last_mouse: (0, 0),
            dirty: false,
            active_tab: 0,
            nav_rects: Vec::new(),
            footer_btns: Vec::new(),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(win) as isize);
        *app.settings_hwnd.lock().unwrap() = Some(hwnd.0 as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
}

unsafe fn win_from(hwnd: HWND) -> Option<&'static mut SettingsWin> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if p == 0 {
        None
    } else {
        Some(&mut *(p as *mut SettingsWin))
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { wndproc_impl(hwnd, msg, wparam, lparam) }
}

unsafe fn wndproc_impl(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Some(w) = win_from(hwnd) {
                resize_dib(w);
                render(w);
                let _ = BitBlt(hdc, 0, 0, w.w, w.h, Some(w.hdc_mem), 0, 0, SRCCOPY);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(w) = win_from(hwnd) {
                resize_dib(w);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(w) = win_from(hwnd) {
                let (x, y) = coords(lparam);
                w.last_mouse = (x, y);
                on_press(w, x, y);
                let _ = SetCapture(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(w) = win_from(hwnd) {
                let (x, y) = coords(lparam);
                w.last_mouse = (x, y);
                if w.drag_slider.is_some() {
                    on_slider_drag(w, x, y);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(w) = win_from(hwnd) {
                w.drag_slider = None;
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(w) = win_from(hwnd) {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                w.scroll = (w.scroll - delta as f32 * 1.2).clamp(0.0, w.max_scroll);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == SAVE_TIMER {
                if let Some(w) = win_from(hwnd) {
                    let _ = KillTimer(Some(hwnd), SAVE_TIMER);
                    if w.dirty {
                        w.dirty = false;
                        w.app.save();
                    }
                }
                LRESULT(0)
            } else {
                LRESULT(0)
            }
        }
        m if m == crate::dock::win::WM_APP_SETTINGS_CHANGED => {
            if let Some(w) = win_from(hwnd) {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if let Some(w) = win_from(hwnd) {
                if w.dirty {
                    w.dirty = false;
                    w.app.save();
                }
            }
            DefWindowProcW(hwnd, WM_CLOSE, wparam, lparam)
        }
        WM_DESTROY => {
            if let Some(w) = win_from(hwnd) {
                *w.app.settings_hwnd.lock().unwrap() = None;
                drop(Box::from_raw(w as *mut SettingsWin));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn coords(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as u16 as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

unsafe fn resize_dib(w: &mut SettingsWin) {
    let hwnd = HWND(w.hwnd as *mut _);
    let mut rect = RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
    let cw = rect.right - rect.left;
    let ch = rect.bottom - rect.top;
    if cw == w.w && ch == w.h && !w.pix.is_null() {
        return;
    }
    if !w.hbm.is_invalid() {
        let _ = SelectObject(w.hdc_mem, w.old_hbm);
        let _ = DeleteObject(w.hbm.into());
    }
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
    let Ok(hbm) = CreateDIBSection(Some(hdc_mem), &bmi, DIB_RGB_COLORS, &mut ppv, None, 0) else {
        let _ = ReleaseDC(Some(hwnd), hdc_screen);
        return;
    };
    let _ = SelectObject(hdc_mem, hbm.into());
    SelectObject(hdc_mem, w.fonts.reg.into());
    let _ = ReleaseDC(Some(hwnd), hdc_screen);
    w.hdc_mem = hdc_mem;
    w.hbm = hbm;
    w.w = cw;
    w.h = ch;
    w.pix = ppv as *mut u8;
}

// GDI text helpers (RGB colors; ClearType/hinted by GDI).
impl SettingsWin {
    unsafe fn text(&self, x: i32, y: i32, s: &str, rgb: (u8, u8, u8), bold: bool) {
        let f: HFONT = if bold { self.fonts.bold } else { self.fonts.reg };
        SelectObject(self.hdc_mem, f.into());
        SetTextColor(self.hdc_mem, colorref(rgb));
        SetBkMode(self.hdc_mem, TRANSPARENT);
        let wstr = wide(s);
        let _ = TextOutW(self.hdc_mem, x, y, &wstr);
    }

    unsafe fn text_size(&self, s: &str, bold: bool) -> (i32, i32) {
        let f: HFONT = if bold { self.fonts.bold } else { self.fonts.reg };
        SelectObject(self.hdc_mem, f.into());
        let wstr = wide(s);
        let mut sz = SIZE { cx: 0, cy: 0 };
        let _ = GetTextExtentPoint32W(self.hdc_mem, &wstr, &mut sz);
        (sz.cx, sz.cy)
    }

    unsafe fn text_mid(&self, x: i32, cy: i32, s: &str, rgb: (u8, u8, u8), bold: bool) {
        let (_tw, th) = self.text_size(s, bold);
        self.text(x, cy - th / 2, s, rgb, bold);
    }

    unsafe fn text_right(&self, x_end: i32, cy: i32, s: &str, rgb: (u8, u8, u8), bold: bool) {
        let (tw, th) = self.text_size(s, bold);
        self.text(x_end - tw, cy - th / 2, s, rgb, bold);
    }
}

// ---- interaction ---------------------------------------------------------

fn on_press(w: &mut SettingsWin, x: i32, y: i32) {
    // Sidebar navigation first.
    for (i, r) in w.nav_rects.iter().enumerate() {
        if in_rect(*r, x, y) && w.active_tab != i {
            w.active_tab = i;
            w.scroll = 0.0;
            w.drag_slider = None;
            unsafe {
                let _ = InvalidateRect(Some(HWND(w.hwnd as *mut _)), None, false);
            }
            return;
        }
    }
    // Footer buttons.
    let footer = w.footer_btns.clone();
    for (id, rect) in footer {
        if in_rect(rect, x, y) {
            match id {
                W_RESET => {
                    let items = w.app.settings.lock().unwrap().items.clone();
                    *w.app.settings.lock().unwrap() = Settings::default();
                    w.app.settings.lock().unwrap().items = items;
                    crate::autostart::set(w.app.settings.lock().unwrap().general.auto_start);
                    mark_dirty(w);
                }
                W_CLOSE => unsafe {
                    let _ = PostMessageW(Some(HWND(w.hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                _ => {}
            }
            return;
        }
    }

    let widgets = w.widgets.clone();
    for wd in widgets {
        match wd {
            Widget::Slider { id, rect, .. } => {
                if in_rect(rect, x, y) {
                    w.drag_slider = Some(id);
                    on_slider_drag(w, x, y);
                    return;
                }
            }
            Widget::Swatch(id, rect, _, _) => {
                if in_rect(rect, x, y) {
                    apply_color(w, swatch_color(id));
                    return;
                }
            }
            Widget::Button(id, rect, _) => {
                if in_rect(rect, x, y) {
                    on_button(w, id);
                    return;
                }
            }
            Widget::Value { id, row, .. } => {
                if in_rect(row, x, y) {
                    popup_choice(w, id);
                    return;
                }
            }
            Widget::Check { id, row, .. } => {
                if in_rect(row, x, y) {
                    match id {
                        W_AUTOSTART => {
                            let on = !w.app.settings.lock().unwrap().general.auto_start;
                            w.app.settings.lock().unwrap().general.auto_start = on;
                            crate::autostart::set(on);
                        }
                        W_RESERVE => {
                            let on = !w.app.settings.lock().unwrap().position.reserve_work_area;
                            w.app.settings.lock().unwrap().position.reserve_work_area = on;
                        }
                        _ => {}
                    }
                    mark_dirty(w);
                    return;
                }
            }
            Widget::ItemRow(idx, rect, _, btns) => {
                if in_rect(rect, x, y) {
                    let (ux, uy, ux2, uh) = btns;
                    let bw = (ux2 - ux - 8) / 3;
                    if y >= uy && y < uy + uh {
                        if x >= ux && x < ux + bw {
                            move_item(w, idx, -1);
                        } else if x >= ux + bw && x < ux + bw * 2 {
                            move_item(w, idx, 1);
                        } else if x >= ux + bw * 2 + 4 && x < ux + bw * 3 + 8 {
                            remove_item(w, idx);
                        }
                    }
                    return;
                }
            }
            _ => {}
        }
    }
}

fn on_slider_drag(w: &mut SettingsWin, x: i32, _y: i32) {
    let id = match w.drag_slider {
        Some(id) => id,
        None => return,
    };
    let widgets = w.widgets.clone();
    for wd in widgets {
        if let Widget::Slider { id: sid, rect, .. } = wd {
            if sid == id {
                let (rx, _ry, rw, _rh) = rect;
                let frac = ((x - rx) as f32 / rw.max(1) as f32).clamp(0.0, 1.0);
                apply_slider(w, id, frac);
                return;
            }
        }
    }
}

fn on_button(w: &mut SettingsWin, id: u32) {
    if id == W_ADD {
        let paths = pick_programs();
        if !paths.is_empty() {
            let mut added = false;
            {
                let mut s = w.app.settings.lock().unwrap();
                for p in paths {
                    if s.items.iter().any(|i| i.path.eq_ignore_ascii_case(&p)) {
                        continue;
                    }
                    s.items.push(ItemCfg {
                        path: p.clone(),
                        label: crate::util::label_from_path(&p),
                    });
                    crate::icons::request(&p);
                    added = true;
                }
            }
            if added {
                mark_dirty(w);
            }
        }
    }
}

fn move_item(w: &mut SettingsWin, idx: usize, dir: i32) {
    let mut s = w.app.settings.lock().unwrap();
    let n = s.items.len();
    let to = (idx as i32 + dir) as usize;
    if idx < n && to < n {
        let item = s.items.remove(idx);
        s.items.insert(to, item);
        drop(s);
        mark_dirty(w);
    }
}

fn remove_item(w: &mut SettingsWin, idx: usize) {
    let mut s = w.app.settings.lock().unwrap();
    if idx < s.items.len() {
        s.items.remove(idx);
        drop(s);
        mark_dirty(w);
    }
}

fn mark_dirty(w: &mut SettingsWin) {
    w.dirty = true;
    w.app.settings.lock().unwrap().clamp();
    w.app.broadcast_settings_changed();
    unsafe {
        SetTimer(Some(HWND(w.hwnd as *mut _)), SAVE_TIMER, SAVE_DEBOUNCE_MS, None);
        let _ = InvalidateRect(Some(HWND(w.hwnd as *mut _)), None, false);
    }
}

fn apply_slider(w: &mut SettingsWin, id: u32, frac: f32) {
    let mut s = w.app.settings.lock().unwrap();
    match id {
        W_OPACITY => s.appearance.background_opacity = 0.05 + frac * 0.95,
        W_R => set_bg(&mut s, 0, frac),
        W_G => set_bg(&mut s, 1, frac),
        W_B => set_bg(&mut s, 2, frac),
        W_RADIUS => s.appearance.corner_radius = (frac * 40.0).round() as i32,
        W_HEIGHT => s.appearance.dock_height = (32.0 + frac * 128.0).round() as i32,
        W_ICON => s.appearance.icon_size = (16.0 + frac * 80.0).round() as i32,
        W_SPACING => s.appearance.icon_spacing = (frac * 48.0).round() as i32,
        W_REFL => s.appearance.reflection_ratio = frac,
        W_REFL_A => s.appearance.reflection_opacity = frac,
        W_MARGIN => s.position.margin = (frac * 64.0).round() as i32,
        W_MAXW => s.position.max_width_ratio = 0.3 + frac * 0.65,
        W_MAG => s.animation.magnify_scale = 1.0 + frac * 1.5,
        W_MAGT => s.animation.magnify_duration_ms = (60.0 + frac * 540.0).round() as u32,
        W_BOUNCE_H => s.animation.bounce_height = (frac * 48.0).round() as i32,
        W_BOUNCE_T => s.animation.bounce_duration_ms = (100.0 + frac * 500.0).round() as u32,
        W_SCROLL => s.animation.scroll_speed = (60.0 + frac * 1940.0).round() as i32,
        _ => {}
    }
    drop(s);
    mark_dirty(w);
}

fn set_bg(s: &mut Settings, ch: usize, frac: f32) {
    let mut c = crate::util::parse_hex_color(&s.appearance.background_color).unwrap_or([30, 30, 46]);
    c[ch] = (frac * 255.0).round() as u8;
    s.appearance.background_color = crate::util::format_hex_color(c);
}

fn apply_color(w: &mut SettingsWin, c: [u8; 3]) {
    w.app.settings.lock().unwrap().appearance.background_color = crate::util::format_hex_color(c);
    mark_dirty(w);
}

fn swatch_color(id: u32) -> [u8; 3] {
    const SWATCHES: [[u8; 3]; 8] = [
        [30, 30, 46],
        [24, 24, 24],
        [240, 240, 242],
        [255, 255, 255],
        [38, 60, 90],
        [46, 90, 60],
        [96, 44, 44],
        [90, 60, 110],
    ];
    let i = ((id - W_BG_SWATCH) as usize).min(SWATCHES.len() - 1);
    SWATCHES[i]
}

fn popup_choice(w: &mut SettingsWin, id: u32) {
    unsafe {
        let hwnd = HWND(w.hwnd as *mut _);
        let Some(menu) = CreatePopupMenu().ok() else { return };
        let mut ids: Vec<u32> = Vec::new();
        let mut add = |text: String, id: u32| {
            let wstr = wide(&text);
            let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(wstr.as_ptr()));
            ids.push(id);
        };
        match id {
            W_MONITOR => {
                add("仅主屏".into(), 1);
                add("所有屏幕".into(), 2);
                let mons = w.app.mons.lock().unwrap().clone();
                for (i, m) in mons.iter().enumerate() {
                    add(
                        format!("{} ({})", m.device, if m.primary { "主" } else { "副" }),
                        10 + i as u32,
                    );
                }
            }
            W_EDGE => {
                add("底部".into(), 1);
                add("顶部".into(), 2);
            }
            W_ALIGN => {
                add("左".into(), 1);
                add("中".into(), 2);
                add("右".into(), 3);
            }
            _ => {
                let _ = DestroyMenu(menu);
                return;
            }
        }
        let mut pt = POINT {
            x: w.last_mouse.0,
            y: w.last_mouse.1,
        };
        let _ = ClientToScreen(hwnd, &mut pt);
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(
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
        let picked = picked.0 as u32;
        if picked == 0 {
            return;
        }
        {
            let mut s = w.app.settings.lock().unwrap();
            match id {
                W_MONITOR => match picked {
                    1 => s.position.monitor = "primary".into(),
                    2 => s.position.monitor = "all".into(),
                    n => {
                        let mons = w.app.mons.lock().unwrap().clone();
                        if let Some(m) = mons.get((n - 10) as usize) {
                            s.position.monitor = m.device.clone();
                        }
                    }
                },
                W_EDGE => s.position.edge = if picked == 1 { "bottom" } else { "top" }.into(),
                W_ALIGN => {
                    s.position.align = match picked {
                        1 => "left",
                        2 => "center",
                        _ => "right",
                    }
                    .into()
                }
                _ => {}
            }
        }
        mark_dirty(w);
    }
}

fn pick_programs() -> Vec<String> {
    use windows::core::Interface;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, COINIT_APARTMENTTHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(dialog): windows::core::Result<IFileOpenDialog> =
            CoCreateInstance(&FileOpenDialog, None, windows::Win32::System::Com::CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let _ = dialog.SetOptions(FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT);
        if dialog.Show(None).is_err() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Ok(results) = dialog.GetResults() {
            let count = results.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(item) = results.GetItemAt(i) {
                    if let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        let s = pwstr_to_string(name);
                        windows::Win32::System::Com::CoTaskMemFree(Some(name.as_ptr() as _));
                        if !s.is_empty() {
                            out.push(s);
                        }
                    }
                }
            }
        }
        out
    }
}

fn pwstr_to_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.as_ptr().offset(len as isize) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p.as_ptr(), len))
    }
}

// ---- rendering -----------------------------------------------------------

fn monitor_text(s: &Settings) -> String {
    match s.position.monitor.as_str() {
        "primary" => "仅主屏".into(),
        "all" => "所有屏幕".into(),
        other => format!("屏幕 {}", other),
    }
}

fn in_rect(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    let (rx, ry, rw, rh) = r;
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

struct Layout {
    fs: f32,
    pane_x: i32,
    row_w: i32,
    row_h: i32,
    content_top: i32,
    content_bottom: i32,
}

impl Layout {
    fn view_h(&self) -> i32 {
        self.content_bottom - self.content_top
    }
}

fn render(w: &mut SettingsWin) {
    if w.pix.is_null() || w.w <= 0 || w.h <= 0 {
        return;
    }
    let s = w.app.settings.lock().unwrap().clone();
    let canvas = &mut unsafe { Canvas::from_dib(w.w, w.h, w.pix) };
    let fs = w.sc_f();

    // Page + sidebar backgrounds.
    canvas.fill_round_rect((0, 0, w.w, w.h), 0, bgra(col::PAGE_BG), 1.0);
    let sidebar_w = (196.0 * fs).round() as i32;
    canvas.fill_round_rect((0, 0, sidebar_w, w.h), 0, bgra(col::SIDEBAR_BG), 1.0);

    // ---- Sidebar navigation (fixed) ----
    w.nav_rects.clear();
    let nav_item_h = (46.0 * fs).round() as i32;
    let nav_gap = (6.0 * fs).round() as i32;
    let nav_y0 = (14.0 * fs).round() as i32;
    for (i, t) in TABS.iter().enumerate() {
        let rect = (
            (8.0 * fs).round() as i32,
            nav_y0 + i as i32 * (nav_item_h + nav_gap),
            sidebar_w - (16.0 * fs).round() as i32,
            nav_item_h,
        );
        w.nav_rects.push(rect);
        let active = w.active_tab == i;
        if active {
            canvas.fill_round_rect(rect, (8.0 * fs).round() as i32, bgra(col::SIDEBAR_ACTIVE), 1.0);
        }
        unsafe {
            w.text_mid(
                rect.0 + (18.0 * fs).round() as i32,
                rect.1 + rect.3 / 2,
                t,
                if active { (255, 255, 255) } else { col::TEXT_DIM },
                false,
            );
        }
    }

    // ---- Right pane ----
    let lay = Layout {
        fs,
        pane_x: sidebar_w + (28.0 * fs).round() as i32,
        row_w: w.w - sidebar_w - (28.0 * fs).round() as i32 * 2,
        row_h: (48.0 * fs).round() as i32,
        content_top: (24.0 * fs).round() as i32,
        content_bottom: w.h - (60.0 * fs).round() as i32,
    };

    let mut widgets: Vec<Widget> = Vec::new();
    let mut y = lay.content_top - w.scroll.round() as i32;
    let mut divider_ys: Vec<i32> = Vec::new();

    macro_rules! section {
        ($t:expr) => {{
            y += (14.0 * fs).round() as i32;
            unsafe {
                w.text(lay.pane_x, y, $t, col::TEXT, true);
            }
            y += ((17.0 + 18.0) * fs).round() as i32;
        }};
    }
    macro_rules! row_slider {
        ($id:expr, $label:expr, $frac:expr, $vtext:expr, $last:expr) => {{
            let slider_x = lay.pane_x + (lay.row_w as f32 * 0.40).round() as i32;
            let slider_w = (lay.row_w as f32 * 0.38).round() as i32;
            widgets.push(Widget::Slider {
                id: $id,
                label: $label.to_string(),
                frac: $frac,
                value_text: $vtext,
                rect: (slider_x, y, slider_w, lay.row_h),
            });
            if !$last {
                divider_ys.push(y + lay.row_h);
            }
            y += lay.row_h;
        }};
    }
    macro_rules! row_value {
        ($id:expr, $label:expr, $text:expr, $last:expr) => {{
            let combo_w = (230.0 * fs).round() as i32;
            let combo = (
                lay.pane_x + lay.row_w - combo_w,
                y + (lay.row_h - (36.0 * fs).round() as i32) / 2,
                combo_w,
                (36.0 * fs).round() as i32,
            );
            widgets.push(Widget::Value {
                id: $id,
                label: $label.to_string(),
                text: $text,
                row: (lay.pane_x, y, lay.row_w, lay.row_h),
                combo,
            });
            if !$last {
                divider_ys.push(y + lay.row_h);
            }
            y += lay.row_h;
        }};
    }
    macro_rules! row_check {
        ($id:expr, $label:expr, $on:expr, $last:expr) => {{
            let toggle = (
                lay.pane_x + lay.row_w - (56.0 * fs).round() as i32,
                y + (lay.row_h - (22.0 * fs).round() as i32) / 2,
                (44.0 * fs).round() as i32,
                (22.0 * fs).round() as i32,
            );
            widgets.push(Widget::Check {
                id: $id,
                label: $label.to_string(),
                row: (lay.pane_x, y, lay.row_w, lay.row_h),
                toggle,
                on: $on,
            });
            if !$last {
                divider_ys.push(y + lay.row_h);
            }
            y += lay.row_h;
        }};
    }

    match w.active_tab {
        0 => {
            // 外观 — 基础
            section!("基础");
            {
                let a = &s.appearance;
                row_slider!(W_HEIGHT, "Dock 高度", (a.dock_height - 32) as f32 / 128.0, format!("{} px", a.dock_height), false);
                row_slider!(W_ICON, "图标大小", (a.icon_size - 16) as f32 / 80.0, format!("{} px", a.icon_size), false);
                row_slider!(W_SPACING, "图标间距", a.icon_spacing as f32 / 48.0, format!("{} px", a.icon_spacing), false);
                row_slider!(W_REFL, "倒影比例", a.reflection_ratio, format!("{}%", (a.reflection_ratio * 100.0).round() as i32), false);
                row_slider!(W_REFL_A, "倒影不透明度", a.reflection_opacity, format!("{}%", (a.reflection_opacity * 100.0).round() as i32), true);
            }
            // 外观 — 颜色
            section!("颜色");
            {
                let a = &s.appearance;
                row_slider!(W_RADIUS, "圆角半径", a.corner_radius as f32 / 40.0, format!("{} px", a.corner_radius), false);
                row_slider!(W_OPACITY, "背景不透明度", (a.background_opacity - 0.05) / 0.95, format!("{}%", (a.background_opacity * 100.0).round() as i32), false);
                // Swatch row.
                let sw = (26.0 * fs).round() as i32;
                let gap = (8.0 * fs).round() as i32;
                let cur = crate::util::parse_hex_color(&a.background_color);
                const SWATCHES: [[u8; 3]; 8] = [
                    [30, 30, 46],
                    [24, 24, 24],
                    [240, 240, 242],
                    [255, 255, 255],
                    [38, 60, 90],
                    [46, 90, 60],
                    [96, 44, 44],
                    [90, 60, 110],
                ];
                for (i, c) in SWATCHES.iter().enumerate() {
                    let x = lay.pane_x + (lay.row_w as f32 * 0.40).round() as i32 + i as i32 * (sw + gap);
                    widgets.push(Widget::Swatch(
                        W_BG_SWATCH + i as u32,
                        (x, y + (10.0 * fs).round() as i32, sw, sw),
                        *c,
                        cur == Some(*c),
                    ));
                }
                unsafe {
                    w.text_mid(lay.pane_x, y + (10.0 * fs).round() as i32 + sw / 2, "背景颜色", col::TEXT, false);
                }
                y += sw + (26.0 * fs).round() as i32;
                let bg = crate::util::parse_hex_color(&a.background_color).unwrap_or([30, 30, 46]);
                row_slider!(W_R, "背景 红", bg[0] as f32 / 255.0, format!("{}", bg[0]), false);
                row_slider!(W_G, "背景 绿", bg[1] as f32 / 255.0, format!("{}", bg[1]), false);
                row_slider!(W_B, "背景 蓝", bg[2] as f32 / 255.0, format!("{}", bg[2]), true);
            }
        }
        1 => {
            // 位置
            section!("屏幕与停靠");
            row_value!(W_MONITOR, "显示器", monitor_text(&s), false);
            row_value!(W_EDGE, "停靠边", if s.position.edge == "top" { "顶部" } else { "底部" }.to_string(), false);
            row_value!(W_ALIGN, "对齐", match s.position.align.as_str() { "left" => "左", "right" => "右", _ => "中" }.to_string(), false);
            row_slider!(W_MARGIN, "距屏幕边缘", s.position.margin as f32 / 64.0, format!("{} px", s.position.margin), false);
            row_slider!(W_MAXW, "最大宽度（占屏幕比例）", (s.position.max_width_ratio - 0.3) / 0.65, format!("{}%", (s.position.max_width_ratio * 100.0).round() as i32), false);
            row_check!(W_RESERVE, "最大化窗口止步于 Dock 上沿（保留工作区）", s.position.reserve_work_area, true);
            widgets.push(Widget::Hint(
                (lay.pane_x, y, lay.row_w, (24.0 * fs).round() as i32),
                "提示：显示器模式可选仅主屏 / 所有屏幕 / 指定显示器。".into(),
            ));
            y += (30.0 * fs).round() as i32;
        }
        2 => {
            // 动画
            section!("悬停放大");
            {
                let n = &s.animation;
                row_slider!(W_MAG, "放大倍数", (n.magnify_scale - 1.0) / 1.5, if n.magnify_scale <= 1.01 { "关闭".to_string() } else { format!("{:.1}×", n.magnify_scale) }, false);
                row_slider!(W_MAGT, "动画时长", (n.magnify_duration_ms - 60) as f32 / 540.0, format!("{} ms", n.magnify_duration_ms), true);
            }
            section!("点击弹动");
            {
                let n = &s.animation;
                row_slider!(W_BOUNCE_H, "弹动高度", n.bounce_height as f32 / 48.0, if n.bounce_height == 0 { "关闭".to_string() } else { format!("{} px", n.bounce_height) }, false);
                row_slider!(W_BOUNCE_T, "弹动时长", (n.bounce_duration_ms - 100) as f32 / 500.0, format!("{} ms", n.bounce_duration_ms), true);
            }
            section!("溢出滚动");
            row_slider!(W_SCROLL, "滚动速度", (s.animation.scroll_speed - 60) as f32 / 1940.0, format!("{} px/s", s.animation.scroll_speed), true);
        }
        3 => {
            // 程序
            let icon_px = (30.0 * fs).round() as i32;
            let row_gap = (4.0 * fs).round() as i32;
            let n_items = s.items.len();
            for (i, item) in s.items.iter().enumerate() {
                let h = icon_px + (16.0 * fs).round() as i32;
                let btn_w = (34.0 * fs).round() as i32;
                let btns = (
                    lay.pane_x + lay.row_w - btn_w * 3 - (10.0 * fs).round() as i32,
                    y + (h - icon_px) / 2,
                    lay.pane_x + lay.row_w - (10.0 * fs).round() as i32,
                    icon_px,
                );
                widgets.push(Widget::ItemRow(
                    i,
                    (lay.pane_x, y, lay.row_w, h),
                    item.label.clone(),
                    btns,
                ));
                if i + 1 < n_items {
                    divider_ys.push(y + h);
                }
                y += h + row_gap;
            }
            y += (10.0 * fs).round() as i32;
            widgets.push(Widget::Hint(
                (lay.pane_x, y, lay.row_w, (40.0 * fs).round() as i32),
                "把桌面图标或程序直接拖到 Dock 即可添加；右键图标可删除，按住左键左右拖动可排序。".into(),
            ));
            y += (46.0 * fs).round() as i32;
            widgets.push(Widget::Button(
                W_ADD,
                (lay.pane_x, y, (150.0 * fs).round() as i32, (38.0 * fs).round() as i32),
                "添加程序…".into(),
            ));
            y += (50.0 * fs).round() as i32;
        }
        _ => {
            // 其他
            row_check!(W_AUTOSTART, "开机自动运行 OpenDock", s.general.auto_start, true);
            let cfg = crate::config::config_path().to_string_lossy().into_owned();
            widgets.push(Widget::Hint(
                (lay.pane_x, y, lay.row_w, (44.0 * fs).round() as i32),
                format!("配置文件：{}", cfg),
            ));
            y += (50.0 * fs).round() as i32;
        }
    }

    let content_end = y + w.scroll.round() as i32;
    w.content_h = content_end - lay.content_top;
    w.max_scroll = ((w.content_h - lay.view_h()) as f32).max(0.0);
    w.widgets = widgets;

    // Dividers between rows.
    for dy in &divider_ys {
        if *dy >= lay.content_top && *dy <= lay.content_bottom {
            canvas.fill_round_rect((lay.pane_x, *dy, lay.row_w, 1), 0, [44, 44, 48, 255], 1.0);
        }
    }

    // Draw widgets, skipping ones outside the visible content area.
    for wd in &w.widgets {
        let wy = match wd {
            Widget::Slider { rect, .. } => rect.1,
            Widget::Swatch(_, rect, ..) => rect.1,
            Widget::Value { row, .. } => row.1,
            Widget::Check { row, .. } => row.1,
            Widget::ItemRow(_, rect, ..) => rect.1,
            Widget::Button(_, rect, _) => rect.1,
            Widget::Hint(rect, _) => rect.1,
        };
        if (wy + (70.0 * fs).round() as i32) < lay.content_top || wy > lay.content_bottom {
            continue;
        }
        match wd {
            Widget::Slider { label, frac, value_text, rect, .. } => {
                let (rx, ry, rw, rh) = *rect;
                unsafe {
                    w.text_mid(lay.pane_x, ry + rh / 2, label, col::TEXT, false);
                    let (vtw, _vth) = w.text_size(value_text, false);
                    // value text right-aligned at the row end
                    w.text_right(lay.pane_x + lay.row_w, ry + rh / 2, value_text, col::TEXT_DIM, false);
                    let _ = vtw;
                }
                let track_y = ry + rh / 2 - (3.0 * fs).round() as i32;
                let track_h = (6.0 * fs).round() as i32;
                canvas.fill_round_rect((rx, track_y, rw, track_h), track_h / 2, bgra(col::TRACK), 1.0);
                let fill_w = (rw as f32 * frac.clamp(0.0, 1.0)).round() as i32;
                canvas.fill_round_rect((rx, track_y, fill_w, track_h), track_h / 2, bgra(col::ACCENT), 1.0);
                let hs = (16.0 * fs).round() as i32;
                let hx = rx + fill_w - hs / 2;
                let hy = ry + rh / 2 - hs / 2;
                canvas.fill_round_rect((hx, hy, hs, hs), hs / 2, [255, 255, 255, 255], 1.0);
            }
            Widget::Swatch(_, rect, c, sel) => {
                let (rx, ry, rw, rh) = *rect;
                canvas.fill_round_rect((rx, ry, rw, rh), (6.0 * fs).round() as i32, [c[2], c[1], c[0], 255], 1.0);
                if *sel {
                    canvas.stroke_round_rect((rx - 2, ry - 2, rw + 4, rh + 4), (7.0 * fs).round() as i32, 2.0, bgra(col::ACCENT));
                }
            }
            Widget::Value { label, text, row, combo, .. } => {
                let (rx, ry, _rw, rh) = *row;
                unsafe {
                    w.text_mid(rx, ry + rh / 2, label, col::TEXT, false);
                }
                let (cx, cy, cw, chh) = *combo;
                canvas.fill_round_rect((cx, cy, cw, chh), (8.0 * fs).round() as i32, bgra(col::BTN_BG), 1.0);
                unsafe {
                    w.text_mid(cx + (12.0 * fs).round() as i32, cy + chh / 2, text, col::TEXT, false);
                }
                let chev_x = (cx + cw - (20.0 * fs).round() as i32) as f32;
                let chev_y = (cy + chh / 2) as f32;
                canvas.fill_segment((chev_x, chev_y - 4.0), (chev_x + 5.0, chev_y), 1.8, [210, 200, 200, 160]);
                canvas.fill_segment((chev_x + 5.0, chev_y), (chev_x, chev_y + 4.0), 1.8, [210, 200, 200, 160]);
            }
            Widget::Check { label, row, toggle, on, .. } => {
                let (rx, ry, _rw, rh) = *row;
                unsafe {
                    w.text_mid(rx, ry + rh / 2, label, col::TEXT, false);
                }
                let (tx, ty, tw, th) = *toggle;
                let pill = if *on { bgra(col::ACCENT) } else { [90, 90, 94, 255] };
                canvas.fill_round_rect((tx, ty, tw, th), th / 2, pill, 1.0);
                let knob = th - (4.0 * fs).round() as i32;
                let kx = if *on { tx + tw - knob - (3.0 * fs).round() as i32 } else { tx + (3.0 * fs).round() as i32 };
                let ky = ty + (2.0 * fs).round() as i32;
                canvas.fill_round_rect((kx, ky, knob, knob), knob / 2, [255, 255, 255, 255], 1.0);
            }
            Widget::ItemRow(idx, rect, label, btns) => {
                let (rx, ry, _rw, rh) = *rect;
                canvas.fill_round_rect(*rect, (8.0 * fs).round() as i32, bgra(col::ROW_HOVER), 1.0);
                let icon_px = (rh - (12.0 * fs).round() as i32).max(8);
                let icon_x = rx + (8.0 * fs).round() as i32;
                let icon_y = ry + (6.0 * fs).round() as i32;
                let path = s.items[*idx].path.clone();
                match crate::icons::get(&path) {
                    Some(m) => {
                        let src = m.pick(icon_px);
                        canvas.blit_scaled(src, (icon_x, icon_y, icon_px, icon_px), None, false, 1.0, None);
                    }
                    None => {
                        crate::icons::request(&path);
                        canvas.fill_round_rect((icon_x, icon_y, icon_px, icon_px), (4.0 * fs).round() as i32, [200, 190, 190, 36], 1.0);
                    }
                }
                unsafe {
                    w.text_mid(icon_x + icon_px + (12.0 * fs).round() as i32, ry + rh / 2, label, col::TEXT, false);
                }
                let (ux, uy, ux2, uh) = *btns;
                let bw = (ux2 - ux - 8) / 3;
                for (k, (bx_k, glyph)) in [(ux, "↑"), (ux + bw, "↓"), (ux + bw * 2 + 4, "×")].into_iter().enumerate() {
                    canvas.fill_round_rect((bx_k, uy, bw, uh), (5.0 * fs).round() as i32, bgra(col::BTN_BG), 1.0);
                    unsafe {
                        w.text_mid(bx_k + bw / 2 - w.text_size(glyph, false).0 / 2, uy + uh / 2, glyph, if k == 2 { (255, 120, 120) } else { col::TEXT }, false);
                    }
                }
            }
            Widget::Button(_, rect, label) => {
                canvas.fill_round_rect(*rect, (8.0 * fs).round() as i32, bgra(col::BTN_BG), 1.0);
                let (rx, ry, rw, rh) = *rect;
                unsafe {
                    let tw = w.text_size(label, false).0;
                    w.text_mid(rx + (rw - tw) / 2, ry + rh / 2, label, col::TEXT, false);
                }
            }
            Widget::Hint(rect, t) => {
                let (rx, ry, _rw, _rh) = *rect;
                unsafe {
                    w.text(rx, ry, t, col::TEXT_DIM, false);
                }
            }
        }
    }

    // ---- Footer (fixed) ----
    w.footer_btns.clear();
    let bw = (140.0 * fs).round() as i32;
    let bh = (36.0 * fs).round() as i32;
    let fy = w.h - bh - (12.0 * fs).round() as i32;
    let reset_rect = (lay.pane_x, fy, bw, bh);
    let close_rect = (w.w - (28.0 * fs).round() as i32 - bw, fy, bw, bh);
    w.footer_btns.push((W_RESET, reset_rect));
    w.footer_btns.push((W_CLOSE, close_rect));
    canvas.fill_round_rect(reset_rect, (8.0 * fs).round() as i32, bgra(col::BTN_BG), 1.0);
    canvas.fill_round_rect(close_rect, (8.0 * fs).round() as i32, bgra(col::BTN_BG), 1.0);
    unsafe {
        for (rect, label) in [(reset_rect, "恢复默认"), (close_rect, "关闭")] {
            let (rx, ry, rw, rh) = rect;
            w.text_mid(rx + (rw - w.text_size(label, false).0) / 2, ry + rh / 2, label, col::TEXT, false);
        }
    }

    // ---- Scrollbar ----
    if w.max_scroll > 0.0 {
        let view = lay.view_h() as f32;
        let bar_h = (((view * (view / w.content_h as f32).max(0.15)).round() as i32).max(30)).min(lay.view_h());
        let track = lay.view_h() - bar_h;
        let bar_y = lay.content_top + ((w.scroll / w.max_scroll) * track as f32).round() as i32;
        canvas.fill_round_rect((w.w - 5, bar_y, 3, bar_h), 1, [70, 70, 74, 255], 1.0);
    }
}

impl SettingsWin {
    fn sc_f(&self) -> f32 {
        // Font pixel height over the logical base; >= 1.13 thanks to the
        // 17px floor set in open().
        self.font_px / 15.0
    }
}
