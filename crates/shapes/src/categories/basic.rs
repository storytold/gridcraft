//! Basic shapes: circles, polygons, hearts, braces, action buttons and chart placeholders.
//!
//! Geometry follows the ECMA-376 preset definitions where those are simple (regular polygons,
//! parallelogram/trapezoid guide values, plus, gears, ...). Curved presets (heart, cloud, braces)
//! are flattened from the same curves Excel draws, sampled densely enough to render smoothly.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::polygon;
use crate::{Path, ShapePreset};

/// A closed path from a point list.
fn closed(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: true, hole: false, shade: 1.0, stroke: true }
}

/// A closed contour cut out of the filled contour before it (`donut`, `frame`, `noSmoking`).
fn holed(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: true, hole: true, shade: 1.0, stroke: true }
}

/// A stroked (unfilled) path from a point list.
fn open(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: false, hole: false, shade: 1.0, stroke: true }
}

fn clamp_paths(mut paths: Vec<Path>, w: f32, h: f32) -> Vec<Path> {
    for path in &mut paths {
        for point in &mut path.points {
            point[0] = point[0].clamp(0.0, w);
            point[1] = point[1].clamp(0.0, h);
        }
    }
    paths
}

/// `steps` points evenly spaced over a full ellipse, starting at 3 o'clock, y down.
fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32, steps: usize) -> Vec<[f32; 2]> {
    (0..steps)
        .map(|i| {
            let angle = TAU * i as f32 / steps as f32;
            [cx + rx * angle.cos(), cy + ry * angle.sin()]
        })
        .collect()
}

/// Inclusive arc from `start` to `end` (radians, y down).
fn arc_points(cx: f32, cy: f32, rx: f32, ry: f32, start: f32, end: f32, steps: usize) -> Vec<[f32; 2]> {
    (0..=steps)
        .map(|i| {
            let angle = start + (end - start) * i as f32 / steps as f32;
            [cx + rx * angle.cos(), cy + ry * angle.sin()]
        })
        .collect()
}

/// A cubic Bézier curve, endpoints included.
fn cubic_points(p0: [f32; 2], c1: [f32; 2], c2: [f32; 2], p1: [f32; 2], steps: usize) -> Vec<[f32; 2]> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            [a * p0[0] + b * c1[0] + c * c2[0] + d * p1[0], a * p0[1] + b * c1[1] + c * c2[1] + d * p1[1]]
        })
        .collect()
}

/// One cubic Bézier segment: start, two controls, end.
type CubicSegment = ([f32; 2], [f32; 2], [f32; 2], [f32; 2]);

/// Flatten a chain of cubic segments, dropping duplicated joins.
fn cubic_chain(segments: &[CubicSegment], steps: usize) -> Vec<[f32; 2]> {
    let mut points = Vec::with_capacity(segments.len() * steps + 1);
    for (i, &(p0, c1, c2, p1)) in segments.iter().enumerate() {
        let segment = cubic_points(p0, c1, c2, p1, steps);
        if i == 0 {
            points.extend(segment);
        } else {
            points.extend_from_slice(&segment[1..]);
        }
    }
    points
}

fn ellipse(w: f32, h: f32) -> Vec<Path> {
    polygon(ellipse_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, 40))
}

/// Regular `n`-gon inscribed in the box, first vertex at 12 o'clock.
fn regular_polygon(w: f32, h: f32, sides: usize, offset: f32) -> Vec<[f32; 2]> {
    // Native regular polygons are inscribed in the smaller box dimension, not stretched to w x h.
    let r = w.min(h) / 2.0;
    (0..sides)
        .map(|i| {
            let angle = -FRAC_PI_2 + offset + TAU * i as f32 / sides as f32;
            [w / 2.0 + r * angle.cos(), h / 2.0 + r * angle.sin()]
        })
        .collect()
}

/// Star with `points` tips; `inner_ratio` is the waist radius relative to the tip radius.
fn star(w: f32, h: f32, points: usize, inner_ratio: f32) -> Vec<Path> {
    let vertices = (0..points * 2)
        .map(|i| {
            let angle = -FRAC_PI_2 + PI * i as f32 / points as f32;
            let radius = if i % 2 == 0 { 1.0 } else { inner_ratio };
            [w / 2.0 + w / 2.0 * radius * angle.cos(), h / 2.0 + h / 2.0 * radius * angle.sin()]
        })
        .collect();
    polygon(vertices)
}

/// Rounded rectangle with `radius` corners, flattened to a polyline.
fn rounded_rect(w: f32, h: f32, radius: f32) -> Vec<Path> {
    let radius = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let steps = 6;
    let corners = [(w - radius, radius, -FRAC_PI_2), (w - radius, h - radius, 0.0), (radius, h - radius, FRAC_PI_2), (radius, radius, PI)];
    let mut points = Vec::with_capacity(4 * (steps + 1));
    for (i, (cx, cy, start)) in corners.into_iter().enumerate() {
        let arc = arc_points(cx, cy, radius, radius, start, start + FRAC_PI_2, steps);
        // Each corner arc ends on a straight side; only drop the first sample when it really
        // duplicates the previous endpoint, otherwise the side collapses into a diagonal.
        if i == 0 {
            points.extend(arc);
        } else {
            let skip = usize::from(points.last() == arc.first());
            points.extend_from_slice(&arc[skip..]);
        }
    }
    vec![closed(points)]
}

fn heart(w: f32, h: f32) -> Vec<Path> {
    let s = |x: f32, y: f32| [x / 100.0 * w, y / 100.0 * h];
    let segments = [
        (s(50.0, 100.0), s(20.0, 72.0), s(0.0, 45.0), s(0.0, 28.0)),
        (s(0.0, 28.0), s(0.0, 10.0), s(15.0, 0.0), s(30.0, 0.0)),
        (s(30.0, 0.0), s(40.0, 0.0), s(47.0, 5.0), s(50.0, 12.0)),
        (s(50.0, 12.0), s(53.0, 5.0), s(60.0, 0.0), s(70.0, 0.0)),
        (s(70.0, 0.0), s(85.0, 0.0), s(100.0, 10.0), s(100.0, 28.0)),
        (s(100.0, 28.0), s(100.0, 45.0), s(80.0, 72.0), s(50.0, 100.0)),
    ];
    let mut points = cubic_chain(&segments, 12);
    points.pop(); // the last point repeats the first
    vec![closed(points)]
}

fn lightning_bolt(w: f32, h: f32) -> Vec<Path> {
    // Native `lightningBolt`: eleven vertices in its 21600-unit box, pointing to the bottom-right
    // corner.
    const UNIT: [(f32, f32); 11] = [
        (8472.0, 0.0),
        (12860.0, 6080.0),
        (11050.0, 6797.0),
        (16577.0, 12007.0),
        (14767.0, 12877.0),
        (21600.0, 21600.0),
        (10012.0, 14915.0),
        (12222.0, 13987.0),
        (5022.0, 9705.0),
        (7602.0, 8382.0),
        (0.0, 3890.0),
    ];
    polygon(UNIT.iter().map(|&(x, y)| [x / 21600.0 * w, y / 21600.0 * h]).collect())
}

fn sun(w: f32, h: f32) -> Vec<Path> {
    // Native sun: a circular body with eight detached triangular rays.
    let (cx, cy) = (w / 2.0, h / 2.0);
    let mut paths = vec![closed(ellipse_points(cx, cy, 0.55 * w / 2.0, 0.55 * h / 2.0, 32))];
    for i in 0..8 {
        let angle = -FRAC_PI_2 + TAU * i as f32 / 8.0;
        let (sin, cos) = angle.sin_cos();
        let (bs, bc) = (angle - 0.16).sin_cos();
        let (es, ec) = (angle + 0.16).sin_cos();
        let tip = [cx + w / 2.0 * cos, cy + h / 2.0 * sin];
        let base_a = [cx + 0.62 * w / 2.0 * bc, cy + 0.62 * h / 2.0 * bs];
        let base_b = [cx + 0.62 * w / 2.0 * ec, cy + 0.62 * h / 2.0 * es];
        paths.extend(polygon(vec![base_a, tip, base_b]));
    }
    paths
}

fn moon(w: f32, h: f32) -> Vec<Path> {
    // Native moon: a half-ellipse centred on the right edge and a shallower inner arc, with
    // tips at (w, 0) and (w, h).
    let mut points = arc_points(w, h / 2.0, w, h / 2.0, -FRAC_PI_2, -PI, 16);
    let inner = arc_points(w, h / 2.0, w * 0.55, h / 2.0, FRAC_PI_2, 3.0 * FRAC_PI_2, 16);
    points.extend_from_slice(&inner[1..]);
    let last = points.len() - 1;
    if points[last] == points[0] {
        points.pop();
    }
    vec![closed(points)]
}

fn cloud(w: f32, h: f32) -> Vec<Path> {
    // Native `cloud`: a closed contour of eleven arcs laid out in the preset's 43200-unit path
    // box, scaled to the requested box.
    const UNITS: f32 = 43_200.0;
    const ARCS: [(f32, f32, f32, f32); 11] = [
        (6753.0, 9190.0, -11_429_249.0, 7_426_832.0),
        (5333.0, 7267.0, -8_646_143.0, 5_396_714.0),
        (4365.0, 5945.0, -8_748_475.0, 5_983_381.0),
        (4857.0, 6595.0, -7_859_164.0, 7_034_504.0),
        (5333.0, 7273.0, -4_722_533.0, 6_541_615.0),
        (6775.0, 9220.0, -2_776_035.0, 7_816_140.0),
        (5785.0, 7867.0, 37_501.0, 6_842_000.0),
        (6752.0, 9215.0, 1_347_096.0, 6_910_353.0),
        (7720.0, 10_543.0, 3_974_558.0, 4_542_661.0),
        (4360.0, 5918.0, -16_496_525.0, 8_804_134.0),
        (4345.0, 5945.0, -14_809_710.0, 9_151_131.0),
    ];
    let (sx, sy) = (w / UNITS, h / UNITS);
    let mut points = vec![[3900.0 * sx, 14_370.0 * sy]];
    for (wr, hr, start, sweep) in ARCS {
        let (rw, rh) = (wr * sx, hr * sy);
        // The preset gives radial angles; `arc_to` takes ellipse-parameter angles. Convert both
        // endpoints so the ellipse's radii do not shift the arc endpoints.
        let a0 = (start / 60_000.0).to_radians();
        let a1 = ((start + sweep) / 60_000.0).to_radians();
        let t0 = (wr * a0.sin()).atan2(hr * a0.cos());
        let mut t1 = (wr * a1.sin()).atan2(hr * a1.cos());
        while t1 <= t0 {
            t1 += std::f32::consts::TAU;
        }
        let from = *points.last().unwrap_or(&[0.0, 0.0]);
        arc_to(&mut points, from, rw, rh, t0.to_degrees(), (t1 - t0).to_degrees(), 14);
    }
    polygon(points)
}

/// Appends a DrawingML `arcTo`: an arc of the ellipse with radii `wr`/`hr` starting at the
/// current point `from` at angle `start` (degrees, clockwise in the y-down frame) and sweeping
/// `sweep` degrees. The start point is not repeated.
#[allow(clippy::too_many_arguments)]
fn arc_to(points: &mut Vec<[f32; 2]>, from: [f32; 2], wr: f32, hr: f32, start: f32, sweep: f32, steps: usize) {
    let (s, c) = start.to_radians().sin_cos();
    let (cx, cy) = (from[0] - wr * c, from[1] - hr * s);
    let start = start.to_radians();
    let sweep = sweep.to_radians();
    for i in 1..=steps {
        let angle = start + sweep * i as f32 / steps as f32;
        points.push([cx + wr * angle.cos(), cy + hr * angle.sin()]);
    }
}

/// Appends a DrawingML `quadBezTo`, excluding the start point.
fn quad_to(points: &mut Vec<[f32; 2]>, from: [f32; 2], control: [f32; 2], to: [f32; 2], steps: usize) {
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        points.push([u * u * from[0] + 2.0 * u * t * control[0] + t * t * to[0], u * u * from[1] + 2.0 * u * t * control[1] + t * t * to[1]]);
    }
}

fn teardrop(w: f32, h: f32) -> Vec<[f32; 2]> {
    // Native `teardrop`: quarter ellipse arcs from the left-middle to the top-middle and around
    // the bottom, and two quadratic guides meeting at the top-right pointed tip. The contour
    // touches (0,h/2), (w,0), (w,h/2) and (w/2,h).
    let (hc, vc) = (w / 2.0, h / 2.0);
    let (wd2, hd2) = (w / 2.0, h / 2.0);
    let start = [0.0, vc];
    let top = [hc, 0.0];
    let tip = [w, 0.0];
    let right = [w, vc];
    let mut points = vec![start];
    arc_to(&mut points, start, wd2, hd2, 180.0, 90.0, 16);
    quad_to(&mut points, top, [hc + (tip[0] - hc) / 2.0, 0.0], tip, 12);
    quad_to(&mut points, tip, [w, vc / 2.0], right, 12);
    arc_to(&mut points, right, wd2, hd2, 0.0, 90.0, 16);
    arc_to(&mut points, [hc, h], wd2, hd2, 90.0, 90.0, 16);
    points.pop(); // the last arc ends on the starting point
    points
}

fn frame(w: f32, h: f32) -> Vec<Path> {
    let t = 0.125 * w.min(h);
    vec![closed(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]), holed(vec![[t, t], [w - t, t], [w - t, h - t], [t, h - t]])]
}

fn half_frame(w: f32, h: f32) -> Vec<Path> {
    let t = 0.125 * w.min(h);
    polygon(vec![[0.0, 0.0], [w, 0.0], [w, t], [t, t], [t, h], [0.0, h]])
}

/// `plaque`: a rectangle whose corners are concave quarter-circle arcs.
fn plaque(w: f32, h: f32) -> Vec<Path> {
    let r = (0.16667 * w.min(h)).min(w / 2.0).min(h / 2.0);
    let mut points = vec![[0.0, r]];
    points.extend_from_slice(&arc_points(0.0, 0.0, r, r, FRAC_PI_2, 0.0, 8)[1..]);
    points.push([w - r, 0.0]);
    points.extend_from_slice(&arc_points(w, 0.0, r, r, PI, 0.5 * PI, 8)[1..]);
    points.push([w, h - r]);
    points.extend_from_slice(&arc_points(w, h, r, r, 1.5 * PI, PI, 8)[1..]);
    points.push([r, h]);
    points.extend_from_slice(&arc_points(0.0, h, r, r, 0.0, FRAC_PI_2, 8)[1..]);
    polygon(points)
}

fn corner(w: f32, h: f32) -> Vec<Path> {
    let t = 0.5 * w.min(h);
    polygon(vec![[0.0, 0.0], [t, 0.0], [t, h - t], [w, h - t], [w, h], [0.0, h]])
}

fn diag_stripe(w: f32, h: f32) -> Vec<Path> {
    let t = 0.3 * w.min(h);
    // Native diagonal stripe runs from top-left to bottom-right on the lower-left side.
    polygon(vec![[0.0, 0.0], [w, h], [w - t, h], [0.0, t]])
}

fn plus(w: f32, h: f32, thickness: f32) -> Vec<Path> {
    let t = thickness.min(w / 2.0).min(h / 2.0);
    polygon(vec![
        [t, 0.0],
        [w - t, 0.0],
        [w - t, t],
        [w, t],
        [w, h - t],
        [w - t, h - t],
        [w - t, h],
        [t, h],
        [t, h - t],
        [0.0, h - t],
        [0.0, t],
        [t, t],
    ])
}

fn plaque_tabs(w: f32, h: f32) -> Vec<Path> {
    let m = 0.10 * w.min(h);
    let tab = 0.22 * w.min(h);
    let mut paths = rounded_rect(w - 2.0 * m, h - 2.0 * m, 0.12 * w.min(h));
    if let Some(path) = paths.first_mut() {
        for point in &mut path.points {
            point[0] += m;
            point[1] += m;
        }
    }
    let (cx, cy) = (w / 2.0, h / 2.0);
    let tabs = [
        [cx - tab / 2.0, 0.0, cx + tab / 2.0, m * 1.2],
        [cx - tab / 2.0, h - m * 1.2, cx + tab / 2.0, h],
        [0.0, cy - tab / 2.0, m * 1.2, cy + tab / 2.0],
        [w - m * 1.2, cy - tab / 2.0, w, cy + tab / 2.0],
    ];
    for [x0, y0, x1, y1] in tabs {
        paths.push(closed(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]));
    }
    paths
}

fn square_tabs(w: f32, h: f32) -> Vec<Path> {
    let m = 0.12 * w.min(h);
    let tab = 0.26 * w.min(h);
    let mut paths = vec![closed(vec![[m, m], [w - m, m], [w - m, h - m], [m, h - m]])];
    let corners = [(0.0, 0.0), (w - tab, 0.0), (0.0, h - tab), (w - tab, h - tab)];
    for (x0, y0) in corners {
        paths.push(closed(vec![[x0, y0], [x0 + tab, y0], [x0 + tab, y0 + tab], [x0, y0 + tab]]));
    }
    paths
}

fn corner_tabs(w: f32, h: f32) -> Vec<Path> {
    let m = 0.12 * w.min(h);
    let tab = 0.24 * w.min(h);
    let mut paths = vec![closed(vec![[m, m], [w - m, m], [w - m, h - m], [m, h - m]])];
    let centers = [(tab * 0.5, tab * 0.5), (w - tab * 0.5, tab * 0.5), (tab * 0.5, h - tab * 0.5), (w - tab * 0.5, h - tab * 0.5)];
    for (cx, cy) in centers {
        paths.push(polygon(vec![[cx, cy - tab / 2.0], [cx + tab / 2.0, cy], [cx, cy + tab / 2.0], [cx - tab / 2.0, cy]])[0].clone());
    }
    paths
}

fn can(w: f32, h: f32) -> Vec<Path> {
    let ry = 0.125 * w.min(h);
    let (cx, cy) = (w / 2.0, h - ry);
    let mut points = vec![[0.0, ry], [0.0, h - ry]];
    points.extend_from_slice(&arc_points(cx, cy, w / 2.0, ry, PI, 0.0, 16)[1..]);
    points.push([w, ry]);
    let top = arc_points(w / 2.0, ry, w / 2.0, ry, 0.0, -PI, 16);
    points.extend_from_slice(&top[1..]);
    points.pop(); // repeats the starting point
    let mut top = closed(ellipse_points(w / 2.0, ry, w / 2.0, ry, 32));
    top.shade = 0.8;
    vec![closed(points), top]
}

fn cube(w: f32, h: f32) -> Vec<Path> {
    let d = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    let mut top = closed(vec![[0.0, d], [d, 0.0], [w, 0.0], [w - d, d]]);
    let mut side = closed(vec![[w - d, d], [w, 0.0], [w, h - d], [w - d, h]]);
    top.shade = 0.85;
    side.shade = 0.7;
    vec![closed(vec![[0.0, d], [w - d, d], [w - d, h], [0.0, h]]), top, side]
}

fn bevel(w: f32, h: f32) -> Vec<Path> {
    let t = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    // Native bevel keeps the full outer rectangle and draws an inset face plus four side faces.
    let mut paths = polygon(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
    paths.extend(polygon(vec![[t, t], [w - t, t], [w - t, h - t], [t, h - t]]));
    for (face, shade) in [
        ([[0.0, 0.0], [w, 0.0], [w - t, t], [t, t]], 0.85),
        ([[w, 0.0], [w, h], [w - t, h - t], [w - t, t]], 0.7),
        ([[w, h], [0.0, h], [t, h - t], [w - t, h - t]], 0.55),
        ([[0.0, h], [0.0, 0.0], [t, t], [t, h - t]], 0.8),
    ] {
        let mut face = closed(face.into());
        face.shade = shade;
        paths.push(face);
    }
    paths
}

fn block_arc(w: f32, h: f32) -> Vec<Path> {
    let t = 0.25 * w.min(h);
    let mut points = arc_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, PI, TAU, 24);
    let inner = arc_points(w / 2.0, h / 2.0, (w / 2.0 - t).max(w * 0.05), (h / 2.0 - t).max(h * 0.05), TAU, PI, 24);
    points.extend(inner);
    vec![closed(points)]
}

fn smiley_face(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let eye_rx = 0.07 * ss;
    let eye_ry = 0.11 * ss;
    let face = polygon(ellipse_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, 40));
    let mut eye_l = closed(ellipse_points(0.32 * w, 0.35 * h, eye_rx, eye_ry, 16));
    let mut eye_r = closed(ellipse_points(0.68 * w, 0.35 * h, eye_rx, eye_ry, 16));
    let mut mouth = open(arc_points(0.5 * w, 0.5 * h, 0.28 * w, 0.30 * h, 0.35, PI - 0.35, 16));
    eye_l.shade = 0.75;
    eye_r.shade = 0.75;
    mouth.shade = 0.75;
    vec![face[0].clone(), eye_l, eye_r, mouth]
}

fn donut(w: f32, h: f32) -> Vec<Path> {
    let t = 0.25 * w.min(h);
    vec![closed(ellipse_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, 40)), holed(ellipse_points(w / 2.0, h / 2.0, w / 2.0 - t, h / 2.0 - t, 40))]
}

fn no_smoking(w: f32, h: f32) -> Vec<Path> {
    // Native `noSmoking`: the outer ellipse with two circular-segment holes cut from the inner
    // ellipse, leaving the ring and a diagonal slash whose edges are the holes' own chords.
    let ss = w.min(h);
    let dr = ss * 0.1875;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (rw, rh) = ((w / 2.0 - dr).max(0.0), (h / 2.0 - dr).max(0.0));
    let ang = h.atan2(w);
    let (ct, st) = (rh * ang.cos(), rw * ang.sin());
    let m = (ct * ct + st * st).sqrt().max(f32::EPSILON);
    let n = rw * rh / m;
    let dang = (dr * 0.5).atan2(n);
    let mut sweep = -std::f32::consts::PI + 2.0 * dang;
    let st1 = ang - dang;
    // Extreme aspect ratios drive the two segment holes to half-ellipses whose chords coincide,
    // leaving a zero-width slash. Keep a minimum slash band relative to the short side.
    let chord_separation = |sw: f32| {
        let p1 = [rw * st1.cos(), rh * st1.sin()];
        let b = st1 + sw;
        let p2 = [rw * b.cos(), rh * b.sin()];
        let len = ((p2[0] - p1[0]).powi(2) + (p2[1] - p1[1]).powi(2)).sqrt().max(f32::EPSILON);
        (p1[0] * p2[1] - p1[1] * p2[0]).abs() / len
    };
    let min_separation = 0.05 * w.min(h);
    if chord_separation(sweep) < min_separation {
        // Find the largest sweep magnitude whose chords stay `min_separation` apart: a coarse
        // multiplicative step overshoots badly on very wide boxes, shrinking the holes to slivers.
        let native = -sweep;
        let (mut lo, mut hi) = (1e-4f32.min(native), native);
        for _ in 0..48 {
            let mid = (lo + hi) * 0.5;
            if chord_separation(-mid) >= min_separation {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        sweep = -lo;
    }
    let st2 = st1 - std::f32::consts::PI;
    let start = |a: f32| [cx + rw * a.cos(), cy + rh * a.sin()];
    let mut seg1 = vec![start(st1)];
    let from1 = seg1[0];
    arc_to(&mut seg1, from1, rw, rh, st1.to_degrees(), sweep.to_degrees(), 20);
    let mut seg2 = vec![start(st2)];
    let from2 = seg2[0];
    arc_to(&mut seg2, from2, rw, rh, st2.to_degrees(), sweep.to_degrees(), 20);
    vec![closed(ellipse_points(cx, cy, w / 2.0, h / 2.0, 48)), holed(seg1), holed(seg2)]
}

fn folded_corner(w: f32, h: f32) -> Vec<Path> {
    let d = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    let mut fold = closed(vec![[w - d, h], [w, h - d], [w - d, h - d]]);
    fold.shade = 0.8;
    vec![closed(vec![[0.0, 0.0], [w, 0.0], [w, h - d], [w - d, h], [0.0, h]]), fold]
}

/// Native `leftBrace` geometry (default adjustments): the fill-only body contour, starting at
/// the bottom-right end, bulging to the left-middle point and ending at the top-right end. The
/// segment closing back to the start along the right edge is only for fill; the stroke contour
/// is the same polyline left open.
fn brace_body(w: f32, h: f32) -> Vec<[f32; 2]> {
    let ss = w.min(h);
    let (wd2, y1, hc) = (w / 2.0, ss * 8333.0 / 100000.0, w / 2.0);
    let y3 = h / 2.0;
    let y4 = y3 + y1;
    let mut p = vec![[w, h]];
    arc_to(&mut p, [w, h], wd2, y1, 90.0, 90.0, 12);
    p.push([hc, y4]);
    arc_to(&mut p, [hc, y4], wd2, y1, 0.0, -90.0, 12);
    arc_to(&mut p, [0.0, y3], wd2, y1, 90.0, -90.0, 12);
    p.push([hc, y1]);
    arc_to(&mut p, [hc, y1], wd2, y1, 180.0, 90.0, 12);
    p
}

fn mirror_x(points: &[[f32; 2]], w: f32) -> Vec<[f32; 2]> {
    points.iter().map(|&[x, y]| [w - x, y]).collect()
}

/// A brace carries its fill-only body contour and the separate open outline, so filling it keeps
/// the body and stroking it does not draw a line across its open right side.
fn brace(w: f32, h: f32, mirror: bool) -> Vec<Path> {
    let body = if mirror { mirror_x(&brace_body(w, h), w) } else { brace_body(w, h) };
    let outline = open(body.clone());
    vec![Path { points: body, closed: true, hole: false, shade: 1.0, stroke: false }, outline]
}

fn bracket_body(w: f32, h: f32) -> Vec<[f32; 2]> {
    let ss = w.min(h);
    let y1 = ss * 8333.0 / 100000.0;
    let mut p = vec![[w, h]];
    arc_to(&mut p, [w, h], w, y1, 90.0, 90.0, 16);
    p.push([0.0, y1]);
    arc_to(&mut p, [0.0, y1], w, y1, 180.0, 90.0, 16);
    p
}

fn bracket(w: f32, h: f32, mirror: bool) -> Vec<Path> {
    let body = if mirror { mirror_x(&bracket_body(w, h), w) } else { bracket_body(w, h) };
    let outline = open(body.clone());
    vec![Path { points: body, closed: true, hole: false, shade: 1.0, stroke: false }, outline]
}

/// Native `bracePair`: one fill-only body contour joining both braces, plus the two open brace
/// outlines.
fn brace_pair(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let x1 = ss * 8333.0 / 100000.0;
    let (x2, x3, x4) = (x1 * 2.0, w - x1 * 2.0, w - x1);
    let (y2, y3, y4) = (h / 2.0 - x1, h / 2.0 + x1, h - x1);
    let mut p = vec![[x2, h]];
    arc_to(&mut p, [x2, h], x1, x1, 90.0, 90.0, 8);
    p.push([x1, y3]);
    arc_to(&mut p, [x1, y3], x1, x1, 0.0, -90.0, 8);
    arc_to(&mut p, [0.0, h / 2.0], x1, x1, 90.0, -90.0, 8);
    p.push([x1, x1]);
    arc_to(&mut p, [x1, x1], x1, x1, 180.0, 90.0, 8);
    p.push([x3, 0.0]);
    arc_to(&mut p, [x3, 0.0], x1, x1, 270.0, 90.0, 8);
    p.push([x4, y2]);
    arc_to(&mut p, [x4, y2], x1, x1, 180.0, -90.0, 8);
    arc_to(&mut p, [w, h / 2.0], x1, x1, 270.0, -90.0, 8);
    p.push([x4, y4]);
    arc_to(&mut p, [x4, y4], x1, x1, 0.0, 90.0, 8);
    let fill = Path { points: p.clone(), closed: true, hole: false, shade: 1.0, stroke: false };
    // The two open halves: from the bottom of the left brace up to its top, and from the top of
    // the right brace down to its bottom.
    // The left outline runs from the bottom of the left brace through its upper-left arc to the
    // top edge; the right outline starts at the top of the right brace and runs to its bottom.
    // Split on the exact pushed top-edge vertex `[x3, 0]`; the preceding arc sample near
    // `[x2, 0]` carries float noise and cannot be matched exactly.
    let right_start = p.iter().position(|q| *q == [x3, 0.0]).unwrap_or(p.len());
    let left = open(p[..right_start].to_vec());
    let right = open(p[right_start..].to_vec());
    vec![fill, left, right]
}

/// Native `bracketPair`: one fill-only body contour around the pair, plus the two open bracket
/// outlines.
fn bracket_pair(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let x1 = ss * 16667.0 / 100000.0;
    let (x2, y2) = (w - x1, h - x1);
    let mut p = vec![[0.0, x1]];
    arc_to(&mut p, [0.0, x1], x1, x1, 180.0, 90.0, 8);
    p.push([x2, 0.0]);
    arc_to(&mut p, [x2, 0.0], x1, x1, 270.0, 90.0, 8);
    p.push([w, y2]);
    arc_to(&mut p, [w, y2], x1, x1, 0.0, 90.0, 8);
    p.push([x1, h]);
    arc_to(&mut p, [x1, h], x1, x1, 90.0, 90.0, 8);
    let fill = Path { points: p.clone(), closed: true, hole: false, shade: 1.0, stroke: false };
    // Open outlines: the left bracket from (x1,b) up to (l,x1) and the right bracket from (x2,t)
    // down to (r,y2).
    let mut left = vec![[x1, h]];
    arc_to(&mut left, [x1, h], x1, x1, 90.0, 90.0, 8);
    left.push([0.0, x1]);
    arc_to(&mut left, [0.0, x1], x1, x1, 180.0, 90.0, 8);
    let mut right = vec![[x2, 0.0]];
    arc_to(&mut right, [x2, 0.0], x1, x1, 270.0, 90.0, 8);
    right.push([w, y2]);
    arc_to(&mut right, [w, y2], x1, x1, 0.0, 90.0, 8);
    vec![fill, open(left), open(right)]
}

fn gear(w: f32, h: f32, teeth: usize) -> Vec<Path> {
    let step = TAU / teeth as f32;
    let mut points = Vec::with_capacity(teeth * 4);
    for i in 0..teeth {
        let base = step * i as f32;
        for (fraction, radius) in [(0.0, 0.72), (0.18, 1.0), (0.42, 1.0), (0.60, 0.72)] {
            let angle = base + step * fraction;
            points.push([w / 2.0 + w / 2.0 * radius * angle.cos(), h / 2.0 + h / 2.0 * radius * angle.sin()]);
        }
    }
    vec![closed(points)]
}

fn funnel(w: f32, h: f32) -> Vec<Path> {
    // Native `funnel`: outer contour with the curved mouth, slanted sides and curved outlet,
    // plus the holed ellipse opening at the mouth.
    let (wd2, hd4) = (w / 2.0, h / 4.0);
    let d = w.min(h) / 20.0;
    let (rw2, rh2) = (wd2 - d, hd4 - d);
    let a8 = 8.0f32.to_radians();
    let t1 = wd2 * a8.cos();
    let t2 = hd4 * a8.sin();
    let da = t2.atan2(t1);
    let st1 = std::f32::consts::PI - da;
    let (rw3, rh3) = (wd2 / 4.0, hd4 / 4.0);
    let (ct1, s1) = (hd4 * st1.cos(), wd2 * st1.sin());
    let m1 = (ct1 * ct1 + s1 * s1).sqrt().max(f32::EPSILON);
    let n1 = wd2 * hd4 / m1;
    let x1 = wd2 + n1 * st1.cos();
    let y1 = hd4 + n1 * st1.sin();
    let (ct3, s3) = (rh3 * da.cos(), rw3 * da.sin());
    let m3 = (ct3 * ct3 + s3 * s3).sqrt().max(f32::EPSILON);
    let n3 = rw3 * rh3 / m3;
    let x3 = wd2 + n3 * da.cos();
    let y2 = h - rh3 + n3 * da.sin();
    // The guides above place their points by a polar angle on the ellipse; `arc_to` treats its
    // start angle as the ellipse parameter. Convert before sampling so both arcs keep their
    // intended shared centers.
    let param1 = (wd2 * st1.sin()).atan2(hd4 * st1.cos());
    let param3 = (rw3 * da.sin()).atan2(rh3 * da.cos());
    // Both arcs end at the mirrored parameter, so their ends sit at the same height as their
    // starts: the mouth sweeps to `3*PI - param1` and the outlet to `PI - param3`.
    let sw1 = 3.0 * std::f32::consts::PI - 2.0 * param1;
    let sw3 = std::f32::consts::PI - 2.0 * param3;
    let mut outer = vec![[x1, y1]];
    arc_to(&mut outer, [x1, y1], wd2, hd4, param1.to_degrees(), sw1.to_degrees(), 20);
    outer.push([x3, y2]);
    arc_to(&mut outer, [x3, y2], rw3, rh3, param3.to_degrees(), sw3.to_degrees(), 20);
    let mut hole = ellipse_points(wd2, hd4, rw2, rh2, 40);
    if !hole.iter().all(|&p| polygon_contains(&outer, p)) {
        let mut scale = 0.97f32;
        for _ in 0..80 {
            hole = ellipse_points(wd2, hd4, (rw2 * scale).max(f32::EPSILON), (rh2 * scale).max(f32::EPSILON), 40);
            if hole.iter().all(|&p| polygon_contains(&outer, p)) {
                break;
            }
            scale *= 0.97;
        }
    }
    vec![closed(outer), holed(hole)]
}

/// Even-odd point membership in a simple closed polygon.
fn polygon_contains(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut inside = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

// ---------------------------------------------------------------------------------------------
// Action buttons: a rounded rectangle base plus a glyph built from the same path primitives.
// ---------------------------------------------------------------------------------------------

fn button(w: f32, h: f32, mut glyphs: Vec<Path>) -> Vec<Path> {
    // Native action-button backgrounds have square corners; their glyphs use `darkenLess`.
    let mut paths = polygon(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
    for glyph in &mut glyphs {
        glyph.shade = 0.75;
    }
    paths.append(&mut glyphs);
    paths
}

fn action_button_back_previous(w: f32, h: f32) -> Vec<Path> {
    button(w, h, vec![closed(vec![[0.58 * w, 0.30 * h], [0.58 * w, 0.70 * h], [0.36 * w, 0.50 * h]])])
}

fn action_button_beginning(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![[0.30 * w, 0.30 * h], [0.36 * w, 0.30 * h], [0.36 * w, 0.70 * h], [0.30 * w, 0.70 * h]]),
            closed(vec![[0.66 * w, 0.30 * h], [0.66 * w, 0.70 * h], [0.44 * w, 0.50 * h]]),
        ],
    )
}

fn action_button_end(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![[0.34 * w, 0.30 * h], [0.34 * w, 0.70 * h], [0.56 * w, 0.50 * h]]),
            closed(vec![[0.64 * w, 0.30 * h], [0.70 * w, 0.30 * h], [0.70 * w, 0.70 * h], [0.64 * w, 0.70 * h]]),
        ],
    )
}

fn action_button_forward_next(w: f32, h: f32) -> Vec<Path> {
    button(w, h, vec![closed(vec![[0.38 * w, 0.30 * h], [0.38 * w, 0.70 * h], [0.62 * w, 0.50 * h]])])
}

fn action_button_return(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            open(vec![[0.64 * w, 0.32 * h], [0.64 * w, 0.60 * h], [0.42 * w, 0.60 * h]]),
            closed(vec![[0.42 * w, 0.50 * h], [0.42 * w, 0.70 * h], [0.30 * w, 0.60 * h]]),
        ],
    )
}

fn action_button_home(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![[0.50 * w, 0.28 * h], [0.72 * w, 0.48 * h], [0.28 * w, 0.48 * h]]),
            closed(vec![[0.36 * w, 0.48 * h], [0.64 * w, 0.48 * h], [0.64 * w, 0.72 * h], [0.36 * w, 0.72 * h]]),
        ],
    )
}

fn action_button_help(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            open(vec![
                [0.40 * w, 0.40 * h],
                [0.42 * w, 0.32 * h],
                [0.50 * w, 0.28 * h],
                [0.58 * w, 0.32 * h],
                [0.58 * w, 0.40 * h],
                [0.50 * w, 0.48 * h],
                [0.50 * w, 0.56 * h],
            ]),
            closed(ellipse_points(0.50 * w, 0.66 * h, 0.035 * w, 0.045 * h, 12)),
        ],
    )
}

fn action_button_information(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(ellipse_points(0.50 * w, 0.32 * h, 0.035 * w, 0.05 * h, 12)),
            closed(vec![[0.46 * w, 0.42 * h], [0.54 * w, 0.42 * h], [0.54 * w, 0.70 * h], [0.46 * w, 0.70 * h]]),
        ],
    )
}

fn action_button_document(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![[0.38 * w, 0.28 * h], [0.62 * w, 0.28 * h], [0.62 * w, 0.72 * h], [0.38 * w, 0.72 * h]]),
            open(vec![[0.43 * w, 0.40 * h], [0.57 * w, 0.40 * h]]),
            open(vec![[0.43 * w, 0.50 * h], [0.57 * w, 0.50 * h]]),
            open(vec![[0.43 * w, 0.60 * h], [0.57 * w, 0.60 * h]]),
        ],
    )
}

fn action_button_movie(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![[0.26 * w, 0.36 * h], [0.56 * w, 0.36 * h], [0.56 * w, 0.64 * h], [0.26 * w, 0.64 * h]]),
            closed(vec![[0.58 * w, 0.42 * h], [0.72 * w, 0.34 * h], [0.72 * w, 0.66 * h], [0.58 * w, 0.58 * h]]),
        ],
    )
}

fn action_button_sound(w: f32, h: f32) -> Vec<Path> {
    button(
        w,
        h,
        vec![
            closed(vec![
                [0.34 * w, 0.42 * h],
                [0.42 * w, 0.42 * h],
                [0.52 * w, 0.32 * h],
                [0.52 * w, 0.68 * h],
                [0.42 * w, 0.58 * h],
                [0.34 * w, 0.58 * h],
            ]),
            open(arc_points(0.52 * w, 0.50 * h, 0.08 * w, 0.12 * h, -0.7, 0.7, 10)),
            open(arc_points(0.52 * w, 0.50 * h, 0.15 * w, 0.22 * h, -0.7, 0.7, 12)),
        ],
    )
}

fn chart_x(w: f32, h: f32) -> Vec<Path> {
    // Native `chartX`: a full-box fill-only rectangle plus two open corner-to-corner diagonals.
    vec![
        Path { points: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], closed: true, hole: false, shade: 1.0, stroke: false },
        open(vec![[0.0, 0.0], [w, h]]),
        open(vec![[0.0, h], [w, 0.0]]),
    ]
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    let paths = match preset {
        // Basic shapes.
        ShapePreset::Ellipse => ellipse(w, h),
        ShapePreset::Triangle => polygon(vec![[w / 2.0, 0.0], [w, h], [0.0, h]]),
        ShapePreset::RtTriangle => polygon(vec![[0.0, 0.0], [w, h], [0.0, h]]),
        ShapePreset::Parallelogram => polygon(vec![[0.25 * w, 0.0], [w, 0.0], [0.75 * w, h], [0.0, h]]),
        ShapePreset::Trapezoid => polygon(vec![[0.25 * w, 0.0], [0.75 * w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::NonIsoscelesTrapezoid => polygon(vec![[0.25 * w, 0.0], [0.75 * w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::Diamond => polygon(vec![[w / 2.0, 0.0], [w, h / 2.0], [w / 2.0, h], [0.0, h / 2.0]]),
        ShapePreset::Pentagon => polygon(regular_polygon(w, h, 5, 0.0)),
        ShapePreset::Hexagon => polygon(regular_polygon(w, h, 6, PI / 6.0)),
        ShapePreset::Heptagon => polygon(regular_polygon(w, h, 7, 0.0)),
        ShapePreset::Octagon => polygon(regular_polygon(w, h, 8, PI / 8.0)),
        ShapePreset::Decagon => polygon(regular_polygon(w, h, 10, PI / 10.0)),
        ShapePreset::Dodecagon => polygon(regular_polygon(w, h, 12, PI / 12.0)),
        ShapePreset::Pie => {
            let (cx, cy) = (w / 2.0, h / 2.0);
            let mut points = vec![[cx, cy]];
            points.extend(arc_points(cx, cy, w / 2.0, h / 2.0, 0.0, 3.0 * FRAC_PI_2, 30));
            polygon(points)
        }
        ShapePreset::PieWedge => {
            // Native `pieWedge`: a quarter ellipse centred at the bottom-right corner, closed
            // through that corner.
            let mut points = vec![[w, h]];
            points.extend(arc_points(w, h, w, h, PI, 1.5 * PI, 20));
            polygon(points)
        }
        ShapePreset::Chord => polygon(arc_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, FRAC_PI_2 / 2.0, 3.0 * FRAC_PI_2, 28)),
        ShapePreset::Teardrop => polygon(teardrop(w, h)),
        ShapePreset::Frame => frame(w, h),
        ShapePreset::HalfFrame => half_frame(w, h),
        ShapePreset::Corner => corner(w, h),
        ShapePreset::DiagStripe => diag_stripe(w, h),
        ShapePreset::Plus => plus(w, h, 0.25 * w.min(h)),
        ShapePreset::Plaque => plaque(w, h),
        ShapePreset::PlaqueTabs => plaque_tabs(w, h),
        ShapePreset::SquareTabs => square_tabs(w, h),
        ShapePreset::CornerTabs => corner_tabs(w, h),
        ShapePreset::Can => can(w, h),
        ShapePreset::Cube => cube(w, h),
        ShapePreset::Bevel => bevel(w, h),
        ShapePreset::BlockArc => block_arc(w, h),
        ShapePreset::SmileyFace => smiley_face(w, h),
        ShapePreset::Heart => heart(w, h),
        ShapePreset::LightningBolt => lightning_bolt(w, h),
        ShapePreset::Sun => sun(w, h),
        ShapePreset::Moon => moon(w, h),
        ShapePreset::Cloud => cloud(w, h),
        ShapePreset::Donut => donut(w, h),
        ShapePreset::NoSmoking => no_smoking(w, h),
        ShapePreset::FoldedCorner => folded_corner(w, h),
        ShapePreset::LeftBrace => brace(w, h, false),
        ShapePreset::RightBrace => brace(w, h, true),
        ShapePreset::LeftBracket => bracket(w, h, false),
        ShapePreset::RightBracket => bracket(w, h, true),
        ShapePreset::BracePair => brace_pair(w, h),
        ShapePreset::BracketPair => bracket_pair(w, h),
        ShapePreset::Gear6 => gear(w, h, 6),
        ShapePreset::Gear9 => gear(w, h, 9),
        ShapePreset::Funnel => funnel(w, h),

        // Action buttons.
        ShapePreset::ActionButtonBlank => polygon(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::ActionButtonBackPrevious => action_button_back_previous(w, h),
        ShapePreset::ActionButtonBeginning => action_button_beginning(w, h),
        ShapePreset::ActionButtonDocument => action_button_document(w, h),
        ShapePreset::ActionButtonEnd => action_button_end(w, h),
        ShapePreset::ActionButtonForwardNext => action_button_forward_next(w, h),
        ShapePreset::ActionButtonHelp => action_button_help(w, h),
        ShapePreset::ActionButtonHome => action_button_home(w, h),
        ShapePreset::ActionButtonInformation => action_button_information(w, h),
        ShapePreset::ActionButtonMovie => action_button_movie(w, h),
        ShapePreset::ActionButtonReturn => action_button_return(w, h),
        ShapePreset::ActionButtonSound => action_button_sound(w, h),

        // Chart placeholders.
        ShapePreset::ChartPlus => plus(w, h, 0.3 * w.min(h)),
        ShapePreset::ChartStar => star(w, h, 5, 0.45),
        ShapePreset::ChartX => chart_x(w, h),

        _ => unreachable!("basic::path called with non-basic preset {preset:?}"),
    };
    clamp_paths(paths, w, h)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::Category;

    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    fn basic_presets() -> Vec<ShapePreset> {
        ShapePreset::ALL.iter().copied().filter(|preset| preset.category() == Category::BasicShapes).collect()
    }

    #[test]
    fn every_basic_preset_is_implemented_and_in_bounds() {
        let presets = basic_presets();
        assert_eq!(presets.len(), 63);
        for &(w, h) in &SIZES {
            for preset in &presets {
                let paths = path(*preset, w, h);
                assert!(!paths.is_empty(), "{} returned no paths", preset.xml_name());
                for path in &paths {
                    assert!(!path.points.is_empty(), "{} returned an empty path", preset.xml_name());
                    for &[x, y] in &path.points {
                        assert!(x.is_finite() && y.is_finite(), "{}: non-finite point", preset.xml_name());
                        assert!(
                            (-0.01..=w + 0.01).contains(&x) && (-0.01..=h + 0.01).contains(&y),
                            "{}: ({x}, {y}) outside {w}x{h}",
                            preset.xml_name()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn action_buttons_and_chart_placeholders_are_distinct() {
        let mut presets: Vec<ShapePreset> = basic_presets()
            .into_iter()
            .filter(|preset| preset.xml_name().starts_with("actionButton") || preset.xml_name().starts_with("chart"))
            .collect();
        assert_eq!(presets.len(), 15);
        presets.sort_by_key(|preset| preset.xml_name());
        let mut signatures = HashSet::new();
        for preset in presets {
            let signature = format!("{:?}", path(preset, 100.0, 100.0));
            assert!(signatures.insert(signature), "{} duplicates another action/chart shape", preset.xml_name());
        }
    }

    #[test]
    fn action_button_glyphs_darken_their_details() {
        let paths = path(ShapePreset::ActionButtonBackPrevious, 100.0, 100.0);
        assert_eq!(paths[0].shade, 1.0, "the button face keeps the shape fill");
        assert!(paths[1].shade < 1.0, "the glyph is a darker detail contour");
    }

    #[test]
    fn spot_check_curved_presets() {
        let heart = path(ShapePreset::Heart, 100.0, 100.0);
        assert_eq!(heart.len(), 1);
        assert!(heart[0].closed);
        assert!(heart[0].points.len() >= 60);

        let bolt = path(ShapePreset::LightningBolt, 100.0, 100.0);
        assert_eq!(bolt.len(), 1);
        assert_eq!(bolt[0].points.len(), 11, "the native lightningBolt outline has eleven vertices");
        assert!(bolt[0].closed);

        let sun = path(ShapePreset::Sun, 100.0, 100.0);
        assert_eq!(sun.len(), 9, "circular body plus eight detached rays");
        assert!(sun.iter().all(|path| path.closed));

        let smiley = path(ShapePreset::SmileyFace, 100.0, 100.0);
        assert_eq!(smiley.len(), 4);
        assert!(smiley[0].closed);
        assert!(!smiley[3].closed, "the mouth is a stroked arc");

        let moon = path(ShapePreset::Moon, 100.0, 100.0);
        assert_eq!(moon.len(), 1);
        assert!(moon[0].points.len() >= 30);
        assert!(moon[0].closed);
    }
}
