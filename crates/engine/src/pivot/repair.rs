//! Checks that require the complete workbook after rendering and recalculation.

use super::{
    CalcSet, CellRef, HashMap, HashSet, PivotTable, RangeRef, Sheet, Value, Workbook, compute_at, replacement_is_stable, report_binding_conflict,
    resolve_source, source_fields, source_header_col, source_headers,
};
use gridcraft_model::PivotValueOrigin;
use gridcraft_xlsx::PivotConflict;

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
fn header_conflict(before: &Workbook, after: &Workbook, pt: &PivotTable, old: (usize, RangeRef), new: (usize, RangeRef)) -> Option<String> {
    let a = source_headers(before, old.0, old.1).ok()?;
    let b = source_headers(after, new.0, new.1).ok()?;
    if a == b && old.1.start.col == new.1.start.col {
        return None;
    }
    // XLSX can generate a cache name for a blank header. Native refresh
    // needs every header, including the ones the report does not select.
    if super::complete_headers(&a) && !super::complete_headers(&b) {
        return Some("a blank source header would prevent refresh. Keep a label on every column".into());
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
    let lost = previous.formula_bindings().find_map(|(name, i, token)| {
        (!kept.contains(&(name, column(old.1, i), token))).then(|| format!("calculated field `{name}` would lose its reference to `{token}`"))
    });
    // The written tokens above miss a literal such as TRUE that a new header captures.
    lost.or_else(|| {
        previous
            .changed_binding(&next, |i, j| column(old.1, Some(i)) == column(new.1, Some(j)))
            .map(|(name, token)| format!("calculated field `{name}` would change the meaning of `{token}`"))
    })
}

/// Failures in one unchanged report definition, keyed independently of the order
/// in which the writer encounters them and the wording of its diagnostics.
#[derive(Default)]
struct PriorConflicts {
    issues: HashSet<PivotConflict>,
    /// Sparse blocks of 64 rows per filter. A record dropped by the cache
    /// is a different failure from an extra record in the file.
    membership: HashMap<(usize, u32, bool), u64>,
    /// Filters sharing a cache column belong to one group. If one moves out,
    /// the remaining filters still share their original conflict.
    filter_groups: HashMap<usize, usize>,
}

impl PriorConflicts {
    fn record(&mut self, issue: PivotConflict) {
        match issue {
            PivotConflict::FilterMembership { filter, row, in_report } => {
                *self.membership.entry((filter, row / 64, in_report)).or_default() |= 1 << (row % 64);
            }
            PivotConflict::DuplicateFilter(first, next) => {
                let group = *self.filter_groups.entry(first).or_insert(first);
                self.filter_groups.insert(next, group);
            }
            other => {
                self.issues.insert(other);
            }
        }
    }

    fn contains(&self, issue: PivotConflict) -> bool {
        match issue {
            PivotConflict::FilterMembership { filter, row, in_report } => {
                self.membership.get(&(filter, row / 64, in_report)).is_some_and(|bits| bits & (1 << (row % 64)) != 0)
            }
            PivotConflict::DuplicateFilter(a, b) => self.filter_groups.get(&a).is_some_and(|group| self.filter_groups.get(&b) == Some(group)),
            // An oversized cache may stay or shrink, but never grow.
            PivotConflict::TooManyFields(count) => {
                self.issues.iter().any(|issue| matches!(issue, PivotConflict::TooManyFields(previous) if *previous >= count))
            }
            other => self.issues.contains(&other),
        }
    }
}

/// A valid candidate needs just one check. For invalid candidates, release
/// the rebuilt cache before scanning the original report for existing issues.
fn new_export_conflict(before: &Workbook, after: &Workbook, si: usize, pt: &PivotTable) -> Option<String> {
    let check = |wb: &Workbook, known: &mut dyn FnMut(PivotConflict) -> bool| {
        report_binding_conflict(wb, si, pt, known).or_else(|| gridcraft_xlsx::validate_pivot_replacement(wb, pt, si, known).err())
    };
    let first = check(after, &mut |_| false)?;
    let mut previous = PriorConflicts::default();
    check(before, &mut |issue| {
        previous.record(issue);
        true
    });
    if previous.issues.is_empty() && previous.membership.is_empty() && previous.filter_groups.is_empty() {
        return Some(first);
    }
    check(after, &mut |issue| previous.contains(issue))
}

/// A missing column can silently disappear from the file. Check for this loss
/// even when an unrelated export failure persists in the same report.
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
            let issue = match new {
                Some(range) => {
                    if let Some(reason) = new_export_conflict(before, after, sheet_index, pt) {
                        return Err(format!("This change would prevent preserving PivotTable `{}` in XLSX: {reason}", pt.name));
                    }
                    old.and_then(|prior| header_conflict(before, after, pt, prior, range))
                }
                None => Some("the source range is unavailable or too large".into()),
            };
            if let Some(reason) = issue {
                return Err(format!("This change would prevent preserving PivotTable `{}`: {reason}", pt.name));
            }
        }
    }
    Ok(())
}
