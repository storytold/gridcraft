//! Rectangles and their corner variants.

use std::f32::consts::{FRAC_PI_2, PI};

use super::fallback;
use crate::{Path, ShapePreset};

/// Rounded rectangle with Excel's default corner radius (16667/100000 of the shorter side),
/// flattened to a polyline.
fn rounded_rect(w: f32, h: f32) -> Vec<Path> {
    let radius = (0.16667 * w.min(h)).min(w / 2.0).min(h / 2.0);
    let steps = 8;
    let corners = [(w - radius, radius, -FRAC_PI_2), (w - radius, h - radius, 0.0), (radius, h - radius, FRAC_PI_2), (radius, radius, PI)];
    let mut points = Vec::with_capacity(4 * (steps + 1));
    for (cx, cy, start) in corners {
        for i in 0..=steps {
            let angle = start + FRAC_PI_2 * i as f32 / steps as f32;
            points.push([cx + radius * angle.cos(), cy + radius * angle.sin()]);
        }
    }
    vec![Path { points, closed: true }]
}

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Rect => fallback(w, h),
        ShapePreset::RoundRect => rounded_rect(w, h),
        _ => fallback(w, h),
    }
}
