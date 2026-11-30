//! Callouts.
//!
//! Geometry follows the ECMA-376 preset definitions (`callout1`..`callout3`, the border and accent
//! variants, the wedge callouts, `cloudCallout` and the arrow callouts), adapted to this crate's
//! contract that every point lies inside the shape's box: the standard defaults place the pointer
//! tip beyond the frame, so the tail is drawn between the body and the box edge instead.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::polygon;
use crate::{Path, ShapePreset};

/// Height of the wedge-callout body as a fraction of the box; the rest holds the pointer.
const WEDGE_BODY: f32 = 0.82;

/// The pointer tip of the wedge callouts and the cloud callout.
///
/// ECMA-376's default adjust values put the tip at `(0.5w - 0.20833w, 0.5h + 0.625h)`, i.e.
/// below the box. Scaling that offset from the centre until it meets the box gives the canonical
/// down-left pointer at `(w / 3, h)` for every box size.
fn wedge_tip(w: f32, h: f32) -> [f32; 2] {
    let dx = -0.20833 * w;
    let dy = 0.625 * h;
    let t_x = (0.5 * w) / -dx;
    let t_y = (0.5 * h) / dy;
    let t = t_x.min(t_y);
    [0.5 * w + dx * t, 0.5 * h + dy * t]
}

/// Appends a flattened quarter-ellipse to `points`, skipping its first sample because the caller
/// has already emitted the arc's start point.
fn push_arc(points: &mut Vec<[f32; 2]>, cx: f32, cy: f32, r: f32, start: f32, sweep: f32) {
    if r < 0.01 {
        return;
    }
    const STEPS: usize = 6;
    for i in 1..=STEPS {
        let angle = start + sweep * i as f32 / STEPS as f32;
        points.push([cx + r * angle.cos(), cy + r * angle.sin()]);
    }
}

/// Rectangle (optionally rounded) with a triangular pointer growing out of its bottom edge.
fn wedge_rect(w: f32, h: f32, rounded: bool) -> Vec<Path> {
    let body_h = WEDGE_BODY * h;
    let radius = if rounded {
        (0.16667 * w.min(h)).min(w / 4.0).min(body_h / 4.0)
    } else {
        0.0
    };
    let tip = wedge_tip(w, h);
    let half_base = 0.13 * w;
    let bx1 = (tip[0] - half_base).max(radius);
    let bx2 = (tip[0] + half_base).min(w - radius);

    let mut points = Vec::with_capacity(24);
    points.push([radius, 0.0]);
    points.push([w - radius, 0.0]);
    push_arc(&mut points, w - radius, radius, radius, -FRAC_PI_2, FRAC_PI_2);
    points.push([w, body_h - radius]);
    push_arc(&mut points, w - radius, body_h - radius, radius, 0.0, FRAC_PI_2);
    points.push([bx2, body_h]);
    points.push(tip);
    points.push([bx1, body_h]);
    points.push([radius, body_h]);
    push_arc(&mut points, radius, body_h - radius, radius, FRAC_PI_2, FRAC_PI_2);
    points.push([0.0, radius]);
    push_arc(&mut points, radius, radius, radius, PI, FRAC_PI_2);
    points.pop();
    polygon(points)
}

/// Ellipse with a wedge-shaped pointer cut into its lower-left outline.
fn wedge_ellipse(w: f32, h: f32) -> Vec<Path> {
    let cx = 0.5 * w;
    let cy = 0.5 * WEDGE_BODY * h;
    let rx = 0.5 * w;
    let ry = 0.5 * WEDGE_BODY * h;
    let tip = wedge_tip(w, h);

    // Parameter angle of the default pointer direction on this ellipse.
    let phi = (0.625 / (0.5 * WEDGE_BODY)).atan2(-0.20833 / 0.5);
    let delta = 0.16;
    const STEPS: usize = 72;
    let start = phi + delta;
    let end = phi - delta + TAU;

    let mut points = Vec::with_capacity(STEPS + 2);
    for i in 0..=STEPS {
        let angle = start + (end - start) * i as f32 / STEPS as f32;
        points.push([cx + rx * angle.cos(), cy + ry * angle.sin()]);
    }
    points.push(tip);
    polygon(points)
}

/// A closed circle, flattened to a polygon.
fn circle(center: [f32; 2], radius: f32, w: f32, h: f32) -> Path {
    let radius = radius.min(0.5 * w).min(0.5 * h);
    let cx = center[0].clamp(radius, w - radius);
    let cy = center[1].clamp(radius, h - radius);
    const STEPS: usize = 16;
    let points = (0..STEPS)
        .map(|i| {
            let angle = TAU * i as f32 / STEPS as f32;
            [cx + radius * angle.cos(), cy + radius * angle.sin()]
        })
        .collect();
    Path { points, closed: true }
}

/// Scalloped cloud body plus three bubbles narrowing towards the pointer tip.
fn cloud_callout(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let cx = 0.5 * w;
    let cy = 0.40 * h;
    let rx = 0.43 * w;
    let ry = 0.34 * h;
    let lobes = 9.0;

    const STEPS: usize = 90;
    let points = (0..STEPS)
        .map(|i| {
            let angle = TAU * i as f32 / STEPS as f32;
            let bump = 1.0 + 0.09 * (lobes * angle).sin();
            [cx + rx * bump * angle.cos(), cy + ry * bump * angle.sin()]
        })
        .collect();

    let tip = wedge_tip(w, h);
    let mut paths = vec![Path { points, closed: true }];
    let direction = [tip[0] - cx, tip[1] - cy];
    for (progress, radius) in [(0.60, 0.085), (0.78, 0.060), (0.91, 0.042)] {
        let center = [cx + direction[0] * progress, cy + direction[1] * progress];
        paths.push(circle(center, radius * ss, w, h));
    }
    paths
}

/// The line callouts: a body rectangle plus a stroked pointer of one, two or three segments.
///
/// ECMA-376 draws the body across the whole frame and lets the pointer run outside it. This crate
/// keeps every coordinate in the box, so the body is inset and the pointer runs from its
/// bottom-left corner to the box corner.
fn line_callout(w: f32, h: f32, segments: usize, accent: bool) -> Vec<Path> {
    let ss = w.min(h);
    let margin = 0.16 * ss;
    let left = margin;
    let top = margin;
    let right = w - margin;
    let bottom = h - margin;

    let mut paths = vec![Path {
        points: vec![[left, top], [right, top], [right, bottom], [left, bottom]],
        closed: true,
    }];

    if accent {
        let x = left + 0.10 * (right - left);
        paths.push(Path { points: vec![[x, top], [x, bottom]], closed: false });
    }

    let pointer = match segments {
        1 => vec![[left, bottom], [0.0, h]],
        2 => vec![[left, bottom], [0.5 * margin, bottom], [0.0, h]],
        _ => vec![
            [left, bottom],
            [0.5 * margin, bottom],
            [0.5 * margin, h - 0.5 * margin],
            [0.0, h],
        ],
    };
    paths.push(Path { points: pointer, closed: false });
    paths
}

/// Horizontal block arrow (`rightArrowCallout`, `leftArrowCallout`).
fn horizontal_arrow(w: f32, h: f32, left: bool) -> Vec<Path> {
    let ss = w.min(h);
    let a2 = 25000.0_f32.min(50000.0 * h / ss);
    let a1 = 25000.0_f32.min(2.0 * a2);
    let a3 = 25000.0_f32.min(100000.0 * w / ss);
    let q2 = a3 * ss / w;
    let a4 = 64977.0_f32.min(100000.0 - q2);

    let dy1 = ss * a2 / 100000.0;
    let dy2 = ss * a1 / 200000.0;
    let dx3 = ss * a3 / 100000.0;
    let y1 = 0.5 * h - dy1;
    let y2 = 0.5 * h - dy2;
    let y3 = 0.5 * h + dy2;
    let y4 = 0.5 * h + dy1;

    let points = if left {
        let x1 = dx3;
        let x2 = w - w * a4 / 100000.0;
        vec![
            [0.0, 0.5 * h],
            [x1, y1],
            [x1, y2],
            [x2, y2],
            [x2, 0.0],
            [w, 0.0],
            [w, h],
            [x2, h],
            [x2, y3],
            [x1, y3],
            [x1, y4],
        ]
    } else {
        let x3 = w - dx3;
        let x2 = w * a4 / 100000.0;
        vec![
            [0.0, 0.0],
            [x2, 0.0],
            [x2, y2],
            [x3, y2],
            [x3, y1],
            [w, 0.5 * h],
            [x3, y4],
            [x3, y3],
            [x2, y3],
            [x2, h],
            [0.0, h],
        ]
    };
    polygon(points)
}

/// Vertical block arrow (`upArrowCallout`, `downArrowCallout`).
fn vertical_arrow(w: f32, h: f32, up: bool) -> Vec<Path> {
    let ss = w.min(h);
    let a2 = 25000.0_f32.min(50000.0 * w / ss);
    let a1 = 25000.0_f32.min(2.0 * a2);
    let a3 = 25000.0_f32.min(100000.0 * h / ss);
    let q2 = a3 * ss / h;
    let a4 = 64977.0_f32.min(100000.0 - q2);

    let dx1 = ss * a2 / 100000.0;
    let dx2 = ss * a1 / 200000.0;
    let x1 = 0.5 * w - dx1;
    let x2 = 0.5 * w - dx2;
    let x3 = 0.5 * w + dx2;
    let x4 = 0.5 * w + dx1;

    let points = if up {
        let y1 = ss * a3 / 100000.0;
        let y2 = h - h * a4 / 100000.0;
        vec![
            [0.0, y2],
            [x2, y2],
            [x2, y1],
            [x1, y1],
            [0.5 * w, 0.0],
            [x4, y1],
            [x3, y1],
            [x3, y2],
            [w, y2],
            [w, h],
            [0.0, h],
        ]
    } else {
        let y3 = h - ss * a3 / 100000.0;
        let y2 = h * a4 / 100000.0;
        vec![
            [0.0, 0.0],
            [w, 0.0],
            [w, y2],
            [x3, y2],
            [x3, y3],
            [x4, y3],
            [0.5 * w, h],
            [x1, y3],
            [x2, y3],
            [x2, y2],
            [0.0, y2],
        ]
    };
    polygon(points)
}

/// Two-headed block arrow (`leftRightArrowCallout`, `upDownArrowCallout`).
fn double_arrow(w: f32, h: f32, vertical: bool) -> Vec<Path> {
    let ss = w.min(h);
    if vertical {
        let a2 = 25000.0_f32.min(50000.0 * w / ss);
        let a1 = 25000.0_f32.min(2.0 * a2);
        let a3 = 25000.0_f32.min(50000.0 * h / ss);
        let q2 = a3 * ss / (0.5 * h);
        let a4 = 48123.0_f32.min(100000.0 - q2);

        let dx1 = ss * a2 / 100000.0;
        let dx2 = ss * a1 / 200000.0;
        let x1 = 0.5 * w - dx1;
        let x2 = 0.5 * w - dx2;
        let x3 = 0.5 * w + dx2;
        let x4 = 0.5 * w + dx1;
        let y1 = ss * a3 / 100000.0;
        let y4 = h - y1;
        let dy2 = h * a4 / 200000.0;
        let y2 = 0.5 * h - dy2;
        let y3 = 0.5 * h + dy2;
        polygon(vec![
            [0.0, y2],
            [x2, y2],
            [x2, y1],
            [x1, y1],
            [0.5 * w, 0.0],
            [x4, y1],
            [x3, y1],
            [x3, y2],
            [w, y2],
            [w, y3],
            [x3, y3],
            [x3, y4],
            [x4, y4],
            [0.5 * w, h],
            [x1, y4],
            [x2, y4],
            [x2, y3],
            [0.0, y3],
        ])
    } else {
        let a2 = 25000.0_f32.min(50000.0 * h / ss);
        let a1 = 25000.0_f32.min(2.0 * a2);
        let a3 = 25000.0_f32.min(50000.0 * w / ss);
        let q2 = a3 * ss / (0.5 * w);
        let a4 = 48123.0_f32.min(100000.0 - q2);

        let dy1 = ss * a2 / 100000.0;
        let dy2 = ss * a1 / 200000.0;
        let y1 = 0.5 * h - dy1;
        let y2 = 0.5 * h - dy2;
        let y3 = 0.5 * h + dy2;
        let y4 = 0.5 * h + dy1;
        let x1 = ss * a3 / 100000.0;
        let x4 = w - x1;
        let dx2 = w * a4 / 200000.0;
        let x2 = 0.5 * w - dx2;
        let x3 = 0.5 * w + dx2;
        polygon(vec![
            [0.0, 0.5 * h],
            [x1, y1],
            [x1, y2],
            [x2, y2],
            [x2, 0.0],
            [x3, 0.0],
            [x3, y2],
            [x4, y2],
            [x4, y1],
            [w, 0.5 * h],
            [x4, y4],
            [x4, y3],
            [x3, y3],
            [x3, h],
            [x2, h],
            [x2, y3],
            [x1, y3],
            [x1, y4],
        ])
    }
}

/// Four-headed block arrow (`quadArrowCallout`).
fn quad_arrow(w: f32, h: f32) -> Vec<Path> {
    let ss = w.min(h);
    let a2 = 18515.0_f32;
    let a1 = 18515.0_f32.min(2.0 * a2);
    let a3 = 18515.0_f32.min(50000.0 - a2);
    let a4 = 48123.0_f32.min(100000.0 - 2.0 * a3);

    let dx2 = ss * a2 / 100000.0;
    let dx3 = ss * a1 / 200000.0;
    let ah = ss * a3 / 100000.0;
    let dx1 = w * a4 / 200000.0;
    let dy1 = h * a4 / 200000.0;

    let hc = 0.5 * w;
    let vc = 0.5 * h;
    let x8 = w - ah;
    let x2 = hc - dx1;
    let x7 = hc + dx1;
    let x3 = hc - dx2;
    let x6 = hc + dx2;
    let x4 = hc - dx3;
    let x5 = hc + dx3;
    let y8 = h - ah;
    let y2 = vc - dy1;
    let y7 = vc + dy1;
    let y3 = vc - dx2;
    let y6 = vc + dx2;
    let y4 = vc - dx3;
    let y5 = vc + dx3;

    polygon(vec![
        [0.0, vc],
        [ah, y3],
        [ah, y4],
        [x2, y4],
        [x2, y2],
        [x4, y2],
        [x4, ah],
        [x3, ah],
        [hc, 0.0],
        [x6, ah],
        [x5, ah],
        [x5, y2],
        [x7, y2],
        [x7, y4],
        [x8, y4],
        [x8, y3],
        [w, vc],
        [x8, y6],
        [x8, y5],
        [x7, y5],
        [x7, y7],
        [x5, y7],
        [x5, y8],
        [x6, y8],
        [hc, h],
        [x3, y8],
        [x4, y8],
        [x4, y7],
        [x2, y7],
        [x2, y5],
        [ah, y5],
        [ah, y6],
    ])
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Callout1 => line_callout(w, h, 1, false),
        ShapePreset::Callout2 => line_callout(w, h, 2, false),
        ShapePreset::Callout3 => line_callout(w, h, 3, false),
        ShapePreset::BorderCallout1 => line_callout(w, h, 1, false),
        ShapePreset::BorderCallout2 => line_callout(w, h, 2, false),
        ShapePreset::BorderCallout3 => line_callout(w, h, 3, false),
        ShapePreset::AccentCallout1 => line_callout(w, h, 1, true),
        ShapePreset::AccentCallout2 => line_callout(w, h, 2, true),
        ShapePreset::AccentCallout3 => line_callout(w, h, 3, true),
        ShapePreset::AccentBorderCallout1 => line_callout(w, h, 1, true),
        ShapePreset::AccentBorderCallout2 => line_callout(w, h, 2, true),
        ShapePreset::AccentBorderCallout3 => line_callout(w, h, 3, true),
        ShapePreset::WedgeRectCallout => wedge_rect(w, h, false),
        ShapePreset::WedgeRoundRectCallout => wedge_rect(w, h, true),
        ShapePreset::WedgeEllipseCallout => wedge_ellipse(w, h),
        ShapePreset::CloudCallout => cloud_callout(w, h),
        ShapePreset::RightArrowCallout => horizontal_arrow(w, h, false),
        ShapePreset::LeftArrowCallout => horizontal_arrow(w, h, true),
        ShapePreset::UpArrowCallout => vertical_arrow(w, h, true),
        ShapePreset::DownArrowCallout => vertical_arrow(w, h, false),
        ShapePreset::LeftRightArrowCallout => double_arrow(w, h, false),
        ShapePreset::QuadArrowCallout => quad_arrow(w, h),
        ShapePreset::UpDownArrowCallout => double_arrow(w, h, true),
        // `geometry` only dispatches `Category::Callouts` here, and the list above is complete.
        _ => unreachable!("{} is not a callout", preset.xml_name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry, Category};

    const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

    fn callouts() -> impl Iterator<Item = ShapePreset> {
        ShapePreset::ALL.iter().copied().filter(|p| p.category() == Category::Callouts)
    }

    #[test]
    fn all_twenty_three_callouts_are_implemented() {
        assert_eq!(callouts().count(), 23);
        let fallback = vec![Path {
            points: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            closed: true,
        }];
        for preset in callouts() {
            assert_ne!(geometry(preset, 100.0, 100.0), fallback, "{} still uses the fallback", preset.xml_name());
        }
    }

    #[test]
    fn every_callout_stays_in_bounds() {
        for &(w, h) in &SIZES {
            for preset in callouts() {
                let paths = geometry(preset, w, h);
                assert!(!paths.is_empty(), "{}: no paths", preset.xml_name());
                for path in &paths {
                    assert!(!path.points.is_empty(), "{}: empty path", preset.xml_name());
                    for &[x, y] in &path.points {
                        assert!(x.is_finite() && y.is_finite(), "{}: non-finite point", preset.xml_name());
                        assert!(
                            (0.0..=w).contains(&x) && (0.0..=h).contains(&y),
                            "{}: ({x}, {y}) outside {w}x{h}",
                            preset.xml_name()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn line_callouts_have_a_stroked_pointer() {
        for preset in callouts() {
            let name = preset.xml_name();
            if !(name.starts_with("callout")
                || name.starts_with("borderCallout")
                || name.starts_with("accentCallout")
                || name.starts_with("accentBorderCallout"))
            {
                continue;
            }
            let paths = geometry(preset, 100.0, 100.0);
            assert!(
                paths.iter().any(|p| !p.closed),
                "{name}: expected a stroked pointer path"
            );
        }
    }

    #[test]
    fn wedge_callouts_point_past_the_body() {
        let wedges = [
            ShapePreset::WedgeRectCallout,
            ShapePreset::WedgeRoundRectCallout,
            ShapePreset::WedgeEllipseCallout,
        ];
        for &(w, h) in &SIZES {
            let tip = wedge_tip(w, h);
            for preset in wedges {
                let paths = geometry(preset, w, h);
                assert!(
                    paths
                        .iter()
                        .flat_map(|p| &p.points)
                        .any(|p| (p[0] - tip[0]).abs() < 1e-4 && (p[1] - tip[1]).abs() < 1e-4),
                    "{}: pointer tip {tip:?} missing",
                    preset.xml_name()
                );

                let centroid = [0.5 * w, 0.5 * WEDGE_BODY * h];
                let distance = ((tip[0] - centroid[0]).powi(2) + (tip[1] - centroid[1]).powi(2)).sqrt();
                assert!(
                    distance > 0.25 * h,
                    "{}: tip {tip:?} is not outside the body centroid {centroid:?}",
                    preset.xml_name()
                );
                assert!(tip[1] > WEDGE_BODY * h, "{}: tip is not below the body", preset.xml_name());
            }
        }
    }

    #[test]
    fn cloud_callout_has_a_tail_of_bubbles() {
        let paths = geometry(ShapePreset::CloudCallout, 100.0, 100.0);
        assert!(paths.len() >= 4, "cloud + three bubbles expected, got {}", paths.len());
        assert!(paths.iter().all(|p| p.closed));
    }
}
