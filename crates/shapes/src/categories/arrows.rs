//! Block arrows.

use super::{fallback, polygon};
use crate::{Path, ShapePreset};

pub(super) fn path(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    match preset {
        ShapePreset::RightArrow => {
            let head = 0.5 * w.min(h);
            let shaft_top = h * 0.25;
            let shaft_bottom = h * 0.75;
            polygon(vec![
                [0.0, shaft_top],
                [w - head, shaft_top],
                [w - head, 0.0],
                [w, h / 2.0],
                [w - head, h],
                [w - head, shaft_bottom],
                [0.0, shaft_bottom],
            ])
        }
        _ => fallback(w, h),
    }
}
