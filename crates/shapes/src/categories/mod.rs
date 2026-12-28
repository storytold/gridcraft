//! Geometry dispatch: one module per gallery category.
//!
//! Each category module implements `path(preset, width, height)`. Presets whose real path has not
//! landed yet fall back to the bounding rectangle, so the contract is usable before every category
//! is complete.

use crate::{Category, Path, ShapePreset};

mod arrows;
mod basic;
mod callouts;
mod equation;
mod flowchart;
mod lines;
mod rectangles;
mod stars;

/// The phase-0 fallback: a closed rectangle covering the whole box.
fn fallback(w: f32, h: f32) -> Vec<Path> {
    vec![Path { points: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], closed: true, hole: false, shade: 1.0, stroke: true }]
}

/// A closed polygon from local coordinates.
fn polygon(points: Vec<[f32; 2]>) -> Vec<Path> {
    vec![Path { points, closed: true, hole: false, shade: 1.0, stroke: true }]
}

pub(crate) fn geometry(preset: ShapePreset, w: f32, h: f32) -> Vec<Path> {
    // A preset needs a finite, non-negative box. Negative or non-finite dimensions are not
    // drawable geometry — the presets' clamping (`clamp(0.0, w)`) would panic on a negative size —
    // so they paint nothing instead. Only lines are drawable with a zero side (a vertical or
    // horizontal rule); every other category still needs a positive box.
    if !(w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0) {
        return Vec::new();
    }
    if (w == 0.0 || h == 0.0) && !matches!(preset.category(), Category::Lines) {
        return Vec::new();
    }
    match preset.category() {
        Category::Lines => lines::path(preset, w, h),
        Category::BasicShapes => basic::path(preset, w, h),
        Category::BlockArrows => arrows::path(preset, w, h),
        Category::Rectangles => rectangles::path(preset, w, h),
        Category::EquationShapes => equation::path(preset, w, h),
        Category::Flowchart => flowchart::path(preset, w, h),
        Category::StarsAndBanners => stars::path(preset, w, h),
        Category::Callouts => callouts::path(preset, w, h),
        // Recent is a dynamic UI list; no preset is assigned to it.
        Category::Recent => fallback(w, h),
    }
}
