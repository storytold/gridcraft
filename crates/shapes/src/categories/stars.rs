//! Stars, seals, ribbons, scrolls and waves.

use super::fallback;
use crate::{Path, ShapePreset};

pub(super) fn path(_preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    fallback(w, h)
}
