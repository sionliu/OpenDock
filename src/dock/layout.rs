//! Dock layout math: pure functions from (items, scales, scroll, cursor) to
//! per-icon rectangles. All values are physical pixels. Testable without any
//! window or Win32 involvement.

/// Layout request.
pub struct Params<'a> {
    /// Per-item visual scale (1.0 = base size), len == n_items.
    pub scales: &'a [f32],
    /// Bar width (== window client width), physical px.
    pub view_w: f32,
    /// Bar rect top within the window, physical px.
    pub bar_top: f32,
    /// Bar height, physical px.
    pub bar_h: f32,
    /// Base icon size, physical px.
    pub icon: f32,
    /// Gap between icons, physical px.
    pub spacing: f32,
    /// Bar inner padding, physical px.
    pub pad: f32,
    /// Reserved reflection strip inside the bar (bottom edge), physical px.
    pub refl_zone: f32,
    /// Icons anchored at the top edge of the bar (edge=top dock).
    pub edge_top: bool,
    /// Width reserved for a scroll arrow at each end when overflowing.
    pub arrow_zone: f32,
    /// Current scroll offset, physical px.
    pub scroll: f32,
    /// Extra horizontal room the bar needs at peak magnification (the window
    /// is sized to include it; the bar background breathes within).
    pub growth: f32,
}

/// Layout result.
pub struct Out {
    /// Icon rects (x, y, w, h) in window coordinates. Order matches `scales`.
    pub rects: Vec<(f32, f32, f32, f32)>,
    /// Width the content would occupy without any clipping.
    #[cfg_attr(not(test), allow(dead_code))]
    pub content_w: f32,
    /// Max scroll offset (>= 0). 0 means no overflow.
    pub max_scroll: f32,
    pub overflow: bool,
}

/// macOS-style fish-eye magnification falloff.
#[inline]
pub fn magnify_target(dist: f32, radius: f32, scale_max: f32) -> f32 {
    if scale_max <= 1.0 || dist >= radius {
        return 1.0;
    }
    let t = (1.0 - dist / radius).clamp(0.0, 1.0);
    1.0 + (scale_max - 1.0) * 0.5 * (1.0 - (std::f32::consts::PI * t).cos())
}

/// Worst-case width growth of the icon row at peak magnification, sampled at
/// a few cursor positions. Used to size the window so magnified icons are
/// never clipped by the window edge.
pub fn max_growth(icon: f32, spacing: f32, n: usize, magnify: f32) -> f32 {
    if magnify <= 1.0 || n == 0 {
        return 0.0;
    }
    let radius = icon * 2.2;
    let step = icon + spacing;
    let total_base = n as f32 * icon + (n.saturating_sub(1)) as f32 * spacing;
    let mut best = 0.0f32;
    // Sample the cursor at each icon center and at the row middle.
    let mut samples = Vec::with_capacity(n + 1);
    for i in 0..n {
        samples.push(i as f32 * step + icon / 2.0);
    }
    samples.push(total_base / 2.0);
    for c in samples {
        let mut total = 0.0f32;
        for i in 0..n {
            let center = i as f32 * step + icon / 2.0;
            total += icon * magnify_target((c - center).abs(), radius, magnify);
        }
        best = best.max(total - total_base);
    }
    best
}

pub fn layout(p: &Params) -> Out {
    let n = p.scales.len();
    let base_w = p.icon;
    let content_w = p.pad * 2.0 + n as f32 * base_w + (n.saturating_sub(1)) as f32 * p.spacing;
    let arrow = if content_w + p.growth > p.view_w { p.arrow_zone } else { 0.0 };
    let max_scroll = (content_w + p.growth + arrow * 2.0 - p.view_w).max(0.0);
    let scroll = p.scroll.min(max_scroll);
    let overflow = max_scroll > 0.5;

    // Scaled widths.
    let widths: Vec<f32> = p.scales.iter().map(|s| base_w * s).collect();

    // Horizontal placement: centered when it fits (so magnification grows
    // symmetrically), scroll-anchored when overflowing.
    let total: f32 = widths.iter().sum::<f32>() + (n.saturating_sub(1)) as f32 * p.spacing;
    let mut x = if overflow {
        p.pad + arrow - scroll
    } else {
        (p.view_w - total) / 2.0
    };

    // Vertical anchoring: icons sit on the inner edge of the bar; bottom-edge
    // docks reserve a reflection strip below the icons.
    let bar_bottom = p.bar_top + p.bar_h;
    let icon_anchor = if p.edge_top {
        p.bar_top + p.pad
    } else {
        bar_bottom - p.pad - p.refl_zone
    };

    let mut rects = Vec::with_capacity(n);
    for w in widths {
        // Bottom-edge:  is the icon BOTTOM; top-edge: it is the TOP.
        let y = if p.edge_top { icon_anchor } else { icon_anchor - w };
        rects.push((x, y, w, w));
        x += w + p.spacing;
    }

    Out {
        rects,
        content_w,
        max_scroll,
        overflow,
    }
}

/// Index of the icon under (x, y), with a small slack for the reflection and
/// magnified growth.
pub fn hit_test(rects: &[(f32, f32, f32, f32)], x: f32, y: f32) -> Option<usize> {
    for (i, r) in rects.iter().enumerate() {
        let (rx, ry, rw, rh) = *r;
        if x >= rx - 2.0 && x < rx + rw + 2.0 && y >= ry - 6.0 && y < ry + rh + 6.0 {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p<'a>(scales: &'a [f32], n: usize, view_w: f32) -> Params<'a> {
        assert_eq!(scales.len(), n);
        Params {
            scales,
            view_w,
            bar_top: 60.0,
            bar_h: 100.0,
            icon: 40.0,
            spacing: 10.0,
            pad: 10.0,
            refl_zone: 12.0,
            edge_top: false,
            arrow_zone: 30.0,
            scroll: 0.0,
            growth: 0.0,
        }
    }

    #[test]
    fn simple_layout_centers_content() {
        let scales = vec![1.0; 3];
        let out = layout(&p(&scales, 3, 400.0));
        // icons+gaps = 3*40 + 2*10 = 140; centered start = (400-140)/2 = 130
        assert_eq!(out.rects[0].0, 130.0);
        assert_eq!(out.rects[1].0, 180.0);
        assert_eq!(out.rects[2].0, 230.0);
        assert_eq!(out.content_w, 160.0);
        assert!(!out.overflow);
        assert_eq!(out.max_scroll, 0.0);
        // Vertical: bottom-anchored above the reflection strip.
        // anchor = 60+100-10-12 = 138; icon top = 138-40 = 98
        assert_eq!(out.rects[0].1, 98.0);
        assert_eq!(out.rects[0].3, 40.0);
    }

    #[test]
    fn top_edge_anchors_down() {
        let scales = vec![1.0; 2];
        let mut pp = p(&scales, 2, 400.0);
        pp.edge_top = true;
        pp.refl_zone = 12.0;
        let out = layout(&pp);
        // anchor = bar_top + pad = 70; icon top = 70
        assert_eq!(out.rects[0].1, 70.0);
    }

    #[test]
    fn magnify_falloff_shape() {
        assert_eq!(magnify_target(200.0, 80.0, 2.0), 1.0);
        assert_eq!(magnify_target(0.0, 80.0, 2.0), 2.0);
        let mid = magnify_target(40.0, 80.0, 2.0);
        assert!((mid - 1.5).abs() < 1e-4, "mid={mid}");
        let quarter = magnify_target(60.0, 80.0, 2.0);
        assert!(quarter > 1.0 && quarter < 1.5, "quarter={quarter}");
    }

    #[test]
    fn overflow_adds_arrows_and_scroll() {
        let scales = vec![1.0; 30]; // content = 20 + 30*40 + 29*10 = 1510
        let out = layout(&p(&scales, 30, 400.0));
        assert!(out.overflow);
        // max_scroll = 1510 + 60 - 400 = 1170
        assert!((out.max_scroll - 1170.0).abs() < 0.01, "{}", out.max_scroll);
        // First icon starts left of the visible area when scrolled right.
        let mut pp = p(&scales, 30, 400.0);
        pp.scroll = 1170.0;
        let out = layout(&pp);
        // x = 10 + 30 - 1170 = -1130
        assert_eq!(out.rects[0].0, -1130.0);
        // Last icon fully visible at the right.
        let last = out.rects[29];
        assert!(last.0 + last.2 <= 400.0 - 30.0 + 0.01, "{}", last.0);
    }

    #[test]
    fn growth_never_clips_edges() {
        // With magnification the window needs extra room; overflow only when
        // even that doesn't fit.
        let scales = vec![1.0; 3];
        let mut pp = p(&scales, 3, 400.0);
        pp.growth = max_growth(40.0, 10.0, 3, 1.6);
        assert!(pp.growth > 0.0);
        let out = layout(&pp);
        assert!(!out.overflow);
        assert_eq!(out.max_scroll, 0.0);
        // A tiny window with growth must overflow (arrows), not clip.
        let mut small = p(&scales, 3, 170.0);
        small.growth = pp.growth;
        let out = layout(&small);
        assert!(out.overflow);
    }

    #[test]
    fn hit_test_works() {
        let rects = vec![(10.0, 98.0, 40.0, 40.0), (60.0, 98.0, 40.0, 40.0)];
        assert_eq!(hit_test(&rects, 30.0, 100.0), Some(0));
        assert_eq!(hit_test(&rects, 80.0, 100.0), Some(1));
        assert_eq!(hit_test(&rects, 55.0, 100.0), None);
        assert_eq!(hit_test(&rects, 30.0, 20.0), None);
    }
}
