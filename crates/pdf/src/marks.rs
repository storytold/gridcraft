//! The drawing a page holds, kept as values when the document records it
//! ([`crate::PdfDoc::record_marks`]), so a screen can show the page the PDF prints.

use crate::{Baseline, Font, Point, Rect, Rgb, TextDirection};

/// One drawing operation of a page, in page points with a top-left origin, in drawing order.
/// A mark is kept only when the page's content took the operation, so the marks show what
/// the PDF prints: operations past a limit, or an image past the image budget, are left out
/// of both.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Mark {
    /// Saves the clip ([`crate::Page::save`]).
    Save,
    /// Restores the clip saved by the matching [`Mark::Save`].
    Restore,
    /// Intersects the clip with a rectangle until the next [`Mark::Restore`].
    Clip(Rect),
    /// A filled rectangle.
    Fill { rect: Rect, color: Rgb },
    /// A rectangle's outline.
    Frame { rect: Rect, width: f32, color: Rgb },
    /// An open line through `points`, solid or with a `dash` pattern (`[on, off, …]` in points).
    Line { points: Vec<[f32; 2]>, width: f32, color: Rgb, dash: Vec<f32> },
    /// A closed polygon, filled and/or outlined (colour, width).
    Polygon { points: Vec<[f32; 2]>, fill: Option<Rgb>, stroke: Option<(Rgb, f32)> },
    /// A circle, filled and/or outlined (colour, width).
    Circle { center: Point, radius: f32, fill: Option<Rgb>, stroke: Option<(Rgb, f32)> },
    /// Text on a baseline, in logical order, with the paragraph direction the PDF ordered it by
    /// (`Context` already resolved).
    Text { baseline: Baseline, size: f32, font: Font, color: Rgb, text: String, direction: TextDirection },
    /// An RGBA picture (`size` pixels, row-major, straight alpha) drawn into `rect`. The same
    /// picture drawn again on a page shares its pixels.
    Image { rect: Rect, rgba: std::sync::Arc<[u8]>, size: [u32; 2] },
}
