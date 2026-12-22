//! Small shared helpers.

/// Parse "#RRGGBB" or "RRGGBB" into an RGB triple.
pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub fn format_hex_color(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Straight RGBA -> premultiplied RGBA.
pub fn premultiply(px: [u8; 4]) -> [u8; 4] {
    let a = px[3] as u32;
    [
        ((px[0] as u32 * a + 127) / 255) as u8,
        ((px[1] as u32 * a + 127) / 255) as u8,
        ((px[2] as u32 * a + 127) / 255) as u8,
        px[3],
    ]
}

/// Extract a short display label from a program path.
pub fn label_from_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let stem = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_string();
    if let Some(base) = stem.strip_suffix(".lnk") {
        return base.to_string();
    }
    stem.trim_end_matches(".exe").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors() {
        assert_eq!(parse_hex_color("#1E1E2E"), Some([0x1E, 0x1E, 0x2E]));
        assert_eq!(parse_hex_color("FFFFFF"), Some([255, 255, 255]));
        assert_eq!(parse_hex_color("#12"), None);
        assert_eq!(parse_hex_color("zzzzzz"), None);
        assert_eq!(format_hex_color([0, 128, 255]), "#0080FF");
    }

    #[test]
    fn labels() {
        assert_eq!(label_from_path(r"C:\Windows\System32\notepad.exe"), "notepad");
        assert_eq!(label_from_path(r"D:\Tools\My App.lnk"), "My App");
        assert_eq!(label_from_path(r"D:\Tools\"), "Tools");
    }

    #[test]
    fn premul() {
        assert_eq!(premultiply([255, 255, 255, 0]), [0, 0, 0, 0]);
        assert_eq!(premultiply([255, 128, 0, 255]), [255, 128, 0, 255]);
        assert_eq!(premultiply([255, 255, 255, 128]), [128, 128, 128, 128]);
    }
}
