//! Structural edits: moving what hangs off a sheet's lines, and rewriting the references a
//! workbook holds.
//!
//! Inserting or deleting rows and columns means two things at once. Cells move, and everything
//! pinned to a line moves with them: line formats, merges, conditional formats, validations,
//! tables (and their column lists), the autofilter, notes, links, cell pictures, sparklines,
//! floating objects per their [`AnchorMode`], PivotTables and the print area. At the same time
//! every reference the workbook holds is rewritten: formulas, legacy array ranges, defined names,
//! chart series, form-control links, PivotTable sources and the `xl("…")` literals of Python
//! cells.
//!
//! The engine's Insert/Delete Rows and Columns commands and the live-collaboration adapter both
//! need exactly that rule, and they live on different layers. The rule therefore stays here,
//! below both: a command path and a replicated change set move the same objects by the same
//! amounts. A construct that cannot be moved faithfully is not silently left behind; callers ask
//! [`Preserved::has_anchored_drawings`] and refuse the edit (see `docs/collab/adapters.md`).

use std::sync::Arc;

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use gridcraft_formula::adjust::{self, Axis, Edit};
use gridcraft_formula::{Anchor as RefAnchor, Expr, RefKind, Reference, SheetSel};

use crate::python::{BLOCKED, MAX_FORMULA_CHARS, PyCode};
use crate::{Anchor, AnchorMode, Formula, Sheet, Table, TableColumn, Workbook};

/// Where a range lands after a structural edit, or `None` when the edit removes it.
///
/// The range is expressed on the edited sheet, so the adjustment runs with the same sheet as host
/// and target; the caller rewrites references that live on other sheets itself.
pub fn range_after(range: RangeRef, edit: &Edit) -> Option<RangeRef> {
    let expr = Expr::Ref(Reference {
        sheet: SheetSel::Current,
        kind: RefKind::Range(
            RefAnchor { row: range.start.row, col: range.start.col, row_abs: false, col_abs: false },
            RefAnchor { row: range.end.row, col: range.end.col, row_abs: false, col_abs: false },
        ),
    });
    match adjust::adjust(expr, "S", "S", edit) {
        Expr::Ref(reference) => Some(reference.range()),
        _ => None,
    }
}

/// Why a reference rewrite was refused. The edit itself changes nothing: a caller applies the
/// whole set only after the rewrite succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RewriteError {
    /// A Python cell's rewritten code no longer fits in one cell (Excel's formula limit), so the
    /// edit is refused rather than dropping the code or keeping it naming the old cells.
    PythonTooLong { sheet: String, at: CellRef },
}

impl std::fmt::Display for RewriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RewriteError::PythonTooLong { sheet, at } => write!(
                f,
                "The edit would make the Python code in {}!{} longer than Excel's {MAX_FORMULA_CHARS}-character formula limit, so nothing was changed. Shorten the code first.",
                gridcraft_formula::quote_sheet(sheet),
                at.a1()
            ),
        }
    }
}

impl std::error::Error for RewriteError {}

/// Moves a floating object's anchor for a structural insert/delete, honouring its [`AnchorMode`]:
/// "don't move or size with cells" stays put; "move but don't size" follows its cell and keeps its
/// size; "move and size" is re-fitted to the lines it lands on. `corner` is the pre-edit
/// bottom-right line and offset (from [`anchor_corner`]); a line deleted out from under an edge
/// collapses that edge onto the nearest surviving line, shrinking the object.
fn shift_anchor(sheet: &Sheet, anchor: Anchor, corner: (u32, u32, f32, f32), axis: Axis, at: u32, map_line: &impl Fn(u32) -> Option<u32>) -> Anchor {
    if anchor.mode == AnchorMode::Absolute {
        return anchor;
    }
    let main = if axis == Axis::Rows { anchor.cell.row } else { anchor.cell.col };
    // A deleted anchor line collapses onto the line that takes its place.
    let nmain = map_line(main).unwrap_or(at);
    let (nr, nc) = if axis == Axis::Rows { (nmain, anchor.cell.col) } else { (anchor.cell.row, nmain) };
    if anchor.mode == AnchorMode::MoveOnly {
        return Anchor { cell: CellRef::new(nr, nc), ..anchor };
    }
    // Move and size: re-fit to the lines the object lands on. A far edge whose line was deleted
    // collapses onto the near cell, shrinking the object.
    let (tc, tr, tdx, tdy) = corner;
    let far = if axis == Axis::Rows { tr } else { tc };
    let nfar = map_line(far).unwrap_or(nmain);
    let (nbr, nbc) = if axis == Axis::Rows { (nfar, tc) } else { (tr, nfar) };
    let x1 = sheet.col_left(nc) + anchor.dx as f64;
    let y1 = sheet.row_top(nr) + anchor.dy as f64;
    let xn = sheet.col_left(nbc) + tdx as f64;
    let yn = sheet.row_top(nbr) + tdy as f64;
    Anchor {
        cell: CellRef::new(nr, nc),
        dx: anchor.dx,
        dy: anchor.dy,
        width: (xn - x1).max(0.0) as f32,
        height: (yn - y1).max(0.0) as f32,
        mode: anchor.mode,
    }
}

/// Bottom-right line of an anchor (the `to` marker of a two-cell anchor) and the offset of that
/// corner inside it, in points. Measured against the sheet's current geometry.
fn anchor_corner(sheet: &Sheet, anchor: &Anchor) -> (u32, u32, f32, f32) {
    let x2 = sheet.col_left(anchor.cell.col) + anchor.dx as f64 + anchor.width.max(0.0) as f64;
    let y2 = sheet.row_top(anchor.cell.row) + anchor.dy as f64 + anchor.height.max(0.0) as f64;
    let tc = sheet.col_at(x2);
    let tr = sheet.row_at(y2);
    (tc, tr, (x2 - sheet.col_left(tc)) as f32, (y2 - sheet.row_top(tr)) as f32)
}

impl Sheet {
    /// Moves everything attached to a sheet's lines for inserting (`insert`) or deleting `count`
    /// rows/columns of `axis` at `at`.
    ///
    /// Cells are the caller's job (their store has its own shift); this moves the rest: line
    /// formats, merges, conditional formats and their ranges, validations, tables and their
    /// column lists, the autofilter, cell pictures, notes, links, sparklines, floating objects,
    /// PivotTables and the print area. References are rewritten separately
    /// ([`Workbook::rewrite_refs`] and [`Sheet::rewrite_attached_refs`]), because they can live on
    /// any sheet.
    pub fn shift_features(&mut self, axis: Axis, at: u32, count: u32, insert: bool) {
        let limit = if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS };
        let map_line = |v: u32| -> Option<u32> {
            if insert {
                if v >= at { v.checked_add(count) } else { Some(v) }
            } else if v < at {
                Some(v)
            } else if v >= at.saturating_add(count) {
                Some(v - count)
            } else {
                None
            }
        };
        let edit = if insert { Edit::Insert { axis, at, count } } else { Edit::Delete { axis, at, count } };
        let map_range = |range: RangeRef| range_after(range, &edit);
        let map_cell = |cell: CellRef| -> Option<CellRef> {
            match axis {
                Axis::Rows => map_line(cell.row).map(|row| CellRef::new(row, cell.col)),
                Axis::Cols => map_line(cell.col).map(|col| CellRef::new(cell.row, col)),
            }
        };
        // Floating objects: snapshot their bottom-right corners against the pre-shift geometry, so
        // a re-fit after the shift measures against the grid the object actually lands on.
        let object_corners: Vec<(u32, u32, f32, f32)> = self.object_anchors().map(|anchor| anchor_corner(self, anchor)).collect();
        // Line info.
        let lines = if axis == Axis::Rows { &mut self.rows } else { &mut self.cols };
        let old = std::mem::take(lines);
        for (line, info) in old {
            if let Some(next) = map_line(line)
                && next < limit
            {
                lines.insert(next, info);
            }
        }
        self.merges = self.merges.iter().filter_map(|range| map_range(*range)).filter(|range| !range.is_single()).collect();
        for format in self.cond_formats.iter_mut() {
            format.ranges = format.ranges.iter().filter_map(|range| map_range(*range)).collect();
        }
        for range in self.edit_ranges.iter_mut() {
            range.ranges = range.ranges.iter().filter_map(|range| map_range(*range)).collect();
        }
        self.edit_ranges.retain(|range| !range.ranges.is_empty());
        self.cond_formats.retain(|format| !format.ranges.is_empty());
        for validation in self.validations.iter_mut() {
            validation.ranges = validation.ranges.iter().filter_map(|range| map_range(*range)).collect();
        }
        self.validations.retain(|validation| !validation.ranges.is_empty());
        for table in self.tables.iter_mut() {
            if let Some(range) = map_range(table.range) {
                if axis == Axis::Cols {
                    table.shift_columns(at, count, insert);
                }
                table.range = range;
            } else {
                table.range = RangeRef::default();
            }
        }
        self.tables.retain(|table| table.range != RangeRef::default() && !table.columns.is_empty());
        if let Some(filter) = self.autofilter.as_mut() {
            match map_range(filter.range) {
                Some(range) => filter.range = range,
                None => self.autofilter = None,
            }
        }
        self.cell_pictures = std::mem::take(&mut self.cell_pictures)
            .into_iter()
            .filter_map(|(cell, picture)| map_cell(cell).filter(CellRef::is_valid).map(|cell| (cell, picture)))
            .collect();
        self.comments =
            std::mem::take(&mut self.comments).into_iter().filter_map(|(cell, comment)| map_cell(cell).map(|cell| (cell, comment))).collect();
        self.hyperlinks =
            std::mem::take(&mut self.hyperlinks).into_iter().filter_map(|(cell, link)| map_cell(cell).map(|cell| (cell, link))).collect();
        // Floating objects follow their anchor lines per their [`AnchorMode`]. The new anchors are
        // computed against the post-shift grid first (the re-fit needs its sizes), then written
        // back in the same `object_anchors` order the corners were snapshotted in.
        let new_anchors: Vec<Anchor> =
            self.object_anchors().zip(&object_corners).map(|(anchor, &corner)| shift_anchor(self, *anchor, corner, axis, at, &map_line)).collect();
        for (anchor, next) in self.object_anchors_mut().zip(new_anchors) {
            *anchor = next;
        }
        self.sparklines.retain_mut(|sparkline| match map_cell(sparkline.cell) {
            Some(cell) => {
                sparkline.cell = cell;
                true
            }
            None => false,
        });
        if let Some(area) = self.print.print_area {
            self.print.print_area = map_range(area);
        }
        // PivotTables follow their report cells. A deleted anchor line collapses onto the line that
        // takes its place; a report deleted entirely has no last area until the next refresh.
        for pivot in self.pivots.iter_mut() {
            pivot.anchor = map_cell(pivot.anchor).unwrap_or_else(|| match axis {
                Axis::Rows => CellRef::new(at, pivot.anchor.col),
                Axis::Cols => CellRef::new(pivot.anchor.row, at),
            });
            pivot.last_range = pivot.last_range.and_then(map_range);
        }
    }

    /// Rewrites what hangs off the sheet and moves with a structural edit but is stored as
    /// reference text rather than parsed: sparkline sources and PivotTable sources. A source that
    /// is a table or a defined name does not parse as a reference and keeps its text, as in the
    /// app; a range source moves. `host` is the sheet named in an unqualified reference.
    pub fn rewrite_attached_refs(&mut self, host: &str, target: &str, edit: &Edit) {
        let fix = |text: &str| -> String {
            match gridcraft_formula::parse(text) {
                Ok(expr) => gridcraft_formula::print(&adjust::adjust(expr, host, target, edit)),
                Err(_) => text.to_string(),
            }
        };
        for sparkline in self.sparklines.iter_mut() {
            sparkline.source = fix(&sparkline.source);
        }
        for pivot in self.pivots.iter_mut() {
            let body = pivot.source.trim().trim_start_matches('=');
            if let Ok(expr) = gridcraft_formula::parse(body) {
                let before = gridcraft_formula::print(&expr);
                let after = gridcraft_formula::print(&adjust::adjust(expr, host, target, edit));
                if after != before {
                    pivot.source = after;
                }
            }
        }
    }
}

impl Table {
    /// Columns inserted inside a table become new table columns (named so that no other column
    /// shares the name); deleted ones leave it.
    pub fn shift_columns(&mut self, at: u32, count: u32, insert: bool) {
        if insert {
            if at > self.range.start.col && at <= self.range.end.col {
                let index = (at - self.range.start.col) as usize;
                let mut next = self.columns.len();
                for offset in 0..count as usize {
                    let name = loop {
                        next += 1;
                        let name = format!("Column{next}");
                        if !self.columns.iter().any(|column| column.name.eq_ignore_ascii_case(&name)) {
                            break name;
                        }
                    };
                    let column = TableColumn { name, totals: Default::default(), totals_label: None, formula: None, unique_name: None, xml: None };
                    self.columns.insert((index + offset).min(self.columns.len()), column);
                }
            }
            return;
        }
        let low = at.max(self.range.start.col);
        let high = at.saturating_add(count).min(self.range.end.col + 1);
        if high > low {
            let start = (low - self.range.start.col) as usize;
            let end = (high - self.range.start.col) as usize;
            if end <= self.columns.len() {
                self.columns.drain(start..end);
            }
        }
    }
}

impl Workbook {
    /// Rewrites every reference the workbook holds for a structural edit on `target`: formulas,
    /// legacy array ranges (only when the edit is on the formula's own sheet), defined names,
    /// chart series and source blocks, form-control links, and the `xl("…")` literals in Python
    /// cells.
    ///
    /// A Python cell whose rewritten code no longer fits in one cell refuses the whole edit with
    /// [`RewriteError::PythonTooLong`], so no code is lost and none keeps a reference the edit
    /// moved. A cell whose reference was deleted or resized has a stale cached result, so it
    /// becomes new code (`#BLOCKED!`) and shows nothing until it runs again.
    pub fn rewrite_refs(&mut self, target: &str, edit: &Edit) -> Result<(), RewriteError> {
        // Rows and columns inserted or deleted on the target sheet move its legacy array ranges
        // too (a cut moves its arrays itself).
        let moves_arrays = matches!(edit, Edit::Insert { .. } | Edit::Delete { .. } | Edit::InsertCells { .. } | Edit::DeleteCells { .. });
        for index in 0..self.sheets.len() {
            let host = self.sheets.get(index).map(|sheet| sheet.name.clone()).unwrap_or_default();
            let formulas: Vec<(CellRef, Arc<Formula>)> = self
                .sheets
                .get(index)
                .map(|sheet| sheet.cells.iter().filter_map(|(cell, data)| data.formula.clone().map(|formula| (cell, formula))).collect())
                .unwrap_or_default();
            if formulas.is_empty() {
                continue;
            }
            let on_target = moves_arrays && host.eq_ignore_ascii_case(target);
            let Some(sheet) = self.sheet_mut(index) else { continue };
            for (at, formula) in formulas {
                let Some(expr) = formula.expr() else { continue };
                let adjusted = adjust::adjust(expr, &host, target, edit);
                let text = gridcraft_formula::print(&adjusted);
                let array = match formula.array {
                    Some(range) if on_target => range_after(range, edit),
                    range => range,
                };
                if (text != formula.text || array != formula.array)
                    && let Some(cell) = sheet.cells.get_mut(at)
                {
                    let mut next = Formula::from_expr(adjusted);
                    next.array = array;
                    next.dynamic = formula.dynamic;
                    cell.formula = Some(Arc::new(next));
                }
            }
        }
        for defined in self.names.iter_mut() {
            if let Ok(expr) = gridcraft_formula::parse_name(&defined.formula) {
                // Names are workbook-level: unqualified references do not occur; qualified ones
                // adjust.
                let adjusted = adjust::adjust(expr, "\u{0}", target, edit);
                defined.formula = gridcraft_formula::print(&adjusted);
            }
        }
        self.rewrite_cell_links(|host, expr| adjust::adjust(expr, host, target, edit));
        self.rewrite_python_refs(&|host, expr| adjust::adjust(expr, host, target, edit))
    }

    /// Rewrites every reference a floating object holds: a chart's series values, categories,
    /// name and bubble sizes, the source block it was made from, and a form control's linked
    /// cell. Text that does not parse is kept; a source block that no longer exists is dropped.
    pub fn rewrite_cell_links(&mut self, f: impl Fn(&str, Expr) -> Expr) {
        for index in 0..self.sheets.len() {
            let Some(host) =
                self.sheets.get(index).filter(|sheet| !sheet.charts.is_empty() || !sheet.controls.is_empty()).map(|sheet| sheet.name.clone())
            else {
                continue;
            };
            let Some(sheet) = self.sheet_mut(index) else { continue };
            let fix = |text: &str| -> String {
                match gridcraft_formula::parse(text) {
                    Ok(expr) => gridcraft_formula::print(&f(&host, expr)),
                    Err(_) => text.to_string(),
                }
            };
            for chart in sheet.charts.iter_mut() {
                chart.source = chart.source.as_deref().map(fix).filter(|source| !source.contains("#REF!"));
                for series in chart.series.iter_mut() {
                    series.values = fix(&series.values);
                    series.categories = series.categories.as_deref().map(fix);
                    series.name = series.name.as_deref().map(fix);
                    series.bubble_sizes = series.bubble_sizes.as_deref().map(fix);
                }
            }
            for control in sheet.controls.iter_mut() {
                control.link = control.link.as_deref().map(fix);
            }
        }
    }

    /// Rewrites the `xl("…")` literals in every Python cell with `f`, which maps a reference held
    /// on sheet `host` to its new form. A literal is only replaced when the reference it names
    /// changed, and text that does not parse is kept. A cell's cached result is kept while its
    /// references still name the same data (a rename, a move); a reference the edit deleted
    /// (`#REF!`), or one that grew or shrank (rows or columns inserted or deleted inside it),
    /// leaves the result stale, so the cell becomes new code (`#BLOCKED!`).
    pub fn rewrite_python_refs(&mut self, f: &impl Fn(&str, Expr) -> Expr) -> Result<(), RewriteError> {
        for index in 0..self.sheets.len() {
            let Some(sheet) = self.sheets.get(index) else { continue };
            let host = sheet.name.clone();
            let mut rewritten: Vec<(CellRef, String, bool)> = Vec::new();
            for (cell, data) in sheet.cells.iter() {
                let Some(py) = &data.py else { continue };
                let mut lost = false;
                let changed = crate::python::rewrite_xl(&py.code, |reference| {
                    let expr = gridcraft_formula::parse(reference).ok()?;
                    let before = gridcraft_formula::print(&expr);
                    let after = gridcraft_formula::print(&f(&host, expr));
                    lost |= (after.contains("#REF!") && !before.contains("#REF!")) || area_shape(&before) != area_shape(&after);
                    (after != before).then_some(after)
                });
                if let Some(code) = changed {
                    python_fits(&PyCode { code: code.clone(), object: py.object, ..Default::default() }, &host, cell)?;
                    rewritten.push((cell, code, lost));
                }
            }
            if rewritten.is_empty() {
                continue;
            }
            let Some(sheet) = self.sheet_mut(index) else { continue };
            for (cell, code, lost) in rewritten {
                if let Some(data) = sheet.cells.get_mut(cell)
                    && let Some(py) = data.py.as_mut()
                {
                    let py = Arc::make_mut(py);
                    py.code = code;
                    if lost {
                        py.output = None;
                        data.value = BLOCKED;
                    }
                }
            }
        }
        Ok(())
    }
}

impl crate::Preserved {
    /// Whether the sheet keeps drawing content whose anchors live in raw XML a structural edit
    /// cannot move: form controls and OLE objects kept as a legacy VML drawing or their own sheet
    /// elements. Kept printer settings, header and footer pictures and query tables are not
    /// positional and do not block an edit.
    pub fn has_anchored_drawings(&self) -> bool {
        self.vml.is_some() || self.elements.iter().any(|element| matches!(element.slot.as_str(), "controls" | "oleObjects"))
    }
}

/// The size of the area a reference names, used to tell a moved reference (same shape) from one
/// the edit grew or shrank.
fn area_shape(reference: &str) -> Option<(u32, u32)> {
    let range = RangeRef::parse(reference.rsplit('!').next()?)?;
    Some((range.height(), range.width()))
}

/// Refuses Python code an edit has made longer than one cell holds: the limit `python.set`
/// enforces and opening a file applies. The edit is refused rather than made, so no code is lost
/// and none keeps a reference the edit moved.
fn python_fits(py: &PyCode, sheet: &str, at: CellRef) -> Result<(), RewriteError> {
    if py.fits() { Ok(()) } else { Err(RewriteError::PythonTooLong { sheet: sheet.to_owned(), at }) }
}
