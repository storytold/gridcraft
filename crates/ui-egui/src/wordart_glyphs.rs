//! Real glyph outlines for WordArt's 3-D extrusion (`a:sp3d`/`a:scene3d`).
//!
//! The text engine lays text out as a galley; this module turns the same glyphs into closed
//! contours from the active workspace font stack, so the shared `chart3d::render::extrude_outline`
//! extrudes the letters rather than their text block. Contours carry the parity a letter's holes
//! need (the counter of an `o` is cut out of the front face and gets an inner side wall).
//!
//! Outlines come from an untrusted place: every face in the family's fallback chain, and any font
//! a user installed. Extraction is bounded by [`MAX_GLYPHS`], [`MAX_CONTOURS_PER_GLYPH`] and
//! [`MAX_CONTOUR_POINTS`]: a hostile or broken face can only cost a bounded amount of work and
//! memory, and non-finite or absurd coordinates never reach the painter.

use egui::{FontDefinitions, FontFamily, Pos2};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::MetadataProvider;

/// One laid-out character: its baseline origin in painter space and its em size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glyph {
    pub ch: char,
    pub origin: Pos2,
    pub size: f32,
}

/// Glyphs drawn per extrusion. WordArt is capped at 255 characters; a longer string is clipped
/// by the engine, and this bound keeps a corrupted galley from growing the mesh without limit.
const MAX_GLYPHS: usize = 256;
/// Contours kept per glyph (a face's outline table can declare an arbitrary number).
const MAX_CONTOURS_PER_GLYPH: usize = 64;
/// Points kept per contour; a curve is flattened to a fixed, small number of segments.
const MAX_CONTOUR_POINTS: usize = 512;
/// Points kept across the whole text, so one frame's extrusion stays a few thousand vertices.
const MAX_TOTAL_POINTS: usize = 6000;
/// Segments per quadratic and cubic curve: enough for a large WordArt size, cheap at body text.
const QUAD_STEPS: usize = 6;
const CUBIC_STEPS: usize = 9;
/// Coordinates beyond this are a broken outline, not a letter.
const MAX_COORD: f32 = 100_000.0;

/// One glyph's outline: closed contours, and which of them are holes (cut out of the letter).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GlyphShape {
    pub contours: Vec<Vec<[f32; 2]>>,
    /// `true` for a contour cut out of the letter (an odd containment depth).
    pub hole: Vec<bool>,
}

/// Extracts the outline of `glyphs` in `family`, or nothing when the family is unknown or has no
/// face with a usable outline. Points are in painter space (origin top-left, y down), already
/// placed at their baseline.
pub(crate) fn outlines(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph]) -> Vec<GlyphShape> {
    let Some(chain) = defs.families.get(family) else { return Vec::new() };
    let faces: Vec<(&[u8], u32)> =
        chain.iter().filter_map(|key| defs.font_data.get(key).map(|data| (data.bytes(), data.index))).collect();
    if faces.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    'glyphs: for glyph in glyphs.iter().take(MAX_GLYPHS) {
        if !glyph.size.is_finite() || glyph.size <= 0.0 || !glyph.origin.x.is_finite() || !glyph.origin.y.is_finite() {
            continue;
        }
        for &(bytes, index) in &faces {
            let Ok(font) = skrifa::FontRef::from_index(bytes, index) else { continue };
            let Some(glyph_id) = font.charmap().map(glyph.ch) else { continue };
            let Some(outline) = font.outline_glyphs().get(glyph_id) else { continue };
            let settings = DrawSettings::unhinted(Size::new(glyph.size), LocationRef::new(&[]));
            let mut pen = ContourPen::new(glyph.origin);
            if outline.draw(settings, &mut pen).is_err() {
                continue;
            }
            let contours: Vec<Vec<[f32; 2]>> = pen.into_contours().into_iter().filter(|c| c.len() >= 3).collect();
            if contours.is_empty() {
                // A space or a face whose glyph is drawn by another table: try the next face.
                continue;
            }
            // Bound the text as a whole; a glyph that does not fit is dropped rather than
            // half-extruded under a neighbour.
            let points: usize = contours.iter().map(Vec::len).sum();
            if total.saturating_add(points) > MAX_TOTAL_POINTS {
                break 'glyphs;
            }
            total += points;
            if let Some(shape) = GlyphShape::classify(contours) {
                out.push(shape);
            }
            break;
        }
    }
    out
}

impl GlyphShape {
    /// Splits contours into outlines and holes by even-odd containment.
    fn classify(contours: Vec<Vec<[f32; 2]>>) -> Option<Self> {
        if contours.is_empty() {
            return None;
        }
        let n = contours.len();
        let mut depth = vec![0usize; n];
        for i in 0..n {
            let Some(point) = contours[i].first().copied() else { continue };
            depth[i] = (0..n).filter(|&j| j != i && contains(&contours[j], point)).count();
        }
        let hole = depth.iter().map(|d| d % 2 == 1).collect();
        Some(Self { contours, hole })
    }
}

/// Whether `point` is inside the closed polygon `contour` (even-odd ray casting).
pub(crate) fn contains(contour: &[[f32; 2]], point: [f32; 2]) -> bool {
    let mut inside = false;
    let (px, py) = (f64::from(point[0]), f64::from(point[1]));
    let mut j = contour.len().wrapping_sub(1);
    for i in 0..contour.len() {
        let (xi, yi) = (f64::from(contour[i][0]), f64::from(contour[i][1]));
        let (xj, yj) = (f64::from(contour[j][0]), f64::from(contour[j][1]));
        if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Rotates every contour around `center` by the camera rotation in degrees, foreshortening the
/// axes the camera turns away from. The shared extruder has no projection of its own, so the
/// outline is projected here before it is extruded. Rotations that would collapse the letters are
/// clamped.
pub(crate) fn rotate(shapes: &mut [GlyphShape], center: Pos2, rotation: (f32, f32, f32)) {
    let (rx, ry, rz) = rotation;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() || (rx == 0.0 && ry == 0.0 && rz == 0.0) {
        return;
    }
    let (_, cx) = rx.to_radians().sin_cos();
    let (_, cy) = ry.to_radians().sin_cos();
    let (sz, cz) = rz.to_radians().sin_cos();
    let (cy, cx) = (cy.abs().max(0.1), cx.abs().max(0.1));
    for shape in shapes {
        for contour in &mut shape.contours {
            for point in contour {
                let x = point[0] - center.x;
                let y = point[1] - center.y;
                // Turn about the depth axis, then foreshorten by the vertical and horizontal
                // camera angles.
                let (x, y) = (x * cz - y * sz, x * sz + y * cz);
                point[0] = center.x + x * cy;
                point[1] = center.y + y * cx;
            }
        }
    }
}

/// Collects a glyph's outline into closed contours in painter space (y down).
struct ContourPen {
    origin: Pos2,
    contours: Vec<Vec<[f32; 2]>>,
    current: Vec<[f32; 2]>,
    full: bool,
    last: [f32; 2],
}

impl ContourPen {
    fn new(origin: Pos2) -> Self {
        Self { origin, contours: Vec::new(), current: Vec::new(), full: false, last: [0.0; 2] }
    }

    fn push(&mut self, x: f32, y: f32) {
        if self.full || self.current.len() >= MAX_CONTOUR_POINTS {
            return;
        }
        let point = [self.origin.x + x, self.origin.y - y];
        if !point[0].is_finite() || !point[1].is_finite() || point[0].abs() > MAX_COORD || point[1].abs() > MAX_COORD {
            return;
        }
        if self.current.last().is_some_and(|&last| {
            (last[0] - point[0]).abs() < 1e-3 && (last[1] - point[1]).abs() < 1e-3
        }) {
            return;
        }
        self.current.push(point);
    }

    fn finish(&mut self) {
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    /// The collected contours, closing a trailing open contour (fonts do not always call
    /// `close` before the pen stops).
    fn into_contours(mut self) -> Vec<Vec<[f32; 2]>> {
        self.finish();
        self.contours
    }
}

impl OutlinePen for ContourPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        if self.contours.len() >= MAX_CONTOURS_PER_GLYPH {
            self.full = true;
            return;
        }
        self.last = [x, y];
        self.push(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push(x, y);
        self.last = [x, y];
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let [x0, y0] = self.last;
        for step in 1..=QUAD_STEPS {
            let t = step as f32 / QUAD_STEPS as f32;
            let u = 1.0 - t;
            self.push(u * u * x0 + 2.0 * u * t * cx + t * t * x, u * u * y0 + 2.0 * u * t * cy + t * t * y);
        }
        self.last = [x, y];
    }

    fn curve_to(&mut self, cx1: f32, cy1: f32, cx2: f32, cy2: f32, x: f32, y: f32) {
        let [x0, y0] = self.last;
        for step in 1..=CUBIC_STEPS {
            let t = step as f32 / CUBIC_STEPS as f32;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.push(a * x0 + b * cx1 + c * cx2 + d * x, a * y0 + b * cy1 + c * cy2 + d * y);
        }
        self.last = [x, y];
    }

    fn close(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    fn defs() -> FontDefinitions {
        theme::pinned_font_definitions()
    }

    /// `o` has a counter: the outline must keep it as a hole tied to the outer contour.
    #[test]
    fn letters_keep_their_counters_as_holes() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL_BOLD.into());
        let shapes = outlines(&defs, &family, &[Glyph { ch: 'o', origin: Pos2::new(10.0, 40.0), size: 44.0 }]);
        assert_eq!(shapes.len(), 1, "every face in the chain has a glyph for o");
        let o = &shapes[0];
        assert!(o.contours.len() >= 2, "o has an outer contour and a counter: {:?}", o.contours.len());
        assert!(o.hole.iter().any(|&h| h), "the counter is a hole");
    }

    #[test]
    fn outlines_are_finite_and_bounded() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let text = "GridCraft 3D";
        let glyphs: Vec<Glyph> = text
            .chars()
            .enumerate()
            .map(|(i, ch)| Glyph { ch, origin: Pos2::new(i as f32 * 20.0, 40.0), size: 44.0 })
            .collect();
        let shapes = outlines(&defs, &family, &glyphs);
        assert!(!shapes.is_empty());
        let points: usize = shapes.iter().flat_map(|s| &s.contours).map(Vec::len).sum();
        assert!(points > 0 && points <= MAX_TOTAL_POINTS, "bounded: {points}");
        assert!(shapes.iter().flat_map(|s| &s.contours).flatten().all(|p| p[0].is_finite() && p[1].is_finite()));
    }

    #[test]
    fn a_hostile_size_or_origin_is_ignored() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        for glyph in [
            Glyph { ch: 'A', origin: Pos2::new(f32::NAN, 0.0), size: 20.0 },
            Glyph { ch: 'A', origin: Pos2::new(0.0, 0.0), size: f32::INFINITY },
            Glyph { ch: 'A', origin: Pos2::new(0.0, 0.0), size: -3.0 },
        ] {
            assert!(outlines(&defs, &family, &[glyph]).is_empty(), "{glyph:?}");
        }
        assert!(outlines(&defs, &FontFamily::Name("not-a-family".into()), &[Glyph { ch: 'A', origin: Pos2::ZERO, size: 20.0 }]).is_empty());
    }

    #[test]
    fn classification_marks_a_counter_as_a_hole() {
        let outer = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let inner = vec![[20.0, 20.0], [80.0, 20.0], [80.0, 80.0], [20.0, 80.0]];
        let shape = GlyphShape::classify(vec![outer, inner]).unwrap();
        assert_eq!(shape.hole, [false, true]);
    }

    #[test]
    fn rotation_moves_without_collapsing_the_letters() {
        let mut shapes = vec![GlyphShape {
            contours: vec![vec![[10.0, 0.0], [20.0, 0.0], [20.0, 10.0], [10.0, 10.0]]],
            hole: vec![false],
        }];
        rotate(&mut shapes, Pos2::new(15.0, 5.0), (30.0, 40.0, 90.0));
        let pts = &shapes[0].contours[0];
        assert!(pts.iter().flatten().all(|v| v.is_finite()));
        let width = pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
        let height = pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(width > 0.5 && height > 0.5, "not collapsed: {width}x{height}");
    }
}
