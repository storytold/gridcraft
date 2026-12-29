//! Flowchart symbols.
//!
//! The 29 presets follow the `flowChart*` definitions of ECMA-376. Simple polygons are built
//! directly from the normalized preset path; the curved shapes sample the preset's arcs and cubic
//! Béziers so the rendered outline stays smooth at any size.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use super::fallback;
use crate::{Path, PathFill, ShapePreset};

/// Samples per quarter arc.
const ARC_STEPS: usize = 8;
/// Samples per cubic Bézier segment.
const BEZIER_STEPS: usize = 16;
/// Ellipse samples.
const ELLIPSE_STEPS: usize = 32;

/// Append an arc's samples, excluding the current point, which must already be present.
///
/// Angles are radians in the local y-down frame: `0` points right, `PI/2` points down.
fn push_arc(points: &mut Vec<[f32; 2]>, cx: f32, cy: f32, rx: f32, ry: f32, start: f32, sweep: f32) {
    for step in 1..=ARC_STEPS {
        let angle = start + sweep * step as f32 / ARC_STEPS as f32;
        points.push([cx + rx * angle.cos(), cy + ry * angle.sin()]);
    }
}

/// Append a cubic Bézier's samples, excluding the current point.
fn push_cubic(points: &mut Vec<[f32; 2]>, control1: [f32; 2], control2: [f32; 2], end: [f32; 2]) {
    let start = *points.last().expect("a Bézier starts at the current point");
    for step in 1..=BEZIER_STEPS {
        let t = step as f32 / BEZIER_STEPS as f32;
        let u = 1.0 - t;
        let x = u * u * u * start[0] + 3.0 * u * u * t * control1[0] + 3.0 * u * t * t * control2[0] + t * t * t * end[0];
        let y = u * u * u * start[1] + 3.0 * u * u * t * control1[1] + 3.0 * u * t * t * control2[1] + t * t * t * end[1];
        points.push([x, y]);
    }
}

/// Append a line target, dropping it when it repeats the current point.
fn line_to(points: &mut Vec<[f32; 2]>, x: f32, y: f32) {
    if points.last() != Some(&[x, y]) {
        points.push([x, y]);
    }
}

fn closed(points: Vec<[f32; 2]>) -> Vec<Path> {
    vec![Path { points, closed: true, hole: false, fill: PathFill::Normal }]
}

fn open(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: false, hole: false, fill: PathFill::Normal }
}

/// A closed polygon, dropping repeated vertices.
fn polygon(vertices: &[[f32; 2]]) -> Vec<Path> {
    let mut points = Vec::with_capacity(vertices.len());
    for &[x, y] in vertices {
        line_to(&mut points, x, y);
    }
    closed(points)
}

fn ellipse(w: f32, h: f32) -> Path {
    let (cx, cy, rx, ry) = (w / 2.0, h / 2.0, w / 2.0, h / 2.0);
    let points = (0..ELLIPSE_STEPS)
        .map(|step| {
            let angle = TAU * step as f32 / ELLIPSE_STEPS as f32;
            [cx + rx * angle.cos(), cy + ry * angle.sin()]
        })
        .collect();
    Path { points, closed: true, hole: false, fill: PathFill::Normal }
}

/// A rectangle with elliptical left and right ends, like `flowChartTerminator`.
fn stadium(w: f32, h: f32, end_width: f32) -> Vec<Path> {
    let rx = end_width;
    let ry = h / 2.0;
    let mut points = vec![[rx, 0.0]];
    line_to(&mut points, w - rx, 0.0);
    push_arc(&mut points, w - rx, ry, rx, ry, -FRAC_PI_2, PI);
    line_to(&mut points, rx, h);
    push_arc(&mut points, rx, ry, rx, ry, FRAC_PI_2, PI);
    closed(points)
}

/// Rounded rectangle with equal corner radii, like `flowChartAlternateProcess`.
fn round_rect(w: f32, h: f32, radius: f32) -> Vec<Path> {
    let r = radius.min(w / 2.0).min(h / 2.0);
    let mut points = vec![[0.0, r]];
    push_arc(&mut points, r, r, r, r, PI, FRAC_PI_2);
    line_to(&mut points, w - r, 0.0);
    push_arc(&mut points, w - r, r, r, r, 3.0 * FRAC_PI_2, FRAC_PI_2);
    line_to(&mut points, w, h - r);
    push_arc(&mut points, w - r, h - r, r, r, 0.0, FRAC_PI_2);
    line_to(&mut points, r, h);
    push_arc(&mut points, r, h - r, r, r, FRAC_PI_2, FRAC_PI_2);
    closed(points)
}

/// `flowChartDocument`: a rectangle whose bottom edge is a single wave.
fn document(w: f32, h: f32) -> Vec<Path> {
    let y1 = h * 17322.0 / 21600.0;
    let y2 = h * 20172.0 / 21600.0;
    let mut points = vec![[0.0, 0.0], [w, 0.0], [w, y1]];
    push_cubic(&mut points, [w / 2.0, y1], [w / 2.0, h * 23922.0 / 21600.0], [0.0, y2]);
    closed(points)
}

/// `flowChartMultidocument`: three stacked document sheets.
fn multidocument(w: f32, h: f32) -> Vec<Path> {
    let sx = |value: f32| w * value / 21600.0;
    let sy = |value: f32| h * value / 21600.0;
    let (x3, x5) = (sx(9298.0), sx(18595.0));
    let (y2, y8) = (sy(3675.0), sy(20782.0));

    // Front sheet.
    let mut front = vec![[0.0, y8]];
    push_cubic(&mut front, [x3, sy(23542.0)], [x3, sy(18022.0)], [x5, sy(18022.0)]);
    line_to(&mut front, x5, y2);
    line_to(&mut front, 0.0, y2);

    // Middle sheet.
    let mut middle = vec![[sx(1532.0), y2], [sx(1532.0), sy(1815.0)], [sx(20000.0), sy(1815.0)]];
    line_to(&mut middle, sx(20000.0), sy(16252.0));
    push_cubic(&mut middle, [sx(19298.0), sy(16252.0)], [sx(18595.0), sy(16352.0)], [x5, sy(16352.0)]);
    line_to(&mut middle, x5, y2);

    // Back sheet.
    let mut back = vec![[sx(2972.0), sy(1815.0)], [sx(2972.0), 0.0], [w, 0.0]];
    line_to(&mut back, w, sy(14392.0));
    push_cubic(&mut back, [sx(20800.0), sy(14392.0)], [sx(20000.0), sy(14467.0)], [sx(20000.0), sy(14467.0)]);
    line_to(&mut back, sx(20000.0), sy(1815.0));

    vec![
        Path { points: front, closed: true, hole: false, fill: PathFill::Normal },
        Path { points: middle, closed: true, hole: false, fill: PathFill::Normal },
        Path { points: back, closed: true, hole: false, fill: PathFill::Normal },
    ]
}

/// `flowChartPredefinedProcess`: a process box with two vertical rules.
fn predefined_process(w: f32, h: f32) -> Vec<Path> {
    let mut paths = polygon(&[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
    for x in [w / 8.0, w * 7.0 / 8.0] {
        paths.push(open(vec![[x, 0.0], [x, h]]));
    }
    paths
}

/// `flowChartInternalStorage`: a process box with the storage cross in the top-left corner.
fn internal_storage(w: f32, h: f32) -> Vec<Path> {
    let mut paths = polygon(&[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
    paths.push(open(vec![[w / 8.0, 0.0], [w / 8.0, h]]));
    paths.push(open(vec![[0.0, h / 8.0], [w, h / 8.0]]));
    paths
}

/// `flowChartOnlineStorage` (stored data): a card with one convex and one concave curved side.
fn online_storage(w: f32, h: f32) -> Vec<Path> {
    let rx = w / 6.0;
    let ry = h / 2.0;
    let mut points = vec![[rx, 0.0], [w, 0.0]];
    push_arc(&mut points, w, ry, rx, ry, 3.0 * FRAC_PI_2, -PI);
    line_to(&mut points, rx, h);
    push_arc(&mut points, rx, ry, rx, ry, FRAC_PI_2, PI);
    closed(points)
}

/// `flowChartMagneticDisk`: a cylinder with its front rim drawn.
fn magnetic_disk(w: f32, h: f32) -> Vec<Path> {
    let rx = w / 2.0;
    let ry = h / 6.0;
    let mut body = vec![[0.0, ry]];
    push_arc(&mut body, rx, ry, rx, ry, PI, PI);
    line_to(&mut body, w, h - ry);
    push_arc(&mut body, rx, h - ry, rx, ry, 0.0, PI);

    let mut rim = vec![[w, ry]];
    push_arc(&mut rim, rx, ry, rx, ry, 0.0, PI);

    vec![Path { points: body, closed: true, hole: false, fill: PathFill::Normal }, open(rim)]
}

/// `flowChartMagneticDrum`: a drum lying on its side, with the inward end rim.
fn magnetic_drum(w: f32, h: f32) -> Vec<Path> {
    let r = w / 6.0;
    let mut paths = stadium(w, h, r);
    let mut rim = vec![[w - r, h]];
    push_arc(&mut rim, w - r, h / 2.0, r, h / 2.0, FRAC_PI_2, PI);
    paths.push(open(rim));
    paths
}

/// `flowChartMagneticTape`: a circular tape loop with an angled tail.
fn magnetic_tape(w: f32, h: f32) -> Vec<Path> {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (rx, ry) = (w / 2.0, h / 2.0);
    let mut points = vec![[cx, h]];
    push_arc(&mut points, cx, cy, rx, ry, FRAC_PI_2, FRAC_PI_2);
    push_arc(&mut points, cx, cy, rx, ry, PI, FRAC_PI_2);
    push_arc(&mut points, cx, cy, rx, ry, 3.0 * FRAC_PI_2, FRAC_PI_2);
    // `at2 w h` locates the point where the tail leaves the circle; atan2 keeps (0,0) finite.
    let tail = h.atan2(w);
    push_arc(&mut points, cx, cy, rx, ry, TAU, tail);
    // The tail leaves the ellipse horizontally from that endpoint: the shoulder is at the same
    // height (`h/2 * (1 + sin(tail))`), so the closing segment runs outward, not back through
    // the arc (which the old fixed `cos(pi/4)` shoulder did on tall boxes).
    let shoulder = (h / 2.0) * (1.0 + tail.sin());
    line_to(&mut points, w, shoulder);
    line_to(&mut points, w, h);
    closed(points)
}

/// `flowChartPunchedTape`: a tape strip whose top and bottom edges each undulate through two
/// opposing half-ellipses.
fn punched_tape(w: f32, h: f32) -> Vec<Path> {
    let rx = w / 4.0;
    let ry = h / 10.0;
    let mut points = vec![[0.0, ry]];
    push_arc(&mut points, rx, ry, rx, ry, PI, PI);
    push_arc(&mut points, w - rx, ry, rx, ry, PI, PI);
    line_to(&mut points, w, h - ry);
    push_arc(&mut points, w - rx, h - ry, rx, ry, 0.0, PI);
    push_arc(&mut points, rx, h - ry, rx, ry, 0.0, PI);
    closed(points)
}

/// `flowChartDisplay`: a screen with a slanted left edge and a rounded right edge.
fn display(w: f32, h: f32) -> Vec<Path> {
    let mut points = vec![[0.0, h / 2.0]];
    line_to(&mut points, w / 6.0, 0.0);
    line_to(&mut points, w * 5.0 / 6.0, 0.0);
    push_arc(&mut points, w * 5.0 / 6.0, h / 2.0, w / 6.0, h / 2.0, -FRAC_PI_2, PI);
    line_to(&mut points, w / 6.0, h);
    closed(points)
}

/// `flowChartDelay`: a D shape, flat on the left and round on the right.
fn delay(w: f32, h: f32) -> Vec<Path> {
    let mut points = vec![[0.0, 0.0], [w / 2.0, 0.0]];
    push_arc(&mut points, w / 2.0, h / 2.0, w / 2.0, h / 2.0, -FRAC_PI_2, PI);
    line_to(&mut points, 0.0, h);
    closed(points)
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::FlowChartProcess => polygon(&[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::FlowChartAlternateProcess => round_rect(w, h, w.min(h) / 6.0),
        ShapePreset::FlowChartDecision => polygon(&[[w / 2.0, 0.0], [w, h / 2.0], [w / 2.0, h], [0.0, h / 2.0]]),
        ShapePreset::FlowChartInputOutput => polygon(&[[0.0, h], [w / 5.0, 0.0], [w, 0.0], [w * 4.0 / 5.0, h]]),
        ShapePreset::FlowChartPredefinedProcess => predefined_process(w, h),
        ShapePreset::FlowChartInternalStorage => internal_storage(w, h),
        ShapePreset::FlowChartDocument => document(w, h),
        ShapePreset::FlowChartMultidocument => multidocument(w, h),
        ShapePreset::FlowChartTerminator => stadium(w, h, w * 3475.0 / 21600.0),
        ShapePreset::FlowChartPreparation => {
            polygon(&[[0.0, h / 2.0], [w / 5.0, 0.0], [w * 4.0 / 5.0, 0.0], [w, h / 2.0], [w * 4.0 / 5.0, h], [w / 5.0, h]])
        }
        ShapePreset::FlowChartManualInput => polygon(&[[0.0, h / 5.0], [w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::FlowChartManualOperation => polygon(&[[0.0, 0.0], [w, 0.0], [w * 4.0 / 5.0, h], [w / 5.0, h]]),
        ShapePreset::FlowChartConnector => vec![ellipse(w, h)],
        ShapePreset::FlowChartOffpageConnector => polygon(&[[0.0, 0.0], [w, 0.0], [w, h * 4.0 / 5.0], [w / 2.0, h], [0.0, h * 4.0 / 5.0]]),
        ShapePreset::FlowChartPunchedCard => polygon(&[[0.0, h / 5.0], [w / 5.0, 0.0], [w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::FlowChartPunchedTape => punched_tape(w, h),
        ShapePreset::FlowChartSummingJunction => {
            let mut paths = vec![ellipse(w, h)];
            let dx = (w / 2.0) * FRAC_PI_4.cos();
            let dy = (h / 2.0) * FRAC_PI_4.sin();
            let (cx, cy) = (w / 2.0, h / 2.0);
            paths.push(open(vec![[cx - dx, cy - dy], [cx + dx, cy + dy]]));
            paths.push(open(vec![[cx + dx, cy - dy], [cx - dx, cy + dy]]));
            paths
        }
        ShapePreset::FlowChartOr => {
            let mut paths = vec![ellipse(w, h)];
            paths.push(open(vec![[w / 2.0, 0.0], [w / 2.0, h]]));
            paths.push(open(vec![[0.0, h / 2.0], [w, h / 2.0]]));
            paths
        }
        ShapePreset::FlowChartCollate => {
            let mut paths = polygon(&[[0.0, 0.0], [w, 0.0], [w / 2.0, h / 2.0]]);
            paths.extend(polygon(&[[0.0, h], [w, h], [w / 2.0, h / 2.0]]));
            paths
        }
        ShapePreset::FlowChartSort => {
            let mut paths = polygon(&[[0.0, h / 2.0], [w / 2.0, 0.0], [w, h / 2.0], [w / 2.0, h]]);
            paths.push(open(vec![[0.0, h / 2.0], [w, h / 2.0]]));
            paths
        }
        ShapePreset::FlowChartExtract => polygon(&[[0.0, h], [w / 2.0, 0.0], [w, h]]),
        ShapePreset::FlowChartMerge => polygon(&[[0.0, 0.0], [w, 0.0], [w / 2.0, h]]),
        ShapePreset::FlowChartOnlineStorage => online_storage(w, h),
        ShapePreset::FlowChartDelay => delay(w, h),
        ShapePreset::FlowChartMagneticTape => magnetic_tape(w, h),
        ShapePreset::FlowChartMagneticDisk => magnetic_disk(w, h),
        ShapePreset::FlowChartMagneticDrum => magnetic_drum(w, h),
        ShapePreset::FlowChartOfflineStorage => {
            let mut paths = polygon(&[[0.0, 0.0], [w, 0.0], [w / 2.0, h]]);
            paths.push(open(vec![[w * 2.0 / 5.0, h * 4.0 / 5.0], [w * 3.0 / 5.0, h * 4.0 / 5.0]]));
            paths
        }
        ShapePreset::FlowChartDisplay => display(w, h),
        // Dispatch only routes `Category::Flowchart` here.
        _ => fallback(w, h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Category;

    const SIZES: [(f32, f32); 4] = [(120.0, 80.0), (40.0, 140.0), (90.0, 90.0), (2.0, 2.0)];

    fn presets() -> impl Iterator<Item = ShapePreset> {
        ShapePreset::ALL.into_iter().filter(|preset| preset.category() == Category::Flowchart)
    }

    #[test]
    fn every_preset_is_implemented_in_bounds() {
        assert_eq!(presets().count(), 29);
        for &(w, h) in &SIZES {
            for preset in presets() {
                let paths = path(preset, w, h);
                assert!(!paths.is_empty(), "{preset:?}: no paths");
                for path in &paths {
                    assert!(!path.points.is_empty(), "{preset:?}: empty path");
                    for &[x, y] in &path.points {
                        assert!(x.is_finite() && y.is_finite(), "{preset:?}: non-finite point {x},{y}");
                        assert!((-0.01..=w + 0.01).contains(&x) && (-0.01..=h + 0.01).contains(&y), "{preset:?}: ({x}, {y}) outside {w}x{h}");
                    }
                }
            }
        }
    }

    #[test]
    fn magnetic_tape_stays_simple_on_a_tall_box() {
        let points = &path(ShapePreset::FlowChartMagneticTape, 100.0, 1000.0)[0].points;
        let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]| -> bool {
            let side = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
            let (d1, d2, d3, d4) = (side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b));
            d1 * d2 < 0.0 && d3 * d4 < 0.0
        };
        let n = points.len();
        for i in 0..n {
            for j in i + 2..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                assert!(!cross(points[i], points[(i + 1) % n], points[j], points[(j + 1) % n]), "edges {i} and {j} cross");
            }
        }
        assert!(path(ShapePreset::FlowChartMagneticTape, 0.0, 0.0).iter().all(|p| p.points.iter().flatten().all(|v| v.is_finite())));
    }

    #[test]
    fn decision_is_a_diamond() {
        let paths = path(ShapePreset::FlowChartDecision, 100.0, 60.0);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].closed);
        assert_eq!(paths[0].points.len(), 4);
        assert_eq!(paths[0].points, vec![[50.0, 0.0], [100.0, 30.0], [50.0, 60.0], [0.0, 30.0]]);
    }
}
