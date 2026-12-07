//! Text fills shared by every painter: linear gradient geometry over a text box, and glyph
//! outlines for the rasteriser.
//!
//! The gradient is laid out over the run's own box (its measured width by its line height), then
//! rotated with the text. Screen, PDF and SVG painters turn [`LinearTextGradient::start`] and
//! [`LinearTextGradient::end`] into their native shading; the rasteriser samples
//! [`LinearTextGradient::at`] per pixel through the glyph mask.

use gridcraft_model::{ChartGradient, ChartGradientPath, ChartGradientStop};
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use std::sync::LazyLock;

use crate::render::{color_at, stop_rgba};
use crate::{HAlign, Rgba, VAlign};

/// A linear gradient laid over a text box whose origin is the run's top-left and whose extent is
/// `w` × `h` chart units (y down).
#[derive(Clone, Debug, PartialEq)]
pub struct LinearTextGradient {
    start: [f32; 2],
    end: [f32; 2],
    stops: Vec<ChartGradientStop>,
}

impl LinearTextGradient {
    /// Whether `gradient` has a linear rendering (two or more stops and no radial path).
    pub fn renderable(gradient: &ChartGradient) -> bool {
        gradient
            .sanitized()
            .is_some_and(|gradient| !matches!(gradient.path, Some(ChartGradientPath::Circle | ChartGradientPath::Rect | ChartGradientPath::Shape)))
    }

    /// Lays `gradient` over a `w` × `h` box. `None` when the gradient cannot render or the box has
    /// no extent.
    pub fn new(gradient: &ChartGradient, w: f32, h: f32) -> Option<Self> {
        if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
            return None;
        }
        let gradient = gradient.sanitized()?;
        if matches!(gradient.path, Some(ChartGradientPath::Circle | ChartGradientPath::Rect | ChartGradientPath::Shape)) {
            return None;
        }
        // Angles follow DrawingML and the chart's y-down coordinates: 0° runs left→right,
        // 90° top→bottom.
        let angle = gradient.angle.unwrap_or(0.0).to_radians();
        let dir = [angle.cos(), angle.sin()];
        let centre = [w / 2.0, h / 2.0];
        // Half the box's projection on the direction: the gradient spans the box's extent along it.
        let half = 0.5 * (dir[0].abs() * w + dir[1].abs() * h);
        if !(half.is_finite() && half > 1e-4) {
            return None;
        }
        Some(Self {
            start: [centre[0] - dir[0] * half, centre[1] - dir[1] * half],
            end: [centre[0] + dir[0] * half, centre[1] + dir[1] * half],
            stops: gradient.stops,
        })
    }

    /// The gradient line's start, in text-box coordinates.
    pub fn start(&self) -> [f32; 2] {
        self.start
    }

    /// The gradient line's end, in text-box coordinates.
    pub fn end(&self) -> [f32; 2] {
        self.end
    }

    /// The sanitized stops, in model order.
    pub fn stops(&self) -> &[ChartGradientStop] {
        &self.stops
    }

    /// How far `p` (text-box coordinates) is along the gradient, clamped to `0..=1`.
    pub fn t(&self, p: [f32; 2]) -> f32 {
        let (dx, dy) = (self.end[0] - self.start[0], self.end[1] - self.start[1]);
        let len = dx * dx + dy * dy;
        if !(len.is_finite() && len > 1e-8) {
            return 0.0;
        }
        (((p[0] - self.start[0]) * dx + (p[1] - self.start[1]) * dy) / len).clamp(0.0, 1.0)
    }

    /// The gradient colour at `p` (text-box coordinates).
    pub fn at(&self, p: [f32; 2]) -> Rgba {
        color_at(&self.stops, self.t(p))
    }

    /// A stop's colour with its percent alpha folded in, as written to SVG/PDF.
    pub fn stop_color(stop: &ChartGradientStop) -> Rgba {
        stop_rgba(stop)
    }
}

/// Height from the glyph tops to the baseline, as a fraction of the size: the box a text gradient
/// spans, so capitals run from the first stop at their top to the last at the baseline (as Excel's
/// text fill does) instead of leaving the lower part of the line box unused.
pub const ASCENT: f32 = 0.78;

/// The box a single-line run's glyph fill covers, relative to its anchor: the measured width by
/// [`ASCENT`], from the glyph tops down to the baseline, shifted by the alignment. Painters lay the
/// gradient over `0..w × 0..h` of this box.
pub fn glyph_fill_box(x: f32, y: f32, w: f32, size: f32, align: HAlign, valign: VAlign) -> [f32; 4] {
    let x0 = x - match align {
        HAlign::Left => 0.0,
        HAlign::Center => w / 2.0,
        HAlign::Right => w,
    };
    let height = (size * ASCENT).max(0.0);
    let baseline = y + baseline_offset(size, valign);
    [x0, baseline - height, w.max(0.0), height]
}
/// Longest run the rasteriser outlines; chart labels are far shorter, so this only bounds a
/// direct caller handing it a hostile string.
const MAX_RUN_CHARS: usize = 4096;
/// Most outline points one run may flatten to before the rest is dropped.
const MAX_RUN_POINTS: usize = 1 << 20;
/// Baseline offset below the anchor for each vertical alignment, in ems (matches SVG/PDF).
pub fn baseline_offset(size: f32, valign: VAlign) -> f32 {
    match valign {
        VAlign::Top => size * 0.78,
        VAlign::Middle => size * 0.35,
        VAlign::Bottom => -size * 0.21,
    }
}

// ------------------------------------------------------------------ glyph outlines

/// One point-run of a glyph: an open contour, flattened to line segments.
pub(crate) type Contour = Vec<[f32; 2]>;

struct Pen {
    contours: Vec<Contour>,
    current: Contour,
    last: [f32; 2],
}

impl Pen {
    fn new() -> Self {
        Self { contours: Vec::new(), current: Vec::new(), last: [0.0, 0.0] }
    }

    fn finish(mut self) -> Vec<Contour> {
        self.flush();
        self.contours
    }

    fn flush(&mut self) {
        if self.current.len() >= 2 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    /// A quadratic Bézier, flattening it finely enough for the largest chart text.
    fn quad(&mut self, a: [f32; 2], c: [f32; 2], b: [f32; 2]) {
        let steps = flatten_steps(a, c, b);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            self.push([u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0], u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1]]);
        }
    }

    /// A cubic Bézier.
    fn curve(&mut self, a: [f32; 2], c1: [f32; 2], c2: [f32; 2], b: [f32; 2]) {
        let steps = flatten_steps(a, c1, b).max(flatten_steps(a, c2, b));
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            self.push([
                u * u * u * a[0] + 3.0 * u * u * t * c1[0] + 3.0 * u * t * t * c2[0] + t * t * t * b[0],
                u * u * u * a[1] + 3.0 * u * u * t * c1[1] + 3.0 * u * t * t * c2[1] + t * t * t * b[1],
            ]);
        }
    }

    fn push(&mut self, p: [f32; 2]) {
        if p[0].is_finite() && p[1].is_finite() {
            self.last = p;
            self.current.push(p);
        }
    }
}

/// Segment count for a Bézier from its control-polygon length, at about one segment per 0.35px.
fn flatten_steps(a: [f32; 2], c: [f32; 2], b: [f32; 2]) -> usize {
    let len = dist(a, c) + dist(c, b);
    if !len.is_finite() {
        return 1;
    }
    (len / 0.35).ceil().clamp(2.0, 48.0) as usize
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dx * dx + dy * dy).sqrt()
}

/// The `OutlinePen` adapter that streams skrifa's design-unit commands into a [`Pen`].
struct OutlineSink<'a>(&'a mut Pen);

impl OutlinePen for OutlineSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.flush();
        self.0.push([x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push([x, y]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let a = self.0.last;
        self.0.quad(a, [x1, y1], [x, y]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let a = self.0.last;
        self.0.curve(a, [x1, y1], [x2, y2], [x, y]);
    }
    fn close(&mut self) {
        self.0.flush();
    }
}

/// The embedded face the toolkit-free rasteriser draws text with. The UI, PDF and SVG use the
/// app's own font stack, so this only affects raster (PNG) export; metrics differ slightly from
/// the screen's system font, and the face is regular weight, so bold text is emboldened by
/// stroking.
pub(crate) fn raster_face() -> Option<&'static FontRef<'static>> {
    static FACE: LazyLock<Option<FontRef<'static>>> = LazyLock::new(|| FontRef::new(epaint_default_fonts::UBUNTU_LIGHT).ok());
    FACE.as_ref()
}

/// The run's advance width in chart units, and each glyph's contours relative to the run's origin
/// (baseline at `y = 0`, y down; glyphs sit above it at negative y).
pub(crate) fn raster_run(text: &str, size: f32, bold: bool) -> Option<(f32, Vec<Contour>)> {
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    let font = raster_face()?;
    let location = font.axes().location(std::iter::empty::<(skrifa::Tag, f32)>());
    let metrics = font.metrics(Size::new(size), &location);
    if metrics.units_per_em == 0 {
        return None;
    }
    let glyph_metrics = font.glyph_metrics(Size::new(size), &location);
    let pen_width = if bold { (size * 0.035).max(0.2) } else { 0.0 };
    let mut x = 0.0f32;
    let mut contours: Vec<Contour> = Vec::new();
    let mut points = 0usize;
    for ch in text.chars().take(MAX_RUN_CHARS) {
        if points >= MAX_RUN_POINTS {
            break;
        }
        if ch == '\n' || ch == '\r' || ch == '\t' || ch.is_control() {
            continue;
        }
        let Some(gid) = font.charmap().map(ch) else { continue };
        if let Some(glyph) = font.outline_glyphs().get(gid) {
            let mut pen = Pen::new();
            if glyph.draw(DrawSettings::unhinted(Size::new(size), &location), &mut OutlineSink(&mut pen)).is_ok() {
                for contour in pen.finish() {
                    // y-up design space → y-down chart space, moved to the run origin.
                    let mut moved: Contour = contour.into_iter().map(|[gx, gy]| [x + gx, -gy]).collect();
                    if pen_width > 0.0 {
                        embolden(&mut moved, pen_width);
                    }
                    points = points.saturating_add(moved.len());
                    contours.push(moved);
                }
            }
        }
        x += glyph_metrics.advance_width(gid).unwrap_or(0.0).max(0.0);
    }
    Some((x, contours))
}

/// Thickens a glyph contour by `width` around its centre, so the regular embedded face can stand
/// in for a bold request.
fn embolden(contour: &mut Contour, width: f32) {
    if contour.len() < 3 {
        return;
    }
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    for p in contour.iter() {
        cx += p[0];
        cy += p[1];
    }
    let n = contour.len() as f32;
    let (cx, cy) = (cx / n, cy / n);
    for p in contour.iter_mut() {
        let (dx, dy) = (p[0] - cx, p[1] - cy);
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-6 {
            p[0] += dx / len * width * 0.5;
            p[1] += dy / len * width * 0.5;
        }
    }
}

/// Rotates `p` about `anchor` by `angle` radians (clockwise in the chart's y-down coordinates).
pub fn rotate_about(p: [f32; 2], anchor: [f32; 2], angle: f32) -> [f32; 2] {
    if !angle.is_finite() || angle == 0.0 {
        return p;
    }
    let (s, c) = angle.sin_cos();
    let (dx, dy) = (p[0] - anchor[0], p[1] - anchor[1]);
    [anchor[0] + dx * c - dy * s, anchor[1] + dx * s + dy * c]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(angle: f32) -> ChartGradient {
        let mut gradient = ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        gradient.angle = Some(angle);
        gradient
    }

    #[test]
    fn gradient_spans_the_text_box_along_its_angle() {
        let g = LinearTextGradient::new(&gradient(0.0), 100.0, 20.0).expect("a gradient");
        assert_eq!(g.start(), [0.0, 10.0]);
        assert_eq!(g.end(), [100.0, 10.0]);
        assert_eq!(g.at([0.0, 10.0]), [255, 0, 0, 255]);
        assert_eq!(g.at([100.0, 10.0]), [0, 0, 255, 255]);
        let middle = g.at([50.0, 10.0]);
        assert!((middle[0] as i32 - 128).abs() <= 1 && (middle[2] as i32 - 128).abs() <= 1, "{middle:?}");
        // Off the ends clamps to the end stops.
        assert_eq!(g.at([-10.0, 10.0]), [255, 0, 0, 255]);
        assert_eq!(g.at([110.0, 10.0]), [0, 0, 255, 255]);
    }

    #[test]
    fn a_vertical_gradient_runs_top_to_bottom() {
        let g = LinearTextGradient::new(&gradient(90.0), 100.0, 40.0).expect("a gradient");
        assert!((g.start()[0] - 50.0).abs() < 0.01 && (g.start()[1]).abs() < 0.01, "{:?}", g.start());
        assert!((g.end()[0] - 50.0).abs() < 0.01 && (g.end()[1] - 40.0).abs() < 0.01, "{:?}", g.end());
        assert_eq!(g.at([50.0, 0.0]), [255, 0, 0, 255]);
        assert_eq!(g.at([50.0, 40.0]), [0, 0, 255, 255]);
    }

    #[test]
    fn radial_gradients_keep_the_solid_fallback() {
        let mut g = gradient(0.0);
        g.angle = None;
        g.path = Some(ChartGradientPath::Circle);
        assert!(!LinearTextGradient::renderable(&g));
        assert!(LinearTextGradient::new(&g, 100.0, 20.0).is_none());
        assert_eq!(
            crate::TextFill::from_format(&gridcraft_model::ChartTextFormat { gradient: Some(g), ..Default::default() }),
            crate::TextFill::Solid
        );
    }

    #[test]
    fn raster_run_knows_the_advance_and_glyph_contours() {
        let (width, contours) = raster_run("A", 20.0, false).expect("the embedded face");
        assert!(width > 5.0 && width < 20.0, "{width}");
        assert!(!contours.is_empty(), "A has an outline");
        assert!(contours.iter().any(|c| c.iter().any(|p| p[1] < 0.0)), "glyphs sit above the baseline");
        let (space, none) = raster_run(" ", 20.0, false).expect("the embedded face");
        assert!(space > 0.0 && none.is_empty());
    }
}
