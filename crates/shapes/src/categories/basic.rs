//! Basic shapes: circles, polygons, hearts, braces, action buttons and chart placeholders.
//!
//! Geometry follows the ECMA-376 preset definitions where those are simple (regular polygons,
//! parallelogram/trapezoid guide values, plus, gears, ...). Curved presets (heart, cloud, braces)
//! are flattened from the same curves Excel draws, sampled densely enough to render smoothly.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::polygon;
use crate::{Path, PathFill, ShapePreset};

/// A closed path from a point list.
fn closed(points: Vec<[f32; 2]>) -> Path {
    closed_with(points, PathFill::Normal)
}

/// A closed path painted with its own fill mode (a darkened glyph, a lightened top face).
fn closed_with(points: Vec<[f32; 2]>, fill: PathFill) -> Path {
    Path { points, closed: true, hole: false, fill }
}

/// A closed contour cut out of the filled contour before it (`donut`, `frame`, `noSmoking`).
fn holed(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: true, hole: true, fill: PathFill::Normal }
}

/// A stroked (unfilled) path from a point list.
fn open(points: Vec<[f32; 2]>) -> Path {
    Path { points, closed: false, hole: false, fill: PathFill::Normal }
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

/// Regular `sides`-gon tight to the box: the unit circumcircle polygon is rotated so its top is
/// a vertex (`flat_top = false`, Pentagon/Heptagon) or a horizontal edge (`flat_top = true`,
/// Decagon/Dodecagon), then its own bounding box is mapped onto `[0, w] × [0, h]`. This keeps
/// the presets' orientation and makes them reach every box edge, as the ECMA-376 guides do; an
/// ellipse-inscribed polygon put a vertex at the top of every preset and left a flat base short
/// of the bottom edge.
fn regular_polygon_tight(w: f32, h: f32, sides: usize, flat_top: bool) -> Vec<[f32; 2]> {
    let offset = if flat_top { FRAC_PI_2 + PI / sides as f32 } else { FRAC_PI_2 };
    let unit: Vec<[f32; 2]> = (0..sides)
        .map(|i| {
            let angle = offset + TAU * i as f32 / sides as f32;
            [angle.cos(), -angle.sin()]
        })
        .collect();
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
    for p in &unit {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let (span_x, span_y) = ((max_x - min_x).max(f32::EPSILON), (max_y - min_y).max(f32::EPSILON));
    unit.iter().map(|p| [(p[0] - min_x) / span_x * w, (p[1] - min_y) / span_y * h]).collect()
}

/// Hexagon from the ECMA-376 `hexagon` guides (`adj` default 25000): a horizontal top and bottom
/// edge inset by a quarter of the smaller side, with the side vertices at half height.
fn hexagon(w: f32, h: f32) -> Vec<[f32; 2]> {
    let inset = 0.25 * w.min(h);
    let (x1, x2) = ((w / 2.0 - inset).max(0.0), (w / 2.0 + inset).min(w));
    vec![[x1, 0.0], [x2, 0.0], [w, h / 2.0], [x2, h], [x1, h], [0.0, h / 2.0]]
}

/// Octagon from the ECMA-376 `octagon` guides (`adj` default 29289 = 1 - 1/√2 of `ss`): the four
/// corners cut by that distance along both axes.
fn octagon(w: f32, h: f32) -> Vec<[f32; 2]> {
    let cut = (1.0 - std::f32::consts::FRAC_1_SQRT_2) * w.min(h);
    let (cx, cy) = (cut.min(w / 2.0), cut.min(h / 2.0));
    vec![[cx, 0.0], [w - cx, 0.0], [w, cy], [w, h - cy], [w - cx, h], [cx, h], [0.0, h - cy], [0.0, cy]]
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
    for (cx, cy, start) in corners {
        // Each corner arc starts where the preceding side ends; dropping its first point would
        // slope the straight side into the next corner instead of joining the two arcs.
        points.extend(arc_points(cx, cy, radius, radius, start, start + FRAC_PI_2, steps));
    }
    vec![closed(points)]
}

/// Rectangle with the four corners cut out by concave quarter circles (the `plaque` preset):
/// each arc is centred on its box corner, so it bows into the shape instead of rounding it.
fn plaque(w: f32, h: f32) -> Vec<Path> {
    let r = (0.16667 * w.min(h)).min(w / 2.0).min(h / 2.0).max(0.0);
    let steps = 6;
    let mut points = Vec::with_capacity(4 * (steps + 1));
    // Clockwise from the top edge's left end; the sides between arcs are the straight lines
    // joining an arc's end to the next arc's start.
    for (cx, cy, start, end) in [
        (w, 0.0, PI, FRAC_PI_2),    // top-right: (w - r, 0) -> (w, r)
        (w, h, -FRAC_PI_2, -PI),    // bottom-right: (w, h - r) -> (w - r, h)
        (0.0, h, 0.0, -FRAC_PI_2),  // bottom-left: (r, h) -> (0, h - r)
        (0.0, 0.0, FRAC_PI_2, 0.0), // top-left: (0, r) -> (r, 0)
    ] {
        points.extend(arc_points(cx, cy, r, r, start, end, steps));
    }
    polygon(points)
}

fn heart(w: f32, h: f32) -> Vec<Path> {
    let s = |x: f32, y: f32| [x / 100.0 * w, y / 100.0 * h];
    let segments = [
        (s(50.0, 90.0), s(20.0, 65.0), s(0.0, 45.0), s(0.0, 28.0)),
        (s(0.0, 28.0), s(0.0, 10.0), s(15.0, 0.0), s(30.0, 0.0)),
        (s(30.0, 0.0), s(40.0, 0.0), s(47.0, 5.0), s(50.0, 12.0)),
        (s(50.0, 12.0), s(53.0, 5.0), s(60.0, 0.0), s(70.0, 0.0)),
        (s(70.0, 0.0), s(85.0, 0.0), s(100.0, 10.0), s(100.0, 28.0)),
        (s(100.0, 28.0), s(100.0, 45.0), s(80.0, 65.0), s(50.0, 90.0)),
    ];
    let mut points = cubic_chain(&segments, 12);
    points.pop(); // the last point repeats the first
    vec![closed(points)]
}

fn lightning_bolt(w: f32, h: f32) -> Vec<Path> {
    let unit = [[0.55, 0.0], [0.95, 0.0], [0.68, 0.40], [0.92, 0.40], [0.28, 1.0], [0.42, 0.55], [0.08, 0.55], [0.32, 0.30]];
    polygon(unit.iter().map(|&[x, y]| [x * w, y * h]).collect())
}

fn sun(w: f32, h: f32) -> Vec<Path> {
    let (cx, cy) = (w / 2.0, h / 2.0);
    // A central disk and eight separate triangular rays, leaving the gaps transparent.
    let disk: Vec<[f32; 2]> = (0..32)
        .map(|i| {
            let angle = TAU * i as f32 / 32.0;
            [cx + w * 0.22 * angle.cos(), cy + h * 0.22 * angle.sin()]
        })
        .collect();
    let mut paths = polygon(disk);
    for i in 0..8 {
        let angle = -FRAC_PI_2 + TAU * i as f32 / 8.0;
        let half = TAU / 32.0;
        let ray = vec![
            [cx + w / 2.0 * angle.cos(), cy + h / 2.0 * angle.sin()],
            [cx + w * 0.26 * (angle - half).cos(), cy + h * 0.26 * (angle - half).sin()],
            [cx + w * 0.26 * (angle + half).cos(), cy + h * 0.26 * (angle + half).sin()],
        ];
        paths.extend(polygon(ray));
    }
    paths
}

fn moon(w: f32, h: f32) -> Vec<Path> {
    // Outer left half of the ellipse plus a shallower inner arc: a lune opening to the right.
    let mut points = arc_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, FRAC_PI_2, 3.0 * FRAC_PI_2, 16);
    let inner = arc_points(w / 2.0, h / 2.0, w * 0.22, h / 2.0, 3.0 * FRAC_PI_2, FRAC_PI_2, 16);
    points.extend_from_slice(&inner[1..]);
    let last = points.len() - 1;
    if points[last] == points[0] {
        points.pop();
    }
    // The preset spans its whole box; the two arcs alone leave the right half empty.
    let (min_x, max_x) = points.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
    if max_x > min_x {
        for p in &mut points {
            p[0] = (p[0] - min_x) / (max_x - min_x) * w;
        }
    }
    vec![closed(points)]
}

fn cloud(w: f32, h: f32) -> Vec<Path> {
    // Union of four puffs over a flat base, sampled radially from the middle.
    let circles = [(0.22f32, 0.58f32, 0.20f32), (0.40, 0.42, 0.24), (0.62, 0.40, 0.23), (0.80, 0.58, 0.19)];
    let inside = |x: f32, y: f32| {
        circles.iter().any(|&(cx, cy, r)| (x - cx).powi(2) + (y - cy).powi(2) <= r * r) || (0.10..=0.88).contains(&x) && (0.42..=0.80).contains(&y)
    };
    let (cx, cy) = (0.5f32, 0.55f32);
    let samples = 56;
    let points = (0..samples)
        .map(|i| {
            let angle = TAU * i as f32 / samples as f32;
            let (dx, dy) = (angle.cos(), angle.sin());
            let (mut low, mut high) = (0.0f32, 0.55f32);
            for _ in 0..20 {
                let mid = (low + high) / 2.0;
                if inside(cx + dx * mid, cy + dy * mid) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            [(cx + dx * low) * w, (cy + dy * low) * h]
        })
        .collect();
    polygon(points)
}

fn teardrop(w: f32, h: f32) -> Vec<[f32; 2]> {
    let s = |x: f32, y: f32| [x * w, y * h];
    cubic_chain(
        &[
            (s(0.95, 0.0), s(1.0, 0.15), s(0.95, 0.35), s(0.85, 0.50)),
            (s(0.85, 0.50), s(0.75, 0.85), s(0.40, 1.0), s(0.20, 0.85)),
            (s(0.20, 0.85), s(0.0, 0.70), s(0.0, 0.25), s(0.25, 0.10)),
            (s(0.25, 0.10), s(0.45, 0.0), s(0.80, 0.0), s(0.95, 0.0)),
        ],
        14,
    )
}

fn frame(w: f32, h: f32) -> Vec<Path> {
    let t = 0.125 * w.min(h);
    vec![closed(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]), holed(vec![[t, t], [w - t, t], [w - t, h - t], [t, h - t]])]
}

fn half_frame(w: f32, h: f32) -> Vec<Path> {
    let t = 0.125 * w.min(h);
    polygon(vec![[0.0, 0.0], [w, 0.0], [w, t], [t, t], [t, h], [0.0, h]])
}

fn corner(w: f32, h: f32) -> Vec<Path> {
    let t = 0.5 * w.min(h);
    polygon(vec![[0.0, 0.0], [w, 0.0], [w, h - t], [t, h - t], [t, h], [0.0, h]])
}

fn diag_stripe(w: f32, h: f32) -> Vec<Path> {
    let t = 0.3 * w.min(h);
    polygon(vec![[0.0, h], [w, 0.0], [w, t], [t, h]])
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
    let ry = 0.25 * w.min(h);
    let (cx, cy) = (w / 2.0, h - ry);
    let mut points = vec![[0.0, ry], [0.0, h - ry]];
    points.extend_from_slice(&arc_points(cx, cy, w / 2.0, ry, PI, 0.0, 16)[1..]);
    points.push([w, ry]);
    let top = arc_points(w / 2.0, ry, w / 2.0, ry, 0.0, -PI, 16);
    points.extend_from_slice(&top[1..]);
    points.pop(); // repeats the starting point
    // The raised top ellipse is lighter than the body, so the lid reads without a stroke.
    vec![closed(points), closed_with(ellipse_points(w / 2.0, ry, w / 2.0, ry, 32), PathFill::Lighten)]
}

fn cube(w: f32, h: f32) -> Vec<Path> {
    let d = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    vec![
        closed(vec![[0.0, d], [w - d, d], [w - d, h], [0.0, h]]),
        closed_with(vec![[0.0, d], [d, 0.0], [w, 0.0], [w - d, d]], PathFill::Lighten),
        closed_with(vec![[w - d, d], [w, 0.0], [w, h - d], [w - d, h]], PathFill::DarkenLess),
    ]
}

fn bevel(w: f32, h: f32) -> Vec<Path> {
    // A beveled rectangle: the inset inner rectangle and four trapezoid faces connecting it to
    // the rectangular outside boundary. The five contours partition the box, so fills do not
    // double and the strokes draw the outside rectangle, the inset rectangle and the diagonals.
    let t = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    let outer = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
    let inner = [[t, t], [w - t, t], [w - t, h - t], [t, h - t]];
    vec![
        closed(inner.to_vec()),
        closed(vec![outer[0], outer[1], inner[1], inner[0]]),
        closed(vec![outer[1], outer[2], inner[2], inner[1]]),
        closed(vec![outer[2], outer[3], inner[3], inner[2]]),
        closed(vec![outer[3], outer[0], inner[0], inner[3]]),
    ]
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
    vec![
        face[0].clone(),
        closed_with(ellipse_points(0.32 * w, 0.35 * h, eye_rx, eye_ry, 16), PathFill::DarkenLess),
        closed_with(ellipse_points(0.68 * w, 0.35 * h, eye_rx, eye_ry, 16), PathFill::DarkenLess),
        open(arc_points(0.5 * w, 0.5 * h, 0.28 * w, 0.30 * h, 0.35, PI - 0.35, 16)),
    ]
}

fn donut(w: f32, h: f32) -> Vec<Path> {
    let t = 0.25 * w.min(h);
    vec![closed(ellipse_points(w / 2.0, h / 2.0, w / 2.0, h / 2.0, 40)), holed(ellipse_points(w / 2.0, h / 2.0, w / 2.0 - t, h / 2.0 - t, 40))]
}

fn no_smoking(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (rx, ry) = (w / 2.0, h / 2.0);
    let t = 0.11 * ss;
    let outer = closed(ellipse_points(cx, cy, rx, ry, 40));
    let inner = holed(ellipse_points(cx, cy, (rx - t).max(rx * 0.05), (ry - t).max(ry * 0.05), 40));
    let p0 = [cx - 0.62 * rx, cy - 0.62 * ry];
    let p1 = [cx + 0.62 * rx, cy + 0.62 * ry];
    let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
    let len = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
    let half = 0.12 * ss / 2.0;
    let (nx, ny) = (-dy / len * half, dx / len * half);
    let bar = closed(vec![[p0[0] + nx, p0[1] + ny], [p1[0] + nx, p1[1] + ny], [p1[0] - nx, p1[1] - ny], [p0[0] - nx, p0[1] - ny]]);
    vec![outer, inner, bar]
}

fn folded_corner(w: f32, h: f32) -> Vec<Path> {
    let d = (0.25 * w.min(h)).min(w / 2.0).min(h / 2.0);
    vec![closed(vec![[0.0, 0.0], [w - d, 0.0], [w, d], [w, h], [0.0, h]]), closed_with(vec![[w - d, 0.0], [w, d], [w - d, d]], PathFill::DarkenLess)]
}

/// Normalised brace "{" points: strokes from the top-right end to the bottom-right end, with the
/// sharp point on the left at mid-height.
fn brace_norm() -> Vec<[f32; 2]> {
    cubic_chain(
        &[
            ([0.95, 0.0], [0.55, 0.0], [0.62, 0.10], [0.62, 0.22]),
            ([0.62, 0.22], [0.62, 0.38], [0.52, 0.46], [0.32, 0.50]),
            ([0.32, 0.50], [0.52, 0.54], [0.62, 0.62], [0.62, 0.78]),
            ([0.62, 0.78], [0.62, 0.90], [0.55, 1.0], [0.95, 1.0]),
        ],
        10,
    )
}

fn brace(x0: f32, span: f32, h: f32, mirror: bool) -> Path {
    let points = brace_norm()
        .into_iter()
        .map(|[x, y]| {
            let x = if mirror { 1.0 - x } else { x };
            [x0 + x * span, y * h]
        })
        .collect();
    open(points)
}

fn bracket(w: f32, h: f32, mirror: bool) -> Path {
    let arm = (0.25 * w.min(h)).min(w / 2.0);
    if mirror { open(vec![[w - arm, 0.0], [w, 0.0], [w, h], [w - arm, h]]) } else { open(vec![[arm, 0.0], [0.0, 0.0], [0.0, h], [arm, h]]) }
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
    vec![closed(points), closed(ellipse_points(w / 2.0, h / 2.0, 0.15 * w, 0.15 * h, 24))]
}

fn funnel(w: f32, h: f32) -> Vec<Path> {
    let neck = 0.18 * w;
    polygon(vec![[0.0, 0.0], [w, 0.0], [w / 2.0 + neck, 0.72 * h], [w / 2.0 + neck, h], [w / 2.0 - neck, h], [w / 2.0 - neck, 0.72 * h]])
}

// ---------------------------------------------------------------------------------------------
// Action buttons: a rounded rectangle base plus a glyph built from the same path primitives.
// ---------------------------------------------------------------------------------------------

fn button(w: f32, h: f32, mut glyphs: Vec<Path>) -> Vec<Path> {
    let mut paths = rounded_rect(w, h, 0.14 * w.min(h));
    // The glyph sits on the button face in a darkened fill, so an opaque fill with no outline
    // still shows it instead of burying it in the identically filled base.
    for glyph in &mut glyphs {
        glyph.fill = PathFill::DarkenLess;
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
    let thickness = 0.16 * w.min(h);
    let half = thickness / 2.0;
    let bar = |p0: [f32; 2], p1: [f32; 2]| {
        let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
        let len = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
        let (nx, ny) = (-dy / len * half, dx / len * half);
        closed(vec![[p0[0] + nx, p0[1] + ny], [p1[0] + nx, p1[1] + ny], [p1[0] - nx, p1[1] - ny], [p0[0] - nx, p0[1] - ny]])
    };
    vec![bar([0.20 * w, 0.20 * h], [0.80 * w, 0.80 * h]), bar([0.20 * w, 0.80 * h], [0.80 * w, 0.20 * h])]
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    let paths = match preset {
        // Basic shapes.
        ShapePreset::Ellipse => ellipse(w, h),
        ShapePreset::Triangle => polygon(vec![[w / 2.0, 0.0], [w, h], [0.0, h]]),
        ShapePreset::RtTriangle => polygon(vec![[0.0, 0.0], [w, h], [0.0, h]]),
        ShapePreset::Parallelogram => polygon(vec![[0.25 * w, 0.0], [w, 0.0], [0.75 * w, h], [0.0, h]]),
        ShapePreset::Trapezoid => polygon(vec![[0.25 * w, 0.0], [0.75 * w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::NonIsoscelesTrapezoid => polygon(vec![[0.15 * w, 0.0], [0.65 * w, 0.0], [w, h], [0.0, h]]),
        ShapePreset::Diamond => polygon(vec![[w / 2.0, 0.0], [w, h / 2.0], [w / 2.0, h], [0.0, h / 2.0]]),
        ShapePreset::Pentagon => polygon(regular_polygon_tight(w, h, 5, false)),
        ShapePreset::Hexagon => polygon(hexagon(w, h)),
        ShapePreset::Heptagon => polygon(regular_polygon_tight(w, h, 7, false)),
        ShapePreset::Octagon => polygon(octagon(w, h)),
        ShapePreset::Decagon => polygon(regular_polygon_tight(w, h, 10, true)),
        ShapePreset::Dodecagon => polygon(regular_polygon_tight(w, h, 12, true)),
        ShapePreset::Pie => {
            let (cx, cy) = (w / 2.0, h / 2.0);
            let mut points = vec![[cx, cy]];
            points.extend(arc_points(cx, cy, w / 2.0, h / 2.0, 0.0, 3.0 * FRAC_PI_2, 30));
            polygon(points)
        }
        ShapePreset::PieWedge => {
            let (cx, cy) = (w / 2.0, h / 2.0);
            let mut points = vec![[cx, cy]];
            points.extend(arc_points(cx, cy, w / 2.0, h / 2.0, FRAC_PI_2, 3.0 * FRAC_PI_2, 20));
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
        ShapePreset::LeftBrace => vec![brace(0.0, w, h, false)],
        ShapePreset::RightBrace => vec![brace(0.0, w, h, true)],
        ShapePreset::LeftBracket => vec![bracket(w, h, false)],
        ShapePreset::RightBracket => vec![bracket(w, h, true)],
        ShapePreset::BracePair => vec![brace(0.0, 0.46 * w, h, false), brace(0.54 * w, 0.46 * w, h, true)],
        ShapePreset::BracketPair => {
            vec![open(vec![[0.20 * w, 0.0], [0.0, 0.0], [0.0, h], [0.20 * w, h]]), open(vec![[0.80 * w, 0.0], [w, 0.0], [w, h], [0.80 * w, h]])]
        }
        ShapePreset::Gear6 => gear(w, h, 6),
        ShapePreset::Gear9 => gear(w, h, 9),
        ShapePreset::Funnel => funnel(w, h),

        // Action buttons.
        ShapePreset::ActionButtonBlank => rounded_rect(w, h, 0.14 * w.min(h)),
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

    #[test]
    fn plaque_corners_are_cut_inward() {
        let path = &crate::geometry(ShapePreset::Plaque, 100.0, 100.0)[0];
        let inside = |p: [f32; 2]| {
            let n = path.points.len();
            let mut inside = false;
            for i in 0..n {
                let (a, b) = (path.points[i], path.points[(i + 1) % n]);
                if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                    inside = !inside;
                }
            }
            inside
        };
        assert!(inside([50.0, 50.0]), "the centre is filled");
        assert!(inside([50.0, 1.0]), "the top edge is filled");
        assert!(!inside([2.0, 2.0]), "the corner is cut out, not rounded outward");
        assert!(!inside([98.0, 98.0]), "every corner is cut out");
    }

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
    fn spot_check_curved_presets() {
        let heart = path(ShapePreset::Heart, 100.0, 100.0);
        assert_eq!(heart.len(), 1);
        assert!(heart[0].closed);
        assert!(heart[0].points.len() >= 60);

        let bolt = path(ShapePreset::LightningBolt, 100.0, 100.0);
        assert_eq!(bolt.len(), 1);
        assert_eq!(bolt[0].points.len(), 8);
        assert!(bolt[0].closed);

        let sun = path(ShapePreset::Sun, 100.0, 100.0);
        assert_eq!(sun.len(), 9, "a central disk and eight separate rays");
        assert_eq!(sun[0].points.len(), 32);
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

    #[test]
    fn polygon_presets_follow_their_orientation_and_scaling_guides() {
        let pts = |preset: ShapePreset, w: f32, h: f32| path(preset, w, h)[0].points.clone();
        // Hexagon: flat top and bottom edges from x=25..75 at 100x100, side vertices at half height.
        let hex = pts(ShapePreset::Hexagon, 100.0, 100.0);
        assert_eq!(hex, vec![[25.0, 0.0], [75.0, 0.0], [100.0, 50.0], [75.0, 100.0], [25.0, 100.0], [0.0, 50.0]]);
        assert!(!hex.contains(&[50.0, 0.0]), "no apex at the top centre");
        // Octagon: the four corners are cut by (1 - 1/sqrt(2)) of the smaller side.
        let oct = pts(ShapePreset::Octagon, 100.0, 100.0);
        let cut = (1.0 - std::f32::consts::FRAC_1_SQRT_2) * 100.0;
        assert_eq!(oct.len(), 8);
        assert!((oct[0][0] - cut).abs() < 0.01 && oct[0][1] == 0.0, "{oct:?}");
        assert!((oct[2][1] - cut).abs() < 0.01 && oct[2][0] == 100.0, "{oct:?}");
        // Pentagon: apex at the top centre and the base on the bottom edge (it used to stop at 90.45).
        let pent = pts(ShapePreset::Pentagon, 100.0, 100.0);
        assert!(pent.iter().any(|p| (p[0] - 50.0).abs() < 0.01 && p[1] == 0.0), "apex: {pent:?}");
        assert!(pent.iter().any(|p| p[1] == 100.0), "base reaches the bottom edge: {pent:?}");
        assert!(pent.iter().all(|p| (0.0..=100.0).contains(&p[0]) && (0.0..=100.0).contains(&p[1])));
        // Decagon and Dodecagon: horizontal top edge (two vertices on y = 0), not an apex.
        for preset in [ShapePreset::Decagon, ShapePreset::Dodecagon] {
            let poly = pts(preset, 100.0, 100.0);
            let top: Vec<_> = poly.iter().filter(|p| p[1] < 1e-3).collect();
            assert_eq!(top.len(), 2, "{preset:?}: a flat top edge: {poly:?}");
            assert!(top.iter().all(|p| p[0] != 50.0), "{preset:?}: no apex at the top centre");
            assert!(poly.iter().any(|p| p[1] == 100.0), "{preset:?}: reaches the bottom edge");
        }
    }

    #[test]
    fn bevel_keeps_its_rectangular_boundary_and_inset_rectangle() {
        let paths = path(ShapePreset::Bevel, 100.0, 100.0);
        assert_eq!(paths.len(), 5, "inner rectangle plus four faces: {paths:?}");
        assert!(paths.iter().all(|p| p.closed && p.points.len() >= 4));
        // The contours partition the box: their areas sum to 100x100.
        let area = |pts: &[[f32; 2]]| {
            let n = pts.len();
            (0..n).map(|i| pts[i][0] * pts[(i + 1) % n][1] - pts[(i + 1) % n][0] * pts[i][1]).sum::<f32>().abs() / 2.0
        };
        let total: f32 = paths.iter().map(|p| area(&p.points)).sum();
        assert!((total - 10_000.0).abs() < 0.01, "areas partition the box: {total}");
        let inside = |p: [f32; 2], contour: &[[f32; 2]]| {
            let n = contour.len();
            let mut inside = false;
            for i in 0..n {
                let (a, b) = (contour[i], contour[(i + 1) % n]);
                if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                    inside = !inside;
                }
            }
            inside
        };
        assert!(inside([50.0, 50.0], &paths[0].points), "the inset rectangle covers the centre");
        assert!(inside([1.0, 1.0], &paths[1].points), "the outer corner is part of the bevel face");
        assert!(!inside([50.0, 50.0], &paths[1].points), "no face spans the centre");
    }

    #[test]
    fn preset_contour_fill_modes_distinguish_their_contours() {
        let modes = |preset: ShapePreset| path(preset, 100.0, 100.0).iter().map(|p| p.fill).collect::<Vec<_>>();
        assert_eq!(modes(ShapePreset::ActionButtonBackPrevious), vec![PathFill::Normal, PathFill::DarkenLess], "glyph darkened");
        assert_eq!(
            modes(ShapePreset::ActionButtonHelp),
            vec![PathFill::Normal, PathFill::DarkenLess, PathFill::DarkenLess],
            "both glyph contours darkened"
        );
        assert_eq!(modes(ShapePreset::Can), vec![PathFill::Normal, PathFill::Lighten]);
        assert_eq!(modes(ShapePreset::Cube), vec![PathFill::Normal, PathFill::Lighten, PathFill::DarkenLess]);
        assert_eq!(modes(ShapePreset::FoldedCorner), vec![PathFill::Normal, PathFill::DarkenLess]);
        assert_eq!(modes(ShapePreset::SmileyFace), vec![PathFill::Normal, PathFill::DarkenLess, PathFill::DarkenLess, PathFill::Normal]);
        // The modes move a channel towards black or white, and none paints nothing.
        assert_eq!(PathFill::Darken.channel(200), 150);
        assert_eq!(PathFill::Lighten.channel(100), 138);
        assert_eq!(PathFill::Normal.channel(77), 77);
        assert!(!PathFill::None.paints() && PathFill::DarkenLess.paints());
    }
}
