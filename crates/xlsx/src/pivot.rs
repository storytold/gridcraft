//! PivotTables: pivot cache definitions and records (ECMA-376 Part 1 §18.10.1) and PivotTable
//! definitions (§18.10.1.73), written from the model's [`PivotTable`]s and read back into them.
//!
//! Writing: one cache per PivotTable, with a records snapshot of the source list (omitted, with
//! `saveData="0"`, for very large sources) and `refreshOnLoad="1"` so a reader recomputes the
//! report from the source on open. Fields used on an axis get shared items (or, for date
//! grouping, `fieldGroup` group items) so the table's `<items>` can refer to them. The report
//! cells the engine wrote stay on the sheet as plain cells.
//!
//! Distinct Count: SpreadsheetML's subtotal list has no distinct count (Excel has one only for
//! PivotTables on its Data Model, whose binary model part we don't write). Such a value field is
//! written as `subtotal="count"` with a GridCraft `extLst` marker ([`EXT_GC_DATA_FIELD`]) that
//! GridCraft reads back as Distinct Count; other readers ignore the unknown extension. The cache
//! of a PivotTable with a Distinct Count field is written without `refreshOnLoad`, so Excel opens
//! it showing the distinct counts already on the sheet. A Refresh in Excel recomputes the field as
//! Count.
//!
//! Filter selections: selected items missing from the current source are retained in the cache
//! field's `<sharedItems>` so standard `<pageField item>` / `<item h="1">` filters preserve them
//! in both GridCraft and Excel. When an explicit selection cannot be represented faithfully by
//! standard OOXML alone (every item visible, an empty selection, or a grouped or capped field
//! whose selection includes a missing item), it is recorded in a GridCraft `pivotField` extension
//! ([`EXT_GC_FIELD`]) that is read back only when it agrees with the standard OOXML filter on that field:
//! it selects exactly the items shown, or, when no item is hidden, every current item or none of
//! them. `<item h="1">` still filters the current items for other apps.
//!
//! Reading: the cache's source and field names plus the table's areas, functions, show-values-as,
//! layout flags, grand totals and style become a model [`PivotTable`]. Anything we don't model
//! (OLAP sources, calculated fields, numeric grouping…) becomes a warning.
//!
//! A PivotTable whose source is a range or name in another workbook (its cache's
//! `worksheetSource` has an `r:id` to an `externalLinkPath` relationship), a data connection or
//! the workbook's Data Model (`cacheSource type="external"` with a `connectionId` in
//! `xl/connections.xml`) is not modelled: GridCraft never opens the other workbook, runs the
//! connection or loads the model, so it couldn't refresh it. [`read_pivots`] reports it instead,
//! and `passthrough` keeps its PivotTable, cache and records parts unchanged (with the Data Model
//! for a PivotTable on the model).

use std::collections::HashMap;
use std::fmt::Write as _;

use gridcraft_core::date::{datetime_from_serial, iso_ymd, serial_from_iso_ymd};
use gridcraft_core::{CellRef, DateSystem, RangeRef, Value, number_to_text};
use gridcraft_formula::quote_sheet;
use gridcraft_model::{
    PivotCalcField, PivotDateGroup, PivotField, PivotFilter, PivotFunc, PivotLayout, PivotScopeItem, PivotShowAs, PivotSort, PivotTable, PivotValue,
    Workbook,
};

use crate::read::Ctx;
use crate::write::{NS_MAIN, NS_REL, Out, Rels, XML_DECL, abs_range};
use crate::xml::{El, decode_xstring, encode_xstring, esc_attr};
use crate::{CellText, IoError};

mod names;
mod read;
mod write;

#[cfg(test)]
pub(crate) use names::cached_names;
pub use read::{CachesIn, ExternalPivot, KeptSource, read_pivots};
pub use write::{PivotWriter, recover_cache_texts};

pub const CT_PIVOT_TABLE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml";
pub const CT_PIVOT_CACHE_DEF: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml";
pub const CT_PIVOT_CACHE_REC: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml";

/// Largest source block scanned for a cache (cells); bigger sources are not written.
const MAX_SOURCE_CELLS: u64 = 10_000_000;
/// Largest records snapshot written (cells); bigger caches are written without records.
const MAX_RECORD_CELLS: u64 = 2_000_000;
/// Most shared items kept per field (Excel's limit is 1,048,576 unique items).
const MAX_ITEMS: usize = 1_048_576;
/// Most cache fields read.
const MAX_FIELDS: usize = 16_384;
/// The `x14:dataField` extension (Excel 2010 show-values-as additions such as rank).
const EXT_X14_DATA_FIELD: &str = "{E15A36E0-9728-4e99-A89B-3F7291B0FE68}";
/// The `x14:pivotField` extension (Repeat Item Labels: `fillDownLabels`).
const EXT_X14_FIELD: &str = "{2946ED86-A175-432a-8AC1-64E0C546D7DE}";
/// The `x14:pivotTableDefinition` extension (Show the Values row: `hideValuesRow`).
const EXT_X14_TABLE: &str = "{962EF5D1-5CA2-4c93-8EF4-DBF5C05439D2}";
/// The `xpdl:pivotTableDefinition16` extension: the table's default subtotal setting
/// (`EnabledSubtotalsDefault`) when its fields override it.
const EXT_XPDL_TABLE: &str = "{747A6164-185A-40DC-8AA5-F01512510D54}";
const NS_XPDL: &str = "http://schemas.microsoft.com/office/spreadsheetml/2016/pivotdefaultlayout";
/// The field index of the Values (data) field in pivot areas and `<colFields>` is -2, which
/// `<reference field>` stores unsigned.
const VALUES_FIELD: &str = "4294967294";
/// `<pivotField>` attributes that turn on a custom subtotal function.
const CUSTOM_SUBTOTALS: [&str; 11] = [
    "sumSubtotal",
    "countASubtotal",
    "avgSubtotal",
    "maxSubtotal",
    "minSubtotal",
    "productSubtotal",
    "countSubtotal",
    "stdDevSubtotal",
    "stdDevPSubtotal",
    "varSubtotal",
    "varPSubtotal",
];
const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
/// GridCraft's `dataField` extension: `<gc:summary func="distinctCount"/>` marks a value field
/// written as `subtotal="count"` as a Distinct Count (see the module documentation).
const EXT_GC_DATA_FIELD: &str = "{80B1AD42-0C9F-45FF-B109-D57FB0F4F0B4}";
/// GridCraft's `pivotField` extension: `<gc:filter><gc:item v="..."/></gc:filter>` keeps an
/// explicit filter selection that `<pageField item>` and `<item h="1">` can't hold in full (see the
/// module documentation).
const EXT_GC_FIELD: &str = "{5F2E6D18-9A4B-4C73-B81E-3D0A7F64C295}";
const NS_GC: &str = "https://github.com/storytold/gridcraft/ns/pivot/2026";

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// ================================================================ shared helpers

/// The pivot item label of a value (blank shows as "(blank)").
fn label(v: &Value) -> String {
    match v {
        Value::Empty => "(blank)".into(),
        Value::Number(n) => number_to_text(*n),
        Value::Text(t) => t.to_string(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
        Value::Array(_) => label(&v.scalar()),
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn func_name(f: PivotFunc) -> &'static str {
    match f {
        PivotFunc::Sum => "sum",
        PivotFunc::Count => "count",
        PivotFunc::Average => "average",
        PivotFunc::Max => "max",
        PivotFunc::Min => "min",
        PivotFunc::Product => "product",
        PivotFunc::CountNumbers => "countNums",
        // The file format's subtotal list has no distinct count (Excel keeps it in a Data Model
        // extension), so the nearest function is written, with a GridCraft extension that marks
        // the field as Distinct Count (see the module documentation).
        PivotFunc::DistinctCount => "count",
        PivotFunc::StdDev => "stdDev",
        PivotFunc::StdDevP => "stdDevp",
        PivotFunc::Var => "var",
        PivotFunc::VarP => "varp",
    }
}

fn func_from(s: &str) -> Option<PivotFunc> {
    Some(match s {
        "sum" => PivotFunc::Sum,
        "count" => PivotFunc::Count,
        "average" => PivotFunc::Average,
        "max" => PivotFunc::Max,
        "min" => PivotFunc::Min,
        "product" => PivotFunc::Product,
        "countNums" => PivotFunc::CountNumbers,
        "stdDev" => PivotFunc::StdDev,
        "stdDevp" => PivotFunc::StdDevP,
        "var" => PivotFunc::Var,
        "varp" => PivotFunc::VarP,
        _ => return None,
    })
}

fn func_caption(f: PivotFunc) -> &'static str {
    match f {
        PivotFunc::Sum => "Sum",
        PivotFunc::Count => "Count",
        PivotFunc::Average => "Average",
        PivotFunc::Max => "Max",
        PivotFunc::Min => "Min",
        PivotFunc::Product => "Product",
        PivotFunc::CountNumbers => "Count",
        PivotFunc::DistinctCount => "Distinct Count",
        PivotFunc::StdDev => "StdDev",
        PivotFunc::StdDevP => "StdDevp",
        PivotFunc::Var => "Var",
        PivotFunc::VarP => "Varp",
    }
}

fn group_by_name(g: PivotDateGroup) -> &'static str {
    match g {
        PivotDateGroup::Years => "years",
        PivotDateGroup::Quarters => "quarters",
        PivotDateGroup::Months => "months",
        PivotDateGroup::Days => "days",
        PivotDateGroup::None => "range",
    }
}

fn group_caption(g: PivotDateGroup) -> &'static str {
    match g {
        PivotDateGroup::Years => "Years",
        PivotDateGroup::Quarters => "Quarters",
        PivotDateGroup::Months => "Months",
        PivotDateGroup::Days => "Days",
        PivotDateGroup::None => "Group",
    }
}

/// `2024-03-05T00:00:00` for a date serial; a time alone is on `1899-12-30` (see [`iso_ymd`]).
fn iso(sys: DateSystem, serial: f64) -> Option<String> {
    let d = datetime_from_serial(sys, serial)?;
    let (y, m, day) = iso_ymd(sys, d.year, d.month, d.day);
    Some(format!("{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}", d.hour, d.minute, d.second))
}

/// `3/5/2024` for a date serial (group boundary captions).
fn mdy(sys: DateSystem, serial: f64) -> String {
    match datetime_from_serial(sys, serial) {
        Some(d) => format!("{}/{}/{}", d.month, d.day, d.year),
        None => number_to_text(serial),
    }
}

// ================================================================ writing

/// Identity of a shared item (text items match case-insensitively, as in Excel).
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Blank,
    Num(u64),
    Text(String),
    Bool(bool),
    Err(&'static str),
}

fn key(v: &Value) -> Key {
    match v {
        Value::Empty => Key::Blank,
        Value::Number(n) => Key::Num(if *n == 0.0 { 0 } else { n.to_bits() }),
        Value::Text(t) => Key::Text(t.to_lowercase()),
        Value::Bool(b) => Key::Bool(*b),
        Value::Error(e) => Key::Err(e.as_str()),
        Value::Array(_) => key(&v.scalar()),
    }
}
