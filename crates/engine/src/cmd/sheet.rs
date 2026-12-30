//! Worksheets and structure: insert/delete rows, columns and cells; sheet tabs.

use std::sync::Arc;

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use gridcraft_formula::adjust::{Axis, Edit};
use gridcraft_model::{Anchor, AnchorMode, PivotDataCell, PivotLookup, Sheet, StyleTable, Visibility, Workbook};
use serde_json::{Value as Json, json};

use super::{
    CommandSpec, Ctx, EngineError, PROTECTED, Result, Session, bad, bool_param, cell_param_on, cmd, edit, has_clipboard, has_doc, ok, parse_lines,
    str_param, target_range, target_sheet, u32_param,
};

mod tabs;

use tabs::{activate, delete_sheet, hide_sheet, insert_sheet, move_sheet, rename_sheet, step_sheet, tab_color, unhide_sheet};
/// Register structural and sheet commands, including observable insertion-format budgets.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "home.insertRows",
            "Insert Sheet Rows",
            ["Home", "Cells", "Insert"],
            Some("Ctrl+Shift+="),
            "{rows?: \"3:5\", count?}: the new rows take the formats of the row above (Format Same As Above); returns formattingSkipped: true with formattingCellLimit (1,000,000) and formattingComparisonLimit (4,000,000) when either budget is exceeded",
            has_doc,
            |s, p| insert_lines(s, p, Axis::Rows)
        ),
        cmd!(
            "home.insertColumns",
            "Insert Sheet Columns",
            ["Home", "Cells", "Insert"],
            None,
            "{cols?: \"B:C\"}: the new columns take the formats of the column to the left; returns formattingSkipped: true with formattingCellLimit (1,000,000) and formattingComparisonLimit (4,000,000) when either budget is exceeded",
            has_doc,
            |s, p| insert_lines(s, p, Axis::Cols)
        ),
        cmd!("home.deleteRows", "Delete Sheet Rows", ["Home", "Cells", "Delete"], Some("Cmd+-"), "{rows?}", has_doc, |s, p| delete_lines(
            s,
            p,
            Axis::Rows
        )),
        cmd!("home.deleteColumns", "Delete Sheet Columns", ["Home", "Cells", "Delete"], None, "{cols?}", has_doc, |s, p| delete_lines(
            s,
            p,
            Axis::Cols
        )),
        cmd!("sheet.moveColumns", "Move Columns", [], None, "{cols?: \"B:C\", before: zero-based column index}", has_doc, move_columns),
        cmd!(
            "home.insertCells",
            "Insert Cells…",
            ["Home", "Cells", "Insert"],
            None,
            "{range?, shift: right|down|row|column}: the new cells take the formats of the cells above (down) or to the left (right); returns formattingSkipped: true with formattingCellLimit (1,000,000) and formattingComparisonLimit (4,000,000) when either budget is exceeded",
            has_doc,
            insert_cells
        ),
        cmd!(
            "home.insertCopiedCells",
            "Insert Copied Cells",
            ["Home", "Cells", "Insert"],
            None,
            "{at?: \"B3\", shift?: down|right}: inserts the copied cells at `at` (the active cell) and pastes them there. Whole copied rows or columns insert whole rows or columns; other blocks shift the cells at `at` down (default) or right. A cut of whole rows or columns moves them (Insert Cut Cells)",
            has_clipboard,
            insert_copied_cells
        ),
        cmd!("home.deleteCells", "Delete Cells…", ["Home", "Cells", "Delete"], None, "{range?, shift: left|up|row|column}", has_doc, delete_cells),
        cmd!("home.insertSheet", "Insert Sheet", ["Home", "Cells", "Insert"], Some("Shift+F11"), "{name?, before?: index}", has_doc, insert_sheet),
        cmd!("home.deleteSheet", "Delete Sheet", ["Home", "Cells", "Delete"], None, "{sheet?}", has_doc, delete_sheet),
        cmd!("sheet.rename", "Rename Sheet", ["Home", "Cells", "Format"], None, "{sheet?, name}", has_doc, rename_sheet),
        cmd!("sheet.move", "Move or Copy Sheet…", ["Home", "Cells", "Format"], None, "{sheet?, to: index, copy?: bool}", has_doc, move_sheet),
        cmd!("sheet.tabColor", "Tab Color", ["Home", "Cells", "Format"], None, "{sheet?, color: \"#FF0000\"|\"none\"}", has_doc, tab_color),
        cmd!("sheet.hide", "Hide Sheet", ["Home", "Cells", "Format", "Hide & Unhide"], None, "{sheet?}", has_doc, hide_sheet),
        cmd!("sheet.unhide", "Unhide Sheet…", ["Home", "Cells", "Format", "Hide & Unhide"], None, "{sheet}", has_doc, unhide_sheet),
        cmd!(noundo "sheet.activate", "Activate Sheet", [], None, "{sheet: index | name}", has_doc, activate),
        cmd!(noundo "sheet.next", "Next Sheet", [], Some("Ctrl+PageDown"), "{}", has_doc, |s, _| step_sheet(s, 1)),
        cmd!(noundo "sheet.previous", "Previous Sheet", [], Some("Ctrl+PageUp"), "{}", has_doc, |s, _| step_sheet(s, -1)),
    ]
}

fn lines(s: &Session, p: &Json, axis: Axis) -> Result<(u32, u32)> {
    let key = if axis == Axis::Rows { "rows" } else { "cols" };
    let r = match str_param(p, key).or_else(|| str_param(p, "range")) {
        Some(t) => parse_lines(t).ok_or_else(|| bad(key, format!("not a range: {t}")))?,
        None => s.doc()?.selection.current(),
    };
    let (a, b) = if axis == Axis::Rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let count = u32_param(p, "count").unwrap_or(b - a + 1).max(1);
    Ok((a, count))
}

/// Bottom-right line of an anchor (the `to` marker of a two-cell anchor) and the offset of that
/// corner inside it, in points. Measured against `sh`'s current geometry.
fn anchor_corner(sh: &Sheet, a: &Anchor) -> (u32, u32, f32, f32) {
    let x2 = sh.col_left(a.cell.col) + a.dx as f64 + a.width.max(0.0) as f64;
    let y2 = sh.row_top(a.cell.row) + a.dy as f64 + a.height.max(0.0) as f64;
    let tc = sh.col_at(x2);
    let tr = sh.row_at(y2);
    (tc, tr, (x2 - sh.col_left(tc)) as f32, (y2 - sh.row_top(tr)) as f32)
}

/// Repositions one floating object's anchor for a structural insert/delete, honouring its
/// [`AnchorMode`]: absolute objects ("Don't move or size with cells") stay put; "move but don't
/// size" follows its cell and keeps its size; "move and size" is re-fitted to the lines it lands
/// on. `corner` is the pre-edit bottom-right line/offset (from [`anchor_corner`]); a line deleted
/// out from under an edge collapses that edge onto `at`. `sh` is the post-edit grid, used to
/// measure the re-fitted size.
fn shift_anchor(sh: &Sheet, a: Anchor, corner: (u32, u32, f32, f32), axis: Axis, at: u32, map_line: &impl Fn(u32) -> Option<u32>) -> Anchor {
    if a.mode == AnchorMode::Absolute {
        return a;
    }
    let main = if axis == Axis::Rows { a.cell.row } else { a.cell.col };
    // A deleted anchor line collapses onto the line that takes its place.
    let nmain = map_line(main).unwrap_or(at);
    let (nr, nc) = if axis == Axis::Rows { (nmain, a.cell.col) } else { (a.cell.row, nmain) };
    if a.mode == AnchorMode::MoveOnly {
        return Anchor { cell: CellRef::new(nr, nc), ..a };
    }
    // Move and size: re-fit to the lines the object lands on. A far edge whose line was deleted
    // collapses onto the near cell, shrinking the object.
    let (tc, tr, tdx, tdy) = corner;
    let far = if axis == Axis::Rows { tr } else { tc };
    let nfar = map_line(far).unwrap_or(nmain);
    let (nbr, nbc) = if axis == Axis::Rows { (nfar, tc) } else { (tr, nfar) };
    let x1 = sh.col_left(nc) + a.dx as f64;
    let y1 = sh.row_top(nr) + a.dy as f64;
    let xn = sh.col_left(nbc) + tdx as f64;
    let yn = sh.row_top(nbr) + tdy as f64;
    Anchor { cell: CellRef::new(nr, nc), dx: a.dx, dy: a.dy, width: (xn - x1).max(0.0) as f32, height: (yn - y1).max(0.0) as f32, mode: a.mode }
}

/// Shifts everything that has a position on the sheet for an insert/delete.
fn shift_sheet_features(sh: &mut Sheet, axis: Axis, at: u32, count: u32, insert: bool) {
    let map_line = |v: u32| -> Option<u32> {
        if insert {
            if v >= at { v.checked_add(count) } else { Some(v) }
        } else if v < at {
            Some(v)
        } else if v >= at + count {
            Some(v - count)
        } else {
            None
        }
    };
    let e = if insert { Edit::Insert { axis, at, count } } else { Edit::Delete { axis, at, count } };
    let map_range = |r: RangeRef| map_range(r, &e);
    let map_cell = |c: CellRef| -> Option<CellRef> {
        match axis {
            Axis::Rows => map_line(c.row).map(|r| CellRef::new(r, c.col)),
            Axis::Cols => map_line(c.col).map(|x| CellRef::new(c.row, x)),
        }
    };
    // Floating objects: snapshot their bottom-right corners against the pre-shift geometry, so a
    // re-fit after the shift measures against the grid the object actually lands on.
    let obj_corners: Vec<(u32, u32, f32, f32)> = sh.object_anchors().map(|a| anchor_corner(sh, a)).collect();
    // Line info.
    let lines = if axis == Axis::Rows { &mut sh.rows } else { &mut sh.cols };
    let old = std::mem::take(lines);
    for (k, v) in old {
        if let Some(n) = map_line(k)
            && n < if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS }
        {
            lines.insert(n, v);
        }
    }
    sh.merges = sh.merges.iter().filter_map(|m| map_range(*m)).filter(|m| !m.is_single()).collect();
    for cf in sh.cond_formats.iter_mut() {
        let before = std::mem::take(&mut cf.ranges);
        let moves: Vec<(RangeRef, RangeRef)> = before.iter().filter_map(|r| map_range(*r).map(|m| (*r, m))).collect();
        cf.ranges = moves.iter().map(|(_, m)| *m).collect();
        rehost_rule(cf.rule.relative_formulas_mut(), &before, &moves, &e);
    }
    for er in sh.edit_ranges.iter_mut() {
        er.ranges = er.ranges.iter().filter_map(|r| map_range(*r)).collect();
    }
    sh.edit_ranges.retain(|er| !er.ranges.is_empty());
    sh.cond_formats.retain(|cf| !cf.ranges.is_empty());
    for dv in sh.validations.iter_mut() {
        let before = std::mem::take(&mut dv.ranges);
        let moves: Vec<(RangeRef, RangeRef)> = before.iter().filter_map(|r| map_range(*r).map(|m| (*r, m))).collect();
        dv.ranges = moves.iter().map(|(_, m)| *m).collect();
        rehost_rule(dv.formulas_mut(), &before, &moves, &e);
    }
    sh.validations.retain(|dv| !dv.ranges.is_empty());
    for t in sh.tables.iter_mut() {
        if let Some(r) = map_range(t.range) {
            if axis == Axis::Cols {
                shift_table_columns(t, at, count, insert);
            }
            t.range = r;
        } else {
            t.range = RangeRef::default();
        }
    }
    sh.tables.retain(|t| t.range != RangeRef::default() && !t.columns.is_empty());
    if let Some(af) = sh.autofilter.as_mut() {
        match map_range(af.range) {
            Some(r) => af.range = r,
            None => sh.autofilter = None,
        }
    }
    sh.cell_pictures =
        std::mem::take(&mut sh.cell_pictures).into_iter().filter_map(|(c, v)| map_cell(c).filter(CellRef::is_valid).map(|c| (c, v))).collect();
    sh.comments = std::mem::take(&mut sh.comments).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    sh.hyperlinks = std::mem::take(&mut sh.hyperlinks).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    // Floating objects follow their anchor lines per their [`AnchorMode`]. New anchors are
    // computed against the post-shift grid first (the re-fit needs its sizes), then written back
    // in the same `object_anchors` order the corners were snapshotted in.
    let new_anchors: Vec<Anchor> =
        sh.object_anchors().zip(&obj_corners).map(|(a, &corner)| shift_anchor(sh, *a, corner, axis, at, &map_line)).collect();
    for (a, n) in sh.object_anchors_mut().zip(new_anchors) {
        *a = n;
    }
    sh.sparklines.retain_mut(|sp| match map_cell(sp.cell) {
        Some(c) => {
            sp.cell = c;
            true
        }
        None => false,
    });
    if let Some(pa) = sh.print.print_area {
        sh.print.print_area = map_range(pa);
    }
    // PivotTables follow their report cells. A deleted anchor line collapses onto the line that
    // takes its place; a report deleted entirely has no last area until the next refresh.
    for pt in sh.pivots.iter_mut() {
        pt.anchor = map_cell(pt.anchor).unwrap_or_else(|| match axis {
            Axis::Rows => CellRef::new(at, pt.anchor.col),
            Axis::Cols => CellRef::new(pt.anchor.row, at),
        });
        let old = pt.last_range;
        pt.last_range = old.and_then(map_range);
        // GETPIVOTDATA's value cells are stored as offsets from the report's top-left cell, so
        // lines inserted or deleted inside the report move them as well. The moved cells go into
        // a new index (the shared one stays with the undo snapshots); a value cell deleted with
        // its line drops out, so it is #REF! rather than read from whatever took its place.
        let index = pt.data_index.clone();
        if let (Some(o), Some(n), Some(cells)) = (old, pt.last_range, index.cells()) {
            let (lo, hi) = if axis == Axis::Rows { (o.start.row, o.end.row) } else { (o.start.col, o.end.col) };
            let inside = at <= hi && if insert { at > lo } else { at.saturating_add(count) > lo };
            if inside {
                let moved: Vec<PivotDataCell> = cells
                    .iter()
                    .filter_map(|c| {
                        let to = map_cell(CellRef::new(o.start.row.checked_add(c.row)?, o.start.col.checked_add(c.col)?))?;
                        Some(PivotDataCell { row: to.row.checked_sub(n.start.row)?, col: to.col.checked_sub(n.start.col)?, ..c.clone() })
                    })
                    .collect();
                let lookup = PivotLookup::default();
                if !moved.is_empty() {
                    lookup.set_cells(moved);
                }
                pt.data_index = lookup;
            }
        }
    }
}

/// Rewrites every reference the workbook holds for a structural edit on `target`.
pub(super) fn rewrite(cx: &mut Ctx, target: &str, e: &Edit) -> Result<()> {
    rewrite_many(cx, target, std::slice::from_ref(e))
}

/// [`rewrite`] for several edits applied in order, parsing each reference once.
fn rewrite_many(cx: &mut Ctx, target: &str, edits: &[Edit]) -> Result<()> {
    cx.edits.extend(edits.iter().map(|e| (target.to_string(), e.clone())));
    super::edit::rewrite_all_formulas_many(&mut cx.wb, target, edits)
}

/// Inserting or deleting cells moves the copied block away from the stored source range, so, like
/// Excel, it cancels copy/cut mode for this workbook (a later paste would take the wrong cells).
fn cancel_copy_mode(s: &mut Session) {
    let uid = s.doc().map(|d| d.uid).ok();
    if s.clipboard.as_ref().is_some_and(|c| Some(c.doc_uid) == uid) {
        s.clipboard = None;
    }
}

/// Maximum newly stored style cells for one insert. Returns a formattingSkipped flag past it.
/// Most cells one insert formats like the line before. Past it (a thousand rows under a row
/// formatted cell by cell across the sheet), the inserted cells are left unformatted rather than
/// storing millions of them; whole rows and columns still take the line's own format.
const MAX_FORMAT_SAME_AS_ABOVE: u64 = 1_000_000;
/// Maximum preparatory format comparisons for one insertion or copied-style transfer.
const MAX_FORMAT_COMPARISONS: u64 = 4_000_000;

/// Gives the cells inserted at lines `at..at + count` the formats of the cells in line `at - 1`,
/// over `k0..=k1` across (Excel's "Format Same As Above", `Range.Insert`'s default `CopyOrigin`).
/// Only formats: values, formulas, comments, links and merges stay behind. An insert at the first
/// line has no line before it and keeps its cells unformatted. With `whole_lines` the new lines
/// already took the row or column format of the line before, so only its stored cells can differ.
fn format_same_as_before(wb: &mut Workbook, sheet: usize, axis: Axis, at: u32, count: u32, (k0, k1): (u32, u32), whole_lines: bool) -> bool {
    let Workbook { sheets, styles, .. } = wb;
    let Some(sh) = sheets.get_mut(sheet).map(Arc::make_mut) else { return false };
    let Some(prev) = at.checked_sub(1) else { return false };
    if k0 > k1 || count == 0 {
        return false;
    }
    let end = at.saturating_add(count).min(if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS });
    let lines = end.saturating_sub(at) as u64;
    let cell = |line: u32, k: u32| if axis == Axis::Rows { CellRef::new(line, k) } else { CellRef::new(k, line) };
    let line_style = if axis == Axis::Rows { sh.rows.get(&prev) } else { sh.cols.get(&prev) }.and_then(|l| l.style);
    // Where a source cell's format can differ from what the new cell gets from its row and column:
    // where a cell is stored, or (inserted cells only) where a row or column format reaches.
    let line_has_borders = line_style.is_some_and(|id| styles.get(id).borders != Default::default());
    let destination_line_format = !whole_lines
        && (if axis == Axis::Rows { &sh.rows } else { &sh.cols })
            .range(at..end)
            .any(|(_, info)| info.style.is_some_and(|id| id != gridcraft_model::StyleId::DEFAULT));
    let across: Vec<u32> = if destination_line_format || line_style.is_some() && (!whole_lines || line_has_borders) {
        (k0..=k1).collect()
    } else {
        let mut v: Vec<u32> = if axis == Axis::Rows {
            sh.cells.row(prev, k0, k1).map(|(k, _)| k).collect()
        } else {
            sh.cells.iter_range(RangeRef::new(cell(prev, k0), cell(prev, k1))).map(|(c, _)| c.row).collect()
        };
        // An inherited border can need clearing even when no source cell is stored.
        let other = if axis == Axis::Rows { &sh.cols } else { &sh.rows };
        v.extend(
            other
                .range(k0..=k1)
                .filter(|(_, l)| l.style.is_some_and(|id| !whole_lines || styles.get(id).borders != Default::default()))
                .map(|(k, _)| *k),
        );
        v.sort_unstable();
        v.dedup();
        v
    };
    // Sparse line formats can span the whole sheet. Derive each distinct border
    // transition once instead of cloning and interning a style for every row.
    let mut derived = std::collections::HashMap::new();
    let styled: Vec<_> = across
        .into_iter()
        .map(|k| {
            // Absence is the default format too: it can reset an inherited destination style.
            let source = sh.style_id(cell(prev, k));
            let far = if end < if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS } {
                sh.style_id(cell(end, k))
            } else {
                gridcraft_model::StyleId::DEFAULT
            };
            (k, *derived.entry((source, far)).or_insert_with(|| inserted_style(styles, source, far, axis)))
        })
        .collect();
    // New cells are empty after the shift. Group destination lines by their inherited style,
    // then count only cells whose source style actually differs. This avoids scanning a huge
    // rectangle of cells that already inherit the requested format.
    let along = if axis == Axis::Rows { &sh.rows } else { &sh.cols };
    let other = if axis == Axis::Rows { &sh.cols } else { &sh.rows };
    let mut groups = std::collections::BTreeMap::new();
    let mut unstyled_lines = lines;
    for (_, info) in along.range(at..end) {
        if let Some(style) = info.style {
            *groups.entry(Some(style)).or_insert(0_u64) += 1;
            unstyled_lines -= 1;
        }
    }
    if unstyled_lines > 0 {
        groups.insert(None, unstyled_lines);
    }
    // Bound preparatory comparisons independently of the number of stored results.
    // Otherwise many line-style groups can repeatedly scan a mostly inherited column.
    if (styled.len() as u64).saturating_mul(groups.len() as u64 + 1) > MAX_FORMAT_COMPARISONS {
        return true;
    }
    let mut work = std::collections::BTreeMap::new();
    let mut copies = 0_u64;
    for (line_style, n) in groups {
        let needed: Vec<_> = styled
            .iter()
            .copied()
            .filter(|(k, source)| {
                let cross_style = other.get(k).and_then(|info| info.style);
                let inherited = if axis == Axis::Rows { line_style.or(cross_style) } else { cross_style.or(line_style) };
                inherited.unwrap_or_default() != *source
            })
            .collect();
        copies = copies.saturating_add((needed.len() as u64).saturating_mul(n));
        if copies > MAX_FORMAT_SAME_AS_ABOVE {
            return true;
        }
        work.insert(line_style, needed);
    }
    if copies == 0 {
        return false;
    }
    for line in at..end {
        let line_style = if axis == Axis::Rows { sh.rows.get(&line) } else { sh.cols.get(&line) }.and_then(|info| info.style);
        if let Some(needed) = work.get(&line_style) {
            for &(k, st) in needed {
                sh.set_style(cell(line, k), st);
            }
        }
    }
    false
}

/// Keep the source's shared edge. The opposite and side edges continue only if the cell
/// across the gap also has them. This matches Excel's boxed-list middle and outside inserts;
/// mixed border weights/colors and diagonals are model-derived, not observed in Excel.
fn inserted_style(styles: &mut StyleTable, source: gridcraft_model::StyleId, far: gridcraft_model::StyleId, axis: Axis) -> gridcraft_model::StyleId {
    let far = styles.get(far).borders;
    styles.derive(source, |style| {
        let b = &mut style.borders;
        if axis == Axis::Rows {
            b.top = b.bottom;
            if far.top.is_none() {
                b.bottom = Default::default();
            }
            if far.left.is_none() {
                b.left = Default::default();
            }
            if far.right.is_none() {
                b.right = Default::default();
            }
        } else {
            b.left = b.right;
            if far.left.is_none() {
                b.right = Default::default();
            }
            if far.top.is_none() {
                b.top = Default::default();
            }
            if far.bottom.is_none() {
                b.bottom = Default::default();
            }
        }
    })
}

fn inherit_line_format(sh: &mut Sheet, axis: Axis, at: u32, count: u32) {
    if at == 0 {
        return;
    }
    let prev = if axis == Axis::Rows { sh.rows.get(&(at - 1)).copied() } else { sh.cols.get(&(at - 1)).copied() };
    if let Some(info) = prev {
        for i in at..at + count {
            let map = if axis == Axis::Rows { &mut sh.rows } else { &mut sh.cols };
            map.insert(i, gridcraft_model::LineInfo { hidden: false, outline: 0, collapsed: false, ..info });
        }
    }
}

fn check_push_off_sheet(s: &Session, sheet: usize, axis: Axis, at: u32, count: u32, limit: u32) -> Result<()> {
    if let Some(u) = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.used_range()) {
        let last = if axis == Axis::Rows { u.end.row } else { u.end.col };
        if last >= at && last as u64 + count as u64 >= limit as u64 {
            return Err(EngineError::Other("To prevent possible loss of data, GridCraft cannot shift nonblank cells off of the worksheet.".into()));
        }
    }
    Ok(())
}
/// Insert whole rows or columns after protection and push-off checks; report skipped format copying.
fn insert_lines(s: &mut Session, p: &Json, axis: Axis) -> Result<Json> {
    let (at, count) = lines(s, p, axis)?;
    let limit = if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS };
    if at.checked_add(count).is_none_or(|end| end > limit) {
        let cmd = if axis == Axis::Rows { "home.insertRows" } else { "home.insertColumns" };
        return Err(bad(cmd, "the inserted lines would extend past the end of the worksheet"));
    }
    check_lines_protection(s, p, axis, at, count, true)?;
    let sheet = target_sheet(s, p)?;
    check_push_off_sheet(s, sheet, axis, at, count, limit)?;
    let out = edit(s, |cx| {
        let name = cx.wb.sheet(sheet).map(|s| s.name.clone()).unwrap_or_default();
        cx.protection_checked = true;
        {
            let sh = cx.sheet_mut(sheet)?;
            match axis {
                Axis::Rows => sh.cells.shift_rows(at, count as i64),
                Axis::Cols => {
                    sh.cells.shift_cols(at, count as i64);
                    if at < sh.csv_min_columns {
                        sh.csv_min_columns = sh.csv_min_columns.saturating_add(count).min(MAX_COLS);
                    }
                }
            }
            shift_sheet_features(sh, axis, at, count, true);
            // New lines take the format of the line before (Excel's "Format Same As Above").
            inherit_line_format(sh, axis, at, count);
        }
        let across = if axis == Axis::Rows { MAX_COLS } else { MAX_ROWS };
        let formatting_skipped = format_same_as_before(&mut cx.wb, sheet, axis, at, count, (0, across - 1), true);
        rewrite(cx, &name, &Edit::Insert { axis, at, count })?;
        cx.structural = true;
        Ok(if formatting_skipped {
            json!({"formattingSkipped": true, "formattingCellLimit": MAX_FORMAT_SAME_AS_ABOVE, "formattingComparisonLimit": MAX_FORMAT_COMPARISONS})
        } else {
            Json::Null
        })
    })?;
    cancel_copy_mode(s);
    Ok(out)
}

/// The areas a line delete/insert targets as `(first line, count)`, merged and sorted from the
/// last line to the first so deleting one never shifts the next. A comma-separated list
/// (`"3:3,7:8"`) or a multi-area selection yields several; `count` forces the single-area form.
fn delete_areas(s: &Session, p: &Json, axis: Axis) -> Result<Vec<(u32, u32)>> {
    let key = if axis == Axis::Rows { "rows" } else { "cols" };
    let spans: Vec<(u32, u32)> = if u32_param(p, "count").is_some() {
        let (at, count) = lines(s, p, axis)?;
        let limit = if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS };
        // Deleting past the last line only removes up to the end of the worksheet.
        let count = count.min(limit.saturating_sub(at)).max(1);
        vec![(at, at.saturating_add(count - 1))]
    } else if let Some(t) = str_param(p, key).or_else(|| str_param(p, "range")) {
        t.split(',')
            .map(|part| {
                let r = parse_lines(part).ok_or_else(|| bad(key, format!("not a range: {part}")))?;
                Ok(if axis == Axis::Rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) })
            })
            .collect::<Result<_>>()?
    } else {
        s.doc()?.selection.ranges.iter().map(|r| if axis == Axis::Rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) }).collect()
    };
    let mut spans: Vec<(u32, u32)> = spans.into_iter().map(|(a, b)| (a.min(b), a.max(b))).collect();
    spans.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in spans {
        match merged.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    Ok(merged.into_iter().rev().map(|(a, b)| (a, b - a + 1)).collect())
}

/// When a worksheet row deletion takes an entire table body between a surviving header and total,
/// the first body row stays. Only the cells inside the table are cleared on that row.
fn retained_table_body_rows(sh: &Sheet, areas: &[(u32, u32)]) -> Vec<RangeRef> {
    let deletes = |row| areas.iter().any(|&(first, count)| row >= first && row - first < count);
    sh.tables
        .iter()
        .filter_map(|t| {
            let header = t.header_range()?;
            let body = t.data_range()?;
            let totals = t.totals_range()?;
            if deletes(header.start.row) || deletes(totals.start.row) || !areas.contains(&(body.start.row, body.height())) {
                return None;
            }
            Some(RangeRef::new(body.start, CellRef::new(body.start.row, body.end.col)))
        })
        .collect()
}

fn delete_lines(s: &mut Session, p: &Json, axis: Axis) -> Result<Json> {
    delete_sheet_lines(s, p, axis, true)
}

fn delete_sheet_lines(s: &mut Session, p: &Json, axis: Axis, preserve_table_body: bool) -> Result<Json> {
    let areas = delete_areas(s, p, axis)?;
    for &(at, count) in &areas {
        check_lines_protection(s, p, axis, at, count, false)?;
    }
    let sheet = target_sheet(s, p)?;
    // Like Excel, deleting whole rows never takes a table's header row without the whole table:
    // otherwise its first record would become the header and leave the table's data (#3753).
    if axis == Axis::Rows
        && let Some(sh) = s.doc()?.wb.sheet(sheet)
    {
        for &(at, count) in &areas {
            let range = RangeRef::rows(at, at.saturating_add(count.saturating_sub(1)).min(MAX_ROWS - 1));
            check_table_shift(sh, &Edit::DeleteCells { axis, range })?;
        }
    }
    let out = edit(s, |cx| {
        let name = cx.wb.sheet(sheet).map(|s| s.name.clone()).unwrap_or_default();
        cx.protection_checked = true;
        let mut areas = areas;
        {
            let sh = cx.sheet_mut(sheet)?;
            if axis == Axis::Rows && preserve_table_body {
                let retained = retained_table_body_rows(sh, &areas);
                areas.retain_mut(|(at, count)| {
                    if retained.iter().any(|row| row.start.row == *at) {
                        *at += 1;
                        *count -= 1;
                    }
                    *count > 0
                });
                for row in retained {
                    for (at, mut cell) in sh.take_cells(row) {
                        cell.value = gridcraft_core::Value::Empty;
                        cell.formula = None;
                        cell.py = None;
                        sh.cells.set(at, cell);
                    }
                }
            }
            // Cells move once, past every deleted area above or left of them.
            let ascending: Vec<(u32, u32)> = areas.iter().rev().copied().collect();
            match axis {
                Axis::Rows => sh.cells.delete_rows(&ascending),
                Axis::Cols => {
                    sh.cells.delete_cols(&ascending);
                    for &(at, count) in &areas {
                        sh.csv_min_columns -= count.min(sh.csv_min_columns.saturating_sub(at));
                    }
                }
            }
            // Last area first, so the earlier ones keep their positions.
            for &(at, count) in &areas {
                shift_sheet_features(sh, axis, at, count, false);
            }
        }
        let edits: Vec<Edit> = areas.iter().map(|&(at, count)| Edit::Delete { axis, at, count }).collect();
        rewrite_many(cx, &name, &edits)?;
        cx.structural = true;
        Ok(Json::Null)
    })?;
    cancel_copy_mode(s);
    Ok(out)
}

/// Reorders a contiguous block of whole columns without replacing the destination columns.
/// `before` is a boundary in the original sheet: moving B:C before E produces A,D,B,C,E.
fn move_columns(s: &mut Session, p: &Json) -> Result<Json> {
    let (from, count) = lines(s, p, Axis::Cols)?;
    let before = u32_param(p, "before").ok_or_else(|| bad("sheet.moveColumns", "missing `before`"))?;
    let end =
        from.checked_add(count).filter(|end| *end <= MAX_COLS).ok_or_else(|| bad("sheet.moveColumns", "source columns are outside the worksheet"))?;
    if before >= MAX_COLS || before.checked_add(count).is_none_or(|end| end > MAX_COLS) {
        return Err(bad("sheet.moveColumns", "destination columns are outside the worksheet"));
    }
    if (from..=end).contains(&before) {
        return Ok(json!({"cols": RangeRef::cols(from, end.saturating_sub(1)).a1()}));
    }
    let sheet = target_sheet(s, p)?;
    if let Some(u) = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.used_range())
        && u.end.col >= before
        && u.end.col as u64 + count as u64 >= MAX_COLS as u64
    {
        return Err(EngineError::Other("To prevent possible loss of data, columns cannot be shifted off of the worksheet.".into()));
    }
    // The checks must authorize the sheet this command modifies, not whatever sheet is active:
    // both get the index `target_sheet` resolved (from `sheet`, or a `Sheet!` range or cell).
    check_lines_protection(s, &json!({"cols": RangeRef::cols(before, before).a1(), "sheet": sheet}), Axis::Cols, before, count, true)?;
    check_lines_protection(s, &json!({"cols": RangeRef::cols(from, end - 1).a1(), "sheet": sheet}), Axis::Cols, from, count, false)?;

    let moved_from = if before <= from { from + count } else { from };
    if moved_from.checked_add(count).is_none_or(|end| end > MAX_COLS) {
        return Err(bad("sheet.moveColumns", "the move is too close to the worksheet boundary"));
    }
    let destination = before;
    let delete_at = moved_from;
    let final_start = if before > from { before - count } else { before };
    let active_row = s.doc()?.selection.active.row;
    let source = RangeRef::cols(moved_from, moved_from + count - 1);
    let out = edit(s, |cx| {
        let name = cx.wb.sheet(sheet).map(|sh| sh.name.clone()).unwrap_or_default();
        cx.protection_checked = true;
        // The moved columns' rules go with them as a cut's do, so a rule wider than them stays on
        // its other cells and checks what it did. Their parts are taken from the sheet before the
        // columns are made room for: a rule's formulas are written for its top-left cell, and
        // after the insert they no longer say what the moved cells read (a reference between the
        // rule's top-left and the moved columns has moved, the top-left has not).
        let insert = Edit::Insert { axis: Axis::Cols, at: before, count };
        let original = cx.wb.sheets.get(sheet).cloned().ok_or_else(|| bad("sheet.moveColumns", "no such sheet"))?;
        let at = CellRef::new(0, destination);
        let block = RangeRef::cols(from, end - 1);
        let mut cfs: Vec<gridcraft_model::CondFormat> = crate::cmd::data::moved_rule_parts(&original.cond_formats, block, at);
        let mut dvs: Vec<gridcraft_model::Validation> = crate::cmd::data::moved_rule_parts(&original.validations, block, at);
        // Each part's formulas, written for the moved cells where they stood, follow the insert
        // as those cells' formulas do; the move and delete below then rewrite them in place.
        let follow_insert = |t: &mut String| {
            if let Ok(e) = gridcraft_formula::parse(t.trim_start_matches('=')) {
                let e = gridcraft_formula::adjust::adjust(e, &name, &name, &insert);
                *t = format!("{}{}", if t.starts_with('=') { "=" } else { "" }, gridcraft_formula::print(&e));
            }
        };
        cfs.iter_mut().flat_map(|r| r.rule.formulas_mut()).for_each(follow_insert);
        dvs.iter_mut().flat_map(|r| r.formulas_mut()).for_each(follow_insert);

        {
            let sh = cx.sheet_mut(sheet)?;
            sh.cells.shift_cols(before, count as i64);
            shift_sheet_features(sh, Axis::Cols, before, count, true);
        }
        rewrite(cx, &name, &insert)?;

        let mut touched = Vec::new();
        crate::cmd::edit::place_moved_rules(cx, (sheet, sheet), source, at, (cfs, dvs))?;
        {
            let sh = cx.sheet_mut(sheet)?;
            let pictures: Vec<_> =
                sh.cell_pictures.iter().filter(|(cell, _)| source.contains(**cell)).map(|(cell, picture)| (*cell, picture.clone())).collect();
            let cells = sh.take_cells(source);
            let moved_lines: Vec<_> = (0..count).filter_map(|offset| sh.cols.remove(&(moved_from + offset)).map(|info| (offset, info))).collect();
            let movement = Edit::Move { from: source, to_row: 0, to_col: destination };
            // (Its conditional formats and validation no longer touch the moved columns.)
            shift_cell_features(sh, &movement);
            for object in sh
                .charts
                .iter_mut()
                .map(|o| &mut o.anchor)
                .chain(sh.images.iter_mut().map(|o| &mut o.anchor))
                .chain(sh.shapes.iter_mut().map(|o| &mut o.anchor))
            {
                if object.mode != AnchorMode::Absolute && (moved_from..moved_from + count).contains(&object.cell.col) {
                    object.cell.col = destination + (object.cell.col - moved_from);
                }
            }
            for (cell, value) in cells {
                let dest = CellRef::new(cell.row, destination + (cell.col - moved_from));
                sh.cells.set(dest, value);
                touched.extend([cell, dest]);
            }
            for (cell, picture) in pictures {
                let dest = CellRef::new(cell.row, destination + (cell.col - moved_from));
                sh.cell_pictures.insert(dest, picture);
            }
            for (offset, info) in moved_lines {
                sh.cols.insert(destination + offset, info);
            }
        }
        for cell in touched {
            cx.touch(sheet, cell);
        }
        rewrite(cx, &name, &Edit::Move { from: source, to_row: 0, to_col: destination })?;

        {
            let sh = cx.sheet_mut(sheet)?;
            sh.cells.shift_cols(delete_at + count, -(count as i64));
            shift_sheet_features(sh, Axis::Cols, delete_at, count, false);
        }
        rewrite(cx, &name, &Edit::Delete { axis: Axis::Cols, at: delete_at, count })?;
        *cx.sel = crate::Selection {
            active: CellRef::new(active_row, final_start),
            anchor: CellRef::new(active_row, final_start),
            ranges: vec![RangeRef::cols(final_start, final_start + count - 1)],
        };
        cx.structural = true;
        Ok(json!({"cols": RangeRef::cols(final_start, final_start + count - 1).a1()}))
    })?;
    cancel_copy_mode(s);
    Ok(out)
}
/// Shift cells within the target block and copy the preceding effective formats within the budgets.
fn insert_cells(s: &mut Session, p: &Json) -> Result<Json> {
    let shift = str_param(p, "shift").unwrap_or("down");
    let r = target_range(s, p)?;
    match shift {
        "row" | "entireRow" => return insert_lines(s, &json!({"rows": format!("{}:{}", r.start.row + 1, r.end.row + 1)}), Axis::Rows),
        "column" | "entireColumn" => return insert_lines(s, &json!({"cols": RangeRef::cols(r.start.col, r.end.col).a1()}), Axis::Cols),
        _ => {}
    }
    let e = Edit::InsertCells { axis: if shift == "right" { Axis::Cols } else { Axis::Rows }, range: r };
    let sheet = target_sheet(s, p)?;
    if let Some(sh) = s.doc()?.wb.sheet(sheet) {
        check_table_shift(sh, &e)?;
        // Refuse to push data off the sheet: cells in the last `width`/`height` positions would be dropped.
        let doomed = if shift == "right" {
            RangeRef::new(CellRef::new(r.start.row, r.start.col.max(MAX_COLS.saturating_sub(r.width()))), CellRef::new(r.end.row, MAX_COLS - 1))
        } else {
            RangeRef::new(CellRef::new(r.start.row.max(MAX_ROWS.saturating_sub(r.height())), r.start.col), CellRef::new(MAX_ROWS - 1, r.end.col))
        };
        if sh.cells.iter_range(doomed).any(|(_, x)| x.has_content()) {
            return Err(EngineError::Other("To prevent possible loss of data, GridCraft cannot shift nonblank cells off of the worksheet.".into()));
        }
    }
    let right = shift == "right";
    let out = edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        if right {
            sh.cells.shift_cols_in_rows(r.start.row, r.end.row, r.start.col, r.width() as i64);
        } else {
            sh.cells.shift_rows_in_cols(r.start.col, r.end.col, r.start.row, r.height() as i64);
        }
        shift_cell_features(sh, &e);
        // The new cells take the format of the cells above them, or to their left for a shift right.
        let formatting_skipped = if right {
            format_same_as_before(&mut cx.wb, sheet, Axis::Cols, r.start.col, r.width(), (r.start.row, r.end.row), false)
        } else {
            format_same_as_before(&mut cx.wb, sheet, Axis::Rows, r.start.row, r.height(), (r.start.col, r.end.col), false)
        };
        let name = cx.wb.sheet(sheet).map(|s| s.name.clone()).unwrap_or_default();
        rewrite(cx, &name, &e)?;
        cx.structural = true;
        Ok(if formatting_skipped {
            json!({"formattingSkipped": true, "formattingCellLimit": MAX_FORMAT_SAME_AS_ABOVE, "formattingComparisonLimit": MAX_FORMAT_COMPARISONS})
        } else {
            Json::Null
        })
    })?;
    cancel_copy_mode(s);
    Ok(out)
}

fn delete_cells(s: &mut Session, p: &Json) -> Result<Json> {
    let shift = str_param(p, "shift").unwrap_or("up");
    let r = target_range(s, p)?;
    match shift {
        "row" | "entireRow" => return delete_lines(s, &json!({"rows": format!("{}:{}", r.start.row + 1, r.end.row + 1)}), Axis::Rows),
        "column" | "entireColumn" => return delete_lines(s, &json!({"cols": RangeRef::cols(r.start.col, r.end.col).a1()}), Axis::Cols),
        _ => {}
    }
    let e = Edit::DeleteCells { axis: if shift == "left" { Axis::Cols } else { Axis::Rows }, range: r };
    let sheet = target_sheet(s, p)?;
    if let Some(sh) = s.doc()?.wb.sheet(sheet) {
        check_table_shift(sh, &e)?;
    }
    let left = shift == "left";
    let out = edit(s, |cx| {
        let name = cx.wb.sheet(sheet).map(|s| s.name.clone()).unwrap_or_default();
        {
            let sh = cx.sheet_mut(sheet)?;
            sh.take_cells(r);
            if left {
                sh.cells.shift_cols_in_rows(r.start.row, r.end.row, r.end.col + 1, -(r.width() as i64));
            } else {
                sh.cells.shift_rows_in_cols(r.start.col, r.end.col, r.end.row + 1, -(r.height() as i64));
            }
            shift_cell_features(sh, &e);
        }
        // References into the deleted cells become #REF!; the rest move.
        rewrite(cx, &name, &e)?;
        cx.structural = true;
        Ok(Json::Null)
    })?;
    cancel_copy_mode(s);
    Ok(out)
}

/// Insert Copied Cells / Insert Cut Cells: makes room at the destination, then pastes (or, for a
/// cut, moves) the clipboard there, as one undo step.
fn insert_copied_cells(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(clip) = s.clipboard.clone() else { return Err(EngineError::Other("Nothing to paste.".into())) };
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let at = cell_param_on(s, p, "at", sheet)?.unwrap_or(d.selection.current().start);
    let shift = str_param(p, "shift").unwrap_or("down");
    if shift != "down" && shift != "right" {
        return Err(bad("home.insertCopiedCells", format!("unknown `shift`: {shift} (down or right)")));
    }
    let sel = clip.selected;
    let rows = sel.is_full_rows();
    let cols = sel.is_full_cols();
    if rows && cols {
        return Err(EngineError::Other("The copy area is the whole sheet; there is no room to insert it.".into()));
    }
    let same_doc = d.uid == clip.doc_uid;
    let cut = clip.cut && same_doc;
    if cut && !rows && !cols {
        return Err(EngineError::Other("Insert Cut Cells works on whole rows or columns; cut whole rows or columns, or use Paste.".into()));
    }
    // A cut works on the live workbook, where tab edits since the cut may have moved its sheet.
    let original = clip.clone();
    let mut clip = clip;
    if cut {
        let Some(live) = clip.live_sheet(&d.wb) else { return Err(EngineError::Other("The cut cells' sheet no longer exists.".into())) };
        clip.sheet = live;
        clip.wb = d.wb.clone();
    }
    // A moved block can't be inserted inside itself.
    if cut && clip.sheet == sheet {
        let inside = if rows { at.row > sel.start.row && at.row <= sel.end.row } else { at.col > sel.start.col && at.col <= sel.end.col };
        if inside {
            return Err(EngineError::Other("The cut rows or columns can't be inserted inside themselves.".into()));
        }
    }
    let revision = d.revision;
    let before = (d.wb.clone(), d.selection.clone());
    // Inside an undo group the nested steps add no undo entries of their own.
    let nested_entries = !s.in_group(d.uid);
    let result = insert_copied_steps(s, &clip, sheet, at, shift, cut);
    let d = s.doc_mut()?;
    // The nested steps collapse into this command's single undo step.
    if nested_entries {
        for _ in 0..d.revision.saturating_sub(revision) {
            d.undo.pop();
        }
    }
    match result {
        Ok((final_range, out)) => {
            d.selection = crate::Selection { active: final_range.start, anchor: final_range.start, ranges: vec![final_range] };
            // Like inserting cells, this ends copy mode (the copied block may have moved).
            cancel_copy_mode(s);
            Ok(out)
        }
        Err(e) => {
            d.wb = before.0;
            d.selection = before.1;
            d.calc.rebuild(&d.wb);
            s.clipboard = Some(original);
            Err(e)
        }
    }
}
/// Insert space, paste the captured clipboard and finish a cut move inside the caller's undo transaction.
fn insert_copied_steps(s: &mut Session, clip: &crate::Clipboard, sheet: usize, at: CellRef, shift: &str, cut: bool) -> Result<(RangeRef, Json)> {
    let sel = clip.selected;
    let rows = sel.is_full_rows();
    let cols = sel.is_full_cols();
    // Where the copied block's top-left lands, relative to the (untrimmed) copied lines.
    let (inserted, paste_at) = if rows {
        let h = sel.height();
        let start = at.row;
        let r = format!("{}:{}", start as u64 + 1, start as u64 + h as u64);
        s.execute("home.insertRows", json!({"rows": r, "sheet": sheet}))?;
        let dr = clip.range.start.row.saturating_sub(sel.start.row);
        (RangeRef::rows(start, start.saturating_add(h - 1).min(MAX_ROWS - 1)), CellRef::new(start.saturating_add(dr), clip.range.start.col))
    } else if cols {
        let w = sel.width();
        let start = at.col;
        let end = start.saturating_add(w - 1).min(MAX_COLS - 1);
        s.execute("home.insertColumns", json!({"cols": RangeRef::cols(start, end).a1(), "sheet": sheet}))?;
        let dc = clip.range.start.col.saturating_sub(sel.start.col);
        (RangeRef::cols(start, end), CellRef::new(clip.range.start.row, start.saturating_add(dc)))
    } else {
        let end = at
            .offset(clip.range.height() as i64 - 1, clip.range.width() as i64 - 1)
            .ok_or_else(|| EngineError::Other("The copied cells don't fit on the sheet at this position.".into()))?;
        let block = RangeRef::new(at, end);
        s.execute("home.insertCells", json!({"range": block.a1(), "shift": shift, "sheet": sheet}))?;
        (block, at)
    };
    // Inserting ended copy mode; bring the clipboard back for the paste. A cut reads the live
    // workbook, so it follows the source if the insert pushed it along.
    let mut clip = clip.clone();
    if cut {
        let pushed = clip.sheet == sheet && if rows { sel.start.row >= at.row } else { sel.start.col >= at.col };
        if pushed {
            let (dr, dc) = if rows { (inserted.height() as i64, 0) } else { (0, inserted.width() as i64) };
            clip.range = RangeRef::new(clip.range.start.offset_clamped(dr, dc), clip.range.end.offset_clamped(dr, dc));
            clip.selected = RangeRef::new(sel.start.offset_clamped(dr, dc), sel.end.offset_clamped(dr, dc));
        }
        clip.wb = s.doc()?.wb.clone();
    }
    let source_lines = clip.selected;
    s.clipboard = Some(clip.clone());
    let out = s.execute("edit.pasteSpecial", json!({"what": "all", "at": paste_at.a1(), "sheet": sheet}))?;
    if !cut {
        copy_inserted_formats(s, &clip, sheet, inserted)?;
        return Ok((inserted, out));
    }
    // Close the gap the moved lines left behind.
    let (removed, before_dest) = if rows {
        delete_sheet_lines(
            s,
            &json!({"rows": format!("{}:{}", source_lines.start.row as u64 + 1, source_lines.end.row as u64 + 1), "sheet": clip.sheet}),
            Axis::Rows,
            false,
        )?;
        (source_lines.height(), clip.sheet == sheet && source_lines.start.row < inserted.start.row)
    } else {
        s.execute("home.deleteColumns", json!({"cols": RangeRef::cols(source_lines.start.col, source_lines.end.col).a1(), "sheet": clip.sheet}))?;
        (source_lines.width(), clip.sheet == sheet && source_lines.start.col < inserted.start.col)
    };
    let moved = if before_dest {
        let (dr, dc) = if rows { (-(removed as i64), 0) } else { (0, -(removed as i64)) };
        RangeRef::new(inserted.start.offset_clamped(dr, dc), inserted.end.offset_clamped(dr, dc))
    } else {
        inserted
    };
    Ok((moved, out))
}

/// Copy effective formats without carrying source axis sizes, visibility or other metadata.
/// Whole-line styles stay sparse; only differing cell overrides are materialized, with a cap.
fn copy_inserted_formats(s: &mut Session, clip: &crate::Clipboard, sheet: usize, inserted: RangeRef) -> Result<()> {
    let src = if clip.selected.is_full_rows() || clip.selected.is_full_cols() { clip.selected } else { clip.range };
    let source = clip.wb.sheet(clip.sheet).ok_or_else(|| EngineError::Other("The copied sheet no longer exists.".into()))?;
    edit(s, |cx| {
        // Undo can recycle identifiers even in the same document; the clipboard owns a snapshot.
        let mut styles = std::collections::HashMap::new();
        let mut mapped = |id| *styles.entry(id).or_insert_with(|| cx.wb.styles.intern(clip.wb.styles.get(id).clone()));
        // Re-intern before borrowing the destination. Include inherited styles, not only cells.
        let mut map = std::collections::HashMap::new();
        for id in source
            .cells
            .iter_range(src)
            .map(|(_, c)| c.style)
            .chain(source.rows.values().chain(source.cols.values()).filter_map(|i| i.style))
            .chain(std::iter::once(gridcraft_model::StyleId::DEFAULT))
        {
            map.entry(id).or_insert_with(|| mapped(id));
        }
        let dest = cx.sheet_mut(sheet)?;
        if src.is_full_rows() || src.is_full_cols() {
            let (from, to, start, end, dest_start) = if src.is_full_rows() {
                (&source.rows, &mut dest.rows, src.start.row, src.end.row, inserted.start.row)
            } else {
                (&source.cols, &mut dest.cols, src.start.col, src.end.col, inserted.start.col)
            };
            for i in start..=end {
                let style = from.get(&i).and_then(|info| info.style).map(|id| map[&id]);
                let key = dest_start + i - start;
                if style.is_some() || to.contains_key(&key) {
                    to.entry(key).or_default().style = style;
                }
            }
        }
        let mut candidates = std::collections::BTreeSet::new();
        let mut visits = 0u64;
        let mut add = |r, c| -> Result<()> {
            visits += 1;
            if visits > MAX_FORMAT_COMPARISONS {
                return Err(EngineError::Other("Too many cell formats to compare at once (limit: 4,000,000).".into()));
            }
            let from = CellRef::new(src.start.row + r, src.start.col + c);
            let to = CellRef::new(inserted.start.row + r, inserted.start.col + c);
            if map[&source.style_id(from)] == dest.style_id(to) {
                return Ok(());
            }
            candidates.insert((r, c));
            if candidates.len() > 1_000_000 {
                return Err(EngineError::Other("Too many differing cell formats to insert at once (limit: 1,000,000).".into()));
            }
            Ok(())
        };
        for (c, _) in source.cells.iter_range(src) {
            add(c.row - src.start.row, c.col - src.start.col)?;
        }
        for (c, _) in dest.cells.iter_range(inserted) {
            add(c.row - inserted.start.row, c.col - inserted.start.col)?;
        }
        // Equal line styles need no visits. Orthogonal line styles and explicit overrides
        // are compared below using the actual effective style (rows take priority).
        for (a, b, source_start, dest_start, count, across, rows) in [
            (&source.rows, &dest.rows, src.start.row, inserted.start.row, src.height(), src.width(), true),
            (&source.cols, &dest.cols, src.start.col, inserted.start.col, src.width(), src.height(), false),
        ] {
            let lines: std::collections::BTreeSet<_> = a
                .range(source_start..source_start + count)
                .map(|(i, _)| i - source_start)
                .chain(b.range(dest_start..dest_start + count).map(|(i, _)| i - dest_start))
                .collect();
            for i in lines {
                let from = a.get(&(source_start + i)).and_then(|x| x.style).unwrap_or_default();
                let to = b.get(&(dest_start + i)).and_then(|x| x.style).unwrap_or_default();
                if map[&from] == to {
                    continue;
                }
                for j in 0..across {
                    if rows {
                        add(i, j)?;
                    } else {
                        add(j, i)?;
                    }
                }
            }
        }
        for (r, c) in candidates {
            let from = CellRef::new(src.start.row + r, src.start.col + c);
            let to = CellRef::new(inserted.start.row + r, inserted.start.col + c);
            let style = map[&source.style_id(from)];
            if dest.style_id(to) != style {
                dest.set_style(to, style);
            }
        }
        Ok(())
    })
}

/// Sheet protection for inserting or deleting rows/columns: the protection must allow it, and
/// deleted lines must not hold locked cells.
fn check_lines_protection(s: &Session, p: &Json, axis: Axis, at: u32, count: u32, insert: bool) -> Result<()> {
    let sheet = target_sheet(s, p)?;
    let wb = &s.doc()?.wb;
    let Some(sh) = wb.sheet(sheet) else { return Ok(()) };
    let Some(pr) = &sh.protection else { return Ok(()) };
    let allowed = match (axis, insert) {
        (Axis::Rows, true) => pr.insert_rows,
        (Axis::Rows, false) => pr.delete_rows,
        (Axis::Cols, true) => pr.insert_columns,
        (Axis::Cols, false) => pr.delete_columns,
    };
    let locked = |st: gridcraft_model::StyleId| wb.styles.get(st).protection.locked;
    let refuse = || EngineError::Other(PROTECTED.into());
    if !allowed {
        return Err(refuse());
    }
    if insert {
        return Ok(());
    }
    let end = at.saturating_add(count - 1).min(if axis == Axis::Rows { MAX_ROWS - 1 } else { MAX_COLS - 1 });
    let lines = LockedLines::of(sh, axis, &locked);
    if !(at..=end).all(|i| lines.unlocked(sh, i, &locked)) {
        return Err(refuse());
    }
    Ok(())
}

/// Whether every cell of a row or column is unlocked, which Excel requires before it deletes the
/// line on a protected sheet ("You are trying to delete a row that contains a locked cell"),
/// however the Delete Rows or Delete Columns permission is set.
///
/// A cell the sheet does not store is judged by the style `Sheet::style_id` gives it: its row's
/// format, then its column's, then the default: the workbook's Normal style, locked unless the
/// file unlocked it (see `unlocked`). Reading a line with no format of
/// its own as the default refused every delete, even over a row the user had unlocked through
/// its columns; reading it as unlocked passed a blank row whose cells are all locked by default.
/// The cross lines' formats are summarised once here, since a delete can span a million rows.
struct LockedLines {
    axis: Axis,
    /// Cross lines (columns for a row, rows for a column) whose own format is locked.
    locked_cross: Vec<u32>,
    /// How many cross lines have no format of their own, and so no say over a cell they cross.
    plain_count: u32,
}

impl LockedLines {
    fn of(sh: &Sheet, axis: Axis, locked: &impl Fn(gridcraft_model::StyleId) -> bool) -> Self {
        let (cross, cross_len) = if axis == Axis::Rows { (&sh.cols, MAX_COLS) } else { (&sh.rows, MAX_ROWS) };
        let styled: Vec<_> = cross.iter().filter_map(|(k, x)| x.style.map(|st| (*k, st))).collect();
        let locked_cross = styled.iter().filter(|(_, st)| locked(*st)).map(|(k, _)| *k).collect();
        Self { axis, locked_cross, plain_count: cross_len - styled.len() as u32 }
    }

    fn unlocked(&self, sh: &Sheet, i: u32, locked: &impl Fn(gridcraft_model::StyleId) -> bool) -> bool {
        let rows = self.axis == Axis::Rows;
        let (line, cross_len) = if rows { (RangeRef::rows(i, i), MAX_COLS) } else { (RangeRef::cols(i, i), MAX_ROWS) };
        let mut stored = std::collections::HashSet::new();
        for (at, cell) in sh.cells.iter_range(line) {
            if locked(cell.style) {
                return false;
            }
            stored.insert(if rows { at.col } else { at.row });
        }
        if stored.len() as u32 == cross_len {
            return true;
        }
        let (own_lines, cross) = if rows { (&sh.rows, &sh.cols) } else { (&sh.cols, &sh.rows) };
        let own = own_lines.get(&i).and_then(|x| x.style);
        // A row's own format is the first one its empty cells take, so it decides alone.
        if rows && let Some(st) = own {
            return !locked(st);
        }
        // Otherwise a cross line's locked format reaches every cell of this line it crosses
        // (for a column, a row's format comes before the column's own).
        if self.locked_cross.iter().any(|k| !stored.contains(k)) {
            return false;
        }
        // The cells left are those under a cross line with no format. Deleting a column, they take
        // the column's own format, which may unlock them all. Deleting a row, neither line has a
        // format, so they take the default; when it is locked, each has to be a stored cell, and
        // the stored ones were all checked above.
        if !rows && own.is_some_and(|st| !locked(st)) {
            return true;
        }
        // Neither line has a format, so the cells take the workbook's Normal style, which a file
        // may have unlocked: then they all are.
        if own.is_none() && !locked(gridcraft_model::StyleId::DEFAULT) {
            return true;
        }
        let plain = stored.iter().filter(|k| !cross.get(k).is_some_and(|x| x.style.is_some())).count();
        plain as u32 == self.plain_count
    }
}

/// Where a range of the edited sheet goes after a structural edit (`None` = deleted).
pub(crate) fn map_range(r: RangeRef, e: &Edit) -> Option<RangeRef> {
    let expr = gridcraft_formula::Expr::Ref(gridcraft_formula::Reference {
        sheet: gridcraft_formula::SheetSel::Current,
        kind: gridcraft_formula::RefKind::Range(
            gridcraft_formula::Anchor { row: r.start.row, col: r.start.col, row_abs: false, col_abs: false },
            gridcraft_formula::Anchor { row: r.end.row, col: r.end.col, row_abs: false, col_abs: false },
        ),
    });
    match gridcraft_formula::adjust::adjust(expr, "S", "S", e) {
        gridcraft_formula::Expr::Ref(r) => Some(r.range()),
        _ => None,
    }
}

/// A conditional format's or validation's formulas are written for its ranges' top-left cell.
/// When an edit moves its ranges (`moves`: each range before and after) so the top-left is
/// another cell, they are re-hosted at that cell where it stood before the edit; rewriting the
/// workbook's references for the edit then moves them as it moves a formula there. A range
/// moved whole keeps its cells in step, so its top-left stood where the range's offset says;
/// one cut short (its first cells deleted), or one whose own cells an insert or delete of cells
/// shifted only in part into its top-left, takes the cell that moved into its place.
/// `before` is every range the rule had before the edit (the formulas are written for their
/// top-left cell, which may lie in a range the edit removed).
fn rehost_rule(formulas: Vec<&mut String>, before: &[RangeRef], moves: &[(RangeRef, RangeRef)], e: &Edit) {
    let (Some(from), Some(to)) = (RangeRef::top_left(before), RangeRef::top_left(&moves.iter().map(|(_, m)| *m).collect::<Vec<_>>())) else {
        return;
    };
    let whole = |(r, m): &(RangeRef, RangeRef)| r.width() == m.width() && r.height() == m.height();
    let back = |c: CellRef, (r, m): &(RangeRef, RangeRef)| {
        CellRef::new(
            (i64::from(c.row) - i64::from(m.start.row) + i64::from(r.start.row)).max(0) as u32,
            (i64::from(c.col) - i64::from(m.start.col) + i64::from(r.start.col)).max(0) as u32,
        )
    };
    let holder = moves.iter().find(|(_, m)| m.contains(to));
    let same_shift = moves.iter().all(whole)
        && moves.windows(2).all(|w| match w {
            [a, b] => back(to, a) == back(to, b),
            _ => true,
        });
    // Inserting or deleting cells can shift part of a range and keep its size (cells deleted in
    // its first column only, say): when the cell the shift put at its top-left was one of the
    // rule's own cells, the formulas follow that cell.
    let shifted_in = matches!(e, Edit::InsertCells { .. } | Edit::DeleteCells { .. })
        .then(|| pre_image(e, to))
        .filter(|p| *p != to && before.iter().any(|r| r.contains(*p)));
    let at = match holder {
        Some(_) if shifted_in.is_some() => shifted_in.unwrap_or(to),
        Some(p) if whole(p) => back(to, p),
        Some(_) => pre_image(e, to),
        None if same_shift => moves.first().map_or(to, |p| back(to, p)),
        None => pre_image(e, to),
    };
    if at != from {
        for f in formulas {
            *f = crate::cmd::data::move_rule_formula(f, from, at);
        }
    }
}

/// Where the cell that `e` puts at `c` stood before it (`c` itself when nothing moved it).
fn pre_image(e: &Edit, c: CellRef) -> CellRef {
    let (axis, count) = match *e {
        Edit::Insert { axis, count, .. } | Edit::Delete { axis, count, .. } => (axis, count),
        Edit::InsertCells { axis, range } | Edit::DeleteCells { axis, range } => {
            (axis, if axis == Axis::Rows { range.height() } else { range.width() })
        }
        // A move takes ranges whole, which `rehost_rule` handles by their offset.
        Edit::Move { .. } | Edit::MoveToSheet { .. } => return c,
    };
    let along = |d: i64| match axis {
        Axis::Rows => c.offset(d, 0),
        Axis::Cols => c.offset(0, d),
    };
    [Some(c), along(i64::from(count)), along(-i64::from(count))]
        .into_iter()
        .flatten()
        .find(|p| map_range(RangeRef::cell(*p), e).map(|r| r.start) == Some(c))
        .unwrap_or(c)
}

/// Shifts what Insert/Delete Cells moves along with the cells: merged areas, conditional
/// format, validation, table, filter and print-area ranges, notes, links and sparklines.
pub(super) fn shift_cell_features(sh: &mut Sheet, e: &Edit) {
    let map_cell = |c: CellRef| map_range(RangeRef::cell(c), e).map(|r| r.start);
    sh.merges = sh.merges.iter().filter_map(|m| map_range(*m, e)).filter(|m| !m.is_single()).collect();
    for cf in sh.cond_formats.iter_mut() {
        let before = std::mem::take(&mut cf.ranges);
        let moves: Vec<(RangeRef, RangeRef)> = before.iter().filter_map(|r| map_range(*r, e).map(|m| (*r, m))).collect();
        cf.ranges = moves.iter().map(|(_, m)| *m).collect();
        rehost_rule(cf.rule.relative_formulas_mut(), &before, &moves, e);
    }
    for er in sh.edit_ranges.iter_mut() {
        er.ranges = er.ranges.iter().filter_map(|r| map_range(*r, e)).collect();
    }
    sh.edit_ranges.retain(|er| !er.ranges.is_empty());
    sh.cond_formats.retain(|cf| !cf.ranges.is_empty());
    for dv in sh.validations.iter_mut() {
        let before = std::mem::take(&mut dv.ranges);
        let moves: Vec<(RangeRef, RangeRef)> = before.iter().filter_map(|r| map_range(*r, e).map(|m| (*r, m))).collect();
        dv.ranges = moves.iter().map(|(_, m)| *m).collect();
        rehost_rule(dv.formulas_mut(), &before, &moves, e);
    }
    sh.validations.retain(|dv| !dv.ranges.is_empty());
    for t in sh.tables.iter_mut() {
        // Cells inserted or deleted across a table's full height add or remove table columns.
        if let Edit::InsertCells { axis: Axis::Cols, range } | Edit::DeleteCells { axis: Axis::Cols, range } = *e
            && range.start.row <= t.range.start.row
            && range.end.row >= t.range.end.row
        {
            shift_table_columns(t, range.start.col, range.width(), matches!(e, Edit::InsertCells { .. }));
        }
        t.range = map_range(t.range, e).unwrap_or_default();
    }
    sh.tables.retain(|t| t.range != RangeRef::default() && !t.columns.is_empty());
    if let Some(af) = sh.autofilter.as_mut() {
        match map_range(af.range, e) {
            Some(r) => af.range = r,
            None => sh.autofilter = None,
        }
    }
    sh.cell_pictures =
        std::mem::take(&mut sh.cell_pictures).into_iter().filter_map(|(c, v)| map_cell(c).filter(CellRef::is_valid).map(|c| (c, v))).collect();
    sh.comments = std::mem::take(&mut sh.comments).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    sh.hyperlinks = std::mem::take(&mut sh.hyperlinks).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    for sp in sh.sparklines.iter_mut() {
        if let Some(c) = map_cell(sp.cell) {
            sp.cell = c;
        }
    }
    if let Some(pa) = sh.print.print_area {
        sh.print.print_area = map_range(pa, e);
    }
}

/// Columns inserted inside a table become new table columns (with names no other column has);
/// deleted ones leave it.
fn shift_table_columns(t: &mut gridcraft_model::Table, at: u32, count: u32, insert: bool) {
    if insert {
        if at > t.range.start.col && at <= t.range.end.col {
            let idx = (at - t.range.start.col) as usize;
            let mut n = t.columns.len();
            for k in 0..count as usize {
                let name = loop {
                    n += 1;
                    let name = format!("Column{n}");
                    if !t.columns.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
                        break name;
                    }
                };
                let col = gridcraft_model::TableColumn {
                    name,
                    totals: Default::default(),
                    totals_label: None,
                    formula: None,
                    unique_name: None,
                    query_field_id: None,
                    xml: None,
                };
                t.columns.insert((idx + k).min(t.columns.len()), col);
            }
        }
        return;
    }
    let lo = at.max(t.range.start.col);
    let hi = at.saturating_add(count).min(t.range.end.col + 1);
    if hi > lo {
        let a = (lo - t.range.start.col) as usize;
        let b = (hi - t.range.start.col) as usize;
        if b <= t.columns.len() {
            t.columns.drain(a..b);
        }
    }
}

/// Like Excel, Insert/Delete Cells never shifts part of a table: cells shifted up or down must
/// hold whole table columns, cells shifted left or right whole table rows, and deleting cells
/// never takes a table's header row without the whole table.
pub(crate) fn check_table_shift(sh: &Sheet, e: &Edit) -> Result<()> {
    let (axis, r, delete) = match *e {
        Edit::InsertCells { axis, range } => (axis, range, false),
        Edit::DeleteCells { axis, range } => (axis, range, true),
        _ => return Ok(()),
    };
    for t in &sh.tables {
        let tr = t.range;
        let ok = match axis {
            Axis::Rows => {
                let moves = tr.end.row >= r.start.row && tr.start.col <= r.end.col && tr.end.col >= r.start.col;
                let header_alone = delete && t.header_row && r.start.row <= tr.start.row && r.end.row >= tr.start.row && r.end.row < tr.end.row;
                !moves || (r.start.col <= tr.start.col && r.end.col >= tr.end.col && !header_alone)
            }
            Axis::Cols => {
                let moves = tr.end.col >= r.start.col && tr.start.row <= r.end.row && tr.end.row >= r.start.row;
                !moves || (r.start.row <= tr.start.row && r.end.row >= tr.end.row)
            }
        };
        if !ok {
            return Err(EngineError::Other("This operation isn't allowed: it would shift cells in a table on your worksheet.".into()));
        }
    }
    Ok(())
}
