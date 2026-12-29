//! Shared application state: master settings + window registries.

use crate::config::Settings;
use windows::Win32::Foundation::HWND;
use crate::monitors::MonitorInfo;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

pub struct App {
    pub settings: Mutex<Settings>,
    pub dock_hwnds: Mutex<Vec<isize>>,
    pub settings_hwnd: Mutex<Option<isize>>,
    pub mons: Mutex<Vec<MonitorInfo>>,
    /// HINSTANCE for creating windows later (monitor hotplug).
    pub hinstance: AtomicIsize,
    /// The monitor selection the current dock windows were built for.
    pub applied_monitor: Mutex<String>,
}

pub type AppArc = Arc<App>;

impl App {
    pub fn new(settings: Settings, mons: Vec<MonitorInfo>) -> AppArc {
        let applied = settings.position.monitor.clone();
        Arc::new(App {
            settings: Mutex::new(settings),
            dock_hwnds: Mutex::new(Vec::new()),
            settings_hwnd: Mutex::new(None),
            mons: Mutex::new(mons),
            hinstance: AtomicIsize::new(0),
            applied_monitor: Mutex::new(applied),
        })
    }

    /// Persist settings to disk.
    pub fn save(&self) {
        let s = self.settings.lock().unwrap().clone();
        std::thread::spawn(move || config_save(s));
    }

    /// Notify dock + settings windows that settings changed.
    pub fn broadcast_settings_changed(self: &Arc<Self>) {
        // Creating/removing dock windows when the monitor selection changes
        // (e.g. switching 仅主屏 -> 所有屏幕 needs a new window per screen).
        {
            let sel = self.settings.lock().unwrap().position.monitor.clone();
            let mut applied = self.applied_monitor.lock().unwrap();
            if *applied != sel {
                *applied = sel.clone();
                drop(applied);
                let this = Arc::clone(self);
                this.refresh_monitors();
            }
        }
        let docks = self.dock_hwnds.lock().unwrap().clone();
        let settings = self.settings_hwnd.lock().unwrap();
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        for h in docks {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(h as *mut _)),
                    crate::dock::win::WM_APP_SETTINGS_CHANGED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(h) = *settings {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(h as *mut _)),
                    crate::dock::win::WM_APP_SETTINGS_CHANGED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// Refresh monitors and reposition/recreate dock windows (hotplug, DPI).
    pub fn refresh_monitors(self: &Arc<Self>) {
        let mons = crate::monitors::enumerate();
        let mode = self.settings.lock().unwrap().position.monitor.clone();
        let want: Vec<MonitorInfo> = crate::monitors::resolve(&mons, &mode);
        {
            let mut m = self.mons.lock().unwrap();
            *m = mons;
        }
        if want.is_empty() {
            return;
        }

        // Destroy docks whose monitor vanished. Collect the stale handles and
        // release the list lock BEFORE DestroyWindow: WM_DESTROY's handler
        // re-locks dock_hwnds on this same thread, and std's Mutex is not
        // reentrant — locking across DestroyWindow here deadlocks the UI
        // thread the moment a display topology change arrives (e.g. after
        // resume from sleep).
        let stale: Vec<isize> = {
            let mut docks = self.dock_hwnds.lock().unwrap();
            let mut stale = Vec::new();
            docks.retain(|&h| {
                let dev = unsafe {
                    crate::dock::win::win_from_isize(h)
                        .map(|w| w.mon.device.clone())
                        .unwrap_or_default()
                };
                let alive = want.iter().any(|m| m.device.eq_ignore_ascii_case(&dev));
                if !alive {
                    stale.push(h);
                }
                alive
            });
            stale
        };
        for h in stale {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(
                    windows::Win32::Foundation::HWND(h as *mut _),
                );
            }
        }

        // Create docks for any monitor in `want` that has no dock yet.
        for m in &want {
            let have = self.dock_hwnds.lock().unwrap().iter().any(|&h| {
                unsafe {
                    crate::dock::win::win_from_isize(h)
                        .map(|w| w.mon.device.eq_ignore_ascii_case(&m.device))
                        .unwrap_or(false)
                }
            });
            if !have {
                let hi = self.hinstance.load(Ordering::Relaxed);
                if hi != 0 {
                    crate::dock::win::create(
                        windows::Win32::Foundation::HMODULE(hi as *mut _),
                        self,
                        m,
                    );
                }
            }
        }
        // Push fresh geometry into every surviving dock. A dock captures its
        // MonitorInfo at creation; resume-from-sleep / RDP reconnects can
        // change a monitor's work area (taskbar appearing/moving, mode
        // change) WITHOUT changing the device name — without this re-sync
        // the dock keeps positioning itself by days-old data.
        let docks = self.dock_hwnds.lock().unwrap().clone();
        for h in docks {
            if let Some(w) = crate::dock::win::win_from_isize(h) {
                crate::dock::win::update_monitor(w);
                crate::dock::win::relayout(w);
            }
        }
        // Keep the icon worker's notify list in sync with live dock windows.
        crate::icons::set_notify_hwnds(
            self.dock_hwnds
                .lock()
                .unwrap()
                .iter()
                .map(|h| crate::icons::HWNDish(*h))
                .collect(),
        );

        // Reposition all remaining docks.
        for &h in self.dock_hwnds.lock().unwrap().iter() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(h as *mut _)),
                    crate::dock::win::WM_APP_REPOSITION,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }
}

fn config_save(s: Settings) {
    crate::config::save(&s);
}

