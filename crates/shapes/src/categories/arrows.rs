//! Block arrows.
//!
//! Straight arrows share parametric builders ([`horizontal_arrow`], [`vertical_arrow`]); the
//! compound presets (quad, trident, corner, bent and U-turn) are single closed polygons derived
//! from the ECMA-376 preset definitions. Circular and curved arrows are sampled arcs/curves with
//! an explicit arrowhead. All coordinates stay inside the `width` x `height` box.

use std::f32::consts::PI;

use super::polygon;
use crate::{Path, ShapePreset};

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::RightArrow => horizontal_arrow(w, h, Heads::Right),
        ShapePreset::LeftArrow => horizontal_arrow(w, h, Heads::Left),
        ShapePreset::LeftRightArrow => horizontal_arrow(w, h, Heads::Both),
        ShapePreset::UpArrow => vertical_arrow(w, h, false),
        ShapePreset::DownArrow => vertical_arrow(w, h, true),
        ShapePreset::UpDownArrow => vertical_double_arrow(w, h),
        ShapePreset::QuadArrow => quad_arrow(w, h),
        ShapePreset::LeftRightUpArrow => left_right_up_arrow(w, h),
        ShapePreset::LeftUpArrow => left_up_arrow(w, h),
        ShapePreset::BentArrow => bent_arrow(w, h),
        ShapePreset::BentUpArrow => bent_up_arrow(w, h),
        ShapePreset::UturnArrow => uturn_arrow(w, h),
        ShapePreset::CurvedRightArrow => curved_right_arrow(w, h),
        ShapePreset::CurvedLeftArrow => curved_left_arrow(w, h),
        ShapePreset::CurvedUpArrow => curved_up_arrow(w, h),
        ShapePreset::CurvedDownArrow => curved_down_arrow(w, h),
        ShapePreset::StripedRightArrow => striped_right_arrow(w, h),
        ShapePreset::NotchedRightArrow => notched_right_arrow(w, h),
        ShapePreset::HomePlate => home_plate(w, h),
        ShapePreset::Chevron => chevron(w, h),
        ShapePreset::CircularArrow => circular_arrow(w, h, 5.0 * PI / 3.0, 3.5 * PI),
        ShapePreset::LeftCircularArrow => circular_arrow(w, h, 4.0 * PI / 3.0, -PI / 2.0),
        ShapePreset::LeftRightCircularArrow => left_right_circular_arrow(w, h),
        ShapePreset::SwooshArrow => swoosh_arrow(w, h),
        // Dispatch only sends `BlockArrows` presets here; every one is handled above.
        _ => unreachable!("non block-arrow preset in arrows::path"),
    }
}

#[derive(Clone, Copy)]
enum Heads {
    Left,
    Right,
    Both,
}

/// The horizontal head length: half the short side, capped so a tail always remains.
fn horizontal_head(w: f32, h: f32) -> f32 {
    (0.5 * w.min(h)).min(0.45 * w)
}

/// The vertical head length, analogous to [`horizontal_head`].
fn vertical_head(w: f32, h: f32) -> f32 {
    (0.5 * w.min(h)).min(0.45 * h)
}

fn horizontal_arrow(w: f32, h: f32, heads: Heads) -> Vec<Path> {
    let head = horizontal_head(w, h);
    let top = h * 0.25;
    let bottom = h * 0.75;
    let mid = h / 2.0;
    let points = match heads {
        Heads::Right => vec![[0.0, top], [w - head, top], [w - head, 0.0], [w, mid], [w - head, h], [w - head, bottom], [0.0, bottom]],
        Heads::Left => vec![[w, top], [head, top], [head, 0.0], [0.0, mid], [head, h], [head, bottom], [w, bottom]],
        Heads::Both => vec![
            [0.0, mid],
            [head, 0.0],
            [head, top],
            [w - head, top],
            [w - head, 0.0],
            [w, mid],
            [w - head, h],
            [w - head, bottom],
            [head, bottom],
            [head, h],
        ],
    };
    polygon(points)
}

fn vertical_arrow(w: f32, h: f32, down: bool) -> Vec<Path> {
    let head = vertical_head(w, h);
    let left = w * 0.25;
    let right = w * 0.75;
    let mid = w / 2.0;
    let points = if down {
        vec![[left, 0.0], [left, h - head], [0.0, h - head], [mid, h], [w, h - head], [right, h - head], [right, 0.0]]
    } else {
        vec![[left, h], [left, head], [0.0, head], [mid, 0.0], [w, head], [right, head], [right, h]]
    };
    polygon(points)
}

fn vertical_double_arrow(w: f32, h: f32) -> Vec<Path> {
    let head = vertical_head(w, h);
    let left = w * 0.25;
    let right = w * 0.75;
    let mid = w / 2.0;
    polygon(vec![
        [mid, 0.0],
        [w, head],
        [right, head],
        [right, h - head],
        [w, h - head],
        [mid, h],
        [0.0, h - head],
        [left, h - head],
        [left, head],
        [0.0, head],
    ])
}

fn quad_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    // Shorter than a quarter of the short side: at `m / 4` one head's base corner lands on the
    // neighbouring head's base line, and a longer head reaches past it, so the two shoulders
    // cross. The sheet painter's ear clipper and the PDF outline both need a simple polygon.
    let head = 0.24 * m;
    let half = 0.15 * m;
    let cx = w / 2.0;
    let cy = h / 2.0;
    polygon(vec![
        [cx, 0.0],
        [cx + head, head],
        [cx + half, head],
        [cx + half, cy - half],
        [w - head, cy - half],
        [w - head, cy - head],
        [w, cy],
        [w - head, cy + head],
        [w - head, cy + half],
        [cx + half, cy + half],
        [cx + half, h - head],
        [cx + head, h - head],
        [cx, h],
        [cx - head, h - head],
        [cx - half, h - head],
        [cx - half, cy + half],
        [head, cy + half],
        [head, cy + head],
        [0.0, cy],
        [head, cy - head],
        [head, cy - half],
        [cx - half, cy - half],
        [cx - half, head],
        [cx - head, head],
    ])
}

fn left_right_up_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    // Below one quarter of the short side, as in [`quad_arrow`]: the vertical head's shoulder and
    // the right head's shoulder cross once the head is longer than that (the left head has the
    // same relation), and the ear clipper and the PDF outline need a simple polygon.
    let head = 0.24 * m;
    let thickness = 0.12 * m;
    let cx = w / 2.0;
    let cy = h / 2.0;
    polygon(vec![
        [0.0, cy],
        [head, cy - head],
        [head, cy - thickness],
        [cx - thickness, cy - thickness],
        [cx - thickness, head],
        [cx - head, head],
        [cx, 0.0],
        [cx + head, head],
        [cx + thickness, head],
        [cx + thickness, cy - thickness],
        [w - head, cy - thickness],
        [w - head, cy - head],
        [w, cy],
        [w - head, cy + head],
        [w - head, cy + thickness],
        [cx + thickness, cy + thickness],
        [cx + thickness, h],
        [cx - thickness, h],
        [cx - thickness, cy + thickness],
        [head, cy + thickness],
        [head, cy + head],
    ])
}

fn left_up_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.24 * m;
    let thickness = 0.10 * m;
    polygon(vec![
        [0.0, h - head],
        [head, h - 2.0 * head],
        [head, h - head - thickness],
        [w - head - thickness, h - head - thickness],
        [w - head - thickness, head],
        [w - 2.0 * head, head],
        [w - head, 0.0],
        [w, head],
        [w - head + thickness, head],
        [w - head + thickness, h - head + thickness],
        [head, h - head + thickness],
        [head, h],
    ])
}

fn bent_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.24 * m;
    let thickness = 0.10 * m;
    polygon(vec![
        [w, head],
        [w - head, 0.0],
        [w - head, head - thickness],
        [0.0, head - thickness],
        [0.0, h],
        [2.0 * thickness, h],
        [2.0 * thickness, head + thickness],
        [w - head, head + thickness],
        [w - head, 2.0 * head],
    ])
}

fn bent_up_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.24 * m;
    let thickness = 0.10 * m;
    polygon(vec![
        [w - head, 0.0],
        [w - 2.0 * head, head],
        [w - 2.0 * thickness, head],
        [w - 2.0 * thickness, h - 2.0 * thickness],
        [0.0, h - 2.0 * thickness],
        [0.0, h],
        [w, h],
        [w, head],
    ])
}

fn uturn_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let thickness = 0.18 * m;
    let head = 0.24 * m;
    let right_outer = w - head + thickness / 2.0;
    let cx = right_outer / 2.0;
    let rx = right_outer / 2.0;
    let ry = 0.45 * h;
    let cy = ry;
    let rx_in = rx - thickness;
    let ry_in = ry - thickness;
    let mut points = ellipse_arc(cx, cy, rx, ry, PI, 2.0 * PI, 32);
    points.push([right_outer, h - head]);
    points.push([w, h - head]);
    points.push([w - head, h]);
    points.push([w - 2.0 * head, h - head]);
    points.push([right_outer - thickness, h - head]);
    points.push([right_outer - thickness, cy]);
    points.extend(ellipse_arc(cx, cy, rx_in, ry_in, 2.0 * PI, PI, 32).into_iter().skip(1));
    points.push([thickness, h]);
    points.push([0.0, h]);
    polygon(points)
}

fn curved_right_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.2 * m;
    curved_arrow([0.12 * w, 0.85 * h], [0.5 * w, 0.3 * h], [w - head, 0.3 * h], 0.09 * m, head, 0.2 * m)
}

fn curved_left_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.2 * m;
    curved_arrow([0.88 * w, 0.85 * h], [0.5 * w, 0.3 * h], [head, 0.3 * h], 0.09 * m, head, 0.2 * m)
}

fn curved_up_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.2 * m;
    curved_arrow([0.15 * w, 0.85 * h], [0.8 * w, 0.6 * h], [0.8 * w, head], 0.09 * m, head, 0.2 * m)
}

fn curved_down_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.2 * m;
    curved_arrow([0.15 * w, 0.15 * h], [0.8 * w, 0.4 * h], [0.8 * w, h - head], 0.09 * m, head, 0.2 * m)
}

fn striped_right_arrow(w: f32, h: f32) -> Vec<Path> {
    let head = horizontal_head(w, h);
    let top = h * 0.25;
    let bottom = h * 0.75;
    let tail = w - head;
    // Two detached stripe contours, then the arrow body: the gaps between them stay transparent.
    let mut paths = Vec::new();
    for (from, to) in [(0.18, 0.22), (0.4, 0.44)] {
        paths.extend(polygon(vec![[tail * from, top], [tail * to, top], [tail * to, bottom], [tail * from, bottom]]));
    }
    paths.extend(polygon(vec![[tail * 0.5, top], [tail, top], [tail, 0.0], [w, h / 2.0], [tail, h], [tail, bottom], [tail * 0.5, bottom]]));
    paths
}

fn notched_right_arrow(w: f32, h: f32) -> Vec<Path> {
    let head = horizontal_head(w, h);
    let top = h * 0.25;
    let bottom = h * 0.75;
    let notch = 0.2 * (w - head);
    polygon(vec![[0.0, top], [w - head, top], [w - head, 0.0], [w, h / 2.0], [w - head, h], [w - head, bottom], [0.0, bottom], [notch, h / 2.0]])
}

fn home_plate(w: f32, h: f32) -> Vec<Path> {
    let head = (0.3 * w.min(h)).min(0.4 * w);
    polygon(vec![[0.0, 0.0], [w - head, 0.0], [w, h / 2.0], [w - head, h], [0.0, h]])
}

fn chevron(w: f32, h: f32) -> Vec<Path> {
    let head = (0.3 * w.min(h)).min(0.4 * w);
    polygon(vec![[0.0, 0.0], [w - head, 0.0], [w, h / 2.0], [w - head, h], [0.0, h], [head, h / 2.0]])
}

fn circular_arrow(w: f32, h: f32, start: f32, end: f32) -> Vec<Path> {
    let m = w.min(h);
    radial_arrow(w / 2.0, h / 2.0, 0.4 * m, 0.24 * m, start, end)
}

fn left_right_circular_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    left_right_circular_band(w / 2.0, h / 2.0, 0.36 * m, 0.22 * m, 19.0 * PI / 18.0, 19.0 * PI / 18.0 + PI)
}

/// One annular band with an arrowhead at each end, as the native `leftRightCircularArrow` draws.
fn left_right_circular_band(cx: f32, cy: f32, r_out: f32, r_in: f32, start: f32, end: f32) -> Vec<Path> {
    const SEGMENTS: usize = 64;
    let band = (r_out - r_in).max(f32::EPSILON);
    let head_extra = 0.25 * band;
    let head_len = 0.9 * band;
    let r_mid = 0.5 * (r_out + r_in);
    let head = |angle: f32, forward: bool| {
        let (sin, cos) = angle.sin_cos();
        let dir = if forward { 1.0 } else { -1.0 };
        let tangent = [-sin * dir, cos * dir];
        [
            [cx + (r_out + head_extra) * cos, cy + (r_out + head_extra) * sin],
            [cx + r_mid * cos + tangent[0] * head_len, cy + r_mid * sin + tangent[1] * head_len],
            [cx + (r_in - head_extra).max(0.0) * cos, cy + (r_in - head_extra).max(0.0) * sin],
        ]
    };
    let start_head = head(start, false);
    let end_head = head(end, true);
    let mut points = vec![start_head[0], start_head[1], start_head[2]];
    points.extend(arc_points(cx, cy, r_in, start, end, SEGMENTS));
    points.extend([end_head[2], end_head[1], end_head[0]]);
    points.extend(arc_points(cx, cy, r_out, end, start, SEGMENTS));
    polygon(points)
}

/// A thick annular arc with an arrowhead at `end`; the head points along the sweep direction.
fn radial_arrow(cx: f32, cy: f32, r_out: f32, r_in: f32, start: f32, end: f32) -> Vec<Path> {
    const SEGMENTS: usize = 64;
    let band = (r_out - r_in).max(f32::EPSILON);
    let head_extra = 0.25 * band;
    let head_len = 0.9 * band;
    let dir = if end >= start { 1.0 } else { -1.0 };
    let (sin, cos) = end.sin_cos();
    let tangent = [-sin * dir, cos * dir];
    let r_mid = 0.5 * (r_out + r_in);
    let tip = [cx + r_mid * cos + tangent[0] * head_len, cy + r_mid * sin + tangent[1] * head_len];
    let base_out = [cx + (r_out + head_extra) * cos, cy + (r_out + head_extra) * sin];
    let r_base_in = (r_in - head_extra).max(0.0);
    let base_in = [cx + r_base_in * cos, cy + r_base_in * sin];
    let mut points = arc_points(cx, cy, r_out, start, end, SEGMENTS);
    points.push(base_out);
    points.push(tip);
    points.push(base_in);
    points.extend(arc_points(cx, cy, r_in, end, start, SEGMENTS));
    polygon(points)
}

fn swoosh_arrow(w: f32, h: f32) -> Vec<Path> {
    let m = w.min(h);
    let head = 0.2 * m;
    curved_arrow([0.1 * w, 0.88 * h], [0.3 * w, 0.15 * h], [0.8 * w, 0.5 * h], 0.09 * m, head, 0.2 * m)
}

/// A constant-width band following the quadratic Bezier `p0 -> p1 -> p2`, ending in a triangle.
///
/// `p2` is the centre of the head's base and `head_len` the tip distance along the end tangent.
fn curved_arrow(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], half_thickness: f32, head_len: f32, head_half: f32) -> Vec<Path> {
    const SEGMENTS: usize = 64;
    let centre: Vec<[f32; 2]> = (0..=SEGMENTS).map(|i| quadratic(p0, p1, p2, i as f32 / SEGMENTS as f32)).collect();
    let end = centre[SEGMENTS];
    let previous = centre[SEGMENTS - 1];
    let dx = end[0] - previous[0];
    let dy = end[1] - previous[1];
    let length = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
    let tangent = [dx / length, dy / length];
    let end_normal = [-tangent[1], tangent[0]];
    // A band following a curve needs a normal per sample; a single end normal makes the band
    // width collapse or spread along the bend.
    let normals: Vec<[f32; 2]> = (0..=SEGMENTS)
        .map(|i| {
            let a = centre[i.saturating_sub(1)];
            let b = centre[(i + 1).min(SEGMENTS)];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
            [-dy / len, dx / len]
        })
        .collect();

    // A band whose offset exceeds the curve's local radius folds across itself. Cap the half
    // thickness by the tightest curvature radius on the sampled centreline.
    let mut thickness = half_thickness;
    for i in 0..=SEGMENTS {
        let t = i as f32 / SEGMENTS as f32;
        let (u, v) = (1.0 - t, t);
        let d1 = [2.0 * u * (p1[0] - p0[0]) + 2.0 * v * (p2[0] - p1[0]), 2.0 * u * (p1[1] - p0[1]) + 2.0 * v * (p2[1] - p1[1])];
        let d2 = [2.0 * (p2[0] - 2.0 * p1[0] + p0[0]), 2.0 * (p2[1] - 2.0 * p1[1] + p0[1])];
        let speed = (d1[0] * d1[0] + d1[1] * d1[1]).sqrt();
        let bend = (d1[0] * d2[1] - d1[1] * d2[0]).abs();
        if speed > f32::EPSILON && bend > f32::EPSILON {
            thickness = thickness.min(speed * speed * speed / bend * 0.8);
        }
    }
    let mut points = Vec::with_capacity(2 * (SEGMENTS + 1) + 3);
    for (point, normal) in centre.iter().zip(&normals) {
        points.push([point[0] + normal[0] * thickness, point[1] + normal[1] * thickness]);
    }
    points.push([end[0] + end_normal[0] * head_half, end[1] + end_normal[1] * head_half]);
    points.push([end[0] + tangent[0] * head_len, end[1] + tangent[1] * head_len]);
    points.push([end[0] - end_normal[0] * head_half, end[1] - end_normal[1] * head_half]);
    for (point, normal) in centre.iter().zip(&normals).rev() {
        points.push([point[0] - normal[0] * thickness, point[1] - normal[1] * thickness]);
    }
    polygon(points)
}

fn quadratic(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    [u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0], u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1]]
}

fn arc_points(cx: f32, cy: f32, radius: f32, start: f32, end: f32, segments: usize) -> Vec<[f32; 2]> {
    ellipse_arc(cx, cy, radius, radius, start, end, segments)
}

fn ellipse_arc(cx: f32, cy: f32, rx: f32, ry: f32, start: f32, end: f32, segments: usize) -> Vec<[f32; 2]> {
    (0..=segments)
        .map(|i| {
            let angle = start + (end - start) * (i as f32 / segments as f32);
            let (sin, cos) = angle.sin_cos();
            [cx + rx * cos, cy + ry * sin]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{Category, ShapePreset, geometry};

    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    #[test]
    fn the_left_right_circular_arrow_is_one_double_headed_band() {
        let paths = geometry(ShapePreset::LeftRightCircularArrow, 100.0, 100.0);
        assert_eq!(paths.len(), 1, "one connected band, not two arrows");
        assert!(paths[0].closed);
    }

    #[test]
    fn every_block_arrow_is_non_empty_and_in_bounds() {
        for &(w, h) in &SIZES {
            for preset in ShapePreset::ALL {
                if preset.category() != Category::BlockArrows {
                    continue;
                }
                let paths = geometry(preset, w, h);
                assert!(!paths.is_empty(), "{}: no paths", preset.xml_name());
                for path in &paths {
                    assert!(!path.points.is_empty(), "{}: empty path", preset.xml_name());
                    for &[x, y] in &path.points {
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
    fn right_arrow_has_an_apex() {
        let paths = geometry(ShapePreset::RightArrow, 100.0, 50.0);
        assert!(paths[0].closed);
        assert!(paths[0].points.contains(&[100.0, 25.0]), "apex missing: {:?}", paths[0].points);
    }

    /// Proper crossings between non-adjacent edges of a closed outline. The sheet painter passes the
    /// outline to an ear clipper and PDF receives it directly, so both need this to be zero.
    fn crossings(points: &[[f32; 2]]) -> usize {
        let side = |a: [f32; 2], b: [f32; 2], p: [f32; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        let n = points.len();
        (0..n)
            .flat_map(|i| (i + 1..n).map(move |j| (i, j)))
            .filter(|&(i, j)| j > i + 1 && !(i == 0 && j == n - 1))
            .filter(|&(i, j)| {
                let (a, b) = (points[i], points[(i + 1) % n]);
                let (c, d) = (points[j], points[(j + 1) % n]);
                side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
            })
            .count()
    }

    #[test]
    fn compound_arrowheads_do_not_cross_their_neighbours() {
        for preset in [ShapePreset::QuadArrow, ShapePreset::LeftRightUpArrow] {
            for &(w, h) in &SIZES {
                let paths = geometry(preset, w, h);
                assert_eq!(crossings(&paths[0].points), 0, "{} at {w}x{h} outlines a self-crossing path", preset.xml_name());
            }
        }
    }

    #[test]
    fn quad_arrow_still_reaches_all_four_apexes() {
        let points = &geometry(ShapePreset::QuadArrow, 100.0, 100.0)[0].points;
        for apex in [[50.0, 0.0], [100.0, 50.0], [50.0, 100.0], [0.0, 50.0]] {
            assert!(points.contains(&apex), "{apex:?} missing from {points:?}");
        }
    }

    #[test]
    fn left_right_up_arrow_still_reaches_all_three_apexes() {
        let points = &geometry(ShapePreset::LeftRightUpArrow, 100.0, 100.0)[0].points;
        for apex in [[0.0, 50.0], [100.0, 50.0], [50.0, 0.0]] {
            assert!(points.contains(&apex), "{apex:?} missing from {points:?}");
        }
    }
}
