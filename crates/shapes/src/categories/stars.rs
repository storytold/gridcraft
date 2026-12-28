//! Stars, seals, ribbons, scrolls and waves.
//!
//! Stars are generated parametrically: `2n` vertices alternating between an outer radius of 1 and
//! an inner radius taken from the ECMA-376 default adjustment, then normalised so the star's
//! vertex bounds fill the shape box. The seals use the control points of the public
//! `irregularSeal1`/`irregularSeal2` preset definitions, scaled from the 21600-unit design grid.
//! Ribbons, scrolls and waves are built from explicit outlines / sine bands.

use std::f32::consts::{PI, TAU};

use super::polygon;
use crate::{Path, ShapePreset};

/// `irregularSeal1` ("Explosion 1") on a 21600-unit grid, normalised to `[0, 1]`.
const SEAL1: [[f32; 2]; 24] = [
    [0.500000, 0.268519],
    [0.672315, 0.000000],
    [0.655324, 0.246528],
    [0.850926, 0.206343],
    [0.773241, 0.338657],
    [0.976713, 0.376713],
    [0.815139, 0.484954],
    [1.000000, 0.615278],
    [0.779491, 0.599167],
    [0.840046, 0.837731],
    [0.649074, 0.669306],
    [0.613287, 0.913750],
    [0.487593, 0.691435],
    [0.392824, 1.000000],
    [0.357176, 0.723472],
    [0.220463, 0.815602],
    [0.262361, 0.645231],
    [0.006250, 0.675324],
    [0.172315, 0.545139],
    [0.000000, 0.398843],
    [0.214213, 0.352639],
    [0.017130, 0.106250],
    [0.338519, 0.292593],
    [0.386667, 0.106250],
];

/// `irregularSeal2` ("Explosion 2") on a 21600-unit grid, normalised to `[0, 1]`.
const SEAL2: [[f32; 2]; 28] = [
    [0.530648, 0.201019],
    [0.684722, 0.000000],
    [0.672454, 0.267454],
    [0.833657, 0.146852],
    [0.758333, 0.302407],
    [1.000000, 0.307639],
    [0.786343, 0.435278],
    [0.845833, 0.522685],
    [0.758333, 0.569907],
    [0.873935, 0.723704],
    [0.677778, 0.664352],
    [0.691759, 0.804167],
    [0.563889, 0.737731],
    [0.537593, 0.872315],
    [0.457037, 0.804167],
    [0.402778, 0.912593],
    [0.348472, 0.839120],
    [0.227639, 1.000000],
    [0.222454, 0.844444],
    [0.059491, 0.825231],
    [0.154167, 0.711574],
    [0.000000, 0.596157],
    [0.182176, 0.536667],
    [0.054259, 0.382870],
    [0.248704, 0.361898],
    [0.208426, 0.167824],
    [0.395833, 0.295463],
    [0.450093, 0.087361],
];

/// Ribbon outline (`ribbon`), normalised coordinates, y down.
const RIBBON: [[f32; 2]; 14] = [
    [0.0, 0.0],
    [0.34375, 0.0],
    [0.28125, 1.0 / 12.0],
    [0.71875, 1.0 / 6.0],
    [0.65625, 1.0 / 12.0],
    [1.0, 0.0],
    [0.875, 5.0 / 12.0],
    [1.0, 5.0 / 6.0],
    [0.75, 5.0 / 6.0],
    [0.75, 1.0],
    [0.28125, 1.0],
    [0.25, 5.0 / 6.0],
    [0.0, 5.0 / 6.0],
    [0.125, 5.0 / 12.0],
];

/// `leftRightRibbon` from the ECMA-376 default guides: a banner pinched by a centre knot,
/// with two sampled fold arcs and the fold strokes.
fn left_right_ribbon(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let (hc, vc, r, b) = (w / 2.0, h / 2.0, w, h);
    let wd32 = w / 32.0;
    let (a1, a2, a3) = (50000.0f32, 50000.0f32, 16667.0f32);
    let w1 = hc - wd32;
    let a2 = a2.min(100000.0 * w1 / ss.max(f32::EPSILON));
    let x1 = ss * a2 / 100000.0;
    let x4 = r - x1;
    let dy1 = h * a1 / 200000.0;
    let dy2 = h * a3 / -200000.0;
    let ly1 = vc + dy2 - dy1;
    let ry4 = vc + dy1 - dy2;
    let ly2 = ly1 + dy1;
    let ry3 = b - ly2;
    let ly4 = ly2 * 2.0;
    let ry1 = b - ly4;
    let ly3 = ly4 - ly1;
    let ry2 = b - ly3;
    let h_r = a3 * ss / 400000.0;
    let x2 = hc - wd32;
    let x3 = hc + wd32;
    let y1 = ly1 + h_r;
    let y2 = ry2 - h_r;
    let mut outline = vec![[0.0, ly2], [x1, 0.0], [x1, ly1], [hc, ly1]];
    append_arc(&mut outline, wd32, h_r, 270.0, 180.0, 16);
    append_arc(&mut outline, wd32, h_r, 270.0, -180.0, 16);
    outline.extend([[x4, ry2], [x4, ry1], [r, ry3], [x4, b], [x4, ry4], [hc, ry4]]);
    append_arc(&mut outline, wd32, h_r, 90.0, 90.0, 16);
    outline.extend([[x2, ly3], [x1, ly3], [x1, ly4]]);
    let mut fold = arc_from([x3, y1], wd32, h_r, 0.0, 90.0, 16);
    fold.extend_from_slice(&arc_from(*fold.last().expect("fold arc"), wd32, h_r, 270.0, -180.0, 16)[1..]);
    fold.push([x3, ry2]);
    let mut paths = polygon(outline);
    paths.push(Path { points: fold, closed: false, hole: false, shade: 0.8, stroke: true });
    paths.push(Path { points: vec![[x2, y2], [x2, ly3]], closed: false, hole: false, shade: 1.0, stroke: true });
    paths.push(Path { points: vec![[x3, y1], [x3, ry2]], closed: false, hole: false, shade: 1.0, stroke: true });
    paths
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Star4 => star(4, 0.25000, w, h),
        ShapePreset::Star5 => star(5, 0.38196, w, h),
        ShapePreset::Star6 => star(6, 0.57736, w, h),
        ShapePreset::Star7 => star(7, 0.69202, w, h),
        ShapePreset::Star8 => star(8, 0.75000, w, h),
        ShapePreset::Star10 => star(10, 0.85066, w, h),
        ShapePreset::Star12 => star(12, 0.75000, w, h),
        ShapePreset::Star16 => star(16, 0.75000, w, h),
        ShapePreset::Star24 => star(24, 0.75000, w, h),
        ShapePreset::Star32 => star(32, 0.75000, w, h),

        ShapePreset::IrregularSeal1 => polygon(fit(SEAL1.to_vec(), w, h)),
        ShapePreset::IrregularSeal2 => polygon(fit(SEAL2.to_vec(), w, h)),

        ShapePreset::Ribbon => ribbon(w, h, false, false),
        ShapePreset::Ribbon2 => ribbon(w, h, false, true),
        ShapePreset::EllipseRibbon => ribbon(w, h, true, false),
        ShapePreset::EllipseRibbon2 => ribbon(w, h, true, true),
        ShapePreset::LeftRightRibbon => left_right_ribbon(w, h),

        ShapePreset::VerticalScroll => vertical_scroll(w, h),
        ShapePreset::HorizontalScroll => horizontal_scroll(w, h),

        ShapePreset::Wave => wave_band(w, h, 1.0),
        ShapePreset::DoubleWave => wave_band(w, h, 2.0),

        other => unreachable!("{other:?} is not a stars-and-banners preset"),
    }
}

/// A regular `n`-point star with the given inner/outer radius ratio.
fn star(n: usize, inner_ratio: f32, w: f32, h: f32) -> Vec<Path> {
    let mut raw = Vec::with_capacity(2 * n);
    for i in 0..2 * n {
        let angle = -PI / 2.0 + i as f32 * PI / n as f32;
        let radius = if i % 2 == 0 { 1.0 } else { inner_ratio };
        raw.push([radius * angle.cos(), radius * angle.sin()]);
    }
    polygon(fit(raw, w, h))
}

/// Scale and translate a set of vertices so their bounds exactly fill `w` x `h`.
fn fit(points: Vec<[f32; 2]>, w: f32, h: f32) -> Vec<[f32; 2]> {
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for &[x, y] in &points {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let sx = if span_x > f32::EPSILON { w / span_x } else { 0.0 };
    let sy = if span_y > f32::EPSILON { h / span_y } else { 0.0 };
    points.into_iter().map(|[x, y]| [(x - min_x) * sx, (y - min_y) * sy]).collect()
}

/// Map normalised `[0, 1]` outline points into the shape box, optionally mirrored vertically.
fn normalised(points: &[[f32; 2]], w: f32, h: f32, flip_y: bool) -> Vec<[f32; 2]> {
    points
        .iter()
        .map(|&[x, y]| {
            let y = if flip_y { 1.0 - y } else { y };
            [x * w, y * h]
        })
        .collect()
}

/// A banner outline: `curved` selects the ellipse-ribbon silhouette, `flip_y` the down variant.
fn ribbon(w: f32, h: f32, curved: bool, flip_y: bool) -> Vec<Path> {
    if curved {
        return ellipse_ribbon(w, h, flip_y);
    }
    let mut paths = vec![Path { points: normalised(&RIBBON, w, h, flip_y), closed: true, hole: false, shade: 1.0, stroke: true }];
    {
        // The preset's four interior fold strokes, mirrored with the down variant.
        for segment in [
            [[0.28125, 1.0 / 12.0], [0.28125, 1.0]],
            [[0.71875, 1.0 / 6.0], [0.71875, 5.0 / 6.0]],
            [[0.25, 1.0 / 6.0], [0.25, 5.0 / 6.0]],
            [[0.75, 5.0 / 6.0], [0.75, 1.0]],
        ] {
            paths.push(Path { points: normalised(&segment, w, h, flip_y), closed: false, hole: false, shade: 1.0, stroke: true });
        }
    }
    paths
}

/// `ellipseRibbon` from the ECMA-376 default guides (adj1=25000, adj2=50000, adj3=12500),
/// sampling each quadratic fold curve.
fn ellipse_ribbon(w: f32, h: f32, flip_y: bool) -> Vec<Path> {
    let (hc, r, b) = (w / 2.0, w, h);
    let wd8 = w / 8.0;
    let (a1, a2, a3) = (0.25f32, 0.5f32, 0.125f32);
    let x2 = hc - w * a2 / 2.0;
    let x3 = x2 + wd8;
    let x4 = r - x3;
    let x5 = r - x2;
    let x6 = r - wd8;
    let dy1 = h * a3;
    let f1 = 4.0 * dy1 / w.max(f32::EPSILON);
    let q1a = x3 * x3 / w.max(f32::EPSILON);
    let y1 = f1 * (x3 - q1a);
    let cx1 = x3 / 2.0;
    let cy1 = f1 * cx1;
    let cx2 = r - cx1;
    let dy3 = h * a1 - dy1;
    let q3 = x2 * x2 / w.max(f32::EPSILON);
    let q5 = f1 * (x2 - q3);
    let y3 = q5 + dy3;
    let q6 = dy1 + dy3 - y3;
    let cy3 = q6 + dy1 + dy3;
    let rh = b - h * a1;
    let y2 = (dy1 * 14.0 / 16.0 + rh) / 2.0;
    let y5 = q5 + rh;
    let y6 = y3 + rh;
    let cx4 = x2 / 2.0;
    let cy4 = f1 * cx4 + rh;
    let cx5 = r - cx4;
    let cy6 = cy3 + rh;
    let mut pts = vec![[0.0, 0.0]];
    quad_to(&mut pts, [cx1, cy1], [x3, y1], 12);
    pts.push([x2, y3]);
    quad_to(&mut pts, [hc, cy3], [x5, y3], 12);
    pts.push([x4, y1]);
    quad_to(&mut pts, [cx2, cy1], [r, 0.0], 12);
    pts.extend([[x6, y2], [r, rh]]);
    quad_to(&mut pts, [cx5, cy4], [x5, y5], 12);
    pts.push([x5, y6]);
    quad_to(&mut pts, [hc, cy6], [x2, y6], 12);
    pts.push([x2, y5]);
    quad_to(&mut pts, [cx4, cy4], [0.0, rh], 12);
    pts.push([wd8, y2]);
    if flip_y {
        for p in &mut pts {
            p[1] = h - p[1];
        }
    }
    let mut paths = polygon(pts);
    // The native ellipse-ribbon guide set includes the four interior fold strokes.
    for segment in
        [[[0.25, 0.166], [0.25, 0.833]], [[0.28125, 0.166], [0.28125, 0.833]], [[0.71875, 0.166], [0.71875, 0.833]], [[0.75, 0.166], [0.75, 0.833]]]
    {
        paths.push(Path { points: normalised(&segment, w, h, flip_y), closed: false, hole: false, shade: 1.0, stroke: true });
    }
    paths
}

/// Append quadratic Bézier `from -> control -> to`, excluding the start point.
fn quad_to(points: &mut Vec<[f32; 2]>, control: [f32; 2], to: [f32; 2], steps: usize) {
    let from = *points.last().expect("curve has a start point");
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        points.push([u * u * from[0] + 2.0 * u * t * control[0] + t * t * to[0], u * u * from[1] + 2.0 * u * t * control[1] + t * t * to[1]]);
    }
}

/// Sample an elliptical arc that starts at `from` with the given OOXML start angle/sweep.
fn arc_from(from: [f32; 2], rx: f32, ry: f32, start_deg: f32, sweep_deg: f32, steps: usize) -> Vec<[f32; 2]> {
    let a0 = start_deg.to_radians();
    let center = [from[0] - rx * a0.cos(), from[1] - ry * a0.sin()];
    (0..=steps)
        .map(|i| {
            let angle = (start_deg + sweep_deg * i as f32 / steps as f32).to_radians();
            [center[0] + rx * angle.cos(), center[1] + ry * angle.sin()]
        })
        .collect()
}

fn append_arc(points: &mut Vec<[f32; 2]>, rx: f32, ry: f32, start: f32, sweep: f32, steps: usize) {
    let from = *points.last().expect("outline has a start point");
    let arc = arc_from(from, rx, ry, start, sweep, steps);
    points.extend_from_slice(&arc[1..]);
}

/// Vertical scroll: a parchment body with curled rolls along the top and bottom edges.
fn vertical_scroll(w: f32, h: f32) -> Vec<Path> {
    let ch = 0.125 * w.min(h);
    let (ch2, ch4) = (ch / 2.0, ch / 4.0);
    let (right, bottom) = (w, h);
    let (x6, x7) = (right - ch, right - ch2);
    let (y3, y4) = (bottom - ch, bottom - ch2);

    let mut outer = vec![[ch2, bottom]];
    append_arc(&mut outer, ch2, ch2, 90.0, -90.0, 8);
    outer.push([ch2, y4]);
    append_arc(&mut outer, ch4, ch4, 90.0, -180.0, 8);
    outer.push([ch, y3]);
    outer.push([ch, ch2]);
    append_arc(&mut outer, ch2, ch2, 180.0, 90.0, 8);
    outer.push([x7, 0.0]);
    append_arc(&mut outer, ch2, ch2, 270.0, 180.0, 8);
    outer.push([x6, ch]);
    outer.push([x6, y4]);
    append_arc(&mut outer, ch2, ch2, 0.0, 90.0, 8);

    // Inner curl at the top-left, as in the preset's second sub-path.
    let mut curl = vec![[2.0 * ch, ch2]];
    append_arc(&mut curl, ch2, ch2, 0.0, 90.0, 8);
    append_arc(&mut curl, ch4, ch4, 90.0, 180.0, 8);

    // The preset's stroke-only roll boundaries: a horizontal line across each roll.
    let top_roll = vec![[3.0 * ch2, ch], [right - ch, ch]];
    let bottom_roll = vec![[3.0 * ch2, y4], [right - ch, y4]];
    vec![
        Path { points: outer, closed: true, hole: false, shade: 1.0, stroke: true },
        Path { points: curl, closed: true, hole: false, shade: 1.0, stroke: true },
        Path { points: top_roll, closed: false, hole: false, shade: 1.0, stroke: true },
        Path { points: bottom_roll, closed: false, hole: false, shade: 1.0, stroke: true },
    ]
}

/// Horizontal scroll: the vertical scroll rotated a quarter turn clockwise.
fn horizontal_scroll(w: f32, h: f32) -> Vec<Path> {
    vertical_scroll(h, w)
        .into_iter()
        .map(|path| Path {
            points: path.points.into_iter().map(|[x, y]| [y, x]).collect(),
            closed: path.closed,
            hole: path.hole,
            shade: path.shade,
            stroke: path.stroke,
        })
        .collect()
}

/// A wavy band: `cycles` full sine periods along the horizontal axis.
fn wave_band(w: f32, h: f32, cycles: f32) -> Vec<Path> {
    const STEPS: usize = 64;
    // The preset's default left edge spans 12.5%..87.5% of the box; the sine peaks reach the
    // top and bottom edges.
    let amplitude = 0.125 * h;
    let base = 0.125 * h;
    let thickness = 0.75 * h;

    let mut points = Vec::with_capacity(2 * (STEPS + 1));
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        points.push([t * w, base - amplitude * (TAU * cycles * t).sin()]);
    }
    for i in (0..=STEPS).rev() {
        let t = i as f32 / STEPS as f32;
        points.push([t * w, base + thickness - amplitude * (TAU * cycles * t).sin()]);
    }
    polygon(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Category, geometry};

    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    const STARS: [(ShapePreset, usize); 10] = [
        (ShapePreset::Star4, 4),
        (ShapePreset::Star5, 5),
        (ShapePreset::Star6, 6),
        (ShapePreset::Star7, 7),
        (ShapePreset::Star8, 8),
        (ShapePreset::Star10, 10),
        (ShapePreset::Star12, 12),
        (ShapePreset::Star16, 16),
        (ShapePreset::Star24, 24),
        (ShapePreset::Star32, 32),
    ];

    fn stars_and_banners() -> impl Iterator<Item = ShapePreset> {
        ShapePreset::ALL.iter().copied().filter(|p| p.category() == Category::StarsAndBanners)
    }

    #[test]
    fn left_right_ribbon_uses_the_default_guides() {
        let paths = geometry(ShapePreset::LeftRightRibbon, 100.0, 100.0);
        assert_eq!(paths.len(), 4, "outline, one fold arc and two fold strokes");
        assert!(paths[0].closed);
        assert!(paths[0].points[0][0].abs() < 0.01);
        assert!((paths[0].points[0][1] - 41.6665).abs() < 0.05, "native start y: {}", paths[0].points[0][1]);
        assert!(paths[1..].iter().all(|path| !path.closed));
    }

    #[test]
    fn every_preset_stays_inside_the_box() {
        for &(w, h) in &SIZES {
            for preset in stars_and_banners() {
                let paths = geometry(preset, w, h);
                assert!(!paths.is_empty(), "{}: no paths", preset.xml_name());
                for path in &paths {
                    assert!(!path.points.is_empty(), "{}: empty path", preset.xml_name());
                    for &[x, y] in &path.points {
                        assert!(
                            (-0.01..=w + 0.01).contains(&x) && (-0.01..=h + 0.01).contains(&y),
                            "{}: point {x},{y} outside {w}x{h}",
                            preset.xml_name()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn star_has_two_vertices_per_point() {
        for (preset, n) in STARS {
            let paths = geometry(preset, 100.0, 100.0);
            assert_eq!(paths.len(), 1, "{}: expected one path", preset.xml_name());
            assert!(paths[0].closed, "{}: star must be closed", preset.xml_name());
            assert_eq!(paths[0].points.len(), 2 * n, "{}: expected {} vertices", preset.xml_name(), 2 * n);
        }
    }

    #[test]
    fn no_preset_falls_back_to_the_bounding_box() {
        let rect = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        for preset in stars_and_banners() {
            let paths = geometry(preset, 100.0, 100.0);
            assert!(!(paths.len() == 1 && paths[0].closed && paths[0].points == rect), "{}: still uses the rectangle fallback", preset.xml_name());
        }
    }
}
