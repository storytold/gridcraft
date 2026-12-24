//! Checks that require the complete workbook after rendering and recalculation.

use super::{
    CalcSet, CellRef, HashMap, HashSet, PivotTable, RangeRef, Sheet, Value, Workbook, compute_at, replacement_is_stable, report_binding_conflict,
    resolve_source, source_fields, source_header_col, source_headers,
};
use gridcraft_model::PivotValueOrigin;

/// Validate the candidate before the command publishes any changes to the session.
pub(crate) fn validate_repair(before: &Workbook, after: &Workbook, si: usize, pi: usize, now: f64) -> Result<(), String> {
    if !replacement_is_stable(before, after, si, pi) {
        return Err("The PivotTable source changed during repair. Use a stable source independent of the report.".into());
    }
    let sheet = after.sheet(si).ok_or("There's no such sheet.")?;
    let pt = sheet.pivots.get(pi).ok_or("There's no such PivotTable.")?;
    if pt.values.iter().any(|v| v.origin == PivotValueOrigin::Calculated) {
        check_calculations(after, si, sheet, pt, now)?;
    }
    check_other_reports(before, after, si, pi)
}

/// A calculated field can read the workbook through INDIRECT, including via
/// another field. Compare the next refresh with the stored result without
/// writing a second report or guessing dependencies from formula text.
fn check_calculations(wb: &Workbook, si: usize, sheet: &Sheet, pt: &PivotTable, now: f64) -> Result<(), String> {
    const CHANGED: &str = "A calculated PivotTable value would change on refresh. Use a stable calculation independent of the report.";
    let area = pt.last_range.ok_or(CHANGED)?;
    let next = compute_at(wb, pt, si, Some(now))?;
    if next.height().max(1) != area.height() || next.width.max(1) != area.width() {
        return Err(CHANGED.into());
    }
    let mut precision = gridcraft_calc::DisplayedPrecision::new();
    for (r, row) in next.grid.into_iter().enumerate() {
        for (c, cell) in row.into_iter().enumerate() {
            let at = CellRef::new(area.start.row + r as u32, area.start.col + c as u32);
            // The renderer writes stored cells. A spill can occupy a blank
            // separator without belonging to the report. An unchanged stored
            // number is not rounded again by the command's precision pass.
            let stored = sheet.cell(at).map_or(&Value::Empty, |cell| &cell.value);
            if stored == &cell.value {
                continue;
            }
            if !wb.calc.precision_as_displayed || stored != &precision.round_value(wb, si, at, cell.value) {
                return Err(CHANGED.into());
            }
        }
    }
    Ok(())
}

/// Compare sparse cells (including styles) and spilled results once per shared source.
fn source_changed(before: &Workbook, after: &Workbook, index: usize, range: RangeRef) -> bool {
    let (Some(a), Some(b)) = (before.sheets.get(index), after.sheets.get(index)) else { return true };
    if std::sync::Arc::ptr_eq(a, b) {
        return false;
    }
    let bounds = range.start..=range.end;
    a.cells.iter_range(range).ne(b.cells.iter_range(range))
        || a.spill.range(bounds.clone()).filter(|(at, _)| range.contains(**at)).ne(b.spill.range(bounds).filter(|(at, _)| range.contains(**at)))
}

/// The writer skips fields that no longer resolve. Keep a formerly bound field
/// on its original column, even when a formula header changed and export itself
/// would still succeed. Leave already missing fields alone.
fn lost_binding(before: &Workbook, after: &Workbook, pt: &PivotTable, old: (usize, RangeRef), new: (usize, RangeRef)) -> Option<String> {
    let a = source_headers(before, old.0, old.1).ok()?;
    let b = source_headers(after, new.0, new.1).ok()?;
    if a == b && old.1.start.col == new.1.start.col {
        return None;
    }
    for field in source_fields(pt) {
        if let Some(i) = source_header_col(&a, field)
            && source_header_col(&b, field).map(|j| new.1.start.col + j as u32) != Some(old.1.start.col + i as u32)
        {
            return Some(format!("field `{field}` would lose its source column. Keep the original header"));
        }
    }
    let previous = CalcSet::new(pt, &a);
    let next = CalcSet::new(pt, &b);
    let column = |range: RangeRef, offset: Option<usize>| offset.map(|i| range.start.col + i as u32);
    let kept: HashSet<_> = next.formula_bindings().map(|(name, i, token)| (name, column(new.1, i), token)).collect();
    previous.formula_bindings().find_map(|(name, i, token)| {
        (!kept.contains(&(name, column(old.1, i), token))).then(|| format!("calculated field `{name}` would lose its reference to `{token}`"))
    })
}

/// The writer can refuse the whole workbook for one report. Compare by report,
/// so a pre-existing error neither vetoes a valid repair nor masks a new error.
fn check_other_reports(before: &Workbook, after: &Workbook, si: usize, pi: usize) -> Result<(), String> {
    let mut changed = HashMap::new();
    for (sheet_index, sheet) in after.sheets.iter().enumerate() {
        for (index, pt) in sheet.pivots.iter().enumerate() {
            if (sheet_index, index) == (si, pi) {
                continue;
            }
            let source = |wb: &Workbook| resolve_source(wb, &pt.source, sheet_index).ok().filter(|(_, r)| r.count() <= super::MAX_SOURCE_CELLS);
            let old = source(before);
            let new = source(after);
            if old == new {
                let Some((s, r)) = new else { continue };
                if !*changed.entry((s, r)).or_insert_with(|| source_changed(before, after, s, r)) {
                    continue;
                }
            }
            let conflict = |wb: &Workbook| {
                report_binding_conflict(wb, sheet_index, pt).or_else(|| gridcraft_xlsx::validate_pivot_replacement(wb, pt, sheet_index).err())
            };
            let issue = match new {
                Some(range) => conflict(after).or_else(|| old.and_then(|prior| lost_binding(before, after, pt, prior, range))),
                None => Some("the source range is unavailable or too large".into()),
            };
            if let Some(reason) = issue
                && (old.is_none() || conflict(before).is_none())
            {
                return Err(format!("This change would prevent preserving PivotTable `{}` in XLSX: {reason}", pt.name));
            }
        }
    }
    Ok(())
}
