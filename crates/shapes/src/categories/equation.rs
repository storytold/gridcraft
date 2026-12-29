//! Equation shapes: plus, minus, multiply, divide, equal and not-equal.
//!
//! The plus, minus, divide and equal outlines follow the ECMA-376
//! `presetShapeDefinitions.xml` guides at their default adjustment values. Multiply is a
//! twelve-vertex X outline (arms are square-cut, notches meet at the centre of each edge) and
//! not-equal is the equal sign crossed by a full-height slash. Every path is a filled, closed
//! polygon inside the shape box.

use std::f32::consts::TAU;

use super::polygon;
use crate::{Path, ShapePreset};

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
    // Twelve-vertex outline of two crossing diagonal bars. The fractions come from the ECMA-376
    // `mathMultiply` guides at the default adjustment, normalised to the shape box.
    let ss = w.min(h);
    let p = |fx: f32, fy: f32| [(w - ss) / 2.0 + ss * fx, (h - ss) / 2.0 + ss * fy];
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
    let dy = h * ADJ1 / 200000.0;
    let gap = h * DIV_GAP / 100000.0;
    // The dots sit on the horizontal centre line, so a radius wider than half the box would
    // leave the promised shape bounds.
    let radius = (h * ADJ3 / 100000.0).min(w * 0.5);

    let bar_top = vc - dy;
    let bar_bottom = vc + dy;
    let upper_centre = bar_top - gap - radius;
    let lower_centre = bar_bottom + gap + radius;

    let bar_left = hc - w * BAR_HALF;
    let bar_right = hc + w * BAR_HALF;

    vec![
        Path { points: circle(hc, upper_centre, radius), closed: true, hole: false, shade: 1.0, stroke: true },
        Path { points: circle(hc, lower_centre, radius), closed: true, hole: false, shade: 1.0, stroke: true },
        Path {
            points: vec![[bar_left, bar_top], [bar_right, bar_top], [bar_right, bar_bottom], [bar_left, bar_bottom]],
            closed: true,
            hole: false,
            shade: 1.0,
            stroke: true,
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
            shade: 1.0,
            stroke: true,
        },
        Path {
            points: vec![[x1, lower_top], [x2, lower_top], [x2, lower_bottom], [x1, lower_bottom]],
            closed: true,
            hole: false,
            shade: 1.0,
            stroke: true,
        },
    ]
}

fn math_not_equal(w: f32, h: f32) -> Vec<Path> {
    let mut bars = math_equal(w, h);
    let slash = vec![[w * 0.28, h], [w * 0.42, h], [w * 0.78, 0.0], [w * 0.64, 0.0]];
    let mut contours: Vec<Vec<[f32; 2]>> = bars.drain(..).map(|path| path.points).collect();
    contours.push(slash);
    let outline = union_outline(&contours);
    vec![Path { points: outline, closed: true, hole: false, shade: 1.0, stroke: true }]
}

fn union_outline(polys: &[Vec<[f32; 2]>]) -> Vec<[f32; 2]> {
    let mut segments: Vec<([f32; 2], [f32; 2])> = Vec::new();
    let mut owner = Vec::new();
    for (index, poly) in polys.iter().enumerate() {
        let area: f32 = (0..poly.len())
            .map(|i| {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                a[0] * b[1] - b[0] * a[1]
            })
            .sum();
        let ccw: Vec<[f32; 2]> = if area >= 0.0 { poly.clone() } else { poly.iter().rev().copied().collect() };
        for i in 0..ccw.len() {
            segments.push((ccw[i], ccw[(i + 1) % ccw.len()]));
            owner.push(index);
        }
    }
    let mut cuts: Vec<Vec<f32>> = segments.iter().map(|_| vec![0.0, 1.0]).collect();
    for i in 0..segments.len() {
        for j in i + 1..segments.len() {
            if owner[i] == owner[j] {
                continue;
            }
            if let Some((t, u)) = intersection(segments[i], segments[j]) {
                cuts[i].push(t);
                cuts[j].push(u);
            }
        }
    }
    let mut boundary: Vec<([f32; 2], [f32; 2])> = Vec::new();
    for (i, (a, b)) in segments.iter().enumerate() {
        let mut ts = cuts[i].clone();
        ts.sort_by(f32::total_cmp);
        ts.dedup_by(|x, y| (*x - *y).abs() < 1e-5);
        for pair in ts.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            if t1 - t0 < 1e-6 {
                continue;
            }
            let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let (p0, p1) = (at(t0), at(t1));
            let mid = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
            if polys.iter().enumerate().any(|(k, poly)| k != owner[i] && contains(poly, mid)) {
                continue;
            }
            boundary.push((p0, p1));
        }
    }
    // Join boundary pieces by geometric proximity: the same crossing computed on two contours
    // can differ in the last float32 bits, so rounded hash keys can split the loop.
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
    for poly in polys {
        for p in poly {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
    }
    let tolerance = (max_x - min_x).max(max_y - min_y).max(1.0) * 1e-5;
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() <= tolerance && (a[1] - b[1]).abs() <= tolerance;
    let mut used = vec![false; boundary.len()];
    let mut loops: Vec<Vec<[f32; 2]>> = Vec::new();
    for start in 0..boundary.len() {
        if used[start] {
            continue;
        }
        let mut pts = vec![boundary[start].0];
        let mut current = start;
        used[current] = true;
        loop {
            let (a, b) = boundary[current];
            pts.push(b);
            let incoming = (b[0] - a[0], b[1] - a[1]);
            let reverse = incoming.1.atan2(incoming.0) + std::f32::consts::PI;
            let mut best: Option<(usize, f32)> = None;
            for next in 0..boundary.len() {
                if used[next] || !close(boundary[next].0, b) {
                    continue;
                }
                let (na, nb) = boundary[next];
                let out = (nb[0] - na[0], nb[1] - na[1]);
                let mut turn = (reverse - out.1.atan2(out.0)).rem_euclid(std::f32::consts::TAU);
                if turn <= 1e-5 {
                    turn += std::f32::consts::TAU;
                }
                if best.is_none_or(|(_, best_turn)| turn < best_turn) {
                    best = Some((next, turn));
                }
            }
            match best {
                Some((next, _)) if !close(boundary[next].0, boundary[start].0) => {
                    used[next] = true;
                    current = next;
                }
                _ => break,
            }
        }
        if pts.len() > 3 {
            loops.push(pts);
        }
    }
    loops
        .into_iter()
        .filter(|pts| {
            let area: f32 = (0..pts.len())
                .map(|i| {
                    let a = pts[i];
                    let b = pts[(i + 1) % pts.len()];
                    a[0] * b[1] - b[0] * a[1]
                })
                .sum();
            area > 0.0
        })
        .max_by(|a, b| {
            let area = |pts: &[[f32; 2]]| -> f32 {
                (0..pts.len())
                    .map(|i| {
                        let a = pts[i];
                        let b = pts[(i + 1) % pts.len()];
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum::<f32>()
                    .abs()
            };
            area(a).total_cmp(&area(b))
        })
        .unwrap_or_default()
}

fn intersection(a: ([f32; 2], [f32; 2]), b: ([f32; 2], [f32; 2])) -> Option<(f32, f32)> {
    let (p, p2) = a;
    let (q, q2) = b;
    let r = [p2[0] - p[0], p2[1] - p[1]];
    let s = [q2[0] - q[0], q2[1] - q[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    let scale = r[0].hypot(r[1]) * s[0].hypot(s[1]);
    if den.abs() <= 1e-6 * scale.max(f32::MIN_POSITIVE) {
        return None;
    }
    let qp = [q[0] - p[0], q[1] - p[1]];
    let t = (qp[0] * s[1] - qp[1] * s[0]) / den;
    let u = (qp[0] * r[1] - qp[1] * r[0]) / den;
    ((-1e-5..=1.0 + 1e-5).contains(&t) && (-1e-5..=1.0 + 1e-5).contains(&u)).then_some((t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
}

fn contains(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut inside = false;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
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
    fn large_not_equal_keeps_one_joined_outline() {
        let paths = geometry(ShapePreset::MathNotEqual, 1024.0, 768.0);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].points.len() > 8);
    }

    #[test]
    fn not_equal_is_scale_invariant_when_tiny() {
        let tiny = geometry(ShapePreset::MathNotEqual, 0.001, 0.001);
        let small = geometry(ShapePreset::MathNotEqual, 0.01, 0.01);
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny[0].points.len(), small[0].points.len(), "tiny NotEqual keeps both bar-slash crossings");
        assert!(tiny[0].points.len() >= 20, "outline has the joined points: {}", tiny[0].points.len());
    }

    #[test]
    fn not_equal_is_equal_plus_a_slash() {
        let equal = geometry(ShapePreset::MathEqual, 100.0, 100.0);
        let not_equal = geometry(ShapePreset::MathNotEqual, 100.0, 100.0);
        assert_eq!(equal.len(), 2);
        assert_eq!(not_equal.len(), 1);
        assert!(not_equal[0].points.len() > 8);
    }
}
