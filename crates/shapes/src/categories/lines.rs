//! Lines: plain lines, connectors and the arc.
//!
//! Connectors are authored from the ECMA-376 `presetShapeDefinitions.xml` paths, using the
//! presets' default adjustments. Curved connectors and the arc are cubic Bézier/elliptical arcs
//! sampled into open polylines (the shared [`Path`] contract stores points, not curves).

use std::f32::consts::PI;

use crate::{Path, ShapePreset};

/// Number of samples per cubic Bézier segment; enough to read as a smooth curve at sheet scale.
const CURVE_STEPS: usize = 24;

/// Samples along the default 3/4-circle arc.
const ARC_STEPS: usize = 72;

/// Wraps open polyline points as a single stroke-only path.
fn open(mut points: Vec<[f32; 2]>) -> Vec<Path> {
    // Collapsed sides (a zero-width or zero-height box) repeat vertices; drop consecutive
    // duplicates so the arrowhead reads the last distinct segment. A path collapsed to one point
    // keeps a duplicate endpoint so it still has two entries.
    points.dedup();
    if points.len() == 1 {
        points.push(points[0]);
    }
    vec![Path { points, closed: false, hole: false, shade: 1.0, stroke: true }]
}

/// Appends a cubic Bézier from `p0` (already present) to `p3`, excluding `p0`.
fn cubic(points: &mut Vec<[f32; 2]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) {
    for i in 1..=CURVE_STEPS {
        let t = i as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        points.push([a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]]);
    }
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        // Straight strokes: `line`, `lineInv` and the straight connector all run corner to corner.
        ShapePreset::Line | ShapePreset::StraightConnector1 => open(vec![[0.0, 0.0], [w, h]]),
        ShapePreset::LineInv => open(vec![[0.0, h], [w, 0.0]]),

        // bentConnector2: one bend at the top-right corner.
        ShapePreset::BentConnector2 => open(vec![[0.0, 0.0], [w, 0.0], [w, h]]),

        // bentConnector3, adj1 = 0.5: two bends around a vertical mid segment.
        ShapePreset::BentConnector3 => {
            let x1 = w * 0.5;
            open(vec![[0.0, 0.0], [x1, 0.0], [x1, h], [w, h]])
        }

        // bentConnector4, adj1 = adj2 = 0.5.
        ShapePreset::BentConnector4 => {
            let (x1, y2) = (w * 0.5, h * 0.5);
            open(vec![[0.0, 0.0], [x1, 0.0], [x1, y2], [w, y2], [w, h]])
        }

        // bentConnector5, adj1 = adj2 = adj3 = 0.5 (the per-spec formula; with the defaults
        // x1 == x3, so the middle horizontal segment collapses).
        ShapePreset::BentConnector5 => {
            let x1 = w * 0.5;
            let x3 = w * 0.5;
            let y2 = h * 0.5;
            open(vec![[0.0, 0.0], [x1, 0.0], [x1, y2], [x3, y2], [x3, h], [w, h]])
        }

        // curvedConnector2: a single cubic from top-left to bottom-right.
        ShapePreset::CurvedConnector2 => {
            let mut points = vec![[0.0, 0.0]];
            cubic(&mut points, [0.0, 0.0], [w * 0.5, 0.0], [w, h * 0.5], [w, h]);
            open(points)
        }

        // curvedConnector3, adj1 = 0.5: two cubics through the vertical mid line.
        ShapePreset::CurvedConnector3 => {
            let x2 = w * 0.5;
            let x1 = x2 * 0.5;
            let x3 = (w + x2) * 0.5;
            let mut points = vec![[0.0, 0.0]];
            cubic(&mut points, [0.0, 0.0], [x1, 0.0], [x2, h * 0.25], [x2, h * 0.5]);
            cubic(&mut points, [x2, h * 0.5], [x2, h * 0.75], [x3, h], [w, h]);
            open(points)
        }

        // curvedConnector4, adj1 = adj2 = 0.5: three cubics with a horizontal mid segment.
        ShapePreset::CurvedConnector4 => {
            let x2 = w * 0.5;
            let x1 = x2 * 0.5;
            let x3 = (w + x2) * 0.5;
            let x4 = (x2 + x3) * 0.5;
            let x5 = (x3 + w) * 0.5;
            let y4 = h * 0.5;
            let y1 = y4 * 0.5;
            let y2 = y1 * 0.5;
            let y3 = (y1 + y4) * 0.5;
            let y5 = (h + y4) * 0.5;
            let mut points = vec![[0.0, 0.0]];
            cubic(&mut points, [0.0, 0.0], [x1, 0.0], [x2, y2], [x2, y1]);
            cubic(&mut points, [x2, y1], [x2, y3], [x4, y4], [x3, y4]);
            cubic(&mut points, [x3, y4], [x5, y4], [w, y5], [w, h]);
            open(points)
        }

        // curvedConnector5, adj1 = adj2 = adj3 = 0.5: four cubics.
        ShapePreset::CurvedConnector5 => {
            let x3 = w * 0.5;
            let x6 = w * 0.5;
            let x1 = (x3 + x6) * 0.5;
            let x2 = x3 * 0.5;
            let x4 = (x3 + x1) * 0.5;
            let x5 = (x6 + x1) * 0.5;
            let x7 = (x6 + w) * 0.5;
            let y4 = h * 0.5;
            let y1 = y4 * 0.5;
            let y2 = y1 * 0.5;
            let y3 = (y1 + y4) * 0.5;
            let y5 = (h + y4) * 0.5;
            let y6 = (y5 + y4) * 0.5;
            let y7 = (y5 + h) * 0.5;
            let mut points = vec![[0.0, 0.0]];
            cubic(&mut points, [0.0, 0.0], [x2, 0.0], [x3, y2], [x3, y1]);
            cubic(&mut points, [x3, y1], [x3, y3], [x4, y4], [x1, y4]);
            cubic(&mut points, [x1, y4], [x5, y4], [x6, y6], [x6, y5]);
            cubic(&mut points, [x6, y5], [x6, y7], [x7, h], [w, h]);
            open(points)
        }

        // arc, adj1 = 16200000 (270°), adj2 = 0: a positive quarter turn from the top centre
        // to the right centre, through the upper-right quadrant.
        ShapePreset::Arc => {
            let (cx, cy) = (w * 0.5, h * 0.5);
            let start = 1.5 * PI;
            let sweep = 0.5 * PI;
            let points = (0..=ARC_STEPS)
                .map(|i| {
                    let angle = start + sweep * i as f32 / ARC_STEPS as f32;
                    [cx + cx * angle.cos(), cy + cy * angle.sin()]
                })
                .collect();
            open(points)
        }

        // Lines owns no other preset.
        _ => unreachable!("non-Lines preset passed to lines::path: {preset:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: [ShapePreset; 12] = [
        ShapePreset::Line,
        ShapePreset::StraightConnector1,
        ShapePreset::LineInv,
        ShapePreset::BentConnector2,
        ShapePreset::BentConnector3,
        ShapePreset::BentConnector4,
        ShapePreset::BentConnector5,
        ShapePreset::CurvedConnector2,
        ShapePreset::CurvedConnector3,
        ShapePreset::CurvedConnector4,
        ShapePreset::CurvedConnector5,
        ShapePreset::Arc,
    ];

    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    #[test]
    fn every_lines_preset_has_finite_open_geometry_inside_the_box() {
        for preset in LINES {
            for (w, h) in SIZES {
                let paths = crate::geometry(preset, w, h);
                assert_eq!(paths.len(), 1, "{preset:?}: expected one path");
                let path = &paths[0];
                assert!(!path.closed, "{preset:?}: lines are stroke only");
                assert!(path.points.len() >= 2, "{preset:?}: needs at least two points");
                for &[x, y] in &path.points {
                    assert!(x.is_finite() && y.is_finite(), "{preset:?}: non-finite point");
                    assert!((0.0..=w).contains(&x) && (0.0..=h).contains(&y), "{preset:?}: point ({x}, {y}) outside {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn bent_and_curved_connectors_bend() {
        let presets = [
            ShapePreset::BentConnector2,
            ShapePreset::BentConnector3,
            ShapePreset::BentConnector4,
            ShapePreset::BentConnector5,
            ShapePreset::CurvedConnector2,
            ShapePreset::CurvedConnector3,
            ShapePreset::CurvedConnector4,
            ShapePreset::CurvedConnector5,
        ];
        for preset in presets {
            let path = &crate::geometry(preset, 100.0, 100.0)[0];
            assert!(path.points.len() > 2, "{preset:?}: connector has only two points");
        }
    }

    #[test]
    fn line_and_arc_match_the_preset_endpoints() {
        assert_eq!(crate::geometry(ShapePreset::Line, 100.0, 50.0)[0].points, vec![[0.0, 0.0], [100.0, 50.0]]);
        assert_eq!(crate::geometry(ShapePreset::LineInv, 100.0, 50.0)[0].points, vec![[0.0, 50.0], [100.0, 0.0]]);
        let arc = &crate::geometry(ShapePreset::Arc, 100.0, 50.0)[0].points;
        let (first, last) = (arc[0], *arc.last().unwrap());
        assert!((first[0] - 50.0).abs() < 0.01 && first[1].abs() < 0.01, "arc start: {first:?}");
        assert!((last[0] - 100.0).abs() < 0.01 && (last[1] - 25.0).abs() < 0.01, "arc end: {last:?}");
    }

    #[test]
    fn collapsed_connectors_drop_consecutive_duplicate_points() {
        for preset in [ShapePreset::BentConnector2, ShapePreset::BentConnector3, ShapePreset::BentConnector4, ShapePreset::BentConnector5] {
            for (w, h) in [(0.0, 100.0), (100.0, 0.0)] {
                let path = &crate::geometry(preset, w, h)[0];
                assert!(path.points.len() >= 2, "{preset:?} at {w}x{h}: needs an endpoint");
                assert!(path.points.windows(2).all(|pair| pair[0] != pair[1]), "{preset:?} at {w}x{h}: {:?}", path.points);
                let tail = &path.points[path.points.len() - 2..];
                assert_ne!(tail[0], tail[1], "{preset:?} at {w}x{h}: collapsed arrowhead direction");
            }
        }
    }

    #[test]
    fn sampling_helpers_stay_in_the_unit_box() {
        let mut points = vec![[0.0, 0.0]];
        cubic(&mut points, [0.0, 0.0], [25.0, 0.0], [50.0, 50.0], [100.0, 100.0]);
        assert_eq!(points.len(), CURVE_STEPS + 1);
        for &[x, y] in &points {
            assert!((0.0..=100.0).contains(&x) && (0.0..=100.0).contains(&y));
        }
    }
}
