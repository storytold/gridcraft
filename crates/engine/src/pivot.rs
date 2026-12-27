//! PivotTables: reading the source list, grouping and aggregating, laying out the report and
//! writing it onto the sheet as static, styled cells.
//!
//! Behaviour follows Excel's documented PivotTable model (rows/columns/values/filters areas,
//! Compact/Outline/Tabular layouts, subtotals, grand totals, show-values-as); the code and the
//! look (our own palette) are original.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use gridcraft_core::date::datetime_from_serial;
pub use gridcraft_core::quote_sheet;
use gridcraft_core::{CellError, CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value, number_to_text, split_sheet};
use gridcraft_model::{
    BorderLine, BorderStyle, Cell, Chart, Color, DefinedName, Fill, HAlign, NumFmt, PivotDataCell, PivotDateGroup, PivotField, PivotFilter,
    PivotFunc, PivotItemRef, PivotLayout, PivotLookup, PivotShowAs, PivotSort, PivotTable, PivotValue, Series, Sheet, Style, StyleId, Workbook,
};

use gridcraft_xlsx::PivotConflict;

use crate::pivot_calc::CalcSet;

mod charts;
mod compute;
mod items;
mod output;
mod repair;

pub(crate) use repair::validate_repair;

use charts::rebind_charts;
pub use charts::{chart_link, chart_series, clear_output, links_to, parse_chart_link};
use compute::compute_from;
pub use compute::{NOT_A_VALUE_CELL, detail_cells, detail_records};
pub use items::{distinct_labels, func_caption, item_label};
#[cfg(test)]
use output::data_cols_exceed_sheet;
pub use output::{CellKind, OutCell, Output, RowKind};
use output::{cell_style, look};
/// Largest source block read (cells).
pub const MAX_SOURCE_CELLS: u64 = 10_000_000;
/// Largest report written (cells).
pub const MAX_OUTPUT_CELLS: u64 = 2_000_000;
/// Most fields in the Rows plus Columns areas.
pub const MAX_AXIS_FIELDS: usize = 32;
/// Most fields in the Values area.
pub const MAX_VALUE_FIELDS: usize = 256;
/// Most report value cells a report may have (every one is indexed for GETPIVOTDATA; bigger
/// reports are rejected).
pub const MAX_INDEXED_CELLS: usize = 1_000_000;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// ---------------------------------------------------------------- source

pub(crate) fn source_header_col(headers: &[String], name: &str) -> Option<usize> {
    headers.iter().position(|h| h.eq_ignore_ascii_case(name)).or_else(|| {
        let mut found = headers.iter().enumerate().filter(|(_, h)| h.trim().to_lowercase() == name.trim().to_lowercase());
        match (found.next(), found.next()) {
            (Some((i, _)), None) => Some(i),
            _ => None,
        }
    })
}

/// The source list: header names, per-column number formats and the records.
#[derive(Clone, Debug)]
pub struct Source {
    pub sheet: usize,
    pub range: RangeRef,
    pub headers: Vec<String>,
    pub formats: Vec<String>,
    /// Every non-blank value in the column is a number.
    pub numeric: Vec<bool>,
    /// Numeric with a date number format.
    pub dates: Vec<bool>,
    pub rows: Vec<Vec<Value>>,
    /// The sheet row of each record (blank rows are skipped).
    pub record_rows: Vec<u32>,
}

impl Source {
    /// The column named `name`: the exact header (case-insensitive) first, then, when exactly one
    /// header matches it without its leading and trailing spaces, that one (so `Region` finds
    /// `Region `).
    pub fn col(&self, name: &str) -> Option<usize> {
        source_header_col(&self.headers, name)
    }
    /// `name` has no exact header and several match it without outer spaces.
    pub(crate) fn is_ambiguous(&self, name: &str) -> bool {
        let key = name.trim().to_lowercase();
        self.col(name).is_none() && self.headers.iter().any(|h| h.trim().to_lowercase() == key)
    }
    /// Per record: the column's cell is a number whose own format is a date (Excel caches such
    /// a number as `<d>` and sorts it after errors), and no cell of the column holds that number
    /// with a non-date format: a number in any General cell is a number item, whatever the row
    /// order or report filter. Looks up each distinct style once.
    pub fn date_cells(&self, wb: &Workbook, col: usize) -> Vec<bool> {
        let (Some(sh), Ok(off)) = (wb.sheet(self.sheet), u32::try_from(col)) else {
            return vec![false; self.rows.len()];
        };
        let c = self.range.start.col + off;
        let mut memo: HashMap<StyleId, bool> = HashMap::new();
        let mut dates: Vec<bool> = self
            .rows
            .iter()
            .zip(&self.record_rows)
            .map(|(rec, &row)| {
                rec.get(col).is_some_and(Value::is_number)
                    && *memo
                        .entry(sh.style_id(CellRef::new(row, c)))
                        .or_insert_with_key(|id| crate::display::number_format(wb.styles.get(*id).num_fmt.as_str()).is_date())
            })
            .collect();
        if !dates.contains(&true) {
            return dates;
        }
        let number = |rec: &Vec<Value>| match rec.get(col) {
            Some(Value::Number(n)) => Some(n.to_bits()),
            _ => None,
        };
        let general: HashSet<u64> = dates.iter().zip(&self.rows).filter(|(d, _)| !**d).filter_map(|(_, rec)| number(rec)).collect();
        if !general.is_empty() {
            for (d, rec) in dates.iter_mut().zip(&self.rows) {
                if *d && number(rec).is_some_and(|n| general.contains(&n)) {
                    *d = false;
                }
            }
        }
        dates
    }
}

/// Absolute reference text for a range on a sheet: `Sheet1!$A$1:$E$20`.
pub fn range_text(sheet_name: &str, r: RangeRef) -> String {
    let abs = |c: CellRef| format!("${}${}", gridcraft_core::col_to_letters(c.col), c.row as u64 + 1);
    format!("{}!{}:{}", quote_sheet(sheet_name), abs(r.start), abs(r.end))
}

/// Resolves source text (range, table name or defined name) to (sheet, range including header).
pub fn resolve_source(wb: &Workbook, text: &str, default_sheet: usize) -> Result<(usize, RangeRef), String> {
    resolve_source_with_names(wb, text, default_sheet, |_| {})
}

/// Resolves a source and visits the names followed along the supported alias chain.
pub(crate) fn resolve_source_with_names(
    wb: &Workbook,
    text: &str,
    default_sheet: usize,
    mut visit: impl FnMut(&DefinedName),
) -> Result<(usize, RangeRef), String> {
    resolve_inner(wb, text, default_sheet, 0, &mut visit)
}

fn resolve_inner(
    wb: &Workbook,
    text: &str,
    default_sheet: usize,
    depth: u32,
    visit: &mut impl FnMut(&DefinedName),
) -> Result<(usize, RangeRef), String> {
    const INVALID: &str = "The reference isn't valid.";
    let t = text.trim().trim_start_matches('=').trim();
    if t.is_empty() || depth > 4 {
        return Err(INVALID.into());
    }
    if let Some((si, ti)) = wb.table(t)
        && let Some(tb) = wb.sheet(si).and_then(|s| s.tables.get(ti))
    {
        if !tb.header_row {
            return Err("The table needs a header row to be used as a PivotTable source.".into());
        }
        let end_row = tb.range.end.row.saturating_sub(tb.totals_row as u32).max(tb.range.start.row);
        return Ok((si, RangeRef::new(tb.range.start, CellRef::new(end_row, tb.range.end.col))));
    }
    let (sheet, body) = split_sheet(t);
    if let Some(r) = RangeRef::parse(body) {
        let si = match sheet {
            Some(n) => wb.sheet_index(&n).ok_or_else(|| INVALID.to_string())?,
            None => default_sheet,
        };
        let sh = wb.sheet(si).ok_or_else(|| INVALID.to_string())?;
        let r = if r.is_full_cols() || r.is_full_rows() {
            let used = sh.used_range().ok_or_else(|| INVALID.to_string())?;
            r.intersection(&used).ok_or_else(|| INVALID.to_string())?
        } else {
            r
        };
        return Ok((si, r));
    }
    if sheet.is_none()
        && let Some(n) = wb.name(t, default_sheet)
    {
        visit(n);
        return resolve_inner(wb, &n.formula, default_sheet, depth + 1, visit);
    }
    Err(INVALID.into())
}

const FIELD_NAME_ERR: &str =
    "The PivotTable field name is not valid. To create a PivotTable, you must use data that is organized as a list with labeled columns.";

/// Reads canonical header identities without reading source records.
///
/// Empty headers remain empty so source-repair identity checks can inspect an otherwise
/// invalid old source. Ordinary source reads still reject them. Duplicate suffixes use
/// the same bounded algorithm for both validation paths.
pub(crate) fn source_headers(wb: &Workbook, si: usize, r: RangeRef) -> Result<Vec<String>, String> {
    if r.count() > MAX_SOURCE_CELLS {
        return Err("The source range is too large for a PivotTable.".into());
    }
    let sh = wb.sheet(si).ok_or("The reference isn't valid.")?;
    let mut headers: Vec<String> = Vec::new();
    // Names taken so far (lower-case), and the next suffix to try for each repeated header, so
    // that thousands of equal headers don't take cubic time.
    let mut taken: HashSet<String> = HashSet::new();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    for c in r.start.col..=r.end.col {
        // Excel names the field by the header as it is, spaces included.
        let h = crate::display::cell_text(wb, sh, CellRef::new(r.start.row, c));
        if h.trim().is_empty() {
            headers.push(String::new());
            continue;
        }
        let key = h.to_ascii_lowercase();
        let mut n = h.clone();
        let mut k = next_suffix.get(&key).copied().unwrap_or(2);
        while taken.contains(&n.to_ascii_lowercase()) {
            n = format!("{h}{k}");
            k += 1;
        }
        next_suffix.insert(key, k);
        taken.insert(n.to_ascii_lowercase());
        headers.push(n);
    }
    Ok(headers)
}

/// Compare the engine's membership test with the raw keys XLSX uses for shared items.
/// A valid field name alone cannot detect two records collapsing into one item.
pub(crate) fn xlsx_binding_conflict(
    wb: &Workbook,
    sheet: &Sheet,
    range: RangeRef,
    pivot: &PivotTable,
    headers: &[String],
    calculated: &CalcSet,
    known: &mut dyn FnMut(PivotConflict) -> bool,
) -> Option<String> {
    let column = |name: &str| source_header_col(headers, name);
    if let Some(reason) = gridcraft_xlsx::pivot_source_cache_conflict(sheet, range, pivot, column, calculated.formula_bindings(), known) {
        return Some(reason);
    }
    for (pos, filter) in pivot.filters.iter().enumerate() {
        let Some(selected) = &filter.selected else { continue };
        let Some(offset) = column(&filter.source_col) else { continue };
        let axis = pivot.rows.iter().chain(&pivot.columns).find(|f| f.source_col.eq_ignore_ascii_case(&filter.source_col));
        if axis.is_some_and(|f| f.date_group != PivotDateGroup::None) || range.start.row == range.end.row {
            continue;
        }
        let col = range.start.col + offset as u32;
        let first = range.start.row + 1;
        let format = wb.styles.get(sheet.style_id(CellRef::new(first, col))).num_fmt.as_str();
        let wanted: HashSet<_> = selected.iter().map(|s| s.to_ascii_lowercase()).collect();
        let keys: HashSet<_> = selected.iter().map(|s| s.to_lowercase()).collect();
        for row in first..=range.end.row {
            let value = sheet.value(CellRef::new(row, col)).scalar();
            let (displayed, key) = match &value {
                Value::Number(n) => (item_label(wb, &value, PivotDateGroup::None, format), number_to_text(*n).to_ascii_lowercase()),
                Value::Text(text) => (text.to_string(), text.to_lowercase()),
                _ => continue,
            };
            let in_report = wanted.contains(&displayed.to_ascii_lowercase());
            if in_report != keys.contains(&key) && !known(PivotConflict::FilterMembership { filter: pos, row, in_report }) {
                return Some(format!("field `{}` cannot keep its XLSX filter selection. Use distinct, matching item labels", filter.source_col));
            }
        }
    }
    None
}

/// The engine check used both by save and by the post-recalculation repair check.
pub(crate) fn report_binding_conflict(wb: &Workbook, si: usize, pivot: &PivotTable, known: &mut dyn FnMut(PivotConflict) -> bool) -> Option<String> {
    if pivot.filters.is_empty() && pivot.rows.is_empty() && pivot.columns.is_empty() && pivot.values.is_empty() && pivot.calculated_fields.is_empty()
    {
        return None;
    }
    let (index, range) = resolve_source(wb, &pivot.source, si).ok()?;
    let headers = source_headers(wb, index, range).ok()?;
    xlsx_binding_conflict(wb, wb.sheet(index)?, range, pivot, &headers, &CalcSet::new(pivot, &headers), known)
}

/// Rejects a save when a retained field still resolves in the engine but would bind differently
/// in XLSX. A stale selection that no longer resolves in the engine keeps its prior behavior.
pub(crate) fn validate_xlsx_source_bindings(wb: &Workbook) -> Result<(), String> {
    for (pivot_sheet, sheet) in wb.sheets.iter().enumerate() {
        for pivot in &sheet.pivots {
            if let Some(reason) = report_binding_conflict(wb, pivot_sheet, pivot, &mut |_| false) {
                return Err(format!("cannot save PivotTable `{}`: {reason}", pivot.name));
            }
        }
    }
    Ok(())
}

/// Native refresh requires a label even on columns outside the layout.
fn complete_headers(headers: &[String]) -> bool {
    headers.iter().all(|header| !header.is_empty())
}

/// Reads the source list.
pub fn read_source(wb: &Workbook, text: &str, default_sheet: usize) -> Result<Source, String> {
    let (si, r) = resolve_source(wb, text, default_sheet)?;
    let sh = wb.sheet(si).ok_or("The reference isn't valid.")?;
    if r.count() > MAX_SOURCE_CELLS {
        return Err("The source range is too large for a PivotTable.".into());
    }
    let headers = source_headers(wb, si, r)?;
    if !complete_headers(&headers) {
        return Err(FIELD_NAME_ERR.into());
    }
    let mut formats = Vec::new();
    for c in r.start.col..=r.end.col {
        let fmt = if r.end.row > r.start.row {
            wb.styles.get(sh.style_id(CellRef::new(r.start.row + 1, c))).num_fmt.as_str().to_string()
        } else {
            "General".into()
        };
        formats.push(fmt);
    }
    let w = headers.len();
    let mut rows = Vec::new();
    let mut record_rows = Vec::new();
    let mut numeric = vec![true; w];
    let mut any = vec![false; w];
    if r.end.row > r.start.row {
        for row in r.start.row + 1..=r.end.row {
            let rec: Vec<Value> = (r.start.col..=r.end.col).map(|c| sh.value(CellRef::new(row, c)).scalar()).collect();
            if rec.iter().all(Value::is_empty) {
                continue;
            }
            for (i, v) in rec.iter().enumerate() {
                if !v.is_empty() {
                    if let Some(a) = any.get_mut(i) {
                        *a = true;
                    }
                    if !v.is_number()
                        && let Some(n) = numeric.get_mut(i)
                    {
                        *n = false;
                    }
                }
            }
            record_rows.push(row);
            rows.push(rec);
        }
    }
    for (n, a) in numeric.iter_mut().zip(any.iter()) {
        *n = *n && *a;
    }
    let dates = numeric.iter().zip(formats.iter()).map(|(n, f)| *n && crate::display::parsed(f).is_date()).collect();
    Ok(Source { sheet: si, range: r, headers, formats, numeric, dates, rows, record_rows })
}

/// The field names used directly by the report, apart from calculated formulas.
fn source_fields(pt: &PivotTable) -> impl Iterator<Item = &str> {
    pt.rows
        .iter()
        .chain(&pt.columns)
        .map(|f| f.source_col.as_str())
        .chain(pt.filters.iter().map(|f| f.source_col.as_str()))
        .chain(pt.values.iter().filter(|v| v.origin != gridcraft_model::PivotValueOrigin::Calculated).map(|v| v.source_col.as_str()))
}

/// A replacement can read cells that refreshing the report writes or clears.
/// Compare the inputs used for rendering against the actual recalculated cells,
/// including spill results and raw header values used by the XLSX cache.
fn replacement_is_stable(before: &Workbook, after: &Workbook, si: usize, pi: usize) -> bool {
    let Some(pt) = after.sheet(si).and_then(|sheet| sheet.pivots.get(pi)) else { return false };
    let Ok((index, old)) = resolve_source(before, &pt.source, si) else { return false };
    let Ok((sheet, new)) = resolve_source(after, &pt.source, si) else { return false };
    if index != sheet || old.start != new.start || old.end.col != new.end.col || new.count() > MAX_SOURCE_CELLS {
        return false;
    }
    let (Some(a), Some(b)) = (before.sheet(index), after.sheet(sheet)) else { return false };
    let Ok(headers) = source_headers(before, index, old) else { return false };
    let calc = CalcSet::new(pt, &headers);
    let mut used: HashSet<_> =
        source_fields(pt).filter_map(|name| source_header_col(&headers, name)).map(|offset| old.start.col + offset as u32).collect();
    for i in pt.values.iter().filter_map(|value| calc.index(&value.source_col)) {
        for name in calc.source_refs(i) {
            if let Some(offset) = source_header_col(&headers, &name) {
                used.insert(old.start.col + offset as u32);
            }
        }
    }
    // The used range can shrink with the report. Blank rows at the end of a
    // whole-column source are immaterial, but a record appearing or vanishing is not.
    for row in old.start.row..=old.end.row.max(new.end.row) {
        let mut was_blank = true;
        let mut is_blank = true;
        for col in old.start.col..=old.end.col {
            let at = CellRef::new(row, col);
            let previous = a.value(at).scalar();
            let current = b.value(at).scalar();
            if previous != current && (row == old.start.row || used.contains(&col)) {
                return false;
            }
            was_blank &= previous.is_empty();
            is_blank &= current.is_empty();
        }
        if was_blank != is_blank {
            return false;
        }
    }
    true
}

/// Computes a PivotTable report from the workbook.
pub fn compute(wb: &Workbook, pt: &PivotTable, pivot_sheet: usize) -> Result<Output, String> {
    compute_at(wb, pt, pivot_sheet, None)
}

fn compute_at(wb: &Workbook, pt: &PivotTable, pivot_sheet: usize, fixed_now: Option<f64>) -> Result<Output, String> {
    let src = read_source(wb, &pt.source, pivot_sheet)?;
    compute_from(wb, pt, &src, None, fixed_now)
}

/// Recomputes a pivot and writes its report. With `replace` false, refuses when the target area
/// holds other data. Returns the written area.
pub fn refresh(wb: &mut Workbook, sheet: usize, idx: usize, replace: bool) -> Result<RangeRef, String> {
    refresh_at(wb, sheet, idx, replace, None)
}

/// Use a fixed clock when checking the same report again after recalculation.
pub(crate) fn refresh_at(wb: &mut Workbook, sheet: usize, idx: usize, replace: bool, fixed_now: Option<f64>) -> Result<RangeRef, String> {
    let pt = wb.sheet(sheet).and_then(|s| s.pivots.get(idx)).cloned().ok_or("There's no such PivotTable.")?;
    let mut probe = compute::Probe::for_refresh();
    let out = {
        let src = read_source(wb, &pt.source, sheet)?;
        compute_from(wb, &pt, &src, Some(&mut probe), fixed_now)?
    };
    let h = out.height().max(1);
    let w = out.width.max(1);
    let k = out.body_offset;
    let origin_row = if pt.anchor.row >= k { pt.anchor.row - k } else { pt.anchor.row };
    let origin = CellRef::new(origin_row, pt.anchor.col);
    let end_row = origin.row as u64 + h as u64 - 1;
    let end_col = origin.col as u64 + w as u64 - 1;
    if end_row >= MAX_ROWS as u64 || end_col >= MAX_COLS as u64 {
        return Err("The PivotTable report will not fit on the sheet. Choose a different location.".into());
    }
    let area = RangeRef::new(origin, CellRef::new(end_row as u32, end_col as u32));
    let sh = wb.sheet(sheet).ok_or("There's no such sheet.")?;
    for (j, other) in sh.pivots.iter().enumerate() {
        if j != idx && other.last_range.is_some_and(|r| r.intersects(&area)) {
            return Err("A PivotTable report cannot overlap another PivotTable report.".into());
        }
    }
    if sh.is_protected() {
        return Err("The cell or chart you're trying to change is on a protected sheet.".into());
    }
    // A shrinking report also clears the part of its previous range outside the new output.
    if let Ok((ssi, sr)) = resolve_source(wb, &pt.source, sheet)
        && ssi == sheet
        && (sr.intersects(&area) || pt.last_range.is_some_and(|old| sr.intersects(&old)))
    {
        return Err("The PivotTable report can't overlap its source data. Choose a different location.".into());
    }
    if sh.tables.iter().any(|t| t.range.intersects(&area)) {
        return Err("A PivotTable report cannot overlap a table.".into());
    }
    if !replace {
        for (c, cell) in sh.cells.iter_range(area) {
            if cell.has_content() && !pt.last_range.is_some_and(|r| r.contains(c)) {
                return Err(format!(
                    "There's already data in {}!{}. Do you want to replace it? (Run again with replace: true to overwrite.)",
                    quote_sheet(&sh.name),
                    c.a1()
                ));
            }
        }
        if let Some(c) = sh.spill.keys().find(|c| area.contains(**c) && !pt.last_range.is_some_and(|r| r.contains(**c))) {
            return Err(format!(
                "There's already data in {}!{}. Do you want to replace it? (Run again with replace: true to overwrite.)",
                quote_sheet(&sh.name),
                c.a1()
            ));
        }
    }
    // Styles first (the style table is workbook-wide).
    let lk = look(&pt.style);
    let header_last = out.row_kinds.iter().rposition(|k| *k == RowKind::Header);
    let mut cache: HashMap<Style, StyleId> = HashMap::new();
    let mut cells: Vec<(CellRef, Cell)> = Vec::new();
    for (ri, row) in out.grid.iter().enumerate() {
        let rk = out.row_kinds.get(ri).copied().unwrap_or(RowKind::Blank);
        if rk == RowKind::Blank {
            continue;
        }
        for (ci, oc) in row.iter().enumerate() {
            if rk == RowKind::Filter && oc.value.is_empty() {
                continue;
            }
            if rk == RowKind::Placeholder && oc.value.is_empty() {
                continue;
            }
            let flag = match rk {
                RowKind::Header => Some(ri) == header_last,
                RowKind::Filter => ci == 0,
                _ => false,
            };
            let st = cell_style(&lk, rk, oc, flag);
            let id = match cache.get(&st) {
                Some(id) => *id,
                None => {
                    let id = wb.styles.intern(st.clone());
                    cache.insert(st, id);
                    id
                }
            };
            if oc.value.is_empty() && id == StyleId::default() {
                continue;
            }
            cells.push((
                CellRef::new(origin.row + ri as u32, origin.col + ci as u32),
                Cell { value: oc.value.clone(), formula: None, style: id, py: None },
            ));
        }
    }
    // Column widths that fit the labels.
    let mut widths: HashMap<u32, f32> = HashMap::new();
    for (c, cell) in &cells {
        if cell.value.is_empty() {
            continue;
        }
        let st = wb.styles.get(cell.style);
        let text = crate::display::format(&cell.value, st.num_fmt.as_str(), wb).text;
        let wpt = crate::cmd::format::approx_text_width(&text, st.font.size, st.font.bold) + st.align.indent as f32 * 9.0 + 14.0;
        let e = widths.entry(c.col).or_insert(0.0);
        *e = e.max(wpt.min(320.0));
    }
    let shm = wb.sheet_mut(sheet).ok_or("There's no such sheet.")?;
    if let Some(old) = pt.last_range {
        shm.take_cells(old);
    }
    shm.take_cells(area);
    for (c, cell) in cells {
        shm.set_cell(c, cell);
    }
    for (offset, reason) in probe.errors.unwrap_or_default() {
        shm.cells.set_error_detail(CellRef::new(origin.row + offset.row, origin.col + offset.col), reason);
    }
    for (col, wpt) in widths {
        if wpt > shm.col_width(col) && !shm.is_col_hidden(col) {
            shm.cols.entry(col).or_default().set_size(Some(wpt));
        }
    }
    if let Some(p) = shm.pivots.get_mut(idx) {
        p.last_range = Some(area);
    }
    let sheet_name = shm.name.clone();
    rebind_charts(wb, &sheet_name, &pt.name, origin, &out);
    // The index of the new report; its lookup hash is built on the first GETPIVOTDATA.
    if let Some(p) = wb.sheet_mut(sheet).and_then(|s| s.pivots.get_mut(idx)) {
        let index = PivotLookup::default();
        index.set_cells(out.data);
        p.data_index = index;
    }
    Ok(area)
}

/// The value cells of a PivotTable's report, for GETPIVOTDATA when a refresh did not set the
/// index (a workbook just opened from XLSX). The positions must describe the report as it is
/// stored on the sheet, not as the current source would render it: the source is recomputed only
/// to learn the layout, and the result is accepted when every label and header cell of that
/// layout equals the stored cell at the same place. A source changed since the last refresh gives
/// a different layout, so there is no trustworthy index and the lookup fails until a refresh.
pub fn index_cells(wb: &Workbook, sheet: usize, pt: &PivotTable) -> Result<Vec<PivotDataCell>, String> {
    const STALE: &str = "The stored report no longer matches the source. Refresh the PivotTable.";
    let report = pt.last_range.ok_or("The PivotTable has no report.")?;
    let out = compute(wb, pt, sheet)?;
    let sh = wb.sheet(sheet).ok_or("There's no such sheet.")?;
    let rows = u64::from(report.end.row) - u64::from(report.start.row) + 1;
    let cols = u64::from(report.end.col) - u64::from(report.start.col) + 1;
    if rows != u64::from(out.height().max(1)) || cols != u64::from(out.width.max(1)) {
        return Err(STALE.into());
    }
    let labels = [CellKind::Header, CellKind::RowLabel, CellKind::ColLabel, CellKind::Filter];
    for (r, row) in out.grid.iter().enumerate() {
        for (c, oc) in row.iter().enumerate() {
            if labels.contains(&oc.kind) && sh.value(CellRef::new(report.start.row + r as u32, report.start.col + c as u32)) != oc.value {
                return Err(STALE.into());
            }
        }
    }
    Ok(out.data)
}

#[cfg(test)]
mod fit_tests {
    use super::data_cols_exceed_sheet;

    #[test]
    fn column_budget_counts_value_fields_and_grand_total() {
        assert!(!data_cols_exceed_sheet(64, true, 128));
        assert!(data_cols_exceed_sheet(64, true, 256));
        assert!(!data_cols_exceed_sheet(64, false, 256));
        assert!(!data_cols_exceed_sheet(16_384, false, 0));
        assert!(data_cols_exceed_sheet(16_385, false, 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(headers: &[&str]) -> Source {
        Source {
            sheet: 0,
            range: RangeRef::parse("A1:C2").unwrap(),
            headers: headers.iter().map(|h| h.to_string()).collect(),
            formats: vec![],
            numeric: vec![],
            dates: vec![],
            rows: vec![],
            record_rows: vec![],
        }
    }

    #[test]
    fn column_lookup_trims_and_compares_case_for_every_script() {
        let s = source(&["RÉGION ", "Sales", "Qty"]);
        assert_eq!(s.col("RÉGION "), Some(0));
        assert_eq!(s.col("région"), Some(0), "non-ASCII case differs and the header has a trailing space");
        assert_eq!(s.col("sales"), Some(1));
        // Two headers that match once trimmed are ambiguous: neither is picked.
        assert_eq!(source(&["Region ", " Region"]).col("Region"), None);
    }
}
