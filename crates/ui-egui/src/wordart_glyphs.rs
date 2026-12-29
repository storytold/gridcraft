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
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};

/// One laid-out character: its baseline origin in painter space and its em size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glyph {
    pub ch: char,
    pub origin: Pos2,
    pub size: f32,
}

/// Glyphs drawn per extrusion: outlines actually extruded, not characters seen. The engine
/// accepts up to 1,000 characters, and spaces or blank glyphs produce no outline, so they must
/// not crowd the visible letters out of this bound; a corrupted galley still cannot grow the
/// mesh without limit.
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

/// The work one paint operation may spend on glyph outlines, shared by every extraction call so
/// chunking cannot multiply the per-call bound.
pub(crate) struct OutlineBudget {
    glyphs: usize,
    points: usize,
    glyph_limit: usize,
    point_limit: usize,
    truncated: bool,
    incomplete: bool,
}

impl Default for OutlineBudget {
    fn default() -> Self {
        Self { glyphs: 0, points: 0, glyph_limit: MAX_GLYPHS, point_limit: MAX_TOTAL_POINTS, truncated: false, incomplete: false }
    }
}

impl OutlineBudget {
    /// Whether a limit stopped extraction while glyphs remained.
    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }
}

/// Extracts the outline of `glyphs` in `family`, or nothing when the family is unknown or has no
/// face with a usable outline. Points are in painter space (origin top-left, y down), already
/// placed at their baseline.
pub(crate) fn outlines(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph]) -> Vec<GlyphShape> {
    outlines_with_budget(defs, family, glyphs, &mut OutlineBudget::default())
}

/// [`outlines`] drawing from a shared [`OutlineBudget`].
pub(crate) fn outlines_with_budget(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph], budget: &mut OutlineBudget) -> Vec<GlyphShape> {
    let Some(chain) = defs.families.get(family) else { return Vec::new() };
    let faces: Vec<(&[u8], u32)> = chain.iter().filter_map(|key| defs.font_data.get(key).map(|data| (data.bytes(), data.index))).collect();
    if faces.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    'glyphs: for (gi, glyph) in glyphs.iter().enumerate() {
        if budget.glyphs >= budget.glyph_limit || budget.points >= budget.point_limit {
            budget.truncated |= gi < glyphs.len();
            break;
        }
        if !glyph.size.is_finite() || glyph.size <= 0.0 || !glyph.origin.x.is_finite() || !glyph.origin.y.is_finite() {
            continue;
        }
        let mut mapped = false;
        let mut produced = false;
        for &(bytes, index) in &faces {
            let Ok(font) = skrifa::FontRef::from_index(bytes, index) else { continue };
            let Some(glyph_id) = font.charmap().map(glyph.ch) else { continue };
            mapped = true;
            if glyph.ch.is_whitespace() {
                break;
            }
            let Some(outline) = font.outline_glyphs().get(glyph_id) else { continue };
            let settings = DrawSettings::unhinted(Size::new(glyph.size), LocationRef::new(&[]));
            let mut pen = ContourPen::new(glyph.origin);
            if outline.draw(settings, &mut pen).is_err() {
                continue;
            }
            let (raw, overflowed) = pen.into_contours();
            if overflowed {
                budget.incomplete = true;
                budget.truncated = true;
                break 'glyphs;
            }
            let contours: Vec<Vec<[f32; 2]>> = raw.into_iter().filter(|c| c.len() >= 3).collect();
            if contours.is_empty() {
                // A space or a face whose glyph is drawn by another table: try the next face.
                continue;
            }
            // Bound the text as a whole; a glyph that does not fit is dropped rather than
            // half-extruded under a neighbour.
            let points: usize = contours.iter().map(Vec::len).sum();
            if budget.points.saturating_add(points) > budget.point_limit {
                budget.truncated = true;
                break 'glyphs;
            }
            budget.points += points;
            if let Some(shape) = GlyphShape::classify(contours) {
                produced = true;
                out.push(shape);
                budget.glyphs += 1;
                // Only outlines extruded count against the limit: spaces never reach the
                // painter, so they cannot crowd out the letters after them.
                if budget.glyphs >= budget.glyph_limit {
                    budget.truncated |= gi + 1 < glyphs.len();
                    break 'glyphs;
                }
            }
            break;
        }
        if !mapped || (!produced && !glyph.ch.is_whitespace()) {
            // A non-whitespace character that maps but yields no outline (bitmap-only face,
            // failed path or a limit) needs the ordinary text fallback rather than vanishing,
            // while later supported glyphs keep their extrusion within the same budget.
            budget.incomplete = true;
        }
    }
    out
}

/// Outlines extracted for a hollow label, plus the glyph indices the bounded extraction omitted
/// so the caller can draw a visible hollow placeholder without filling their interiors.
pub(crate) struct HollowOutlines {
    pub shapes: Vec<GlyphShape>,
    pub omitted: Vec<usize>,
}

/// Extracts a hollow label's outlines with a bounded outline-only fallback for the tail when the
/// primary shared budget is spent. Extracted shapes are retained, never replaced by filled text.
pub(crate) fn outlines_hollow(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph]) -> HollowOutlines {
    let mut out = Vec::new();
    let mut omitted = Vec::new();
    let mut primary = OutlineBudget::default();
    let mut fallback: Option<OutlineBudget> = None;
    for (idx, glyph) in glyphs.iter().enumerate() {
        let slice = std::slice::from_ref(glyph);
        if let Some(fb) = fallback.as_mut() {
            let before = out.len();
            out.extend(outlines_with_budget(defs, family, slice, fb));
            if out.len() == before && !glyph.ch.is_whitespace() {
                omitted.push(idx);
            }
            if fb.truncated() {
                omitted.extend(idx + 1..glyphs.len());
                break;
            }
            continue;
        }
        let before = out.len();
        out.extend(outlines_with_budget(defs, family, slice, &mut primary));
        let produced = out.len() > before;
        if primary.truncated() {
            // Bounded outline-only fallback for the tail: its own fixed cap keeps hostile labels
            // from multiplying work while preserving every glyph of ordinary long labels.
            let mut fb = OutlineBudget { glyph_limit: MAX_GLYPHS * 2, point_limit: MAX_TOTAL_POINTS * 5, ..OutlineBudget::default() };
            if !produced {
                let before_fb = out.len();
                out.extend(outlines_with_budget(defs, family, slice, &mut fb));
                if out.len() == before_fb && !glyph.ch.is_whitespace() {
                    omitted.push(idx);
                }
            }
            if fb.truncated() {
                omitted.extend(idx + 1..glyphs.len());
                break;
            }
            fallback = Some(fb);
        } else if !produced && !glyph.ch.is_whitespace() {
            omitted.push(idx);
        }
    }
    HollowOutlines { shapes: out, omitted }
}

/// Extracts a label's outlines through one shared budget, returning the successfully extracted
/// shapes even when the budget was spent or a glyph had no drawable outline.
#[cfg(test)]
pub(crate) fn outlines_label(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph]) -> (Vec<GlyphShape>, bool) {
    let mut budget = OutlineBudget::default();
    let mut out = Vec::new();
    for chunk in glyphs.chunks(64) {
        out.extend(outlines_with_budget(defs, family, chunk, &mut budget));
        if budget.truncated() || budget.incomplete {
            return (out, false);
        }
    }
    (out, true)
}

/// Extracts outlines for a whole label through one shared budget. Returns `None` when the budget
/// was spent before every glyph was processed, so tests can assert the fallback decision.
#[cfg(test)]
pub(crate) fn outlines_bounded(defs: &FontDefinitions, family: &FontFamily, glyphs: &[Glyph]) -> Option<Vec<GlyphShape>> {
    let (out, complete) = outlines_label(defs, family, glyphs);
    complete.then_some(out)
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

/// One camera projection for every part of a 3-D shape: rotation about the depth axis, then the
/// vertical/horizontal foreshortening and the oblique shear Excel shows (`ry` swings the right
/// side up, matching Excel's lon axis). The glyph outlines, the card outline and the front text
/// all go through this function, so the parts cannot drift apart; rotations that would collapse
/// the letters are clamped.
/// Minimum determinant of the combined camera map, matching the diagonal clamp's non-collapse
/// guarantee.
const MIN_PROJECTION_DET: f64 = 0.01;

/// Clamps the shear terms so the combined camera map stays non-singular: the diagonal clamps alone
/// can be cancelled by opposite shear terms at e.g. `(70.71°, 289.29°, 0°)`.
fn bounded_shear(a: f64, d: f64, b: f64, c: f64) -> (f64, f64) {
    let base = a * d;
    let limit = base - MIN_PROJECTION_DET;
    if limit <= 0.0 {
        return (0.0, 0.0);
    }
    let bc = b * c;
    if bc > limit && bc > 0.0 {
        let t = (limit / bc).max(0.0).sqrt();
        (b * t, c * t)
    } else {
        (b, c)
    }
}

pub(crate) fn project([px, py]: [f64; 2], [cx, cy]: [f64; 2], (rx, ry, rz): (f32, f32, f32)) -> [f64; 2] {
    let (sx, sy) = (f64::from(rx).to_radians().sin(), f64::from(ry).to_radians().sin());
    let (_, cxr) = f64::from(rx).to_radians().sin_cos();
    let (_, cyr) = f64::from(ry).to_radians().sin_cos();
    let (sz, cz) = f64::from(rz).to_radians().sin_cos();
    let (a, d) = (cyr.abs().max(0.1), cxr.abs().max(0.1));
    let (b, c) = bounded_shear(a, d, sy * 0.35, -sx * 0.35);
    let (dx, dy) = (px - cx, py - cy);
    let (dx, dy) = (dx * cz - dy * sz, dx * sz + dy * cz);
    [cx + dx * a + dy * b, cy + dx * c + dy * d]
}

/// Projects every contour around `center` through [`project`]. The shared extruder has no
/// projection of its own, so the outline is projected here before it is extruded.
pub(crate) fn rotate(shapes: &mut [GlyphShape], center: Pos2, rotation: (f32, f32, f32)) {
    let (rx, ry, rz) = rotation;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() || (rx == 0.0 && ry == 0.0 && rz == 0.0) {
        return;
    }
    let center = [f64::from(center.x), f64::from(center.y)];
    for shape in shapes {
        for contour in &mut shape.contours {
            for point in contour {
                *point = project([f64::from(point[0]), f64::from(point[1])], center, rotation).map(|v| v as f32);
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
        if self.full {
            return;
        }
        if self.current.len() >= MAX_CONTOUR_POINTS {
            self.full = true;
            return;
        }
        let point = [self.origin.x + x, self.origin.y - y];
        if !point[0].is_finite() || !point[1].is_finite() || point[0].abs() > MAX_COORD || point[1].abs() > MAX_COORD {
            return;
        }
        if self.current.last().is_some_and(|&last| (last[0] - point[0]).abs() < 1e-3 && (last[1] - point[1]).abs() < 1e-3) {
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
    fn into_contours(mut self) -> (Vec<Vec<[f32; 2]>>, bool) {
        self.finish();
        (self.contours, self.full)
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
        let glyphs: Vec<Glyph> = text.chars().enumerate().map(|(i, ch)| Glyph { ch, origin: Pos2::new(i as f32 * 20.0, 40.0), size: 44.0 }).collect();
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
    fn a_257_glyph_hollow_label_keeps_every_letter_within_bounded_fallback() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let glyphs: Vec<Glyph> =
            (0..257).map(|i| Glyph { ch: 'A', origin: Pos2::new((i % 32) as f32 * 20.0, (i / 32) as f32 * 30.0), size: 24.0 }).collect();
        let shapes = outlines_hollow(&defs, &family, &glyphs);
        assert_eq!(shapes.shapes.len(), 257, "the bounded fallback extracts the tail beyond the primary 256-glyph budget");
        assert!(shapes.omitted.is_empty());
        let long: Vec<Glyph> =
            (0..769).map(|i| Glyph { ch: 'A', origin: Pos2::new((i % 64) as f32 * 20.0, (i / 64) as f32 * 30.0), size: 24.0 }).collect();
        let tail = outlines_hollow(&defs, &family, &long);
        assert_eq!(tail.shapes.len() + tail.omitted.len(), 769, "every glyph is either outlined or reported for the hollow fallback");
        assert!(!tail.omitted.is_empty(), "the bounded omitted-glyph fallback handles the tail");
    }

    #[test]
    fn an_unmapped_glyph_keeps_later_extrusion_but_fails_bounded_fallback() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let glyphs =
            [Glyph { ch: '\u{10FFFF}', origin: Pos2::new(10.0, 40.0), size: 44.0 }, Glyph { ch: 'A', origin: Pos2::new(40.0, 40.0), size: 44.0 }];
        let (shapes, complete) = outlines_label(&defs, &family, &glyphs);
        assert!(!complete, "the unmapped glyph marks the label incomplete");
        assert!(!shapes.is_empty(), "later supported glyphs still extrude");
        assert!(outlines_bounded(&defs, &family, &glyphs).is_none(), "the hollow fallback is used");
    }

    #[test]
    fn a_truncated_glyph_marks_the_pen_incomplete() {
        let mut pen = ContourPen::new(Pos2::new(10.0, 40.0));
        pen.move_to(0.0, 0.0);
        for i in 0..=MAX_CONTOUR_POINTS {
            pen.line_to(i as f32, (i % 7) as f32);
        }
        let (contours, full) = pen.into_contours();
        assert!(full, "the point cap is reported, not just shortened");
        assert!(!contours.is_empty());
    }

    #[test]
    fn an_unmapped_glyph_makes_bounded_outlines_fall_back() {
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let unmapped = [Glyph { ch: '\u{10FFFF}', origin: Pos2::new(10.0, 40.0), size: 44.0 }];
        assert!(outlines_bounded(&defs, &family, &unmapped).is_none(), "an unmapped character needs the ordinary text fallback");
        let space = [Glyph { ch: ' ', origin: Pos2::new(10.0, 40.0), size: 44.0 }];
        assert!(outlines_bounded(&defs, &family, &space).is_some(), "a mapped space keeps its empty outline");
    }

    #[test]
    fn classification_marks_a_counter_as_a_hole() {
        let outer = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let inner = vec![[20.0, 20.0], [80.0, 20.0], [80.0, 80.0], [20.0, 80.0]];
        let shape = GlyphShape::classify(vec![outer, inner]).unwrap();
        assert_eq!(shape.hole, [false, true]);
    }

    #[test]
    fn pathological_camera_angles_keep_a_minimum_area() {
        let rot = (70.709_95, 289.290_04, 0.0);
        let p0 = project([0.0, 0.0], [0.0, 0.0], rot);
        let p1 = project([1.0, 0.0], [0.0, 0.0], rot);
        let p2 = project([0.0, 1.0], [0.0, 0.0], rot);
        let area = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p2[0] - p0[0]) * (p1[1] - p0[1]);
        assert!(area.abs() >= 0.009, "the combined projection must not collapse: area={area}");
        let control = (12.0, 340.0, 0.0);
        let c1 = project([1.0, 0.0], [0.0, 0.0], control);
        let c2 = project([0.0, 1.0], [0.0, 0.0], control);
        let carea = c1[0] * c2[1] - c2[0] * c1[1];
        assert!(carea.abs() >= 0.009, "control area stays non-collapsed: {carea}");
    }

    #[test]
    fn rotation_is_the_shared_camera_projection() {
        // The card outline, the glyph outlines and the front text all project through `project`
        // (#5184 review: "camera rotation rotates the extrusion outline but not the front
        // letters"), so rotate() must move every point exactly where that projection sends it —
        // and actually move it: an identity would pass the old finite/non-collapsed assertions.
        let mut shapes = vec![GlyphShape { contours: vec![vec![[100.0, 0.0], [100.0, 10.0], [90.0, 10.0]]], hole: vec![false] }];
        let original = shapes[0].contours[0].clone();
        rotate(&mut shapes, Pos2::ZERO, (12.0, 340.0, 0.0));
        let pts = &shapes[0].contours[0];
        assert!(pts.iter().flatten().all(|v| v.is_finite()));
        for (was, now) in original.iter().zip(pts) {
            let want = project([f64::from(was[0]), f64::from(was[1])], [0.0, 0.0], (12.0, 340.0, 0.0));
            assert!((f64::from(now[0]) - want[0]).abs() < 1e-3 && (f64::from(now[1]) - want[1]).abs() < 1e-3, "{now:?} vs {want:?}");
        }
        // Golden values of the projection: rz rotation, then |cos| foreshortening, then the
        // 0.35 oblique shear (rx = 12° drops a point 100 right of centre by 7.28 pt).
        let [x, y] = project([100.0, 0.0], [0.0, 0.0], (12.0, 340.0, 0.0));
        assert!((x - 93.969).abs() < 1e-3, "{x}");
        assert!((y + 7.2769).abs() < 1e-3, "{y}");
        let width = pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
        let height = pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(width > 0.5 && height > 0.5, "not collapsed: {width}x{height}");
    }

    #[test]
    fn spaces_do_not_crowd_out_the_visible_letters() {
        // The bound counts extruded outlines: a run of spaces longer than MAX_GLYPHS still lets
        // the letter after them through (#5184 review: "Do not count spaces against a
        // smaller-than-supported glyph limit").
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let mut glyphs: Vec<Glyph> = (0..MAX_GLYPHS + 8).map(|i| Glyph { ch: ' ', origin: Pos2::new(i as f32 * 5.0, 40.0), size: 20.0 }).collect();
        glyphs.push(Glyph { ch: 'o', origin: Pos2::new(10.0, 60.0), size: 44.0 });
        let shapes = outlines(&defs, &family, &glyphs);
        assert_eq!(shapes.len(), 1, "the visible letter after the spaces still gets extruded");
    }

    #[test]
    fn a_whole_label_shares_one_outline_budget() {
        // Chunking must not reset the glyph and point bounds for every chunk: a hostile imported
        // label with thousands of letters cannot drive unbounded extraction and retained geometry.
        let defs = defs();
        let family = FontFamily::Name(theme::CELL.into());
        let glyphs: Vec<Glyph> =
            (0..2_000).map(|i| Glyph { ch: 'o', origin: Pos2::new((i % 100) as f32 * 12.0, (i / 100) as f32 * 20.0), size: 30.0 }).collect();
        assert!(outlines_bounded(&defs, &family, &glyphs).is_none(), "the whole label exceeds the shared budget");
        let few: Vec<Glyph> = "Word".chars().enumerate().map(|(i, ch)| Glyph { ch, origin: Pos2::new(i as f32 * 20.0, 40.0), size: 44.0 }).collect();
        let shapes = outlines_bounded(&defs, &family, &few).expect("a short label fits the budget");
        assert!(!shapes.is_empty());
    }
}
