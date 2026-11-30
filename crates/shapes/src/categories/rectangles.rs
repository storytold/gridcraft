//! Rectangles and their corner variants.
//!
//! The nine presets share one family of ECMA-376 geometry: a rectangle whose corners are either
//! square, snipped (straight diagonal cut) or rounded (quarter arc). The adjustments follow the
//! preset definitions: `adj`/`adj1`/`adj2` are pinched to `0..=50000` and resolve as a fraction of
//! the shorter side, and the defaults reproduce Excel's stock appearance.

use std::f32::consts::{FRAC_PI_2, PI};

use super::fallback;
use crate::{Path, ShapePreset};

/// DrawingML's default corner adjustment: 16667/100000 of the shorter side.
const DEFAULT_ADJ: f32 = 16667.0 / 100000.0;
/// Samples per quarter arc; smooth at UI scale without bloating the path.
const ARC_STEPS: usize = 8;

/// `pin 0 adj 50000` expressed as a fraction of the shorter side.
fn adjustment(adj: f32) -> f32 {
    (adj / 100000.0).clamp(0.0, 0.5)
}

/// Append an arc's samples, excluding the current point, which must already be present.
fn push_arc(points: &mut Vec<[f32; 2]>, cx: f32, cy: f32, radius: f32, start: f32, sweep: f32) {
    if radius <= 0.0 {
        return;
    }
    for step in 1..=ARC_STEPS {
        let angle = start + sweep * step as f32 / ARC_STEPS as f32;
        points.push([cx + radius * angle.cos(), cy + radius * angle.sin()]);
    }
}

/// Append a line target, dropping it when it repeats the current point.
fn line_to(points: &mut Vec<[f32; 2]>, x: f32, y: f32) {
    if points.last() != Some(&[x, y]) {
        points.push([x, y]);
    }
}

fn closed(points: Vec<[f32; 2]>) -> Vec<Path> {
    vec![Path { points, closed: true }]
}

/// A closed polygon, dropping repeated vertices that a zero adjustment produces.
fn polygon(vertices: &[[f32; 2]]) -> Vec<Path> {
    let mut points = Vec::with_capacity(vertices.len());
    for &[x, y] in vertices {
        line_to(&mut points, x, y);
    }
    closed(points)
}

/// `roundRect`: every corner rounded.
fn round_rect(w: f32, h: f32) -> Vec<Path> {
    let r = w.min(h) * DEFAULT_ADJ;
    let mut points = vec![[0.0, r]];
    push_arc(&mut points, r, r, r, PI, FRAC_PI_2);
    line_to(&mut points, w - r, 0.0);
    push_arc(&mut points, w - r, r, r, 3.0 * FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, w, h - r);
    push_arc(&mut points, w - r, h - r, r, 0.0, FRAC_PI_2);
    line_to(&mut points, r, h);
    push_arc(&mut points, r, h - r, r, FRAC_PI_2, FRAC_PI_2);
    closed(points)
}

/// `round1Rect`: only the top-right corner rounded.
fn round1_rect(w: f32, h: f32) -> Vec<Path> {
    let r = w.min(h) * DEFAULT_ADJ;
    let mut points = vec![[0.0, 0.0]];
    line_to(&mut points, w - r, 0.0);
    push_arc(&mut points, w - r, r, r, 3.0 * FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, w, h);
    line_to(&mut points, 0.0, h);
    closed(points)
}

/// `round2SameRect`: both top corners rounded (`adj1`), both bottom corners rounded (`adj2`).
fn round2_same_rect(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let top = ss * adjustment(16667.0);
    let bottom = ss * adjustment(0.0);
    let mut points = vec![[top, 0.0]];
    line_to(&mut points, w - top, 0.0);
    push_arc(&mut points, w - top, top, top, 3.0 * FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, w, h - bottom);
    push_arc(&mut points, w - bottom, h - bottom, bottom, 0.0, FRAC_PI_2);
    line_to(&mut points, bottom, h);
    push_arc(&mut points, bottom, h - bottom, bottom, FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, 0.0, top);
    push_arc(&mut points, top, top, top, PI, FRAC_PI_2);
    closed(points)
}

/// `round2DiagRect`: top-left and bottom-right rounded (`adj1`), the other diagonal (`adj2`).
fn round2_diag_rect(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let first = ss * adjustment(16667.0);
    let second = ss * adjustment(0.0);
    let mut points = vec![[first, 0.0]];
    line_to(&mut points, w - second, 0.0);
    push_arc(&mut points, w - second, second, second, 3.0 * FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, w, h - first);
    push_arc(&mut points, w - first, h - first, first, 0.0, FRAC_PI_2);
    line_to(&mut points, second, h);
    push_arc(&mut points, second, h - second, second, FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, 0.0, first);
    push_arc(&mut points, first, first, first, PI, FRAC_PI_2);
    closed(points)
}

/// `snip1Rect`: only the top-right corner cut.
fn snip1_rect(w: f32, h: f32) -> Vec<Path> {
    let cut = w.min(h) * DEFAULT_ADJ;
    polygon(&[[0.0, 0.0], [w - cut, 0.0], [w, cut], [w, h], [0.0, h]])
}

/// `snip2SameRect`: both top corners cut (`adj1`), both bottom corners cut (`adj2`).
fn snip2_same_rect(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let top = ss * adjustment(16667.0);
    let bottom = ss * adjustment(0.0);
    polygon(&[
        [top, 0.0],
        [w - top, 0.0],
        [w, top],
        [w, h - bottom],
        [w - bottom, h],
        [bottom, h],
        [0.0, h - bottom],
        [0.0, top],
    ])
}

/// `snip2DiagRect`: top-right and bottom-left cut (`adj2`), the other diagonal cut by `adj1`.
fn snip2_diag_rect(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let first = ss * adjustment(0.0);
    let second = ss * adjustment(16667.0);
    polygon(&[
        [first, 0.0],
        [w - second, 0.0],
        [w, second],
        [w, h - first],
        [w - first, h],
        [second, h],
        [0.0, h - second],
        [0.0, first],
    ])
}

/// `snipRoundRect`: top-left rounded (`adj1`) and top-right cut (`adj2`).
fn snip_round_rect(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let round = ss * adjustment(16667.0);
    let cut = ss * adjustment(16667.0);
    let mut points = vec![[round, 0.0]];
    line_to(&mut points, w - cut, 0.0);
    line_to(&mut points, w, cut);
    line_to(&mut points, w, h);
    line_to(&mut points, 0.0, h);
    line_to(&mut points, 0.0, round);
    push_arc(&mut points, round, round, round, PI, FRAC_PI_2);
    closed(points)
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Rect => closed(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::RoundRect => round_rect(w, h),
        ShapePreset::Round1Rect => round1_rect(w, h),
        ShapePreset::Round2SameRect => round2_same_rect(w, h),
        ShapePreset::Round2DiagRect => round2_diag_rect(w, h),
        ShapePreset::Snip1Rect => snip1_rect(w, h),
        ShapePreset::Snip2SameRect => snip2_same_rect(w, h),
        ShapePreset::Snip2DiagRect => snip2_diag_rect(w, h),
        ShapePreset::SnipRoundRect => snip_round_rect(w, h),
        // Dispatch only routes `Category::Rectangles` here.
        _ => fallback(w, h),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::Category;

    const SIZES: [(f32, f32); 4] = [(120.0, 80.0), (40.0, 140.0), (90.0, 90.0), (2.0, 2.0)];

    fn presets() -> impl Iterator<Item = ShapePreset> {
        ShapePreset::ALL.into_iter().filter(|preset| preset.category() == Category::Rectangles)
    }

    #[test]
    fn every_preset_is_implemented_in_bounds() {
        for &(w, h) in &SIZES {
            for preset in presets() {
                let paths = path(preset, w, h);
                assert!(!paths.is_empty(), "{preset:?}: no paths");
                for path in &paths {
                    assert!(path.closed, "{preset:?}: filling shape must be closed");
                    assert!(!path.points.is_empty(), "{preset:?}: empty path");
                    assert!(path.points.len() >= 4, "{preset:?}: a rectangle needs at least 4 points");
                    for &[x, y] in &path.points {
                        assert!(x.is_finite() && y.is_finite(), "{preset:?}: non-finite point");
                        assert!(
                            (-0.01..=w + 0.01).contains(&x) && (-0.01..=h + 0.01).contains(&y),
                            "{preset:?}: ({x}, {y}) outside {w}x{h}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn round_rect_has_more_points_than_rect() {
        let rect = path(ShapePreset::Rect, 100.0, 60.0);
        let rounded = path(ShapePreset::RoundRect, 100.0, 60.0);
        assert_eq!(rect[0].points.len(), 4);
        assert!(
            rounded[0].points.len() > rect[0].points.len(),
            "roundRect {} points, rect {}",
            rounded[0].points.len(),
            rect[0].points.len()
        );
    }

    #[test]
    fn all_nine_variants_are_distinct() {
        let mut signatures = HashSet::new();
        for preset in presets() {
            let signature = format!("{:?}", path(preset, 100.0, 60.0)[0].points);
            assert!(signatures.insert(signature), "{preset:?} duplicates another variant");
        }
        assert_eq!(signatures.len(), 9);
    }
}
