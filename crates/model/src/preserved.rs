//! File content GridCraft does not model, carried through unchanged so that saving a workbook
//! never silently drops it (XLSX pass-through: custom XML, external links, connections, query
//! tables, form controls, OLE objects, chart sheets, and the original XML of embedded charts).
//!
//! The data is opaque to everything except the file-format crate: the model only holds it, so a
//! sheet's kept content disappears with the sheet. It is not part of the JSON format.

use std::sync::Arc;

use crate::features::Chart;
use crate::sheet::Visibility;
use crate::style::Style;

/// A relationship from an owning part (the package root, the workbook or a sheet, or a kept part)
/// to a kept part or to an external target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreservedRel {
    /// The id in the source file (`rId7`). Ids of an owner GridCraft writes are reassigned on save.
    pub id: String,
    /// The full relationship type URI.
    pub rel_type: String,
    /// The original part name of the target (no leading `/`), or the raw target of an external
    /// relationship. External targets are never opened.
    pub target: String,
    pub external: bool,
}

/// A kept package part.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreservedPart {
    /// Part name in the source file (no leading `/`).
    pub name: String,
    pub content_type: String,
    pub data: Arc<[u8]>,
    /// The part's own relationships, ids unchanged (the part's bytes refer to them).
    pub rels: Vec<PreservedRel>,
    /// Differential formats its XML refers to by `dxfId`, by their id in the source file's styles
    /// part. GridCraft rewrites the styles part, so the ids are renumbered on save (kept
    /// PivotTables).
    pub dxfs: Vec<(u32, Style)>,
    /// Custom number formats its XML refers to by `numFmtId` (code by id in the source file),
    /// renumbered on save like [`Self::dxfs`] (kept PivotTables and pivot caches).
    pub num_fmts: Vec<(u32, String)>,
}

/// A raw XML element of an owning part that refers to kept parts, re-emitted on save with its
/// relationship ids rewritten, or that Excel needs back unchanged (the workbook's `fileVersion`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreservedXml {
    /// Which slot of the owner it belongs in (`externalReferences`, `fileVersion`, `ext`,
    /// `oleObjects`, `controls`).
    pub slot: String,
    /// The element, namespace declarations it needs included.
    pub xml: String,
}

/// Formatted text for an unchanged legacy XLSX note without replies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreservedNoteText {
    pub author: String,
    /// The plain text GridCraft displayed on import.
    pub text: String,
    /// The XLSX string codec's `<text>` element with phonetic children removed.
    pub xml: String,
}

/// A chart sheet (a sheet that holds one chart and no cells) kept as it was in the source file. Its
/// part, drawing, chart, style and colour parts are in [`Preserved::parts`]; the workbook
/// relationship to it is in [`Preserved::rels`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreservedSheet {
    pub name: String,
    pub visibility: Visibility,
    /// The id of the workbook relationship to the chart sheet part, in the source file.
    pub rel_id: String,
    /// How many worksheets come before it: its position among the model's sheets.
    pub before: usize,
    /// Its `sheetId` in the source file.
    pub sheet_id: u32,
}

/// An embedded chart (a chart in a sheet's drawing) kept as it was in the source file, so that
/// what the model doesn't hold (fonts, point colours, axis bounds, line dashes…) survives a save.
/// It is written in place of GridCraft's own chart part only while the model's chart still equals
/// [`Self::chart`], apart from its id and position.
#[derive(Clone, Debug, PartialEq)]
pub struct PreservedChart {
    /// The id of the model chart read from it.
    pub id: u32,
    /// The chart as GridCraft read it from the kept part (id 0, default anchor).
    pub chart: Chart,
    /// Part name of the chart part in the source file (no leading `/`).
    pub part: String,
    /// The chart part and every part its relationships reach (style, colours, user shapes…).
    pub parts: Vec<PreservedPart>,
}

/// Unmodelled content kept for one owner (the workbook, which also holds package-root content,
/// or one sheet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preserved {
    /// Relationships of the package root (`_rels/.rels`) to kept parts (workbook owner only).
    pub package_rels: Vec<PreservedRel>,
    /// Relationships of the owning workbook or sheet part to kept parts.
    pub rels: Vec<PreservedRel>,
    /// Every kept part reachable from `package_rels` and `rels`.
    pub parts: Vec<PreservedPart>,
    /// Owner XML elements that refer to kept parts.
    pub elements: Vec<PreservedXml>,
    /// The sheet's legacy VML drawing when kept elements need its shapes (form controls, OLE
    /// objects). Its own relationships point into `parts`.
    pub vml: Option<PreservedPart>,
    /// Chart sheets, in file order (workbook owner only).
    pub sheets: Vec<PreservedSheet>,
    /// The original parts of the sheet's embedded charts (sheet owner only).
    pub charts: Vec<PreservedChart>,
}

impl Preserved {
    pub fn is_empty(&self) -> bool {
        self.package_rels.is_empty()
            && self.rels.is_empty()
            && self.parts.is_empty()
            && self.elements.is_empty()
            && self.vml.is_none()
            && self.sheets.is_empty()
            && self.charts.is_empty()
    }
    /// Total bytes held.
    pub fn byte_len(&self) -> usize {
        self.parts
            .iter()
            .chain(self.vml.iter())
            .chain(self.charts.iter().flat_map(|c| c.parts.iter()))
            .fold(0usize, |n, p| n.saturating_add(p.data.len()))
    }
}

/// A part the reader could not keep: its package name and why it was dropped.
///
/// GridCraft keeps unmodelled content so that a save never loses it. A part it can't keep — and
/// unlike a part it can rebuild, can't put back either — makes the writer refuse to save the
/// workbook rather than silently lose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPart {
    /// The package part name (`xl/model/item.data`).
    pub name: String,
    /// Why the part could not be kept.
    pub reason: DroppedReason,
}

/// Why the reader could not keep a part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DroppedReason {
    /// Larger than the limit for parts kept on save: the part's size and the limit that refused it.
    TooLarge { size: u64, limit: u64 },
    /// Any other preservation failure — the workbook's keep budget, the part count, a missing
    /// content type, a read error — in the reader's words.
    Unpreservable(String),
}

impl std::fmt::Display for DroppedReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DroppedReason::TooLarge { size, limit } => {
                write!(f, "it is {size} bytes, larger than the {limit} byte limit for parts kept on save")
            }
            DroppedReason::Unpreservable(why) => f.write_str(why),
        }
    }
}
