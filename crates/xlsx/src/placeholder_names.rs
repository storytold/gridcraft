//! Some writers name a table part's columns `Column1`, `Column2`, … by position while the header
//! cells carry the real names, which the formulas use. Such a column takes its header's text, so
//! that saving doesn't write the placeholder over it.

use std::collections::HashSet;

use gridcraft_core::CellRef;
use gridcraft_formula::Expr;
use gridcraft_model::{Sheet, Table, TableColumn, TotalsFn, Workbook};

/// (table, column) pairs in lower case.
type Columns = HashSet<(String, String)>;

/// Gives the columns named by position their header texts. Runs once the whole workbook is read: a
/// column whose placeholder a formula refers to keeps it, so that no reference breaks or moves to
/// another column. When the new names would repeat a name (compared without case), the table stays
/// as read.
pub(crate) fn apply(wb: &mut Workbook) {
    let placeholders = |t: &Table| t.header_row && t.columns.iter().enumerate().any(|(i, c)| is_placeholder(c, i));
    if !wb.sheets.iter().any(|s| s.tables.iter().any(placeholders)) {
        return;
    }
    let used = used_columns(wb);
    for si in 0..wb.sheets.len() {
        let Some(sheet) = wb.sheet(si) else { continue };
        let renamed: Vec<(usize, Vec<String>)> = sheet
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| placeholders(t))
            .filter_map(|(ti, t)| Some((ti, header_names(sheet, t, &used)?)))
            .collect();
        if renamed.is_empty() {
            continue;
        }
        let Some(sheet) = wb.sheet_mut(si) else { continue };
        for (ti, names) in renamed {
            let Some(table) = sheet.tables.get_mut(ti) else { continue };
            for (column, name) in table.columns.iter_mut().zip(names) {
                column.name = name;
            }
        }
    }
}

fn is_placeholder(column: &TableColumn, index: usize) -> bool {
    column.name == format!("Column{}", index + 1)
}

/// The names of `t`'s columns with the header texts taken, or `None` when two would be the same.
fn header_names(sheet: &Sheet, t: &Table, used: &Columns) -> Option<Vec<String>> {
    let table = t.name.to_lowercase();
    let mut taken = HashSet::new();
    let mut names = Vec::with_capacity(t.columns.len());
    for (i, (column, col)) in t.columns.iter().zip(t.range.start.col..=t.range.end.col).enumerate() {
        let header = (is_placeholder(column, i) && !used.contains(&(table.clone(), column.name.to_lowercase())))
            .then(|| sheet.value(CellRef::new(t.range.start.row, col)).to_text().ok())
            .flatten()
            .filter(|text| !text.trim().is_empty());
        let name = header.unwrap_or_else(|| column.name.clone());
        if !taken.insert(name.to_lowercase()) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

/// The table columns that the workbook's formulas refer to by name: cells, table columns, data
/// validations, conditional formats and defined names.
fn used_columns(wb: &Workbook) -> Columns {
    let mut used = Columns::new();
    for sheet in &wb.sheets {
        // The table that a reference without a table name means in cell `at`.
        let around = |at: CellRef| sheet.tables.iter().find(|t| t.range.contains(at)).map_or("", |t| t.name.as_str());
        for (at, cell) in sheet.cells.iter() {
            if let Some(e) = cell.formula.as_ref().and_then(|f| f.expr.as_deref()) {
                add_references(e, || around(at), &mut used);
            }
        }
        for t in &sheet.tables {
            for c in &t.columns {
                let totals = c.totals_label.iter().filter(|_| c.totals == TotalsFn::Custom);
                for text in c.formula.iter().chain(totals) {
                    add_from_text(text, || &t.name, &mut used);
                }
            }
        }
        for v in &sheet.validations {
            for text in v.formulas() {
                add_from_text(text, || v.ranges.first().map_or("", |r| around(r.start)), &mut used);
            }
        }
        for f in &sheet.cond_formats {
            for text in f.rule.formulas() {
                add_from_text(text, || f.ranges.first().map_or("", |r| around(r.start)), &mut used);
            }
        }
    }
    for name in wb.names.iter() {
        add_from_text(&name.formula, || "", &mut used);
    }
    used
}

fn add_from_text<'a>(formula: &str, here: impl Fn() -> &'a str, used: &mut Columns) {
    // Only a structured reference has a `[` that matters here; most formulas are not parsed.
    if formula.contains('[')
        && let Ok(e) = gridcraft_formula::parse(formula.strip_prefix('=').unwrap_or(formula))
    {
        add_references(&e, here, used);
    }
}

/// Adds the columns that `e` refers to. `here` names the table meant by a reference without one. A
/// text that is itself a structured reference counts too, as INDIRECT reads it.
fn add_references<'a>(e: &Expr, here: impl Fn() -> &'a str, used: &mut Columns) {
    e.walk(&mut |x| {
        let text_reference;
        let s = match x {
            Expr::Struct(s) => s,
            Expr::Text(t) if t.contains('[') => {
                text_reference = gridcraft_formula::parse(t);
                let Ok(Expr::Struct(s)) = &text_reference else { return };
                s
            }
            _ => return,
        };
        let table = if s.table.is_empty() { here() } else { &s.table };
        for column in [&s.col_start, &s.col_end].into_iter().flatten() {
            used.insert((table.to_lowercase(), column.to_lowercase()));
        }
    });
}
