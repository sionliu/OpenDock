//! Dock frame composition: geometry, layout update, drawing.

use crate::config::Settings;
use crate::dock::layout::{self, Params};
use crate::dock::win::{present, DockWin};
use crate::gfx::canvas::Canvas;
use crate::monitors::MonitorInfo;

pub struct Geom {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub bar_h: i32,
    pub headroom: i32,
    pub pad: f32,
    pub icon: f32,
    pub spacing: f32,
    pub arrow: f32,
    pub refl_zone: f32,
    pub content_w: f32,
    pub growth: f32,
}

impl Geom {
    pub fn max_scroll_hint(&self) -> f32 {
        if self.width as f32 >= self.content_w + self.arrow * 2.0 {
            0.0
        } else {
            (self.content_w + self.growth + self.arrow * 2.0 - self.width as f32).max(0.0)
        }
    }
}

/// Window geometry derived from settings + monitor + item count.
pub fn geometry(settings: &Settings, mon: &MonitorInfo, n_items: usize) -> Geom {
    let sc = crate::monitors::scale(mon.dpi);
    let f = |v: f32| v * sc;
    let bar_h = f(settings.appearance.dock_height as f32).round() as i32;
    let icon = f(settings.appearance.icon_size as f32);
    let spacing = f(settings.appearance.icon_spacing as f32);
    let pad = f(6.0);
    let arrow = f(28.0);
    let content_w = pad * 2.0 + n_items as f32 * icon + (n_items.saturating_sub(1)) as f32 * spacing;
    // Room so that magnified icons never reach the window edge.
    let growth = layout::max_growth(
        icon,
        spacing,
        n_items,
        settings.animation.magnify_scale,
    );
    let mon_w = mon.rc_monitor.right - mon.rc_monitor.left;
    let max_w = mon_w as f32 * settings.position.max_width_ratio;
    // Same criterion as layout(): overflow only when even the full needed
    // width (content + magnification room + arrow zones) exceeds the cap.
    let needed = content_w + growth + arrow * 2.0;
    let width = if needed > max_w {
        max_w.round() as i32
    } else {
        (needed.max(f(80.0))).round() as i32
    };
    let magnify_room =
        (settings.animation.magnify_scale - 1.0).max(0.0) * icon + f(settings.animation.bounce_height as f32) + f(8.0);
    let headroom = magnify_room.max(f(38.0)).round() as i32;
    let height = bar_h + headroom;
    let refl_zone = (settings.appearance.reflection_ratio * icon)
        .min((bar_h as f32 - 2.0 * pad - icon).max(0.0))
        .max(0.0);

    let work = &mon.rc_work;
    let margin = f(settings.position.margin as f32).round() as i32;
    let (x, y) = match (settings.position.align.as_str(), settings.position.edge.as_str()) {
        ("left", "bottom") => (work.left, work.bottom - margin - height),
        ("right", "bottom") => (work.right - width, work.bottom - margin - height),
        (_, "bottom") => (
            work.left + ((work.right - work.left) - width) / 2,
            work.bottom - margin - height,
        ),
        ("left", _) => (work.left, work.top + margin),
        ("right", _) => (work.right - width, work.top + margin),
        (_, _) => (work.left + ((work.right - work.left) - width) / 2, work.top + margin),
    };
    Geom {
        x,
        y,
        width,
        height,
        bar_h,
        headroom,
        pad,
        icon,
        spacing,
        arrow,
        refl_zone,
        content_w,
        growth,
    }
}

/// Recompute icon rects from current scales/scroll/cursor and cache them.
pub fn update_layout(win: &mut DockWin, _settings: &Settings, _cursor_x: Option<f32>) {
    let n = win.scales.len();
    let bar_top = if win.edge_top { 0.0 } else { (win.h - win.bar_h) as f32 };
    let ones = vec![1.0f32; n];
    let base = layout::layout(&Params {
        scales: &ones,
        view_w: win.w as f32,
        bar_top,
        bar_h: win.bar_h as f32,
        icon: win.icon_base,
        spacing: win.spacing,
        pad: win.pad,
        refl_zone: win.refl_zone,
        edge_top: win.edge_top,
        arrow_zone: win.arrow_zone,
        scroll: win.scroll,
        growth: win.growth,
    });
    win.base_centers = base
        .rects
        .iter()
        .map(|r| r.0 + r.2 / 2.0)
        .collect();
    let out = layout::layout(&Params {
        scales: &win.scales,
        view_w: win.w as f32,
        bar_top,
        bar_h: win.bar_h as f32,
        icon: win.icon_base,
        spacing: win.spacing,
        pad: win.pad,
        refl_zone: win.refl_zone,
        edge_top: win.edge_top,
        arrow_zone: win.arrow_zone,
        scroll: win.scroll,
        growth: win.growth,
    });
    win.rects = out.rects;
    win.overflow = out.overflow;
    win.max_scroll = out.max_scroll;
}

/// Index of the icon under (x, y) in client coords.
pub fn hit_index(win: &DockWin, x: f32, y: f32) -> Option<usize> {
    layout::hit_test(&win.rects, x, y)
}

/// Compose + present one frame.
pub fn render(win: &mut DockWin) {
    if win.pix.is_null() || win.w <= 0 || win.h <= 0 {
        return;
    }
    let settings = win.app.settings.lock().unwrap().clone();
    let cursor_x = if win.mouse_in { Some(win.cursor.0 as f32) } else { None };
    update_layout(win, &settings, cursor_x);

    unsafe {
        let mut canvas = Canvas::from_dib(win.w, win.h, win.pix);
        canvas.clear();
        draw(win, &mut canvas, &settings);
        present(win);
    }
}

fn draw(win: &mut DockWin, canvas: &mut Canvas, s: &Settings) {
    let a = &s.appearance;
    let sc = win.sc;
    let bg = crate::util::parse_hex_color(&a.background_color).unwrap_or([30, 30, 46]);
    let radius = (a.corner_radius as f32 * sc).round() as i32;
    let bar_y = if win.edge_top { 0 } else { win.h - win.bar_h };
    // The bar background breathes with the current magnified row width; the
    // window is sized with growth room so icons are never clipped.
    let (bar_x, bar_w) = if win.overflow || win.rects.is_empty() {
        (0, win.w)
    } else {
        let first = win.rects.first().unwrap();
        let last = win.rects.last().unwrap();
        let x0 = ((first.0 - win.pad).round() as i32).max(0);
        let x1 = ((last.0 + last.2 + win.pad).round() as i32).min(win.w);
        (x0, (x1 - x0).max(win.bar_h.min(win.w)))
    };
    let bar = (bar_x, bar_y, bar_w, win.bar_h);
    let bar_bottom = bar_y + win.bar_h;

    canvas.fill_round_rect(
        bar,
        radius,
        [
            bg[2],
            bg[1],
            bg[0],
            (a.background_opacity.clamp(0.05, 1.0) * 255.0) as u8,
        ],
        1.0,
    );

    let clip_x = if win.overflow {
        (win.arrow_zone as i32, win.w - win.arrow_zone as i32)
    } else {
        (0, win.w)
    };

    let bounce_h = s.animation.bounce_height as f32 * sc;
    let bounce_t = (s.animation.bounce_duration_ms as f32 / 1000.0).max(0.05);
    let bdir: f32 = if win.edge_top { 1.0 } else { -1.0 };

    let n = s.items.len().min(win.scales.len()).min(win.rects.len());
    for i in 0..n {
        let scale = win.scales[i];
        let w_i = win.icon_base * scale;
        let h_i = w_i;
        let mut x = *win.x_smooth.get(i).unwrap_or(&0.0);
        if x < 0.0 {
            x = win.rects.get(i).map(|r| r.0).unwrap_or(x);
        }
        // Real y from the layout; the bounce offsets it transiently.
        let mut y = win.rects.get(i).map(|r| r.1).unwrap_or(0.0);
        if let Some(start) = win.bounce.get(i).copied().flatten() {
            let t = start.elapsed().as_secs_f32() / bounce_t;
            if t < 1.0 {
                let off = bounce_h * (std::f32::consts::PI * t).sin();
                y += bdir * off;
            }
        }
        if let Some(d) = win.drag.as_ref() {
            if d.idx == i {
                let dx = win.cursor.0 as f32 - d.grab_dx;
                x = dx.clamp(win.pad, (win.w as f32 - win.pad - w_i).max(win.pad));
            }
        }

        let pressed = win.press_idx == Some(i);
        let alpha = if pressed { 0.85 } else { 1.0 };
        let mips = crate::icons::get(&s.items[i].path);

        let (rx, ry, rw, rh) = (x.round() as i32, y.round() as i32, w_i.round() as i32, h_i.round() as i32);
        if rw <= 0 || rh <= 0 {
            continue;
        }
        match &mips {
            Some(m) => {
                let src = m.pick(rw);
                canvas.blit_scaled(src, (rx, ry, rw, rh), Some(clip_x), false, alpha, None);
            }
            None => {
                // Placeholder while the icon loads.
                canvas.fill_round_rect(
                    (rx + 2, ry + 2, rw - 4, rh - 4),
                    ((rw as f32 * 0.22) as i32).max(2),
                    [200, 190, 190, 40],
                    1.0,
                );
                canvas.stroke_round_rect(
                    (rx + 2, ry + 2, rw - 4, rh - 4),
                    ((rw as f32 * 0.22) as i32).max(2),
                    1.2,
                    [255, 255, 255, 50],
                );
            }
        }

        // Reflection (bottom dock only), attached to the icon bottom.
        if !win.edge_top && a.reflection_ratio > 0.0 {
            let refl_y = ry as f32 + rh as f32;
            let max_refl = (bar_bottom as f32 - refl_y).max(0.0);
            let refl_h = (a.reflection_ratio * h_i).min(max_refl).round() as i32;
            if refl_h > 2 {
                if let Some(m) = &mips {
                    let src = m.pick(rw);
                    canvas.blit_scaled(
                        src,
                        (rx, refl_y.round() as i32, rw, refl_h),
                        Some(clip_x),
                        true,
                        a.reflection_opacity * alpha,
                        Some((0.0, 1.0, 0.04)),
                    );
                }
            }
        }
    }

    // Scroll arrows.
    if win.overflow {
        let cy = bar_y as f32 + win.bar_h as f32 / 2.0;
        let hover = win.arrow_hover;
        let (lc, rc) = (
            win.scroll > 0.5,
            win.scroll < win.max_scroll - 0.5,
        );
        if lc {
            let c = if hover < 0 { 220u8 } else { 130u8 };
            let cx = win.arrow_zone / 2.0;
            canvas.fill_segment((cx + 4.0, cy - 8.0), (cx - 3.0, cy), 2.2, [255, 255, 255, c]);
            canvas.fill_segment((cx - 3.0, cy), (cx + 4.0, cy + 8.0), 2.2, [255, 255, 255, c]);
        }
        if rc {
            let c = if hover > 0 { 220u8 } else { 130u8 };
            let cx = win.w as f32 - win.arrow_zone / 2.0;
            canvas.fill_segment((cx - 4.0, cy - 8.0), (cx + 3.0, cy), 2.2, [255, 255, 255, c]);
            canvas.fill_segment((cx + 3.0, cy), (cx - 4.0, cy + 8.0), 2.2, [255, 255, 255, c]);
        }
    }

    // Tooltip.
    if win.tip_shown && win.text.available() {
        if let Some(idx) = win.hover_idx {
            if let Some(item) = s.items.get(idx) {
                if let Some(rect) = win.rects.get(idx) {
                    win.text.set_size(12.0 * sc);
                    let (tw, th) = win.text.measure(&item.label);
                    if tw > 0.0 {
                        let pw = (tw + 18.0).round() as i32;
                        let ph = (th + 10.0).round() as i32;
                        let ix = rect.0 + rect.2 / 2.0;
                        let tx_raw = (ix - pw as f32 / 2.0).round();
                        let tx = tx_raw.max(2.0).min((win.w - pw - 2).max(2) as f32) as i32;
                        let ty = if win.edge_top {
                            bar_bottom + 6
                        } else {
                            (rect.1 - ph as f32 - 6.0).round() as i32
                        };
                        canvas.fill_round_rect((tx, ty, pw, ph), (6.0 * sc).round() as i32, [14, 10, 10, 200], 1.0);
                        win.text.draw(canvas, tx as f32 + 9.0, ty as f32 + 5.0, &item.label, [245, 240, 240, 235]);
                    }
                }
            }
        }
    }
}

/// Arrow hover zone bookkeeping (called from the tick before drawing).
pub fn update_arrow_hover(win: &mut DockWin) {
    win.arrow_hover = 0;
    if !win.mouse_in || !win.overflow {
        return;
    }
    let bar_y = if win.edge_top { 0 } else { win.h - win.bar_h };
    let in_bar = win.cursor.1 >= bar_y && win.cursor.1 <= bar_y + win.bar_h;
    if !in_bar {
        return;
    }
    let x = win.cursor.0;
    if x < win.arrow_zone as i32 {
        win.arrow_hover = -1;
    } else if x >= win.w - win.arrow_zone as i32 {
        win.arrow_hover = 1;
    }
}
