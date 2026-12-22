//! Monitor enumeration with work areas and per-monitor DPI.
//! Coordinates are virtual-desktop physical pixels (may be negative).

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Clone, Debug)]
pub struct MonitorInfo {
    pub hmon: HMONITOR,
    /// e.g. `\\.\DISPLAY1`
    pub device: String,
    /// Full monitor rect.
    pub rc_monitor: RECT,
    /// Work area (excludes the taskbar).
    pub rc_work: RECT,
    pub primary: bool,
    pub dpi: u32,
}

// HMONITOR is a plain handle; the struct is only used on the UI thread.
unsafe impl Send for MonitorInfo {}

unsafe extern "system" fn enum_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> windows::core::BOOL {
    unsafe {
    // lparam carries a pointer to the caller's Vec; the lock is held by the
    // caller, so the callback must not touch the Mutex itself.
    let out = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmon, &mut info as *mut _ as *mut _).as_bool() {
        return true.into();
    }
    let mi = &info.monitorInfo;
    let device = String::from_utf16_lossy(
        info.szDevice
            .split(|c| *c == 0)
            .next()
            .unwrap_or(&[]),
    );
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    out.push(MonitorInfo {
        hmon,
        device,
        rc_monitor: mi.rcMonitor,
        rc_work: mi.rcWork,
        primary: (mi.dwFlags & 1) != 0, // MONITORINFOF_PRIMARY
        dpi: dpi_x,
    });
    true.into()
    }
}

pub fn enumerate() -> Vec<MonitorInfo> {
    let mut out: Vec<MonitorInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_cb),
            LPARAM(&mut out as *mut Vec<MonitorInfo> as isize),
        );
    }
    if out.is_empty() {
        // Extremely unlikely, but never leave the dock without a target.
        out.push(MonitorInfo {
            hmon: HMONITOR::default(),
            device: r"\\.\DISPLAY1".into(),
            rc_monitor: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            rc_work: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            primary: true,
            dpi: 96,
        });
    }
    // Stable order: primary first, then by device name.
    out.sort_by(|a, b| {
        b.primary
            .cmp(&a.primary)
            .then_with(|| a.device.cmp(&b.device))
    });
    out
}

pub fn primary(mons: &[MonitorInfo]) -> &MonitorInfo {
    mons.iter().find(|m| m.primary).unwrap_or(&mons[0])
}

/// Resolve the configured monitor selection to concrete monitors.
/// Returns an empty vec if the named monitor no longer exists.
pub fn resolve(mons: &[MonitorInfo], selection: &str) -> Vec<MonitorInfo> {
    match selection {
        "all" => mons.to_vec(),
        "primary" => vec![primary(mons).clone()],
        name => mons
            .iter()
            .find(|m| m.device.eq_ignore_ascii_case(name))
            .cloned()
            .into_iter()
            .collect(),
    }
}

/// Effective DPI scale for logical -> physical pixel conversion.
#[inline]
pub fn scale(dpi: u32) -> f32 {
    dpi as f32 / 96.0
}
