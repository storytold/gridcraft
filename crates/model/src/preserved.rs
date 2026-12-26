//! File content GridCraft does not model, carried through unchanged so that saving a workbook
//! never silently drops it (XLSX pass-through: custom XML, external links, connections, query
//! tables, form controls, OLE objects, chart sheets, and the original XML of embedded charts).
//!
//! The data is opaque to everything except the file-format crate: the model only holds it, so a
//! sheet's kept content disappears with the sheet. Only workbook chart-sheet graphs are also
//! retained in native JSON; other unmodelled content remains XLSX-only.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub(crate) mod chart_sheets;

use crate::features::Chart;
use crate::sheet::Visibility;
use crate::style::Style;

/// Most opaque bytes retained for one workbook (also the XLSX pass-through limit).
pub const MAX_PRESERVED_BYTES: usize = 256 * 1024 * 1024;
/// Largest individual opaque package part.
pub const MAX_PRESERVED_PART_BYTES: usize = 64 * 1024 * 1024;
/// Most retained package parts.
pub const MAX_PRESERVED_PARTS: usize = 4096;
/// Most relationships of one owner (also the limit for one XLSX relationships part).
pub const MAX_PRESERVED_RELS: usize = 10_000;
/// Longest chain of relationships followed from an owner (also the XLSX pass-through limit).
pub const MAX_PRESERVED_CHAIN: usize = 16;

/// Relationship kinds rewritten by GridCraft or dependent on rewritten content.
pub const REWRITTEN_RELATIONSHIPS: &[&str] = &[
    "officedocument",
    "core-properties",
    "extended-properties",
    "worksheet",
    "chartsheet",
    "dialogsheet",
    "xlmacrosheet",
    "drawing",
    "chart",
    "chartex",
    "chartstyle",
    "chartcolorstyle",
    "chartusershapes",
    "table",
    "pivottable",
    "pivotcachedefinition",
    "pivotcacherecords",
    "comments",
    "vmldrawing",
    "threadedcomment",
    "person",
    "sharedstrings",
    "styles",
    "theme",
    "sheetmetadata",
    "calcchain",
    "vbaproject",
    "rdrichvalue",
    "rdrichvaluestructure",
    "rdrichvaluetypes",
    "rdrichvaluewebimage",
    "rdarray",
    "rdsupportingpropertybag",
    "rdsupportingpropertybagstructure",
    "richvaluerel",
    "slicer",
    "slicercache",
    "timeline",
    "timelinecache",
];

/// Rewritten kinds allowed inside an opaque chart-sheet graph.
pub const CHART_SHEET_RELATIONSHIPS: &[&str] = &["chartsheet", "drawing", "chart", "chartex", "chartstyle", "chartcolorstyle", "chartusershapes"];

/// A relationship from an owning part (the package root, the workbook or a sheet, or a kept part)
/// to a kept part or to an external target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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

/// The XLSX custom table styles and the original formatting they refer to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreservedTableStyles {
    pub default_table: Option<String>,
    pub default_pivot: Option<String>,
    pub styles: Vec<PreservedTableStyle>,
    /// XML for each referenced differential format, with its resolved number format if stated.
    /// A locale-dependent built-in number format without a code has none: its XML is written as is.
    pub dxfs: Vec<(String, Option<crate::NumFmt>)>,
    /// Prefixed namespace declarations inherited from the source style sheet and DXF list.
    pub dxf_namespaces: Vec<(String, String)>,
    pub indexed_colors: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreservedTableStyle {
    pub name: String,
    pub table: Option<bool>,
    pub pivot: Option<bool>,
    pub elements: Vec<PreservedTableStyleElement>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreservedTableStyleElement {
    pub kind: String,
    pub size: Option<u32>,
    /// Index into the kept differential formats, when the element has formatting.
    pub dxf: Option<usize>,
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
    /// The VBA project part's relationships to its signatures (workbook owner only). Kept apart
    /// from `rels` and `parts`, because they are written only beside the project itself.
    pub vba_rels: Vec<PreservedRel>,
    /// Every kept part reachable from `vba_rels`.
    pub vba_parts: Vec<PreservedPart>,
    /// The original parts of the sheet's embedded charts (sheet owner only).
    pub charts: Vec<PreservedChart>,
    /// A native JSON file held chart sheets that could not be read, so none were kept. Set only
    /// by the JSON reader, for the open to report; never written.
    pub chart_sheets_unreadable: bool,
}

impl Preserved {
    pub fn is_empty(&self) -> bool {
        self.package_rels.is_empty()
            && self.rels.is_empty()
            && self.parts.is_empty()
            && self.elements.is_empty()
            && self.vml.is_none()
            && self.sheets.is_empty()
            && self.vba_rels.is_empty()
            && self.vba_parts.is_empty()
            && self.charts.is_empty()
    }
    /// Total bytes held.
    pub fn byte_len(&self) -> usize {
        self.parts
            .iter()
            .chain(self.vml.iter())
            .chain(self.vba_parts.iter())
            .chain(self.charts.iter().flat_map(|c| c.parts.iter()))
            .fold(0usize, |n, p| n.saturating_add(p.data.len()))
    }
}

/// A kept part the reader could not keep: its package name, its unpacked size and why it was
/// dropped.
///
/// GridCraft keeps unmodelled content so that a save never loses it. A part above the per-part
/// limit, or one that no longer fits the keep budget (the kept bytes or the part slots another
/// kept part already used), can't be kept, and unlike a part it can rebuild, it can't be put back
/// either, so the writer refuses to save a workbook holding one of these instead of silently
/// losing the part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPart {
    /// The package part name (`xl/model/item.data`).
    pub name: String,
    /// Its unpacked size in bytes, `None` when the package has no size for it (a missing part).
    pub size: Option<u64>,
    /// Why the keep failed: the limit or the budget it exhausted.
    pub reason: String,
}
