use std::collections::HashMap;

use gridcraft_core::{CellError, CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value};
use gridcraft_formula::adjust::{Axis, Edit};
use gridcraft_formula::{Anchor, BinOp, Expr, RefKind, Reference, SheetSel, UnOp};
use gridcraft_model::{AnchorMode, Chart, Workbook};

use super::Result;

/// Most charts one paste may add (copying a row with a chart tiled over a huge selection).
const MAX_PASTE_CHARTS: usize = 1_000;
/// Aggregate byte budget for cross-workbook snapshotted literal formulas across one paste.
const MAX_PASTE_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;

const WARN_PROTECTED_PASTE: &str = "Some charts could not be pasted because the destination sheet is protected and does not allow editing objects.";
const WARN_PROTECTED_MOVE: &str = "Some charts could not be moved because sheet protection does not allow editing objects.";
const WARN_OFF_SHEET_PASTE: &str = "Some charts were skipped because their pasted position would fall outside the sheet.";
const WARN_OFF_SHEET_MOVE: &str = "Some charts could not be moved because their destination position would fall outside the sheet.";
const WARN_TOO_MANY_CHARTS: &str = "Only the first 1,000 chart copies were pasted; remaining chart copies were skipped.";
const WARN_NO_OBJECT_IDS: &str = "Some charts could not be pasted because no free object ids remain.";
const WARN_SNAPSHOT_TOO_LONG: &str =
    "Some charts were skipped because their external data series exceed the 8,192-character formula limit for cross-workbook snapshots.";
const WARN_MULTILEVEL_CATEGORIES: &str =
    "Some charts were skipped because multi-level category ranges cannot be snapshotted across workbooks without losing outer category levels.";
const WARN_SNAPSHOT_BUDGET: &str = "Some charts were skipped because cross-workbook chart snapshots exceeded the paste size limit.";
const WARN_FORMULA_TOO_LONG_PASTE: &str = "Some charts were skipped because their rewritten formulas exceed the 8,192-character formula limit.";
const WARN_FORMULA_TOO_LONG_MOVE: &str = "Some charts could not be moved because their rewritten formulas exceed the 8,192-character formula limit.";

pub(super) struct ChartPaste<'a> {
    pub(super) src_wb: &'a Workbook,
    pub(super) raw_src_wb: &'a Workbook,
    pub(super) clip_sheet: usize,
    pub(super) src_sheet: &'a gridcraft_model::Sheet,
    pub(super) src_sheet_name: &'a str,
    pub(super) src_index: usize,
    pub(super) live_src: Option<usize>,
    pub(super) same_doc: bool,
    pub(super) cut_move: bool,
    pub(super) src: RangeRef,
    pub(super) charts_packed: bool,
    pub(super) packed_area_shifts: &'a [(RangeRef, i64, i64)],
    pub(super) chart_pack_shifts: &'a [(u32, i64, i64)],
    pub(super) dest_sheet: usize,
    pub(super) dest_name: &'a str,
    pub(super) at: CellRef,
    pub(super) tiles: (u32, u32),
    pub(super) skip_rows: &'a std::collections::BTreeSet<u32>,
}

struct PlannedChart<'a> {
    src_idx: usize,
    src_chart: &'a Chart,
    dr: i64,
    dc: i64,
    total_dr: i64,
    total_dc: i64,
    new_cell: CellRef,
}

#[derive(Clone, Copy)]
enum SnapshotError {
    TooLong,
    MultiLevelCategories,
}

#[derive(Clone)]
struct ValuesSnapshot {
    literal: String,
    number_format: Option<String>,
}

/// Compact per-source-chart cache holding only serialized `<= MAX_FORMULA_LEN` literal strings
/// (or compact failure markers). Never retains resolved `ChartData` vectors across charts.
#[derive(Default)]
struct SourceSnapshotCache {
    values: HashMap<usize, std::result::Result<ValuesSnapshot, SnapshotError>>,
    categories: HashMap<usize, std::result::Result<String, SnapshotError>>,
    sizes: HashMap<usize, std::result::Result<String, SnapshotError>>,
    names: HashMap<usize, String>,
}

#[derive(Default)]
struct NeededSnapshots {
    values: Vec<usize>,
    categories: Vec<usize>,
    sizes: Vec<usize>,
    names: Vec<usize>,
}

impl NeededSnapshots {
    fn is_empty(&self) -> bool {
        self.values.is_empty() && self.categories.is_empty() && self.sizes.is_empty() && self.names.is_empty()
    }
}

fn push_warning(warnings: &mut Vec<String>, msg: &str) {
    if !warnings.iter().any(|w| w == msg) {
        warnings.push(msg.to_owned());
    }
}

fn objects_locked(wb: &Workbook, sheet: usize) -> bool {
    wb.sheet(sheet).and_then(|sh| sh.protection.as_ref()).is_some_and(|pr| !pr.edit_objects)
}

fn formula_fits(text: &str) -> bool {
    let body = text.trim().trim_start_matches('=');
    body.chars().count() <= gridcraft_formula::MAX_FORMULA_LEN && gridcraft_formula::parse(body).is_ok()
}

/// Duplicates (for Copy) or moves (for Cut) charts whose anchor lies in `src` and follows its
/// cells (`AnchorMode::MoveAndSize` or `MoveOnly`, skipping `Absolute`). Returns any user-facing
/// notices for charts skipped or capped while completing the cell paste.
pub(super) fn paste_charts(cx: &mut crate::cmd::Ctx<'_>, p: ChartPaste<'_>) -> Result<Vec<String>> {
    let movable = |ch: &Chart| ch.anchor.mode != AnchorMode::Absolute && p.src.contains(ch.anchor.cell);
    if p.cut_move {
        return cut_move_charts(cx, &p, movable);
    }

    let source_charts: Vec<&Chart> = if p.charts_packed {
        p.src_sheet.charts.iter().filter(|ch| ch.anchor.mode != AnchorMode::Absolute).collect()
    } else {
        p.src_sheet.charts.iter().filter(|ch| movable(ch)).collect()
    };
    if source_charts.is_empty() {
        return Ok(Vec::new());
    }
    let mut warnings = Vec::new();
    let planned = plan_copied_charts(cx, &p, &source_charts, &mut warnings);
    if planned.is_empty() {
        return Ok(warnings);
    }
    if objects_locked(&cx.wb, p.dest_sheet) {
        push_warning(&mut warnings, WARN_PROTECTED_PASTE);
        return Ok(warnings);
    }
    let mut ready = build_copied_charts(cx, &p, source_charts.len(), planned, &mut warnings);
    if ready.is_empty() {
        return Ok(warnings);
    }
    let ids = cx.wb.free_object_ids(ready.len());
    if ids.len() < ready.len() {
        push_warning(&mut warnings, WARN_NO_OBJECT_IDS);
        ready.truncate(ids.len());
    }
    for (ch, id) in ready.iter_mut().zip(ids) {
        ch.id = id;
    }
    cx.sheet_mut(p.dest_sheet)?.charts.extend(ready);
    Ok(warnings)
}

fn plan_copied_charts<'a>(
    cx: &crate::cmd::Ctx<'_>,
    p: &ChartPaste<'a>,
    source_charts: &[&'a Chart],
    warnings: &mut Vec<String>,
) -> Vec<PlannedChart<'a>> {
    let (tiles_r, tiles_c) = p.tiles;
    let (h, w) = (p.src.height(), p.src.width());
    let mut planned = Vec::new();
    'tiles: for tr in 0..tiles_r {
        for tc in 0..tiles_c {
            let dr = i64::from(tr * h) + (p.at.row as i64 - p.src.start.row as i64);
            let dc = i64::from(tc * w) + (p.at.col as i64 - p.src.start.col as i64);
            for (src_idx, &ch) in source_charts.iter().enumerate() {
                let Some(new_cell) = ch.anchor.cell.offset(dr, dc) else {
                    push_warning(warnings, WARN_OFF_SHEET_PASTE);
                    continue;
                };
                if p.skip_rows.contains(&new_cell.row) {
                    continue;
                }
                let (pack_dr, pack_dc) = p.chart_pack_shifts.iter().find(|(id, _, _)| *id == ch.id).map_or((0, 0), |&(_, r, c)| (r, c));
                let total_dr = pack_dr + dr;
                let total_dc = pack_dc + dc;
                if p.same_doc
                    && p.live_src == Some(p.dest_sheet)
                    && total_dr == 0
                    && total_dc == 0
                    && cx
                        .wb
                        .sheet(p.dest_sheet)
                        .is_some_and(|sh| sh.charts.iter().any(|existing| existing.id == ch.id && existing.anchor.cell == new_cell))
                {
                    continue;
                }
                if planned.len() >= MAX_PASTE_CHARTS {
                    push_warning(warnings, WARN_TOO_MANY_CHARTS);
                    break 'tiles;
                }
                planned.push(PlannedChart { src_idx, src_chart: ch, dr, dc, total_dr, total_dc, new_cell });
            }
        }
    }
    planned
}

fn build_copied_charts(
    cx: &crate::cmd::Ctx<'_>,
    p: &ChartPaste<'_>,
    source_count: usize,
    planned: Vec<PlannedChart<'_>>,
    warnings: &mut Vec<String>,
) -> Vec<Chart> {
    let mut ready = Vec::with_capacity(planned.len());
    let mut caches: Vec<Option<SourceSnapshotCache>> = (0..source_count).map(|_| None).collect();
    let mut snapshot_bytes = 0usize;
    for item in planned {
        let mut ch = item.src_chart.clone();
        ch.anchor.cell = item.new_cell;
        if p.same_doc {
            if !remap_chart_sheets(&mut ch, p.src_wb, p.clip_sheet, &cx.wb) {
                push_warning(warnings, WARN_FORMULA_TOO_LONG_PASTE);
                continue;
            }
            // A same-workbook PivotChart stays bound to its PivotTable, so its series must not
            // shift off the PivotTable's cells.
            if ch.pivot.is_none() && !shift_chart_references(&mut ch, item.total_dr, item.total_dc) {
                push_warning(warnings, WARN_FORMULA_TOO_LONG_PASTE);
                continue;
            }
            ready.push(ch);
        } else {
            // A PivotChart's PivotTable belongs to its source workbook; copying across workbooks
            // detaches the link so the destination workbook cannot hijack or break the copied chart.
            ch.pivot = None;
            let rebase_areas = cross_wb_rebase_areas(p, item.dr, item.dc);
            let cache = caches[item.src_idx].get_or_insert_with(SourceSnapshotCache::default);
            match rebase_cross_workbook_chart(&mut ch, item.src_chart, p, &rebase_areas, cache) {
                Ok(added_bytes) => {
                    if added_bytes > 0 && snapshot_bytes.saturating_add(added_bytes) > MAX_PASTE_SNAPSHOT_BYTES {
                        push_warning(warnings, WARN_SNAPSHOT_BUDGET);
                        continue;
                    }
                    snapshot_bytes = snapshot_bytes.saturating_add(added_bytes);
                    ready.push(ch);
                }
                Err(SnapshotError::TooLong) => push_warning(warnings, WARN_SNAPSHOT_TOO_LONG),
                Err(SnapshotError::MultiLevelCategories) => push_warning(warnings, WARN_MULTILEVEL_CATEGORIES),
            }
        }
    }
    ready
}

fn cut_move_charts(cx: &mut crate::cmd::Ctx<'_>, p: &ChartPaste<'_>, movable: impl Fn(&Chart) -> bool) -> Result<Vec<String>> {
    let dr = p.at.row as i64 - p.src.start.row as i64;
    let dc = p.at.col as i64 - p.src.start.col as i64;
    if p.dest_sheet == p.src_index && dr == 0 && dc == 0 {
        return Ok(Vec::new());
    }
    let any = cx.wb.sheet(p.src_index).is_some_and(|sh| sh.charts.iter().any(&movable));
    if !any {
        return Ok(Vec::new());
    }
    let mut warnings = Vec::new();
    if objects_locked(&cx.wb, p.src_index) || objects_locked(&cx.wb, p.dest_sheet) {
        push_warning(&mut warnings, WARN_PROTECTED_MOVE);
        return Ok(warnings);
    }
    let mut kept = Vec::new();
    let mut moved = Vec::new();
    for ch in std::mem::take(&mut cx.sheet_mut(p.src_index)?.charts) {
        if movable(&ch) {
            let Some(cell) = ch.anchor.cell.offset(dr, dc) else {
                push_warning(&mut warnings, WARN_OFF_SHEET_MOVE);
                kept.push(ch);
                continue;
            };
            let mut moved_chart = ch.clone();
            moved_chart.anchor.cell = cell;
            if p.dest_sheet != p.src_index && !qualify_chart_references(&mut moved_chart, &cx.wb, p.src_index, p.dest_sheet, p.src_sheet_name) {
                push_warning(&mut warnings, WARN_FORMULA_TOO_LONG_MOVE);
                kept.push(ch);
                continue;
            }
            moved.push(moved_chart);
        } else {
            kept.push(ch);
        }
    }
    cx.sheet_mut(p.src_index)?.charts = kept;
    cx.sheet_mut(p.dest_sheet)?.charts.extend(moved);
    Ok(warnings)
}

/// Adjusts `$`-locked chart references in a copied clipboard snapshot after `home.insertCopiedCells`
/// inserts rows, columns, or cells before calling `edit.pasteSpecial`, leaving relative coordinates
/// untouched so `pasteSpecial` shifts them cleanly relative to the pasted destination.
pub(crate) fn adjust_clipboard_charts_for_insert(clip: &mut crate::Clipboard, live_wb: &Workbook, target_sheet: usize, edit: &Edit) {
    if clip.wb.sheet(clip.sheet).is_none_or(|sh| sh.charts.is_empty()) {
        return;
    }
    let Some(target_name) =
        live_wb.sheet(target_sheet).and_then(|live| clip.wb.sheets.iter().find(|sh| sh.uid.get() == live.uid.get())).map(|sh| sh.name.clone())
    else {
        return;
    };
    let host_name = clip.wb.sheet(clip.sheet).map(|sh| sh.name.clone()).unwrap_or_default();
    let wb = std::sync::Arc::make_mut(&mut clip.wb);
    let Some(sh) = wb.sheet_mut(clip.sheet) else { return };
    for ch in &mut sh.charts {
        adjust_locked_chart_references(ch, &host_name, &target_name, edit);
    }
}

fn adjust_locked_chart_references(ch: &mut Chart, host: &str, target: &str, edit: &Edit) {
    let mut adjusted_any = false;
    let mut has_relative_any = false;
    let mut run = |text: &mut String| {
        let (adj, rel) = adjust_locked_ref_text(text, host, target, edit);
        adjusted_any |= adj;
        has_relative_any |= rel;
    };
    for se in &mut ch.series {
        run(&mut se.values);
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            run(t);
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t)) {
            run(t);
        }
    }
    if adjusted_any
        && !has_relative_any
        && let Some(src) = ch.source.as_mut()
    {
        let trimmed = src.trim();
        let has_eq = trimmed.starts_with('=');
        if let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) {
            let moved = gridcraft_formula::adjust::adjust(expr.clone(), host, target, edit);
            if moved != expr {
                let printed = gridcraft_formula::print(&moved);
                let candidate = if has_eq { format!("={printed}") } else { printed };
                if formula_fits(&candidate) {
                    *src = candidate;
                } else {
                    ch.source = None;
                }
            }
        }
    }
}

fn adjust_locked_ref_text(text: &mut String, host: &str, target: &str, edit: &Edit) -> (bool, bool) {
    let trimmed = text.trim();
    let has_eq = trimmed.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
        return (false, false);
    };
    let (next, adjusted, has_relative) = adjust_locked_expr_for_insert(expr.clone(), host, target, edit);
    if adjusted && next != expr {
        let printed = gridcraft_formula::print(&next);
        let candidate = if has_eq { format!("={printed}") } else { printed };
        if formula_fits(&candidate) {
            *text = candidate;
        }
    }
    (adjusted, has_relative)
}

fn adjust_locked_expr_for_insert(expr: Expr, host: &str, target: &str, edit: &Edit) -> (Expr, bool, bool) {
    let axis = match edit {
        Edit::Insert { axis, .. } | Edit::InsertCells { axis, .. } => *axis,
        _ => return (expr, false, false),
    };
    let on_target = |sheet: &SheetSel| match sheet {
        SheetSel::Current => host.eq_ignore_ascii_case(target),
        SheetSel::Named(n) => n.eq_ignore_ascii_case(target),
        SheetSel::Span(..) => false,
    };
    let mut adjusted_any = false;
    let mut has_relative_on_axis = false;
    let out = expr.map(&mut |x| match x {
        Expr::Ref(r) if on_target(&r.sheet) => {
            let locked_pair = match (&r.kind, axis) {
                (RefKind::Cell(a), Axis::Rows) => (a.row_abs, a.row_abs),
                (RefKind::Cell(a), Axis::Cols) => (a.col_abs, a.col_abs),
                (RefKind::Range(a, b), Axis::Rows) => (a.row_abs, b.row_abs),
                (RefKind::Range(a, b), Axis::Cols) => (a.col_abs, b.col_abs),
                (RefKind::Rows(_, a0, _, a1), Axis::Rows) => (*a0, *a1),
                (RefKind::Cols(_, a0, _, a1), Axis::Cols) => (*a0, *a1),
                _ => return Expr::Ref(r),
            };
            if !locked_pair.0 || !locked_pair.1 {
                has_relative_on_axis = true;
            }
            if !locked_pair.0 && !locked_pair.1 {
                return Expr::Ref(r);
            }
            let moved = gridcraft_formula::adjust::adjust(Expr::Ref(r.clone()), host, target, edit);
            if locked_pair.0 && locked_pair.1 {
                if moved != Expr::Ref(r) {
                    adjusted_any = true;
                }
                return moved;
            }
            let Expr::Ref(mr) = moved else {
                adjusted_any = true;
                return moved;
            };
            let merged = match (&r.kind, &mr.kind, axis) {
                (RefKind::Range(a, b), RefKind::Range(ma, mb), Axis::Rows) => {
                    RefKind::Range(if a.row_abs { *ma } else { *a }, if b.row_abs { *mb } else { *b })
                }
                (RefKind::Range(a, b), RefKind::Range(ma, mb), Axis::Cols) => {
                    RefKind::Range(if a.col_abs { *ma } else { *a }, if b.col_abs { *mb } else { *b })
                }
                (RefKind::Rows(r0, a0, r1, a1), RefKind::Rows(mr0, _, mr1, _), Axis::Rows) => {
                    RefKind::Rows(if *a0 { *mr0 } else { *r0 }, *a0, if *a1 { *mr1 } else { *r1 }, *a1)
                }
                (RefKind::Cols(c0, a0, c1, a1), RefKind::Cols(mc0, _, mc1, _), Axis::Cols) => {
                    RefKind::Cols(if *a0 { *mc0 } else { *c0 }, *a0, if *a1 { *mc1 } else { *c1 }, *a1)
                }
                _ => mr.kind,
            };
            let next = Expr::Ref(Reference { sheet: r.sheet.clone(), kind: merged });
            if next != Expr::Ref(r) {
                adjusted_any = true;
            }
            next
        }
        other => other,
    });
    (out, adjusted_any, has_relative_on_axis)
}

enum SheetFate {
    Same,
    Renamed(String),
    Deleted,
}

/// Resolves what happened to a sheet named `name` in the clipboard snapshot `src_wb` inside
/// `live_wb`, matching strictly by `SheetUid::get()` so renames, swaps, and delete-then-recreate
/// with the same name never misbind.
fn sheet_fate(src_wb: &Workbook, live_wb: &Workbook, name: &str) -> SheetFate {
    let Some(src_sh) = src_wb.sheets.iter().find(|s| s.name.eq_ignore_ascii_case(name)) else {
        return SheetFate::Same;
    };
    match live_wb.sheets.iter().find(|l| l.uid.get() == src_sh.uid.get()) {
        Some(live_sh) if live_sh.name.eq_ignore_ascii_case(name) => SheetFate::Same,
        Some(live_sh) => SheetFate::Renamed(live_sh.name.clone()),
        None => SheetFate::Deleted,
    }
}

fn remap_span_sheet(src_wb: &Workbook, live_wb: &Workbook, a: &str, b: &str) -> Option<SheetSel> {
    let ia = src_wb.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(a));
    let ib = src_wb.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(b));
    let (Some(ia), Some(ib)) = (ia, ib) else {
        let map_one = |name: &str| match sheet_fate(src_wb, live_wb, name) {
            SheetFate::Same => Some(name.to_owned()),
            SheetFate::Renamed(live) => Some(live),
            SheetFate::Deleted => None,
        };
        return Some(SheetSel::Span(map_one(a)?, map_one(b)?));
    };
    let live_name = |idx: usize| -> Option<String> {
        let uid = src_wb.sheets.get(idx)?.uid.get();
        live_wb.sheets.iter().find(|l| l.uid.get() == uid).map(|l| l.name.clone())
    };
    let mut surviving = Vec::new();
    if ia <= ib {
        for idx in ia..=ib {
            if let Some(name) = live_name(idx) {
                surviving.push(name);
            }
        }
    } else {
        for idx in (ib..=ia).rev() {
            if let Some(name) = live_name(idx) {
                surviving.push(name);
            }
        }
    }
    let first = surviving.first()?.clone();
    let last = surviving.last()?.clone();
    if surviving.len() == 1 || first.eq_ignore_ascii_case(&last) { Some(SheetSel::Named(first)) } else { Some(SheetSel::Span(first, last)) }
}

fn remap_sheet_expr(expr: Expr, src_wb: &Workbook, live_wb: &Workbook) -> Expr {
    expr.map(&mut |x| match x {
        Expr::Ref(mut r) => match &r.sheet {
            SheetSel::Named(n) => match sheet_fate(src_wb, live_wb, n) {
                SheetFate::Same => Expr::Ref(r),
                SheetFate::Renamed(live) => {
                    r.sheet = SheetSel::Named(live);
                    Expr::Ref(r)
                }
                SheetFate::Deleted => Expr::Error(CellError::Ref),
            },
            SheetSel::Span(a, b) => match remap_span_sheet(src_wb, live_wb, a, b) {
                Some(sel) => {
                    r.sheet = sel;
                    Expr::Ref(r)
                }
                None => Expr::Error(CellError::Ref),
            },
            SheetSel::Current => Expr::Ref(r),
        },
        Expr::Name(n) => match n.rsplit_once('!') {
            Some((sheet, rest)) => match sheet_fate(src_wb, live_wb, sheet) {
                SheetFate::Same => Expr::Name(n),
                SheetFate::Renamed(live) => Expr::Name(format!("{live}!{rest}")),
                SheetFate::Deleted => Expr::Error(CellError::Ref),
            },
            None => Expr::Name(n),
        },
        other => other,
    })
}

/// Returns `false` if rewriting a series formula for a renamed sheet exceeded `MAX_FORMULA_LEN`.
fn remap_chart_sheets(ch: &mut Chart, src_wb: &Workbook, clip_sheet: usize, live_wb: &Workbook) -> bool {
    let any_changed = src_wb.sheets.iter().any(|s| match live_wb.sheets.iter().find(|l| l.uid.get() == s.uid.get()) {
        Some(l) => !l.name.eq_ignore_ascii_case(&s.name),
        None => true,
    });
    if !any_changed {
        return true;
    }
    let remap_text = |text: &mut String| -> bool {
        let trimmed = text.trim();
        let has_eq = trimmed.starts_with('=');
        let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
            return true;
        };
        let mapped = remap_sheet_expr(expr.clone(), src_wb, live_wb);
        if mapped != expr {
            let printed = gridcraft_formula::print(&mapped);
            let candidate = if has_eq { format!("={printed}") } else { printed };
            if !formula_fits(&candidate) {
                return false;
            }
            *text = candidate;
        }
        true
    };
    for se in &mut ch.series {
        if !remap_text(&mut se.values) {
            return false;
        }
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            if !remap_text(t) {
                return false;
            }
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t) || is_defined_name(src_wb, clip_sheet, t))
            && !remap_text(t)
        {
            return false;
        }
    }
    let was_dead = ch.source.as_deref().is_some_and(expr_has_ref_error);
    if let Some(src) = ch.source.as_mut()
        && !remap_text(src)
    {
        ch.source = None;
    }
    if !was_dead && ch.source.as_deref().is_some_and(expr_has_ref_error) {
        ch.source = None;
    }
    if let Some((sheet, pivot)) = ch.pivot.as_deref().and_then(crate::pivot::parse_chart_link) {
        match sheet_fate(src_wb, live_wb, &sheet) {
            SheetFate::Same => {}
            SheetFate::Renamed(live) => ch.pivot = Some(crate::pivot::chart_link(&live, &pivot)),
            SheetFate::Deleted => ch.pivot = None,
        }
    }
    true
}

/// Maps each actually-pasted source rectangle to its destination shift `(dr, dc)`.
fn cross_wb_rebase_areas(p: &ChartPaste<'_>, dr: i64, dc: i64) -> Vec<(RangeRef, i64, i64)> {
    if p.packed_area_shifts.is_empty() {
        return vec![(p.src, dr, dc)];
    }
    p.packed_area_shifts.iter().map(|&(rect, pack_dr, pack_dc)| (rect, pack_dr + dr, pack_dc + dc)).collect()
}

/// Rebases references inside `rebase_areas` onto `p.dest_name` and snapshots external references
/// using compact `cache` (resolving `ChartData` at most once per uncached field and dropping
/// `ChartData` immediately so memory never accumulates across source charts).
fn rebase_cross_workbook_chart(
    ch: &mut Chart,
    src_chart: &Chart,
    p: &ChartPaste<'_>,
    rebase_areas: &[(RangeRef, i64, i64)],
    cache: &mut SourceSnapshotCache,
) -> std::result::Result<usize, SnapshotError> {
    let src_wb = p.raw_src_wb;
    let clip_sheet = p.clip_sheet;
    let src_sheet_name = &p.src_sheet.name;
    let dest_name = p.dest_name;

    // Pass 1: rebase every formula that falls cleanly inside `rebase_areas`; record only external
    // fields that need snapshotting.
    let mut need_val = Vec::new();
    let mut need_cat = Vec::new();
    let mut need_size = Vec::new();
    let mut need_name = Vec::new();
    for (idx, se) in ch.series.iter_mut().enumerate() {
        if let Some(rebased) = rebase_cross_wb_ref(&se.values, src_sheet_name, dest_name, rebase_areas) {
            se.values = rebased;
        } else if !is_plain_literal_array(&se.values) {
            need_val.push(idx);
        }
        if let Some(cat) = se.categories.as_mut() {
            if let Some(rebased) = rebase_cross_wb_ref(cat, src_sheet_name, dest_name, rebase_areas) {
                *cat = rebased;
            } else if !is_plain_literal_array(cat) {
                need_cat.push(idx);
            }
        }
        if let Some(bs) = se.bubble_sizes.as_mut() {
            if let Some(rebased) = rebase_cross_wb_ref(bs, src_sheet_name, dest_name, rebase_areas) {
                *bs = rebased;
            } else if !is_plain_literal_array(bs) {
                need_size.push(idx);
            }
        }
        if let Some(name) = se.name.as_mut()
            && (is_series_name_ref(name) || is_defined_name(src_wb, clip_sheet, name))
        {
            if let Some(rebased) = rebase_cross_wb_ref(name, src_sheet_name, dest_name, rebase_areas) {
                *name = rebased;
            } else {
                need_name.push(idx);
            }
        }
    }

    // Pass 2: compute any uncached snapshots from a temporary `ChartData` that drops on return.
    let missing = NeededSnapshots {
        values: need_val.iter().copied().filter(|i| !cache.values.contains_key(i)).collect(),
        categories: need_cat.iter().copied().filter(|i| !cache.categories.contains_key(i)).collect(),
        sizes: need_size.iter().copied().filter(|i| !cache.sizes.contains_key(i)).collect(),
        names: need_name.iter().copied().filter(|i| !cache.names.contains_key(i)).collect(),
    };
    if !missing.is_empty() {
        populate_compact_snapshots(cache, src_wb, clip_sheet, src_chart, &missing);
    }

    // Pass 3: apply cached compact snapshots.
    let mut snapshot_bytes = 0usize;
    let any_snapshotted = !need_val.is_empty() || !need_cat.is_empty() || !need_size.is_empty() || !need_name.is_empty();
    for idx in need_val {
        let snap = cache.values.get(&idx).cloned().unwrap_or(Err(SnapshotError::TooLong))?;
        let se = &mut ch.series[idx];
        if se.number_format.is_none()
            && let Some(fmt) = snap.number_format
        {
            se.number_format = Some(fmt);
        }
        snapshot_bytes = snapshot_bytes.saturating_add(snap.literal.len());
        se.values = snap.literal;
    }
    for idx in need_cat {
        let literal = cache.categories.get(&idx).cloned().unwrap_or(Err(SnapshotError::TooLong))?;
        snapshot_bytes = snapshot_bytes.saturating_add(literal.len());
        ch.series[idx].categories = Some(literal);
        ch.series[idx].innermost_categories = false;
    }
    for idx in need_size {
        let literal = cache.sizes.get(&idx).cloned().unwrap_or(Err(SnapshotError::TooLong))?;
        snapshot_bytes = snapshot_bytes.saturating_add(literal.len());
        ch.series[idx].bubble_sizes = Some(literal);
    }
    for idx in need_name {
        let literal = cache.names.get(&idx).cloned().unwrap_or_else(|| "\"\"".into());
        snapshot_bytes = snapshot_bytes.saturating_add(literal.len());
        ch.series[idx].name = Some(literal);
    }
    if !any_snapshotted
        && let Some(src) = ch.source.as_deref()
        && let Some(rebased) = rebase_cross_wb_ref(src, src_sheet_name, dest_name, rebase_areas)
    {
        ch.source = Some(rebased);
    } else {
        ch.source = None;
    }
    Ok(snapshot_bytes)
}

/// Resolves `src_chart` into a temporary `ChartData`, extracts only the compact serialized
/// literals for `missing`, and drops `ChartData` immediately on return.
fn populate_compact_snapshots(cache: &mut SourceSnapshotCache, src_wb: &Workbook, clip_sheet: usize, src_chart: &Chart, missing: &NeededSnapshots) {
    let data = gridcraft_chart::resolve(src_wb, clip_sheet, src_chart);
    let first_cat_idx = src_chart.series.iter().position(|s| s.categories.is_some());

    for &idx in &missing.values {
        let res = match data.series.get(idx).filter(|s| !s.values.is_empty()) {
            Some(series) => format_num_array(&series.values).ok_or(SnapshotError::TooLong).map(|literal| {
                let number_format =
                    (!series.number_format.is_empty() && !series.number_format.eq_ignore_ascii_case("General")).then(|| series.number_format.clone());
                ValuesSnapshot { literal, number_format }
            }),
            None => src_chart
                .series
                .get(idx)
                .and_then(|s| eval_values_literal(src_wb, clip_sheet, &s.values))
                .ok_or(SnapshotError::TooLong)
                .map(|literal| ValuesSnapshot { literal, number_format: None }),
        };
        cache.values.insert(idx, res);
    }

    for &idx in &missing.sizes {
        let res = match data.series.get(idx).and_then(|s| s.sizes.as_deref()).filter(|s| !s.is_empty()) {
            Some(sizes) => format_num_array(sizes).ok_or(SnapshotError::TooLong),
            None => src_chart
                .series
                .get(idx)
                .and_then(|s| s.bubble_sizes.as_deref())
                .and_then(|f| eval_values_literal(src_wb, clip_sheet, f))
                .ok_or(SnapshotError::TooLong),
        };
        cache.sizes.insert(idx, res);
    }

    for &idx in &missing.categories {
        let res = compute_category_snapshot(src_wb, clip_sheet, src_chart, &data, first_cat_idx, idx);
        cache.categories.insert(idx, res);
    }

    for &idx in &missing.names {
        let label = data.series.get(idx).map(|s| s.name.as_str()).unwrap_or("");
        cache.names.insert(idx, format!("\"{}\"", label.replace('"', "\"\"")));
    }
}

fn compute_category_snapshot(
    src_wb: &Workbook,
    clip_sheet: usize,
    src_chart: &Chart,
    data: &gridcraft_chart::ChartData,
    first_cat_idx: Option<usize>,
    idx: usize,
) -> std::result::Result<String, SnapshotError> {
    if let Some(xs) = data.series.get(idx).and_then(|s| s.x.as_deref()).filter(|x| !x.is_empty()) {
        return format_num_array(xs).ok_or(SnapshotError::TooLong);
    }
    let has_outer_levels = if Some(idx) == first_cat_idx {
        !data.category_levels.is_empty()
    } else if let Some(series) = src_chart.series.get(idx) {
        let mut probe = src_chart.clone();
        probe.series = vec![series.clone()];
        !gridcraft_chart::resolve(src_wb, clip_sheet, &probe).category_levels.is_empty()
    } else {
        false
    };
    if has_outer_levels {
        return Err(SnapshotError::MultiLevelCategories);
    }
    let series = src_chart.series.get(idx);
    let formula = series.and_then(|s| s.categories.as_deref()).unwrap_or("");
    let values_formula = series.map(|s| s.values.as_str()).unwrap_or("");
    let innermost = series.is_some_and(|s| s.innermost_categories);
    eval_untruncated_categories_literal(src_wb, clip_sheet, formula, values_formula, innermost).ok_or(SnapshotError::TooLong)
}

fn eval_values_literal(src_wb: &Workbook, clip_sheet: usize, formula: &str) -> Option<String> {
    let trimmed = formula.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let eval = gridcraft_calc::evaluate(src_wb, clip_sheet, CellRef::default(), trimmed.trim_start_matches('='));
    match eval {
        Value::Array(arr) => build_literal_array(arr.iter().map(format_array_elem)),
        other => build_literal_array(std::iter::once(format_array_elem(&other))),
    }
}

fn split_union_parts(expr: &Expr, out: &mut Vec<Expr>) {
    match expr {
        Expr::Paren(inner) => split_union_parts(inner, out),
        Expr::Binary(BinOp::Union, a, b) => {
            split_union_parts(a, out);
            split_union_parts(b, out);
        }
        other => out.push(other.clone()),
    }
}

fn format_category_cell(wb: &Workbook, sh: Option<&gridcraft_model::Sheet>, cell: Option<CellRef>, v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Text(t) => t.to_string(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
        Value::Number(n) => {
            if let (Some(sh), Some(c)) = (sh, cell) {
                let code = wb.styles.get(sh.style_id(c)).num_fmt.as_str();
                if !code.is_empty() && !code.eq_ignore_ascii_case("general") {
                    return gridcraft_numfmt::format_value(v, &gridcraft_numfmt::NumberFormat::parse_cached(code), wb.date_system).text;
                }
            }
            if n.is_finite() { gridcraft_core::number_to_text(*n) } else { String::new() }
        }
        Value::Array(a) => a.get(0, 0).map(|x| format_category_cell(wb, None, None, x)).unwrap_or_default(),
    }
}

/// Evaluates single-level category labels directly from `src_wb` without `resolve.rs`'s 255-char
/// render clipping, preserving source cell number/date formatting (including through defined-name
/// range references) and narrowing `innermost_categories` blocks to their innermost column/row.
fn eval_untruncated_categories_literal(src_wb: &Workbook, clip_sheet: usize, formula: &str, values_formula: &str, innermost: bool) -> Option<String> {
    let trimmed = formula.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let body = trimmed.trim_start_matches('=');
    let max_items = gridcraft_formula::MAX_FORMULA_LEN / 2;
    let mut labels: Vec<String> = Vec::new();
    let mut approx_chars = 2usize;

    let parts = match gridcraft_formula::parse(body) {
        Ok(expr) => {
            let mut v = Vec::new();
            split_union_parts(&expr, &mut v);
            v
        }
        Err(_) => return eval_values_literal(src_wb, clip_sheet, formula),
    };
    let single_part = parts.len() == 1;
    let value_range = if innermost && single_part {
        let val_body = values_formula.trim().trim_start_matches('=');
        src_wb.reference_areas(clip_sheet, val_body).and_then(|areas| (areas.len() == 1).then(|| areas[0].1))
    } else {
        None
    };

    for part in parts {
        let part_text = gridcraft_formula::print(&part);
        if let Some(areas) = src_wb.reference_areas(clip_sheet, &part_text) {
            let narrow_innermost = innermost && single_part && areas.len() == 1;
            for (sh_idx, mut range) in areas {
                let Some(sh) = src_wb.sheet(sh_idx) else { continue };
                if range.is_full_rows() || range.is_full_cols() {
                    let end = match sh.used_range() {
                        Some(u) => CellRef::new(range.end.row.min(u.end.row.max(range.start.row)), range.end.col.min(u.end.col.max(range.start.col))),
                        None => range.start,
                    };
                    range = RangeRef::new(range.start, end);
                }
                if narrow_innermost && let Some(lv) = gridcraft_core::category_levels(&range, value_range.as_ref()) {
                    range = if lv.by_columns {
                        RangeRef::new(CellRef::new(range.start.row, range.end.col), range.end)
                    } else {
                        RangeRef::new(CellRef::new(range.end.row, range.start.col), range.end)
                    };
                }
                if labels.len().saturating_add(range.count() as usize) > max_items {
                    return None;
                }
                for row in range.start.row..=range.end.row {
                    for col in range.start.col..=range.end.col {
                        let c = CellRef::new(row, col);
                        let v = sh.value(c);
                        let text = format_category_cell(src_wb, Some(sh), Some(c), &v);
                        approx_chars = approx_chars.saturating_add(text.chars().count() + 3);
                        if approx_chars > gridcraft_formula::MAX_FORMULA_LEN {
                            return None;
                        }
                        labels.push(text);
                    }
                }
            }
        } else {
            let eval = gridcraft_calc::evaluate(src_wb, clip_sheet, CellRef::default(), &part_text);
            match eval {
                Value::Array(arr) => {
                    if labels.len().saturating_add(arr.data.len()) > max_items {
                        return None;
                    }
                    for v in arr.iter() {
                        let text = format_category_cell(src_wb, None, None, v);
                        approx_chars = approx_chars.saturating_add(text.chars().count() + 3);
                        if approx_chars > gridcraft_formula::MAX_FORMULA_LEN {
                            return None;
                        }
                        labels.push(text);
                    }
                }
                other => {
                    let text = format_category_cell(src_wb, None, None, &other);
                    approx_chars = approx_chars.saturating_add(text.chars().count() + 3);
                    if approx_chars > gridcraft_formula::MAX_FORMULA_LEN {
                        return None;
                    }
                    labels.push(text);
                }
            }
        }
    }
    build_literal_array(labels.into_iter().map(|c| format!("\"{}\"", c.replace('"', "\"\""))))
}

fn is_defined_name(wb: &Workbook, sheet: usize, text: &str) -> bool {
    wb.name_reference(sheet, text.trim()).is_some_and(|(_, _, def)| def.is_some())
}

fn is_plain_literal_array(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || matches!(gridcraft_formula::parse(t.trim_start_matches('=')), Ok(Expr::Array(_)))
}

fn shift_anchor_force(a: &Anchor, dr: i64, dc: i64) -> Option<Anchor> {
    let row = u32::try_from(a.row as i64 + dr).ok().filter(|&r| r < MAX_ROWS)?;
    let col = u32::try_from(a.col as i64 + dc).ok().filter(|&c| c < MAX_COLS)?;
    Some(Anchor { row, col, ..*a })
}

fn shift_line_force(v: u32, d: i64, max: u32) -> Option<u32> {
    u32::try_from(v as i64 + d).ok().filter(|&n| n < max)
}

/// Whether an expression contains workbook- or sheet-context bindings (defined names, unknown /
/// named LAMBDA calls, structured table refs, spill ranges, invokes, or dynamic lookup functions)
/// that must not be rebased into a different workbook.
fn has_unrebasable_nodes(expr: &Expr) -> bool {
    let mut blocked = false;
    expr.walk(&mut |node| match node {
        Expr::Name(_) | Expr::Struct(_) | Expr::Invoke(..) | Expr::Unary(UnOp::Spill, _) | Expr::Binary(BinOp::Range | BinOp::Intersect, ..) => {
            blocked = true;
        }
        Expr::Call(name, _)
            if matches!(name.as_str(), "INDIRECT" | "OFFSET" | "GETPIVOTDATA" | "CELL" | "INFO" | "SHEET" | "SHEETS")
                || !gridcraft_calc::is_known_function(name) =>
        {
            blocked = true;
        }
        _ => {}
    });
    blocked
}

/// Rebases a formula whose references all lie inside `rebase_areas` on `src_sheet_name` onto
/// `dest_name`, shifting coordinates (including `$`-locked ones) while preserving `$` flags.
/// Returns `None` if the formula has external/context bindings or if the printed rebased formula
/// would exceed `MAX_FORMULA_LEN`.
fn rebase_cross_wb_ref(text: &str, src_sheet_name: &str, dest_name: &str, rebase_areas: &[(RangeRef, i64, i64)]) -> Option<String> {
    let trimmed = text.trim();
    let has_eq = trimmed.starts_with('=');
    let expr = gridcraft_formula::parse(trimmed.trim_start_matches('=')).ok()?;
    if has_unrebasable_nodes(&expr) {
        return None;
    }
    let refs = expr.references();
    if refs.is_empty() {
        return None;
    }
    let find_shift = |r: &Reference| -> Option<(i64, i64)> {
        let on_src = match &r.sheet {
            SheetSel::Current => true,
            SheetSel::Named(n) => n.eq_ignore_ascii_case(src_sheet_name),
            SheetSel::Span(..) => false,
        };
        if !on_src {
            return None;
        }
        let range = r.range();
        rebase_areas.iter().find(|(area, _, _)| area.contains_range(&range)).map(|&(_, dr, dc)| (dr, dc))
    };
    if !refs.iter().all(|r| find_shift(r).is_some()) {
        return None;
    }
    let mut failed = false;
    let rebased = expr.map(&mut |x| match x {
        Expr::Ref(r) => {
            let Some((dr, dc)) = find_shift(&r) else {
                failed = true;
                return Expr::Ref(r);
            };
            let kind = match &r.kind {
                RefKind::Cell(a) => shift_anchor_force(a, dr, dc).map(RefKind::Cell),
                RefKind::Range(a, b) => shift_anchor_force(a, dr, dc).zip(shift_anchor_force(b, dr, dc)).map(|(a, b)| RefKind::Range(a, b)),
                RefKind::Rows(r0, a0, r1, a1) => {
                    shift_line_force(*r0, dr, MAX_ROWS).zip(shift_line_force(*r1, dr, MAX_ROWS)).map(|(r0, r1)| RefKind::Rows(r0, *a0, r1, *a1))
                }
                RefKind::Cols(c0, a0, c1, a1) => {
                    shift_line_force(*c0, dc, MAX_COLS).zip(shift_line_force(*c1, dc, MAX_COLS)).map(|(c0, c1)| RefKind::Cols(c0, *a0, c1, *a1))
                }
            };
            let Some(kind) = kind else {
                failed = true;
                return Expr::Ref(r);
            };
            let sheet = match r.sheet {
                SheetSel::Current => SheetSel::Current,
                SheetSel::Named(_) => SheetSel::Named(dest_name.to_owned()),
                SheetSel::Span(..) => {
                    failed = true;
                    return Expr::Ref(r);
                }
            };
            Expr::Ref(Reference { sheet, kind })
        }
        other => other,
    });
    if failed {
        return None;
    }
    let printed = gridcraft_formula::print(&rebased);
    let candidate = if has_eq { format!("={printed}") } else { printed };
    formula_fits(&candidate).then_some(candidate)
}

fn format_array_elem(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_finite() => gridcraft_core::number_to_text(*n),
        Value::Text(t) => format!("\"{}\"", t.replace('"', "\"\"")),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.to_string(),
        _ => "\"\"".into(),
    }
}

/// Builds an Excel array literal `{a,b,...}` strictly within `gridcraft_formula::MAX_FORMULA_LEN`
/// (both characters and parser tokens, verified with `gridcraft_formula::parse`). Returns `None`
/// rather than silently truncating if the full sequence does not fit.
fn build_literal_array<I>(items: I) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    let mut out = String::from("{");
    let mut chars = 2usize; // `{` and `}`
    let mut count = 0usize;
    for item in items {
        let sep = usize::from(count > 0);
        chars = chars.saturating_add(sep + item.chars().count());
        count += 1;
        if chars > gridcraft_formula::MAX_FORMULA_LEN || count.saturating_mul(2).saturating_add(1) > gridcraft_formula::MAX_FORMULA_LEN {
            return None;
        }
        if count > 1 {
            out.push(',');
        }
        out.push_str(&item);
    }
    if count == 0 {
        return Some(String::new());
    }
    out.push('}');
    gridcraft_formula::parse(&out).ok()?;
    Some(out)
}

fn format_num_array(vals: &[Option<f64>]) -> Option<String> {
    if vals.is_empty() {
        return Some(String::new());
    }
    build_literal_array(vals.iter().map(|v| v.filter(|n| n.is_finite()).map_or_else(|| "#N/A".into(), gridcraft_core::number_to_text)))
}

fn is_series_name_ref(text: &str) -> bool {
    let t = text.trim();
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return false;
    }
    if t.starts_with('=') {
        return true;
    }
    t.contains('!') && gridcraft_formula::parse(t).is_ok_and(|e| !e.references().is_empty())
}

fn expr_has_ref_error(text: &str) -> bool {
    gridcraft_formula::parse(text.trim().trim_start_matches('=')).is_ok_and(|e| {
        let mut hit = false;
        e.walk(&mut |x| hit |= matches!(x, Expr::Error(CellError::Ref)));
        hit
    })
}

fn has_lock_on_moved_axis(expr: &Expr, dr: i64, dc: i64) -> bool {
    let anchor_locked = |a: &Anchor| (dr != 0 && a.row_abs) || (dc != 0 && a.col_abs);
    expr.references().iter().any(|r| match &r.kind {
        RefKind::Cell(a) => anchor_locked(a),
        RefKind::Range(a, b) => anchor_locked(a) || anchor_locked(b),
        RefKind::Rows(_, a0, _, a1) => dr != 0 && (*a0 || *a1),
        RefKind::Cols(_, a0, _, a1) => dc != 0 && (*a0 || *a1),
    })
}

/// Shifts relative references in a chart formula text by `(dr, dc)`. Returns `Ok((shifted, pinned))`
/// or `Err(())` if the shifted formula exceeds `MAX_FORMULA_LEN`.
fn shift_chart_ref(text: &mut String, dr: i64, dc: i64) -> std::result::Result<(bool, bool), ()> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok((false, false));
    }
    let has_eq = trimmed.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
        return Ok((false, true));
    };
    if expr.references().is_empty() {
        return Ok((false, true));
    }
    let shifted = gridcraft_formula::adjust::shift_relative(expr.clone(), dr, dc);
    if shifted == expr {
        return Ok((false, true));
    }
    let pinned = has_lock_on_moved_axis(&expr, dr, dc);
    let printed = gridcraft_formula::print(&shifted);
    let candidate = if has_eq { format!("={printed}") } else { printed };
    if !formula_fits(&candidate) {
        return Err(());
    }
    *text = candidate;
    Ok((true, pinned))
}

/// Returns `false` if shifting a series formula exceeded `MAX_FORMULA_LEN`.
fn shift_chart_references(ch: &mut Chart, dr: i64, dc: i64) -> bool {
    if dr == 0 && dc == 0 {
        return true;
    }
    let mut shifted_any = false;
    let mut pinned_any = false;
    let mut track = |(shifted, pinned): (bool, bool)| {
        shifted_any |= shifted;
        pinned_any |= pinned;
    };
    for se in &mut ch.series {
        let Ok(r) = shift_chart_ref(&mut se.values, dr, dc) else { return false };
        track(r);
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            let Ok(r) = shift_chart_ref(t, dr, dc) else { return false };
            track(r);
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t)) {
            let Ok(r) = shift_chart_ref(t, dr, dc) else { return false };
            track(r);
        }
    }
    if shifted_any && pinned_any {
        ch.source = None;
    } else if shifted_any || ch.series.is_empty() {
        let was_dead = ch.source.as_deref().is_some_and(expr_has_ref_error);
        let mut mismatch = false;
        if let Some(src) = ch.source.as_mut() {
            match shift_chart_ref(src, dr, dc) {
                Ok((src_shifted, src_pinned)) => {
                    if shifted_any && (!src_shifted || src_pinned) {
                        mismatch = true;
                    }
                }
                Err(()) => mismatch = true,
            }
        }
        if mismatch || (!was_dead && ch.source.as_deref().is_some_and(expr_has_ref_error)) {
            ch.source = None;
        }
    }
    true
}

fn qualify_defined_name(name: &str, wb: &Workbook, src_sheet: usize, dest_sheet: usize, src_sheet_name: &str) -> Option<String> {
    if name.contains('!') || name.starts_with(gridcraft_formula::WORKBOOK_NAME_PREFIX) {
        return None;
    }
    let folded = gridcraft_formula::fold_name(name);
    let local_on_src = wb.names.iter().any(|d| d.scope == Some(src_sheet) && gridcraft_formula::fold_name(&d.name) == folded);
    if local_on_src {
        return Some(format!("{src_sheet_name}!{name}"));
    }
    let wb_scoped = wb.names.iter().any(|d| d.scope.is_none() && gridcraft_formula::fold_name(&d.name) == folded);
    let shadowed_on_dest = wb.names.iter().any(|d| d.scope == Some(dest_sheet) && gridcraft_formula::fold_name(&d.name) == folded);
    if wb_scoped && shadowed_on_dest {
        return Some(format!("{}{name}", gridcraft_formula::WORKBOOK_NAME_PREFIX));
    }
    None
}

/// Returns `false` if qualifying the formula exceeded `MAX_FORMULA_LEN`.
fn qualify_chart_ref(text: &mut String, wb: &Workbook, src_sheet: usize, dest_sheet: usize, src_sheet_name: &str) -> bool {
    let trimmed = text.trim();
    let has_eq = trimmed.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
        return true;
    };
    let qualified = expr.clone().map(&mut |x| match x {
        Expr::Ref(mut r) if r.sheet == SheetSel::Current => {
            r.sheet = SheetSel::Named(src_sheet_name.to_owned());
            Expr::Ref(r)
        }
        Expr::Name(n) => match qualify_defined_name(&n, wb, src_sheet, dest_sheet, src_sheet_name) {
            Some(q) => Expr::Name(q),
            None => Expr::Name(n),
        },
        Expr::Call(n, args) if !gridcraft_calc::is_known_function(&n) => match qualify_defined_name(&n, wb, src_sheet, dest_sheet, src_sheet_name) {
            Some(q) => Expr::Invoke(Box::new(Expr::Paren(Box::new(Expr::Name(q)))), args),
            None => Expr::Call(n, args),
        },
        other => other,
    });
    if qualified != expr {
        let printed = gridcraft_formula::print(&qualified);
        let candidate = if has_eq { format!("={printed}") } else { printed };
        if !formula_fits(&candidate) {
            return false;
        }
        *text = candidate;
    }
    true
}

/// Returns `false` if qualifying any series formula exceeded `MAX_FORMULA_LEN`.
fn qualify_chart_references(ch: &mut Chart, wb: &Workbook, src_sheet: usize, dest_sheet: usize, src_sheet_name: &str) -> bool {
    for se in &mut ch.series {
        if !qualify_chart_ref(&mut se.values, wb, src_sheet, dest_sheet, src_sheet_name) {
            return false;
        }
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            if !qualify_chart_ref(t, wb, src_sheet, dest_sheet, src_sheet_name) {
                return false;
            }
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t) || is_defined_name(wb, src_sheet, t))
            && !qualify_chart_ref(t, wb, src_sheet, dest_sheet, src_sheet_name)
        {
            return false;
        }
    }
    if let Some(src) = ch.source.as_mut()
        && !qualify_chart_ref(src, wb, src_sheet, dest_sheet, src_sheet_name)
    {
        ch.source = None;
    }
    true
}
