//! Data-model PivotTables: the pivot cache definition and PivotTable definition Excel needs to
//! open a workbook whose PivotTable is backed by the workbook data model (an OLAP cache), rather
//! than by a worksheet range.
//!
//! [`ModelPivotSpec`] is GridCraft's neutral description of such a pivot (tables, columns,
//! relationships, measures, row/column fields, filters, values, layout and totals). It deliberately
//! names columns and measures (`Sales[Region]`) instead of holding a data-model evaluator: the
//! engine converts its own pivot type to this spec, renders the report, and calls
//! [`write_model_pivot`].
//!
//! Writing takes the report cells (the evaluated grid the engine already produced), writes them
//! onto the sheet, and attaches the package parts the PivotTable needs as the workbook's kept
//! (pass-through) content, so that *every* later save of the workbook keeps them
//! ([`attach_model_pivot`]):
//!
//! * `xl/pivotCache/pivotCacheDefinitionN.xml`, whose `<cacheSource type="external">` names the
//!   model connection (`connectionId`) and whose `cacheFields`/`cacheHierarchies` describe the
//!   columns and measures of the model;
//! * `xl/pivotTables/pivotTableN.xml` with the fields on their axes and the measures in the data
//!   area;
//! * `xl/connections.xml` with the workbook's model connection (`type="5"`, reused or extended when
//!   the workbook already has one);
//! * the workbook's `<pivotCaches>` element and the `x15:dataModel` extension, the cache and
//!   connection relationships, the owning sheet's PivotTable relationship, and (when supplied)
//!   `xl/model/item.data`.
//!
//! Applying the same pivot again (the field-list pane does, once per Apply) updates the pivot the
//! workbook already has under that name: its definition part and cache part are overwritten with
//! the new bytes and its cache id and relationships are kept, so a workbook never collects two
//! pivots with the same name, a second cache with the same id or a second `<pivotCaches>` entry.
//! When the existing part's cache is gone or its relationships no longer point at one, the old
//! part is removed (with every relationship that named it) and a fresh pivot is created instead.
//!
//! Seams with other work on the same files: the `<pivotCaches>` element is kept under the
//! `pivotCaches` slot ([`SLOT_PIVOT_CACHES`]) — PR #2499's per-cache `pivotCache` slot supersedes
//! that representation and only [`add_pivot_cache`] has to change; the `x15:dataModel` extension
//! uses the generic `ext` slot that PR #2492 also writes, so both are concatenated into the same
//! `<extLst>` rather than either owning it.
//!
//! [`write_model_pivot`] attaches and then returns the saved package, for a caller that just wants
//! the bytes.
//!
//! The model database itself (`xl/model/item.data`) is produced by the model storage writer. This
//! module accepts those bytes and places them in the package; without them Excel opens the file
//! (showing the report cells) but cannot refresh the PivotTable — observed on Excel 16.
//!
//! Reading ([`read_model_pivots`]) maps a workbook made by Excel back to [`ModelPivotSpec`]:
//! model tables and relationships come from the workbook's `x15:dataModel` extension, columns and
//! measures from the cache hierarchies, and the axes, filters, values, layout and totals from the
//! PivotTable definition. Calculated members, value filters, grouping and member properties are
//! reported as warnings, following the range-pivot reader's style.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_core::{CellRef, DateSystem, MAX_COLS, MAX_ROWS, RangeRef, Value, number_to_text};
use gridcraft_model::{NumFmt, Preserved, PreservedPart, PreservedRel, PreservedXml, StyleId, Workbook};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::IoError;
use crate::ReadReport;
use crate::package::Package;
use crate::write::{NS_MAIN, NS_REL, XML_DECL};
use crate::xml::{El, esc_attr};

/// Content type of a PivotTable definition part.
pub const CT_PIVOT_TABLE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml";
/// Content type of a PivotTable cache definition part.
pub const CT_PIVOT_CACHE_DEF: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml";
/// Content type of `xl/connections.xml`.
pub const CT_CONNECTIONS: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml";
/// Content type of the data model database part (a `Default` on the `data` extension).
pub const CT_MODEL_DATA: &str = "application/vnd.openxmlformats-officedocument.model+data";

/// The workbook part that carries the Spreadsheet Data Model (`xl/model/item.data`).
pub const MODEL_DATA_PART: &str = "xl/model/item.data";
const REL_PIVOT_TABLE: &str = "pivotTable";
const REL_PIVOT_CACHE: &str = "pivotCacheDefinition";
const REL_CONNECTIONS: &str = "connections";
const REL_MODEL: &str = "powerPivotData";
/// The workbook `PreservedXml` slot holding `<pivotCaches>`.
///
/// One whole element per workbook, holding every cache of this workbook's data-model PivotTables.
/// PR #2499 replaces this with one `PreservedXml { slot: "pivotCache" }` entry per cache and a
/// `kept_entries` merge in `PivotWriter::workbook_xml`; when that lands, `add_pivot_cache` is the
/// only function to change — it is the single writer and reader of this slot.
const SLOT_PIVOT_CACHES: &str = "pivotCaches";
const EXT_DATA_MODEL: &str = "{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}";
const NS_X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
/// The model connection every data-model PivotTable's cache points at.
const MODEL_CONNECTION_NAME: &str = "ThisWorkbookDataModel";
/// Most tables, columns, fields and measures accepted in one spec.
const MAX_ITEMS: usize = 65_536;

// ================================================================ public description

/// The data type a model column has, as far as the cache metadata needs to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelPivotDataType {
    /// Text (`[Sales].[Region]`).
    #[default]
    Text,
    /// A floating-point number.
    Number,
    /// A date/time.
    Date,
    /// A boolean.
    Boolean,
    /// Unknown (written as text metadata).
    Unknown,
}

impl ModelPivotDataType {
    /// The MSOLAP `memberValueDatatype` code Excel writes for the type.
    fn member_value_datatype(self) -> u32 {
        match self {
            ModelPivotDataType::Text | ModelPivotDataType::Unknown => 130,
            ModelPivotDataType::Number => 5,
            ModelPivotDataType::Date => 7,
            ModelPivotDataType::Boolean => 11,
        }
    }
    /// The shared-item element for one value.
    fn shared_item(self, v: &ModelPivotScalar) -> String {
        match v {
            ModelPivotScalar::Blank => "<m/>".to_string(),
            ModelPivotScalar::Number(n) => {
                let _ = self;
                format!("<n v=\"{}\"/>", esc_attr(&number_to_text(*n)))
            }
            ModelPivotScalar::Text(s) => format!("<s v=\"{}\"/>", esc_attr(s)),
            ModelPivotScalar::Boolean(b) => format!("<b v=\"{}\"/>", u8::from(*b)),
            ModelPivotScalar::Unsupported => "<e v=\"#N/A\"/>".to_string(),
        }
    }
}

/// A scalar value in a filter or a shared item.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelPivotScalar {
    /// A blank.
    Blank,
    /// A number.
    Number(f64),
    /// Text.
    Text(String),
    /// A boolean.
    Boolean(bool),
    /// A shared item the reader does not support, kept so source item indexes stay aligned.
    Unsupported,
}

impl ModelPivotScalar {
    /// The label Excel's shared item gets.
    pub fn label(&self) -> String {
        match self {
            ModelPivotScalar::Blank => "(blank)".to_string(),
            ModelPivotScalar::Number(n) => number_to_text(*n),
            ModelPivotScalar::Text(s) => s.clone(),
            ModelPivotScalar::Boolean(true) => "TRUE".to_string(),
            ModelPivotScalar::Boolean(false) => "FALSE".to_string(),
            ModelPivotScalar::Unsupported => "#N/A".to_string(),
        }
    }
}

/// The row-label layout of the pivot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelPivotLayout {
    /// One label column, ancestors indented.
    #[default]
    Compact,
    /// One label column per row field, every ancestor repeated.
    Tabular,
    /// One label column per row field, repeated ancestors left blank.
    Outline,
}

/// One column of a model table.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotColumn {
    /// The column name in the model (`Region`).
    pub name: String,
    /// The caption shown in the field list; the name when blank.
    pub caption: String,
    /// The column's data type.
    pub data_type: ModelPivotDataType,
}

/// One table of the workbook data model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotTable {
    /// The table name as DAX refers to it (`Sales`).
    pub name: String,
    /// The workbook connection the table is loaded from, as `x15:modelTable` records it. The model
    /// storage writer creates that connection; this module only writes the declaration.
    pub connection: String,
    /// The table's columns.
    pub columns: Vec<ModelPivotColumn>,
}

/// A relationship between two model tables.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotRelationship {
    /// The table holding the foreign key.
    pub from_table: String,
    /// The foreign-key column.
    pub from_column: String,
    /// The table holding the primary key.
    pub to_table: String,
    /// The primary-key column.
    pub to_column: String,
}

/// A DAX measure of the model.
///
/// The formula itself is stored in the model database (`xl/model/item.data`); the pivot cache only
/// names the measure. Keep it here so the engine can hand the model writer the same definition and
/// the pivot's value can be matched to it.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotMeasure {
    /// The table the measure belongs to.
    pub table: String,
    /// The measure name (`Total Amount`).
    pub name: String,
    /// The DAX expression, without a leading `=` (`SUM(Sales[Amount])`).
    pub formula: String,
    /// Number format code, when the engine has one.
    pub number_format: Option<String>,
}

/// A column reference: a table and a column of the model.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelPivotFieldRef {
    /// The table name (`Sales`).
    pub table: String,
    /// The column name (`Region`).
    pub column: String,
}

/// A filter on one column: only the listed values (and optionally blank) pass.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotFilter {
    /// The column filtered.
    pub field: ModelPivotFieldRef,
    /// The allowed values; empty keeps nothing unless [`ModelPivotFilter::all`] is set.
    pub allowed: Vec<ModelPivotScalar>,
    /// Whether blank passes as well.
    pub include_blank: bool,
    /// Excel's `(All)`: the page field names the column and keeps every value, so `allowed` is
    /// empty and nothing is excluded.
    pub all: bool,
}

/// One measure of the values area.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotValue {
    /// The measure name (`Total Amount`), matching a [`ModelPivotMeasure`].
    pub measure: String,
    /// The caption shown in the report; the measure name when blank.
    pub caption: String,
    /// Number format code, when known.
    pub number_format: Option<String>,
}

/// A data-model PivotTable, independent of any evaluator.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotSpec {
    /// The PivotTable's name (`ModelPivot`).
    pub name: String,
    /// The workbook `cacheId` of the cache backing the table.
    pub cache_id: u32,
    /// The `id` of the model connection in `xl/connections.xml`.
    pub connection_id: u32,
    /// The model's tables, in field-list order.
    pub tables: Vec<ModelPivotTable>,
    /// The model's relationships.
    pub relationships: Vec<ModelPivotRelationship>,
    /// The model's measures.
    pub measures: Vec<ModelPivotMeasure>,
    /// Row fields, outermost first.
    pub row_fields: Vec<ModelPivotFieldRef>,
    /// The members of each row field, in display order (one list per [`Self::row_fields`] entry,
    /// empty when unknown). Excel caches them as the field's shared items and item list; they are
    /// what the pivot's `<rowItems>` index into, so a pivot without them is not reloadable.
    pub row_members: Vec<Vec<ModelPivotScalar>>,
    /// Column fields, outermost first.
    pub column_fields: Vec<ModelPivotFieldRef>,
    /// The members of each column field, in display order (see [`Self::row_members`]).
    pub column_members: Vec<Vec<ModelPivotScalar>>,
    /// Page (slicer-style) filters.
    pub filters: Vec<ModelPivotFilter>,
    /// The measures in the values area, in column order.
    pub values: Vec<ModelPivotValue>,
    /// Row-label layout.
    pub layout: ModelPivotLayout,
    /// Show a subtotal row per row-field prefix group.
    pub row_subtotals: bool,
    /// Show a subtotal column per column-field prefix group.
    pub column_subtotals: bool,
    /// Put subtotals above/before their groups (Excel's default).
    pub subtotal_top: bool,
    /// Show the grand-total row and column.
    pub grand_totals: bool,
    /// Pivot style name; `PivotStyleLight16` when blank.
    pub style: Option<String>,
}

impl Default for ModelPivotSpec {
    fn default() -> Self {
        ModelPivotSpec {
            name: String::new(),
            cache_id: 1,
            connection_id: 1,
            tables: Vec::new(),
            relationships: Vec::new(),
            measures: Vec::new(),
            row_fields: Vec::new(),
            row_members: Vec::new(),
            column_fields: Vec::new(),
            column_members: Vec::new(),
            filters: Vec::new(),
            values: Vec::new(),
            layout: ModelPivotLayout::default(),
            row_subtotals: false,
            column_subtotals: false,
            subtotal_top: false,
            grand_totals: false,
            style: None,
        }
    }
}

/// The role of one row or column in a rendered report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelPivotRowKind {
    /// A member row/column (the default).
    #[default]
    Data,
    /// A generated subtotal row/column.
    Subtotal,
    /// A generated grand-total row/column.
    GrandTotal,
    /// A header row that names fields or members but is not part of the body.
    Header,
    /// A page-filter row.
    Page,
}

/// Structured metadata for one physical row or column of a rendered report.
///
/// The display cells alone cannot identify a compact layout's ancestors (they are indented away)
/// or distinguish a member named `Grand Total` from the generated total row. A renderer that
/// knows its structure supplies this alongside [`ModelPivotReport::cells`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelPivotRow {
    /// Whether the row/column is data or a generated total.
    pub kind: ModelPivotRowKind,
    /// One member per field on the axis, outermost first. `None` leaves that field's item at its
    /// default (used by generated totals).
    pub members: Vec<Option<ModelPivotScalar>>,
}

/// A rendered PivotTable report: the cells written to the sheet plus the structure the writer
/// needs to identify members and generated totals.
///
/// `cells` is the grid the engine produced (header/page rows included). `rows` and `columns` are
/// optional; when omitted the writer infers labels from the cells, which is enough for tabular
/// and outline layouts but cannot recover a compact layout's omitted ancestors or a member named
/// like a total. When present, `rows` is aligned with `cells` (one entry per row), and `columns`
/// is aligned with the physical data columns of the header row (`cells[header_row][data_col..]`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelPivotReport {
    /// The evaluated grid, header/page rows included.
    pub cells: Vec<Vec<Value>>,
    /// Per-row structure; empty falls back to label inference.
    pub rows: Vec<ModelPivotRow>,
    /// Per-physical-column structure; empty falls back to label inference.
    pub columns: Vec<ModelPivotRow>,
    /// Zero-based header row that carries the column labels. Defaults to `data_start - 1`.
    pub header_row: Option<usize>,
    /// Zero-based first body row. Defaults to label inference.
    pub data_start: Option<usize>,
    /// Zero-based first body column. Defaults to the layout's field count.
    pub data_col: Option<usize>,
}

/// A data-model PivotTable found in a package, with its sheet and body location.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPivotPartInfo {
    /// The worksheet's name.
    pub sheet: String,
    /// The PivotTable's body location (page fields sit above it).
    pub location: CellRef,
    /// The description read from the package.
    pub spec: ModelPivotSpec,
}

// ================================================================ writing

/// Writes a data-model PivotTable into `wb` and returns the saved `.xlsx` package.
///
/// `report` is the evaluated grid (header/page rows included), written starting at `location` on
/// `sheet`. `model_data`, when given, is the `xl/model/item.data` the model storage writer built for
/// `spec`; without it the file opens but Excel cannot refresh the model-backed PivotTable.
///
/// # Errors
/// A missing sheet, an invalid location or report (outside the sheet), a duplicate cache id, or a
/// reference to a table/column/measure that [`ModelPivotSpec`] does not declare.
///
/// The parts stay attached to `wb` (see [`attach_model_pivot`]): saving it again keeps the pivot.
pub fn write_model_pivot(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &[Vec<Value>],
    model_data: Option<&[u8]>,
) -> Result<Vec<u8>, IoError> {
    let mut candidate = wb.clone();
    attach_model_pivot(&mut candidate, sheet, location, spec, report, model_data)?;
    let bytes = crate::write_xlsx(&candidate)?;
    *wb = candidate;
    Ok(bytes)
}

/// [`write_model_pivot`] with the structured report metadata a compact layout needs.
pub fn write_model_pivot_report(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &ModelPivotReport,
    model_data: Option<&[u8]>,
) -> Result<Vec<u8>, IoError> {
    let mut candidate = wb.clone();
    attach_model_pivot_report(&mut candidate, sheet, location, spec, report, model_data)?;
    let bytes = crate::write_xlsx(&candidate)?;
    *wb = candidate;
    Ok(bytes)
}

/// The selected number format of each value: the value override wins over the measure default.
fn value_number_formats(spec: &ModelPivotSpec) -> Vec<Option<String>> {
    spec.values
        .iter()
        .map(|value| {
            value
                .number_format
                .clone()
                .or_else(|| spec.measures.iter().find(|measure| measure.name == value.measure).and_then(|measure| measure.number_format.clone()))
                .filter(|code| !code.trim().is_empty())
        })
        .collect()
}

fn write_report(wb: &mut Workbook, sheet_index: usize, location: CellRef, spec: &ModelPivotSpec, report: ReportView<'_>) -> Result<(), IoError> {
    let (_, fields, _) = plan_fields(spec);
    let field_index = |table: &str, column: &str| -> Option<usize> {
        fields
            .iter()
            .position(|f| if f.measure { f.name == format!("[Measures].[{column}]") } else { f.name == format!("[{table}].[{column}].[{column}]") })
    };
    let row_x: Vec<usize> = spec.row_fields.iter().filter_map(|f| field_index(&f.table, &f.column)).collect();
    let offsets = report_offsets(spec, report, &fields, &row_x);
    let formats = value_number_formats(spec);
    for (r, cells) in report.cells.iter().enumerate() {
        let row = u32::try_from(r)
            .ok()
            .and_then(|r| location.row.checked_add(r))
            .filter(|row| *row < MAX_ROWS)
            .ok_or_else(|| IoError::Format("the PivotTable report does not fit on the sheet".into()))?;
        for (c, value) in cells.iter().enumerate() {
            let col = u32::try_from(c)
                .ok()
                .and_then(|c| location.col.checked_add(c))
                .filter(|col| *col < MAX_COLS)
                .ok_or_else(|| IoError::Format("the PivotTable report does not fit on the sheet".into()))?;
            let cell = CellRef::new(row, col);
            let data_cell = r >= offsets.data_start && c >= offsets.data_col;
            let format = if data_cell && !formats.is_empty() {
                let value_index = if spec.values.len() > 1 { (c - offsets.data_col) % spec.values.len() } else { 0 };
                formats.get(value_index).cloned().flatten()
            } else {
                None
            };
            // A data cell always receives a style: when no format is selected it returns to the
            // default style instead of keeping a format from an earlier pivot application. This
            // deliberately accepts losing hand-applied formatting on those cells.
            let style = if data_cell {
                Some(match format {
                    Some(code) => {
                        let existing = wb.sheet(sheet_index).map(|sheet| sheet.style_id(cell)).unwrap_or(StyleId::DEFAULT);
                        wb.styles.derive(existing, |style| style.num_fmt = NumFmt::new(&code))
                    }
                    None => StyleId::DEFAULT,
                })
            } else {
                None
            };
            let sheet = wb.sheet_mut(sheet_index).ok_or_else(|| IoError::Format("missing worksheet".into()))?;
            sheet.set_value(cell, value.clone());
            if let Some(style) = style {
                sheet.set_style(cell, style);
            }
        }
    }
    Ok(())
}

/// Checks the spec's self-consistency before any XML is written.
fn validate_spec(spec: &ModelPivotSpec) -> Result<(), IoError> {
    if spec.cache_id == 0 {
        return Err(IoError::Format("a model PivotTable needs a cache id of at least 1".into()));
    }
    if spec.tables.len() > MAX_ITEMS || spec.row_fields.len() > MAX_ITEMS || spec.column_fields.len() > MAX_ITEMS {
        return Err(IoError::Format("the model PivotTable has too many tables or fields".into()));
    }
    if spec.name.trim().is_empty() {
        return Err(IoError::Format("a model PivotTable needs a name".into()));
    }
    if spec.values.len() > MAX_ITEMS || spec.measures.len() > MAX_ITEMS {
        return Err(IoError::Format("the model PivotTable has too many values or measures".into()));
    }
    if !spec.row_members.is_empty() && spec.row_members.len() != spec.row_fields.len() {
        return Err(IoError::Format("the model PivotTable has one row-member list per row field".into()));
    }
    if !spec.column_members.is_empty() && spec.column_members.len() != spec.column_fields.len() {
        return Err(IoError::Format("the model PivotTable has one column-member list per column field".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for f in spec.row_fields.iter().chain(&spec.column_fields) {
        if !spec.tables.iter().any(|t| t.name == f.table && t.columns.iter().any(|c| c.name == f.column)) {
            return Err(IoError::Format(format!("the model PivotTable refers to unknown column {}[{}]", f.table, f.column)));
        }
        if !seen.insert((&f.table, &f.column)) {
            return Err(IoError::Format(format!("the model PivotTable uses {}[{}] on more than one axis", f.table, f.column)));
        }
    }
    for v in &spec.values {
        if !spec.measures.iter().any(|m| m.name == v.measure) {
            return Err(IoError::Format(format!("the model PivotTable value \"{}\" is not a declared measure", v.measure)));
        }
    }
    for f in &spec.filters {
        if !spec.tables.iter().any(|t| t.name == f.field.table && t.columns.iter().any(|c| c.name == f.field.column)) {
            return Err(IoError::Format(format!("the model PivotTable filters unknown column {}[{}]", f.field.table, f.field.column)));
        }
        if spec.row_fields.contains(&f.field) || spec.column_fields.contains(&f.field) {
            return Err(IoError::Format(format!(
                "the model PivotTable uses {}[{}] both as a page filter and on an axis",
                f.field.table, f.field.column
            )));
        }
        if f.allowed.is_empty() && !f.include_blank && !f.all {
            return Err(IoError::Format(format!(
                "the page filter on {}[{}] keeps no values; a filter needs at least one member",
                f.field.table, f.field.column
            )));
        }
    }
    for rel in &spec.relationships {
        if !spec.tables.iter().any(|t| t.name == rel.from_table && t.columns.iter().any(|c| c.name == rel.from_column)) {
            return Err(IoError::Format(format!("the model PivotTable relationship names unknown column {}[{}]", rel.from_table, rel.from_column)));
        }
        if !spec.tables.iter().any(|t| t.name == rel.to_table && t.columns.iter().any(|c| c.name == rel.to_column)) {
            return Err(IoError::Format(format!("the model PivotTable relationship names unknown column {}[{}]", rel.to_table, rel.to_column)));
        }
    }
    for measure in &spec.measures {
        if !spec.tables.iter().any(|t| t.name == measure.table) {
            return Err(IoError::Format(format!(
                "the model PivotTable measure \"{}\" belongs to undeclared table \"{}\"",
                measure.name, measure.table
            )));
        }
    }
    Ok(())
}

/// Adds the members structured report metadata names to the axis member lists, so a caller that
/// leaves `row_members`/`column_members` empty (or lists only some members) still gets a shared
/// item for every typed item index the PivotTable writes. Typed equality keeps `Blank` distinct
/// from `Text("(blank)")`.
fn enrich_axis_members(axis: &[ModelPivotFieldRef], members: &mut Vec<Vec<ModelPivotScalar>>, rows: &[ModelPivotRow]) -> Result<(), IoError> {
    if members.is_empty() {
        members.resize_with(axis.len(), Vec::new);
    }
    for row in rows {
        for (field, member) in row.members.iter().enumerate().take(axis.len()) {
            let Some(member) = member else { continue };
            let Some(list) = members.get_mut(field) else { continue };
            if list.iter().any(|existing| existing == member) {
                continue;
            }
            if list.len() >= MAX_ITEMS {
                return Err(IoError::Format("the model PivotTable has too many shared items".into()));
            }
            list.push(member.clone());
        }
    }
    Ok(())
}

/// One hierarchy in the cache: a table column or a measure.
struct Hierarchy {
    unique_name: String,
    caption: String,
    table: String,
    /// `None` for a measure.
    column: Option<String>,
    data_type: ModelPivotDataType,
}

/// Refuses a cache whose indices would point outside the lists it writes: Excel refuses such a
/// package, so a broken plan must fail here instead of producing a file nothing can open.
fn check_indices(hierarchies: &[Hierarchy], fields: &[CacheField]) -> Result<(), IoError> {
    if hierarchies.is_empty() {
        return Err(IoError::Format("the model PivotTable has no model hierarchy".into()));
    }
    if fields.len() > MAX_ITEMS || hierarchies.len() > MAX_ITEMS {
        return Err(IoError::Format("the model PivotTable has too many cache fields or hierarchies".into()));
    }
    for (i, field) in fields.iter().enumerate() {
        if field.hierarchy >= hierarchies.len() {
            return Err(IoError::Format(format!("cache field {i} points at hierarchy {} of {}", field.hierarchy, hierarchies.len())));
        }
        if field.measure != hierarchies.get(field.hierarchy).is_some_and(|h| h.column.is_none()) {
            return Err(IoError::Format(format!("cache field {i} and hierarchy {} disagree about being a measure", field.hierarchy)));
        }
    }
    Ok(())
}

/// A cache field (the used columns and measures, in field order).
struct CacheField {
    name: String,
    caption: String,
    hierarchy: usize,
    /// `true` for a measure field (`[Measures].[...]`, `level="32767"`).
    measure: bool,
    items: Vec<ModelPivotScalar>,
    /// The filter this field comes from, when it is a page field.
    allowed: Option<Vec<ModelPivotScalar>>,
}

fn esc_scalar(v: &ModelPivotScalar) -> String {
    match v {
        ModelPivotScalar::Blank => "(blank)".to_string(),
        ModelPivotScalar::Number(n) => number_to_text(*n),
        ModelPivotScalar::Text(s) => s.clone(),
        ModelPivotScalar::Boolean(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        ModelPivotScalar::Unsupported => "#N/A".to_string(),
    }
}

/// Builds the hierarchy list (every table column, then every measure) and the used cache fields.
#[allow(clippy::type_complexity)] // Hierarchies, cache fields and the column → hierarchy index come out together.
fn plan_fields(spec: &ModelPivotSpec) -> (Vec<Hierarchy>, Vec<CacheField>, HashMap<(String, String), usize>) {
    let mut hierarchies = Vec::new();
    let mut by_column: HashMap<(String, String), usize> = HashMap::new();
    for table in &spec.tables {
        for column in &table.columns {
            by_column.insert((table.name.clone(), column.name.clone()), hierarchies.len());
            hierarchies.push(Hierarchy {
                unique_name: format!("[{}].[{}]", table.name, column.name),
                caption: if column.caption.trim().is_empty() { column.name.clone() } else { column.caption.clone() },
                table: table.name.clone(),
                column: Some(column.name.clone()),
                data_type: column.data_type,
            });
        }
    }
    let mut by_measure = HashMap::new();
    for measure in &spec.measures {
        by_measure.insert(measure.name.clone(), hierarchies.len());
        hierarchies.push(Hierarchy {
            unique_name: format!("[Measures].[{}]", measure.name),
            caption: measure.name.clone(),
            table: measure.table.clone(),
            column: None,
            data_type: ModelPivotDataType::Number,
        });
    }
    let mut fields: Vec<CacheField> = Vec::new();
    let mut field_index: HashMap<(String, String), usize> = HashMap::new();
    let mut add = |table: &str, column: &str, caption: &str, measure: bool, allowed: Option<Vec<ModelPivotScalar>>, fields: &mut Vec<CacheField>| {
        let key = (table.to_string(), column.to_string());
        if let Some(&i) = field_index.get(&key) {
            if allowed.is_some()
                && let Some(f) = fields.get_mut(i)
                && f.allowed.is_none()
            {
                f.allowed = allowed;
            }
            return;
        }
        let hierarchy = if measure { by_measure.get(column).copied().unwrap_or(0) } else { by_column.get(&key).copied().unwrap_or(0) };
        let name = if measure { format!("[Measures].[{column}]") } else { format!("[{table}].[{column}].[{column}]") };
        field_index.insert(key, fields.len());
        fields.push(CacheField {
            name,
            caption: if caption.trim().is_empty() { column.to_string() } else { caption.to_string() },
            hierarchy,
            measure,
            items: allowed.clone().unwrap_or_default(),
            allowed,
        });
    };
    for f in &spec.row_fields {
        let caption =
            hierarchies.get(by_column.get(&(f.table.clone(), f.column.clone())).copied().unwrap_or(0)).map(|h| h.caption.clone()).unwrap_or_default();
        add(&f.table, &f.column, &caption, false, None, &mut fields);
    }
    for f in &spec.column_fields {
        let caption =
            hierarchies.get(by_column.get(&(f.table.clone(), f.column.clone())).copied().unwrap_or(0)).map(|h| h.caption.clone()).unwrap_or_default();
        add(&f.table, &f.column, &caption, false, None, &mut fields);
    }
    for filter in &spec.filters {
        let caption = hierarchies
            .get(by_column.get(&(filter.field.table.clone(), filter.field.column.clone())).copied().unwrap_or(0))
            .map(|h| h.caption.clone())
            .unwrap_or_else(|| filter.field.column.clone());
        let mut allowed = filter.allowed.clone();
        if filter.include_blank && !allowed.iter().any(|v| matches!(v, ModelPivotScalar::Blank)) {
            allowed.push(ModelPivotScalar::Blank);
        }
        add(&filter.field.table, &filter.field.column, &caption, false, Some(allowed), &mut fields);
    }
    for value in &spec.values {
        let caption = if value.caption.trim().is_empty() { value.measure.clone() } else { value.caption.clone() };
        add("", &value.measure, &caption, true, None, &mut fields);
    }
    // The members of the row/column fields are the cache's shared items for them: Excel indexes the
    // pivot's `<items>`/`<rowItems>` into exactly this list.
    let seed = |axes: &[ModelPivotFieldRef], members: &[Vec<ModelPivotScalar>], fields: &mut Vec<CacheField>| {
        for (f, list) in axes.iter().zip(members.iter()) {
            if list.is_empty() {
                continue;
            }
            if let Some(&i) = field_index.get(&(f.table.clone(), f.column.clone()))
                && let Some(field) = fields.get_mut(i)
            {
                field.items = list.clone();
            }
        }
    };
    seed(&spec.row_fields, &spec.row_members, &mut fields);
    seed(&spec.column_fields, &spec.column_members, &mut fields);
    (hierarchies, fields, by_column)
}

fn build_cache_xml(spec: &ModelPivotSpec, connection_id: u32) -> Result<String, IoError> {
    let (hierarchies, fields, _) = plan_fields(spec);
    check_indices(&hierarchies, &fields)?;
    let mut s = format!(
        "{XML_DECL}<pivotCacheDefinition xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\" saveData=\"0\" refreshOnLoad=\"1\" createdVersion=\"6\" refreshedVersion=\"8\" minRefreshableVersion=\"3\" recordCount=\"0\" supportSubquery=\"1\" supportAdvancedDrill=\"1\">"
    );
    let _ = write!(s, "<cacheSource type=\"external\" connectionId=\"{connection_id}\"/>");
    let _ = write!(s, "<cacheFields count=\"{}\">", fields.len());
    for field in &fields {
        let _ = write!(
            s,
            "<cacheField name=\"{}\" caption=\"{}\" numFmtId=\"0\" hierarchy=\"{}\" level=\"{}\"",
            esc_attr(&field.name),
            esc_attr(&field.caption),
            field.hierarchy,
            if field.measure { 32767 } else { 1 }
        );
        if field.measure {
            // A measure's cache field carries no shared items: what it shows is in the model.
            s.push_str("/>");
            continue;
        }
        s.push('>');
        if field.items.is_empty() {
            s.push_str("<sharedItems containsSemiMixedTypes=\"0\" containsNonDate=\"0\" containsString=\"0\"/>");
        } else {
            let data_type = hierarchies.get(field.hierarchy).map(|h| h.data_type).unwrap_or_default();
            let _ = write!(s, "<sharedItems count=\"{}\">", field.items.len());
            for item in &field.items {
                s.push_str(&data_type.shared_item(item));
            }
            s.push_str("</sharedItems>");
        }
        s.push_str("</cacheField>");
    }
    s.push_str("</cacheFields>");

    let _ = write!(s, "<cacheHierarchies count=\"{}\">", hierarchies.len());
    for (i, h) in hierarchies.iter().enumerate() {
        let used = fields.iter().find(|f| f.hierarchy == i);
        let count = used.map(|f| f.items.len()).unwrap_or(0);
        let fields_usage = used.map(|f| {
            let idx = fields.iter().position(|x| x.hierarchy == i && x.name == f.name).unwrap_or(0);
            if f.measure {
                format!("<fieldsUsage count=\"1\"><fieldUsage x=\"{idx}\"/></fieldsUsage>")
            } else {
                format!("<fieldsUsage count=\"2\"><fieldUsage x=\"-1\"/><fieldUsage x=\"{idx}\"/></fieldsUsage>")
            }
        });
        if let Some(column) = &h.column {
            let _ = write!(
                s,
                "<cacheHierarchy uniqueName=\"{}\" caption=\"{}\" attribute=\"1\" defaultMemberUniqueName=\"{}.[All]\" allUniqueName=\"{}.[All]\" dimensionUniqueName=\"[{}]\" displayFolder=\"\" count=\"{count}\" memberValueDatatype=\"{}\" unbalanced=\"0\"",
                esc_attr(&h.unique_name),
                esc_attr(&h.caption),
                esc_attr(&h.unique_name),
                esc_attr(&h.unique_name),
                esc_attr(&h.table),
                h.data_type.member_value_datatype()
            );
            let _ = column;
            match fields_usage {
                Some(u) => {
                    s.push('>');
                    s.push_str(&u);
                    s.push_str("</cacheHierarchy>");
                }
                None => s.push_str("/>"),
            }
        } else {
            let _ = write!(
                s,
                "<cacheHierarchy uniqueName=\"{}\" caption=\"{}\" measure=\"1\" displayFolder=\"\" measureGroup=\"{}\" count=\"0\"",
                esc_attr(&h.unique_name),
                esc_attr(&h.caption),
                esc_attr(&h.table)
            );
            match fields_usage {
                Some(u) => {
                    s.push_str(" oneField=\"1\">");
                    s.push_str(&u);
                    s.push_str("</cacheHierarchy>");
                }
                None => s.push_str("/>"),
            }
        }
    }
    s.push_str("</cacheHierarchies><kpis count=\"0\"/>");

    // Dimensions and measure groups in Excel's order: alphabetical by table, with the Measures
    // dimension where "Measures" sorts (Customers, Date, Measures, Products, Sales) — Excel numbers
    // them that way and the `<maps>` must agree.
    let mut table_names: Vec<String> = spec.tables.iter().map(|t| t.name.clone()).collect();
    table_names.sort();
    let measures_dimension =
        if spec.measures.is_empty() { None } else { Some(table_names.iter().position(|n| n.as_str() > "Measures").unwrap_or(table_names.len())) };
    let mut dimension_of: HashMap<&str, usize> = HashMap::new();
    {
        let mut index = 0usize;
        for (i, name) in table_names.iter().enumerate() {
            if measures_dimension == Some(i) {
                index += 1;
            }
            dimension_of.insert(name.as_str(), index);
            index += 1;
        }
    }
    let _ = write!(s, "<dimensions count=\"{}\">", table_names.len() + usize::from(measures_dimension.is_some()));
    let mut dims = String::new();
    let mut measures_written = false;
    for (i, name) in table_names.iter().enumerate() {
        if measures_dimension == Some(i) {
            dims.push_str("<dimension measure=\"1\" name=\"Measures\" uniqueName=\"[Measures]\" caption=\"Measures\"/>");
            measures_written = true;
        }
        let _ = write!(dims, "<dimension name=\"{}\" uniqueName=\"[{}]\" caption=\"{}\"/>", esc_attr(name), esc_attr(name), esc_attr(name));
    }
    if measures_dimension.is_some() && !measures_written {
        dims.push_str("<dimension measure=\"1\" name=\"Measures\" uniqueName=\"[Measures]\" caption=\"Measures\"/>");
    }
    s.push_str(&dims);
    s.push_str("</dimensions>");

    let _ = write!(s, "<measureGroups count=\"{}\">", table_names.len());
    for name in &table_names {
        let _ = write!(s, "<measureGroup name=\"{}\" caption=\"{}\"/>", esc_attr(name), esc_attr(name));
    }
    s.push_str("</measureGroups>");

    // Maps: each measure group maps to its own dimension and to dimensions across a relationship.
    let mut maps: Vec<(String, String)> = Vec::new();
    for (i, name) in table_names.iter().enumerate() {
        maps.push((name.clone(), dimension_of.get(name.as_str()).copied().unwrap_or(i).to_string()));
    }
    for rel in &spec.relationships {
        if let (Some(&to_dim), Some(_)) = (dimension_of.get(rel.to_table.as_str()), dimension_of.get(rel.from_table.as_str())) {
            maps.push((rel.from_table.clone(), to_dim.to_string()));
        }
        if let (Some(&from_dim), Some(_)) = (dimension_of.get(rel.from_table.as_str()), dimension_of.get(rel.to_table.as_str())) {
            maps.push((rel.to_table.clone(), from_dim.to_string()));
        }
    }
    let mut seen_maps = std::collections::HashSet::new();
    let mut map_xml = String::new();
    let mut count = 0usize;
    for (table, dim) in maps {
        if !seen_maps.insert((table.clone(), dim.clone())) {
            continue;
        }
        if let Some(group) = table_names.iter().position(|n| *n == table) {
            let _ = write!(map_xml, "<map measureGroup=\"{group}\" dimension=\"{dim}\"/>");
            count += 1;
        }
    }
    let _ = write!(s, "<maps count=\"{count}\">{map_xml}</maps>");
    s.push_str("<extLst><ext uri=\"{725AE2AE-9491-48be-B2B4-4EB974FC3084}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:pivotCacheDefinition supportSubqueryNonVisual=\"1\" supportSubqueryCalcMem=\"1\" supportAddCalcMems=\"1\"/></ext></extLst>");
    s.push_str("</pivotCacheDefinition>");
    Ok(s)
}

/// Index Excel uses for an item the report does not name (a subtotal level or an unknown member).
const UNKNOWN_ITEM: u32 = u32::MAX;
/// Positional placeholder for a subtotal row whose leading axis field is omitted.
const NO_ITEM: u32 = 1_048_832;

/// The shared-item index a structured member names. The typed value is compared as it is: `Blank`
/// and `Text("(blank)")` are different shared items even though both render `(blank)`.
fn typed_member_index(members: &[ModelPivotScalar], member: &ModelPivotScalar) -> u32 {
    members.iter().position(|candidate| candidate == member).map_or(UNKNOWN_ITEM, |index| index as u32)
}

/// The prefix of a generated subtotal label (`"East Total"` -> `"East"`), matched without case.
fn total_prefix(label: &str) -> Option<&str> {
    const SUFFIX: &str = " Total";
    let prefix = label.len().checked_sub(SUFFIX.len())?;
    if prefix == 0 || !label.get(prefix..)?.eq_ignore_ascii_case(SUFFIX) {
        return None;
    }
    let prefix = &label[..prefix];
    (!prefix.is_empty()).then_some(prefix)
}

/// The shared-item index a report label names. A combined label (`East | Widget`) names one
/// member per `|`-separated part: matching the whole label as a substring picks `US` for `USA`
/// instead of the member the header actually shows (CodeRabbit, #3422).
fn member_index(members: &[ModelPivotScalar], label: Option<&str>) -> u32 {
    let Some(label) = label else {
        return UNKNOWN_ITEM;
    };
    // A whole label wins even when an earlier member's text equals one of its `|`-separated parts.
    if let Some(index) = members.iter().take(UNKNOWN_ITEM as usize).position(|member| member.label() == label) {
        return index as u32;
    }
    let parts: Vec<&str> = label.split('|').map(str::trim).filter(|part| !part.is_empty()).collect();
    for (index, member) in members.iter().enumerate().take(UNKNOWN_ITEM as usize) {
        let text = member.label();
        if parts.iter().any(|part| *part == text) {
            return index as u32;
        }
        if let ModelPivotScalar::Number(number) = member
            && parts.iter().any(|part| part.parse::<f64>().is_ok_and(|value| value == *number))
        {
            return index as u32;
        }
    }
    UNKNOWN_ITEM
}

/// One `<i>` per physical report row/column item, each with one `<x>` per field and, when several
/// values share the axis, the `i` of the data field that column renders. The renderer already
/// expands member/measure pairs into physical columns, so an item must not be expanded again.
#[allow(clippy::too_many_arguments)]
fn axis_item_cache(
    tag: &str,
    field_indices: &[usize],
    fields: &[CacheField],
    members: &[Vec<ModelPivotScalar>],
    labels: &[Vec<Option<String>>],
    typed: Option<&[Vec<Option<ModelPivotScalar>>]>,
    kinds: Option<&[ModelPivotRowKind]>,
    data_fields: Option<&[usize]>,
    totals: (bool, bool),
    layout: ModelPivotLayout,
) -> Result<String, IoError> {
    if field_indices.is_empty() {
        // A values-only axis has no grouping field, but its physical measure columns still need an
        // item each: without them the column names no data field and Excel shows the wrong measure.
        let Some(data_fields) = data_fields.filter(|fields| !fields.is_empty()) else { return Ok(String::new()) };
        let count = data_fields.len().min(labels.len().max(1));
        let mut out = String::new();
        for field in data_fields.iter().take(count) {
            let _ = write!(out, "<i i=\"{field}\"/>");
        }
        return Ok(format!("<{tag} count=\"{count}\">{out}</{tag}>"));
    }
    let (grand_totals, subtotals) = totals;
    let known: Vec<Vec<String>> = (0..field_indices.len())
        .map(|field| {
            let list = members
                .get(field)
                .filter(|list| !list.is_empty())
                .map(Vec::as_slice)
                .or_else(|| field_indices.get(field).and_then(|index| fields.get(*index)).map(|field| field.items.as_slice()));
            list.unwrap_or(&[]).iter().map(|member| member.label()).collect()
        })
        .collect();
    let mut out = String::new();
    let mut count = 0usize;
    let mut grand_written = false;
    let mut previous_leaf: Option<Vec<u32>> = None;
    let push = |kind: Option<&str>, indexes: &[u32], data_field: Option<usize>, out: &mut String, count: &mut usize| {
        let attribute = kind.map(|kind| format!(" t=\"{kind}\"")).unwrap_or_default();
        let data = data_field.map(|field| format!(" i=\"{field}\"")).unwrap_or_default();
        out.push_str(&format!("<i{attribute}{data}>"));
        for (position, index) in indexes.iter().enumerate() {
            if *count == 0 && position == 0 && *index == 0 {
                out.push_str("<x/>");
            } else {
                let _ = write!(out, "<x v=\"{index}\"/>");
            }
        }
        out.push_str("</i>");
        *count += 1;
    };
    for (position, row) in labels.iter().enumerate() {
        let kind = kinds.and_then(|kinds| kinds.get(position)).copied();
        if matches!(kind, Some(ModelPivotRowKind::Header | ModelPivotRowKind::Page)) {
            continue;
        }
        let first = row.first().and_then(Option::as_deref).unwrap_or("");
        // A member may itself be named `Grand Total` or `Grand Total | Amount`: a label a shared
        // item names exactly is that member, never the generated total. The generated multi-value
        // headers (`Grand Total | <measure>`) name no member, so they keep their total item.
        // Structured metadata from the renderer supersedes the label heuristic.
        let named = row.iter().enumerate().any(|(field, label)| {
            let Some(label) = label.as_deref() else { return false };
            let list = members
                .get(field)
                .filter(|list| !list.is_empty())
                .map(Vec::as_slice)
                .or_else(|| field_indices.get(field).and_then(|index| fields.get(*index)).map(|field| field.items.as_slice()));
            list.unwrap_or(&[]).iter().any(|member| member.label() == label)
        });
        let grand = match kind {
            Some(kind) => kind == ModelPivotRowKind::GrandTotal,
            None => !named && (first.eq_ignore_ascii_case("Grand Total") || first.to_ascii_lowercase().starts_with("grand total | ")),
        };
        let data_field = data_fields.and_then(|fields| fields.get(position).copied());
        if grand {
            grand_written = true;
            push(Some("grand"), &vec![0u32; field_indices.len()], data_field, &mut out, &mut count);
            continue;
        }
        // A known member of this field named "Total Energy" is data, not a subtotal; only a label
        // no shared item names and that ends in "Total" is a generated subtotal row. A leaf of any
        // axis field can carry a member name that ends in "Total"; only labels no axis member
        // names are generated subtotals.
        let named = row.iter().any(|label| label.as_deref().is_some_and(|label| known.iter().flatten().any(|member| member == label)));
        let tabular_blank_subtotal = layout == ModelPivotLayout::Tabular
            && kind.is_none()
            && subtotals
            && row
                .iter()
                .rposition(|label| label.as_deref().is_some_and(|label| !label.is_empty()))
                .is_some_and(|last| last + 1 < row.len() && row[last + 1..].iter().all(Option::is_none));
        let subtotal = match kind {
            Some(kind) => kind == ModelPivotRowKind::Subtotal,
            None => {
                tabular_blank_subtotal
                    || (subtotals
                        && !named
                        && row.iter().any(|label| {
                            label.as_deref().is_some_and(|label| {
                                let label = label.trim().to_ascii_lowercase();
                                label == "total" || label.ends_with(" total")
                            })
                        }))
            }
        };
        let mut indexes = Vec::with_capacity(field_indices.len());
        for field in 0..field_indices.len() {
            let list = members
                .get(field)
                .filter(|list| !list.is_empty())
                .map(Vec::as_slice)
                .or_else(|| field_indices.get(field).and_then(|index| fields.get(*index)).map(|field| field.items.as_slice()));
            // Structured metadata names the member itself: a `Blank` member must select the blank
            // shared item, not the text item spelled `(blank)`. Label matching is for reports that
            // carry no structured metadata.
            let typed_member = typed.and_then(|rows| rows.get(position)).and_then(|row| row.get(field)).and_then(Option::as_ref);
            if let Some(member) = typed_member {
                let index = typed_member_index(list.unwrap_or(&[]), member);
                if index == UNKNOWN_ITEM {
                    return Err(IoError::Format("the structured report names a member that is not among the pivot field's shared items".into()));
                }
                indexes.push(index);
                continue;
            }
            let label = row.get(field).and_then(Option::as_deref);
            let blank = label.is_none_or(|label| label.is_empty());
            // A generated subtotal names only the member prefix it summarizes; leading blank fields
            // need a positional placeholder so later fields keep their index, while trailing
            // placeholders are dropped below.
            if subtotal && blank {
                indexes.push(NO_ITEM);
                continue;
            }
            // Outline leaves a repeated ancestor cell blank; recover the preceding leaf's index,
            // except at the deepest field, which resolves its own member (including empty text).
            if !subtotal
                && blank
                && layout == ModelPivotLayout::Outline
                && field + 1 < field_indices.len()
                && let Some(previous) = previous_leaf.as_ref().and_then(|leaf| leaf.get(field))
            {
                indexes.push(*previous);
                continue;
            }
            let index = if subtotal {
                let label = label.unwrap_or("");
                let exact = member_index(list.unwrap_or(&[]), Some(label));
                if exact != UNKNOWN_ITEM {
                    exact
                } else {
                    total_prefix(label).map_or(UNKNOWN_ITEM, |prefix| member_index(list.unwrap_or(&[]), Some(prefix)))
                }
            } else if label.is_none() {
                // A data leaf whose cell is empty (not an omitted subtotal field or Outline
                // ancestor, handled above) selects the field's declared blank shared item.
                typed_member_index(list.unwrap_or(&[]), &ModelPivotScalar::Blank)
            } else {
                member_index(list.unwrap_or(&[]), label)
            };
            if index == UNKNOWN_ITEM {
                let message = if subtotal {
                    "the report's subtotal names a member that is not among the pivot field's shared items"
                } else {
                    "the report labels a member that is not among the pivot field's shared items"
                };
                return Err(IoError::Format(message.into()));
            }
            indexes.push(index);
        }
        if subtotal {
            while indexes.last() == Some(&NO_ITEM) {
                indexes.pop();
            }
        }
        push(if subtotal { Some("default") } else { None }, &indexes, data_field, &mut out, &mut count);
        if !subtotal && layout == ModelPivotLayout::Outline {
            previous_leaf = Some(indexes);
        }
    }
    if grand_totals && !grand_written {
        let zeros = vec![0u32; field_indices.len()];
        match data_fields {
            Some(fields) => {
                let mut seen = Vec::new();
                for field in fields {
                    if !seen.contains(field) {
                        seen.push(*field);
                        push(Some("grand"), &zeros, Some(*field), &mut out, &mut count);
                    }
                }
            }
            None => push(Some("grand"), &zeros, None, &mut out, &mut count),
        }
    }
    Ok(format!("<{tag} count=\"{count}\">{out}</{tag}>"))
}

/// A report cell's literal label; an empty text cell keeps its empty label so it can resolve a
/// declared empty-text member, while an empty cell or a missing cell has no label. Whitespace is
/// preserved for exact shared-item matching; combined-label callers trim their `|` parts.
fn report_label(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if matches!(value, Value::Empty) {
        return None;
    }
    value.to_text().ok()
}

/// Removes the physical column's ` | <measure>` suffix from a column header when several measures
/// make it part of the physical header rather than a literal member name.
fn strip_measure_suffix(label: &str, value: Option<&ModelPivotValue>) -> String {
    let Some(value) = value else { return label.to_string() };
    let best = [value.caption.trim(), value.measure.trim()]
        .into_iter()
        .filter(|suffix| !suffix.is_empty())
        .filter_map(|suffix| {
            let suffix = format!(" | {suffix}");
            label.strip_suffix(&suffix).map(|prefix| (suffix.len(), prefix))
        })
        .max_by_key(|(length, _)| *length);
    best.map_or_else(|| label.to_string(), |(_, prefix)| prefix.to_string())
}

/// Data-field index of each physical column header when the values pseudo-field is on the axis.
fn column_data_field_indices(headers: usize, values: usize, on_columns: bool) -> Vec<usize> {
    if !on_columns {
        return Vec::new();
    }
    (0..headers).map(|index| index % values.max(1)).collect()
}

/// The report cells plus the optional structure the writer uses to identify members and totals.
#[derive(Clone, Copy)]
struct ReportView<'a> {
    cells: &'a [Vec<Value>],
    rows: &'a [ModelPivotRow],
    columns: &'a [ModelPivotRow],
    header_row: Option<usize>,
    data_start: Option<usize>,
    data_col: Option<usize>,
}

fn metadata_labels(meta: &ModelPivotRow, count: usize) -> Vec<Option<String>> {
    let mut labels: Vec<Option<String>> = meta.members.iter().map(|member| member.as_ref().map(ModelPivotScalar::label)).collect();
    labels.resize(count, None);
    labels.truncate(count);
    labels
}

#[derive(Clone, Copy)]
struct ReportOffsets {
    header_row: usize,
    data_start: usize,
    data_col: usize,
}

fn report_offsets(spec: &ModelPivotSpec, report: ReportView<'_>, fields: &[CacheField], row_x: &[usize]) -> ReportOffsets {
    let default_header_row = report.header_row.unwrap_or(usize::from(!spec.column_fields.is_empty()));
    let default_data_row = default_header_row + 1;
    let compact = spec.layout == ModelPivotLayout::Compact;
    let field_labels = |index: usize, cells: &[Value]| -> Vec<Option<String>> {
        if let Some(meta) = report.rows.get(index) {
            return metadata_labels(meta, row_x.len());
        }
        if !compact {
            return (0..row_x.len()).map(|field| report_label(cells.get(field))).collect();
        }
        let Some(combined) = report_label(cells.first()) else { return vec![None; row_x.len()] };
        if row_x.len() <= 1 {
            return vec![Some(combined); row_x.len()];
        }
        let parts: Vec<&str> = combined.split('|').map(str::trim).filter(|part| !part.is_empty()).collect();
        (0..row_x.len()).map(|field| parts.get(field).map(|part| (*part).to_string())).collect()
    };
    let first_members = spec.row_members.first().map(Vec::as_slice).unwrap_or(&[]);
    let is_generated_subtotal = |label: &str| -> bool {
        total_prefix(label).is_some_and(|prefix| spec.row_members.iter().flatten().any(|member| member.label().eq_ignore_ascii_case(prefix)))
    };
    let columns_only =
        row_x.is_empty() && report.rows.is_empty() && report.columns.is_empty() && report.header_row.is_none() && report.data_start.is_none();
    let columns_only_header = columns_only.then(|| spec.filters.len().min(report.cells.len().saturating_sub(1)));
    let data_start = report.data_start.unwrap_or_else(|| {
        if !report.rows.is_empty() {
            return report
                .rows
                .iter()
                .position(|row| !matches!(row.kind, ModelPivotRowKind::Header | ModelPivotRowKind::Page))
                .unwrap_or(default_data_row.min(report.cells.len()));
        }
        if let Some(header) = columns_only_header {
            return (header + 1).min(report.cells.len());
        }
        report
            .cells
            .iter()
            .enumerate()
            .position(|(index, cells)| {
                if report.header_row == Some(index) {
                    return false;
                }
                let labels = field_labels(index, cells);
                let declared_blank_leaf = labels.first().is_some_and(Option::is_none)
                    && cells.first().is_some_and(|value| matches!(value, Value::Empty))
                    && first_members.iter().any(|member| matches!(member, ModelPivotScalar::Blank));
                if declared_blank_leaf {
                    return true;
                }
                let Some(label) = labels.into_iter().next().flatten() else { return false };
                if label.eq_ignore_ascii_case("Grand Total") {
                    return true;
                }
                if fields.iter().any(|field| field.caption == label) {
                    return false;
                }
                if first_members.is_empty() || first_members.iter().any(|member| member.label() == label) {
                    return true;
                }
                is_generated_subtotal(&label)
            })
            .unwrap_or(default_data_row.min(report.cells.len()))
    });
    let header_row = report.header_row.unwrap_or_else(|| columns_only_header.unwrap_or(data_start.saturating_sub(1)));
    let data_col = report.data_col.unwrap_or(match spec.layout {
        ModelPivotLayout::Compact => usize::from(!spec.row_fields.is_empty()),
        _ => spec.row_fields.len(),
    });
    ReportOffsets { header_row, data_start, data_col }
}

impl<'a> ReportView<'a> {
    fn cells_only(cells: &'a [Vec<Value>]) -> Self {
        ReportView { cells, rows: &[], columns: &[], header_row: None, data_start: None, data_col: None }
    }

    fn structured(report: &'a ModelPivotReport) -> Self {
        ReportView {
            cells: &report.cells,
            rows: &report.rows,
            columns: &report.columns,
            header_row: report.header_row,
            data_start: report.data_start,
            data_col: report.data_col,
        }
    }
}

#[allow(clippy::cognitive_complexity)] // One flat XML builder: splitting it hides the output order.
fn build_table_xml(spec: &ModelPivotSpec, anchor: CellRef, report: ReportView<'_>, value_formats: &[Option<u32>]) -> Result<String, IoError> {
    let (hierarchies, fields, _) = plan_fields(spec);
    let rows = report.cells.len();
    let cols = report.cells.iter().map(Vec::len).max().unwrap_or(0);
    let last_row = u32::try_from(rows.saturating_sub(1)).unwrap_or(u32::MAX);
    let last_col = u32::try_from(cols.saturating_sub(1)).unwrap_or(u32::MAX);
    let end = CellRef::new(anchor.row.saturating_add(last_row).min(MAX_ROWS - 1), anchor.col.saturating_add(last_col).min(MAX_COLS - 1));
    let location = RangeRef::new(anchor, end);
    let name = if spec.name.trim().is_empty() { format!("PivotTable{}", spec.cache_id) } else { spec.name.clone() };
    let mut s = format!(
        "{XML_DECL}<pivotTableDefinition xmlns=\"{NS_MAIN}\" name=\"{}\" cacheId=\"{}\" applyNumberFormats=\"0\" applyBorderFormats=\"0\" applyFontFormats=\"0\" applyPatternFormats=\"0\" applyAlignmentFormats=\"0\" applyWidthHeightFormats=\"1\" dataCaption=\"Values\" updatedVersion=\"8\" minRefreshableVersion=\"3\" useAutoFormatting=\"1\" itemPrintTitles=\"1\" createdVersion=\"6\" indent=\"0\"",
        esc_attr(&name),
        spec.cache_id
    );
    match spec.layout {
        ModelPivotLayout::Compact => s.push_str(" outline=\"1\" outlineData=\"1\""),
        ModelPivotLayout::Outline => s.push_str(" compact=\"0\" compactData=\"0\" outline=\"1\" outlineData=\"1\""),
        ModelPivotLayout::Tabular => s.push_str(" compact=\"0\" compactData=\"0\""),
    }
    if !spec.grand_totals {
        s.push_str(" rowGrandTotals=\"0\" colGrandTotals=\"0\"");
    }
    s.push_str(" multipleFieldFilters=\"0\">");

    // Field index → its position among the written fields (== cacheFields order).
    let field_index = |table: &str, column: &str| -> Option<usize> {
        fields
            .iter()
            .position(|f| if f.measure { f.name == format!("[Measures].[{column}]") } else { f.name == format!("[{table}].[{column}].[{column}]") })
    };
    // Axis membership is resolved once. Testing every cache field against every axis field (and
    // formatting a candidate name per comparison) made the row check quadratic in the field count.
    let row_x: Vec<usize> = spec.row_fields.iter().filter_map(|f| field_index(&f.table, &f.column)).collect();
    let col_x: Vec<usize> = spec.column_fields.iter().filter_map(|f| field_index(&f.table, &f.column)).collect();
    let row_axis: HashSet<usize> = row_x.iter().copied().collect();
    let col_axis: HashSet<usize> = col_x.iter().copied().collect();
    let page_axis: HashSet<usize> = spec.filters.iter().filter_map(|f| field_index(&f.field.table, &f.field.column)).collect();
    let offsets = report_offsets(spec, report, &fields, &row_x);
    let _ = write!(
        s,
        "<location ref=\"{}\" firstHeaderRow=\"{}\" firstDataRow=\"{}\" firstDataCol=\"{}\"",
        location.a1(),
        offsets.header_row,
        offsets.data_start,
        offsets.data_col
    );
    if !spec.filters.is_empty() {
        let _ = write!(s, " rowPageCount=\"{}\" colPageCount=\"1\"", spec.filters.len());
    }
    s.push_str("/>");
    let _ = write!(s, "<pivotFields count=\"{}\">", fields.len());
    for (i, f) in fields.iter().enumerate() {
        let row = row_axis.contains(&i);
        let col = col_axis.contains(&i);
        let page = page_axis.contains(&i);
        s.push_str("<pivotField");
        if row {
            s.push_str(" axis=\"axisRow\"");
        } else if col {
            s.push_str(" axis=\"axisCol\"");
        } else if page {
            s.push_str(" axis=\"axisPage\"");
        }
        if f.measure {
            s.push_str(" dataField=\"1\"");
        }
        // Excel refuses a package whose row/column fields are not marked as fully drilled:
        // `allDrilled="1"` on every axis field, row and column alike (verified by Excel bisect).
        if row || col {
            s.push_str(" allDrilled=\"1\"");
        }
        match spec.layout {
            ModelPivotLayout::Compact => {}
            ModelPivotLayout::Outline => s.push_str(" compact=\"0\""),
            ModelPivotLayout::Tabular => s.push_str(" compact=\"0\" outline=\"0\""),
        }
        s.push_str(" showAll=\"0\"");
        let subtotal = if row {
            spec.row_subtotals
        } else if col {
            spec.column_subtotals
        } else {
            false
        };
        if !subtotal {
            s.push_str(" defaultSubtotal=\"0\"");
        }
        if !spec.subtotal_top {
            s.push_str(" subtotalTop=\"0\"");
        }
        // `(All)` is a single page field too: it selects no item explicitly, so only a list with
        // two or more members is a multi-select field.
        if page && f.allowed.as_ref().is_some_and(|a| a.len() > 1) {
            s.push_str(" multipleItemSelectionAllowed=\"1\"");
        }
        // An axis field lists its members here (Excel indexes `<rowItems>`/`<colItems>` into this
        // list); a filtered field lists the members it keeps (a single value is named by its
        // `<pageField>`).
        let shown: &[ModelPivotScalar] = if page { f.allowed.as_deref().unwrap_or(&[]) } else { f.items.as_slice() };
        if (page && shown.len() < 2) || (!page && shown.is_empty()) {
            s.push_str("/>");
        } else {
            s.push('>');
            let _ = write!(s, "<items count=\"{}\">", shown.len());
            for i in 0..shown.len() {
                let _ = write!(s, "<item x=\"{i}\"/>");
            }
            s.push_str("</items></pivotField>");
        }
    }
    s.push_str("</pivotFields>");

    // A compact report shows every row field in one combined label; structured report metadata is
    // exact even when a compact report omits ancestors.
    let compact = spec.layout == ModelPivotLayout::Compact;
    let field_labels = |index: usize, cells: &[Value]| -> Vec<Option<String>> {
        if let Some(meta) = report.rows.get(index) {
            return metadata_labels(meta, row_x.len());
        }
        if !compact {
            return (0..row_x.len()).map(|field| report_label(cells.get(field))).collect();
        }
        let Some(combined) = report_label(cells.first()) else { return vec![None; row_x.len()] };
        if row_x.len() <= 1 {
            return vec![Some(combined); row_x.len()];
        }
        let parts: Vec<&str> = combined.split('|').map(str::trim).filter(|part| !part.is_empty()).collect();
        (0..row_x.len()).map(|field| parts.get(field).map(|part| (*part).to_string())).collect()
    };
    let data_start = offsets.data_start;
    let header_row = offsets.header_row;
    let row_labels: Vec<Vec<Option<String>>> =
        (data_start..report.cells.len()).filter_map(|index| report.cells.get(index).map(|cells| field_labels(index, cells))).collect();
    let row_kinds: Option<Vec<ModelPivotRowKind>> =
        (!report.rows.is_empty()).then(|| report.rows.iter().skip(data_start).map(|row| row.kind).collect());
    let row_typed: Option<Vec<Vec<Option<ModelPivotScalar>>>> =
        (!report.rows.is_empty()).then(|| report.rows.iter().skip(data_start).map(|row| row.members.clone()).collect());
    let col_labels: Vec<Vec<Option<String>>> = if !report.columns.is_empty() {
        report.columns.iter().map(|meta| metadata_labels(meta, col_x.len())).collect()
    } else {
        report
            .cells
            .get(header_row)
            .map(|header| {
                header
                    .iter()
                    .skip(offsets.data_col)
                    .enumerate()
                    .map(|(column, cell)| {
                        let value = (spec.values.len() > 1).then(|| &spec.values[column % spec.values.len()]);
                        let label = report_label(Some(cell)).map(|label| strip_measure_suffix(&label, value));
                        vec![label; col_x.len()]
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let col_kinds: Option<Vec<ModelPivotRowKind>> = (!report.columns.is_empty()).then(|| report.columns.iter().map(|row| row.kind).collect());
    let col_typed: Option<Vec<Vec<Option<ModelPivotScalar>>>> =
        (!report.columns.is_empty()).then(|| report.columns.iter().map(|row| row.members.clone()).collect());
    let values_on_columns = spec.values.len() > 1;
    let axis_xml = |tag: &str, list: &[usize], values: bool| -> String {
        let n = list.len() + usize::from(values);
        if n == 0 {
            return String::new();
        }
        let mut out = format!("<{tag} count=\"{n}\">");
        for i in list {
            let _ = write!(out, "<field x=\"{i}\"/>");
        }
        if values {
            out.push_str("<field x=\"-2\"/>");
        }
        let _ = write!(out, "</{tag}>");
        out
    };
    s.push_str(&axis_xml("rowFields", &row_x, false));
    s.push_str(&axis_item_cache(
        "rowItems",
        &row_x,
        &fields,
        &spec.row_members,
        &row_labels,
        row_typed.as_deref(),
        row_kinds.as_deref(),
        None,
        (spec.grand_totals, spec.row_subtotals),
        spec.layout,
    )?);
    s.push_str(&axis_xml("colFields", &col_x, values_on_columns));
    // The renderer lays headers out as one physical column per member/measure pair: the data field
    // cycles through the values in that order, and each column gets exactly one item.
    let column_data_fields = column_data_field_indices(col_labels.len(), spec.values.len(), values_on_columns);
    s.push_str(&axis_item_cache(
        "colItems",
        &col_x,
        &fields,
        &spec.column_members,
        &col_labels,
        col_typed.as_deref(),
        col_kinds.as_deref(),
        Some(&column_data_fields),
        (spec.grand_totals, spec.column_subtotals),
        spec.layout,
    )?);

    if !spec.filters.is_empty() {
        let _ = write!(s, "<pageFields count=\"{}\">", spec.filters.len());
        for filter in &spec.filters {
            let Some(idx) = field_index(&filter.field.table, &filter.field.column) else { continue };
            let hier = fields.get(idx).map(|f| f.hierarchy).unwrap_or(0);
            let allowed = fields.get(idx).and_then(|f| f.allowed.clone()).unwrap_or_default();
            let single = if allowed.len() == 1 { allowed.first().cloned() } else { None };
            let _ = write!(s, "<pageField fld=\"{idx}\" hier=\"{hier}\"");
            match &single {
                Some(v) => {
                    // No `item` attribute: the member is named by `name`, as Excel writes it. An
                    // `item` index would point into `<items>`, which a single-value filter has none of.
                    // The value is escaped once, when the member string is written as an
                    // attribute; escaping it here too wrote `&amp;amp;` for a literal `&`.
                    let member = format!("[{}].[{}].&[{}]", filter.field.table, filter.field.column, esc_scalar(v));
                    let _ = write!(s, " name=\"{}\" cap=\"{}\"", esc_attr(&member), esc_attr(&v.label()));
                }
                None => {
                    let member = format!("[{}].[{}].[All]", filter.field.table, filter.field.column);
                    let _ = write!(s, " name=\"{}\" cap=\"All\"", esc_attr(&member));
                }
            }
            s.push_str("/>");
        }
        s.push_str("</pageFields>");
    }

    if !spec.values.is_empty() {
        let _ = write!(s, "<dataFields count=\"{}\">", spec.values.len());
        for (value_index, value) in spec.values.iter().enumerate() {
            if let Some(idx) = field_index("", &value.measure) {
                let caption = if value.caption.trim().is_empty() { &value.measure } else { &value.caption };
                if let Some(format_id) = value_formats.get(value_index).and_then(|id| *id) {
                    let _ = write!(
                        s,
                        "<dataField name=\"{}\" fld=\"{idx}\" subtotal=\"count\" baseField=\"0\" baseItem=\"0\" numFmtId=\"{format_id}\"/>",
                        esc_attr(caption)
                    );
                } else {
                    let _ = write!(s, "<dataField name=\"{}\" fld=\"{idx}\" subtotal=\"count\" baseField=\"0\" baseItem=\"0\"/>", esc_attr(caption));
                }
            }
        }
        s.push_str("</dataFields>");
    }

    let _ = write!(s, "<pivotHierarchies count=\"{}\">", hierarchies.len());
    for h in &hierarchies {
        match &h.column {
            Some(_) => s.push_str("<pivotHierarchy dragToData=\"1\"/>"),
            None => s.push_str("<pivotHierarchy dragToRow=\"0\" dragToCol=\"0\" dragToPage=\"0\" dragToData=\"1\"/>"),
        }
    }
    s.push_str("</pivotHierarchies>");
    let style = spec.style.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "PivotStyleLight16".to_string());
    let _ = write!(
        s,
        "<pivotTableStyleInfo name=\"{}\" showRowHeaders=\"1\" showColHeaders=\"1\" showRowStripes=\"0\" showColStripes=\"0\" showLastColumn=\"1\"/>",
        esc_attr(&style)
    );
    let usages = |tag: &str, usage: &str, list: &[usize], values: bool| -> String {
        let n = list.len() + usize::from(values);
        if n == 0 {
            return String::new();
        }
        let mut out = format!("<{tag} count=\"{n}\">");
        for i in list {
            let hier = fields.get(*i).map(|f| f.hierarchy).unwrap_or(0);
            let _ = write!(out, "<{usage} hierarchyUsage=\"{hier}\"/>");
        }
        if values {
            let _ = write!(out, "<{usage} hierarchyUsage=\"-2\"/>");
        }
        let _ = write!(out, "</{tag}>");
        out
    };
    s.push_str(&usages("rowHierarchiesUsage", "rowHierarchyUsage", &row_x, false));
    s.push_str(&usages("colHierarchiesUsage", "colHierarchyUsage", &col_x, values_on_columns));
    s.push_str("</pivotTableDefinition>");
    Ok(s)
}

// ---------------------------------------------------------------- attaching to a workbook

fn rel_uri(kind: &str) -> String {
    format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}")
}

/// The workbook's pass-through content, created (empty) when the workbook has none yet.
fn preserved(wb: &mut Workbook) -> &mut Preserved {
    Arc::make_mut(wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default())))
}

/// The kept part named `name` and its owner: workbook content or a sheet's own preserved parts.
/// A save puts PivotTable definitions on their owning sheets, so an update must find them there.
fn preserved_part<'a>(wb: &'a Workbook, name: &str) -> Option<&'a PreservedPart> {
    if let Some(part) = wb.preserved.as_deref().and_then(|p| p.parts.iter().find(|q| q.name.eq_ignore_ascii_case(name))) {
        return Some(part);
    }
    wb.sheets.iter().find_map(|sheet| sheet.preserved.as_deref().and_then(|p| p.parts.iter().find(|q| q.name.eq_ignore_ascii_case(name))))
}

/// The sheet that owns `name`, when the part lives in a sheet's kept content.
fn owner_sheet(wb: &Workbook, name: &str) -> Option<usize> {
    wb.sheets
        .iter()
        .position(|sheet| sheet.preserved.as_deref().is_some_and(|preserved| preserved.parts.iter().any(|part| part.name.eq_ignore_ascii_case(name))))
}

/// Moves a kept part from one sheet's content to another's. A pivot applied to a different sheet
/// must move its definition with its relationship; leaving it on the old sheet loses it when that
/// sheet is deleted and leaves the new sheet's relationship pointing at a part it does not own.
fn move_part_to_sheet(wb: &mut Workbook, name: &str, from: usize, to: usize) {
    let Some(part) = wb.sheet_mut(from).and_then(|sheet| {
        let preserved = sheet.preserved.as_mut().map(Arc::make_mut)?;
        let index = preserved.parts.iter().position(|part| part.name.eq_ignore_ascii_case(name))?;
        Some(preserved.parts.remove(index))
    }) else {
        return;
    };
    let Some(sheet) = wb.sheet_mut(to) else { return };
    let preserved = Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default())));
    preserved.parts.retain(|part| !part.name.eq_ignore_ascii_case(name));
    preserved.parts.push(part);
}

fn preserved_part_mut<'a>(wb: &'a mut Workbook, name: &str) -> Option<&'a mut PreservedPart> {
    if let Some(p) = wb.preserved.as_mut().map(Arc::make_mut)
        && let Some(index) = p.parts.iter().position(|q| q.name.eq_ignore_ascii_case(name))
    {
        return Some(&mut p.parts[index]);
    }
    for sheet in &mut wb.sheets {
        let sheet = Arc::make_mut(sheet);
        if let Some(p) = sheet.preserved.as_mut().map(Arc::make_mut)
            && let Some(index) = p.parts.iter().position(|q| q.name.eq_ignore_ascii_case(name))
        {
            return Some(&mut p.parts[index]);
        }
    }
    None
}

/// A relationship id that no kept relationship of `p` uses. The writer reassigns every id, so it
/// only has to be unique here.
fn fresh_rel_id(p: &Preserved) -> String {
    let mut n = 1usize;
    loop {
        let id = format!("gcRel{n}");
        if !p.rels.iter().any(|r| r.id == id) {
            return id;
        }
        n = n.saturating_add(1);
    }
}

/// The distinct non-external Data Model targets the workbook's `powerPivotData` relationships
/// declare, compared case-insensitively.
fn declared_model_parts(p: &Preserved) -> Vec<String> {
    let ty = rel_uri(REL_MODEL);
    let mut parts: Vec<String> = Vec::new();
    for rel in p.rels.iter().filter(|rel| !rel.external && rel.rel_type == ty) {
        if !parts.iter().any(|part| part.eq_ignore_ascii_case(&rel.target)) {
            parts.push(rel.target.clone());
        }
    }
    parts
}

/// The relationship of `kind` to `target`, adding it when the workbook has none.
fn ensure_rel(p: &mut Preserved, kind: &str, target: &str) -> String {
    let ty = rel_uri(kind);
    if let Some(r) = p.rels.iter().find(|r| r.rel_type == ty && r.target.eq_ignore_ascii_case(target)) {
        return r.id.clone();
    }
    let id = fresh_rel_id(p);
    p.rels.push(PreservedRel { id: id.clone(), rel_type: ty, target: target.to_string(), external: false });
    id
}

/// A part name in `dir` that no kept part of any owner uses. A saturated id cannot produce a new
/// name, so it fails rather than regenerating the same taken name forever.
fn fresh_part_name(taken: &std::collections::HashSet<String>, dir: &str, stem: &str, ext: &str, start: u32) -> Result<String, IoError> {
    let mut n = start.max(1);
    loop {
        let name = format!("{dir}/{stem}{n}{ext}");
        if !taken.contains(&name.to_ascii_lowercase()) {
            return Ok(name);
        }
        n = n.checked_add(1).ok_or_else(|| IoError::Format(format!("no free pivot part name after {stem}{n}{ext}")))?;
    }
}

/// Every part name the workbook keeps, on the workbook or on a sheet, lower-cased.
fn kept_part_names(wb: &Workbook, staged: &Preserved) -> std::collections::HashSet<String> {
    let mut names: std::collections::HashSet<String> = staged.parts.iter().map(|part| part.name.to_ascii_lowercase()).collect();
    for sheet in &wb.sheets {
        if let Some(preserved) = sheet.preserved.as_deref() {
            names.extend(preserved.parts.iter().map(|part| part.name.to_ascii_lowercase()));
        }
    }
    names
}

fn append_xml_before(xml: &mut String, close: &str, insert: &str) -> bool {
    match xml.rfind(close) {
        Some(pos) => {
            xml.insert_str(pos, insert);
            true
        }
        None => false,
    }
}

fn model_connection_xml(id: u32) -> String {
    // Declare the default namespace on the connection itself: the connections part it is inserted
    // into may use a namespace prefix (`<s:connections>`), and an unprefixed child would otherwise
    // land in no namespace.
    format!(
        "<connection id=\"{id}\" keepAlive=\"1\" name=\"{MODEL_CONNECTION_NAME}\" description=\"Data Model\" type=\"5\" refreshedVersion=\"8\" minRefreshableVersion=\"5\" background=\"1\" xmlns=\"{NS_MAIN}\"><dbPr connection=\"Data Model Connection\" command=\"Model\" commandType=\"1\"/><olapPr sendLocale=\"1\" rowDrillCount=\"1000\"/><extLst><ext uri=\"{{DE250136-89BD-433C-8126-D09CA5730AF9}}\" xmlns:x15=\"{NS_X15}\"><x15:connection id=\"\" model=\"1\"/></ext></extLst></connection>"
    )
}

/// Whether one `<connection>` element declares the workbook's Data Model: the same rule the reader
/// applies to a cache's `connectionId`, so a connection the writer reuses is one the reader accepts.
fn is_model_connection(connection: &El) -> bool {
    let x15_model = connection
        .child("extLst")
        .is_some_and(|list| list.kids("ext").filter_map(|ext| ext.child("connection")).any(|connection| connection.flag("model", false)));
    let dbpr_model = connection.attr("type") == Some("5") && connection.child("dbPr").and_then(|dbpr| dbpr.attr("command")) == Some("Model");
    x15_model || dbpr_model
}

/// The model connection of a `xl/connections.xml` part and every connection id it declares.
///
/// A connection merely *named* `ThisWorkbookDataModel` is not the model connection: reusing it
/// would write a cache whose `connectionId` the reader rejects. The parser also sees attributes a
/// text scan misses (single-quoted values, namespace prefixes).
fn model_connection(xml: &str) -> (Option<u32>, std::collections::BTreeSet<u32>) {
    let Ok(root) = crate::xml::parse(xml.as_bytes()) else { return (None, std::collections::BTreeSet::new()) };
    let mut ids = std::collections::BTreeSet::new();
    let mut models = Vec::new();
    for connection in root.kids("connection") {
        let Some(id) = connection.attr_u32("id") else { continue };
        ids.insert(id);
        if is_model_connection(connection) {
            models.push((id, connection.attr("name") == Some(MODEL_CONNECTION_NAME)));
        }
    }
    let preferred = models.iter().find(|(_, named)| *named).or(models.first()).map(|(id, _)| *id);
    (preferred, ids)
}

/// The workbook's connections part name: the target of its `connections` relationship, or the
/// canonical name when no relationship names one.
fn connections_part_name(p: &Preserved) -> String {
    p.rels
        .iter()
        .find(|r| !r.external && r.rel_type == rel_uri(REL_CONNECTIONS))
        .map(|r| r.target.clone())
        .unwrap_or_else(|| "xl/connections.xml".to_string())
}

/// The workbook's kept connections part, resolved through its relationship so a workbook that
/// names `xl/connections2.xml` is read and patched there instead of at a second canonical part.
fn connections_part(p: &Preserved) -> Option<&PreservedPart> {
    let name = connections_part_name(p);
    p.parts.iter().find(|q| q.name.eq_ignore_ascii_case(&name))
}

/// Inserts `insert` just before the matching end tag of the document's root element, keeping the
/// original namespace prefix and formatting; an empty root (`<connections/>`) is expanded. `None`
/// when the XML is malformed, its root is not `root_name`, or it has no closing tag.
fn insert_in_root(xml: &str, root_name: &str, insert: &str) -> Option<String> {
    // quick-xml's slice reader skips a leading UTF-8 BOM before counting positions, so parse and
    // slice the same BOM-free body and restore the BOM on the patched result.
    let (bom, body) = match xml.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", xml),
    };
    let mut reader = Reader::from_str(body);
    let mut offset = 0usize;
    let mut depth = 0usize;
    loop {
        let event = reader.read_event().ok()?;
        let end = usize::try_from(reader.buffer_position()).ok()?;
        let start = offset;
        offset = end;
        match event {
            Event::Eof => return None,
            Event::Start(tag) => {
                if depth == 0 && tag.name().as_ref().rsplit(':').next() != Some(root_name) {
                    return None;
                }
                depth = depth.saturating_add(1);
            }
            Event::Empty(tag) => {
                if depth == 0 {
                    if tag.name().as_ref().rsplit(':').next() != Some(root_name) {
                        return None;
                    }
                    let raw = body.get(start..end)?;
                    let open = raw.strip_suffix("/>")?.trim_end();
                    let name = tag.name().as_ref().to_string();
                    let replacement = format!("{open}>{insert}</{name}>");
                    let mut patched = String::with_capacity(body.len() + replacement.len());
                    patched.push_str(body.get(..start)?);
                    patched.push_str(&replacement);
                    patched.push_str(body.get(end..)?);
                    return Some(format!("{bom}{patched}"));
                }
            }
            Event::End(_) => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                if depth == 0 {
                    let mut patched = String::with_capacity(body.len() + insert.len());
                    patched.push_str(body.get(..start)?);
                    patched.push_str(insert);
                    patched.push_str(body.get(start..)?);
                    return Some(format!("{bom}{patched}"));
                }
            }
            _ => {}
        }
    }
}

/// Makes sure the workbook's connections part declares the model connection; returns the `id` it
/// has there (the cache must point at it). A kept part that cannot be patched must fail, or the
/// cache would name a connection the package does not declare.
fn ensure_connections(p: &mut Preserved, connection_id: u32) -> Result<u32, IoError> {
    let part_name = connections_part_name(p);
    if let Some(part) = p.parts.iter_mut().find(|q| q.name.eq_ignore_ascii_case(&part_name)) {
        let text = String::from_utf8_lossy(&part.data).into_owned();
        let (model, ids) = model_connection(&text);
        if let Some(id) = model {
            return Ok(id);
        }
        // No connection declares the model. The requested id may already name a non-model
        // connection: appending a second `<connection id="1">` would make the cache's id ambiguous,
        // so allocate an unused one and write a connection the reader classifies as the model.
        let mut wanted = connection_id.max(1);
        while ids.contains(&wanted) {
            wanted = wanted.checked_add(1).ok_or_else(|| IoError::Format("no free connection id".into()))?;
        }
        if let Some(patched) = insert_in_root(&text, "connections", &model_connection_xml(wanted)) {
            part.data = Arc::from(patched.into_bytes());
            return Ok(wanted);
        }
        return Err(IoError::Format(format!("{part_name} has no closing tag for the model connection")));
    }
    let wanted = connection_id.max(1);
    let xml = format!("{XML_DECL}<connections xmlns=\"{NS_MAIN}\">{}</connections>", model_connection_xml(wanted));
    p.parts.push(PreservedPart {
        name: part_name,
        content_type: CT_CONNECTIONS.to_string(),
        data: Arc::from(xml.into_bytes()),
        ..Default::default()
    });
    Ok(wanted)
}

/// Fills the tables without a connection name from the workbook's kept `xl/connections.xml`: Excel
/// names a worksheet connection `WorksheetConnection_<file>!<Table>`, and `<x15:modelTable>` must
/// carry that name or Excel loads the package but never shows the PivotTable.
fn resolve_connections(p: &Preserved, spec: &ModelPivotSpec) -> ModelPivotSpec {
    if spec.tables.iter().all(|t| !t.connection.trim().is_empty()) {
        return spec.clone();
    }
    let Some(part) = connections_part(p) else { return spec.clone() };
    // Read the names through the XML parser: `Data &amp; Ops!Sales` is the connection named
    // `Data & Ops!Sales`, which `esc_attr` encodes once when it writes the model extension.
    let Ok(root) = crate::xml::parse(&part.data) else { return spec.clone() };
    let names: Vec<String> = root.kids("connection").filter_map(|connection| connection.attr("name").map(str::to_string)).collect();
    let mut out = spec.clone();
    for table in &mut out.tables {
        if !table.connection.trim().is_empty() {
            continue;
        }
        let suffix = format!("!{}", table.name);
        if let Some(name) = names.iter().find(|n| n.ends_with(&suffix)) {
            table.connection = name.clone();
        }
    }
    out
}

/// The workbook's `x15:dataModel` extension, or `None` when it cannot be written faithfully.
///
/// Excel refuses a package whose `<x15:modelTable>` has an empty `connection` attribute (observed
/// by bisecting opens of the same package with and without the attribute), so a table without a
/// usable connection name gets no `connection` attribute at all, and a spec with no usable name
/// anywhere gets no extension at all — which Excel accepts.
fn data_model_ext(spec: &ModelPivotSpec) -> Option<String> {
    if !spec.tables.iter().any(|t| !t.connection.trim().is_empty()) {
        return None;
    }
    let mut s = format!("<ext uri=\"{EXT_DATA_MODEL}\" xmlns:x15=\"{NS_X15}\"><x15:dataModel><x15:modelTables>");
    for table in &spec.tables {
        let hash = fnv1a(&table.name);
        let mut attrs = format!("id=\"{}_{hash:016x}\" name=\"{}\"", esc_attr(&table.name), esc_attr(&table.name));
        if !table.connection.trim().is_empty() {
            let _ = write!(attrs, " connection=\"{}\"", esc_attr(&table.connection));
        }
        let _ = write!(s, "<x15:modelTable {attrs}/>");
    }
    s.push_str("</x15:modelTables>");
    if !spec.relationships.is_empty() {
        s.push_str("<x15:modelRelationships>");
        for rel in &spec.relationships {
            let _ = write!(
                s,
                "<x15:modelRelationship fromTable=\"{}\" fromColumn=\"{}\" toTable=\"{}\" toColumn=\"{}\"/>",
                esc_attr(&rel.from_table),
                esc_attr(&rel.from_column),
                esc_attr(&rel.to_table),
                esc_attr(&rel.to_column)
            );
        }
        s.push_str("</x15:modelRelationships>");
    }
    s.push_str("</x15:dataModel></ext>");
    Some(s)
}

fn fnv1a(s: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

/// The `(cacheId, relationship id)` of one kept `<pivotCache>` registration.
fn cache_registration(xml: &str) -> Option<(u32, String)> {
    let root = crate::xml::parse(xml.as_bytes()).ok()?;
    let cache = if root.name.eq_ignore_ascii_case("pivotCache") {
        &root
    } else if root.name.eq_ignore_ascii_case("pivotCaches") {
        root.kids("pivotCache").next()?
    } else {
        return None;
    };
    let cache_id = cache.attr_u32("cacheId")?;
    let rid = cache.attr("r:id").or_else(|| cache.attr("id"))?;
    Some((cache_id, rid.to_string()))
}

/// Adds `cacheId`/`r:id` to the workbook's `<pivotCaches>`, creating the element when absent.
fn add_pivot_cache(p: &mut Preserved, cache_id: u32, rid: &str) -> Result<(), IoError> {
    // `cacheId="0"` is not a valid pivot cache id: the first cache is 1.
    let cache_id = cache_id.max(1);
    let child = format!("<pivotCache cacheId=\"{cache_id}\" r:id=\"{}\"/>", esc_attr(rid));
    // A reopened workbook keeps one registration element per cache under the `pivotCache` slot;
    // the writer merges that shape with the model-file writer's single wrapper. Both count when
    // checking whether the id is already registered.
    for element in p.elements.iter().filter(|element| element.slot == "pivotCache") {
        if let Some((id, existing)) = cache_registration(&element.xml)
            && id == cache_id
        {
            if existing == rid {
                return Ok(());
            }
            return Err(IoError::Format(format!("cache id {cache_id} already names another pivot cache")));
        }
    }
    if let Some(element) = p.elements.iter_mut().find(|e| e.slot == SLOT_PIVOT_CACHES) {
        let taken = element.xml.match_indices("<pivotCache").find_map(|(at, _)| {
            let end = element.xml.get(at..)?.find("/>").map(|end| at + end + 2)?;
            let tag = element.xml.get(at..end)?;
            tag.contains(&format!("cacheId=\"{cache_id}\"")).then(|| tag.to_string())
        });
        if let Some(tag) = taken {
            // The same id may name the same cache again (a field-list reapply), but never a
            // different cache: the pivot would then point at another table's definitions
            // (CodeRabbit, #3422).
            if tag.contains(&format!("r:id=\"{}\"", esc_attr(rid))) {
                return Ok(());
            }
            return Err(IoError::Format(format!("cache id {cache_id} already names another pivot cache")));
        }
        if !append_xml_before(&mut element.xml, "</pivotCaches>", &child) {
            return Err(IoError::Xml("the workbook's kept <pivotCaches> element is not closed".into()));
        }
        return Ok(());
    }
    p.elements.push(PreservedXml { slot: SLOT_PIVOT_CACHES.to_string(), xml: format!("<pivotCaches xmlns:r=\"{NS_REL}\">{child}</pivotCaches>") });
    Ok(())
}

/// Keeps the workbook's `x15:dataModel` declaration in step with `spec` (tables and relationships).
fn set_data_model_ext(p: &mut Preserved, spec: &ModelPivotSpec) {
    // No table names a connection: leave whatever the file already declares alone and write none
    // of our own (an extension with empty connection attributes is refused by Excel).
    let Some(xml) = data_model_ext(spec) else { return };
    match p.elements.iter_mut().find(|e| e.slot == "ext" && e.xml.contains("x15:dataModel")) {
        Some(element) => element.xml = xml,
        None => p.elements.push(PreservedXml { slot: "ext".to_string(), xml }),
    }
}

/// The sheet's relationship to its PivotTable definition part.
fn attach_sheet_rel(wb: &mut Workbook, sheet_index: usize, table_part: &str) -> Result<(), IoError> {
    let sheet = wb.sheet_mut(sheet_index).ok_or_else(|| IoError::Format("missing worksheet".into()))?;
    let p = Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default())));
    let ty = rel_uri(REL_PIVOT_TABLE);
    if p.rels.iter().any(|r| r.rel_type == ty && r.target.eq_ignore_ascii_case(table_part)) {
        return Ok(());
    }
    let id = fresh_rel_id(p);
    p.rels.push(PreservedRel { id, rel_type: ty, target: table_part.to_string(), external: false });
    Ok(())
}

/// A PivotTable the workbook already keeps under the name a new spec wants to use.
enum ExistingPivot {
    /// Its definition part, cache part and cache id can be written over in place.
    Usable { table_part: String, cache_part: String, cache_id: u32 },
    /// A part with the name exists, but its cache part is missing or its relationships no longer
    /// name one: it cannot be updated faithfully, so it is removed and the pivot is recreated.
    Stale { table_part: String },
}

/// The `<pivotCache>` registrations the workbook keeps: `cacheId` and the relationship id it
/// names. A reopened workbook keeps one `pivotCache` slot per registration; the model-file writer
/// keeps one `pivotCaches` wrapper, so both shapes count.
fn pivot_cache_registrations(p: &Preserved) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for element in p.elements.iter().filter(|element| element.slot == "pivotCache" || element.slot == SLOT_PIVOT_CACHES) {
        let Ok(x) = crate::xml::parse(element.xml.as_bytes()) else { continue };
        let entries: Vec<&El> = if x.name == "pivotCaches" { x.kids("pivotCache").collect() } else { vec![&x] };
        for cache in entries {
            if let (Some(id), Some(rid)) = (cache.attr_u32("cacheId"), cache.attr("r:id").or_else(|| cache.attr("id"))) {
                out.push((id, rid.to_string()));
            }
        }
    }
    out
}

/// The kept cache part a `cacheId` registers, when the registration and its relationship still
/// resolve to a part the workbook keeps.
fn registered_cache_part(p: &Preserved, cache_id: u32) -> Option<String> {
    let rid = pivot_cache_registrations(p).into_iter().find(|(id, _)| *id == cache_id)?.1;
    let target = p.rels.iter().find(|r| r.id == rid && !r.external)?.target.clone();
    p.parts.iter().find(|part| part.name.eq_ignore_ascii_case(&target)).map(|part| part.name.clone())
}

/// Whether a PivotTable definition other than `table_part` uses the cache (by relationship) or its
/// `cacheId`: rewriting a shared cache in place would change another definition's field order.
fn cache_shared(wb: &Workbook, table_part: &str, cache_part: &str, cache_id: Option<u32>) -> bool {
    let ty = rel_uri(REL_PIVOT_CACHE);
    pivot_parts(wb).into_iter().any(|part| {
        if part.name.eq_ignore_ascii_case(table_part) {
            return false;
        }
        part.rels.iter().any(|r| !r.external && r.rel_type == ty && r.target.eq_ignore_ascii_case(cache_part))
            || cache_id.is_some_and(|id| crate::xml::parse(&part.data).is_ok_and(|root| root.attr_u32("cacheId") == Some(id)))
    })
}

/// The first `cacheId` registered for a workbook cache part through one of its relationships.
fn registered_cache_id(p: &Preserved, cache_part: &str) -> Option<u32> {
    let registrations = pivot_cache_registrations(p);
    p.rels
        .iter()
        .filter(|r| !r.external && r.rel_type == rel_uri(REL_PIVOT_CACHE) && r.target.eq_ignore_ascii_case(cache_part))
        .find_map(|rel| registrations.iter().find(|(_, rid)| rid == &rel.id).map(|(id, _)| *id))
}

/// The cache part a stale definition names, with its registered `cacheId` when one exists.
fn stale_pivot_cache(wb: &Workbook, table_part: &str) -> Option<(String, Option<u32>)> {
    let cache_part = preserved_part(wb, table_part)
        .and_then(|part| part.rels.iter().find(|r| !r.external && r.rel_type == rel_uri(REL_PIVOT_CACHE)))
        .map(|r| r.target.clone())?;
    let cache_id = wb.preserved.as_deref().and_then(|p| registered_cache_id(p, &cache_part));
    Some((cache_part, cache_id))
}

/// A `cacheId` no registration uses: the preferred id when free, otherwise the highest id plus one,
/// or any lower free id when the highest id is saturated.
fn allocate_cache_id(p: Option<&Preserved>, preferred: u32) -> Result<u32, IoError> {
    let used: std::collections::HashSet<u32> = p.map(|p| pivot_cache_registrations(p).into_iter().map(|(id, _)| id).collect()).unwrap_or_default();
    let preferred = preferred.max(1);
    if !used.contains(&preferred) {
        return Ok(preferred);
    }
    if let Some(next) = used.iter().copied().max().and_then(|highest| highest.checked_add(1)) {
        return Ok(next);
    }
    let mut candidate = 1u32;
    loop {
        if !used.contains(&candidate) {
            return Ok(candidate);
        }
        candidate = candidate.checked_add(1).ok_or_else(|| IoError::Format("no free pivot cache id".into()))?;
    }
}

/// Every PivotTable definition the workbook or one of its sheets keeps. A save puts definitions
/// on their owning sheets, so a workbook-only lookup misses reopened pivots.
fn pivot_parts(wb: &Workbook) -> Vec<&PreservedPart> {
    let mut out: Vec<&PreservedPart> = Vec::new();
    if let Some(p) = wb.preserved.as_deref() {
        out.extend(p.parts.iter().filter(|part| is_pivot_part(part)));
    }
    for sheet in &wb.sheets {
        if let Some(p) = sheet.preserved.as_deref() {
            out.extend(p.parts.iter().filter(|part| is_pivot_part(part)));
        }
    }
    out
}

fn is_pivot_part(part: &PreservedPart) -> bool {
    let lower = part.name.to_ascii_lowercase();
    part.content_type.eq_ignore_ascii_case(CT_PIVOT_TABLE) || (lower.starts_with("xl/pivottables/") && lower.ends_with(".xml"))
}

/// The PivotTable definition part named `name` and the cache it uses, recovered from the part's
/// own `pivotCacheDefinition` relationship.
fn existing_pivot(wb: &Workbook, name: &str) -> Option<ExistingPivot> {
    // A reopened workbook keeps PivotTable definitions on the sheets that own them, so the lookup
    // must see workbook-owned and sheet-owned parts alike (CodeRabbit, #3422).
    let part = pivot_parts(wb).into_iter().find(|part| {
        crate::xml::parse(&part.data)
            .is_ok_and(|root| root.name == "pivotTableDefinition" && root.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(name)))
    })?;
    let usable = (|| {
        let root = crate::xml::parse(&part.data).ok()?;
        let cache_id = root.attr_u32("cacheId").filter(|id| *id > 0)?;
        let preserved = wb.preserved.as_deref()?;
        // A PivotTable can name its cache only by the workbook's `cacheId`; the registration is
        // then the only link to the part, and without it an in-place update looks impossible.
        let cache = match part.rels.iter().find(|r| !r.external && r.rel_type == rel_uri(REL_PIVOT_CACHE)) {
            Some(rel) => preserved.parts.iter().find(|q| q.name.eq_ignore_ascii_case(&rel.target))?,
            None => {
                let name = registered_cache_part(preserved, cache_id)?;
                preserved.parts.iter().find(|q| q.name.eq_ignore_ascii_case(&name))?
            }
        };
        Some((cache.name.clone(), cache_id))
    })();
    match usable {
        Some((cache_part, cache_id)) => Some(ExistingPivot::Usable { table_part: part.name.clone(), cache_part, cache_id }),
        None => Some(ExistingPivot::Stale { table_part: part.name.clone() }),
    }
}

/// Drops a PivotTable definition part that cannot be updated in place, together with its cache and
/// every relationship or `<pivotCaches>` entry that named either of them, so the recreated pivot
/// leaves neither a duplicate name nor a dangling relationship behind.
fn drop_stale_pivot(wb: &mut Workbook, table_part: &str) {
    let stale_cache = stale_pivot_cache(wb, table_part);
    // A live definition may name the same cache from a workbook- or sheet-owned part, by
    // relationship or only by `cacheId`: repair must not remove its cache part, workbook
    // relationship, or `<pivotCaches>` registration.
    let shared = stale_cache.as_ref().is_some_and(|(cache, cache_id)| cache_shared(wb, table_part, cache, *cache_id));
    let cache_part = stale_cache.map(|(cache, _)| cache);
    if let (Some(p), Some(cache)) = (wb.preserved.as_mut().map(Arc::make_mut), cache_part.as_deref())
        && !shared
    {
        let ty = rel_uri(REL_PIVOT_CACHE);
        let mut ids: Vec<String> = vec![];
        p.rels.retain(|r| {
            let drop = !r.external && r.rel_type == ty && r.target.eq_ignore_ascii_case(cache);
            if drop {
                ids.push(r.id.clone());
            }
            !drop
        });
        drop_pivot_cache_entries(p, &ids);
        p.parts.retain(|q| !q.name.eq_ignore_ascii_case(cache));
    }
    let ty = rel_uri(REL_PIVOT_TABLE);
    let targets_part = |r: &PreservedRel| r.rel_type == ty && r.target.eq_ignore_ascii_case(table_part);
    if let Some(p) = wb.preserved.as_mut().map(Arc::make_mut) {
        p.parts.retain(|q| !q.name.eq_ignore_ascii_case(table_part));
        p.rels.retain(|r| !targets_part(r));
    }
    for i in 0..wb.sheets.len() {
        let Some(sheet) = wb.sheet_mut(i) else { continue };
        if let Some(preserved) = sheet.preserved.as_mut().map(Arc::make_mut) {
            preserved.rels.retain(|r| !targets_part(r));
            // A stale definition that lives on a sheet must be removed there too; leaving its bytes
            // under the same name would duplicate the part the recreated pivot writes.
            preserved.parts.retain(|q| !q.name.eq_ignore_ascii_case(table_part));
        }
    }
}

/// Removes the `<pivotCache>` entries of the kept `<pivotCaches>` element whose `r:id` is in `ids`;
/// the element itself goes when no entry is left (adding a cache recreates it).
fn drop_pivot_cache_entries(p: &mut Preserved, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    // A reopened workbook keeps one registration element per cache under the `pivotCache` slot;
    // the model-file writer uses one `pivotCaches` wrapper. Both name the dropped relationship.
    let wanted: Vec<String> = ids.iter().map(|id| format!("r:id=\"{}\"", esc_attr(id))).collect();
    p.elements.retain(|element| element.slot != "pivotCache" || !wanted.iter().any(|id| element.xml.contains(id.as_str())));
    let Some(element) = p.elements.iter_mut().find(|e| e.slot == SLOT_PIVOT_CACHES) else { return };
    let mut out = String::with_capacity(element.xml.len());
    let mut rest = element.xml.as_str();
    while let Some(at) = rest.find("<pivotCache ") {
        out.push_str(rest.get(..at).unwrap_or_default());
        let tail = rest.get(at..).unwrap_or_default();
        let end = tail.find("/>").map(|i| i.saturating_add(2)).unwrap_or(tail.len());
        let tag = tail.get(..end).unwrap_or_default();
        if !wanted.iter().any(|id| tag.contains(id.as_str())) {
            out.push_str(tag);
        }
        rest = tail.get(end..).unwrap_or_default();
    }
    out.push_str(rest);
    element.xml = out;
    if !element.xml.contains("<pivotCache ") {
        p.elements.retain(|e| e.slot != SLOT_PIVOT_CACHES);
    }
}

/// Drops the `pivotTable` relationship of every sheet other than `keep` that points at
/// `table_part`: an updated PivotTable lives on the sheet it was applied to, once.
fn remove_other_sheet_rels(wb: &mut Workbook, table_part: &str, keep: usize) {
    let ty = rel_uri(REL_PIVOT_TABLE);
    for i in 0..wb.sheets.len() {
        if i == keep {
            continue;
        }
        let Some(sheet) = wb.sheet_mut(i) else { continue };
        if let Some(p) = sheet.preserved.as_mut().map(Arc::make_mut) {
            p.rels.retain(|r| !(r.rel_type == ty && r.target.eq_ignore_ascii_case(table_part)));
        }
    }
}

/// Writes a data-model PivotTable into `wb` so that every later save keeps it.
///
/// The report cells go on `sheet` starting at `location`; the package parts the PivotTable needs
/// (its cache definition, its definition part, `xl/connections.xml` with the model connection and,
/// when given, the model database) are added as the workbook's kept (pass-through) content: the
/// workbook's `<pivotCaches>` element, the cache/connection relationships, the sheet's
/// relationship to the PivotTable part and the `x15:dataModel` extension. Nothing is serialized
/// here — the next [`crate::write_xlsx`] of `wb` produces the package.
///
/// When the workbook already keeps a PivotTable named `spec.name`, that pivot is updated: its
/// definition part, its cache part and their relationship ids stay, so the workbook never holds
/// two pivots of the same name. A kept part whose name matches but whose cache part is missing or
/// unrelated is dropped (with the relationships that named it) and the pivot is created fresh.
///
/// # Errors
/// A missing sheet, an invalid location or report (outside the sheet), a duplicate cache id, a
/// model database larger than the preservation limit, or a reference to a table/column/measure that
/// [`ModelPivotSpec`] does not declare.
pub fn attach_model_pivot(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &[Vec<Value>],
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    attach_model_pivot_view(wb, sheet, location, spec, ReportView::cells_only(report), model_data)
}

/// [`attach_model_pivot`] with the structured report metadata a compact layout needs.
///
/// `report.rows` must be aligned with `report.cells` when present; `report.columns` is aligned
/// with the physical data columns of the header row. The metadata identifies each member and each
/// generated total exactly, so a member named `Grand Total` stays a data item and a compact
/// report does not have to spell out ancestors the display omits.
pub fn attach_model_pivot_report(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &ModelPivotReport,
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    if !report.rows.is_empty() && report.rows.len() != report.cells.len() {
        return Err(IoError::Format("the structured report needs one row entry per report row".into()));
    }
    if report.data_start.is_some_and(|start| start > report.cells.len()) {
        return Err(IoError::Format("the structured report's body starts after its last row".into()));
    }
    if report.header_row.is_some_and(|row| row >= report.cells.len()) {
        return Err(IoError::Format("the structured report's header row is out of range".into()));
    }
    if report.data_col.is_some_and(|column| column as u64 > MAX_COLS as u64) {
        return Err(IoError::Format("the structured report's first data column is out of range".into()));
    }
    attach_model_pivot_view(wb, sheet, location, spec, ReportView::structured(report), model_data)
}

fn attach_model_pivot_view(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: ReportView<'_>,
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    // Attaching a pivot adds kept parts, which can push retained content or the new PivotTable
    // itself past the reader's whole keep budget on the next open, whether a replacement model is
    // supplied or the workbook's own model is reused. Build on a copy and reopen the exact
    // serialized output before making it the caller's workbook, so a package that would lose its
    // model, other kept content, or the new live pivot is refused here instead of after attachment.
    let reuses_existing_model = wb.preserved.as_deref().is_some_and(|preserved| !declared_model_parts(preserved).is_empty());
    let before = crate::preserved_names(wb);
    let replaced_parts: std::collections::BTreeSet<String> = match existing_pivot(wb, &spec.name) {
        Some(ExistingPivot::Stale { table_part }) => {
            let mut names = std::collections::BTreeSet::new();
            names.insert(table_part.to_ascii_lowercase());
            if let Some((cache, _)) = stale_pivot_cache(wb, &table_part) {
                names.insert(cache.to_ascii_lowercase());
            }
            names
        }
        _ => std::collections::BTreeSet::new(),
    };
    let mut candidate = wb.clone();
    attach_model_pivot_inner(&mut candidate, sheet, location, spec, report, model_data)?;
    let expected = crate::preserved_names(&candidate);
    // Only the exact definition and cache of a stale pivot may disappear as an intentional replacement.
    if let Some(lost) = before.difference(&expected).find(|name| !replaced_parts.contains(&name.to_ascii_lowercase())) {
        return Err(IoError::Format(format!("attaching the pivot would drop retained content {lost}")));
    }
    let (bytes, written_names) = crate::write_xlsx_with_kept_names(&candidate)?;
    let (reopened, _) = crate::read_xlsx(&bytes)?;
    if let Some(model) = reopened.dropped_model {
        return Err(IoError::DroppedPart { part: model.name, reason: model.reason.to_string() });
    }
    let kept = crate::preserved_names(&reopened);
    // When the new pivot is model-backed (replacement bytes or the workbook's existing model),
    // verify everything the candidate claims to retain, including the new definition and cache.
    // Without any model, existing attachment callers rely on the structural write, so only
    // pre-existing non-pivot content is checked.
    let missing = if model_data.is_some() || reuses_existing_model {
        missing_retained_content(&expected, &written_names, &kept)
    } else {
        let pre_existing: std::collections::BTreeSet<String> =
            before.iter().filter(|name| !(name.starts_with("xl/pivottables/") || name.starts_with("xl/pivotcache/"))).cloned().collect();
        missing_retained_content(&pre_existing, &written_names, &kept)
    };
    if let Some(missing) = missing {
        return Err(IoError::Format(format!("the rewritten workbook would no longer keep {missing}")));
    }
    *wb = candidate;
    Ok(())
}

/// The first expected retained content missing from the reopened workbook, following the writer's
/// source → written part-name mapping. Parts the writer intentionally omitted (orphaned pivots,
/// unusable chart-sheet graph parts) have no written name and are excluded; live content must
/// survive.
pub(crate) fn missing_retained_content(
    expected: &std::collections::BTreeSet<String>,
    written: &std::collections::HashMap<String, Vec<String>>,
    kept: &std::collections::BTreeSet<String>,
) -> Option<String> {
    for token in expected {
        if token.starts_with("chartsheet:") {
            // The writer records only chart sheets it kept; an unusable chart sheet is
            // intentionally omitted, while a live one dropped by the reader is still refused.
            let Some(copies) = written.get(token) else { continue };
            for mapped in copies {
                if !kept.contains(mapped) {
                    return Some(mapped.clone());
                }
            }
        } else if let Some(part) = token.strip_prefix("chart:") {
            let Some(copies) = written.get(part) else { continue };
            for mapped in copies {
                let mapped = format!("chart:{}", mapped.to_ascii_lowercase());
                if !kept.contains(&mapped) {
                    return Some(mapped);
                }
            }
        } else {
            let Some(copies) = written.get(token) else { continue };
            for mapped in copies {
                let mapped = mapped.to_ascii_lowercase();
                if !kept.contains(&mapped) {
                    return Some(mapped);
                }
            }
        }
    }
    None
}

fn attach_model_pivot_inner(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: ReportView<'_>,
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    // Excel ignores a PivotTable whose `cacheId` is 0 (it loads the model but never shows the
    // pivot), so a caller's placeholder id is clamped instead of failing; a real id is kept as is.
    let mut spec = spec.clone();
    spec.cache_id = spec.cache_id.max(1);
    validate_spec(&spec)?;
    // Build the shared items missing from the axis lists out of the structured report metadata, so
    // a typed member never resolves to the unknown-item sentinel in the written table.
    enrich_axis_members(&spec.row_fields, &mut spec.row_members, report.rows)?;
    enrich_axis_members(&spec.column_fields, &mut spec.column_members, report.columns)?;
    let spec = &spec;
    let sheet_index = wb.sheet_index(sheet).ok_or_else(|| IoError::Format(format!("there is no sheet named \"{sheet}\"")))?;
    if !location.is_valid() {
        return Err(IoError::Format(format!("PivotTable location {} is outside the sheet", location.a1())));
    }
    let rows = report.cells.len();
    let cols = report.cells.iter().map(Vec::len).max().unwrap_or(0);
    if rows as u64 > MAX_ROWS as u64 - location.row as u64 || cols as u64 > MAX_COLS as u64 - location.col as u64 {
        return Err(IoError::Format("the PivotTable report does not fit on the sheet".into()));
    }
    // The preservation reader drops a model part above MAX_KEPT_PART when the output is reopened, so
    // a larger model written here would come back unsaveable: refuse it before touching the
    // workbook instead.
    if let Some(data) = model_data
        && data.len() as u64 > crate::passthrough::MAX_KEPT_PART
    {
        return Err(IoError::TooLarge("the data model part is larger than the 64 MB preservation limit".into()));
    }
    // A workbook's retained Data Model may name a part other than the canonical
    // `xl/model/item.data`. Replacement bytes go to the declared target: adding a second canonical
    // part and relationship would leave the package declaring two models (which the CLI measure
    // workflow refuses as ambiguous). An ambiguous declaration is rejected before changing wb.
    let declared_models: Vec<String> = wb.preserved.as_deref().map(declared_model_parts).unwrap_or_default();
    let model_target = if model_data.is_some() {
        match declared_models.as_slice() {
            [] => MODEL_DATA_PART.to_string(),
            [only] => only.clone(),
            _ => {
                return Err(IoError::Format(format!(
                    "the workbook declares more than one Data Model part ({}); attaching a model needs a single target",
                    declared_models.join(", ")
                )));
            }
        }
    } else {
        String::new()
    };
    // Prepare every fallible change before touching the workbook: a connections patch or a
    // cache-id collision must not leave overwritten report cells or a removed stale pivot
    // (CodeRabbit, #3422).
    let existing = existing_pivot(wb, &spec.name);
    let reused = match &existing {
        Some(ExistingPivot::Usable { table_part, cache_part, cache_id }) => Some((table_part.clone(), cache_part.clone(), *cache_id)),
        _ => None,
    };
    let updating = reused.is_some();
    // A cache another live definition uses cannot be rewritten in place: the other definition
    // indexes the old field order, so the updated PivotTable gets its own cache part and id.
    let shared = match &existing {
        Some(ExistingPivot::Usable { table_part, cache_part, cache_id }) => cache_shared(wb, table_part, cache_part, Some(*cache_id)),
        Some(ExistingPivot::Stale { table_part }) => {
            stale_pivot_cache(wb, table_part).is_some_and(|(cache, cache_id)| cache_shared(wb, table_part, &cache, cache_id))
        }
        None => false,
    };
    // The definition carries the id the file already uses (or a fresh one when the cache is
    // shared), so it keeps matching its `<pivotCaches>` entry.
    let mut built = spec.clone();
    if let Some((_, _, cache_id)) = &reused {
        built.cache_id = if shared { allocate_cache_id(wb.preserved.as_deref(), spec.cache_id)? } else { *cache_id };
    } else if shared {
        built.cache_id = allocate_cache_id(wb.preserved.as_deref(), spec.cache_id)?;
    }
    let built = &built;
    let formats = value_number_formats(built);
    let mut table_num_fmts: Vec<(u32, String)> = Vec::new();
    let mut value_format_ids: Vec<Option<u32>> = Vec::with_capacity(formats.len());
    for format in &formats {
        if let Some(code) = format {
            let id = if let Some((id, _)) = table_num_fmts.iter().find(|(_, existing)| existing == code) {
                *id
            } else {
                let id = 164 + table_num_fmts.len() as u32;
                table_num_fmts.push((id, code.clone()));
                id
            };
            value_format_ids.push(Some(id));
        } else {
            value_format_ids.push(None);
        }
    }
    let table_xml = build_table_xml(built, location, report, &value_format_ids)?;
    let previous_report = existing.as_ref().and_then(|existing| {
        let table_part = match existing {
            ExistingPivot::Usable { table_part, .. } | ExistingPivot::Stale { table_part } => table_part,
        };
        let range = preserved_part(wb, table_part)
            .and_then(|part| crate::xml::parse(&part.data).ok())
            .and_then(|xml| xml.child("location")?.attr("ref").map(str::to_string))
            .and_then(|reference| RangeRef::parse(&reference.replace('$', "")))?;
        let old_sheet = wb
            .sheets
            .iter()
            .position(|sheet| {
                sheet
                    .preserved
                    .as_deref()
                    .is_some_and(|preserved| preserved.rels.iter().any(|rel| !rel.external && rel.target.eq_ignore_ascii_case(table_part)))
            })
            .or_else(|| owner_sheet(wb, table_part))
            .unwrap_or(sheet_index);
        Some((old_sheet, range))
    });
    let mut staged = wb.preserved.as_deref().cloned().unwrap_or_default();
    let connection_id = ensure_connections(&mut staged, built.connection_id)?;
    let cache_xml = build_cache_xml(built, connection_id)?;
    // Reopened pivots keep their definitions on their owning sheets, so a fresh name must be
    // reserved across both workbook- and sheet-owned parts.
    let taken = kept_part_names(wb, &staged);
    let (cache_part, table_part) = match &reused {
        Some((table_part, cache_part, _)) if !shared => (cache_part.clone(), table_part.clone()),
        Some((table_part, _, _)) => (fresh_part_name(&taken, "xl/pivotCache", "pivotCacheDefinition", ".xml", built.cache_id)?, table_part.clone()),
        None => (
            fresh_part_name(&taken, "xl/pivotCache", "pivotCacheDefinition", ".xml", built.cache_id)?,
            fresh_part_name(&taken, "xl/pivotTables", "pivotTable", ".xml", built.cache_id)?,
        ),
    };
    let staged_rid = ensure_rel(&mut staged, REL_PIVOT_CACHE, &cache_part);
    add_pivot_cache(&mut staged, built.cache_id, &staged_rid)?;
    if let Some((old_sheet, old_range)) = previous_report
        && let Some(sheet) = wb.sheet_mut(old_sheet)
    {
        let removed = sheet.take_cells(old_range);
        if old_sheet == sheet_index {
            for (cell_ref, cell) in removed {
                let Some(row) = cell_ref.row.checked_sub(location.row) else { continue };
                let Some(col) = cell_ref.col.checked_sub(location.col) else { continue };
                let Some(row_cells) = report.cells.get(row as usize) else { continue };
                if (col as usize) < row_cells.len() && cell.style != StyleId::DEFAULT {
                    sheet.set_style(cell_ref, cell.style);
                }
            }
        }
    }
    write_report(wb, sheet_index, location, built, report)?;
    wb.preserved = Some(Arc::new(staged));
    if let Some(ExistingPivot::Stale { table_part }) = &existing {
        drop_stale_pivot(wb, table_part);
    }
    // Use the names allocated on the staged state: allocating again after the stale cleanup would
    // pick a different free part and leave the staged `<pivotCaches>` entry pointing elsewhere
    // (CodeRabbit, #3422 follow-up).
    match preserved(wb).parts.iter_mut().find(|q| q.name.eq_ignore_ascii_case(&cache_part)) {
        Some(part) => {
            part.content_type = CT_PIVOT_CACHE_DEF.to_string();
            part.data = Arc::from(cache_xml.into_bytes());
        }
        None => preserved(wb).parts.push(PreservedPart {
            name: cache_part.clone(),
            content_type: CT_PIVOT_CACHE_DEF.to_string(),
            data: Arc::from(cache_xml.into_bytes()),
            ..Default::default()
        }),
    }
    let cache_rel = PreservedRel { id: "rId1".to_string(), rel_type: rel_uri(REL_PIVOT_CACHE), target: cache_part.clone(), external: false };
    // A PivotTable applied to a different sheet moves with its relationship; an unchanged sheet
    // keeps the part in place.
    if let Some(owner) = owner_sheet(wb, &table_part)
        && owner != sheet_index
    {
        move_part_to_sheet(wb, &table_part, owner, sheet_index);
    }
    // A reopened workbook keeps its PivotTable definitions on their owning sheets, so an update
    // must overwrite that part in place rather than add a second workbook part with the same name.
    match preserved_part_mut(wb, &table_part) {
        Some(part) => {
            part.content_type = CT_PIVOT_TABLE.to_string();
            part.data = Arc::from(table_xml.into_bytes());
            part.num_fmts = table_num_fmts.clone();
            // The part's own relationship ids are kept: its bytes never name them.
            match part.rels.iter_mut().find(|r| !r.external && r.rel_type == cache_rel.rel_type) {
                Some(rel) => rel.target = cache_part.clone(),
                None => part.rels.push(cache_rel),
            }
        }
        None => preserved(wb).parts.push(PreservedPart {
            name: table_part.clone(),
            content_type: CT_PIVOT_TABLE.to_string(),
            data: Arc::from(table_xml.into_bytes()),
            rels: vec![cache_rel],
            num_fmts: table_num_fmts.clone(),
            ..Default::default()
        }),
    }
    let p = preserved(wb);
    if let Some(data) = model_data {
        match p.parts.iter_mut().find(|q| q.name.eq_ignore_ascii_case(&model_target)) {
            // A kept part holds the model as read; the caller's bytes carry the session's measures,
            // so they replace it rather than being dropped.
            Some(part) => part.data = Arc::from(data),
            None => p.parts.push(PreservedPart {
                name: model_target.clone(),
                content_type: CT_MODEL_DATA.to_string(),
                data: Arc::from(data),
                ..Default::default()
            }),
        }
    }
    let cache_rid = ensure_rel(p, REL_PIVOT_CACHE, &cache_part);
    if let Some(name) = connections_part(p).map(|part| part.name.clone()) {
        let _ = ensure_rel(p, REL_CONNECTIONS, &name);
    }
    if model_data.is_some() {
        let _ = ensure_rel(p, REL_MODEL, &model_target);
    } else if declared_models.is_empty() && p.parts.iter().any(|q| q.name.eq_ignore_ascii_case(MODEL_DATA_PART)) {
        let _ = ensure_rel(p, REL_MODEL, MODEL_DATA_PART);
    }
    add_pivot_cache(p, built.cache_id, &cache_rid)?;
    let resolved = resolve_connections(p, built);
    set_data_model_ext(p, &resolved);
    if updating {
        // One PivotTable part is related from one sheet only.
        remove_other_sheet_rels(wb, &table_part, sheet_index);
    }
    attach_sheet_rel(wb, sheet_index, &table_part)
}

// ================================================================ reading

/// Reads the data-model PivotTables of a package into [`ModelPivotSpec`]s.
///
/// Caches whose source is not the workbook's model (`type="external"` with a connection) are
/// skipped with a warning: those are range/OLAP-server pivots, not the model pivots this module
/// writes. Calculated members, value filters and member properties are reported as warnings.
pub fn read_model_pivots(bytes: &[u8]) -> Result<(Vec<ModelPivotPartInfo>, ReadReport), IoError> {
    let mut report = ReadReport::default();
    let mut pkg = Package::open(bytes)?;
    let root_rels = pkg.rels("")?;
    let wb_part = root_rels.iter().find(|r| r.kind == "officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
    let Some(wb_xml) = pkg.read_xml(&wb_part)? else {
        return Ok((Vec::new(), report));
    };
    let wb_rels = pkg.rels(&wb_part)?;
    let connections = wb_rels
        .iter()
        .find(|rel| rel.kind == REL_CONNECTIONS && !rel.external)
        .and_then(|rel| pkg.read_xml(&rel.target).ok().flatten())
        .map(|xml| connection_map(&xml))
        .unwrap_or_default();
    let mut cache_by_id: HashMap<u32, String> = HashMap::new();
    if let Some(caches) = wb_xml.child("pivotCaches") {
        for c in caches.kids("pivotCache") {
            if let (Some(id), Some(rid)) = (c.attr_u32("cacheId"), c.attr("id"))
                && let Some(rel) = wb_rels.iter().find(|r| r.id == rid && !r.external)
            {
                cache_by_id.insert(id, rel.target.clone());
            }
        }
    }
    let number_formats: HashMap<u32, String> = wb_rels
        .iter()
        .find(|r| r.kind == "styles" && !r.external)
        .and_then(|r| pkg.read_xml(&r.target).ok().flatten())
        .map(|root| crate::styles::read_styles(&root, &[], "Calibri").num_fmts)
        .unwrap_or_default();
    let (model_tables, relationships, model_declared) = read_model_extension(&mut pkg, &wb_xml, &wb_rels);
    let mut out = Vec::new();
    for sheet in wb_xml.child("sheets").map(|s| s.kids("sheet").collect::<Vec<_>>()).unwrap_or_default() {
        let name = sheet.attr("name").unwrap_or("").to_string();
        let Some(rid) = sheet.attr("id") else { continue };
        let Some(sheet_rel) = wb_rels.iter().find(|r| r.id == rid && !r.external) else { continue };
        let Ok(rels) = pkg.rels(&sheet_rel.target) else { continue };
        for rel in rels.iter().filter(|r| r.kind == REL_PIVOT_TABLE && !r.external) {
            let Some(table_xml) = pkg.read_xml(&rel.target)? else { continue };
            if table_xml.name != "pivotTableDefinition" {
                report.warn(format!("{} is not a PivotTable definition; skipped", rel.target));
                continue;
            }
            let table_rels = pkg.rels(&rel.target).unwrap_or_default();
            let cache_part = table_rels
                .iter()
                .find(|r| r.kind == REL_PIVOT_CACHE)
                .map(|r| r.target.clone())
                .or_else(|| table_xml.attr_u32("cacheId").and_then(|id| cache_by_id.get(&id).cloned()));
            let Some(cache_part) = cache_part else {
                report.warn(format!("PivotTable {} has no cache; skipped", rel.target));
                continue;
            };
            let Some(cache) = read_cache(&mut pkg, &cache_part, &connections, &mut report)? else { continue };
            if let Some(info) = read_table(&table_xml, &cache, &model_tables, &relationships, &number_formats, &mut report) {
                out.push(ModelPivotPartInfo { sheet: name.clone(), location: info.0, spec: info.1 });
            }
        }
    }
    if !out.is_empty() && !model_declared {
        report.warn("the workbook has no x15:dataModel declaration; the model PivotTable's tables could not be read");
    }
    Ok((out, report))
}

/// Reads the data-model PivotTables the workbook keeps as pass-through parts, without writing the
/// package first.
///
/// [`read_model_pivots`] needs a serialized file because it maps workbook sheet relationships to
/// PivotTable parts. The session's workbook already holds those parts ([`attach_model_pivot`] puts
/// them there), so a caller that only wants what the workbook carries parses them in place
/// instead of zipping every sheet. Columns and measures come from the cache hierarchies, exactly
/// as when the package is read back; the `x15:dataModel` extension's table metadata is not among
/// the kept parts, so a spec built here lists the tables the caches name.
pub fn read_kept_model_pivots(wb: &Workbook) -> Result<(Vec<ModelPivotPartInfo>, ReadReport), IoError> {
    let mut report = ReadReport::default();
    let preserved = wb.preserved.as_deref();
    let connections =
        preserved.and_then(connections_part).and_then(|part| crate::xml::parse(&part.data).ok()).map(|xml| connection_map(&xml)).unwrap_or_default();
    // The sheet that owns each PivotTable part, from the sheets' own kept relationships.
    let mut owners: HashMap<String, String> = HashMap::new();
    for sheet in &wb.sheets {
        for rel in sheet.preserved.as_deref().map(|preserved| preserved.rels.as_slice()).unwrap_or_default() {
            if rel.rel_type == rel_uri(REL_PIVOT_TABLE) && !rel.external {
                owners.insert(rel.target.trim_start_matches('/').to_ascii_lowercase(), sheet.name.clone());
            }
        }
    }
    let mut out = Vec::new();
    for part in pivot_parts(wb) {
        let lower = part.name.to_ascii_lowercase();
        let Some(sheet) = owners.get(&lower).cloned() else {
            report.warn(format!("PivotTable {} is not related from a sheet; skipped", part.name));
            continue;
        };
        let table_xml = crate::xml::parse(&part.data)?;
        if table_xml.name != "pivotTableDefinition" {
            report.warn(format!("{} is not a PivotTable definition; skipped", part.name));
            continue;
        }
        let cache_part = part
            .rels
            .iter()
            .find(|rel| !rel.external && rel.rel_type == rel_uri(REL_PIVOT_CACHE))
            .map(|rel| rel.target.trim_start_matches('/').to_string())
            // The same `cacheId` fallback the package reader uses: a kept definition may name its
            // cache only through the workbook's registration.
            .or_else(|| {
                let id = table_xml.attr_u32("cacheId")?;
                registered_cache_part(preserved?, id)
            });
        let Some(cache_part) = cache_part else {
            report.warn(format!("PivotTable {} has no cache; skipped", part.name));
            continue;
        };
        let Some(cache_bytes) = preserved.and_then(|p| p.parts.iter().find(|kept| kept.name.eq_ignore_ascii_case(&cache_part))) else {
            report.warn(format!("missing part {cache_part}"));
            continue;
        };
        let cache_xml = crate::xml::parse(&cache_bytes.data)?;
        let Some(cache) = read_cache_xml(&cache_xml, &cache_part, &connections, &mut report) else { continue };
        let formats: HashMap<u32, String> = part.num_fmts.iter().cloned().collect();
        let Some(info) = read_table(&table_xml, &cache, &[], &[], &formats, &mut report) else { continue };
        out.push(ModelPivotPartInfo { sheet, location: info.0, spec: info.1 });
    }
    Ok((out, report))
}

struct CacheRead {
    connection_id: u32,
    fields: Vec<CacheFieldRead>,
    /// One entry per `cacheHierarchy` element, `None` for the ones a spec cannot name: the
    /// `cacheField/@hierarchy` indices point into this list as written, so holes stay.
    hierarchies: Vec<Option<HierarchyRead>>,
}

struct CacheFieldRead {
    caption: String,
    hierarchy: usize,
    items: Vec<ModelPivotScalar>,
}

struct HierarchyRead {
    caption: String,
    table: String,
    column: Option<String>,
    measure: bool,
    data_type: ModelPivotDataType,
}

/// The workbook's data connections, by id, and whether each is the Data Model's (the same rule
/// the general XLSX reader uses: `<x15:connection model="1">` or `type="5"` with
/// `<dbPr command="Model">`).
fn connection_map(x: &El) -> HashMap<u32, bool> {
    let mut connections = HashMap::new();
    for connection in x.kids("connection") {
        let Some(id) = connection.attr_u32("id") else { continue };
        connections.insert(id, is_model_connection(connection));
    }
    connections
}

fn read_cache(pkg: &mut Package<'_>, part: &str, connections: &HashMap<u32, bool>, report: &mut ReadReport) -> Result<Option<CacheRead>, IoError> {
    let Some(x) = pkg.read_xml(part)? else {
        report.warn(format!("missing part {part}"));
        return Ok(None);
    };
    Ok(read_cache_xml(&x, part, connections, report))
}

/// [`read_cache`] for an already parsed `pivotCacheDefinition` part.
fn read_cache_xml(x: &El, part: &str, connections: &HashMap<u32, bool>, report: &mut ReadReport) -> Option<CacheRead> {
    if x.name != "pivotCacheDefinition" {
        report.warn(format!("{part} is not a pivot cache definition; its PivotTable was skipped"));
        return None;
    }
    let Some(source) = x.child("cacheSource") else {
        report.warn(format!("PivotTable cache {part} has no source; skipped"));
        return None;
    };
    if source.attr("type") != Some("external") {
        report.warn(format!(
            "{} uses a {} PivotTable cache; read_model_pivots only reads data-model PivotTables",
            part,
            source.attr("type").unwrap_or("unknown")
        ));
        return None;
    }
    let connection_id = source.attr_u32("connectionId").unwrap_or(0);
    // Another external connection (an OLAP server, a text/ODBC query) also has
    // `type="external"`; only the workbook's Data Model connection makes this a model pivot.
    if !connections.get(&connection_id).copied().unwrap_or(false) {
        report.warn(format!("{part} is not backed by the workbook's Data Model connection; skipped"));
        return None;
    }
    let mut hierarchies = Vec::new();
    if let Some(list) = x.child("cacheHierarchies") {
        for h in list.kids("cacheHierarchy") {
            let unique_name = h.attr("uniqueName").unwrap_or("").to_string();
            let Some((table, column)) = parse_unique_name(&unique_name) else {
                hierarchies.push(None);
                continue;
            };
            let measure = h.flag("measure", false);
            // Excel's per-table implicit count measure and its placeholder are not measures of the
            // model: a spec can only name measures the model database defines.
            if measure && (column.starts_with("__XL_Count ") || column == "__No measures defined") {
                hierarchies.push(None);
                continue;
            }
            let data_type = match h.attr_u32("memberValueDatatype").unwrap_or(130) {
                5 => ModelPivotDataType::Number,
                7 => ModelPivotDataType::Date,
                11 => ModelPivotDataType::Boolean,
                _ => ModelPivotDataType::Text,
            };
            // A measure's hierarchy lives in `[Measures]`; the table it belongs to is `measureGroup`.
            let table = if measure { h.attr("measureGroup").filter(|g| !g.trim().is_empty()).unwrap_or(&table).to_string() } else { table };
            hierarchies.push(Some(HierarchyRead {
                caption: h.attr("caption").unwrap_or(&column).to_string(),
                table,
                column: if measure { None } else { Some(column) },
                measure,
                data_type,
            }));
        }
    }
    let mut fields = Vec::new();
    if let Some(list) = x.child("cacheFields") {
        for f in list.kids("cacheField") {
            let caption = f.attr("caption").unwrap_or("").to_string();
            let hierarchy = f.attr_u32("hierarchy").map(|n| n as usize).unwrap_or(0);
            let mut items = Vec::new();
            if let Some(shared) = f.child("sharedItems") {
                for item in &shared.children {
                    match item.name.as_str() {
                        "m" => items.push(ModelPivotScalar::Blank),
                        "n" => {
                            if let Some(v) = item.attr("v").and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()) {
                                items.push(ModelPivotScalar::Number(v));
                            } else {
                                items.push(ModelPivotScalar::Unsupported);
                            }
                        }
                        "b" => items.push(ModelPivotScalar::Boolean(matches!(item.attr("v").unwrap_or("").trim(), "1" | "true"))),
                        "s" | "d" => items.push(ModelPivotScalar::Text(item.attr("v").unwrap_or("").to_string())),
                        _ => items.push(ModelPivotScalar::Unsupported),
                    }
                }
            }
            fields.push(CacheFieldRead { caption, hierarchy, items });
        }
    }
    Some(CacheRead { connection_id, fields, hierarchies })
}

fn parse_unique_name(name: &str) -> Option<(String, String)> {
    let inner = name.strip_prefix('[')?.strip_suffix(']')?;
    let (table, column) = inner.split_once("].[")?;
    Some((table.to_string(), column.to_string()))
}

/// The member text of a unique name such as `[Sales].[Region].&[East]`.
fn member_from_name(name: &str) -> Option<String> {
    let rest = name.split(".&[").nth(1)?;
    let end = rest.rfind(']')?;
    rest.get(..end).map(str::to_string)
}

/// The typed value of a member named only by a page field's `name`. Excel leaves `sharedItems`
/// empty for OLAP filters, so the hierarchy's data type is the only way to avoid reading every
/// value back as text.
fn filter_member(member: &str, data_type: ModelPivotDataType) -> ModelPivotScalar {
    if member.is_empty() || member.eq_ignore_ascii_case("(blank)") {
        return ModelPivotScalar::Blank;
    }
    let text = member.to_string();
    match data_type {
        ModelPivotDataType::Number => {
            member.trim().parse::<f64>().ok().filter(|value| value.is_finite()).map(ModelPivotScalar::Number).unwrap_or(ModelPivotScalar::Text(text))
        }
        ModelPivotDataType::Date => {
            crate::sheet_read::parse_iso_datetime(member, DateSystem::D1900).map(ModelPivotScalar::Number).unwrap_or(ModelPivotScalar::Text(text))
        }
        ModelPivotDataType::Boolean => match member.trim().to_ascii_uppercase().as_str() {
            "TRUE" | "1" => ModelPivotScalar::Boolean(true),
            "FALSE" | "0" => ModelPivotScalar::Boolean(false),
            _ => ModelPivotScalar::Text(text),
        },
        ModelPivotDataType::Text | ModelPivotDataType::Unknown => ModelPivotScalar::Text(text),
    }
}

fn read_model_extension(
    pkg: &mut Package<'_>,
    wb_xml: &El,
    wb_rels: &[crate::package::Rel],
) -> (Vec<ModelPivotTable>, Vec<ModelPivotRelationship>, bool) {
    let _ = pkg;
    let mut tables: BTreeMap<String, ModelPivotTable> = BTreeMap::new();
    let mut relationships = Vec::new();
    let mut saw_model = false;
    if let Some(exts) = wb_xml.child("extLst") {
        for ext in exts.kids("ext") {
            let Some(model) = ext.child("dataModel") else { continue };
            saw_model = true;
            if let Some(list) = model.child("modelTables") {
                for t in list.kids("modelTable") {
                    let name = t.attr("name").unwrap_or("").to_string();
                    if name.is_empty() {
                        continue;
                    }
                    tables.insert(
                        name.clone(),
                        ModelPivotTable { name, connection: t.attr("connection").unwrap_or("").to_string(), columns: Vec::new() },
                    );
                }
            }
            if let Some(list) = model.child("modelRelationships") {
                for r in list.kids("modelRelationship") {
                    relationships.push(ModelPivotRelationship {
                        from_table: r.attr("fromTable").unwrap_or("").to_string(),
                        from_column: r.attr("fromColumn").unwrap_or("").to_string(),
                        to_table: r.attr("toTable").unwrap_or("").to_string(),
                        to_column: r.attr("toColumn").unwrap_or("").to_string(),
                    });
                }
            }
        }
    }
    let _ = wb_rels;
    (tables.into_values().collect(), relationships, saw_model)
}

fn read_table(
    x: &El,
    cache: &CacheRead,
    model_tables: &[ModelPivotTable],
    relationships: &[ModelPivotRelationship],
    number_formats: &HashMap<u32, String>,
    report: &mut ReadReport,
) -> Option<(CellRef, ModelPivotSpec)> {
    let Some(loc) = x.child("location").and_then(|l| l.attr("ref")).and_then(|r| RangeRef::parse(&r.replace('$', ""))) else {
        report.warn("a model PivotTable has no valid location; skipped");
        return None;
    };
    let mut spec = ModelPivotSpec {
        name: x.attr("name").unwrap_or("").to_string(),
        cache_id: x.attr_u32("cacheId").unwrap_or(0),
        connection_id: cache.connection_id,
        tables: Vec::new(),
        relationships: relationships.to_vec(),
        measures: Vec::new(),
        row_fields: Vec::new(),
        row_members: Vec::new(),
        column_fields: Vec::new(),
        column_members: Vec::new(),
        filters: Vec::new(),
        values: Vec::new(),
        layout: ModelPivotLayout::Compact,
        row_subtotals: false,
        column_subtotals: false,
        subtotal_top: true,
        grand_totals: true,
        style: x.child("pivotTableStyleInfo").and_then(|s| s.attr("name")).map(str::to_string),
    };
    if spec.name.trim().is_empty() {
        spec.name = format!("PivotTable{}", spec.cache_id);
    }
    if x.child("calculatedItems").is_some() || x.child("calculatedMembers").is_some() {
        report.warn(format!("model PivotTable \"{}\": calculated members are not supported", spec.name));
    }
    if x.path(&["filters", "filter"]).is_some() {
        report.warn(format!("model PivotTable \"{}\": label/value filters are not supported", spec.name));
    }

    // Layout and subtotals from the first field on each axis.
    let pivot_fields: Vec<&El> = x.child("pivotFields").map(|p| p.kids("pivotField").collect()).unwrap_or_default();
    let first_on = |list: &str| -> Option<&El> {
        let index = x.child(list)?.kids("field").find_map(|f| f.attr_i64("x")).filter(|i| *i >= 0)?;
        pivot_fields.get(usize::try_from(index).ok()?).copied()
    };
    let row_first = first_on("rowFields");
    let col_first = first_on("colFields");
    let layout_field = row_first.or(col_first).or(pivot_fields.first().copied());
    let compact = layout_field.map(|f| f.flag("compact", true)).unwrap_or(x.flag("compact", true));
    let outline = layout_field.map(|f| f.flag("outline", true)).unwrap_or(x.flag("outline", false));
    spec.layout = if compact {
        ModelPivotLayout::Compact
    } else if outline {
        ModelPivotLayout::Outline
    } else {
        ModelPivotLayout::Tabular
    };
    spec.row_subtotals = row_first.map(|f| f.flag("defaultSubtotal", true)).unwrap_or(false);
    spec.column_subtotals = col_first.map(|f| f.flag("defaultSubtotal", true)).unwrap_or(false);
    spec.subtotal_top = layout_field.map(|f| f.flag("subtotalTop", true)).unwrap_or(true);
    spec.grand_totals = x.flag("rowGrandTotals", true) || x.flag("colGrandTotals", true);

    // Columns from the cache hierarchies, grouped into tables.
    let mut tables: BTreeMap<String, ModelPivotTable> = BTreeMap::new();
    for table in model_tables {
        tables.insert(table.name.clone(), table.clone());
    }
    for h in cache.hierarchies.iter().flatten() {
        if h.measure {
            spec.measures.push(ModelPivotMeasure { table: h.table.clone(), name: h.caption.clone(), formula: String::new(), number_format: None });
            continue;
        }
        let entry = tables.entry(h.table.clone()).or_insert_with(|| ModelPivotTable {
            name: h.table.clone(),
            connection: String::new(),
            columns: Vec::new(),
        });
        if let Some(column) = &h.column {
            entry.columns.push(ModelPivotColumn { name: column.clone(), caption: h.caption.clone(), data_type: h.data_type });
        }
    }
    spec.tables = tables.into_values().collect();
    if !spec.measures.is_empty() {
        report.warn(format!("model PivotTable \"{}\": DAX formulas live in xl/model/item.data; measure formulas were not read", spec.name));
    }

    // Axes: cache field index → table/column or measure.
    let field_ref = |idx: usize| -> Option<ModelPivotFieldRef> {
        let f = cache.fields.get(idx)?;
        let h = cache.hierarchies.get(f.hierarchy)?.as_ref()?;
        if h.measure {
            return None;
        }
        Some(ModelPivotFieldRef { table: h.table.clone(), column: h.column.clone()? })
    };
    if let Some(rows) = x.child("rowFields") {
        for f in rows.kids("field") {
            if f.attr_i64("x") == Some(-2) {
                report.warn(format!("model PivotTable \"{}\": Σ Values on rows is not supported", spec.name));
                continue;
            }
            if let Some(idx) = f.attr_i64("x").filter(|i| *i >= 0).map(|i| i as usize)
                && let Some(r) = field_ref(idx)
            {
                spec.row_fields.push(r);
                spec.row_members.push(cache.fields.get(idx).map(|f| f.items.clone()).unwrap_or_default());
            }
        }
    }
    if let Some(cols) = x.child("colFields") {
        for f in cols.kids("field") {
            if f.attr_i64("x") == Some(-2) {
                continue;
            }
            if let Some(idx) = f.attr_i64("x").filter(|i| *i >= 0).map(|i| i as usize)
                && let Some(r) = field_ref(idx)
            {
                spec.column_fields.push(r);
                spec.column_members.push(cache.fields.get(idx).map(|f| f.items.clone()).unwrap_or_default());
            }
        }
    }
    if let Some(pages) = x.child("pageFields") {
        for page in pages.kids("pageField") {
            let Some(idx) = page.attr_u32("fld").map(|i| i as usize) else { continue };
            let Some(field) = field_ref(idx) else { continue };
            let field_def = cache.fields.get(idx);
            let field_def_items = field_def.map(|f| f.items.as_slice()).unwrap_or(&[]);
            let data_type = field_def
                .and_then(|field| cache.hierarchies.get(field.hierarchy))
                .and_then(Option::as_ref)
                .map(|hierarchy| hierarchy.data_type)
                .unwrap_or_default();
            let multi = pivot_fields.get(idx).is_some_and(|p| p.flag("multipleItemSelectionAllowed", false));
            let name = page.attr("name").unwrap_or("");
            let member = member_from_name(name);
            // The caption is display text: a member named `All` also has `cap="All"`, so the
            // member key (`.&[All]`) must be resolved before the all-members selector. Only
            // `[All]` without a member key is the unfiltered `(All)` case.
            let cap_all = page.attr("cap").is_some_and(|cap| cap.eq_ignore_ascii_case("All") || cap == "(All)");
            let name_all = name.trim_end().ends_with(".[All]");
            // A multi-value filter lists its members in the field's `<items>`; a single value is
            // named by `<pageField item=..>` or, when the cache holds no shared items (Excel leaves
            // them empty for an OLAP filter), by the member inside its `name` attribute.
            let allowed: Vec<ModelPivotScalar> = if multi {
                pivot_fields
                    .get(idx)
                    .and_then(|p| p.child("items"))
                    .map(|items| {
                        items
                            .kids("item")
                            .filter(|it| !it.flag("h", false))
                            .filter_map(|it| it.attr_u32("x").map(|x| x as usize))
                            .filter_map(|x| field_def_items.get(x).cloned())
                            .collect()
                    })
                    .unwrap_or_default()
            } else if let Some(item) = page.attr_u32("item").map(|i| i as usize) {
                field_def_items.get(item).cloned().into_iter().collect()
            } else if let Some(text) = &member {
                // A literal text member named "(blank)" must stay text: only a real shared
                // item can make the value Blank. Excel leaves shared items empty for many
                // OLAP filters, where the typed conversion is the only source.
                field_def_items
                    .iter()
                    .find(|item| item.label() == *text)
                    .cloned()
                    .map(|item| vec![item])
                    .unwrap_or_else(|| vec![filter_member(text, data_type)])
            } else if cap_all || name_all {
                Vec::new()
            } else {
                field_def_items.to_vec()
            };
            if allowed.is_empty() && member.is_some() {
                report.warn(format!(
                    "model PivotTable \"{}\": the filter on {}[{}] could not be read from the cache's shared items",
                    spec.name, field.table, field.column
                ));
            }
            let all = member.is_none() && allowed.is_empty() && (cap_all || name_all);
            spec.filters.push(ModelPivotFilter {
                field,
                include_blank: allowed.iter().any(|v| matches!(v, ModelPivotScalar::Blank)),
                all,
                allowed: allowed.into_iter().filter(|v| !matches!(v, ModelPivotScalar::Blank)).collect(),
            });
        }
    }
    if let Some(data) = x.child("dataFields") {
        for f in data.kids("dataField") {
            let Some(idx) = f.attr_u32("fld").map(|i| i as usize) else { continue };
            let Some(cf) = cache.fields.get(idx) else { continue };
            let name = cache.hierarchies.get(cf.hierarchy).and_then(|h| h.as_ref()).map(|h| h.caption.clone()).unwrap_or_else(|| cf.caption.clone());
            if !cache.hierarchies.get(cf.hierarchy).and_then(|h| h.as_ref()).is_some_and(|h| h.measure) {
                report.warn(format!("model PivotTable \"{}\": implicit measures on columns are not supported", spec.name));
                continue;
            }
            let caption = f.attr("name").filter(|caption| !caption.trim().is_empty()).map(str::to_string).unwrap_or_else(|| cf.caption.clone());
            let number_format = f
                .attr_u32("numFmtId")
                .and_then(|id| number_formats.get(&id).cloned().or_else(|| crate::tables::builtin_format(id).map(str::to_string)));
            spec.values.push(ModelPivotValue { measure: name, caption, number_format });
        }
    }
    Some((loc.start, spec))
}
