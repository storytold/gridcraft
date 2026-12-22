//! A PivotTable goes along with its report when the report's cells move (#5857).

use gridcraft_formula::adjust::Edit;

use super::create::next_pivot_name;
use super::{CellRef, Chart, PivotTable, RangeRef, Sheet, Workbook, pv};

/// The cells of a report; before its first refresh, the one it starts in.
fn report(pt: &PivotTable) -> RangeRef {
    pt.last_range.unwrap_or(RangeRef::cell(pt.anchor))
}

/// Puts a PivotTable where its report went, which starts in `at` now.
fn place(pt: &mut PivotTable, at: CellRef) {
    let from = report(pt).start;
    let shift = |c: CellRef| c.offset_clamped(i64::from(at.row) - i64::from(from.row), i64::from(at.col) - i64::from(from.col));
    pt.anchor = shift(pt.anchor);
    pt.last_range = pt.last_range.map(|r| RangeRef::new(shift(r.start), shift(r.end)));
}

/// Takes along the PivotTables of a sheet whose reports `e` moves on it.
pub(crate) fn shift_reports(sh: &mut Sheet, e: &Edit) {
    for pt in &mut sh.pivots {
        if let Some(to) = crate::cmd::sheet::map_range(report(pt), e) {
            place(pt, to.start);
        }
    }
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
        let start = report(&pt).start;
        place(&mut pt, CellRef::new(at.row + (start.row - block.start.row), at.col + (start.col - block.start.col)));
        if let Some(sh) = wb.sheet_mut(to) {
            sh.pivots.push(pt);
        }
    }
}
