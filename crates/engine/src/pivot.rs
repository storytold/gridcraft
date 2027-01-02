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

use crate::pivot_calc::CalcSet;

mod charts;
mod compute;
mod items;
mod output;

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
        self.headers.iter().position(|h| h.eq_ignore_ascii_case(name)).or_else(|| {
            let mut found = self.headers.iter().enumerate().filter(|(_, h)| h.trim().to_lowercase() == name.trim().to_lowercase());
            match (found.next(), found.next()) {
                (Some((i, _)), None) => Some(i),
                _ => None,
            }
        })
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

/// A file keeps a number field's filter selections and collapsed items as the items' values
/// (`1000`), and the report matches items by the label their format shows (`1` under `0,`). Each
/// such value that a source record holds is turned into that record's label here, when a file is
/// opened, so a label another value shows (`1000`, for 1000000) can't take its place on refresh.
pub fn labels_for_file_values(wb: &mut Workbook) {
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let mut relabelled = Vec::new();
        for (pi, pt) in sh.pivots.iter().enumerate() {
            let fields = || pt.rows.iter().chain(&pt.columns);
            if pt.filters.iter().all(|f| f.selected.is_none()) && fields().all(|f| f.collapsed_items.is_empty()) {
                continue;
            }
            let Ok(src) = read_source(wb, &pt.source, si) else { continue };
            // The label of each number value that isn't a date item, keyed by the text the file
            // reader gives the value, in the format `fmt` the items show in. In a date-formatted
            // column, a number in a date-formatted cell is a date item (a file keeps it as a date,
            // which the reader gives as its date), decided cell by cell: a column can hold both.
            // In any other column a file keeps every number as a number, whatever its cell's
            // format. In a column that also holds text, a value whose text is one of those texts
            // is left alone: the file's text can't tell the two apart.
            let labels_of = |col: usize, fmt: &str| -> HashMap<String, String> {
                let date_column = src.formats.get(col).is_some_and(|f| crate::display::number_format(f).is_date());
                let date_cells = if date_column { src.date_cells(wb, col) } else { vec![false; src.rows.len()] };
                let texts: HashSet<&str> = src.rows.iter().filter_map(|r| r.get(col).and_then(Value::as_text)).collect();
                src.rows
                    .iter()
                    .zip(&date_cells)
                    .filter_map(|(r, &date_cell)| match r.get(col) {
                        Some(v @ Value::Number(n)) if !date_cell => Some((number_to_text(*n), item_label(wb, v, PivotDateGroup::None, fmt))),
                        _ => None,
                    })
                    .filter(|(text, _)| !texts.contains(text.as_str()))
                    .collect()
            };
            let relabel = |items: &mut [String], labels: &HashMap<String, String>| {
                for item in items {
                    if let Some(label) = labels.get(item.as_str()) {
                        item.clone_from(label);
                    }
                }
            };
            let source_fmt = |col: usize| src.formats.get(col).cloned().unwrap_or_else(|| "General".into());
            let mut next = pt.clone();
            for f in &mut next.filters {
                let grouped = fields().any(|a| a.source_col.eq_ignore_ascii_case(&f.source_col) && a.date_group != PivotDateGroup::None);
                if let (Some(sel), Some(col), false) = (f.selected.as_mut(), src.col(&f.source_col), grouped) {
                    relabel(sel, &labels_of(col, &source_fmt(col)));
                }
            }
            for f in next.rows.iter_mut().chain(next.columns.iter_mut()) {
                if f.collapsed_items.is_empty() || f.date_group != PivotDateGroup::None {
                    continue;
                }
                if let Some(col) = src.col(&f.source_col) {
                    let fmt = f.number_format.clone().unwrap_or_else(|| source_fmt(col));
                    relabel(&mut f.collapsed_items, &labels_of(col, &fmt));
                }
            }
            if next != *pt {
                relabelled.push((pi, next));
            }
        }
        if relabelled.is_empty() {
            continue;
        }
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for (pi, next) in relabelled {
            if let Some(pt) = sh.pivots.get_mut(pi) {
                *pt = next;
            }
        }
    }
}

/// The text of a source header. A refresh names the fields by it and the XLSX writer matches the
/// cached names by it, so both must read the same: the value as the cell shows it, also while the
/// sheet shows formulas. Excel names the field by the header as it is, spaces included.
pub fn header_text(wb: &Workbook, sheet: &Sheet, c: CellRef) -> String {
    crate::display::value_text_as(wb, &sheet.value(c), wb.styles.get(sheet.style_id(c)).num_fmt.as_str())
}

/// Reads the source list.
pub fn read_source(wb: &Workbook, text: &str, default_sheet: usize) -> Result<Source, String> {
    let (si, r) = resolve_source(wb, text, default_sheet)?;
    let sh = wb.sheet(si).ok_or("The reference isn't valid.")?;
    if r.count() > MAX_SOURCE_CELLS {
        return Err("The source range is too large for a PivotTable.".into());
    }
    let mut headers: Vec<String> = Vec::new();
    // Names taken so far (lower-case), and the next suffix to try for each repeated header, so
    // that thousands of equal headers don't take cubic time.
    let mut taken: HashSet<String> = HashSet::new();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    let mut formats: Vec<Option<String>> = Vec::new();
    for c in r.start.col..=r.end.col {
        let h = header_text(wb, sh, CellRef::new(r.start.row, c));
        if h.trim().is_empty() {
            return Err(FIELD_NAME_ERR.into());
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
        formats.push(None);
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
                    if let Some(slot) = formats.get_mut(i)
                        && slot.is_none()
                    {
                        *slot = Some(wb.styles.get(sh.style_id(CellRef::new(row, r.start.col + i as u32))).num_fmt.as_str().to_string());
                    }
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
    let formats: Vec<String> = formats
        .into_iter()
        .enumerate()
        .map(|(i, fmt)| {
            fmt.unwrap_or_else(|| {
                if r.end.row > r.start.row {
                    wb.styles.get(sh.style_id(CellRef::new(r.start.row + 1, r.start.col + i as u32))).num_fmt.as_str().to_string()
                } else {
                    "General".into()
                }
            })
        })
        .collect();
    for (n, a) in numeric.iter_mut().zip(any.iter()) {
        *n = *n && *a;
    }
    let dates = numeric.iter().zip(formats.iter()).map(|(n, f)| *n && crate::display::parsed(f).is_date()).collect();
    Ok(Source { sheet: si, range: r, headers, formats, numeric, dates, rows, record_rows })
}

/// Computes a PivotTable report from the workbook.
pub fn compute(wb: &Workbook, pt: &PivotTable, pivot_sheet: usize) -> Result<Output, String> {
    let src = read_source(wb, &pt.source, pivot_sheet)?;
    compute_from(wb, pt, &src, None)
}

/// Recomputes a pivot and writes its report. With `replace` false, refuses when the target area
/// holds other data. Returns the written area.
pub fn refresh(wb: &mut Workbook, sheet: usize, idx: usize, replace: bool) -> Result<RangeRef, String> {
    let pt = wb.sheet(sheet).and_then(|s| s.pivots.get(idx)).cloned().ok_or("There's no such PivotTable.")?;
    let src = read_source(wb, &pt.source, sheet)?;
    let out = compute_from(wb, &pt, &src, None)?;
    // The headers as read, a repeated one not numbered, so a save can tell a numbered copy from a
    // header that ends in a number.
    let header_texts: Vec<String> = wb
        .sheet(src.sheet)
        .map(|sh| (src.range.start.col..=src.range.end.col).map(|c| header_text(wb, sh, CellRef::new(src.range.start.row, c))).collect())
        .unwrap_or_else(|| src.headers.clone());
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
    if let Ok((ssi, sr)) = resolve_source(wb, &pt.source, sheet)
        && ssi == sheet
        && sr.intersects(&area)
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
    for (col, wpt) in widths {
        if wpt > shm.col_width(col) && !shm.is_col_hidden(col) {
            shm.cols.entry(col).or_default().set_size(Some(wpt));
        }
    }
    if let Some(p) = shm.pivots.get_mut(idx) {
        p.last_range = Some(area);
        p.cache_fields = header_texts;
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
