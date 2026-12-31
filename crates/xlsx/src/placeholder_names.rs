//! Some writers name a table part's columns `Column1`, `Column2`, … by position while the header
//! cells carry the real names, which the formulas use. Such a column takes its header's text, so
//! that saving doesn't write the placeholder over it.

use std::collections::HashSet;

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_formula::{Expr, StructRef};
use gridcraft_model::{Sheet, Table, TableColumn, TotalsFn, Workbook};

/// (table, column) pairs in lower case. The table is [`EVERY_TABLE`] when a reference names none
/// and its place doesn't say which one it means: in a defined name or in a text.
type Columns = HashSet<(String, String)>;

const EVERY_TABLE: &str = "";

/// Gives the columns named by position their header texts. Runs once the whole workbook is read: a
/// column whose placeholder a formula refers to keeps it, so that no reference breaks or moves to
/// another column. A column also keeps it when its header is another column's placeholder, so that no
/// reference the check can't see comes to mean a different column. When the new names would repeat a
/// name (compared without case), the table stays as read.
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
    let placeholders: HashSet<String> =
        t.columns.iter().enumerate().filter(|(i, c)| is_placeholder(c, *i)).map(|(_, c)| c.name.to_lowercase()).collect();
    let mut taken = HashSet::new();
    let mut names = Vec::with_capacity(t.columns.len());
    for (i, (column, col)) in t.columns.iter().zip(t.range.start.col..=t.range.end.col).enumerate() {
        let key = column.name.to_lowercase();
        let in_use = used.contains(&(table.clone(), key.clone())) || used.contains(&(EVERY_TABLE.to_string(), key.clone()));
        let header = (is_placeholder(column, i) && !in_use)
            .then(|| sheet.value(CellRef::new(t.range.start.row, col)).to_text().ok())
            .flatten()
            .filter(|text| !text.trim().is_empty())
            .filter(|text| {
                let new = text.to_lowercase();
                new == key || !placeholders.contains(&new)
            });
        let name = header.unwrap_or_else(|| column.name.clone());
        if !taken.insert(name.to_lowercase()) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

/// The table columns that the workbook's formulas refer to by name: cells, table columns, data
/// validations, conditional formats and defined names. A cell text that is itself a structured
/// reference counts too, as INDIRECT may read it.
fn used_columns(wb: &Workbook) -> Columns {
    let mut used = Columns::new();
    for sheet in &wb.sheets {
        // The table that a reference without a table name means in cell `at`.
        let around = |at: CellRef| sheet.tables.iter().filter(move |t| t.range.contains(at)).take(1).map(|t| t.name.as_str()).collect();
        // A validation or conditional format is evaluated in each cell of its ranges.
        let reached =
            |ranges: &[RangeRef]| sheet.tables.iter().filter(|t| ranges.iter().any(|r| t.range.intersects(r))).map(|t| t.name.as_str()).collect();
        for (at, cell) in sheet.cells.iter() {
            if let Some(e) = cell.formula.as_ref().and_then(|f| f.expr.as_deref()) {
                add_references(e, || around(at), &mut used);
            }
            if let Value::Text(text) = &cell.value {
                add_reference_text(text, &mut used);
            }
        }
        for t in &sheet.tables {
            for c in &t.columns {
                let totals = c.totals_label.iter().filter(|_| c.totals == TotalsFn::Custom);
                for text in c.formula.iter().chain(totals) {
                    add_from_text(text, || vec![t.name.as_str()], &mut used);
                }
            }
        }
        for v in &sheet.validations {
            for text in v.formulas() {
                add_from_text(text, || reached(&v.ranges), &mut used);
            }
        }
        for f in &sheet.cond_formats {
            for text in f.rule.formulas() {
                add_from_text(text, || reached(&f.ranges), &mut used);
            }
        }
    }
    // The stored trees come from the parser for names, which reads a top-level comma as a union.
    for e in (0..wb.names.len()).filter_map(|i| wb.names.parsed(i)) {
        add_references(e, || vec![EVERY_TABLE], &mut used);
    }
    used
}

fn add_from_text<'a>(formula: &str, here: impl Fn() -> Vec<&'a str>, used: &mut Columns) {
    // Only a structured reference has a `[` that matters here; most formulas are not parsed.
    if formula.contains('[')
        && let Ok(e) = gridcraft_formula::parse(formula.strip_prefix('=').unwrap_or(formula))
    {
        add_references(&e, here, used);
    }
}

/// Adds the columns that `e` refers to. `here` lists the tables that a reference without a table
/// name may mean.
fn add_references<'a>(e: &Expr, here: impl Fn() -> Vec<&'a str>, used: &mut Columns) {
    e.walk(&mut |x| match x {
        Expr::Struct(s) => add_reference(s, &here, used),
        Expr::Text(t) => add_reference_text(t, used),
        _ => {}
    });
}

/// Adds the columns of a text that is itself a structured reference, as INDIRECT reads it. INDIRECT
/// may stand in another place than the text, so a reference without a table name counts everywhere.
fn add_reference_text(text: &str, used: &mut Columns) {
    // Such a reference ends in `]`; other texts are not parsed.
    if text.contains('[')
        && text.trim_end().ends_with(']')
        && let Ok(Expr::Struct(s)) = gridcraft_formula::parse(text)
    {
        add_reference(&s, || vec![EVERY_TABLE], used);
    }
}

fn add_reference<'a>(s: &StructRef, here: impl Fn() -> Vec<&'a str>, used: &mut Columns) {
    let tables = if s.table.is_empty() { here() } else { vec![s.table.as_str()] };
    for table in tables {
        for column in [&s.col_start, &s.col_end].into_iter().flatten() {
            used.insert((table.to_lowercase(), column.to_lowercase()));
        }
    }
}
