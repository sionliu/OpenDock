//! A tiny CPU rasterizer over a premultiplied-BGRA pixel buffer.
//!
//! The buffer is usually the memory of a `CreateDIBSection` bitmap that gets
//! presented with `UpdateLayeredWindow(ULW_ALPHA)`; pixels with alpha 0 are
//! click-through by the system. All compositing happens in premultiplied
//! space with the classic `over` operator.

#[derive(Clone)]
pub struct Bitmap {
    pub w: i32,
    pub h: i32,
    /// Premultiplied RGBA.
    pub px: Vec<[u8; 4]>,
}

impl Bitmap {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            px: vec![[0, 0, 0, 0]; (w.max(0) as usize) * (h.max(0) as usize)],
        }
    }

    #[inline]
    fn px_mut(&mut self, x: i32, y: i32) -> Option<&mut [u8; 4]> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        self.px.get_mut((y as usize) * self.w as usize + x as usize)
    }
}

/// Borrowed writable view of a DIB's memory.
pub struct Canvas {
    pub w: i32,
    pub h: i32,
    ptr: *mut [u8; 4],
}

unsafe impl Send for Canvas {}

impl Canvas {
    /// # Safety
    /// `ptr` must point to `w * h` premultiplied BGRA pixels (DIB row order
    /// top-down) and stay valid for the lifetime of the canvas.
    pub unsafe fn from_dib(w: i32, h: i32, ptr: *mut u8) -> Self {
        Canvas {
            w,
            h,
            ptr: ptr as *mut [u8; 4],
        }
    }

    #[inline]
    fn row(&mut self, y: i32) -> &mut [[u8; 4]] {
        debug_assert!(y >= 0 && y < self.h);
        unsafe {
            std::slice::from_raw_parts_mut(
                self.ptr.offset(y as isize * self.w as isize),
                self.w.max(0) as usize,
            )
        }
    }

    pub fn clear(&mut self) {
        for y in 0..self.h {
            for p in self.row(y) {
                *p = [0, 0, 0, 0];
            }
        }
    }

    /// `over` composite of a premultiplied color onto one pixel.
    #[inline]
    fn over(dst: &mut [u8; 4], src: [u8; 4]) {
        if src[3] == 255 {
            *dst = src;
            return;
        }
        let sa = src[3] as u32;
        let inv = 255 - sa;
        for i in 0..3 {
            let v = src[i] as u32 + (dst[i] as u32 * inv + 127) / 255;
            dst[i] = v.min(255) as u8;
        }
        let v = sa + (dst[3] as u32 * inv + 127) / 255;
        dst[3] = v.min(255) as u8;
    }

    /// Coverage-based rounded-rectangle fill. `color` is straight RGBA.
    pub fn fill_round_rect(
        &mut self,
        rect: (i32, i32, i32, i32),
        radius: i32,
        color: [u8; 4],
        alpha_mult: f32,
    ) {
        let (rx, ry, rw, rh) = rect;
        if rw <= 0 || rh <= 0 {
            return;
        }
        let r = radius.min(rw / 2).min(rh / 2).max(0) as f32;
        let cx = rx as f32 + rw as f32 / 2.0;
        let cy = ry as f32 + rh as f32 / 2.0;
        let hx = rw as f32 / 2.0 - r;
        let hy = rh as f32 / 2.0 - r;
        let [cr, cg, cb, ca] = color;
        let base_a = (ca as f32 * alpha_mult.clamp(0.0, 1.0)) as f32;
        if base_a <= 0.0 {
            return;
        }
        let x0 = rx.max(0);
        let y0 = ry.max(0);
        let x1 = (rx + rw).min(self.w);
        let y1 = (ry + rh).min(self.h);
        for y in y0..y1 {
            let py = y as f32 + 0.5 - cy;
            let row = self.row(y);
            for x in x0..x1 {
                let px = x as f32 + 0.5 - cx;
                // Rounded-rect SDF.
                let qx = px.abs() - hx;
                let qy = py.abs() - hy;
                let ox = qx.max(0.0);
                let oy = qy.max(0.0);
                let d = ox.hypot(oy).max(0.0) + qx.min(qy).min(0.0) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a = (base_a * cov) as u32;
                let src = [
                    ((cr as u32 * a) / 255) as u8,
                    ((cg as u32 * a) / 255) as u8,
                    ((cb as u32 * a) / 255) as u8,
                    a.min(255) as u8,
                ];
                Self::over(&mut row[x as usize], src);
            }
        }
    }

    /// Rounded-rect outline.
    pub fn stroke_round_rect(
        &mut self,
        rect: (i32, i32, i32, i32),
        radius: i32,
        width: f32,
        color: [u8; 4],
    ) {
        let (rx, ry, rw, rh) = rect;
        if rw <= 0 || rh <= 0 {
            return;
        }
        let r = radius.min(rw / 2).min(rh / 2).max(0) as f32;
        let cx = rx as f32 + rw as f32 / 2.0;
        let cy = ry as f32 + rh as f32 / 2.0;
        let hx = rw as f32 / 2.0 - r;
        let hy = rh as f32 / 2.0 - r;
        let [cr, cg, cb, ca] = color;
        let half = width * 0.5;
        let x0 = (rx as f32 - width).floor().max(0.0) as i32;
        let y0 = (ry as f32 - width).floor().max(0.0) as i32;
        let x1 = ((rx + rw) as f32 + width).ceil().min(self.w as f32) as i32;
        let y1 = ((ry + rh) as f32 + width).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            let py = y as f32 + 0.5 - cy;
            let row = self.row(y);
            for x in x0..x1 {
                let px = x as f32 + 0.5 - cx;
                let qx = px.abs() - hx;
                let qy = py.abs() - hy;
                let ox = qx.max(0.0);
                let oy = qy.max(0.0);
                let d = ox.hypot(oy).max(0.0) + qx.min(qy).min(0.0) - r;
                let cov = (half - d.abs()).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a = ((ca as f32 * cov) as u32).min(255);
                let src = [
                    ((cr as u32 * a) / 255) as u8,
                    ((cg as u32 * a) / 255) as u8,
                    ((cb as u32 * a) / 255) as u8,
                    a as u8,
                ];
                Self::over(&mut row[x as usize], src);
            }
        }
    }

    /// A thick line segment with round caps (used for chevrons).
    pub fn fill_segment(&mut self, a: (f32, f32), b: (f32, f32), radius: f32, color: [u8; 4]) {
        let [cr, cg, cb, ca] = color;
        if ca == 0 {
            return;
        }
        let (ax, ay) = a;
        let (bx, by) = b;
        let abx = bx - ax;
        let aby = by - ay;
        let len2 = abx * abx + aby * aby;
        let x0 = (ax.min(bx) - radius).floor().max(0.0) as i32;
        let y0 = (ay.min(by) - radius).floor().max(0.0) as i32;
        let x1 = (ax.max(bx) + radius).ceil().min(self.w as f32) as i32;
        let y1 = (ay.max(by) + radius).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let row = self.row(y);
            for x in x0..x1 {
                let pxc = x as f32 + 0.5 - ax;
                let pyc = py - ay;
                let t = if len2 > 0.0 {
                    ((pxc * abx + pyc * aby) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = pxc - t * abx;
                let dy = pyc - t * aby;
                let d = dx.hypot(dy) - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let al = ((ca as f32 * cov) as u32).min(255);
                let src = [
                    ((cr as u32 * al) / 255) as u8,
                    ((cg as u32 * al) / 255) as u8,
                    ((cb as u32 * al) / 255) as u8,
                    al as u8,
                ];
                Self::over(&mut row[x as usize], src);
            }
        }
    }

    /// Draw `src` scaled into `dst` with bilinear filtering.
    /// `flip_y` mirrors vertically (reflection), `fade_bottom` multiplies
    /// alpha linearly from 1.0 at the row `fade_start_frac` of the destination
    /// rect to `fade_end` at the bottom (reflection fade).
    pub fn blit_scaled(
        &mut self,
        src: &Bitmap,
        dst: (i32, i32, i32, i32),
        clip_x: Option<(i32, i32)>,
        flip_y: bool,
        alpha_mult: f32,
        fade: Option<(f32, f32, f32)>,
    ) {
        let (dx0, dy0, dw, dh) = dst;
        if dw <= 0 || dh <= 0 || src.w == 0 || src.h == 0 {
            return;
        }
        let mut cx0 = dx0.max(0);
        let mut cx1 = (dx0 + dw).min(self.w);
        if let Some((a, b)) = clip_x {
            cx0 = cx0.max(a);
            cx1 = cx1.min(b);
        }
        let cy0 = dy0.max(0);
        let cy1 = (dy0 + dh).min(self.h);
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        let sw = src.w as f32;
        let sh = src.h as f32;
        let alpha_mult = alpha_mult.clamp(0.0, 1.0);
        let xs = |x: i32| -> f32 {
            ((x - dx0) as f32 + 0.5) * sw / dw as f32 - 0.5
        };
        for y in cy0..cy1 {
            // Destination y -> source y.
            let sy = ((y - dy0) as f32 + 0.5) * sh / dh as f32 - 0.5;
            let sy = sy.clamp(0.0, sh - 1.0);
            let src_y = if flip_y { sh - 1.0 - sy } else { sy };
            let y_i = src_y as i32;
            let y_f = src_y - y_i as f32;
            let y1c = (y_i + 1).min(src.h - 1);
            // Reflection fade factor for this destination row.
            let fade_mult = match fade {
                None => 1.0,
                Some((start, end, end_mult)) => {
                    let t = (y - dy0) as f32 / dh as f32;
                    if t <= start {
                        1.0
                    } else if t >= end {
                        end_mult
                    } else {
                        1.0 + (end_mult - 1.0) * ((t - start) / (end - start))
                    }
                }
            };
            let row_alpha = alpha_mult * fade_mult;
            if row_alpha <= 0.0 {
                continue;
            }
            let row = self.row(y);
            let base = (y_i as usize) * src.w as usize;
            let base1 = (y1c as usize) * src.w as usize;
            for x in cx0..cx1 {
                let sx = xs(x).clamp(0.0, sw - 1.0);
                let x_i = sx as i32;
                let x_f = sx - x_i as f32;
                let x1c = (x_i + 1).min(src.w - 1) as usize;
                let x_i = x_i as usize;
                let p00 = src.px[base + x_i];
                let p10 = src.px[base + x1c];
                let p01 = src.px[base1 + x_i];
                let p11 = src.px[base1 + x1c];
                // Bilinear.
                let mut c = [0u8; 4];
                for i in 0..4 {
                    let top = p00[i] as f32 + (p10[i] as f32 - p00[i] as f32) * x_f;
                    let bot = p01[i] as f32 + (p11[i] as f32 - p01[i] as f32) * x_f;
                    c[i] = (top + (bot - top) * y_f).round().clamp(0.0, 255.0) as u8;
                }
                let a = ((c[3] as f32 * row_alpha) as u32).min(255) as u8;
                if a == 0 {
                    continue;
                }
                let src_px = [
                    ((c[0] as u32 * a as u32) / 255) as u8,
                    ((c[1] as u32 * a as u32) / 255) as u8,
                    ((c[2] as u32 * a as u32) / 255) as u8,
                    a,
                ];
                Self::over(&mut row[x as usize], src_px);
            }
        }
    }

    pub fn bitmap_from(&self) -> Bitmap {
        Bitmap {
            w: self.w,
            h: self.h,
            px: vec![[0, 0, 0, 0]; 0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_opaque_replaces() {
        let mut dst = [10u8, 20, 30, 255];
        Canvas::over(&mut dst, [200, 100, 50, 255]);
        assert_eq!(dst, [200, 100, 50, 255]);
    }

    #[test]
    fn over_transparent_keeps() {
        let mut dst = [10u8, 20, 30, 255];
        Canvas::over(&mut dst, [0, 0, 0, 0]);
        assert_eq!(dst, [10, 20, 30, 255]);
    }

    #[test]
    fn over_half_alpha_blends() {
        // 50%-alpha black (premultiplied [0,0,0,128]) over 100% white.
        let mut dst = [255u8, 255, 255, 255];
        Canvas::over(&mut dst, [0, 0, 0, 128]);
        assert!((dst[0] as i32 - 127).abs() <= 2, "got {}", dst[0]);
        assert_eq!(dst[3], 255);
    }

    #[test]
    fn round_rect_corner_alpha_zero() {
        let mut bm = Bitmap::new(40, 40);
        let mut c = Canvas {
            w: bm.w,
            h: bm.h,
            ptr: bm.px.as_mut_ptr(),
        };
        c.fill_round_rect((0, 0, 40, 40), 20, [255, 0, 0, 255], 1.0);
        // Exact corner pixel is outside the rounded shape.
        assert_eq!(bm.px[0][3], 0);
        // Center is fully covered.
        assert_eq!(bm.px[(20 * 40 + 20) as usize][3], 255);
    }

    #[test]
    fn blit_clip_and_scale() {
        let mut src = Bitmap::new(2, 2);
        src.px.fill([255, 255, 255, 255]);
        let mut bm = Bitmap::new(40, 40);
        let mut c = Canvas {
            w: bm.w,
            h: bm.h,
            ptr: bm.px.as_mut_ptr(),
        };
        c.blit_scaled(&src, (10, 10, 20, 20), Some((15, 25)), false, 1.0, None);
        // Inside clip: white; outside clip x: untouched.
        assert_eq!(bm.px[(20 * 40 + 20) as usize][3], 255);
        assert_eq!(bm.px[(20 * 40 + 11) as usize][3], 0);
        assert_eq!(bm.px[(20 * 40 + 30) as usize][3], 0);
    }

    #[test]
    fn blit_fade_weakens_bottom() {
        let mut src = Bitmap::new(4, 4);
        src.px.fill([255, 255, 255, 255]);
        let mut bm = Bitmap::new(8, 16);
        let mut c = Canvas {
            w: bm.w,
            h: bm.h,
            ptr: bm.px.as_mut_ptr(),
        };
        c.blit_scaled(&src, (0, 0, 8, 16), None, true, 1.0, Some((0.0, 1.0, 0.0)));
        let top = bm.px[(2 * 8 + 2) as usize][3];
        let bottom = bm.px[(14 * 8 + 2) as usize][3];
        // Fade starts at the top row: t=2/16 -> alpha ~223.
        assert_eq!(top, 223);
        // t=14/16 -> alpha ~31.
        assert!(bottom < 40, "bottom alpha {bottom}");
    }
}
