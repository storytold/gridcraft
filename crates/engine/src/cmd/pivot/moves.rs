//! A PivotTable goes along with its report when the report's cells move (#5857).

use gridcraft_formula::adjust::Edit;
use gridcraft_model::{PivotDataCell, PivotLookup};

use super::create::next_pivot_name;
use super::{CellRef, Chart, PivotTable, RangeRef, Sheet, Workbook, pv};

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

/// Takes along the PivotTables whose whole reports are in `block` of the sheet `from`, now on the
/// sheet `to` with its first cell at `at`. They keep their source and their PivotCharts, and get
/// another name when a PivotTable there has theirs.
pub(crate) fn move_reports_to_sheet(wb: &mut Workbook, (from, to): (usize, usize), block: RangeRef, at: CellRef) {
    let moves = |pt: &PivotTable| block.contains_range(&report(pt));
    let Some(old_sheet) = wb.sheet(from).filter(|sh| sh.pivots.iter().any(moves)).map(|sh| sh.name.clone()) else { return };
    let Some(new_sheet) = wb.sheet(to).map(|sh| sh.name.clone()) else { return };
    let moved: Vec<PivotTable> = wb.sheet_mut(from).map(|sh| sh.pivots.extract_if(.., |pt| moves(pt)).collect()).unwrap_or_default();
    for mut pt in moved {
        // A source without a sheet, or a name that only the old sheet has, is written out.
        if let Ok((sheet, range)) = pv::resolve_source(wb, &pt.source, from)
            && pv::resolve_source(wb, &pt.source, to) != Ok((sheet, range))
            && let Some(sh) = wb.sheet(sheet)
        {
            pt.source = pv::range_text(&sh.name, range);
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
