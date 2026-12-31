use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value};
use gridcraft_formula::adjust::{Axis, Edit};
use gridcraft_formula::{Anchor, Expr, RefKind, Reference, SheetSel};
use gridcraft_model::{AnchorMode, Chart, Workbook};

use super::{EngineError, Result};

/// Most charts one paste may add (copying a row with a chart tiled over a huge selection).
const MAX_PASTE_CHARTS: usize = 1_000;
/// Most points serialized into a literal array when snapshotting an external cross-workbook ref.
const MAX_SNAPSHOT_POINTS: usize = 4_096;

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
    pub(super) packed_full_lines: Option<Axis>,
    pub(super) areas: &'a [RangeRef],
    pub(super) chart_pack_shifts: &'a [(u32, i64, i64)],
    pub(super) dest_sheet: usize,
    pub(super) dest_name: &'a str,
    pub(super) at: CellRef,
    pub(super) tiles: (u32, u32),
    pub(super) skip_rows: &'a std::collections::BTreeSet<u32>,
}

/// Duplicates (for Copy) or moves (for Cut) charts whose anchor lies in `src` and follows its
/// cells (`AnchorMode::MoveAndSize` or `MoveOnly`, skipping `Absolute`).
///
/// Cut-moved charts keep their workbook-unique id and have unqualified references qualified to
/// the source sheet before crossing sheets so the subsequent `rewrite_all_formulas` move edit
/// rewrites references inside `src` to the destination while leaving external references intact.
/// Copied charts receive fresh workbook-unique ids: same-workbook copies remap any sheets renamed
/// since copy and shift relative references by `(dr, dc)`; cross-workbook copies rebase copied
/// references onto the destination sheet and snapshot external references as literal values.
pub(super) fn paste_charts(cx: &mut crate::cmd::Ctx<'_>, p: ChartPaste<'_>) -> Result<()> {
    let movable = |ch: &Chart| ch.anchor.mode != AnchorMode::Absolute && p.src.contains(ch.anchor.cell);
    if p.cut_move {
        return cut_move_charts(cx, &p, movable);
    }

    // For packed filtered/multi-area copies (`!p.areas.is_empty()`), `slide_together` already
    // filtered `p.src_sheet.charts` to movable charts inside the visible copied areas and moved
    // their anchors into the packed block.
    let source_charts: Vec<&Chart> = if !p.areas.is_empty() {
        p.src_sheet.charts.iter().filter(|ch| ch.anchor.mode != AnchorMode::Absolute).collect()
    } else {
        p.src_sheet.charts.iter().filter(|ch| movable(ch)).collect()
    };
    if source_charts.is_empty() {
        return Ok(());
    }
    let (tiles_r, tiles_c) = p.tiles;
    let (h, w) = (p.src.height(), p.src.width());
    let mut planned = Vec::new();
    for tr in 0..tiles_r {
        for tc in 0..tiles_c {
            let dr = i64::from(tr * h) + (p.at.row as i64 - p.src.start.row as i64);
            let dc = i64::from(tc * w) + (p.at.col as i64 - p.src.start.col as i64);
            for &ch in &source_charts {
                let Some(new_cell) = ch.anchor.cell.offset(dr, dc) else { continue };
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
                    return Err(EngineError::Other("Too many charts to paste at once.".into()));
                }
                planned.push((ch, dr, dc, total_dr, total_dc, new_cell));
            }
        }
    }
    if planned.is_empty() {
        return Ok(());
    }
    if cx.wb.sheet(p.dest_sheet).is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
    }
    let ids = cx.wb.free_object_ids(planned.len());
    if ids.len() < planned.len() {
        return Err(EngineError::Other("No free object ids are left for the pasted charts.".into()));
    }
    let mut ready = Vec::with_capacity(planned.len());
    for ((src_chart, dr, dc, total_dr, total_dc, new_cell), id) in planned.into_iter().zip(ids) {
        let mut ch = src_chart.clone();
        ch.id = id;
        ch.anchor.cell = new_cell;
        if p.same_doc {
            remap_chart_renamed_sheets(&mut ch, p.src_wb, &cx.wb);
            // A same-workbook PivotChart stays bound to its PivotTable, so its series must not
            // shift off the PivotTable's cells.
            if ch.pivot.is_none() {
                shift_chart_references(&mut ch, total_dr, total_dc);
            }
        } else {
            // A PivotChart's PivotTable belongs to its source workbook; copying across workbooks
            // detaches the link so the destination workbook cannot hijack or break the copied chart.
            ch.pivot = None;
            let rebase_areas = cross_wb_rebase_areas(&p, dr, dc);
            rebase_cross_workbook_chart(&mut ch, src_chart, p.raw_src_wb, p.clip_sheet, &p.src_sheet.name, p.dest_name, &rebase_areas);
        }
        ready.push(ch);
    }
    cx.sheet_mut(p.dest_sheet)?.charts.extend(ready);
    Ok(())
}

fn cut_move_charts(cx: &mut crate::cmd::Ctx<'_>, p: &ChartPaste<'_>, movable: impl Fn(&Chart) -> bool) -> Result<()> {
    let dr = p.at.row as i64 - p.src.start.row as i64;
    let dc = p.at.col as i64 - p.src.start.col as i64;
    if p.dest_sheet == p.src_index && dr == 0 && dc == 0 {
        return Ok(());
    }
    let any = cx.wb.sheet(p.src_index).is_some_and(|sh| sh.charts.iter().any(&movable));
    if !any {
        return Ok(());
    }
    if cx.wb.sheet(p.src_index).is_some_and(|sh| sh.is_protected()) || cx.wb.sheet(p.dest_sheet).is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
    }
    let mut kept = Vec::new();
    let mut moved = Vec::new();
    for ch in std::mem::take(&mut cx.sheet_mut(p.src_index)?.charts) {
        if movable(&ch) {
            moved.push(ch);
        } else {
            kept.push(ch);
        }
    }
    cx.sheet_mut(p.src_index)?.charts = kept;
    let dest = cx.sheet_mut(p.dest_sheet)?;
    for mut ch in moved {
        if let Some(cell) = ch.anchor.cell.offset(dr, dc) {
            ch.anchor.cell = cell;
        }
        if p.dest_sheet != p.src_index {
            qualify_chart_references(&mut ch, p.src_sheet_name);
        }
        dest.charts.push(ch);
    }
    Ok(())
}

/// Adjusts `$`-locked chart references in a copied clipboard snapshot after `home.insertCopiedCells`
/// inserts rows, columns, or cells before calling `edit.pasteSpecial`, leaving relative coordinates
/// untouched so `pasteSpecial` shifts them cleanly relative to the pasted destination.
pub(crate) fn adjust_clipboard_charts_for_insert(clip: &mut crate::Clipboard, live_wb: &Workbook, target_sheet: usize, edit: &Edit) {
    if clip.wb.sheet(clip.sheet).is_none_or(|sh| sh.charts.is_empty()) {
        return;
    }
    // A sheet created after copy cannot be referenced by the clipboard snapshot; matching only by
    // `SheetUid::get()` (`SheetUid::eq` is intentionally always true for `Sheet` equality) prevents
    // a new sheet reusing an old name from shifting a renamed sheet's refs.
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
    // Keep `source` in sync with `$`-locked series (e.g. charts created by `insert.chart`, which
    // store `$`-locked series refs alongside an unlocked `bounds.a1()` in `source`).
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
                *src = if has_eq { format!("={printed}") } else { printed };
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
        *text = if has_eq { format!("={printed}") } else { printed };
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

/// Maps a sheet name from the clipboard snapshot `src_wb` to its current name in `live_wb`
/// using `SheetUid::get()`, handling renames and swaps without double-renaming.
fn remap_renamed_sheet(src_wb: &Workbook, live_wb: &Workbook, name: &str) -> Option<String> {
    let src_sh = src_wb.sheets.iter().find(|s| s.name.eq_ignore_ascii_case(name))?;
    let live_sh = live_wb.sheets.iter().find(|s| s.uid.get() == src_sh.uid.get())?;
    (!live_sh.name.eq_ignore_ascii_case(name)).then(|| live_sh.name.clone())
}

fn remap_chart_renamed_sheets(ch: &mut Chart, src_wb: &Workbook, live_wb: &Workbook) {
    let any_renamed =
        src_wb.sheets.iter().any(|s| live_wb.sheets.iter().any(|l| l.uid.get() == s.uid.get() && !l.name.eq_ignore_ascii_case(&s.name)));
    if !any_renamed {
        return;
    }
    let remap_text = |text: &mut String| {
        let trimmed = text.trim();
        let has_eq = trimmed.starts_with('=');
        let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
            return;
        };
        let mapped = expr.clone().map(&mut |x| match x {
            Expr::Ref(mut r) => {
                match &mut r.sheet {
                    SheetSel::Named(n) => {
                        if let Some(live) = remap_renamed_sheet(src_wb, live_wb, n) {
                            *n = live;
                        }
                    }
                    SheetSel::Span(a, b) => {
                        if let Some(live) = remap_renamed_sheet(src_wb, live_wb, a) {
                            *a = live;
                        }
                        if let Some(live) = remap_renamed_sheet(src_wb, live_wb, b) {
                            *b = live;
                        }
                    }
                    SheetSel::Current => {}
                }
                Expr::Ref(r)
            }
            other => other,
        });
        if mapped != expr {
            let printed = gridcraft_formula::print(&mapped);
            *text = if has_eq { format!("={printed}") } else { printed };
        }
    };
    for se in &mut ch.series {
        remap_text(&mut se.values);
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            remap_text(t);
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t)) {
            remap_text(t);
        }
    }
    if let Some(src) = ch.source.as_mut() {
        remap_text(src);
    }
    if let Some((sheet, pivot)) = ch.pivot.as_deref().and_then(crate::pivot::parse_chart_link)
        && let Some(live) = remap_renamed_sheet(src_wb, live_wb, &sheet)
    {
        ch.pivot = Some(crate::pivot::chart_link(&live, &pivot));
    }
}

fn cross_wb_rebase_areas(p: &ChartPaste<'_>, dr: i64, dc: i64) -> Vec<(RangeRef, i64, i64)> {
    if p.areas.is_empty() {
        return vec![(p.src, dr, dc)];
    }
    let Some(first) = p.areas.first().copied() else {
        return vec![(p.src, dr, dc)];
    };
    let across = p.areas.iter().all(|a| a.start.row == first.start.row && a.end.row == first.end.row);
    let mut sorted = p.areas.to_vec();
    if across {
        sorted.sort_by_key(|a| a.start.col);
    } else {
        sorted.sort_by_key(|a| a.start.row);
    }
    let anchor = sorted[0].start;
    let mut next = if across { anchor.col } else { anchor.row };
    let mut out = Vec::with_capacity(sorted.len());
    for a in sorted {
        let to = i64::from(next);
        let (pack_dr, pack_dc) = if across { (0, to - i64::from(a.start.col)) } else { (to - i64::from(a.start.row), 0) };
        let area = match (p.packed_full_lines, across) {
            (Some(Axis::Rows), false) => RangeRef::rows(a.start.row, a.end.row),
            (Some(Axis::Cols), true) => RangeRef::cols(a.start.col, a.end.col),
            _ => a,
        };
        out.push((area, pack_dr + dr, pack_dc + dc));
        next = next.saturating_add(if across { a.width() } else { a.height() });
    }
    out
}

fn rebase_cross_workbook_chart(
    ch: &mut Chart,
    src_chart: &Chart,
    src_wb: &Workbook,
    clip_sheet: usize,
    src_sheet_name: &str,
    dest_name: &str,
    rebase_areas: &[(RangeRef, i64, i64)],
) {
    let mut resolved_cache: Option<gridcraft_chart::ChartData> = None;
    let first_cat_idx = src_chart.series.iter().position(|s| s.categories.is_some());
    let mut any_snapshotted = false;
    for (idx, se) in ch.series.iter_mut().enumerate() {
        if let Some(rebased) = rebase_cross_wb_ref(&se.values, src_sheet_name, dest_name, rebase_areas) {
            se.values = rebased;
        } else if !is_plain_literal_array(&se.values) {
            let data = resolved_cache.get_or_insert_with(|| gridcraft_chart::resolve(src_wb, clip_sheet, src_chart));
            if let Some(series) = data.series.get(idx)
                && !series.values.is_empty()
            {
                se.values = format_num_array(&series.values);
                if se.number_format.is_none() && !series.number_format.is_empty() && !series.number_format.eq_ignore_ascii_case("General") {
                    se.number_format = Some(series.number_format.clone());
                }
            } else {
                se.values = snapshot_values_literal(src_wb, clip_sheet, &se.values);
            }
            any_snapshotted = true;
        }
        if let Some(cat) = se.categories.as_mut() {
            if let Some(rebased) = rebase_cross_wb_ref(cat, src_sheet_name, dest_name, rebase_areas) {
                *cat = rebased;
            } else if !is_plain_literal_array(cat) {
                let data = resolved_cache.get_or_insert_with(|| gridcraft_chart::resolve(src_wb, clip_sheet, src_chart));
                *cat = snapshot_categories_literal(src_wb, clip_sheet, src_chart, data, first_cat_idx, idx, cat);
                any_snapshotted = true;
            }
        }
        if let Some(bs) = se.bubble_sizes.as_mut() {
            if let Some(rebased) = rebase_cross_wb_ref(bs, src_sheet_name, dest_name, rebase_areas) {
                *bs = rebased;
            } else if !is_plain_literal_array(bs) {
                let data = resolved_cache.get_or_insert_with(|| gridcraft_chart::resolve(src_wb, clip_sheet, src_chart));
                if let Some(sizes) = data.series.get(idx).and_then(|s| s.sizes.as_deref())
                    && !sizes.is_empty()
                {
                    *bs = format_num_array(sizes);
                } else {
                    *bs = snapshot_values_literal(src_wb, clip_sheet, bs);
                }
                any_snapshotted = true;
            }
        }
        if let Some(name) = se.name.as_mut()
            && (is_series_name_ref(name) || is_defined_name(src_wb, clip_sheet, name))
        {
            if let Some(rebased) = rebase_cross_wb_ref(name, src_sheet_name, dest_name, rebase_areas) {
                *name = rebased;
            } else {
                let data = resolved_cache.get_or_insert_with(|| gridcraft_chart::resolve(src_wb, clip_sheet, src_chart));
                let label = data.series.get(idx).map(|s| s.name.as_str()).unwrap_or("");
                *name = format!("\"{}\"", label.replace('"', "\"\""));
                any_snapshotted = true;
            }
        }
    }
    if !any_snapshotted
        && let Some(src) = ch.source.as_deref()
        && let Some(rebased) = rebase_cross_wb_ref(src, src_sheet_name, dest_name, rebase_areas)
    {
        ch.source = Some(rebased);
    } else {
        ch.source = None;
    }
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

/// Rebases a formula whose references all lie inside `rebase_areas` on `src_sheet_name` onto
/// `dest_name`, shifting coordinates (including `$`-locked ones) while preserving `$` flags.
fn rebase_cross_wb_ref(text: &str, src_sheet_name: &str, dest_name: &str, rebase_areas: &[(RangeRef, i64, i64)]) -> Option<String> {
    let trimmed = text.trim();
    let has_eq = trimmed.starts_with('=');
    let expr = gridcraft_formula::parse(trimmed.trim_start_matches('=')).ok()?;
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
    Some(if has_eq { format!("={printed}") } else { printed })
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

fn format_num_array(vals: &[Option<f64>]) -> String {
    if vals.is_empty() {
        return String::new();
    }
    let items: Vec<String> = vals
        .iter()
        .take(MAX_SNAPSHOT_POINTS)
        .map(|v| v.filter(|n| n.is_finite()).map_or_else(|| "#N/A".into(), gridcraft_core::number_to_text))
        .collect();
    format!("{{{}}}", items.join(","))
}

fn snapshot_values_literal(src_wb: &Workbook, clip_sheet: usize, formula: &str) -> String {
    let trimmed = formula.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let eval = gridcraft_calc::evaluate(src_wb, clip_sheet, CellRef::default(), trimmed.trim_start_matches('='));
    let items: Vec<String> = match eval {
        Value::Array(arr) => arr.iter().take(MAX_SNAPSHOT_POINTS).map(format_array_elem).collect(),
        other => vec![format_array_elem(&other)],
    };
    if items.is_empty() { String::new() } else { format!("{{{}}}", items.join(",")) }
}

fn snapshot_categories_literal(
    src_wb: &Workbook,
    clip_sheet: usize,
    src_chart: &Chart,
    data: &gridcraft_chart::ChartData,
    first_cat_idx: Option<usize>,
    series_idx: usize,
    formula: &str,
) -> String {
    if let Some(xs) = data.series.get(series_idx).and_then(|s| s.x.as_ref())
        && !xs.is_empty()
    {
        return format_num_array(xs);
    }
    let cats: Option<Vec<String>> = if Some(series_idx) == first_cat_idx {
        (!data.categories.is_empty()).then(|| data.categories.clone())
    } else if let Some(series) = src_chart.series.get(series_idx) {
        let mut probe = src_chart.clone();
        probe.series = vec![series.clone()];
        let probed = gridcraft_chart::resolve(src_wb, clip_sheet, &probe);
        (!probed.categories.is_empty()).then_some(probed.categories)
    } else {
        None
    };
    if let Some(cats) = cats {
        let items: Vec<String> = cats.iter().take(MAX_SNAPSHOT_POINTS).map(|c| format!("\"{}\"", c.replace('"', "\"\""))).collect();
        return format!("{{{}}}", items.join(","));
    }
    snapshot_values_literal(src_wb, clip_sheet, formula)
}

/// Whether a series name is a formula/cell reference rather than a literal label (matching
/// `Workbook::rewrite_references` and `resolve.rs`, so literal labels like `"Q1"`, `"Growth!"`,
/// or quoted literals like `"\"Sheet1!A2\""` are never treated as cell references).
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
        e.walk(&mut |x| hit |= matches!(x, Expr::Error(gridcraft_core::CellError::Ref)));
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

/// Shifts relative references in a chart formula text by `(dr, dc)`, preserving `$` locks,
/// sheet prefixes and a leading `=`. Returns `(shifted, pinned)`: `shifted` is true when any
/// reference moved; `pinned` is true when the formula had non-cell-ref data, stayed unchanged, or
/// contained an absolute `$` lock on a moved axis.
fn shift_chart_ref(text: &mut String, dr: i64, dc: i64) -> (bool, bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (false, false);
    }
    let has_eq = trimmed.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
        return (false, true);
    };
    if expr.references().is_empty() {
        return (false, true);
    }
    let shifted = gridcraft_formula::adjust::shift_relative(expr.clone(), dr, dc);
    if shifted == expr {
        return (false, true);
    }
    let pinned = has_lock_on_moved_axis(&expr, dr, dc);
    let printed = gridcraft_formula::print(&shifted);
    *text = if has_eq { format!("={printed}") } else { printed };
    (true, pinned)
}

fn shift_chart_references(ch: &mut Chart, dr: i64, dc: i64) {
    if dr == 0 && dc == 0 {
        return;
    }
    let mut shifted_any = false;
    let mut pinned_any = false;
    let mut track = |(shifted, pinned): (bool, bool)| {
        shifted_any |= shifted;
        pinned_any |= pinned;
    };
    for se in &mut ch.series {
        track(shift_chart_ref(&mut se.values, dr, dc));
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            track(shift_chart_ref(t, dr, dc));
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t)) {
            track(shift_chart_ref(t, dr, dc));
        }
    }
    // Keep `source` in sync with `series`: charts created by `insert.chart` store `$`-locked
    // series references alongside an unlocked `bounds.a1()` in `source`, and series may also use
    // non-cell references (defined names, structured table refs, array literals), so shifting
    // `source` when no series moved would point `source` at the wrong cells. Drop `source` if only
    // part of the series shifted (including partially-locked single expressions like `$B$2:$D2`)
    // or if shifting pushed it off the sheet (`#REF!`).
    if shifted_any && pinned_any {
        ch.source = None;
    } else if shifted_any || ch.series.is_empty() {
        let was_dead = ch.source.as_deref().is_some_and(expr_has_ref_error);
        let mut mismatch = false;
        if let Some(src) = ch.source.as_mut() {
            let (src_shifted, src_pinned) = shift_chart_ref(src, dr, dc);
            if shifted_any && (!src_shifted || src_pinned) {
                mismatch = true;
            }
        }
        if mismatch || (!was_dead && ch.source.as_deref().is_some_and(expr_has_ref_error)) {
            ch.source = None;
        }
    }
}

fn qualify_chart_ref(text: &mut String, src_sheet_name: &str) {
    let trimmed = text.trim();
    let has_eq = trimmed.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(trimmed.trim_start_matches('=')) else {
        return;
    };
    let qualified = expr.clone().map(&mut |x| match x {
        Expr::Ref(mut r) if r.sheet == SheetSel::Current => {
            r.sheet = SheetSel::Named(src_sheet_name.to_owned());
            Expr::Ref(r)
        }
        other => other,
    });
    if qualified != expr {
        let printed = gridcraft_formula::print(&qualified);
        *text = if has_eq { format!("={printed}") } else { printed };
    }
}

fn qualify_chart_references(ch: &mut Chart, src_sheet_name: &str) {
    for se in &mut ch.series {
        qualify_chart_ref(&mut se.values, src_sheet_name);
        for t in [&mut se.categories, &mut se.bubble_sizes].into_iter().flatten() {
            qualify_chart_ref(t, src_sheet_name);
        }
        if let Some(t) = se.name.as_mut().filter(|t| is_series_name_ref(t)) {
            qualify_chart_ref(t, src_sheet_name);
        }
    }
    if let Some(src) = ch.source.as_mut() {
        qualify_chart_ref(src, src_sheet_name);
    }
}
