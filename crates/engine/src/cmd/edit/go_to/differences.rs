//! Go To Special › Row differences and Column differences: the cells that differ from the
//! comparison cell of their row or column.

use std::collections::HashMap;
use std::sync::Arc;

use gridcraft_core::{MAX_COLS, MAX_ROWS};
use gridcraft_formula::{Dialect, Expr, Reference, SheetSel, StructRef, fold_name, print_with, printer};
use gridcraft_model::{CellPicture, Formula, Sheet, Workbook};

use super::{CellRef, EngineError, Json, MAX_SPECIAL_CELLS, RangeRef, Result, Session, Value, bad, select_cells};

/// What is compared on its own: each row, or each column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    Row,
    Column,
}

impl Line {
    /// The rows or columns of `area`, one range each.
    fn split(self, area: RangeRef) -> impl Iterator<Item = RangeRef> {
        let (first, last) = match self {
            Line::Row => (area.start.row, area.end.row),
            Line::Column => (area.start.col, area.end.col),
        };
        (first..=last).map(move |i| match self {
            Line::Row => RangeRef::new(CellRef::new(i, area.start.col), CellRef::new(i, area.end.col)),
            Line::Column => RangeRef::new(CellRef::new(area.start.row, i), CellRef::new(area.end.row, i)),
        })
    }

    /// The cell a line is compared with: in the active cell's column for a row, in its row for a
    /// column. It may lie outside the selected areas.
    fn comparison_cell(self, line: RangeRef, active: CellRef) -> CellRef {
        match self {
            Line::Row => CellRef::new(line.start.row, active.col),
            Line::Column => CellRef::new(active.row, line.start.col),
        }
    }
}

pub(super) fn select_differences(s: &mut Session, by: Line) -> Result<Json> {
    let d = s.doc()?;
    let sheet = d.wb.active().ok_or(EngineError::NoDocument)?;
    let areas = compared_areas(sheet, &d.selection);
    if areas.iter().map(RangeRef::count).fold(0, u64::saturating_add) > MAX_SPECIAL_CELLS {
        return Err(bad("edit.goToSpecial", "range too large"));
    }
    let hits = differing_cells(&d.wb, sheet, &areas, d.selection.active, by);
    select_cells(s, &hits)
}

/// The selected areas, or the used range when one cell (merged or not) is selected.
fn compared_areas(sheet: &Sheet, selection: &crate::Selection) -> Vec<RangeRef> {
    let used = sheet.used_range().unwrap_or(RangeRef::cell(selection.active));
    if selection.is_single_cell() || selection.is_one_merged_cell(sheet) {
        return vec![used];
    }
    selection.ranges.iter().filter_map(|area| stop_at_last_used(*area, used.end)).collect()
}

/// An area that runs to the sheet's last row or column (a whole column, say) ends at the last used
/// one instead: the empty rest of the sheet is not a difference.
fn stop_at_last_used(area: RangeRef, last_used: CellRef) -> Option<RangeRef> {
    let row = if area.end.row >= MAX_ROWS - 1 { last_used.row } else { area.end.row };
    let col = if area.end.col >= MAX_COLS - 1 { last_used.col } else { area.end.col };
    (area.start.row <= row && area.start.col <= col).then(|| RangeRef::new(area.start, CellRef::new(row, col)))
}

/// The cells of `areas` that differ from their line's comparison cell, row by row, each once.
fn differing_cells(wb: &Workbook, sheet: &Sheet, areas: &[RangeRef], active: CellRef, by: Line) -> Vec<CellRef> {
    let contents = Contents::new(wb, sheet);
    let mut hits = Vec::new();
    for line in areas.iter().flat_map(|area| by.split(*area)) {
        let expected = contents.at(by.comparison_cell(line, active));
        hits.extend(line.iter().filter(|c| contents.at(*c) != expected));
    }
    hits.sort_unstable();
    hits.dedup();
    hits
}

/// What a cell holds, as compared: two cells are the same when these are equal.
#[derive(PartialEq)]
enum Content<'a> {
    Blank,
    Constant(&'a Value),
    Picture(&'a Arc<CellPicture>),
    /// The formula in relative form, and whether it was entered as an array formula.
    Formula(String, bool),
    /// Python code, and whether its result shows as an object.
    Python(&'a str, bool),
}

/// Reads the content of a sheet's cells.
struct Contents<'a> {
    wb: &'a Workbook,
    sheet: &'a Sheet,
    /// The anchor of the array each spilled value belongs to.
    spilled_from: HashMap<CellRef, CellRef>,
}

impl<'a> Contents<'a> {
    fn new(wb: &'a Workbook, sheet: &'a Sheet) -> Self {
        Self { wb, sheet, spilled_from: spill_anchors(sheet) }
    }

    /// The content of `c`. A spilled value counts as the formula or code that filled it, and
    /// where that is hidden, as the value it shows.
    fn at(&self, c: CellRef) -> Content<'a> {
        if let Some(picture) = self.sheet.cell_pictures.get(&c) {
            return Content::Picture(picture);
        }
        let source = if self.sheet.cell(c).is_some_and(|cell| cell.has_content()) { c } else { self.spilled_from.get(&c).copied().unwrap_or(c) };
        self.source_text(source).unwrap_or_else(|| self.shown_value(c))
    }

    /// The formula or code of a cell, unless the sheet's protection hides it.
    fn source_text(&self, at: CellRef) -> Option<Content<'a>> {
        let cell = self.sheet.cell(at)?;
        let source = match (&cell.py, &cell.formula) {
            (Some(py), _) => Content::Python(&py.code, py.object),
            (None, Some(formula)) => Content::Formula(relative_text(formula, at), formula.array.is_some()),
            (None, None) => return None,
        };
        (!crate::display::formula_hidden(self.wb, self.sheet, at)).then_some(source)
    }

    fn shown_value(&self, c: CellRef) -> Content<'a> {
        self.sheet.value_ref(c).filter(|value| !value.is_empty()).map_or(Content::Blank, Content::Constant)
    }
}

/// The anchor of every spilled value of the sheet. A range is walked by its cells or by the stored
/// values, whichever are fewer, so a range from a file that claims the whole sheet costs little.
fn spill_anchors(sheet: &Sheet) -> HashMap<CellRef, CellRef> {
    let mut anchors = HashMap::with_capacity(sheet.spill.len());
    for (&anchor, range) in &sheet.spill_ranges {
        if anchors.len() == sheet.spill.len() {
            break;
        }
        if range.count() <= sheet.spill.len() as u64 {
            anchors.extend(range.iter().filter(|c| sheet.spill.contains_key(c)).map(|c| (c, anchor)));
        } else {
            anchors.extend(sheet.spill.keys().filter(|c| range.contains(**c)).map(|&c| (c, anchor)));
        }
    }
    anchors
}

/// The formula as seen from its cell, so a formula filled down or across reads the same in every
/// cell. The case of sheet, table and defined names doesn't count. Text that doesn't parse is kept.
fn relative_text(formula: &Formula, at: CellRef) -> String {
    formula.with_expr(|e: &Expr| print_with(e, &Relative(at))).unwrap_or_else(|| formula.text.clone())
}

/// R1C1 notation from a cell, with names folded to one case.
struct Relative(CellRef);

impl Dialect for Relative {
    fn reference(&self, s: &mut String, r: &Reference, sep: &str) {
        let text = printer::reference_r1c1(r, self.0);
        s.push_str(&if r.sheet == SheetSel::Current { text } else { fold_name(&text) });
        // The text always joins the two ends with `:`; a trimmed range is another formula.
        if sep != ":" {
            s.push_str(sep);
        }
    }
    fn name(&self, s: &mut String, n: &str) {
        s.push_str(&fold_name(n));
    }
    fn struct_ref(&self, s: &mut String, st: &StructRef) {
        s.push_str(&fold_name(&printer::struct_ref(st)));
    }
}

#[cfg(test)]
mod tests;
