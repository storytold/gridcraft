//! Basic shapes.

use std::f32::consts::TAU;

use super::{fallback, polygon};
use crate::{Path, ShapePreset};

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Ellipse => {
            let (cx, cy) = (w / 2.0, h / 2.0);
            let points = (0..32)
                .map(|i| {
                    let angle = TAU * i as f32 / 32.0;
                    [cx + cx * angle.cos(), cy + cy * angle.sin()]
                })
                .collect();
            polygon(points)
        }
        ShapePreset::Triangle => polygon(vec![[w / 2.0, 0.0], [w, h], [0.0, h]]),
        _ => fallback(w, h),
    }
}
