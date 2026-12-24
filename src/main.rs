//! OpenDock — a minimal macOS-style dock for Windows.
//! Pure Win32 + CPU rendering: transparent per-pixel-alpha layered windows
//! (alpha-0 pixels are click-through), zero idle CPU, small memory footprint.

// GUI subsystem: no console window when launched at login (log output goes to
// %APPDATA%\OpenDock\logs, so stdout is not needed).
#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod config;
mod dock;
mod gfx;
mod icons;
mod launch;
mod logging;
mod monitors;
mod settings;
mod sound;
mod util;

use app::App;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() {
    logging::init();
    logging::info(&format!("OpenDock {} starting", logging::version()));
    sound::init();
    unsafe {
        // Single instance.
        let _mutex =
            CreateMutexW(None, false, windows::core::w!("Local\\OpenDock.SingleInstance"));
        let err = GetLastError();
        let _ = std::fs::write(
            "E:/project/OpenDock/dbg.log",
            format!("mutex lasterror={}\n", err.0),
        );
        if err == ERROR_ALREADY_EXISTS {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

    let config_settings = config::load();
    // Clear any AppBar claims left behind by a force-killed previous run
    // (taskkill/crash skips WM_DESTROY, so appbar_remove never ran).
    dock::win::sweep_prev_appbars();
    let mons = monitors::enumerate();
    let app = App::new(config_settings, mons.clone());
    logging::info(&format!(
        "monitors={} mode={}",
        mons.len(),
        app.settings.lock().unwrap().position.monitor
    ));
    if std::env::var("OPENDOCK_DEBUG").is_ok() {
        let mut t = format!("monitor={} mons={} targets=\n", {
            let s = app.settings.lock().unwrap();
            s.position.monitor.clone()
        }, mons.len());
        for m in &mons {
            t.push_str(&format!("  {} primary={} dpi={}\n", m.device, m.primary, m.dpi));
        }
        let _ = std::fs::write("E:/project/OpenDock/dbg.log", &t);
    }

    let hinstance =
        match unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) } {
            Ok(h) => h,
            Err(_) => return,
        };
    app.hinstance
        .store(hinstance.0 as isize, std::sync::atomic::Ordering::Relaxed);

    // Create dock windows per configured monitor selection.
    let targets = {
        let s = app.settings.lock().unwrap();
        monitors::resolve(&mons, &s.position.monitor)
    };
    let targets = if targets.is_empty() {
        vec![monitors::primary(&mons).clone()]
    } else {
        targets
    };
    for mon in &targets {
        dock::win::create(hinstance, &app, mon);
    }
    icons::set_notify_hwnds(
        app.dock_hwnds
            .lock()
            .unwrap()
            .iter()
            .map(|h| icons::HWNDish(*h))
            .collect(),
    );

    // Keep the Run key in sync with the configured autostart flag.
    autostart::set(app.settings.lock().unwrap().general.auto_start);
    logging::info(&format!("dock windows: {}", app.dock_hwnds.lock().unwrap().len()));

    // Message loop: blocks when idle (zero CPU), wakes on input/timers.
    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    loop {
        let r = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, None, 0, 0)
        };
        if r.0 <= 0 {
            break;
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
            windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
        }
    }

    // Quit: destroy dock windows so AppBar registrations are removed
    // (PostQuitMessage alone leaves the work-area reservation behind).
    logging::info("exiting");
    let docks = app.dock_hwnds.lock().unwrap().clone();
    for h in docks {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(
                windows::Win32::Foundation::HWND(h as *mut _),
            );
        }
    }
}



