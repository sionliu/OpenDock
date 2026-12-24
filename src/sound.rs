//! Hover sound effect: plays `bo.mp3` through MCI (winmm).
//!
//! The file is looked up next to the exe first, then in `%APPDATA%\OpenDock`.
//! Missing file or MCI failure = the feature silently disables (never blocks
//! the UI thread: `play` is asynchronous by default).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Media::Multimedia::mciSendStringW;

const ALIAS: &str = "opendock_hover";

/// 0 = not initialized, 1 = open failed (disabled), 2 = ready.
static STATE: AtomicU8 = AtomicU8::new(0);

fn mci(cmd: &str) -> bool {
    let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let err = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), None, None) };
    if err == 0 {
        return true;
    }
    crate::logging::warn(&format!("MCI `{cmd}` failed, code={err}"));
    false
}

fn find_file() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("bo.mp3");
            if p.exists() {
                return Some(p);
            }
        }
    }
    let p = std::env::var("APPDATA")
        .map(|d| PathBuf::from(d).join("OpenDock").join("bo.mp3"))
        .ok()?;
    p.exists().then_some(p)
}

/// Open the mp3 once at startup; safe to call before anything else.
pub fn init() {
    let Some(path) = find_file() else {
        STATE.store(1, Ordering::Relaxed);
        crate::logging::info("hover sound: bo.mp3 not found, disabled");
        return;
    };
    if mci(&format!(
        "open \"{}\" type MPEGVideo alias {ALIAS}",
        path.display()
    )) {
        STATE.store(2, Ordering::Relaxed);
        crate::logging::info(&format!("hover sound ready: {}", path.display()));
    } else {
        STATE.store(1, Ordering::Relaxed);
        crate::logging::warn("hover sound: MCI open failed, disabled");
    }
}

/// Fire the hover sound (restart from the beginning). Never blocks.
pub fn play() {
    if STATE.load(Ordering::Relaxed) != 2 {
        return;
    }
    mci(&format!("play {ALIAS} from 0"));
}
