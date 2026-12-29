//! Stars, seals, ribbons, scrolls and waves.
//!
//! Stars are generated parametrically: `2n` vertices alternating between an outer radius of 1 and
//! an inner radius taken from the ECMA-376 default adjustment, then normalised so the star's
//! vertex bounds fill the shape box. The seals use the control points of the public
//! `irregularSeal1`/`irregularSeal2` preset definitions, scaled from the 21600-unit design grid.
//! Ribbons, scrolls and waves are built from explicit outlines / sine bands.

use std::f32::consts::{PI, TAU};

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

/// Left-right ribbon: a horizontal band pinched by a raised centre knot.
const LEFT_RIGHT_RIBBON: [[f32; 2]; 16] = [
    [0.0, 0.18],
    [0.36, 0.10],
    [0.42, 0.10],
    [0.42, 0.02],
    [0.58, 0.02],
    [0.58, 0.10],
    [0.64, 0.10],
    [1.0, 0.18],
    [1.0, 0.82],
    [0.64, 0.90],
    [0.58, 0.90],
    [0.58, 0.98],
    [0.42, 0.98],
    [0.42, 0.90],
    [0.36, 0.90],
    [0.0, 0.82],
];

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
        ShapePreset::LeftRightRibbon => polygon(normalised(&LEFT_RIGHT_RIBBON, w, h, false)),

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

    vec![
        Path { points: outer, closed: true, hole: false, fill: PathFill::Normal },
        Path { points: curl, closed: true, hole: false, fill: PathFill::Normal },
    ]
}

/// Horizontal scroll: the vertical scroll rotated a quarter turn clockwise.
fn horizontal_scroll(w: f32, h: f32) -> Vec<Path> {
    vertical_scroll(h, w)
        .into_iter()
        .map(|path| Path {
            points: path.points.into_iter().map(|[x, y]| [w - y, x]).collect(),
            closed: path.closed,
            hole: path.hole,
            fill: path.fill,
        })
        .collect()
}

/// A wavy band: `cycles` full sine periods along the horizontal axis.
fn wave_band(w: f32, h: f32, cycles: f32) -> Vec<Path> {
    const STEPS: usize = 64;
    let amplitude = 0.18 * h;
    let base = 0.36 * h;
    let thickness = 0.28 * h;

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
}
