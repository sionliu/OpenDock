//! Hover sound effect: plays `bo.wav` via PlaySound.
//!
//! The WAV is loaded into memory once at startup (exe dir first, then
//! `%APPDATA%\OpenDock`). PlaySound runs on its own thread: SND_ASYNC never
//! blocks the UI thread, and a new call automatically interrupts the
//! still-playing one — the interrupt-previous semantics we want for fast
//! sweeps. (The previous MCI/MPEGVideo pipeline did DirectShow graph seeks
//! synchronously on the UI thread and jerked the magnification.)

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FLAGS, SND_MEMORY, SND_NODEFAULT};

/// The WAV image, kept alive for the process lifetime (SND_ASYNC references
/// it until the sound finishes).
static WAV: OnceLock<Vec<u8>> = OnceLock::new();

/// 0 = not initialized, 1 = disabled (missing/invalid file), 2 = ready.
static STATE: AtomicU8 = AtomicU8::new(0);

fn find_file() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("bo.wav");
            if p.exists() {
                return Some(p);
            }
        }
    }
    let p = std::env::var("APPDATA")
        .map(|d| PathBuf::from(d).join("OpenDock").join("bo.wav"))
        .ok()?;
    p.exists().then_some(p)
}

/// Load bo.wav into memory once at startup; safe to call before anything else.
pub fn init() {
    let Some(path) = find_file() else {
        STATE.store(1, Ordering::Relaxed);
        crate::logging::info("hover sound: bo.wav not found, disabled");
        return;
    };
    match std::fs::read(&path) {
        Ok(data) if data.len() > 44 && &data[..4] == b"RIFF" => {
            if WAV.set(data).is_ok() {
                STATE.store(2, Ordering::Relaxed);
                crate::logging::info(&format!("hover sound ready: {}", path.display()));
                return;
            }
        }
        _ => {}
    }
    STATE.store(1, Ordering::Relaxed);
    crate::logging::warn("hover sound: invalid bo.wav, disabled");
}

/// Fire the hover sound; a new call interrupts the previous one. Never blocks.
pub fn play() {
    if STATE.load(Ordering::Relaxed) != 2 {
        return;
    }
    if let Some(d) = WAV.get() {
        let flags = SND_FLAGS(SND_MEMORY.0 | SND_ASYNC.0 | SND_NODEFAULT.0);
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(d.as_ptr() as *const u16),
                None,
                flags,
            );
        }
    }
}
