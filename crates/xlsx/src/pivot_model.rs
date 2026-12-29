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
//! workbook already has under that name — kept on the workbook, or on the sheet a reopened package
//! left it on: its definition part and cache part are overwritten with the new bytes and its cache
//! id and relationships are kept, so a workbook never collects two pivots with the same name, a
//! second cache with the same id or a second `<pivotCaches>` entry. When the existing part's cache
//! is gone, no longer related, or shared with another PivotTable (which its new bytes would rewrite
//! under), the old part is removed (with the relationships that named it, keeping a cache and its
//! registration another pivot still uses) and a fresh pivot is created instead.
//!
//! Ids are allocated, not assumed: a new cache takes the workbook id `spec.cache_id` unless an
//! existing registration — in either `<pivotCaches>` form — already holds it for another cache, and
//! a new model connection takes `spec.connection_id` unless another connection of the workbook has
//! it. One workbook id names one cache, and one connection id names one connection.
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

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value, number_to_text};
use gridcraft_model::{Preserved, PreservedPart, PreservedRel, PreservedXml, Workbook};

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
/// The workbook part holding its data connections (`xl/connections.xml`).
const CONNECTIONS_PART: &str = "xl/connections.xml";
/// The workbook `PreservedXml` slot holding `<pivotCaches>`.
///
/// One whole element per workbook, holding every cache of this workbook's data-model PivotTables.
/// PR #2499 replaces this with one `PreservedXml { slot: "pivotCache" }` entry per cache and a
/// `kept_entries` merge in `PivotWriter::workbook_xml`; when that lands, `add_pivot_cache` is the
/// only function to change — it is the single writer of this slot. A read keeps one `pivotCache`
/// entry per cache instead, so [`registered_caches`] has to look at whichever of the two forms the
/// workbook holds (an entry whose relationship was dropped is skipped by the writer, so dropping a
/// stale pivot's relationship is enough to remove its per-cache entry too).
const SLOT_PIVOT_CACHES: &str = "pivotCaches";
const EXT_DATA_MODEL: &str = "{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}";
const NS_X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
/// The model connection every data-model PivotTable's cache points at.
const MODEL_CONNECTION_NAME: &str = "ThisWorkbookDataModel";
/// Most tables, columns, fields and measures accepted in one spec.
const MAX_ITEMS: usize = 65_536;
/// The most report cells a model PivotTable may write and later have to clear.
const MAX_REPORT_CELLS: u64 = 1_000_000;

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
        }
    }
}

/// A hashable identity for a scalar, for the axis-member de-duplication.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum ScalarId {
    Blank,
    Number(u64),
    Text(String),
    Boolean(bool),
}

impl ModelPivotScalar {
    /// The hashable identity of this value; `-0.0` and `0.0` are one value, like their equality.
    fn identity(&self) -> ScalarId {
        match self {
            ModelPivotScalar::Blank => ScalarId::Blank,
            ModelPivotScalar::Number(number) => ScalarId::Number(if *number == 0.0 { 0.0 } else { *number }.to_bits()),
            ModelPivotScalar::Text(text) => ScalarId::Text(text.clone()),
            ModelPivotScalar::Boolean(value) => ScalarId::Boolean(*value),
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
/// A missing sheet, an invalid location or report (outside the sheet), a cache whose fields cannot be
/// named, or a reference to a table/column/measure that [`ModelPivotSpec`] does not declare.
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
    // Attach and serialize the same staged copy: a workbook that cannot be serialized must not
    // keep the report cells or pivot parts of a failed call (CodeRabbit, #3412).
    let mut staged = wb.clone();
    stage_model_pivot(&mut staged, sheet, location, spec, report, model_data)?;
    let bytes = crate::write_xlsx(&staged)?;
    *wb = staged;
    Ok(bytes)
}

fn write_report(wb: &mut Workbook, sheet_index: usize, location: CellRef, report: &[Vec<Value>]) -> Result<(), IoError> {
    let sheet = wb.sheet_mut(sheet_index).ok_or_else(|| IoError::Format("missing worksheet".into()))?;
    let cols = report.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        // A zero-width report (including `[[]]`) writes no cell, but its location still names one;
        // writing the blank establishes the ownership the later rectangle cleanup assumes.
        sheet.set_value(location, Value::default());
    }
    for (r, cells) in report.iter().enumerate() {
        let row = u32::try_from(r)
            .ok()
            .and_then(|r| location.row.checked_add(r))
            .filter(|row| *row < MAX_ROWS)
            .ok_or_else(|| IoError::Format("the PivotTable report does not fit on the sheet".into()))?;
        for c in 0..cols {
            let value = cells.get(c).cloned().unwrap_or_default();
            let col = u32::try_from(c)
                .ok()
                .and_then(|c| location.col.checked_add(c))
                .filter(|col| *col < MAX_COLS)
                .ok_or_else(|| IoError::Format("the PivotTable report does not fit on the sheet".into()))?;
            sheet.set_value(CellRef::new(row, col), value);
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
    // Each part has its own node budget: the table's `<item>` lists and tuples, and the cache's
    // shared items, are different XML parts and must be checked separately (CodeRabbit, #3412).
    let (table_nodes, cache_nodes) = estimated_nodes(spec);
    if table_nodes > crate::xml::MAX_XML_NODES || cache_nodes > crate::xml::MAX_XML_NODES {
        return Err(IoError::TooLarge("the PivotTable item lists exceed the reader's XML-node budget".into()));
    }
    let declared_columns: HashSet<(&str, &str)> =
        spec.tables.iter().flat_map(|table| table.columns.iter().map(move |column| (table.name.as_str(), column.name.as_str()))).collect();
    let declared_tables: HashSet<&str> = spec.tables.iter().map(|table| table.name.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    for f in spec.row_fields.iter().chain(&spec.column_fields) {
        if !declared_columns.contains(&(f.table.as_str(), f.column.as_str())) {
            return Err(IoError::Format(format!("the model PivotTable refers to unknown column {}[{}]", f.table, f.column)));
        }
        if !seen.insert((&f.table, &f.column)) {
            return Err(IoError::Format(format!("the model PivotTable uses {}[{}] on more than one axis", f.table, f.column)));
        }
    }
    for m in &spec.measures {
        if !m.table.is_empty() && !declared_tables.contains(m.table.as_str()) {
            return Err(IoError::Format(format!("the model PivotTable measure \"{}\" is homed on unknown table {}", m.name, m.table)));
        }
    }
    let declared_measures: HashSet<&str> = spec.measures.iter().map(|m| m.name.as_str()).collect();
    for v in &spec.values {
        if !declared_measures.contains(v.measure.as_str()) {
            return Err(IoError::Format(format!("the model PivotTable value \"{}\" is not a declared measure", v.measure)));
        }
    }
    for r in &spec.relationships {
        if !declared_columns.contains(&(r.from_table.as_str(), r.from_column.as_str())) {
            return Err(IoError::Format(format!("the model PivotTable relationship refers to unknown column {}[{}]", r.from_table, r.from_column)));
        }
        if !declared_columns.contains(&(r.to_table.as_str(), r.to_column.as_str())) {
            return Err(IoError::Format(format!("the model PivotTable relationship refers to unknown column {}[{}]", r.to_table, r.to_column)));
        }
    }
    let mut filtered: std::collections::HashSet<(&str, &str)> = std::collections::HashSet::new();
    for f in &spec.filters {
        if !declared_columns.contains(&(f.field.table.as_str(), f.field.column.as_str())) {
            return Err(IoError::Format(format!("the model PivotTable filters unknown column {}[{}]", f.field.table, f.field.column)));
        }
        // One page-filter position per field: `plan_fields` keeps a single selection per field
        // position, so a second filter would silently show the first selection twice
        // (CodeRabbit, #3412).
        if !filtered.insert((f.field.table.as_str(), f.field.column.as_str())) {
            return Err(IoError::Format(format!("the model PivotTable has more than one page filter on {}[{}]", f.field.table, f.field.column)));
        }
        if seen.contains(&(&f.field.table, &f.field.column)) {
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
    Ok(())
}

/// The node counts the two PivotTable parts will contain, checked separately against the
/// reader's per-part budget. Tuple elements exist only in the table; shared items and the
/// structural elements of each part are counted too (CodeRabbit, #3412).
fn estimated_nodes(spec: &ModelPivotSpec) -> (usize, usize) {
    let (hierarchies, fields, field_pos) = plan_fields(spec);
    let axis_fields: HashSet<usize> = spec
        .row_fields
        .iter()
        .chain(&spec.column_fields)
        .filter_map(|field| field_pos.get(&(field.table.clone(), field.column.clone())).copied())
        .collect();
    let page_fields: HashSet<usize> =
        spec.filters.iter().filter_map(|filter| field_pos.get(&(filter.field.table.clone(), filter.field.column.clone())).copied()).collect();
    let mut table_items = 0usize;
    for (index, field) in fields.iter().enumerate() {
        if axis_fields.contains(&index) {
            table_items = table_items.saturating_add(field.items.len());
        } else if page_fields.contains(&index) && field.items.len() > 1 {
            // A single-value page field names its member and has no `<items>` list.
            table_items = table_items.saturating_add(field.items.len());
        }
    }
    let cache_items = fields.iter().filter(|field| !field.measure).fold(0usize, |sum, field| sum.saturating_add(field.items.len()));
    let tuples = |members: &[Vec<ModelPivotScalar>], count: usize, values: usize| -> usize {
        let lists: Vec<usize> = members.iter().take(count).map(Vec::len).collect();
        if lists.is_empty() || lists.contains(&0) {
            return 0;
        }
        let tuples = lists.iter().fold(1usize, |acc, length| acc.saturating_mul(*length));
        if tuples > MAX_ITEMS { 0 } else { tuples.saturating_mul(values.max(1)).saturating_mul(count.saturating_add(1)) }
    };
    let column_values = if spec.values.len() > 1 { spec.values.len() } else { 1 };
    let table_tuples =
        tuples(&spec.row_members, spec.row_fields.len(), 1).saturating_add(tuples(&spec.column_members, spec.column_fields.len(), column_values));
    let structural = fields.len().saturating_add(hierarchies.len()).saturating_mul(8);
    let axis_structural = spec.row_fields.len().saturating_add(spec.column_fields.len()).saturating_add(spec.filters.len()).saturating_mul(8);
    let values_structural = spec.values.len().saturating_mul(4).saturating_add(64);
    let table_nodes =
        table_items.saturating_add(table_tuples).saturating_add(structural).saturating_add(axis_structural).saturating_add(values_structural);
    let relationship_nodes = spec.relationships.len().saturating_mul(2).saturating_add(spec.tables.len());
    let cache_nodes = cache_items
        .saturating_add(relationship_nodes)
        .saturating_add(structural)
        .saturating_add(axis_structural)
        .saturating_add(64)
        .saturating_add(spec.tables.len().saturating_mul(8));
    (table_nodes, cache_nodes)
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
    }
}

/// Builds the hierarchy list (every table column, then every measure), the used cache fields, and
/// the `(table, column)` → field position that names a field's place in `cacheFields`.
#[allow(clippy::type_complexity)] // Hierarchies, cache fields and the field → position map come out together.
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
        if !filter.all && filter.include_blank && !allowed.iter().any(|v| matches!(v, ModelPivotScalar::Blank)) {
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
    (hierarchies, fields, field_index)
}

fn build_cache_xml(spec: &ModelPivotSpec, connection_id: u32) -> Result<String, IoError> {
    let (hierarchies, fields, _) = plan_fields(spec);
    check_indices(&hierarchies, &fields)?;
    // One lookup per hierarchy instead of scanning the whole field list twice for each one
    // (CodeRabbit, #3412).
    let mut field_of_hierarchy: Vec<Option<usize>> = vec![None; hierarchies.len()];
    for (index, field) in fields.iter().enumerate() {
        if let Some(slot) = field_of_hierarchy.get_mut(field.hierarchy)
            && slot.is_none()
        {
            *slot = Some(index);
        }
    }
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
        let used = field_of_hierarchy.get(i).copied().flatten();
        let count = used.map(|index| fields[index].items.len()).unwrap_or(0);
        let fields_usage = used.map(|idx| {
            let f = &fields[idx];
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
    let mut group_of: HashMap<&str, usize> = HashMap::new();
    {
        let mut index = 0usize;
        for (i, name) in table_names.iter().enumerate() {
            if measures_dimension == Some(i) {
                index += 1;
            }
            dimension_of.insert(name.as_str(), index);
            group_of.insert(name.as_str(), i);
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
        // The group number is the table's position in the sorted group list; the map keeps it so a
        // spec with many tables does not scan that list once per map (CodeRabbit, #3412).
        if let Some(&group) = group_of.get(table.as_str()) {
            let _ = write!(map_xml, "<map measureGroup=\"{group}\" dimension=\"{dim}\"/>");
            count += 1;
        }
    }
    let _ = write!(s, "<maps count=\"{count}\">{map_xml}</maps>");
    s.push_str("<extLst><ext uri=\"{725AE2AE-9491-48be-B2B4-4EB974FC3084}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:pivotCacheDefinition supportSubqueryNonVisual=\"1\" supportSubqueryCalcMem=\"1\" supportAddCalcMems=\"1\"/></ext></extLst>");
    s.push_str("</pivotCacheDefinition>");
    Ok(s)
}

/// A built-in number-format id for a common format code.
fn builtin_num_fmt(code: &str) -> Option<u32> {
    crate::tables::builtin_id(code)
}

fn builtin_num_fmt_code(id: u32) -> Option<&'static str> {
    crate::tables::builtin_format(id)
}

/// Custom value formats this pivot definition refers to, with ids in the custom range. The part's
/// `num_fmts` maps these ids to codes; the styles writer renumbers them into `styles.xml`.
struct CustomFormats {
    ordered: Vec<(u32, String)>,
    ids: HashMap<String, u32>,
}

fn custom_formats(spec: &ModelPivotSpec) -> CustomFormats {
    let mut ordered: Vec<(u32, String)> = Vec::new();
    let mut ids: HashMap<String, u32> = HashMap::new();
    for value in &spec.values {
        let Some(code) = value.number_format.as_deref().filter(|code| !code.trim().is_empty()) else { continue };
        if builtin_num_fmt(code).is_some() {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = ids.entry(code.to_string()) {
            let id = 164 + ordered.len() as u32;
            slot.insert(id);
            ordered.push((id, code.to_string()));
        }
    }
    CustomFormats { ordered, ids }
}

/// The `<dataFields>` element, including each value's own caption and format.
fn data_fields_xml(spec: &ModelPivotSpec, custom: &CustomFormats, field_index: &impl Fn(&str, &str) -> Option<usize>) -> String {
    if spec.values.is_empty() {
        return String::new();
    }
    let mut out = format!("<dataFields count=\"{}\">", spec.values.len());
    for value in &spec.values {
        if let Some(idx) = field_index("", &value.measure) {
            let caption = if value.caption.trim().is_empty() { value.measure.clone() } else { value.caption.clone() };
            let format = value
                .number_format
                .as_deref()
                .and_then(|code| builtin_num_fmt(code).or_else(|| custom.ids.get(code).copied()))
                .map(|id| format!(" numFmtId=\"{id}\""))
                .unwrap_or_default();
            let _ =
                write!(out, "<dataField name=\"{}\" fld=\"{idx}\" subtotal=\"count\" baseField=\"0\" baseItem=\"0\"{format}/>", esc_attr(&caption));
        }
    }
    out.push_str("</dataFields>");
    out
}

fn build_table_xml(spec: &ModelPivotSpec, custom: &CustomFormats, anchor: CellRef, rows: usize, cols: usize) -> String {
    let (hierarchies, fields, field_pos) = plan_fields(spec);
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

    let first_header_row = usize::from(!spec.column_fields.is_empty());
    let first_data_row = first_header_row + 1;
    let first_data_col = match spec.layout {
        ModelPivotLayout::Compact => usize::from(!spec.row_fields.is_empty()),
        _ => spec.row_fields.len(),
    };
    let _ = write!(
        s,
        "<location ref=\"{}\" firstHeaderRow=\"{first_header_row}\" firstDataRow=\"{first_data_row}\" firstDataCol=\"{first_data_col}\"",
        location.a1()
    );
    if !spec.filters.is_empty() {
        let _ = write!(s, " rowPageCount=\"{}\" colPageCount=\"1\"", spec.filters.len());
    }
    s.push_str("/>");

    // A field's position among the written fields (== cacheFields order), answered from the plan's
    // map: every axis is resolved once here, so emitting one field costs a lookup, not a scan of
    // the field list (which, with the axis lists scanned too, was cubic in the field count).
    let field_index = |table: &str, column: &str| field_pos.get(&(table.to_string(), column.to_string())).copied();
    let row_x: Vec<usize> = spec.row_fields.iter().filter_map(|f| field_index(&f.table, &f.column)).collect();
    let col_x: Vec<usize> = spec.column_fields.iter().filter_map(|f| field_index(&f.table, &f.column)).collect();
    let row_on: HashSet<usize> = row_x.iter().copied().collect();
    let col_on: HashSet<usize> = col_x.iter().copied().collect();
    let page_on: HashSet<usize> = spec.filters.iter().filter_map(|f| field_index(&f.field.table, &f.field.column)).collect();
    let _ = write!(s, "<pivotFields count=\"{}\">", fields.len());
    for (i, f) in fields.iter().enumerate() {
        let row = row_on.contains(&i);
        let col = col_on.contains(&i);
        let page = page_on.contains(&i);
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

    // The item cache of one axis: one `<i>` per rendered tuple of its fields, each naming every
    // field position on the axis (so two rows sharing a prefix stay distinct), then the grand total
    // row Excel always ends an axis with. A field with no member has nothing to index, which leaves
    // the whole axis without a list.
    let item_cache = |tag: &str, list: &[usize], values: usize| -> String {
        let counts: Vec<usize> = list.iter().map(|i| fields.get(*i).map(|f| f.items.len()).unwrap_or(0)).collect();
        if counts.is_empty() || counts.contains(&0) {
            return String::new();
        }
        // Excel's tuples vary the innermost field fastest; an axis wider than the item limit cannot
        // be named, so it is left out rather than written short. A columns axis with several value
        // fields repeats each tuple once per value, naming that value's data-field index.
        let tuples = counts.iter().fold(1usize, |acc, c| acc.saturating_mul(*c));
        let entries = tuples.saturating_mul(values.max(1));
        if entries > MAX_ITEMS {
            return String::new();
        }
        let total = entries.saturating_add(usize::from(spec.grand_totals));
        let mut out = format!("<{tag} count=\"{total}\">");
        for t in 0..tuples {
            let mut rest = t;
            let mut index = vec![0usize; counts.len()];
            for (k, count) in counts.iter().enumerate().rev() {
                index[k] = rest % count;
                rest /= count;
            }
            for value in 0..values.max(1) {
                if values > 1 {
                    let _ = write!(out, "<i i=\"{value}\">");
                } else {
                    out.push_str("<i>");
                }
                for x in &index {
                    if *x == 0 {
                        out.push_str("<x/>");
                    } else {
                        let _ = write!(out, "<x v=\"{x}\"/>");
                    }
                }
                out.push_str("</i>");
            }
        }
        if spec.grand_totals {
            out.push_str("<i t=\"grand\"><x/></i>");
        }
        let _ = write!(out, "</{tag}>");
        out
    };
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
    s.push_str(&item_cache("rowItems", &row_x, 1));
    s.push_str(&axis_xml("colFields", &col_x, values_on_columns));
    s.push_str(&item_cache("colItems", &col_x, if values_on_columns { spec.values.len() } else { 1 }));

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
                    // `item` index would point into `<items>`, which a single-value filter has none
                    // of. The member text goes in raw: the whole attribute is escaped below, and
                    // escaping it here too would name a member called `R&amp;D`.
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

    s.push_str(&data_fields_xml(spec, custom, &field_index));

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
    s
}

// ---------------------------------------------------------------- attaching to a workbook

fn rel_uri(kind: &str) -> String {
    format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}")
}

/// The workbook's pass-through content, created (empty) when the workbook has none yet.
fn preserved(wb: &mut Workbook) -> &mut Preserved {
    Arc::make_mut(wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default())))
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

/// The relationship of `kind` to `target`, adding it when the workbook has none.
fn ensure_rel(p: &mut Preserved, kind: &str, target: &str) -> String {
    let ty = rel_uri(kind);
    if let Some(r) = p.rels.iter().find(|r| !r.external && r.rel_type == ty && r.target.eq_ignore_ascii_case(target)) {
        return r.id.clone();
    }
    let id = fresh_rel_id(p);
    p.rels.push(PreservedRel { id: id.clone(), rel_type: ty, target: target.to_string(), external: false });
    id
}

/// A part name in `dir` that no kept part of the workbook or of its sheets uses.
fn fresh_part_name(wb: &Workbook, dir: &str, stem: &str, ext: &str, start: u32) -> Result<String, IoError> {
    let mut n = start.max(1);
    loop {
        let name = format!("{dir}/{stem}{n}{ext}");
        if kept_part(wb, &name).is_none() {
            return Ok(name);
        }
        // A saturated suffix would test the same taken name forever; fail instead.
        n = n.checked_add(1).ok_or_else(|| IoError::Format(format!("no free pivot part name after {stem}{n}{ext}")))?;
    }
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
    format!(
        "<connection xmlns=\"{NS_MAIN}\" id=\"{id}\" keepAlive=\"1\" name=\"{MODEL_CONNECTION_NAME}\" description=\"Data Model\" type=\"5\" refreshedVersion=\"8\" minRefreshableVersion=\"5\" background=\"1\"><dbPr connection=\"Data Model Connection\" command=\"Model\" commandType=\"1\"/><olapPr sendLocale=\"1\" rowDrillCount=\"1000\"/><extLst><ext uri=\"{{DE250136-89BD-433C-8126-D09CA5730AF9}}\" xmlns:x15=\"{NS_X15}\"><x15:connection id=\"\" model=\"1\"/></ext></extLst></connection>"
    )
}

/// A connection of a `xl/connections.xml` part, with the name as XML decoding reads it.
struct ConnectionEntry {
    id: u32,
    model: bool,
}

/// The connections of a parsed `connections.xml` part, in document order.
fn connection_entries(xml: &str) -> Vec<ConnectionEntry> {
    let Ok(root) = crate::xml::parse(xml.as_bytes()) else { return Vec::new() };
    root.kids("connection")
        .filter_map(|connection| {
            let id = connection.attr_u32("id")?;
            Some(ConnectionEntry { id, model: connection_is_model(connection) })
        })
        .collect()
}

/// The `id` of the workbook's model connection in a `xl/connections.xml` part: a connection named
/// like the model or flagged `x15:connection model="1"` (CodeRabbit, #3412).
fn model_connection_id(xml: &str) -> Option<u32> {
    connection_entries(xml).into_iter().find(|entry| entry.model).map(|entry| entry.id)
}

/// The workbook part that holds its connections: the target of its kept `connections`
/// relationship when it has one (Excel accepts custom part names), otherwise `xl/connections.xml`
/// (CodeRabbit, #3412).
fn connections_part(p: &Preserved) -> Option<String> {
    if let Some(rel) = p.rels.iter().find(|r| !r.external && r.rel_type == rel_uri(REL_CONNECTIONS)) {
        let wanted = crate::package::normalize(&rel.target);
        if let Some(part) = p.parts.iter().find(|part| crate::package::normalize(&part.name) == wanted) {
            return Some(part.name.clone());
        }
        return Some(rel.target.trim_start_matches('/').to_string());
    }
    p.parts.iter().find(|part| crate::package::normalize(&part.name) == crate::package::normalize(CONNECTIONS_PART)).map(|part| part.name.clone())
}

/// The decoded `name` attributes of the workbook's model connection part.
fn connection_names(p: &Preserved) -> Vec<String> {
    let Some(name) = connections_part(p) else { return Vec::new() };
    let Some(part) = p.parts.iter().find(|part| crate::package::normalize(&part.name) == crate::package::normalize(&name)) else {
        return Vec::new();
    };
    let Ok(root) = crate::xml::parse(&part.data) else { return Vec::new() };
    root.kids("connection").filter_map(|connection| connection.attr("name").map(str::to_string)).collect()
}

/// Every connection id a `xl/connections.xml` part declares. Only a `<connection` tag counts: the
/// `<x15:connection>` entry inside one names the model, not a connection of its own.
fn connection_ids(xml: &str) -> HashSet<u32> {
    let Ok(root) = crate::xml::parse(xml.as_bytes()) else { return HashSet::new() };
    root.kids("connection").filter_map(|connection| connection.attr_u32("id")).collect()
}

/// A connection id no connection of `xml` uses, starting at `wanted`.
fn free_connection_id(xml: &str, wanted: u32) -> Option<u32> {
    let taken = connection_ids(xml);
    let mut id = wanted.max(1);
    while id < u32::MAX && taken.contains(&id) {
        id += 1;
    }
    if taken.contains(&id) {
        // The maximum id is occupied: wrap to the first free one rather than naming two
        // connections with the same id (CodeRabbit, #3412).
        id = (1..u32::MAX).find(|candidate| !taken.contains(candidate))?;
    }
    Some(id)
}

/// The text with XML comment bodies replaced by spaces, preserving byte positions.
fn without_comments(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("<!--") {
            let Some(end) = text[at..].find("-->").map(|i| at + i + 3) else { break };
            bytes[at..end].fill(b' ');
            at = end;
        } else if text[at..].starts_with("<![CDATA[") {
            let Some(end) = text[at..].find("]]>").map(|i| at + i + 3) else { break };
            bytes[at..end].fill(b' ');
            at = end;
        } else if text[at..].starts_with("<?") {
            let Some(end) = text[at..].find("?>").map(|i| at + i + 2) else { break };
            bytes[at..end].fill(b' ');
            at = end;
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// The closing/opening flag, local name, and end offset of the tag at `start`.
fn tag_info(text: &str, start: usize) -> Option<(bool, String, usize)> {
    let rest = text.get(start + 1..)?;
    let (closing, rest) = if let Some(rest) = rest.strip_prefix('/') { (true, rest) } else { (false, rest) };
    let name_end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
    let name = rest.get(..name_end)?.to_string();
    Some((closing, name, tag_end(text, start)?))
}

/// The byte offset of the `>` that closes the tag starting at `start`, ignoring quoted attributes.
fn tag_end(text: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, c) in text.get(start..)?.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"') => quote = Some('"'),
            (None, '\'') => quote = Some('\''),
            (None, '>') => return Some(start + offset),
            (None, _) => {}
        }
    }
    None
}

/// Makes sure `xl/connections.xml` declares the model connection; returns the `id` it has there
/// (the cache must point at it), or `None` when the kept part gives the connection nowhere to
/// go: without a `</connections>` tag the part cannot be patched, and answering with an id it
/// never declares would leave the cache pointing at a connection Excel cannot resolve
/// (eliets2, #3412).
fn patch_connections_xml(mut text: String, addition: &str) -> Option<String> {
    crate::xml::parse(text.as_bytes()).ok()?;
    let blind = without_comments(&text);
    let open = blind
        .match_indices('<')
        .find(|(at, _)| {
            let rest = blind.get(*at..).unwrap_or_default();
            !rest.starts_with("<?") && !rest.starts_with("<!")
        })?
        .0;
    let name_end = blind.get(open + 1..)?.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
    let name = blind.get(open + 1..open + 1 + name_end)?.to_string();
    let root_end = tag_end(&blind, open)?;
    let mut depth = 0usize;
    let mut search = root_end + 1;
    while let Some(relative) = blind.get(search..).and_then(|rest| rest.find('<')) {
        let start = search + relative;
        let Some((closing, tag, end)) = tag_info(&blind, start) else { break };
        if closing && tag == name {
            if depth == 0 {
                text.insert_str(start, addition);
                return Some(text);
            }
            depth -= 1;
        } else if !closing && tag == name && !blind.get(start..=end).is_some_and(|tag| tag.trim_end().ends_with("/>")) {
            depth += 1;
        }
        search = end + 1;
    }
    let tag_end = tag_end(&blind, open)?;
    if !blind.get(..=tag_end)?.trim_end().ends_with("/>") {
        return None;
    }
    let at = blind.get(..tag_end)?.rfind('/')?;
    if !blind.get(at + 1..tag_end)?.trim().is_empty() {
        return None;
    }
    let name = blind.get(open + 1..tag_end)?.split_whitespace().next()?.trim_end_matches('/').to_string();
    text.replace_range(at..=tag_end, &format!(">{addition}</{name}>"));
    Some(text)
}

/// Removes every `encoding` pseudo-attribute from an XML declaration, case-insensitively and
/// with optional whitespace around `=`, so transcoded UTF-8 text no longer claims UTF-16.
fn without_encoding(declaration: &str) -> String {
    let lower = declaration.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut cuts = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        if bytes.get(at..at + 8) == Some(b"encoding".as_slice()) {
            let boundary = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_' || bytes[at - 1] == b':');
            let mut cursor = at + 8;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if boundary && bytes.get(cursor) == Some(&b'=') {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if let Some(&quote) = bytes.get(cursor).filter(|quote| **quote == b'"' || **quote == b'\'')
                    && let Some(close) = bytes[cursor + 1..].iter().position(|byte| *byte == quote)
                {
                    cursor += close + 2;
                    cuts.push((at, cursor));
                    at = cursor;
                    continue;
                }
            }
        }
        at += 1;
    }
    let mut out = declaration.to_string();
    for (start, end) in cuts.into_iter().rev() {
        out.replace_range(start..end, "");
    }
    out
}

fn ensure_connections(p: &mut Preserved, connection_id: u32) -> Result<(u32, String), &'static str> {
    let wanted = connection_id.max(1);
    let name = connections_part(p).unwrap_or_else(|| CONNECTIONS_PART.to_string());
    if let Some(part) = p.parts.iter_mut().find(|q| crate::package::normalize(&q.name) == crate::package::normalize(&name)) {
        let decoded = String::from_utf8_lossy(&crate::xml::to_utf8(&part.data)).into_owned();
        let declaration = decoded.starts_with("<?xml") && decoded.as_bytes().get(5).is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'?');
        let text = if declaration && let Some(end) = decoded.find("?>") {
            format!("{}{}", without_encoding(&decoded[..end]), &decoded[end..])
        } else {
            decoded
        };
        if let Some(id) = model_connection_id(&text) {
            return Ok((id, part.name.clone()));
        }
        // A new model connection takes an id the workbook's other connections do not have: one id
        // naming two connections leaves the cache pointing at whichever Excel reads first.
        let connections = crate::xml::parse(text.as_bytes()).ok().map(|root| root.kids("connection").count()).unwrap_or(0);
        if connections >= 100_000 {
            return Err("the connections part already holds the reader's limit of 100000 connections");
        }
        let id = free_connection_id(&text, wanted).ok_or("no free connection id")?;
        let patched = patch_connections_xml(text, &model_connection_xml(id)).ok_or("xl/connections.xml holds no </connections> closing tag")?;
        if patched.len() as u64 > 64 * 1024 * 1024 {
            return Err("the connections part would exceed the 64 MiB preservation limit");
        }
        if crate::xml::parse(patched.as_bytes()).is_err() {
            return Err("the connections part would exceed the reader's element limit");
        }
        part.data = Arc::from(patched.into_bytes());
        return Ok((id, part.name.clone()));
    }
    let xml = format!("{XML_DECL}<connections xmlns=\"{NS_MAIN}\">{}</connections>", model_connection_xml(wanted));
    if xml.len() as u64 > 64 * 1024 * 1024 {
        return Err("the connections part would exceed the 64 MiB preservation limit");
    }
    p.parts.push(PreservedPart {
        name: name.clone(),
        content_type: CT_CONNECTIONS.to_string(),
        data: Arc::from(xml.into_bytes()),
        ..Default::default()
    });
    Ok((wanted, name))
}

/// Fills the tables without a connection name from the workbook's kept `xl/connections.xml`: Excel
/// names a worksheet connection `WorksheetConnection_<file>!<Table>`, and `<x15:modelTable>` must
/// carry that name or Excel loads the package but never shows the PivotTable.
fn resolve_connections(p: &Preserved, spec: &ModelPivotSpec) -> ModelPivotSpec {
    if spec.tables.iter().all(|t| !t.connection.trim().is_empty()) {
        return spec.clone();
    }
    let names = connection_names(p);
    if names.is_empty() {
        return spec.clone();
    }
    let mut by_suffix: HashMap<String, String> = HashMap::new();
    for name in &names {
        if let Some((_, suffix)) = name.rsplit_once('!') {
            by_suffix.entry(suffix.to_string()).or_insert_with(|| name.clone());
        }
    }
    let mut out = spec.clone();
    for table in &mut out.tables {
        if !table.connection.trim().is_empty() {
            continue;
        }
        // A table name with `!` cannot be keyed by its last segment alone; keep the full-suffix
        // lookup (and its first-match order) for those names.
        let matched = if table.name.contains('!') {
            let suffix = format!("!{}", table.name);
            names.iter().find(|name| name.ends_with(&suffix))
        } else {
            by_suffix.get(&table.name)
        };
        if let Some(name) = matched {
            // The parser returns the XML-decoded name; `data_model_ext` escapes it once when it
            // writes the model-table attribute (CodeRabbit, #3412).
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

/// Adds `cacheId`/`r:id` to the workbook's `<pivotCaches>`, creating the element when absent.
fn add_pivot_cache(p: &mut Preserved, cache_id: u32, rid: &str) -> Result<(), IoError> {
    // `cacheId="0"` is not a valid pivot cache id: the first cache is 1.
    let cache_id = cache_id.max(1);
    let child = format!("<pivotCache cacheId=\"{cache_id}\" r:id=\"{}\"/>", esc_attr(rid));
    if let Some(element) = p.elements.iter_mut().find(|e| e.slot == SLOT_PIVOT_CACHES) {
        // The entry already names this cache: applying the same pivot again registers it once.
        if element.xml.contains(&format!("cacheId=\"{cache_id}\"")) {
            return Ok(());
        }
        if !append_xml_before(&mut element.xml, "</pivotCaches>", &child) {
            return Err(IoError::Xml("the workbook's kept <pivotCaches> element is not closed".into()));
        }
        return Ok(());
    }
    p.elements.push(PreservedXml { slot: SLOT_PIVOT_CACHES.to_string(), xml: format!("<pivotCaches xmlns:r=\"{NS_REL}\">{child}</pivotCaches>") });
    Ok(())
}

/// The `(cacheId, cache part)` pairs the workbook's kept content registers, in both forms the writer
/// knows: the whole `<pivotCaches>` element an attach adds, and the per-cache `pivotCache` entries a
/// read keeps.
fn registered_caches(p: &Preserved) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for e in p.elements.iter().filter(|e| e.slot == SLOT_PIVOT_CACHES || e.slot == "pivotCache") {
        let Ok(root) = crate::xml::parse(e.xml.as_bytes()) else { continue };
        for c in std::iter::once(&root).chain(root.children.iter()) {
            if c.name != "pivotCache" {
                continue;
            }
            let (Some(id), Some(rid)) = (c.attr_u32("cacheId"), c.attr("id")) else { continue };
            let target = p.rels.iter().find(|r| r.id == rid).map(|r| r.target.clone()).unwrap_or_default();
            out.push((id, target));
        }
    }
    out
}

/// A workbook `cacheId` for the cache `part`: `wanted` when nothing registers it, or registers
/// exactly that part under it; the next free id otherwise. One id must name one cache — writing a
/// second cache under an id a kept range pivot already holds leaves the new cache registered under no
/// id, and the PivotTable that names it resolves to the other cache.
fn free_cache_id(p: &Preserved, wanted: u32, part: &str) -> u32 {
    let registered = registered_caches(p);
    let first = wanted.max(1);
    if registered.iter().any(|(used, target)| *used == first && target.eq_ignore_ascii_case(part)) {
        return first;
    }
    // One registration per cache, so the free ids are never further apart than their count.
    (first..=u32::MAX).chain(1..first).find(|id| !registered.iter().any(|(used, _)| used == id)).unwrap_or(first)
}

/// The kept part of the workbook or of one of its sheets that is named `name`: a PivotTable
/// definition a package holds comes back on the sheet that relates it, while one this module wrote
/// stays on the workbook.
fn kept_part<'a>(wb: &'a Workbook, name: &str) -> Option<&'a PreservedPart> {
    match kept_part_owner(wb, name)? {
        OWNER_WORKBOOK => wb.preserved.as_deref()?.parts.iter().find(|q| q.name.eq_ignore_ascii_case(name)),
        i => wb.sheet(i)?.preserved.as_deref()?.parts.iter().find(|q| q.name.eq_ignore_ascii_case(name)),
    }
}

/// Who keeps the part named `name`: the workbook, or the sheet index that kept it with itself.
fn kept_part_owner(wb: &Workbook, name: &str) -> Option<usize> {
    if wb.preserved.as_deref().is_some_and(|p| p.parts.iter().any(|q| q.name.eq_ignore_ascii_case(name))) {
        return Some(OWNER_WORKBOOK);
    }
    (0..wb.sheets.len())
        .find(|&i| wb.sheet(i).is_some_and(|s| s.preserved.as_deref().is_some_and(|p| p.parts.iter().any(|q| q.name.eq_ignore_ascii_case(name)))))
}

/// The `kept_part_owner` answer for the workbook's own kept content, above any sheet index.
const OWNER_WORKBOOK: usize = usize::MAX;

/// [`kept_part`] for writing: the part's bytes and relationships are replaced where they live.
fn kept_part_mut<'a>(wb: &'a mut Workbook, name: &str) -> Option<&'a mut PreservedPart> {
    let owner = kept_part_owner(wb, name)?;
    let p = match owner {
        OWNER_WORKBOOK => wb.preserved.as_mut().map(Arc::make_mut)?,
        i => wb.sheet_mut(i)?.preserved.as_mut().map(Arc::make_mut)?,
    };
    p.parts.iter_mut().find(|q| q.name.eq_ignore_ascii_case(name))
}

/// Keeps the workbook's `x15:dataModel` declaration in step with `spec` (tables and relationships).
fn merge_data_model_ext(p: &mut Preserved, spec: &ModelPivotSpec) {
    let Some(new_xml) = data_model_ext(spec) else { return };
    let Some(element) = p.elements.iter_mut().find(|e| e.slot == "ext" && e.xml.contains("x15:dataModel")) else {
        p.elements.push(PreservedXml { slot: "ext".to_string(), xml: new_xml });
        return;
    };
    let tags = |xml: &str, name: &str| -> Vec<String> {
        let needle = format!("<x15:{name} ");
        let mut out = Vec::new();
        let mut rest = xml;
        while let Some(at) = rest.find(&needle) {
            let tail = &rest[at..];
            let Some(end) = tail.find("/>") else { break };
            out.push(tail[..end + 2].to_string());
            rest = &tail[end + 2..];
        }
        out
    };
    let attr = |tag: &str, name: &str| -> Option<String> {
        let needle = format!(" {name}=\"");
        let rest = &tag[tag.find(&needle)? + needle.len()..];
        rest.find('"').map(|end| rest[..end].to_string())
    };
    let mut tables = tags(&element.xml, "modelTable");
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut seen_tags: HashSet<String> = tables.iter().cloned().collect();
    for (index, tag) in tables.iter().enumerate() {
        if let Some(name) = attr(tag, "name") {
            by_name.entry(name).or_insert(index);
        }
        if let Some(id) = attr(tag, "id").or_else(|| attr(tag, "name")) {
            by_id.entry(id).or_insert(index);
        }
    }
    for tag in tags(&new_xml, "modelTable") {
        let name = attr(&tag, "name");
        let id = attr(&tag, "id").or_else(|| attr(&tag, "name"));
        // Match the table by name as well as by id: an imported declaration carries its own id
        // (`id="Sales" name="Sales"`) while the generated tag's id is hashed (`Sales_…`), and both
        // name the same table (CodeRabbit, #3412).
        let matched = name.as_ref().and_then(|name| by_name.get(name).copied()).or_else(|| id.as_ref().and_then(|id| by_id.get(id).copied()));
        if let Some(index) = matched {
            // The model bytes are unchanged here, so the declaration already in the workbook keeps
            // its id; only the attributes the new spec knows (its connection) move onto it.
            let old_name = attr(&tables[index], "name");
            let old_id = attr(&tables[index], "id").or_else(|| old_name.clone());
            let mut replacement = tag;
            if let (Some(existing_id), Some(new_id)) = (attr(&tables[index], "id"), attr(&replacement, "id"))
                && existing_id != new_id
            {
                let updated = replacement
                    .strip_prefix("<x15:modelTable ")
                    .map(|rest| format!("<x15:modelTable {}", rest.replacen(&format!("id=\"{new_id}\""), &format!("id=\"{existing_id}\""), 1)));
                if let Some(updated) = updated {
                    replacement = updated;
                }
            }
            let new_name = attr(&replacement, "name");
            let new_id = attr(&replacement, "id").or_else(|| new_name.clone());
            if old_name != new_name {
                if let Some(old_name) = old_name
                    && by_name.get(&old_name) == Some(&index)
                {
                    by_name.remove(&old_name);
                }
                if let Some(new_name) = new_name {
                    by_name.entry(new_name).or_insert(index);
                }
            }
            if old_id != new_id {
                if let Some(old_id) = old_id
                    && by_id.get(&old_id) == Some(&index)
                {
                    by_id.remove(&old_id);
                }
                if let Some(new_id) = new_id {
                    by_id.entry(new_id).or_insert(index);
                }
            }
            tables[index] = replacement;
        } else if seen_tags.insert(tag.clone()) {
            let index = tables.len();
            if let Some(name) = name {
                by_name.entry(name).or_insert(index);
            }
            if let Some(id) = id {
                by_id.entry(id).or_insert(index);
            }
            tables.push(tag);
        }
    }
    let mut rels = tags(&element.xml, "modelRelationship");
    let mut seen_rels: HashSet<String> = rels.iter().cloned().collect();
    for tag in tags(&new_xml, "modelRelationship") {
        if seen_rels.insert(tag.clone()) {
            rels.push(tag);
        }
    }
    let attrs = element
        .xml
        .find("<x15:dataModel")
        .and_then(|at| {
            tag_end(&element.xml, at).map(|end| element.xml[at + "<x15:dataModel".len()..end].trim_end().trim_end_matches('/').to_string())
        })
        .unwrap_or_default();
    let mut xml = format!("<ext uri=\"{EXT_DATA_MODEL}\" xmlns:x15=\"{NS_X15}\"><x15:dataModel{attrs}><x15:modelTables>");
    for tag in tables {
        xml.push_str(&tag);
    }
    xml.push_str("</x15:modelTables>");
    if !rels.is_empty() {
        xml.push_str("<x15:modelRelationships>");
        for tag in rels {
            xml.push_str(&tag);
        }
        xml.push_str("</x15:modelRelationships>");
    }
    xml.push_str("</x15:dataModel></ext>");
    element.xml = xml;
}

fn set_data_model_ext(p: &mut Preserved, spec: &ModelPivotSpec) {
    // No table names a connection: an extension with empty connection attributes is refused by
    // Excel, so a replacement model leaves no old declaration behind either.
    match data_model_ext(spec) {
        Some(xml) => match p.elements.iter_mut().find(|e| e.slot == "ext" && e.xml.contains("x15:dataModel")) {
            Some(element) => element.xml = xml,
            None => p.elements.push(PreservedXml { slot: "ext".to_string(), xml }),
        },
        None => p.elements.retain(|e| !(e.slot == "ext" && e.xml.contains("x15:dataModel"))),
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
    /// A part with the name exists, but its cache part is missing, its relationships no longer name
    /// one, or another kept PivotTable shares that cache: it cannot be updated in place, so it is
    /// removed and the pivot is recreated.
    Stale { table_part: String },
    /// The name belongs to a PivotTable on another source (a server-backed OLAP cache, for one):
    /// only its owner may replace it, so attaching must fail rather than dropping its definition.
    Conflict { table_part: String },
}

/// Whether `part` is a kept PivotTable definition.
fn is_pivot_part(part: &PreservedPart) -> bool {
    part.content_type.eq_ignore_ascii_case(CT_PIVOT_TABLE)
        || (part.content_type.is_empty()
            && part.name.to_ascii_lowercase().starts_with("xl/pivottables/")
            && part.name.to_ascii_lowercase().ends_with(".xml"))
}

/// Every PivotTable definition part the workbook carries: the ones it keeps itself and the ones its
/// sheets keep. A package read from disk holds a PivotTable with the sheet that relates it, so a
/// lookup over the workbook's parts alone never sees the pivot a save just wrote.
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

/// The definition part under `xl/pivotTables/` whose `name` is `name`, wherever it is kept.
fn pivot_part_named<'a>(wb: &'a Workbook, name: &str) -> Option<&'a PreservedPart> {
    pivot_parts(wb).into_iter().find(|part| {
        crate::xml::parse(&part.data)
            .is_ok_and(|root| root.name == "pivotTableDefinition" && root.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(name)))
    })
}

/// The cache part a PivotTable definition uses: its direct relationship, then the workbook's
/// registered `cacheId` when the definition names its cache only by id — the same resolution the
/// kept reader uses (CodeRabbit, #3412).
fn pivot_cache_part(wb: &Workbook, part: &PreservedPart) -> Option<String> {
    if let Some(rel) = part.rels.iter().find(|r| !r.external && r.rel_type == rel_uri(REL_PIVOT_CACHE)) {
        return Some(crate::package::normalize(&rel.target));
    }
    let cache_id = crate::xml::parse(&part.data).ok()?.attr_u32("cacheId")?;
    let registered = registered_caches(wb.preserved.as_deref()?);
    registered.into_iter().find(|(id, _)| *id == cache_id).map(|(_, target)| crate::package::normalize(&target))
}

/// Whether a PivotTable other than `table_part` uses the cache part `cache`. Shared caches are an
/// ordinary import state: Excel writes one cache for several PivotTables of the same source.
fn cache_is_shared(wb: &Workbook, table_part: &str, cache: &str) -> bool {
    let wanted = crate::package::normalize(cache);
    pivot_parts(wb)
        .into_iter()
        .filter(|part| !part.name.eq_ignore_ascii_case(table_part))
        .any(|part| pivot_cache_part(wb, part).is_some_and(|used| used == wanted))
}

/// The PivotTable definition part named `name` and the cache it uses, recovered from the part's own
/// `pivotCacheDefinition` relationship.
///
/// A cache another PivotTable also uses is not usable: writing this pivot's field layout over it
/// would leave the other pivot's item indexes pointing into fields it no longer declares.
fn existing_pivot(wb: &Workbook, name: &str) -> Option<ExistingPivot> {
    let part = pivot_part_named(wb, name)?;
    let table_part = part.name.clone();
    let root = crate::xml::parse(&part.data).ok();
    let cache_id = root.as_ref().and_then(|root| root.attr_u32("cacheId")).filter(|id| *id > 0);
    let cache_part = pivot_cache_part(wb, part);
    // Classify the source before the shared-cache check: a server-backed cache the workbook also
    // shares with another pivot is still not ours to replace, so it is a conflict, not a stale
    // pivot to recreate (CodeRabbit, #3412).
    let Some(cache_part) = cache_part else { return Some(ExistingPivot::Stale { table_part }) };
    let Some(cache) =
        wb.preserved.as_deref().and_then(|p| p.parts.iter().find(|q| crate::package::normalize(&q.name) == crate::package::normalize(&cache_part)))
    else {
        return Some(ExistingPivot::Stale { table_part });
    };
    let Ok(cache_xml) = crate::xml::parse(&cache.data) else { return Some(ExistingPivot::Conflict { table_part }) };
    let is_model = cache_xml.child("cacheSource").is_some_and(|source| {
        source.attr("type") == Some("external")
            && source.attr_u32("connectionId").is_some_and(|id| kept_connections(wb).is_ok_and(|connections| connections.names_model(id)))
    });
    if !is_model {
        return Some(ExistingPivot::Conflict { table_part });
    }
    let Some(cache_id) = cache_id else { return Some(ExistingPivot::Stale { table_part }) };
    if cache_is_shared(wb, &table_part, &cache.name) {
        return Some(ExistingPivot::Stale { table_part });
    }
    Some(ExistingPivot::Usable { table_part, cache_part: cache.name.clone(), cache_id })
}

/// Drops a PivotTable definition part that cannot be updated in place, wherever it is kept, together
/// with every relationship that named it, so the recreated pivot leaves neither a duplicate name nor
/// a dangling relationship behind.
///
/// Its cache goes with it — part, workbook relationship and `<pivotCaches>` entry all together — only
/// when no other kept PivotTable uses it. A cache another pivot still reads has to stay registered,
/// or that pivot's `cacheId` names nothing after the save.
fn drop_stale_pivot(wb: &mut Workbook, table_part: &str) {
    let cache_part = kept_part(wb, table_part)
        .and_then(|part| part.rels.iter().find(|r| !r.external && r.rel_type == rel_uri(REL_PIVOT_CACHE)))
        .map(|r| r.target.clone());
    let shared = cache_part.as_deref().is_some_and(|cache| cache_is_shared(wb, table_part, cache));
    if let (Some(p), Some(cache)) = (wb.preserved.as_mut().map(Arc::make_mut), cache_part.as_deref())
        && !shared
    {
        let ty = rel_uri(REL_PIVOT_CACHE);
        let mut ids: Vec<String> = vec![];
        p.rels.retain(|r| {
            let drop = r.rel_type == ty && r.target.eq_ignore_ascii_case(cache);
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
            preserved.parts.retain(|q| !q.name.eq_ignore_ascii_case(table_part));
            preserved.rels.retain(|r| !targets_part(r));
        }
    }
}

/// Removes the `<pivotCache>` entries of the kept `<pivotCaches>` element whose `r:id` is in `ids`;
/// the element itself goes when no entry is left (adding a cache recreates it).
fn drop_pivot_cache_entries(p: &mut Preserved, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let Some(element) = p.elements.iter_mut().find(|e| e.slot == SLOT_PIVOT_CACHES) else { return };
    let wanted: Vec<String> = ids.iter().map(|id| format!("r:id=\"{}\"", esc_attr(id))).collect();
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

/// Moves a kept definition part to the sheet that now owns its relationship.
fn move_kept_part(wb: &mut Workbook, name: &str, to: usize) {
    let Some(owner) = kept_part_owner(wb, name) else { return };
    if owner == to {
        return;
    }
    let part = if owner == OWNER_WORKBOOK {
        let Some(preserved) = wb.preserved.as_mut().map(Arc::make_mut) else { return };
        let Some(index) = preserved.parts.iter().position(|part| part.name.eq_ignore_ascii_case(name)) else { return };
        preserved.parts.remove(index)
    } else {
        let Some(sheet) = wb.sheet_mut(owner) else { return };
        let Some(preserved) = sheet.preserved.as_mut().map(Arc::make_mut) else { return };
        let Some(index) = preserved.parts.iter().position(|part| part.name.eq_ignore_ascii_case(name)) else { return };
        preserved.parts.remove(index)
    };
    let Some(sheet) = wb.sheet_mut(to) else { return };
    let preserved = sheet.preserved.get_or_insert_with(Default::default);
    Arc::make_mut(preserved).parts.push(part);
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
/// When the workbook already keeps a PivotTable named `spec.name` — on the workbook, or on the
/// sheet a reopened package kept it with — that pivot is updated: its definition part, its cache part
/// and their relationship ids stay, so the workbook never holds two pivots of the same name. A kept
/// part whose name matches but whose cache part is missing, unrelated, or shared with another pivot
/// is dropped (with the relationships that named it, but keeping a shared cache and its registration
/// for the pivot that still uses it) and the pivot is created fresh.
///
/// A new pivot's `cacheId` is `spec.cache_id` unless the workbook already registers that id for
/// another cache, in which case the next free one is used: one id naming two caches leaves the
/// second unreachable, because the workbook registers it once.
///
/// The change is staged on a copy of `wb`, so a spec that turns out to be unwritable leaves the
/// workbook — its cells, its kept connections, and any stale pivot — exactly as it was.
///
/// # Errors
/// A missing sheet, an invalid location or report (outside the sheet), a cache whose fields cannot be
/// named, a model database larger than [`MAX_PART`], or a reference to a table/column/measure that
/// [`ModelPivotSpec`] does not declare.
pub fn attach_model_pivot(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &[Vec<Value>],
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    let mut staged = wb.clone();
    stage_model_pivot(&mut staged, sheet, location, spec, report, model_data)?;
    *wb = staged;
    Ok(())
}

/// Whether a kept sheet relationship names the PivotTable definition part (an external or
/// non-PivotTable relationship to that path must not make the sheet the report's owner).
pub(crate) fn sheet_owns_pivot_table(rel: &PreservedRel, table_part: &str) -> bool {
    !rel.external
        && rel.rel_type.rsplit('/').next() == Some(REL_PIVOT_TABLE)
        && crate::package::normalize(&rel.target) == crate::package::normalize(table_part)
}

/// Clears the cells a kept PivotTable definition previously wrote, on the sheet that relates it.
fn clear_previous_report(wb: &mut Workbook, table_part: &str, _fallback_sheet: usize) -> Result<(), IoError> {
    let Some(part) = kept_part(wb, table_part) else { return Ok(()) };
    let Some(range) = crate::xml::parse(&part.data)
        .ok()
        .and_then(|root| root.child("location").and_then(|location| location.attr("ref")).and_then(|text| RangeRef::parse(&text.replace('$', ""))))
    else {
        return Ok(());
    };
    // A malicious or corrupted definition could claim the whole grid; only a plausible report
    // footprint is cleared (CodeRabbit, #3412).
    let rows = u64::from(range.end.row.saturating_sub(range.start.row)) + 1;
    let columns = u64::from(range.end.col.saturating_sub(range.start.col)) + 1;
    if rows.saturating_mul(columns) > MAX_REPORT_CELLS {
        return Err(IoError::TooLarge(format!("the previous PivotTable report has more than {MAX_REPORT_CELLS} cells")));
    }
    let Some(owner) = wb.sheets.iter().position(|sheet| {
        sheet.preserved.as_deref().is_some_and(|preserved| preserved.rels.iter().any(|rel| sheet_owns_pivot_table(rel, table_part)))
    }) else {
        return Ok(());
    };
    let Some(sheet) = wb.sheet_mut(owner) else { return Ok(()) };
    for row in range.start.row..=range.end.row {
        for column in range.start.col..=range.end.col {
            sheet.set_value(CellRef::new(row, column), Value::Empty);
        }
    }
    Ok(())
}

/// The part an existing internal `powerPivotData` relationship names, or the canonical model part.
fn kept_model_part_name(wb: &Workbook) -> String {
    wb.preserved
        .as_deref()
        .and_then(|preserved| {
            preserved.rels.iter().find(|rel| !rel.external && rel.rel_type == rel_uri(REL_MODEL)).map(|rel| crate::package::normalize(&rel.target))
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| MODEL_DATA_PART.to_string())
}

/// [`attach_model_pivot`] working on a staging copy of the workbook, which it may mutate freely:
/// every step that can fail runs before the caller commits the copy.
fn stage_model_pivot(
    wb: &mut Workbook,
    sheet: &str,
    location: CellRef,
    spec: &ModelPivotSpec,
    report: &[Vec<Value>],
    model_data: Option<&[u8]>,
) -> Result<(), IoError> {
    // Excel ignores a PivotTable whose `cacheId` is 0 (it loads the model but never shows the
    // pivot), so a caller's placeholder id is clamped instead of failing; a real id is kept as is.
    let mut spec = spec.clone();
    spec.cache_id = spec.cache_id.max(1);
    let spec = &spec;
    validate_spec(spec)?;
    let sheet_index = wb.sheet_index(sheet).ok_or_else(|| IoError::Format(format!("there is no sheet named \"{sheet}\"")))?;
    if !location.is_valid() {
        return Err(IoError::Format(format!("PivotTable location {} is outside the sheet", location.a1())));
    }
    let rows = report.len();
    let cols = report.iter().map(Vec::len).max().unwrap_or(0);
    if rows as u64 > MAX_ROWS as u64 - location.row as u64 || cols as u64 > MAX_COLS as u64 - location.col as u64 {
        return Err(IoError::Format("the PivotTable report does not fit on the sheet".into()));
    }
    if (rows as u64).saturating_mul(cols as u64) > MAX_REPORT_CELLS {
        return Err(IoError::TooLarge(format!("the PivotTable report has more than {MAX_REPORT_CELLS} cells")));
    }
    const MAX_PRESERVED_MODEL: u64 = 64 * 1024 * 1024;
    if let Some(data) = model_data
        && data.len() as u64 > MAX_PRESERVED_MODEL
    {
        return Err(IoError::TooLarge("the data model part is larger than 64 MB".into()));
    }

    // A worksheet-backed PivotTable with this name is a different source: replacing it silently
    // would leave two definitions with one name (one on the sheet, one in the parts)
    // (CodeRabbit, #3412).
    if wb.sheets.iter().any(|sheet| sheet.pivots.iter().any(|pivot| pivot.name.eq_ignore_ascii_case(&spec.name))) {
        return Err(IoError::Format(format!("a worksheet PivotTable named `{}` already exists", spec.name)));
    }
    // A field-list pane re-applies one pivot as its fields change, so update the pivot the workbook
    // already keeps under this name instead of accumulating a second definition and cache.
    let existing = existing_pivot(wb, &spec.name);
    if let Some(ExistingPivot::Conflict { table_part }) = &existing {
        return Err(IoError::Format(format!("a PivotTable named `{}` already belongs to another source ({table_part})", spec.name)));
    }
    if let Some(ExistingPivot::Stale { table_part }) = &existing {
        // The recreated pivot writes a new report; the stale definition's cells must not stay
        // behind (CodeRabbit, #3412).
        clear_previous_report(wb, table_part, sheet_index)?;
        drop_stale_pivot(wb, table_part);
    }
    let reused = match existing {
        Some(ExistingPivot::Usable { table_part, cache_part, cache_id }) => Some((table_part, cache_part, cache_id)),
        _ => None,
    };
    let updating = reused.is_some();
    // The definition carries the id the file already uses, so it keeps matching its
    // `<pivotCaches>` entry.
    let mut built = spec.clone();
    if let Some((_, _, cache_id)) = &reused {
        built.cache_id = *cache_id;
    }
    let (cache_part, table_part) = match reused {
        Some((table_part, cache_part, _)) => (cache_part, table_part),
        None => (
            fresh_part_name(wb, "xl/pivotCache", "pivotCacheDefinition", ".xml", built.cache_id)?,
            fresh_part_name(wb, "xl/pivotTables", "pivotTable", ".xml", built.cache_id)?,
        ),
    };
    built.cache_id = free_cache_id(preserved(wb), built.cache_id, &cache_part);
    let built = &built;
    // A reapplied pivot can shrink: clear the cells the previous definition owned before writing
    // the new report, or an old row would survive below it (CodeRabbit, #3412).
    if updating {
        clear_previous_report(wb, &table_part, sheet_index)?;
    }

    // What can still be refused is built before a single cell or part is touched. A kept
    // connections part with no `</connections>` tag cannot carry the model connection, and the
    // cache must not point at an id the part never declares (eliets2, #3412).
    let (connection_id, connections_name) =
        ensure_connections(preserved(wb), built.connection_id).map_err(|why| IoError::Format(format!("data model connection: {why}")))?;
    let cache_xml = build_cache_xml(built, connection_id)?;
    let custom = custom_formats(built);
    let table_xml = build_table_xml(built, &custom, location, if cols == 0 { 1 } else { rows }, cols.max(1));
    const MAX_PRESERVED_PART: u64 = 64 * 1024 * 1024;
    if cache_xml.len() as u64 > MAX_PRESERVED_PART || table_xml.len() as u64 > MAX_PRESERVED_PART {
        return Err(IoError::TooLarge("a generated PivotTable part is larger than 64 MB".into()));
    }
    // The model part is replaced or added below, so the budget counts it here too: the reader
    // keeps at most 4096 parts and 256 MB in total (CodeRabbit, #3412).
    let model_name = kept_model_part_name(wb);
    let model_part_exists = model_data.is_some() && kept_part(wb, &model_name).is_some();
    let replaced = |name: &str| {
        name.eq_ignore_ascii_case(&cache_part)
            || name.eq_ignore_ascii_case(&table_part)
            || (model_data.is_some() && name.eq_ignore_ascii_case(&model_name))
    };
    let mut kept_total: u64 = 0;
    let mut kept_parts: usize = 0;
    for preserved in wb.preserved.iter().chain(wb.sheets.iter().filter_map(|sheet| sheet.preserved.as_ref())) {
        for part in preserved.parts.iter().filter(|part| !replaced(&part.name)) {
            kept_total = kept_total.saturating_add(part.data.len() as u64);
            kept_parts = kept_parts.saturating_add(1);
        }
    }
    kept_parts = kept_parts.saturating_add(2);
    if let Some(data) = model_data {
        if !model_part_exists {
            kept_parts = kept_parts.saturating_add(1);
        }
        kept_total = kept_total.saturating_add(data.len() as u64);
    }
    if kept_parts > crate::passthrough::MAX_KEPT_PARTS {
        return Err(IoError::TooLarge("the workbook would keep more than 4096 preserved parts".into()));
    }
    kept_total = kept_total.saturating_add(cache_xml.len() as u64).saturating_add(table_xml.len() as u64);
    if kept_total > crate::passthrough::MAX_KEPT_TOTAL as u64 {
        return Err(IoError::TooLarge("the workbook's preserved content would exceed the 256 MB limit".into()));
    }
    write_report(wb, sheet_index, location, report)?;

    match kept_part_mut(wb, &cache_part) {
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
    match kept_part_mut(wb, &table_part) {
        Some(part) => {
            part.content_type = CT_PIVOT_TABLE.to_string();
            part.data = Arc::from(table_xml.into_bytes());
            part.num_fmts = custom.ordered.clone();
            // The part's own relationship ids are kept: its bytes never name them.
            match part.rels.iter_mut().find(|r| !r.external && r.rel_type == cache_rel.rel_type) {
                Some(rel) => rel.target = cache_part.clone(),
                None => {
                    let id = (1u32..)
                        .map(|n| format!("rId{n}"))
                        .find(|id| !part.rels.iter().any(|rel| rel.id == *id))
                        .unwrap_or_else(|| format!("rId{}", part.rels.len() + 1));
                    part.rels.push(PreservedRel { id, rel_type: cache_rel.rel_type, target: cache_rel.target, external: false });
                }
            }
        }
        None => preserved(wb).parts.push(PreservedPart {
            name: table_part.clone(),
            content_type: CT_PIVOT_TABLE.to_string(),
            data: Arc::from(table_xml.into_bytes()),
            rels: vec![cache_rel],
            num_fmts: custom.ordered,
            ..Default::default()
        }),
    }
    if let Some(data) = model_data {
        match kept_part_mut(wb, &model_name) {
            // A kept part holds the model as read; the caller's bytes carry the session's measures,
            // so they replace it rather than being dropped.
            Some(part) => part.data = Arc::from(data),
            None => preserved(wb).parts.push(PreservedPart {
                name: model_name.clone(),
                content_type: CT_MODEL_DATA.to_string(),
                data: Arc::from(data),
                ..Default::default()
            }),
        }
    }
    // The model database may be kept by a sheet rather than the workbook, so it is looked up before
    // the workbook's kept content is borrowed to hold the relationship.
    let keeps_model = kept_part(wb, &model_name).is_some();
    let p = preserved(wb);
    let cache_rid = ensure_rel(p, REL_PIVOT_CACHE, &cache_part);
    if p.parts.iter().any(|q| crate::package::normalize(&q.name) == crate::package::normalize(&connections_name)) {
        let _ = ensure_rel(p, REL_CONNECTIONS, &connections_name);
    }
    if keeps_model {
        let _ = ensure_rel(p, REL_MODEL, &model_name);
    }
    add_pivot_cache(p, built.cache_id, &cache_rid)?;
    let resolved = resolve_connections(p, built);
    // Without replacement model bytes, keep a model extension the workbook already carries: the
    // incoming report's spec need not repeat every table/relationship of other retained reports.
    let has_model_ext = p.elements.iter().any(|element| element.slot == "ext" && element.xml.contains("x15:dataModel"));
    if model_data.is_some() || !has_model_ext {
        set_data_model_ext(p, &resolved);
    } else {
        merge_data_model_ext(p, &resolved);
    }
    if updating {
        // A definition kept with the old sheet must move with the relationship; otherwise the
        // destination's relationship names a part its own preserved set cannot resolve.
        move_kept_part(wb, &table_part, sheet_index);
        // One PivotTable part is related from one sheet only.
        remove_other_sheet_rels(wb, &table_part, sheet_index);
    }
    attach_sheet_rel(wb, sheet_index, &table_part)
}

// ================================================================ reading

/// Reads the data-model PivotTables of a package into [`ModelPivotSpec`]s.
///
/// Caches whose source is not the workbook's model are skipped with a warning: a `worksheet` source
/// is a range pivot, and an `external` one whose `connectionId` names a connection that is not the
/// Data Model is a server-backed OLAP pivot — neither is a model pivot this module writes.
/// Calculated members, value filters and member properties are reported as warnings.
pub fn read_model_pivots(bytes: &[u8]) -> Result<(Vec<ModelPivotPartInfo>, ReadReport), IoError> {
    let mut report = ReadReport::default();
    let mut pkg = Package::open(bytes)?;
    let root_rels = pkg.rels("")?;
    let wb_part = root_rels.iter().find(|r| r.kind == "officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
    let Some(wb_xml) = pkg.read_xml(&wb_part)? else {
        return Ok((Vec::new(), report));
    };
    let wb_rels = pkg.rels(&wb_part)?;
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
    let (model_tables, relationships, model_declared) = read_model_extension(&mut pkg, &wb_xml, &wb_rels);
    // Which of the workbook's connections is the Data Model: an OLAP-server cache is external too,
    // and its PivotTable is not one of the model pivots this reads.
    let connections = match wb_rels.iter().find(|r| r.kind == REL_CONNECTIONS && !r.external) {
        Some(rel) => pkg.read_xml(&rel.target)?.map(|x| connections_of(&x)).unwrap_or_default(),
        None => WorkbookConnections::default(),
    };
    let custom_fmts: Vec<(u32, String)> = match wb_rels.iter().find(|r| r.kind == "styles" && !r.external) {
        Some(rel) => match pkg.read_xml(&rel.target)? {
            Some(styles) => styles
                .child("numFmts")
                .map(|formats| formats.kids("numFmt").filter_map(|f| Some((f.attr_u32("numFmtId")?, f.attr("formatCode")?.to_string()))).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        },
        None => Vec::new(),
    };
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
                .find(|r| r.kind == REL_PIVOT_CACHE && !r.external)
                .map(|r| r.target.clone())
                .or_else(|| table_xml.attr_u32("cacheId").and_then(|id| cache_by_id.get(&id).cloned()));
            let Some(cache_part) = cache_part else {
                report.warn(format!("PivotTable {} has no cache; skipped", rel.target));
                continue;
            };
            let Some(cache) = read_cache(&mut pkg, &cache_part, &connections, &mut report)? else { continue };
            if let Some(info) = read_table(&table_xml, &cache, &model_tables, &relationships, &custom_fmts, &mut report) {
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
/// as when the package is read back; the `x15:dataModel` extension's table metadata is read from
/// the workbook's kept `ext` slot so connection names and relationships survive too.
pub fn read_kept_model_pivots(wb: &Workbook) -> Result<(Vec<ModelPivotPartInfo>, ReadReport), IoError> {
    let mut report = ReadReport::default();
    let (model_tables, relationships, model_declared) = kept_model_extension(wb);
    // The sheet that owns each PivotTable part, from the sheets' own kept relationships.
    let mut owners: HashMap<String, String> = HashMap::new();
    for sheet in &wb.sheets {
        for rel in sheet.preserved.as_deref().map(|preserved| preserved.rels.as_slice()).unwrap_or_default() {
            if rel.rel_type == rel_uri(REL_PIVOT_TABLE) && !rel.external {
                owners.insert(rel.target.trim_start_matches('/').to_ascii_lowercase(), sheet.name.clone());
            }
        }
    }
    // A pivot this session attached is kept on the workbook; one read back from a package is kept on
    // its sheet. Both are the workbook's pivots, and both name a cache the workbook keeps.
    let kept = wb.preserved.as_deref();
    let connections = kept_connections(wb)?;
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
            .or_else(|| {
                let cache_id = table_xml.attr_u32("cacheId")?;
                registered_caches(kept?).iter().find(|(id, _)| *id == cache_id).map(|(_, target)| target.trim_start_matches('/').to_string())
            });
        let Some(cache_part) = cache_part else {
            report.warn(format!("PivotTable {} has no cache; skipped", part.name));
            continue;
        };
        let Some(cache_bytes) = kept.and_then(|p| p.parts.iter().find(|kept| kept.name.eq_ignore_ascii_case(&cache_part))) else {
            report.warn(format!("missing part {cache_part}"));
            continue;
        };
        let cache_xml = crate::xml::parse(&cache_bytes.data)?;
        let Some(cache) = read_cache_xml(&cache_xml, &cache_part, &connections, &mut report) else { continue };
        let Some(info) = read_table(&table_xml, &cache, &model_tables, &relationships, &part.num_fmts, &mut report) else { continue };
        out.push(ModelPivotPartInfo { sheet, location: info.0, spec: info.1 });
    }
    if !out.is_empty() && !model_declared {
        report.warn("the workbook has no kept x15:dataModel declaration; the model PivotTable's tables could not be read");
    }
    Ok((out, report))
}

/// The workbook's `xl/connections.xml`, as its kept parts hold it (including a custom part name
/// reached through the workbook's kept `connections` relationship, CodeRabbit, #3412).
fn kept_connections(wb: &Workbook) -> Result<WorkbookConnections, IoError> {
    let Some(preserved) = wb.preserved.as_deref() else { return Ok(WorkbookConnections::default()) };
    let Some(name) = connections_part(preserved) else { return Ok(WorkbookConnections::default()) };
    let Some(part) = preserved.parts.iter().find(|q| crate::package::normalize(&q.name) == crate::package::normalize(&name)) else {
        return Ok(WorkbookConnections::default());
    };
    Ok(connections_of(&crate::xml::parse(&part.data)?))
}

/// What a workbook's connections say about its caches.
#[derive(Default)]
struct WorkbookConnections {
    /// Every id `xl/connections.xml` declares.
    declared: Vec<u32>,
    /// The declared ids that are the workbook's Data Model.
    model: Vec<u32>,
}

impl WorkbookConnections {
    /// Whether a cache naming `connection_id` reads the workbook's model. A workbook that declares
    /// no connections at all cannot be checked, so its external caches are taken as the model's.
    fn names_model(&self, connection_id: u32) -> bool {
        self.declared.is_empty() || self.model.contains(&connection_id)
    }
}

/// The connections of a parsed `xl/connections.xml`: the ids it declares, and the ones that are the
/// workbook's Data Model (named [`MODEL_CONNECTION_NAME`], or carrying an `x15:connection model="1"`
/// entry — a server-backed OLAP connection is neither, and its pivot is not a model pivot).
fn connection_is_model(c: &El) -> bool {
    let named = c.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(MODEL_CONNECTION_NAME));
    let flagged = c.child("extLst").is_some_and(|e| e.kids("ext").any(|x| x.child("connection").is_some_and(|c| c.flag("model", false))));
    let model_command = c.attr("type") == Some("5") && c.child("dbPr").is_some_and(|db| db.attr("command") == Some("Model"));
    named || flagged || model_command
}

fn connections_of(x: &El) -> WorkbookConnections {
    let mut out = WorkbookConnections::default();
    for c in x.kids("connection") {
        let Some(id) = c.attr_u32("id") else { continue };
        out.declared.push(id);
        if connection_is_model(c) {
            out.model.push(id);
        }
    }
    out
}

struct CacheRead {
    connection_id: u32,
    /// Table names the cache declares as dimensions, including columnless tables.
    dimensions: Vec<String>,
    fields: Vec<CacheFieldRead>,
    /// One entry per `cacheHierarchy` element, `None` for the ones a spec cannot name: the
    /// `cacheField/@hierarchy` indices point into this list as written, so holes stay.
    hierarchies: Vec<Option<HierarchyRead>>,
}

struct CacheFieldRead {
    caption: String,
    hierarchy: usize,
    /// One entry per `sharedItems` child, `None` for an item this cannot read. The pivot's
    /// `<item x="..">` and `<x v="..">` indices count those children as the cache writes them, so
    /// an unreadable item keeps its place instead of shifting every later member.
    items: Vec<Option<ModelPivotScalar>>,
}

struct HierarchyRead {
    caption: String,
    /// The measure or column name from `uniqueName`, independent of the caption.
    name: String,
    table: String,
    column: Option<String>,
    measure: bool,
    data_type: ModelPivotDataType,
}

fn read_cache(pkg: &mut Package<'_>, part: &str, connections: &WorkbookConnections, report: &mut ReadReport) -> Result<Option<CacheRead>, IoError> {
    let Some(x) = pkg.read_xml(part)? else {
        report.warn(format!("missing part {part}"));
        return Ok(None);
    };
    Ok(read_cache_xml(&x, part, connections, report))
}

/// [`read_cache`] for an already parsed `pivotCacheDefinition` part.
fn read_cache_xml(x: &El, part: &str, connections: &WorkbookConnections, report: &mut ReadReport) -> Option<CacheRead> {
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
    // An external cache on a connection that is not the workbook's model is a server-backed OLAP
    // pivot: its fields are the server's, not the model's, so it is not one of these.
    if !connections.names_model(connection_id) {
        report.warn(format!("{part} reads connection {connection_id}, which is not the workbook's Data Model; its PivotTable was skipped"));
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
            let table = if measure { h.attr("measureGroup").map(str::to_string).unwrap_or_else(|| table.clone()) } else { table };
            hierarchies.push(Some(HierarchyRead {
                caption: h.attr("caption").unwrap_or(&column).to_string(),
                name: column.clone(),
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
            let mut items: Vec<Option<ModelPivotScalar>> = Vec::new();
            if let Some(shared) = f.child("sharedItems") {
                for item in &shared.children {
                    match item.name.as_str() {
                        "m" => items.push(Some(ModelPivotScalar::Blank)),
                        "n" => {
                            items.push(
                                item.attr("v").and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).map(ModelPivotScalar::Number),
                            );
                        }
                        "b" => items.push(Some(ModelPivotScalar::Boolean(matches!(item.attr("v").unwrap_or("").trim(), "1" | "true")))),
                        "s" | "d" => items.push(Some(ModelPivotScalar::Text(item.attr("v").unwrap_or("").to_string()))),
                        // An `<e>` error item, or anything else, is not a value a spec can name — but
                        // it is still one of the shared items the indices below count.
                        _ => items.push(None),
                    }
                }
            }
            fields.push(CacheFieldRead { caption, hierarchy, items });
        }
    }
    // Table dimensions only: the writer emits the synthetic `<dimension measure="1" name="Measures">`
    // beside them, which is not a table of the model (CodeRabbit, #3412).
    let dimensions = x
        .child("dimensions")
        .map(|list| list.kids("dimension").filter(|d| d.attr("measure") != Some("1")).filter_map(|d| d.attr("name").map(str::to_string)).collect())
        .unwrap_or_default();
    Some(CacheRead { connection_id, dimensions, fields, hierarchies })
}

/// The first axis position of every field of an axis, so a field's members are found without
/// scanning the axis positions once per field (CodeRabbit, #3412).
fn axis_slots(positions: &[usize]) -> HashMap<usize, usize> {
    let mut slots: HashMap<usize, usize> = HashMap::new();
    for (k, position) in positions.iter().enumerate() {
        slots.entry(*position).or_insert(k);
    }
    slots
}

fn parse_unique_name(name: &str) -> Option<(String, String)> {
    let inner = name.strip_prefix('[')?.strip_suffix(']')?;
    let (table, column) = inner.split_once("].[")?;
    Some((table.to_string(), column.to_string()))
}

/// The member text of a unique name such as `[Sales].[Region].&[East]`, for the known field.
/// The field prefix and the final closing bracket are removed, so a member value containing
/// `.&[` is kept whole (CodeRabbit, #3412).
fn member_from_name(name: &str, field: &ModelPivotFieldRef) -> Option<String> {
    let prefix = format!("[{}].[{}].&[", field.table, field.column);
    name.strip_prefix(&prefix)?.strip_suffix(']').map(str::to_string)
}

/// Reads one `<x15:dataModel>` element into the model tables and relationships.
fn collect_model_extension(model: &El, tables: &mut Vec<ModelPivotTable>, relationships: &mut Vec<ModelPivotRelationship>) {
    let mut positions: HashMap<String, usize> = HashMap::new();
    for (index, table) in tables.iter().enumerate() {
        positions.entry(table.name.clone()).or_insert(index);
    }
    if let Some(list) = model.child("modelTables") {
        for t in list.kids("modelTable") {
            let name = t.attr("name").unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let table = ModelPivotTable { name: name.clone(), connection: t.attr("connection").unwrap_or("").to_string(), columns: Vec::new() };
            if let Some(&index) = positions.get(&name) {
                tables[index] = table;
            } else {
                positions.insert(name, tables.len());
                tables.push(table);
            }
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

fn read_model_extension(
    pkg: &mut Package<'_>,
    wb_xml: &El,
    wb_rels: &[crate::package::Rel],
) -> (Vec<ModelPivotTable>, Vec<ModelPivotRelationship>, bool) {
    let _ = pkg;
    let mut tables: Vec<ModelPivotTable> = Vec::new();
    let mut relationships = Vec::new();
    let mut saw_model = false;
    if let Some(exts) = wb_xml.child("extLst") {
        for ext in exts.kids("ext") {
            let Some(model) = ext.child("dataModel") else { continue };
            saw_model = true;
            collect_model_extension(model, &mut tables, &mut relationships);
        }
    }
    let _ = wb_rels;
    (tables, relationships, saw_model)
}

/// The workbook's kept `x15:dataModel` extension, read without serializing the package.
fn kept_model_extension(wb: &Workbook) -> (Vec<ModelPivotTable>, Vec<ModelPivotRelationship>, bool) {
    let mut tables: Vec<ModelPivotTable> = Vec::new();
    let mut relationships = Vec::new();
    let mut saw_model = false;
    let Some(preserved) = wb.preserved.as_deref() else { return (Vec::new(), Vec::new(), false) };
    for element in preserved.elements.iter().filter(|element| element.slot == "ext") {
        let Ok(root) = crate::xml::parse(element.xml.as_bytes()) else { continue };
        let Some(model) = root.child("dataModel") else { continue };
        saw_model = true;
        collect_model_extension(model, &mut tables, &mut relationships);
    }
    (tables, relationships, saw_model)
}

/// First custom format code for each ID, matching the first entry a linear scan found.
fn custom_format_codes(fmts: &[(u32, String)]) -> HashMap<u32, &str> {
    let mut codes = HashMap::new();
    for (id, code) in fmts {
        codes.entry(*id).or_insert(code.as_str());
    }
    codes
}

fn read_table(
    x: &El,
    cache: &CacheRead,
    model_tables: &[ModelPivotTable],
    relationships: &[ModelPivotRelationship],
    fmts: &[(u32, String)],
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

    // Layout and subtotals from the first field on each axis. The Values field (`x="-2"`) is not
    // an axis field: an axis that leads with it must find the first real field behind it instead
    // of reading no first field at all (eliets2, #3412).
    let pivot_fields: Vec<&El> = x.child("pivotFields").map(|p| p.kids("pivotField").collect()).unwrap_or_default();
    let first_on = |list: &str| -> Option<&El> {
        let index = x.child(list)?.kids("field").find_map(|f| f.attr_i64("x").filter(|i| *i >= 0))?;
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

    // Columns from the cache hierarchies, grouped into tables. A name-to-position map keeps the
    // dimension, measure-home and column lookups out of the table list, which a cache with many
    // tables would otherwise scan once per entry (CodeRabbit, #3412). The first table of a name
    // keeps its position, as the list scan did.
    let mut tables: Vec<ModelPivotTable> = model_tables.to_vec();
    let mut table_pos: HashMap<String, usize> = HashMap::new();
    for (i, table) in tables.iter().enumerate() {
        table_pos.entry(table.name.clone()).or_insert(i);
    }
    for name in &cache.dimensions {
        if !table_pos.contains_key(name) {
            table_pos.insert(name.clone(), tables.len());
            tables.push(ModelPivotTable { name: name.clone(), connection: String::new(), columns: Vec::new() });
        }
    }
    for h in cache.hierarchies.iter().flatten() {
        if h.measure {
            if !h.table.is_empty() && !table_pos.contains_key(&h.table) {
                table_pos.insert(h.table.clone(), tables.len());
                tables.push(ModelPivotTable { name: h.table.clone(), connection: String::new(), columns: Vec::new() });
            }
            spec.measures.push(ModelPivotMeasure { table: h.table.clone(), name: h.name.clone(), formula: String::new(), number_format: None });
            continue;
        }
        let index = match table_pos.get(&h.table) {
            Some(&index) => index,
            None => {
                table_pos.insert(h.table.clone(), tables.len());
                tables.push(ModelPivotTable { name: h.table.clone(), connection: String::new(), columns: Vec::new() });
                tables.len() - 1
            }
        };
        let entry = &mut tables[index];
        if let Some(column) = &h.column {
            entry.columns.push(ModelPivotColumn { name: column.clone(), caption: h.caption.clone(), data_type: h.data_type });
        }
    }
    spec.tables = tables;
    let endpoints: HashSet<(&str, &str)> =
        spec.tables.iter().flat_map(|table| table.columns.iter().map(move |column| (table.name.as_str(), column.name.as_str()))).collect();
    spec.relationships.retain(|relationship| {
        endpoints.contains(&(relationship.from_table.as_str(), relationship.from_column.as_str()))
            && endpoints.contains(&(relationship.to_table.as_str(), relationship.to_column.as_str()))
    });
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
    // An axis's members in the order its pivot items list them: `<rowItems>`/`<colItems>` hold one
    // `<i>` per rendered tuple, whose `<x>` entries are the shared-item indexes of the axis fields in
    // the order those fields sit on the axis. Cache order is only the fallback for a pivot with no
    // item list; placeholders for items this cannot read are dropped once the indexes have resolved.
    let pivot_item_x: Vec<Vec<Option<u32>>> = (0..cache.fields.len())
        .map(|index| {
            pivot_fields
                .get(index)
                .and_then(|field| field.child("items"))
                .map(|items| items.kids("item").map(|item| item.attr_u32("x")).collect())
                .unwrap_or_default()
        })
        .collect();
    let members_of = |tag: &str, positions: &[usize]| -> Vec<Vec<ModelPivotScalar>> {
        let mut out: Vec<Vec<ModelPivotScalar>> = positions.iter().map(|_| Vec::new()).collect();
        let mut seen: Vec<HashSet<ScalarId>> = positions.iter().map(|_| HashSet::new()).collect();
        let Some(items) = x.child(tag) else { return out };
        for item in items.kids("i").filter(|i| i.attr("t") != Some("grand")) {
            let offset = item.attr_u32("r").map(|r| r as usize).unwrap_or(0);
            for (k, idx) in item.kids("x").enumerate() {
                let Some(&position) = positions.get(k + offset) else { break };
                let value = idx.attr_i64("v").unwrap_or(0).try_into().ok().and_then(|v: usize| {
                    let field = cache.fields.get(position)?;
                    let shared = match pivot_fields.get(position).and_then(|p| p.child("items")) {
                        Some(_) => pivot_item_x.get(position)?.get(v).copied().flatten()? as usize,
                        None => v,
                    };
                    field.items.get(shared).cloned().flatten()
                });
                let Some(value) = value else { continue };
                // Membership is tracked apart from the output list, so each item is checked in
                // constant instead of scanning the growing result (CodeRabbit, #3412).
                let Some(slot) = k.checked_add(offset).filter(|slot| *slot < seen.len()) else { continue };
                if seen[slot].insert(value.identity()) {
                    out[slot].push(value);
                }
            }
        }
        out
    };
    let cache_members = |position: usize| -> Vec<ModelPivotScalar> {
        cache.fields.get(position).map(|f| f.items.iter().flatten().cloned().collect()).unwrap_or_default()
    };
    let axis_positions = |list: &str| -> Vec<usize> {
        x.child(list).map(|f| f.kids("field").filter_map(|f| f.attr_i64("x").filter(|i| *i >= 0).map(|i| i as usize)).collect()).unwrap_or_default()
    };
    if let Some(rows) = x.child("rowFields") {
        let positions = axis_positions("rowFields");
        let shown = members_of("rowItems", &positions);
        let slots = axis_slots(&positions);
        for f in rows.kids("field") {
            if f.attr_i64("x") == Some(-2) {
                report.warn(format!("model PivotTable \"{}\": Σ Values on rows is not supported", spec.name));
                continue;
            }
            let Some(idx) = f.attr_i64("x").filter(|i| *i >= 0).map(|i| i as usize) else { continue };
            let Some(r) = field_ref(idx) else { continue };
            // The field's members in display order; cache order when the pivot lists none.
            let members = slots.get(&idx).and_then(|k| shown.get(*k)).filter(|m| !m.is_empty()).cloned().unwrap_or_else(|| cache_members(idx));
            spec.row_fields.push(r);
            spec.row_members.push(members);
        }
    }
    if let Some(cols) = x.child("colFields") {
        let positions = axis_positions("colFields");
        let shown = members_of("colItems", &positions);
        let slots = axis_slots(&positions);
        for f in cols.kids("field") {
            if f.attr_i64("x") == Some(-2) {
                continue;
            }
            let Some(idx) = f.attr_i64("x").filter(|i| *i >= 0).map(|i| i as usize) else { continue };
            let Some(r) = field_ref(idx) else { continue };
            let members = slots.get(&idx).and_then(|k| shown.get(*k)).filter(|m| !m.is_empty()).cloned().unwrap_or_else(|| cache_members(idx));
            spec.column_fields.push(r);
            spec.column_members.push(members);
        }
    }
    if let Some(pages) = x.child("pageFields") {
        for page in pages.kids("pageField") {
            let Some(idx) = page.attr_u32("fld").map(|i| i as usize) else { continue };
            let Some(field) = field_ref(idx) else { continue };
            let field_def_items: &[Option<ModelPivotScalar>] = cache.fields.get(idx).map(|f| f.items.as_slice()).unwrap_or(&[]);
            let multi = pivot_fields.get(idx).is_some_and(|p| p.flag("multipleItemSelectionAllowed", false));
            // Excel's `(All)` is the hierarchy's `[All]` member, whose unique name carries no `.&[...]`
            // of a real member. That, not the caption, is what says nothing is filtered: a member can
            // genuinely be called `All`.
            let member = member_from_name(page.attr("name").unwrap_or(""), &field);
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
                            .filter_map(|x| field_def_items.get(x).and_then(|v| v.clone()))
                            .collect()
                    })
                    .unwrap_or_default()
            } else if let Some(item) = page.attr_u32("item").map(|i| i as usize) {
                let shared = pivot_item_x.get(idx).and_then(|list| list.get(item)).and_then(|x| *x).map(|x| x as usize).unwrap_or(item);
                field_def_items.get(shared).cloned().flatten().into_iter().collect()
            } else if let Some(text) = member.as_deref() {
                // The typed shared item is what keeps a boolean a boolean and a blank a blank; the
                // member text alone is all a cache without shared items can say.
                let typed = field_def_items.iter().flatten().find(|v| esc_scalar(v) == text).cloned();
                vec![typed.unwrap_or_else(|| ModelPivotScalar::Text(text.to_string()))]
            } else {
                Vec::new()
            };
            if allowed.is_empty() && member.is_some() {
                report.warn(format!(
                    "model PivotTable \"{}\": the filter on {}[{}] could not be read from the cache's shared items",
                    spec.name, field.table, field.column
                ));
            }
            spec.filters.push(ModelPivotFilter {
                field,
                include_blank: allowed.iter().any(|v| matches!(v, ModelPivotScalar::Blank)),
                // A page field naming no member and no item is Excel's `(All)`. An explicit
                // selection that could not be recovered is not `(All)`.
                all: allowed.is_empty() && member.is_none() && page.attr("item").is_none() && !multi,
                allowed: allowed.into_iter().filter(|v| !matches!(v, ModelPivotScalar::Blank)).collect(),
            });
        }
    }
    let fmt_codes = custom_format_codes(fmts);
    if let Some(data) = x.child("dataFields") {
        for f in data.kids("dataField") {
            let Some(idx) = f.attr_u32("fld").map(|i| i as usize) else { continue };
            let Some(cf) = cache.fields.get(idx) else { continue };
            let name = cache.hierarchies.get(cf.hierarchy).and_then(|h| h.as_ref()).map(|h| h.name.clone()).unwrap_or_else(|| cf.caption.clone());
            if !cache.hierarchies.get(cf.hierarchy).and_then(|h| h.as_ref()).is_some_and(|h| h.measure) {
                report.warn(format!("model PivotTable \"{}\": implicit measures on columns are not supported", spec.name));
                continue;
            }
            // The data field's own `name` is its caption; two values over one measure keep their
            // separate captions this way (CodeRabbit, #3412).
            let caption = f.attr("name").filter(|caption| !caption.trim().is_empty()).map(str::to_string).unwrap_or_else(|| cf.caption.clone());
            let number_format = f
                .attr_u32("numFmtId")
                .and_then(|id| builtin_num_fmt_code(id).map(str::to_string).or_else(|| fmt_codes.get(&id).map(|code| (*code).to_string())));
            spec.values.push(ModelPivotValue { measure: name, caption, number_format });
        }
    }
    Some((loc.start, spec))
}
