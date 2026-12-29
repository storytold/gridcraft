//! Stars, seals, ribbons, scrolls and waves.
//!
//! Stars are generated parametrically: `2n` vertices alternating between an outer radius of 1 and
//! an inner radius taken from the ECMA-376 default adjustment, then normalised so the star's
//! vertex bounds fill the shape box. The seals use the control points of the public
//! `irregularSeal1`/`irregularSeal2` preset definitions, scaled from the 21600-unit design grid.
//! Ribbons, scrolls and waves follow their ECMA-376 preset outlines (scroll arcs, cubic waves).

use std::f32::consts::PI;

use super::polygon;
use crate::{Path, PathFill, ShapePreset};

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
    [0.75, 23.0 / 24.0],
    [0.28125, 1.0],
    [0.25, 5.0 / 6.0],
    [0.0, 5.0 / 6.0],
    [0.125, 5.0 / 12.0],
];

/// Ellipse-ribbon outline (`ellipseRibbon`): the same banner with curved folds and a pill-like
/// silhouette, normalised coordinates, y down.
const ELLIPSE_RIBBON: [[f32; 2]; 24] = [
    [0.0, 0.02],
    [0.10, 0.0],
    [0.34, 0.0],
    [0.28, 0.10],
    [0.38, 0.22],
    [0.62, 0.22],
    [0.72, 0.10],
    [0.66, 0.0],
    [0.90, 0.0],
    [1.0, 0.02],
    [0.90, 0.32],
    [0.875, 0.42],
    [1.0, 0.82],
    [0.88, 0.86],
    [0.75, 0.86],
    [0.75, 0.95],
    [0.62, 1.0],
    [0.50, 1.0],
    [0.38, 1.0],
    [0.28, 0.98],
    [0.25, 0.86],
    [0.12, 0.86],
    [0.0, 0.82],
    [0.125, 0.42],
];

/// Left-right ribbon: the ECMA-376 `leftRightRibbon` default (adj1/adj2 50000, adj3 16667),
/// with its main band, darker centre fold and stroke-only creases.
fn left_right_ribbon(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let (a1, a3) = (50000.0f32, 16667.0f32);
    let w1 = 15.0 * w / 32.0;
    let a2 = 50000.0f32.min(100000.0 * w1 / ss);
    let x1 = ss * a2 / 100000.0;
    let x4 = w - x1;
    let dy1 = h * a1 / 200000.0;
    let dy2 = -h * a3 / 200000.0;
    let (vc, b) = (h / 2.0, h);
    let (ly1, ry4) = (vc + dy2 - dy1, vc + dy1 - dy2);
    let ly2 = ly1 + dy1;
    let ry3 = b - ly2;
    let ly4 = 2.0 * ly2;
    let ry1 = b - ly4;
    let ly3 = ly4 - ly1;
    let ry2 = b - ly3;
    let h_r = a3 * ss / 400000.0;
    let (hc, wd32) = (w / 2.0, w / 32.0);
    let (x2, x3) = (hc - wd32, hc + wd32);
    let (y1, y2) = (ly1 + h_r, ry2 - h_r);
    let trace = |sub: &mut Subpath| {
        sub.line(x1, 0.0)
            .line(x1, ly1)
            .line(hc, ly1)
            .arc(wd32, h_r, 270.0, 180.0)
            .arc(wd32, h_r, 270.0, -180.0)
            .line(x4, ry2)
            .line(x4, ry1)
            .line(w, ry3)
            .line(x4, h)
            .line(x4, ry4)
            .line(hc, ry4)
            .arc(wd32, h_r, 90.0, 90.0)
            .line(x2, ly3)
            .line(x1, ly3)
            .line(x1, ly4);
    };
    let mut body = Subpath::at(0.0, ly2, PathFill::Normal);
    trace(&mut body);
    body.close();
    let mut fold = Subpath::at(x3, y1, PathFill::DarkenLess);
    fold.arc(wd32, h_r, 0.0, 90.0).arc(wd32, h_r, 270.0, -180.0).line(x3, ry2).close();
    let mut stroke = Subpath::at(0.0, ly2, PathFill::None);
    trace(&mut stroke);
    stroke.close();
    let mut crease_a = Subpath::at(x3, y1, PathFill::None);
    crease_a.line(x3, ry2);
    let mut crease_b = Subpath::at(x2, y2, PathFill::None);
    crease_b.line(x2, ly3);
    vec![body.finish(), fold.finish(), stroke.finish(), crease_a.finish(), crease_b.finish()]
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

        ShapePreset::Wave => wave(w, h),
        ShapePreset::DoubleWave => double_wave(w, h),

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
/// Besides the silhouette it carries the dark fold contours (`darkenLess`) and the stroke-only
/// fold creases (`none`) from the ECMA-376 ribbon definitions: the two side tails and the lower
/// band are shaded, with a crease at each fold.
fn ribbon(w: f32, h: f32, curved: bool, flip_y: bool) -> Vec<Path> {
    let (outline, folds, creases) = if curved {
        (
            &ELLIPSE_RIBBON[..],
            [
                &[[0.0, 0.82], [0.25, 0.86], [0.125, 0.42]][..],
                &[[1.0, 0.82], [0.75, 0.86], [0.875, 0.42]][..],
                &[[0.25, 0.86], [0.75, 0.86], [0.75, 0.95], [0.28, 0.98]][..],
            ],
            [&[[0.25, 0.86], [0.28, 0.98]][..], &[[0.75, 0.86], [0.75, 0.95]][..]],
        )
    } else {
        (
            &RIBBON[..],
            [
                &[[0.0, 5.0 / 6.0], [0.25, 5.0 / 6.0], [0.125, 5.0 / 12.0]][..],
                &[[1.0, 5.0 / 6.0], [0.75, 5.0 / 6.0], [0.875, 5.0 / 12.0]][..],
                &[[0.25, 5.0 / 6.0], [0.75, 5.0 / 6.0], [0.75, 23.0 / 24.0], [0.28125, 1.0]][..],
            ],
            [&[[0.25, 5.0 / 6.0], [0.28125, 1.0]][..], &[[0.75, 5.0 / 6.0], [0.75, 23.0 / 24.0]][..]],
        )
    };
    let mut paths = vec![Path { points: normalised(outline, w, h, flip_y), closed: true, hole: false, fill: PathFill::Normal }];
    paths.extend(folds.iter().map(|points| Path { points: normalised(points, w, h, flip_y), closed: true, hole: false, fill: PathFill::DarkenLess }));
    paths.extend(creases.iter().map(|points| Path { points: normalised(points, w, h, flip_y), closed: false, hole: false, fill: PathFill::None }));
    paths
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

/// One ECMA-376 sub-path under construction: moves, lines, elliptical arcs and an optional close.
struct Subpath {
    points: Vec<[f32; 2]>,
    closed: bool,
    fill: PathFill,
}

impl Subpath {
    fn at(x: f32, y: f32, fill: PathFill) -> Self {
        Self { points: vec![[x, y]], closed: false, fill }
    }

    fn line(&mut self, x: f32, y: f32) -> &mut Self {
        self.points.push([x, y]);
        self
    }

    /// An OOXML `arcTo`: `start` and `sweep` are in degrees (clockwise positive, as on screen).
    fn arc(&mut self, rx: f32, ry: f32, start: f32, sweep: f32) -> &mut Self {
        let steps = ((sweep.abs() / 90.0).ceil() as usize * 8).max(8);
        append_arc(&mut self.points, rx, ry, start, sweep, steps);
        self
    }

    fn close(&mut self) -> &mut Self {
        self.closed = true;
        self
    }

    fn finish(self) -> Path {
        Path { points: self.points, closed: self.closed, hole: false, fill: self.fill }
    }
}

/// Vertical scroll: the ECMA-376 `verticalScroll` default (adj 12500): a parchment body, the
/// two darken-less curl folds and the stroke-only crease lines of its three preset paths.
fn vertical_scroll(w: f32, h: f32) -> Vec<Path> {
    let ch = 0.125 * w.min(h);
    let (ch2, ch4) = (ch / 2.0, ch / 4.0);
    let (x3, x4, x6, x7) = (ch + ch2, 2.0 * ch, w - ch, w - ch2);
    let (y3, y4) = (h - ch, h - ch2);
    let mut paths = Vec::new();

    // Path 1: filled body and its top-left curl.
    let mut body = Subpath::at(ch2, h, PathFill::Normal);
    body.arc(ch2, ch2, 90.0, -90.0)
        .line(ch2, y4)
        .arc(ch4, ch4, 90.0, -180.0)
        .line(ch, y3)
        .line(ch, ch2)
        .arc(ch2, ch2, 180.0, 90.0)
        .line(x7, 0.0)
        .arc(ch2, ch2, 270.0, 180.0)
        .line(x6, ch)
        .line(x6, y4)
        .arc(ch2, ch2, 0.0, 90.0)
        .close();
    paths.push(body.finish());
    let mut curl = Subpath::at(x4, ch2, PathFill::Normal);
    curl.arc(ch2, ch2, 0.0, 90.0).arc(ch4, ch4, 90.0, 180.0).close();
    paths.push(curl.finish());

    // Path 2: darken-less top and bottom curls.
    let mut top_curl = Subpath::at(x4, ch2, PathFill::DarkenLess);
    top_curl.arc(ch2, ch2, 0.0, 90.0).arc(ch4, ch4, 90.0, 180.0).close();
    paths.push(top_curl.finish());
    let mut bottom_curl = Subpath::at(ch, y4, PathFill::DarkenLess);
    bottom_curl.arc(ch2, ch2, 0.0, 270.0).arc(ch4, ch4, 270.0, 180.0).close();
    paths.push(bottom_curl.finish());

    // Path 3: stroke-only creases (each sub-path kept separate for the renderer).
    let mut crease_a = Subpath::at(ch, y3, PathFill::None);
    crease_a
        .line(ch, ch2)
        .arc(ch2, ch2, 180.0, 90.0)
        .line(x7, 0.0)
        .arc(ch2, ch2, 270.0, 180.0)
        .line(x6, ch)
        .line(x6, y4)
        .arc(ch2, ch2, 0.0, 90.0)
        .line(ch2, h)
        .arc(ch2, ch2, 90.0, 180.0)
        .close();
    paths.push(crease_a.finish());
    let mut crease_b = Subpath::at(x3, 0.0, PathFill::None);
    crease_b.arc(ch2, ch2, 270.0, 180.0).arc(ch4, ch4, 90.0, 180.0).line(x4, ch2);
    paths.push(crease_b.finish());
    let mut crease_c = Subpath::at(x6, ch, PathFill::None);
    crease_c.line(x3, ch);
    paths.push(crease_c.finish());
    let mut crease_d = Subpath::at(ch2, y3, PathFill::None);
    crease_d.arc(ch4, ch4, 270.0, 180.0).line(ch, y4);
    paths.push(crease_d.finish());
    let mut crease_e = Subpath::at(ch2, h, PathFill::None);
    crease_e.arc(ch2, ch2, 90.0, -90.0).line(ch, y3);
    paths.push(crease_e.finish());
    paths
}

/// Horizontal scroll: the ECMA-376 `horizontalScroll` default (adj 12500), the vertical scroll's
/// geometry written in its own guides rather than by rotating the vertical outline.
fn horizontal_scroll(w: f32, h: f32) -> Vec<Path> {
    let ch = 0.125 * w.min(h);
    let (ch2, ch4) = (ch / 2.0, ch / 4.0);
    let (y3, y4, y5, y6, y7) = (ch + ch2, 2.0 * ch, h - ch - ch2, h - ch, h - ch2);
    let (x3, x4) = (w - ch, w - ch2);
    let mut paths = Vec::new();

    // Path 1: filled body and its bottom-left curl.
    let mut body = Subpath::at(w, ch2, PathFill::Normal);
    body.arc(ch2, ch2, 0.0, 90.0)
        .line(x4, ch2)
        .arc(ch4, ch4, 0.0, 180.0)
        .line(x3, ch)
        .line(ch2, ch)
        .arc(ch2, ch2, 270.0, -90.0)
        .line(0.0, y7)
        .arc(ch2, ch2, 180.0, -180.0)
        .line(ch, y6)
        .line(x4, y6)
        .arc(ch2, ch2, 90.0, -90.0)
        .close();
    paths.push(body.finish());
    let mut curl = Subpath::at(ch2, y4, PathFill::Normal);
    curl.arc(ch2, ch2, 90.0, -90.0).arc(ch4, ch4, 0.0, -180.0).close();
    paths.push(curl.finish());

    // Path 2: darken-less curls.
    let mut curl_a = Subpath::at(ch2, y4, PathFill::DarkenLess);
    curl_a.arc(ch2, ch2, 90.0, -90.0).arc(ch4, ch4, 0.0, -180.0).close();
    paths.push(curl_a.finish());
    let mut curl_b = Subpath::at(x4, ch, PathFill::DarkenLess);
    curl_b.arc(ch2, ch2, 90.0, -270.0).arc(ch4, ch4, 180.0, -180.0).close();
    paths.push(curl_b.finish());

    // Path 3: stroke-only creases.
    let mut crease_a = Subpath::at(0.0, y3, PathFill::None);
    crease_a
        .arc(ch2, ch2, 180.0, 90.0)
        .line(x3, ch)
        .line(x3, ch2)
        .arc(ch2, ch2, 180.0, 180.0)
        .line(w, y5)
        .arc(ch2, ch2, 0.0, 90.0)
        .line(ch, y6)
        .line(ch, y7)
        .arc(ch2, ch2, 0.0, 180.0)
        .close();
    paths.push(crease_a.finish());
    let mut crease_b = Subpath::at(x3, ch, PathFill::None);
    crease_b.line(x4, ch).arc(ch2, ch2, 90.0, -90.0);
    paths.push(crease_b.finish());
    let mut crease_c = Subpath::at(x4, ch, PathFill::None);
    crease_c.line(x4, ch2).arc(ch4, ch4, 0.0, 180.0);
    paths.push(crease_c.finish());
    let mut crease_d = Subpath::at(ch2, y4, PathFill::None);
    crease_d.line(ch2, y3).arc(ch4, ch4, 180.0, 180.0).arc(ch2, ch2, 0.0, 180.0);
    paths.push(crease_d.finish());
    let mut crease_e = Subpath::at(ch, y3, PathFill::None);
    crease_e.line(ch, y6);
    paths.push(crease_e.finish());
    paths
}

/// Samples a cubic Bézier into `points`, appending every point after the start.
fn append_cubic(points: &mut Vec<[f32; 2]>, p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], steps: usize) {
    let p0 = *points.last().expect("cubic has a start point");
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let (u2, t2) = (u * u, t * t);
        points.push([
            u2 * u * p0[0] + 3.0 * u2 * t * p1[0] + 3.0 * u * t2 * p2[0] + t2 * t * p3[0],
            u2 * u * p0[1] + 3.0 * u2 * t * p1[1] + 3.0 * u * t2 * p2[1] + t2 * t * p3[1],
        ]);
    }
}

/// ECMA-376 `wave` at its default adjustments (adj1 12500, adj2 0): one cubic-wave period.
fn wave(w: f32, h: f32) -> Vec<Path> {
    wave_outline(w, h, 12500.0, false)
}

/// ECMA-376 `doubleWave` at its default adjustments (adj1 6250, adj2 0): two cubic-wave periods.
fn double_wave(w: f32, h: f32) -> Vec<Path> {
    wave_outline(w, h, 6250.0, true)
}

fn wave_outline(w: f32, h: f32, a1: f32, double: bool) -> Vec<Path> {
    const STEPS: usize = 64;
    let y1 = h * a1 / 100000.0;
    let dy2 = y1 * 10.0 / 3.0;
    let (y2, y3) = (y1 - dy2, y1 + dy2);
    let y4 = h - y1;
    let (y5, y6) = (y4 - dy2, y4 + dy2);
    let mut points = Vec::new();
    if double {
        let dx3 = w / 6.0;
        let dx4 = w / 3.0;
        let (x3, x4, x5) = (dx3, dx4, w / 2.0);
        let x6 = x5 + dx3;
        let x7 = (x6 + w) / 2.0;
        let (x10, x11, x12) = (dx3, dx4, w / 2.0);
        let x13 = x12 + dx3;
        let x14 = (x13 + w) / 2.0;
        points.push([0.0, y1]);
        append_cubic(&mut points, [x3, y2], [x4, y3], [x5, y1], STEPS);
        append_cubic(&mut points, [x6, y2], [x7, y3], [w, y1], STEPS);
        points.push([w, y4]);
        append_cubic(&mut points, [x14, y6], [x13, y5], [x12, y4], STEPS);
        append_cubic(&mut points, [x11, y6], [x10, y5], [0.0, y4], STEPS);
    } else {
        let dx3 = w / 3.0;
        let (x3, x4) = (dx3, 2.0 * w / 3.0);
        points.push([0.0, y1]);
        append_cubic(&mut points, [x3, y2], [x4, y3], [w, y1], STEPS);
        points.push([w, y4]);
        append_cubic(&mut points, [x4, y6], [x3, y5], [0.0, y4], STEPS);
    }
    vec![Path { points, closed: true, hole: false, fill: PathFill::Normal }]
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
    fn ribbon_presets_carry_fold_contours() {
        for preset in [ShapePreset::Ribbon, ShapePreset::Ribbon2, ShapePreset::EllipseRibbon, ShapePreset::EllipseRibbon2] {
            let paths = geometry(preset, 100.0, 60.0);
            assert_eq!(paths.len(), 6, "{preset:?}");
            assert_eq!(paths[0].fill, PathFill::Normal);
            assert_eq!(paths.iter().filter(|p| p.fill == PathFill::DarkenLess).count(), 3, "{preset:?}");
            assert_eq!(paths.iter().filter(|p| p.fill == PathFill::None).count(), 2, "{preset:?}");
            assert!(paths[4].fill == PathFill::None && !paths[4].closed, "{preset:?}: crease strokes are open");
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

    #[test]
    fn left_right_ribbon_carries_its_fold_and_creases() {
        let paths = geometry(ShapePreset::LeftRightRibbon, 100.0, 60.0);
        assert_eq!(paths.len(), 5, "body, fold, stroke contour and two creases");
        assert_eq!(paths[1].fill, PathFill::DarkenLess);
        assert_eq!(paths.iter().filter(|p| p.fill == PathFill::None).count(), 3);
        assert!(paths[0].points.iter().any(|p| (p[0] - 30.0).abs() < 0.05 && p[1].abs() < 0.05), "top corner at x1");
        assert!(paths[0].points.iter().any(|p| p[0].abs() < 0.05 && (p[1] - 25.0).abs() < 0.05), "left edge starts at ly2");
    }

    #[test]
    fn waves_follow_the_ecma_cubic_guides() {
        // PowerPoint/ECMA guide points for `wave` at 216pt square: (0.21875, 0.00484),
        // (1, 0.125), (1, 0.875) and (0, 0.875).
        let paths = geometry(ShapePreset::Wave, 100.0, 100.0);
        assert_eq!(paths.len(), 1);
        let points = &paths[0].points;
        let top_at = |x: f32| points.iter().filter(|p| (p[0] - x).abs() < 0.05).map(|p| p[1]).fold(f32::INFINITY, f32::min);
        assert!((top_at(0.0) - 12.5).abs() < 0.01, "wave starts at y=0.125h: {:?}", top_at(0.0));
        assert!((top_at(21.875) - 0.484).abs() < 0.05, "the top curve reaches y=0.00484h near x=0.21875w: {:?}", top_at(21.875));
        assert!((top_at(100.0) - 12.5).abs() < 0.01, "wave ends at y=0.125h: {:?}", top_at(100.0));
        assert!(points.iter().any(|p| (p[0] - 100.0).abs() < 0.01 && (p[1] - 87.5).abs() < 0.01), "bottom starts at y=0.875h");
        assert!(points.iter().any(|p| p[0].abs() < 0.01 && (p[1] - 87.5).abs() < 0.01), "bottom ends at y=0.875h");

        // doubleWave default adj1=6250: top and bottom edges meet at y=0.0625h and y=0.9375h.
        let paths = geometry(ShapePreset::DoubleWave, 100.0, 100.0);
        assert_eq!(paths.len(), 1);
        let points = &paths[0].points;
        for x in [0.0, 50.0, 100.0] {
            let y = points.iter().filter(|p| (p[0] - x).abs() < 0.05).map(|p| p[1]).fold(f32::INFINITY, f32::min);
            assert!((y - 6.25).abs() < 0.02, "doubleWave top at x={x}: {y}");
        }
        assert!(points.iter().any(|p| (p[0] - 100.0).abs() < 0.01 && (p[1] - 93.75).abs() < 0.02));
        assert!(points.iter().any(|p| p[0].abs() < 0.01 && (p[1] - 93.75).abs() < 0.02));
    }

    #[test]
    fn scrolls_carry_their_shaded_curls_and_stroke_creases() {
        for preset in [ShapePreset::VerticalScroll, ShapePreset::HorizontalScroll] {
            let paths = geometry(preset, 100.0, 60.0);
            let count = |fill: PathFill| paths.iter().filter(|p| p.fill == fill).count();
            assert_eq!(count(PathFill::Normal), 2, "{preset:?}: body and inner curl");
            assert_eq!(count(PathFill::DarkenLess), 2, "{preset:?}: two shaded curls");
            assert_eq!(count(PathFill::None), 5, "{preset:?}: five stroke-only creases");
            assert_eq!(
                paths.iter().filter(|p| p.fill == PathFill::None && p.closed).count(),
                1,
                "{preset:?}: only the body outline closes its stroke path"
            );
            for path in &paths {
                assert!(path.points.len() >= 2, "{preset:?}: degenerate path");
                for &[x, y] in &path.points {
                    assert!((-0.01..=100.01).contains(&x) && (-0.01..=60.01).contains(&y), "{preset:?}: ({x},{y}) outside 100x60");
                }
            }
        }
        // verticalScroll body starts at (ch2, b) with ch=12.5 on a 100x100 box; its stroke-only
        // crease closes after the lower-left 180-degree arc reaches (ch2, y3) = (6.25, 87.5).
        let paths = geometry(ShapePreset::VerticalScroll, 100.0, 100.0);
        assert_eq!(paths[0].points.first().copied(), Some([6.25, 100.0]));
        assert!(
            paths[4].points.iter().any(|p| (p[0] - 6.25).abs() < 0.01 && (p[1] - 87.5).abs() < 0.01),
            "the lower-left curl reaches its endpoint before closing: {:?}",
            paths[4].points.last()
        );
        let paths = geometry(ShapePreset::HorizontalScroll, 100.0, 100.0);
        assert_eq!(paths[0].points.first().copied(), Some([100.0, 6.25]));
    }
}
