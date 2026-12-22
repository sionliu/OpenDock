//! Settings model + TOML persistence (`%APPDATA%\OpenDock\config.toml`).
//!
//! All pixel-ish values are logical units at 96 DPI; they are scaled by the
//! monitor DPI at layout time.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::util;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub position: Position,
    pub animation: Animation,
    pub general: General,
    pub items: Vec<ItemCfg>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Appearance {
    /// Bar background color, "#RRGGBB".
    pub background_color: String,
    /// 0.0..=1.0
    pub background_opacity: f32,
    /// Bar corner radius, logical px, 0..=40.
    pub corner_radius: i32,
    /// Bar height, logical px.
    pub dock_height: i32,
    /// Base icon size, logical px.
    pub icon_size: i32,
    /// Gap between icons, logical px.
    pub icon_spacing: i32,
    /// Reflection height as a fraction of icon height, 0..=1. 0 disables.
    pub reflection_ratio: f32,
    /// Peak opacity of the reflection.
    pub reflection_opacity: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Position {
    /// "primary" | "all" | a monitor device name like `\\.\DISPLAY2`.
    pub monitor: String,
    /// "bottom" | "top"
    pub edge: String,
    /// "left" | "center" | "right"
    pub align: String,
    /// Distance from the screen edge, logical px.
    pub margin: i32,
    /// Max dock width as a fraction of the monitor width, 0.3..=0.95.
    pub max_width_ratio: f32,
    /// Reserve work area so maximized windows stop above the dock.
    /// Off by default: maximized/fullscreen windows may cover the dock.
    pub reserve_work_area: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Animation {
    /// Hover magnification factor, >= 1.0. 1.0 disables.
    pub magnify_scale: f32,
    /// Time for the magnification to reach ~98% of its target.
    pub magnify_duration_ms: u32,
    /// Bounce height on launch, logical px. 0 disables.
    pub bounce_height: i32,
    /// One bounce duration (up + down).
    pub bounce_duration_ms: u32,
    /// Overflow scroll speed while hovering the arrows, logical px/s.
    pub scroll_speed: i32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct General {
    pub auto_start: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ItemCfg {
    pub path: String,
    pub label: String,
}

impl Default for ItemCfg {
    fn default() -> Self {
        Self {
            path: String::new(),
            label: String::new(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            position: Position::default(),
            animation: Animation::default(),
            general: General::default(),
            items: default_items(),
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            background_color: "#1E1E2E".into(),
            background_opacity: 0.85,
            corner_radius: 14,
            dock_height: 64,
            icon_size: 48,
            icon_spacing: 10,
            reflection_ratio: 0.35,
            reflection_opacity: 0.35,
        }
    }
}

impl Default for Position {
    fn default() -> Self {
        Self {
            monitor: "primary".into(),
            edge: "bottom".into(),
            align: "center".into(),
            margin: 0,
            max_width_ratio: 0.8,
            reserve_work_area: false,
        }
    }
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            magnify_scale: 1.6,
            magnify_duration_ms: 150,
            bounce_height: 12,
            bounce_duration_ms: 250,
            scroll_speed: 420,
        }
    }
}

impl Default for General {
    fn default() -> Self {
        Self { auto_start: false }
    }
}

fn default_items() -> Vec<ItemCfg> {
    // A few harmless, always-present seed entries on a fresh install.
    [
        (r"C:\Windows\explorer.exe", "文件资源管理器"),
        (r"C:\Windows\System32\notepad.exe", "记事本"),
        ("calc.exe", "计算器"),
        (r"C:\Windows\System32\mspaint.exe", "画图"),
    ]
    .into_iter()
    .map(|(path, label)| ItemCfg {
        path: path.into(),
        label: label.into(),
    })
    .collect()
}

impl Settings {
    pub fn clamp(&mut self) {
        let a = &mut self.appearance;
        a.background_opacity = a.background_opacity.clamp(0.05, 1.0);
        a.corner_radius = a.corner_radius.clamp(0, 40);
        a.dock_height = a.dock_height.clamp(32, 160);
        a.icon_size = a.icon_size.clamp(16, 96);
        a.icon_spacing = a.icon_spacing.clamp(0, 48);
        a.reflection_ratio = a.reflection_ratio.clamp(0.0, 1.0);
        a.reflection_opacity = a.reflection_opacity.clamp(0.0, 1.0);
        let p = &mut self.position;
        p.max_width_ratio = p.max_width_ratio.clamp(0.3, 0.95);
        p.margin = p.margin.clamp(0, 64);
        if !matches!(p.edge.as_str(), "top" | "bottom") {
            p.edge = "bottom".into();
        }
        if !matches!(p.align.as_str(), "left" | "center" | "right") {
            p.align = "center".into();
        }
        let n = &mut self.animation;
        n.magnify_scale = n.magnify_scale.clamp(1.0, 3.0);
        n.magnify_duration_ms = n.magnify_duration_ms.clamp(60, 600);
        n.bounce_height = n.bounce_height.clamp(0, 48);
        n.bounce_duration_ms = n.bounce_duration_ms.clamp(100, 600);
        n.scroll_speed = n.scroll_speed.clamp(60, 2000);
        if util::parse_hex_color(&a.background_color).is_none() {
            a.background_color = "#1E1E2E".into();
        }
    }
}

pub fn config_path() -> PathBuf {
    let dir = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    dir.join("OpenDock").join("config.toml")
}

pub fn load() -> Settings {
    let mut s = match std::fs::read_to_string(config_path()) {
        Ok(text) => toml::from_str(&text)
            .or_else(|_| {
                // Hand-edited configs often contain Windows paths with single
                // backslashes (`C:\Windows\...`), which are invalid TOML
                // escapes. Repair them and retry once.
                let repaired = repair_bare_backslashes(&text);
                toml::from_str(&repaired)
            })
            .unwrap_or_else(|e| {
                crate::logging::error(&format!(
                    "config parse failed ({e}); using defaults: {}",
                    config_path().display()
                ));
                Settings::default()
            }),
        Err(_) => Settings::default(),
    };
    // Derive labels for items added by hand without one.
    for it in &mut s.items {
        if it.label.is_empty() {
            it.label = util::label_from_path(&it.path);
        }
    }
    s.clamp();
    s
}

/// Double any backslash inside basic strings that is not `\\`, `\"` or
/// `\uXXXX`. Hand-written Windows paths (`C:\Windows\notepad.exe`) contain
/// sequences like `\n` that TOML would read as escapes; Windows file names
/// cannot legitimately contain newlines or tabs, so treating them as path
/// separators is always the right call for this config.
fn repair_bare_backslashes(text: &str) -> String {
    const KEEP: [char; 3] = ['\\', '"', 'u'];
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0usize;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if !in_str {
            if c == '"' {
                in_str = true;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '\\' {
            match chars.get(i + 1).copied() {
                Some(n) if KEEP.contains(&n) => {
                    // Keep the valid escape; pass the escaped char through.
                    out.push('\\');
                    out.push(n);
                    i += 2;
                    if n == 'u' {
                        for _ in 0..4 {
                            if i < chars.len() {
                                out.push(chars[i]);
                                i += 1;
                            }
                        }
                    }
                }
                _ => {
                    // Path separator: double the backslash; the next char
                    // passes through on its own.
                    out.push_str("\\\\");
                    i += 1;
                }
            }
            continue;
        }
        if c == '"' {
            in_str = false;
        }
        out.push(c);
        i += 1;
    }
    out
}

pub fn save(s: &Settings) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match toml::to_string_pretty(s) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&path, text) {
                crate::logging::error(&format!("config save failed: {e}"));
            }
        }
        Err(e) => crate::logging::error(&format!("config serialize failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip() {
        let s = Settings::default();
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let back: Settings = toml::from_str("[position]\nedge = \"top\"\n").unwrap();
        assert_eq!(back.position.edge, "top");
        assert_eq!(back.appearance.dock_height, 64);
        assert!(!back.items.is_empty());
    }

    #[test]
    fn clamps_out_of_range() {
        let mut s = Settings::default();
        s.appearance.dock_height = 5;
        s.position.max_width_ratio = 2.0;
        s.animation.magnify_scale = 9.0;
        s.clamp();
        assert_eq!(s.appearance.dock_height, 32);
        assert_eq!(s.position.max_width_ratio, 0.95);
        assert_eq!(s.animation.magnify_scale, 3.0);
    }
}

#[cfg(test)]
mod live_config_tests {
    use super::*;

    #[test]
    fn parse_live_config_if_present() {
        let path = config_path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            let repaired = repair_bare_backslashes(&text);
            match toml::from_str::<Settings>(&repaired) {
                Ok(s) => println!("parsed OK: monitor={}", s.position.monitor),
                Err(e) => panic!("live config parse error: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    #[test]
    fn repairs_windows_paths() {
        // Single backslashes in TOML basic strings are invalid escapes.
        let raw = r#"
[[items]]
path = "C:\Windows\notepad.exe"
label = "n"
"#;
        assert!(
            toml::from_str::<Settings>(raw).is_err(),
            "raw should be invalid TOML"
        );
        let s: Settings =
            toml::from_str(&repair_bare_backslashes(raw)).expect("parse after repair");
        assert_eq!(s.items[0].path, r"C:\Windows\notepad.exe");
    }

    #[test]
    fn keeps_valid_escapes() {
        let raw = r#"path = "C:\\Apps\\tool.exe""#;
        assert_eq!(repair_bare_backslashes(raw), raw);
        // \n inside a path is a separator, not a newline.
        let pathy = "[[items]]\npath = \"D:\\new folder\\x.exe\"\n";
        let s: Settings =
            toml::from_str(&repair_bare_backslashes(pathy)).expect("parse");
        assert_eq!(s.items[0].path, r"D:\new folder\x.exe");
    }

    #[test]
    fn already_escaped_paths_pass_through() {
        let raw = r#"path = "C:\\Windows\\notepad.exe""#;
        assert_eq!(repair_bare_backslashes(raw), raw);
    }
}
