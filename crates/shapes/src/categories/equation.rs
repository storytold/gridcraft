//! Equation shapes: plus, minus, multiply, divide, equal and not-equal.
//!
//! The plus, minus, divide and equal outlines follow the ECMA-376
//! `presetShapeDefinitions.xml` guides at their default adjustment values. Multiply is a
//! twelve-vertex X outline (arms are square-cut, notches meet at the centre of each edge) and
//! not-equal is the equal sign crossed by a full-height slash. Every path is a filled, closed
//! polygon inside the shape box.

use std::f32::consts::TAU;

use super::polygon;
use crate::{Path, PathFill, ShapePreset};

/// Default `adj1` shared by the equation presets, in 1/100000 of the shape extent.
const ADJ1: f32 = 23520.0;
/// Default `adj2` of the division sign (gap between the bar and the dots).
const DIV_GAP: f32 = 5880.0;
/// Default `adj3` of the division sign and `adj2` of equal/not-equal (dot radius / bar offset).
const ADJ3: f32 = 11760.0;
/// ECMA-376's bar half-length factor: 73490 / 200000 of the box extent.
const BAR_HALF: f32 = 73490.0 / 200000.0;

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::MathPlus => math_plus(w, h),
        ShapePreset::MathMinus => math_minus(w, h),
        ShapePreset::MathMultiply => math_multiply(w, h),
        ShapePreset::MathDivide => math_divide(w, h),
        ShapePreset::MathEqual => math_equal(w, h),
        ShapePreset::MathNotEqual => math_not_equal(w, h),
        _ => unreachable!("equation::path called with {preset:?}"),
    }
}

/// A closed circle approximated with 32 segments.
fn circle(cx: f32, cy: f32, radius: f32) -> Vec<[f32; 2]> {
    (0..32)
        .map(|i| {
            let angle = TAU * i as f32 / 32.0;
            [cx + radius * angle.cos(), cy + radius * angle.sin()]
        })
        .collect()
}

fn math_plus(w: f32, h: f32) -> Vec<Path> {
    let (hc, vc) = (w / 2.0, h / 2.0);
    let outer_x = w * BAR_HALF;
    let outer_y = h * BAR_HALF;
    // The arm thickness is proportional to the smaller side, as ECMA-376 derives it from `ss`.
    let arm = w.min(h) * ADJ1 / 200000.0;

    let x1 = hc - outer_x;
    let x2 = hc - arm;
    let x3 = hc + arm;
    let x4 = hc + outer_x;
    let y1 = vc - outer_y;
    let y2 = vc - arm;
    let y3 = vc + arm;
    let y4 = vc + outer_y;

    polygon(vec![[x1, y2], [x2, y2], [x2, y1], [x3, y1], [x3, y2], [x4, y2], [x4, y3], [x3, y3], [x3, y4], [x2, y4], [x2, y3], [x1, y3]])
}

fn math_minus(w: f32, h: f32) -> Vec<Path> {
    let (hc, vc) = (w / 2.0, h / 2.0);
    let dy = h * ADJ1 / 200000.0;
    let x1 = hc - w * BAR_HALF;
    let x2 = hc + w * BAR_HALF;

    polygon(vec![[x1, vc - dy], [x2, vc - dy], [x2, vc + dy], [x1, vc + dy]])
}

fn math_multiply(w: f32, h: f32) -> Vec<Path> {
    // Twelve-vertex outline of two crossing diagonal bars, laid out in a centred square of the
    // smaller side so the arms keep perpendicular (square-cut) ends on rectangular boxes. The
    // fractions come from the ECMA-376 `mathMultiply` guides at the default adjustment.
    let s = w.min(h);
    let p = |fx: f32, fy: f32| [(w - s) / 2.0 + s * fx, (h - s) / 2.0 + s * fy];
    polygon(vec![
        p(0.0866, 0.2530),
        p(0.2530, 0.0866),
        p(0.5000, 0.3336),
        p(0.7469, 0.0866),
        p(0.9134, 0.2530),
        p(0.6664, 0.5000),
        p(0.9134, 0.7469),
        p(0.7469, 0.9134),
        p(0.5000, 0.6664),
        p(0.2530, 0.9134),
        p(0.0866, 0.7469),
        p(0.3336, 0.5000),
    ])
}

fn math_divide(w: f32, h: f32) -> Vec<Path> {
    let (hc, vc) = (w / 2.0, h / 2.0);
    // ECMA-376 `mathDivide` guides: the radius is capped by the width before the gap is capped
    // by the space left between the dot and the bar, so the default 5880 gap clamps to 2930 on a
    // square box (2.93 at 100x100) and the dots never leave the frame.
    let a1 = ADJ1.clamp(1000.0, 36745.0);
    let max_radius = ((73490.0 - a1) / 4.0).min(36745.0 * w / h.max(1e-9)).max(0.0);
    let a3 = ADJ3.min(max_radius).max(0.0);
    let max_gap = (73490.0 - 4.0 * a3 - a1).max(0.0);
    let a2 = DIV_GAP.clamp(0.0, max_gap);
    let dy = h * a1 / 200000.0;
    let gap = h * a2 / 100000.0;
    let radius = h * a3 / 100000.0;

    let bar_top = vc - dy;
    let bar_bottom = vc + dy;
    let upper_centre = bar_top - gap - radius;
    let lower_centre = bar_bottom + gap + radius;

    let bar_left = hc - w * BAR_HALF;
    let bar_right = hc + w * BAR_HALF;

    vec![
        Path { points: circle(hc, upper_centre, radius), closed: true, hole: false, fill: PathFill::Normal },
        Path { points: circle(hc, lower_centre, radius), closed: true, hole: false, fill: PathFill::Normal },
        Path {
            points: vec![[bar_left, bar_top], [bar_right, bar_top], [bar_right, bar_bottom], [bar_left, bar_bottom]],
            closed: true,
            hole: false,
            fill: PathFill::Normal,
        },
    ]
}

fn math_equal(w: f32, h: f32) -> Vec<Path> {
    let (hc, vc) = (w / 2.0, h / 2.0);
    let bar_thickness = h * ADJ1 / 100000.0;
    let offset = h * ADJ3 / 200000.0;
    let x1 = hc - w * BAR_HALF;
    let x2 = hc + w * BAR_HALF;

    let upper_top = vc - offset - bar_thickness;
    let upper_bottom = vc - offset;
    let lower_top = vc + offset;
    let lower_bottom = vc + offset + bar_thickness;

    vec![
        Path {
            points: vec![[x1, upper_top], [x2, upper_top], [x2, upper_bottom], [x1, upper_bottom]],
            closed: true,
            hole: false,
            fill: PathFill::Normal,
        },
        Path {
            points: vec![[x1, lower_top], [x2, lower_top], [x2, lower_bottom], [x1, lower_bottom]],
            closed: true,
            hole: false,
            fill: PathFill::Normal,
        },
    ]
}

fn math_not_equal(w: f32, h: f32) -> Vec<Path> {
    // One exterior contour outlining the union of the two bars and the full-height slash: a
    // separate slash contour would stroke its own edges through both bars. The slash's left and
    // right edges are straight lines across the box, and the bars are wider than the slash at
    // every height, so the union boundary is these traced segments.
    let hc = w / 2.0;
    // Work in height fractions so a zero-height box needs no division: `MathNotEqual` at
    // `100×0` is accepted by `geometry` and must stay finite.
    let bar_f = ADJ1 / 100000.0;
    let offset_f = ADJ3 / 200000.0;
    let x1 = hc - w * BAR_HALF;
    let x2 = hc + w * BAR_HALF;
    let upper_top_f = 0.5 - offset_f - bar_f;
    let upper_bottom_f = 0.5 - offset_f;
    let lower_top_f = 0.5 + offset_f;
    let lower_bottom_f = 0.5 + offset_f + bar_f;
    let upper_top = upper_top_f * h;
    let upper_bottom = upper_bottom_f * h;
    let lower_top = lower_top_f * h;
    let lower_bottom = lower_bottom_f * h;
    // Slash edges: (0.64w, 0) -> (0.28w, h) on the left, (0.78w, 0) -> (0.42w, h) on the right.
    let lx = |fy: f32| w * (0.64 - 0.36 * fy);
    let rx = |fy: f32| w * (0.78 - 0.36 * fy);
    polygon(vec![
        [x1, upper_top],
        [lx(upper_top_f), upper_top],
        [w * 0.64, 0.0],
        [w * 0.78, 0.0],
        [rx(upper_top_f), upper_top],
        [x2, upper_top],
        [x2, upper_bottom],
        [rx(upper_bottom_f), upper_bottom],
        [rx(lower_top_f), lower_top],
        [x2, lower_top],
        [x2, lower_bottom],
        [rx(lower_bottom_f), lower_bottom],
        [w * 0.42, h],
        [w * 0.28, h],
        [lx(lower_bottom_f), lower_bottom],
        [x1, lower_bottom],
        [x1, lower_top],
        [lx(lower_top_f), lower_top],
        [lx(upper_bottom_f), upper_bottom],
        [x1, upper_bottom],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry;

    const PRESETS: [ShapePreset; 6] = [
        ShapePreset::MathPlus,
        ShapePreset::MathMinus,
        ShapePreset::MathMultiply,
        ShapePreset::MathDivide,
        ShapePreset::MathEqual,
        ShapePreset::MathNotEqual,
    ];
    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    #[test]
    fn equation_shapes_are_filled_outlines_inside_the_box() {
        for preset in PRESETS {
            for (w, h) in SIZES {
                let paths = geometry(preset, w, h);
                assert!(!paths.is_empty(), "{}: no paths", preset.xml_name());
                for path in &paths {
                    assert!(path.closed, "{}: open path", preset.xml_name());
                    assert!(path.points.len() >= 3, "{}: degenerate path", preset.xml_name());
                    for &[x, y] in &path.points {
                        assert!((0.0..=w).contains(&x) && (0.0..=h).contains(&y), "{}: ({x}, {y}) outside {w}x{h}", preset.xml_name());
                    }
                }
            }
        }
    }

    #[test]
    fn not_equal_stays_finite_at_zero_height() {
        for (w, h) in [(100.0, 0.0), (0.0, 100.0), (0.0, 0.0)] {
            for path in geometry(ShapePreset::MathNotEqual, w, h) {
                assert!(path.points.iter().flatten().all(|v| v.is_finite()), "{w}x{h}: non-finite point in {:?}", path.points);
            }
        }
    }

    #[test]
    fn not_equal_is_one_union_outline() {
        let paths = geometry(ShapePreset::MathNotEqual, 100.0, 100.0);
        assert_eq!(paths.len(), 1, "a single exterior contour, so no slash edges are stroked through the bars");
        assert!(paths[0].closed && paths[0].points.len() >= 12, "{:?}", paths[0].points);
        assert_eq!(geometry(ShapePreset::MathEqual, 100.0, 100.0).len(), 2, "equals keeps two disjoint bars");
    }

    #[test]
    fn math_plus_has_at_least_twelve_points() {
        let paths = geometry(ShapePreset::MathPlus, 100.0, 100.0);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].points.len(), 12);
        assert!(paths[0].closed);
    }

    #[test]
    fn multiply_is_a_single_twelve_point_cross() {
        let paths = geometry(ShapePreset::MathMultiply, 200.0, 60.0);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].points.len(), 12);
        assert!(paths[0].points.iter().all(|&[x, _]| x > 0.0 && x < 200.0));
    }

    #[test]
    fn divide_is_dots_and_a_bar() {
        let paths = geometry(ShapePreset::MathDivide, 100.0, 100.0);
        assert_eq!(paths.len(), 3);
        assert!(paths.iter().all(|p| p.closed));
        assert_eq!(paths[0].points.len(), 32);
        assert_eq!(paths[1].points.len(), 32);
        assert_eq!(paths[2].points.len(), 4);
    }

    #[test]
    fn divide_clamps_the_gap_and_radius_to_the_ecma_guides() {
        let bbox = |points: &[[f32; 2]]| points.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
        // Square: the default radius 11.76 leaves 73490 - 4*11760 - 23520 = 2930 of gap, i.e.
        // 2.93 pt instead of the unbounded 5.88.
        let paths = geometry(ShapePreset::MathDivide, 100.0, 100.0);
        let (top_circle_lo, top_circle_hi) = bbox(&paths[0].points);
        let (bar_lo, _) = bbox(&paths[2].points);
        assert!((top_circle_hi - top_circle_lo - 23.52).abs() < 0.02, "radius 11.76: {}", top_circle_hi - top_circle_lo);
        assert!((bar_lo - top_circle_hi - 2.93).abs() < 0.02, "gap clamps to 2.93, not 5.88: {}", bar_lo - top_circle_hi);
        // A 1x100 box caps the radius at 0.36745, keeping the dots inside the width; a zero-width
        // box cannot draw visible dots at all.
        let narrow = geometry(ShapePreset::MathDivide, 1.0, 100.0);
        let xs: Vec<f32> = narrow.iter().flat_map(|p| p.points.iter().map(|q| q[0])).collect();
        let (min_x, max_x) = xs.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        assert!(min_x >= 0.0 && max_x <= 1.0, "dots stay inside a 1x100 box: {min_x}..{max_x}");
        let zero = geometry(ShapePreset::MathDivide, 0.0, 100.0);
        assert!(zero.iter().flat_map(|p| p.points.iter()).all(|q| q[0] == 0.0), "a zero-width box has zero-width dots");
        // Tall narrow box: the radius is capped by 36745*w/h (7349 -> 7.349 at 20x100) and the
        // gap then fits in full.
        let paths = geometry(ShapePreset::MathDivide, 20.0, 100.0);
        let (top_circle_lo, top_circle_hi) = bbox(&paths[0].points);
        let (bar_lo, _) = bbox(&paths[2].points);
        assert!((top_circle_hi - top_circle_lo - 14.698).abs() < 0.03, "capped radius 7.349: {}", top_circle_hi - top_circle_lo);
        assert!((bar_lo - top_circle_hi - 5.88).abs() < 0.02, "full gap 5.88 fits: {}", bar_lo - top_circle_hi);
        for &[x, y] in paths.iter().flat_map(|p| p.points.iter()) {
            assert!((0.0..=20.0).contains(&x) && (0.0..=100.0).contains(&y), "({x},{y}) outside 20x100");
        }
    }
}
