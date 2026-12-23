//! A PivotTable goes along with its report when the report's cells move (#5857).

use gridcraft_formula::adjust::Edit;
use gridcraft_model::{PivotDataCell, PivotLookup};

use super::create::next_pivot_name;
use super::{CellRef, Chart, PivotTable, RangeRef, Result, Sheet, Workbook, other, pv};

/// The cells of a report; before its first refresh, the one it starts in.
fn report(pt: &PivotTable) -> RangeRef {
    pt.last_range.unwrap_or(RangeRef::cell(pt.anchor))
}

/// Takes along the PivotTables of a sheet whose reports `e` moves on it. One that loses its whole
/// report has no last area until the next refresh.
pub(crate) fn shift_reports(sh: &mut Sheet, e: &Edit) {
    let map = |r: RangeRef| crate::cmd::sheet::map_range(r, e);
    for pt in &mut sh.pivots {
        let from = report(pt);
        let to = map(from);
        pt.last_range = pt.last_range.and(to);
        let Some(to) = to else { continue };
        let (rows, cols) = (i64::from(to.start.row) - i64::from(from.start.row), i64::from(to.start.col) - i64::from(from.start.col));
        pt.anchor = pt.anchor.offset_clamped(rows, cols);
        if (from.width(), from.height()) != (to.width(), to.height()) {
            move_value_cells(pt, from, |c| map(RangeRef::cell(c)).map(|r| r.start));
        }
    }
}

/// GETPIVOTDATA's value cells are stored as offsets from the report's top-left cell, so lines or
/// cells inserted or deleted inside the report move them as well, from where they were in `old`.
/// The moved cells go into a new index (the shared one stays with the undo snapshots); a deleted
/// value cell drops out, so it is #REF! rather than read from whatever took its place.
pub(crate) fn move_value_cells(pt: &mut PivotTable, old: RangeRef, map: impl Fn(CellRef) -> Option<CellRef>) {
    let index = pt.data_index.clone();
    let (Some(new), Some(cells)) = (pt.last_range, index.cells()) else { return };
    let moved: Vec<PivotDataCell> = cells
        .iter()
        .filter_map(|c| {
            let to = map(CellRef::new(old.start.row.checked_add(c.row)?, old.start.col.checked_add(c.col)?))?;
            Some(PivotDataCell { row: to.row.checked_sub(new.start.row)?, col: to.col.checked_sub(new.start.col)?, ..c.clone() })
        })
        .collect();
    let lookup = PivotLookup::default();
    if !moved.is_empty() {
        lookup.set_cells(moved);
    }
    pt.data_index = lookup;
}

/// The source of a report of the sheet `on`: its sheet, its cells, and how both are written without
/// a name of that sheet. Whole columns stay whole. They take in rows added later, and a report that is
/// moved below the data.
fn source_of(wb: &Workbook, pt: &PivotTable, on: usize) -> Option<(usize, RangeRef, String)> {
    let mut text = pt.source.clone();
    let (sheet, cells) = pv::resolve_source_with_names(wb, &pt.source, on, |n| text.clone_from(&n.formula)).ok()?;
    let text = text.trim().trim_start_matches('=').trim();
    let range = RangeRef::parse(crate::cmd::split_sheet(text).1);
    let written = match range {
        Some(r) => pv::range_text(&wb.sheet(sheet)?.name, r),
        None => text.to_string(),
    };
    Some((sheet, range.unwrap_or(cells), written))
}

/// Refuses a cut of `block` on the sheet `from` that would put a report, with the block's first cell
/// at `at` on the sheet `to`, where a refresh can't write it: it would be left there as it is.
pub(crate) fn check_moved_reports(wb: &Workbook, (from, to): (usize, usize), block: RangeRef, at: CellRef) -> Result<()> {
    let (Some(old), Some(new)) = (wb.sheet(from), wb.sheet(to)) else { return Ok(()) };
    // What is in the block goes along.
    let stays = |r: &RangeRef| from != to || !block.contains_range(r);
    for pt in old.pivots.iter().filter(|pt| block.contains_range(&report(pt))) {
        let old_area = report(pt);
        let first = CellRef::new(at.row + (old_area.start.row - block.start.row), at.col + (old_area.start.col - block.start.col));
        let area = RangeRef::new(first, first.offset_clamped(i64::from(old_area.height()) - 1, i64::from(old_area.width()) - 1));
        let taken = |r: &RangeRef| stays(r) && r.intersects(&area);
        if new.pivots.iter().any(|p| p.last_range.is_some_and(|r| taken(&r))) {
            return Err(other("A PivotTable report cannot overlap another PivotTable report."));
        }
        if from != to && new.is_protected() {
            return Err(other("The cell or chart you're trying to change is on a protected sheet."));
        }
        if source_of(wb, pt, from).is_some_and(|(sheet, source, _)| sheet == to && taken(&source)) {
            return Err(other("The PivotTable report can't overlap its source data. Choose a different location."));
        }
        // A cut takes a table's cells along, but the table itself stays where it is.
        if new.tables.iter().any(|t| t.range.intersects(&area)) {
            return Err(other("A PivotTable report cannot overlap a table."));
        }
    }
    Ok(())
}

/// Takes along the PivotTables whose whole reports are in `block` of the sheet `from`, now on the
/// sheet `to` with its first cell at `at`. They keep their source and their PivotCharts, and get
/// another name when a PivotTable there has theirs.
pub(crate) fn move_reports_to_sheet(wb: &mut Workbook, (from, to): (usize, usize), block: RangeRef, at: CellRef) {
    let moves = |pt: &PivotTable| block.contains_range(&report(pt));
    let Some(old_sheet) = wb.sheet(from).filter(|sh| sh.pivots.iter().any(moves)).map(|sh| sh.name.clone()) else { return };
    let Some(new_sheet) = wb.sheet(to).map(|sh| sh.name.clone()) else { return };
    let moved: Vec<PivotTable> = wb.sheet_mut(from).map(|sh| sh.pivots.extract_if(.., |pt| moves(pt)).collect()).unwrap_or_default();
    for mut pt in moved {
        // A source without a sheet, or a name that isn't the same one there, is written out.
        let source = source_of(wb, &pt, from);
        if source != source_of(wb, &pt, to)
            && let Some((.., written)) = source
        {
            pt.source = written;
        }
        let old_name = pt.name.clone();
        if wb.sheet(to).is_some_and(|sh| sh.pivots.iter().any(|p| p.name.eq_ignore_ascii_case(&old_name))) {
            pt.name = next_pivot_name(wb);
        }
        let linked = |c: &Chart| c.pivot.as_deref().is_some_and(|l| pv::links_to(l, &old_sheet, &old_name));
        for i in 0..wb.sheets.len() {
            if wb.sheet(i).is_some_and(|sh| sh.charts.iter().any(linked))
                && let Some(sh) = wb.sheet_mut(i)
            {
                for c in sh.charts.iter_mut().filter(|c| linked(c)) {
                    c.pivot = Some(pv::chart_link(&new_sheet, &pt.name));
                }
            }
        }
        let moved = |c: CellRef| CellRef::new(at.row + (c.row - block.start.row), at.col + (c.col - block.start.col));
        pt.anchor = moved(pt.anchor);
        pt.last_range = pt.last_range.map(|r| RangeRef::new(moved(r.start), moved(r.end)));
        if let Some(sh) = wb.sheet_mut(to) {
            sh.pivots.push(pt);
        }
    }
}
