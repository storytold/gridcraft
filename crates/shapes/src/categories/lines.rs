//! Lines: plain lines, connectors and the arc.

use super::fallback;
use crate::{Path, ShapePreset};

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::Line => vec![Path { points: vec![[0.0, 0.0], [w, h]], closed: false }],
        _ => fallback(w, h),
    }
}
