//! Text rendering: runtime font loading (system fonts), glyph raster cache,
//! drawing onto [`Canvas`]. No font is embedded; we load what Windows has.

use ab_glyph::{FontVec, Glyph, PxScale, PxScaleFont, Point, ScaleFont};
use std::collections::HashMap;

const FONT_CANDIDATES: &[(&str, u32)] = &[
    (r"C:\Windows\Fonts\msyh.ttc", 0),    // 微软雅黑 (UI, zh)
    (r"C:\Windows\Fonts\msyh.ttf", 0),
    (r"C:\Windows\Fonts\simsun.ttc", 0),  // 宋体
    (r"C:\Windows\Fonts\segoeui.ttf", 0), // Segoe UI (en)
    (r"C:\Windows\Fonts\arial.ttf", 0),
    (r"C:\Windows\Fonts\tahoma.ttf", 0),
];


pub struct Text {
    font: Option<PxScaleFont<FontVec>>,
    /// (glyph_id, scale_bits) -> coverage bitmap + offset relative to pen pos.
    cache: HashMap<(u16, u32), CachedGlyph>,
    pub size: f32,
}

struct CachedGlyph {
    w: i32,
    h: i32,
    /// Offset from pen position (baseline origin) to bitmap top-left.
    off_x: i32,
    off_y: i32,
    data: Vec<u8>,
}

impl Text {
    fn load_from(candidates: &[(&str, u32)], size: f32) -> Text {
        for (path, index) in candidates {
            if let Ok(data) = std::fs::read(path) {
                if let Ok(f) = FontVec::try_from_vec_and_index(data, *index) {
                    return Text {
                        font: Some(PxScaleFont { font: f, scale: PxScale { x: size, y: size } }),
                        cache: HashMap::new(),
                        size,
                    };
                }
            }
        }
        // Without any font we simply draw no text (still fully usable).
        Text {
            font: None,
            cache: HashMap::new(),
            size: 0.0,
        }
    }

    /// Try the candidate list; the first parseable font wins.
    pub fn load(size: f32) -> Text {
        Self::load_from(FONT_CANDIDATES, size)
    }


    pub fn available(&self) -> bool {
        self.font.is_some()
    }

    pub fn set_size(&mut self, size: f32) {
        if let Some(f) = self.font.as_mut() {
            if (self.size - size).abs() > f32::EPSILON {
                f.scale = PxScale { x: size, y: size };
                self.size = size;
                self.cache.clear();
            }
        }
    }

    fn glyph_bitmap(&mut self, ch: char) -> Option<&CachedGlyph> {
        let Some(font) = self.font.as_ref() else {
            return None;
        };
        let id = font.glyph_id(ch);
        let scale_bits = (font.scale.y * 4.0).round() as u32; // 0.25px granularity
        let key = (id.0, scale_bits);
        if !self.cache.contains_key(&key) {
            let scale = PxScale {
                x: scale_bits as f32 / 4.0,
                y: scale_bits as f32 / 4.0,
            };
            let glyph = Glyph {
                id,
                scale,
                position: Point { x: 0.0, y: 0.0 },
            };
            let cached = match font.outline_glyph(glyph) {
                Some(og) => {
                    let bounds = og.px_bounds();
                    let w = (bounds.width().ceil() as i32).max(1);
                    let h = (bounds.height().ceil() as i32).max(1);
                    let mut data = vec![0u8; (w * h) as usize];
                    og.draw(|x, y, c| {
                        let (x, y) = (x as i32, y as i32);
                        if x < w && y < h {
                            let i = (y * w + x) as usize;
                            // Max-blend so overlapping coverage stays solid.
                            data[i] = (data[i] as f32).max(c * 255.0).min(255.0) as u8;
                        }
                    });
                    CachedGlyph {
                        w,
                        h,
                        off_x: bounds.min.x.round() as i32,
                        off_y: bounds.min.y.round() as i32,
                        data,
                    }
                }
                None => CachedGlyph {
                    w: 0,
                    h: 0,
                    off_x: 0,
                    off_y: 0,
                    data: Vec::new(),
                },
            };
            self.cache.insert(key, cached);
        }
        self.cache.get(&key)
    }

    fn advance(&mut self, ch: char) -> f32 {
        match self.font.as_ref() {
            Some(f) => f.h_advance(f.glyph_id(ch)),
            None => 0.0,
        }
    }

    /// Draw `s` with its top-left at (x, y). Returns the pen advance width.
    /// `color` is BGRA (matching the BGRA canvas surface).
    pub fn draw(
        &mut self,
        canvas: &mut crate::gfx::canvas::Canvas,
        x: f32,
        y: f32,
        s: &str,
        color: [u8; 4],
    ) -> f32 {
        if !self.available() || s.is_empty() {
            return 0.0;
        }
        let [cr, cg, cb, ca] = color;
        let mut pen_x = x;
        let baseline = y + self.size * 0.8; // rough baseline for top-left layout
        for ch in s.chars() {
            let adv = self.advance(ch);
            if ch.is_whitespace() {
                pen_x += adv;
                continue;
            }
            let g = self.glyph_bitmap(ch);
            if let Some(g) = g {
                if !g.data.is_empty() {
                    let gx = (pen_x + g.off_x as f32).round() as i32;
                    let gy = (baseline + g.off_y as f32).round() as i32;
                    blit_glyph(canvas, g, gx, gy, cr, cg, cb, ca);
                }
            }
            pen_x += adv;
        }
        pen_x - x
    }

    /// Measure without drawing.
    pub fn measure(&mut self, s: &str) -> (f32, f32) {
        if !self.available() {
            return (0.0, 0.0);
        }
        let mut w = 0.0f32;
        for ch in s.chars() {
            w += self.advance(ch);
        }
        (w, self.size * 1.2)
    }
}

fn blit_glyph(
    canvas: &mut crate::gfx::canvas::Canvas,
    g: &CachedGlyph,
    gx: i32,
    gy: i32,
    cr: u8,
    cg: u8,
    cb: u8,
    ca: u8,
) {
    // Reuse Canvas::blit_scaled via a tiny 1:1 bitmap; glyphs are small.
    let mut bm = crate::gfx::canvas::Bitmap::new(g.w, g.h);
    for (i, a) in g.data.iter().enumerate() {
        let a = *a as u32;
        bm.px[i] = [
            ((cr as u32 * a) / 255) as u8,
            ((cg as u32 * a) / 255) as u8,
            ((cb as u32 * a) / 255) as u8,
            (((ca as u32 * a) / 255).min(255)) as u8,
        ];
    }
    canvas.blit_scaled(&bm, (gx, gy, g.w, g.h), None, false, 1.0, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_loads_and_measures() {
        let mut t = Text::load(12.0);
        assert!(t.available(), "no system font could be parsed");
        let (w, h) = t.measure("记事本abc");
        assert!(w > 0.0, "measure failed");
        assert!(h > 0.0);
    }
}
