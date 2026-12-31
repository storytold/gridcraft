use gridcraft_model::Hyperlink;

use super::cell::input_to_cell;
use super::paste_special::paste_special;
use super::{
    Cell, CellRef, Clipboard, EngineError, Json, RangeRef, Result, Session, Value, bad, bool_param, cell_param_on, edit, json, ok, str_param,
    target_ranges, target_sheet,
};

// ---------------------------------------------------------------- clipboard

fn trim_clipboard_range(sh: &gridcraft_model::Sheet, range: RangeRef) -> RangeRef {
    if range.is_full_cols() || range.is_full_rows() {
        let used = sh.used_range().unwrap_or(RangeRef::cell(range.start));
        range.intersection(&used.union(&RangeRef::cell(range.start))).unwrap_or(range)
    } else {
        range
    }
}

fn copy_impl(s: &mut Session, p: &Json, cut: bool) -> Result<Json> {
    let multiple = || EngineError::Other("This action won't work on multiple selections.".into());
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    if ranges.len() > 1 && cut {
        return Err(multiple());
    }
    // The selection as made (untrimmed), for Insert Copied Cells.
    let mut selected = ranges.first().copied().unwrap_or_default();
    let d = s.doc()?;
    let Some(sh) = d.wb.sheet(sheet) else { return Err(EngineError::NoDocument) };
    let (wb, range, areas, chart_pack_shifts, packed_area_shifts, raw_wb, charts_packed) = if ranges.len() > 1 {
        let packed = pack_multi_area(&d.wb, sheet, &ranges).ok_or_else(multiple)?;
        (std::sync::Arc::new(packed.wb), packed.block, packed.areas, packed.chart_pack_shifts, packed.packed_area_shifts, Some(d.wb.clone()), true)
    } else {
        let raw_selected = ranges.first().copied().unwrap_or_default();
        let range = trim_clipboard_range(sh, raw_selected);
        // A copied range with rows a filter hides takes only the rows showing: they are copied
        // like a multi-area selection stacked top to bottom (formulas as values), as in Excel.
        // A cut still takes every row.
        let hidden = if cut { Default::default() } else { super::filtered_rows(sh, raw_selected) };
        let visible = if hidden.is_empty() { Vec::new() } else { visible_row_runs(range, &hidden) };
        let any_visible = !visible.is_empty();
        let packed = if hidden.is_empty() {
            (d.wb.clone(), range, Vec::new(), Vec::new(), Vec::new(), None, false)
        } else {
            let (mut out, block, areas, packed_area_shifts) = match visible.as_slice() {
                [] => ((*d.wb).clone(), range, Vec::new(), Vec::new()),
                [only] => ((*d.wb).clone(), *only, Vec::new(), Vec::new()),
                _ => {
                    let pairs: Vec<(RangeRef, RangeRef)> = visible.iter().map(|&v| (v, v)).collect();
                    let packed = slide_together(&d.wb, sheet, &pairs, &pairs, &hidden, false).ok_or_else(multiple)?;
                    (packed.wb, packed.block, visible, packed.packed_area_shifts)
                }
            };
            let shifts = if let (Some(src), Some(dst)) = (d.wb.sheet(sheet), out.sheet_mut(sheet)) {
                pack_filtered_single_range_charts(src, dst, raw_selected, block.start.row, &hidden)
            } else {
                Vec::new()
            };
            (std::sync::Arc::new(out), block, areas, shifts, packed_area_shifts, Some(d.wb.clone()), true)
        };
        // Whole rows copied with some hidden by a filter come as the block of rows showing, so
        // Insert Copied Cells makes room for those rows, not for the hidden ones too.
        if !hidden.is_empty() && any_visible && selected.is_full_rows() {
            selected = RangeRef::rows(packed.1.start.row, packed.1.end.row);
        }
        packed
    };
    let text = crate::display::range_text(&wb, sheet, range);
    // The HTML rendering is for the host clipboard (UI); it can reach 4 MB, so agents and
    // scripts get it only when they ask for it.
    let html = if p.get("html").and_then(Json::as_bool) == Some(true) { crate::io::range_html(&wb, sheet, range, &text) } else { None };
    let clip = Clipboard {
        wb,
        sheet,
        range,
        cut,
        doc_uid: d.uid,
        text: text.clone(),
        areas,
        chart_pack_shifts,
        packed_area_shifts,
        raw_wb,
        charts_packed,
        selected,
        trust: d.trust,
    };
    s.clipboard = Some(clip);
    let mut result = json!({"range": range.a1(), "text": text});
    if let Some(html) = html {
        result["html"] = Json::String(html);
    }
    Ok(result)
}

/// The runs of consecutive rows of `range` not in `hidden`, as ranges of `range`'s columns.
fn visible_row_runs(range: RangeRef, hidden: &std::collections::BTreeSet<u32>) -> Vec<RangeRef> {
    let mut runs = Vec::new();
    let mut start = None;
    for row in range.start.row..=range.end.row {
        match (hidden.contains(&row), start) {
            (false, None) => start = Some(row),
            (true, Some(first)) => {
                runs.push(RangeRef::new(CellRef::new(first, range.start.col), CellRef::new(row - 1, range.end.col)));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(first) = start {
        runs.push(RangeRef::new(CellRef::new(first, range.start.col), CellRef::new(range.end.row, range.end.col)));
    }
    runs
}

/// Sorted, non-overlapping row and column bands of a packed clipboard block, enabling O(log R + log C)
/// lookup for cells, merges, and validation intersections.
struct PackedGrid {
    /// Sorted, non-overlapping `(start_row, end_row, dr)`.
    row_bands: Vec<(u32, u32, i64)>,
    /// Sorted, non-overlapping `(start_col, end_col, dc)`.
    col_bands: Vec<(u32, u32, i64)>,
}

impl PackedGrid {
    fn build(
        sorted: &[RangeRef],
        vis_rows: &[RangeRef],
        anchor: CellRef,
        across: bool,
        hidden: &std::collections::BTreeSet<u32>,
    ) -> (Self, Vec<(RangeRef, i64, i64)>) {
        let mut row_bands = Vec::new();
        let mut col_bands = Vec::new();
        if across {
            let mut next_col = anchor.col;
            for a in sorted {
                col_bands.push((a.start.col, a.end.col, i64::from(next_col) - i64::from(a.start.col)));
                next_col = next_col.saturating_add(a.width());
            }
            if vis_rows.is_empty() {
                if let Some(first) = sorted.first() {
                    row_bands.push((first.start.row, first.end.row, 0));
                }
            } else {
                for vr in vis_rows {
                    let dr = if vr.start.row > anchor.row { -(hidden.range(anchor.row..vr.start.row).count() as i64) } else { 0 };
                    row_bands.push((vr.start.row, vr.end.row, dr));
                }
            }
        } else {
            if let Some(first) = sorted.first() {
                col_bands.push((first.start.col, first.end.col, 0));
            }
            let mut next_row = anchor.row;
            for a in sorted {
                row_bands.push((a.start.row, a.end.row, i64::from(next_row) - i64::from(a.start.row)));
                next_row = next_row.saturating_add(a.height());
            }
        }
        let mut rects = Vec::with_capacity(row_bands.len().saturating_mul(col_bands.len()));
        for &(cs, ce, dc) in &col_bands {
            for &(rs, re, dr) in &row_bands {
                rects.push((RangeRef::new(CellRef::new(rs, cs), CellRef::new(re, ce)), dr, dc));
            }
        }
        (Self { row_bands, col_bands }, rects)
    }

    fn move_cell(&self, c: CellRef) -> Option<CellRef> {
        let ri = self.row_bands.partition_point(|&(s, _, _)| s <= c.row).checked_sub(1)?;
        let &(_, re, dr) = self.row_bands.get(ri)?;
        if c.row > re {
            return None;
        }
        let ci = self.col_bands.partition_point(|&(s, _, _)| s <= c.col).checked_sub(1)?;
        let &(_, ce, dc) = self.col_bands.get(ci)?;
        if c.col > ce {
            return None;
        }
        c.offset(dr, dc)
    }

    fn move_contained_range(&self, m: &RangeRef) -> Option<RangeRef> {
        let ri = self.row_bands.partition_point(|&(s, _, _)| s <= m.start.row).checked_sub(1)?;
        let &(_, re, dr) = self.row_bands.get(ri)?;
        if m.end.row > re {
            return None;
        }
        let ci = self.col_bands.partition_point(|&(s, _, _)| s <= m.start.col).checked_sub(1)?;
        let &(_, ce, dc) = self.col_bands.get(ci)?;
        if m.end.col > ce {
            return None;
        }
        Some(RangeRef::new(m.start.offset(dr, dc)?, m.end.offset(dr, dc)?))
    }
}

/// The validation rules of `src` cut into the bands of `grid`: one rule per `(row_band, col_band)`
/// a rule actually intersects, moved by that band's `(dr, dc)` shift.
fn pack_validations(src: &gridcraft_model::Sheet, grid: &PackedGrid) -> Vec<gridcraft_model::Validation> {
    let mut packed_rules = Vec::new();
    for dv in &src.validations {
        let Some(from) = dv.ranges.first().map(|r| r.start) else { continue };
        let mut by_band: std::collections::BTreeMap<(usize, usize), Vec<RangeRef>> = Default::default();
        for r in &dv.ranges {
            let r_first = grid.row_bands.partition_point(|&(_, e, _)| e < r.start.row);
            let c_first = grid.col_bands.partition_point(|&(_, e, _)| e < r.start.col);
            for (ri, &(rs, re, dr)) in grid.row_bands.iter().enumerate().skip(r_first).take_while(|&(_, &(rs, _, _))| rs <= r.end.row) {
                for (ci, &(cs, ce, dc)) in grid.col_bands.iter().enumerate().skip(c_first).take_while(|&(_, &(cs, _, _))| cs <= r.end.col) {
                    let rect = RangeRef::new(CellRef::new(rs, cs), CellRef::new(re, ce));
                    if let Some(moved) = r.intersection(&rect).and_then(|x| Some(RangeRef::new(x.start.offset(dr, dc)?, x.end.offset(dr, dc)?))) {
                        by_band.entry((ri, ci)).or_default().push(moved);
                    }
                }
            }
        }
        for ranges in by_band.into_values() {
            let Some(to) = ranges.first().map(|r| r.start) else { continue };
            let mut rule = dv.clone();
            rule.f1 = super::super::data::move_rule_formula(&dv.f1, from, to);
            rule.f2 = dv.f2.as_ref().map(|f| super::super::data::move_rule_formula(f, from, to));
            rule.ranges = ranges;
            packed_rules.push(rule);
        }
    }
    packed_rules
}

struct PackedClipboard {
    wb: gridcraft_model::Workbook,
    block: RangeRef,
    areas: Vec<RangeRef>,
    chart_pack_shifts: Vec<(u32, i64, i64)>,
    packed_area_shifts: Vec<(RangeRef, i64, i64)>,
}

fn pack_multi_area_charts(
    src: &gridcraft_model::Sheet,
    dst: &mut gridcraft_model::Sheet,
    raw_pairs: &[(RangeRef, RangeRef)],
    block_start: CellRef,
    across: bool,
    hidden: &std::collections::BTreeSet<u32>,
) -> Vec<(u32, i64, i64)> {
    dst.charts.clear();
    let mut chart_pack_shifts = Vec::new();
    let mut bands: Vec<(RangeRef, u32)> = Vec::with_capacity(raw_pairs.len());
    if across {
        let mut next_col = block_start.col;
        for &(_, raw) in raw_pairs {
            bands.push((raw, next_col));
            next_col = next_col.saturating_add(raw.width());
        }
    } else {
        let mut next_row = block_start.row;
        for &(_, raw) in raw_pairs {
            let hidden_in = hidden.range(raw.start.row..=raw.end.row).count() as u32;
            let vis_h = raw.height().saturating_sub(hidden_in);
            bands.push((raw, next_row));
            next_row = next_row.saturating_add(vis_h);
        }
    }
    for ch in &src.charts {
        if ch.anchor.mode == gridcraft_model::AnchorMode::Absolute || hidden.contains(&ch.anchor.cell.row) {
            continue;
        }
        let Some(&(raw, band_start)) = bands.iter().find(|(raw, _)| raw.contains(ch.anchor.cell)) else {
            continue;
        };
        let (dr, dc) = if across {
            let packed_col = band_start.saturating_add(ch.anchor.cell.col.saturating_sub(raw.start.col));
            let pack_dc = i64::from(packed_col) - i64::from(ch.anchor.cell.col);
            let pack_dr = if ch.anchor.cell.row > block_start.row { -(hidden.range(block_start.row..ch.anchor.cell.row).count() as i64) } else { 0 };
            (pack_dr, pack_dc)
        } else {
            let hidden_before = hidden.range(raw.start.row..ch.anchor.cell.row).count() as u32;
            let vis_off = ch.anchor.cell.row.saturating_sub(raw.start.row).saturating_sub(hidden_before);
            let packed_row = band_start.saturating_add(vis_off);
            (i64::from(packed_row) - i64::from(ch.anchor.cell.row), 0)
        };
        if let Some(to) = ch.anchor.cell.offset(dr, dc) {
            let mut packed_chart = ch.clone();
            packed_chart.anchor.cell = to;
            chart_pack_shifts.push((ch.id, dr, dc));
            dst.charts.push(packed_chart);
        }
    }
    chart_pack_shifts
}

fn pack_filtered_single_range_charts(
    src: &gridcraft_model::Sheet,
    dst: &mut gridcraft_model::Sheet,
    raw_selected: RangeRef,
    block_start_row: u32,
    hidden: &std::collections::BTreeSet<u32>,
) -> Vec<(u32, i64, i64)> {
    dst.charts.clear();
    let mut chart_pack_shifts = Vec::new();
    for ch in &src.charts {
        if ch.anchor.mode == gridcraft_model::AnchorMode::Absolute || !raw_selected.contains(ch.anchor.cell) || hidden.contains(&ch.anchor.cell.row) {
            continue;
        }
        let pack_dr = if ch.anchor.cell.row > block_start_row { -(hidden.range(block_start_row..ch.anchor.cell.row).count() as i64) } else { 0 };
        if let Some(to) = ch.anchor.cell.offset(pack_dr, 0) {
            let mut packed_chart = ch.clone();
            packed_chart.anchor.cell = to;
            chart_pack_shifts.push((ch.id, pack_dr, 0));
            dst.charts.push(packed_chart);
        }
    }
    chart_pack_shifts
}

fn pack_multi_area(wb: &gridcraft_model::Workbook, sheet: usize, ranges: &[RangeRef]) -> Option<PackedClipboard> {
    let sh = wb.sheet(sheet)?;
    let mut pairs: Vec<(RangeRef, RangeRef)> = ranges.iter().map(|&r| (trim_clipboard_range(sh, r), r)).collect();
    let first = pairs.first()?.0;
    let across = pairs.iter().all(|(a, _)| a.start.row == first.start.row && a.end.row == first.end.row);
    let down = pairs.iter().all(|(a, _)| a.start.col == first.start.col && a.end.col == first.end.col);
    if across {
        pairs.sort_by_key(|(a, _)| a.start.col);
    } else if down {
        pairs.sort_by_key(|(a, _)| a.start.row);
    } else {
        return None;
    }
    if pairs.windows(2).any(|w| w[0].0.intersects(&w[1].0)) {
        return None;
    }
    let mut hidden = std::collections::BTreeSet::new();
    for &r in ranges {
        hidden.extend(super::filtered_rows(sh, r));
    }
    if !hidden.is_empty() && down && !across {
        let mut visible_pairs = Vec::new();
        for &(trimmed, raw) in &pairs {
            for v in visible_row_runs(trimmed, &hidden) {
                visible_pairs.push((v, raw));
            }
        }
        if !visible_pairs.is_empty() {
            return slide_together(wb, sheet, &visible_pairs, &pairs, &hidden, false);
        }
    }
    slide_together(wb, sheet, &pairs, &pairs, &hidden, across)
}

fn copy_cell_value(src: &gridcraft_model::Sheet, dst: &mut gridcraft_model::Sheet, from: CellRef, to: CellRef) {
    let style = src.cell(from).map(|x| x.style).unwrap_or_default();
    dst.set_cell(to, Cell { value: src.value(from), formula: None, style, py: None });
    if let Some(picture) = src.cell_pictures.get(&from) {
        dst.cell_pictures.insert(to, picture.clone());
    }
}

fn pack_line_metrics(
    src: &gridcraft_model::Sheet,
    dst: &mut gridcraft_model::Sheet,
    sorted: &[RangeRef],
    block: RangeRef,
    across: bool,
    hidden: &std::collections::BTreeSet<u32>,
) {
    if across {
        let mut next = block.start.col;
        for a in sorted {
            for (c, info) in src.cols.range(a.start.col..=a.end.col) {
                dst.cols.insert(next.saturating_add(c.saturating_sub(a.start.col)), *info);
            }
            next = next.saturating_add(a.width());
        }
        if !hidden.is_empty()
            && let Some(first) = sorted.first()
        {
            for (r, info) in src.rows.range(first.start.row..=first.end.row) {
                if hidden.contains(r) {
                    continue;
                }
                let dr = if *r > block.start.row { -(hidden.range(block.start.row..*r).count() as i64) } else { 0 };
                if let Ok(to) = u32::try_from(i64::from(*r) + dr) {
                    dst.rows.insert(to, *info);
                }
            }
        }
    } else {
        let mut next = block.start.row;
        for a in sorted {
            for (r, info) in src.rows.range(a.start.row..=a.end.row) {
                dst.rows.insert(next.saturating_add(r.saturating_sub(a.start.row)), *info);
            }
            next = next.saturating_add(a.height());
        }
    }
}

/// Excel copies a multi-area selection only when the areas line up: all cover the same rows (they
/// slide together side by side, left to right) or all cover the same columns (stacked, top to
/// bottom), without overlapping. Returns a copy of the workbook whose sheet holds the areas packed
/// into one block at the first area's place, and that block. Formulas travel as their values, as
/// in Excel. `None` when the areas don't line up.
fn slide_together(
    wb: &gridcraft_model::Workbook,
    sheet: usize,
    pairs: &[(RangeRef, RangeRef)],
    raw_pairs: &[(RangeRef, RangeRef)],
    hidden: &std::collections::BTreeSet<u32>,
    across: bool,
) -> Option<PackedClipboard> {
    let first = pairs.first()?.0;
    let mut sorted: Vec<RangeRef> = pairs.iter().map(|(a, _)| *a).collect();
    if across {
        sorted.sort_by_key(|a| a.start.col);
    } else {
        sorted.sort_by_key(|a| a.start.row);
    }
    if sorted.windows(2).any(|w| matches!(w, [a, b] if a.intersects(b))) {
        return None;
    }
    let src = wb.sheet(sheet)?;
    let vis_rows = if across && !hidden.is_empty() { visible_row_runs(first, hidden) } else { Vec::new() };
    let compact_across_rows = across && !vis_rows.is_empty();
    let anchor = if compact_across_rows { CellRef::new(vis_rows[0].start.row, sorted[0].start.col) } else { sorted[0].start };
    let (h, w) = if across {
        let h = if compact_across_rows { vis_rows.iter().map(RangeRef::height).fold(0u32, u32::saturating_add) } else { first.height() };
        (h, sorted.iter().map(RangeRef::width).fold(0u32, u32::saturating_add))
    } else {
        (sorted.iter().map(RangeRef::height).fold(0u32, u32::saturating_add), first.width())
    };
    let block = RangeRef::new(anchor, anchor.offset(i64::from(h) - 1, i64::from(w) - 1)?);
    let mut out = wb.clone();
    let dst = out.sheet_mut(sheet)?;
    dst.take_cells(block);
    dst.spill.retain(|c, _| !block.contains(*c));
    dst.spill_ranges.retain(|c, _| !block.contains(*c));
    dst.comments.retain(|c, _| !block.contains(*c));
    dst.hyperlinks.retain(|c, _| !block.contains(*c));
    super::super::data::remove_validation_cells(&mut dst.validations, &[block]);
    dst.merges.retain(|m| !m.intersects(&block));
    if across {
        dst.cols.retain(|c, _| !(block.start.col..=block.end.col).contains(c));
        if compact_across_rows {
            dst.rows.retain(|r, _| !(block.start.row..=block.end.row).contains(r));
        }
    } else {
        dst.rows.retain(|r, _| !(block.start.row..=block.end.row).contains(r));
    }
    let (grid, packed_area_shifts) = PackedGrid::build(&sorted, &vis_rows, anchor, across, hidden);
    for &(rect, dr, dc) in &packed_area_shifts {
        for (c, _) in src.cells.iter_range(rect) {
            if let Some(to) = c.offset(dr, dc) {
                copy_cell_value(src, dst, c, to);
            }
        }
    }
    for c in src.spill.keys().copied() {
        if let Some(to) = grid.move_cell(c) {
            copy_cell_value(src, dst, c, to);
        }
    }
    for (c, link) in &src.hyperlinks {
        if let Some(to) = grid.move_cell(*c) {
            dst.hyperlinks.insert(to, link.clone());
        }
    }
    let packed_rules = pack_validations(src, &grid);
    for (c, comment) in &src.comments {
        if let Some(to) = grid.move_cell(*c) {
            dst.comments.insert(to, comment.clone());
        }
    }
    for m in &src.merges {
        if let Some(moved) = grid.move_contained_range(m) {
            dst.merges.push(moved);
        }
    }
    let metrics_hidden = if compact_across_rows { hidden } else { &Default::default() };
    pack_line_metrics(src, dst, &sorted, block, across, metrics_hidden);
    dst.validations.extend(packed_rules);
    let chart_pack_shifts = pack_multi_area_charts(src, dst, raw_pairs, block.start, across, hidden);
    Some(PackedClipboard { wb: out, block, areas: sorted, chart_pack_shifts, packed_area_shifts })
}

pub(super) fn copy(s: &mut Session, p: &Json) -> Result<Json> {
    copy_impl(s, p, false)
}

pub(super) fn copy_markdown(s: &mut Session, p: &Json) -> Result<Json> {
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    let too_large = || EngineError::Other("The selection is too large to copy as Markdown.".into());
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    let [range] = ranges.as_slice() else {
        return Err(EngineError::Other("Select one range to copy as Markdown.".into()));
    };
    let wb = &s.doc()?.wb;
    let Some(sh) = wb.sheet(sheet) else { return Err(EngineError::NoDocument) };
    let range = trim_clipboard_range(sh, *range);
    if crate::display::clipboard_range(range) != range {
        return Err(too_large());
    }

    let mut text = String::new();
    let mut rows = (range.start.row..=range.end.row).filter(|&row| !sh.is_row_hidden(row));
    let Some(header) = rows.next() else {
        return Err(EngineError::Other("The selection has no visible rows to copy.".into()));
    };
    for row in std::iter::once(header).chain(rows) {
        text.push('|');
        for col in range.start.col..=range.end.col {
            text.push(' ');
            let cell = crate::display::cell_text(wb, sh, CellRef::new(row, col));
            write_markdown_cell(&mut text, &cell);
            text.push_str(" |");
            if text.len() > MAX_BYTES {
                return Err(too_large());
            }
        }
        text.push('\n');
        if row == header {
            text.push('|');
            for _ in range.start.col..=range.end.col {
                text.push_str(" --- |");
            }
            text.push('\n');
        }
    }
    if text.len() > MAX_BYTES {
        return Err(too_large());
    }
    Ok(json!({"range": range.a1(), "text": text}))
}

fn write_markdown_cell(out: &mut String, text: &str) {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\r' | '\n') {
            if c == '\r' {
                let _ = chars.next_if_eq(&'\n');
            }
            out.push_str("<br>");
        } else {
            // Cell text is literal, including characters Markdown would turn into inline markup.
            if matches!(c, '\\' | '|' | '*' | '_' | '`' | '~' | '[' | ']' | '<' | '>' | '&') {
                out.push('\\');
            }
            out.push(c);
        }
    }
}

pub(super) fn cut(s: &mut Session, p: &Json) -> Result<Json> {
    copy_impl(s, p, true)
}

pub(super) fn clear_clipboard(s: &mut Session, _: &Json) -> Result<Json> {
    s.clipboard = None;
    s.format_painter = None;
    ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    All,
    Formulas,
    Values,
    Formats,
    Comments,
    Validation,
    AllExceptBorders,
    ColumnWidths,
    FormulasAndNumberFormats,
    ValuesAndNumberFormats,
}

pub(super) fn paste(s: &mut Session, p: &Json) -> Result<Json> {
    // External text (from the system clipboard) when it differs from ours.
    if let Some(text) = str_param(p, "text")
        && s.clipboard.as_ref().is_none_or(|c| c.text.trim_end_matches(['\r', '\n']) != text.trim_end_matches(['\r', '\n']))
    {
        return paste_text(s, p, text);
    }
    if s.clipboard.is_none() {
        return Err(EngineError::Other("Nothing to paste.".into()));
    }
    paste_special(s, &json!({"what": "all", "at": p.get("at").cloned().unwrap_or(Json::Null)}))
}

/// Drag and drop (dragging the selection's border): moves `range` so its top-left cell lands on
/// `to`, as Cut and Paste would. Like Excel, it asks before replacing cells that hold data or show a
/// spilled value (other than the moved cells themselves); run it again with `overwrite: true` to replace them. A
/// refused or failed move leaves the clipboard as it was.
pub(super) fn range_move(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let to = cell_param_on(s, p, "to", sheet)?.ok_or_else(|| bad("range.move", "missing `to`"))?;
    let kept = s.clipboard.take();
    let moved = cut(s, p).and_then(|_| {
        let src = s.clipboard.as_ref().map(|c| c.range).unwrap_or_default();
        let dest = to.offset(i64::from(src.height()) - 1, i64::from(src.width()) - 1).map(|end| RangeRef::new(to, end));
        if bool_param(p, "overwrite") != Some(true)
            && let Some(dest) = dest
            && let Some(sh) = s.doc()?.wb.sheet(sheet)
            && (sh.cells.iter_range(dest).any(|(c, cell)| !src.contains(c) && cell.has_content())
                || sh.spill.range(dest.start..=dest.end).any(|(c, v)| dest.contains(*c) && !src.contains(*c) && *v != Value::Empty))
        {
            return Err(EngineError::Confirm("There's already data here. Do you want to replace it?".into()));
        }
        // On the range's sheet, which `paste` would leave to the active one. The selection
        // belongs to the active sheet: it follows the moved cells only when they are on it.
        let selection = s.doc()?.selection.clone();
        let pasted = paste_special(s, &json!({"what": "all", "at": to.a1(), "sheet": sheet}))?;
        if sheet != s.doc()?.wb.active_sheet() {
            s.doc_mut()?.selection = selection;
        }
        Ok(pasted)
    });
    if moved.is_err() {
        s.clipboard = kept;
    }
    moved
}

/// Apply a pasted link, or drop a stale automatic link while keeping explicit links.
pub(super) fn update_pasted_hyperlink(
    cx: &mut crate::cmd::Ctx<'_>,
    sheet: usize,
    at: CellRef,
    incoming: Option<Hyperlink>,
    cell: Option<&mut Cell>,
    inherits_style: bool,
) -> Result<()> {
    let sh = cx.wb.sheet(sheet).ok_or_else(|| EngineError::Other("no such sheet".into()))?;
    let existing = sh.hyperlinks.get(&at);
    if let Some(link) = incoming {
        if existing != Some(&link) {
            cx.require_cell_editable(sheet, at)?;
            cx.sheet_mut(sheet)?.hyperlinks.insert(at, link);
        }
    } else if existing.is_some_and(|link| {
        link.auto_pasted
            && !cell.as_ref().is_some_and(|next| {
                next.formula.is_none() && next.py.is_none() && matches!(&next.value, Value::Text(label) if label.as_ref() == link.target.as_str())
            })
    }) {
        cx.require_cell_editable(sheet, at)?;
        if inherits_style && let Some(next) = cell {
            let inherited = sh.inherited_style_id(at);
            next.style = crate::links::remove_hyperlink_style(&mut cx.wb, next.style, inherited);
        }
        cx.sheet_mut(sheet)?.hyperlinks.remove(&at);
    }
    Ok(())
}

fn apply_pasted_link_style(cx: &mut crate::cmd::Ctx<'_>, sheet: usize, at: CellRef, cell: &mut Cell) -> Result<()> {
    let style = crate::links::hyperlink_style(&mut cx.wb, cell.style);
    if style != cell.style {
        cx.require_cell_editable(sheet, at)?;
    }
    cell.style = style;
    Ok(())
}

fn paste_text(s: &mut Session, p: &Json, text: &str) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "at", sheet)?.unwrap_or(s.doc()?.selection.current().start);
    let rows: Vec<Vec<String>> = parse_tsv(text);
    let h = rows.len();
    let w = rows.iter().map(Vec::len).max().unwrap_or(0);
    // The HTML flavour, when the host passed it: the number behind each cell's shown text. Read
    // only as far as the text's own shape, so spans in the markup can't expand without bound.
    let html = str_param(p, "html").map(|html| crate::clip_html::table_cells(html, h, w)).unwrap_or_default();
    edit(s, |cx| {
        cx.entry = true;
        for (ri, row) in rows.iter().enumerate() {
            for (ci, v) in row.iter().enumerate() {
                let Some(c) = at.offset(ri as i64, ci as i64) else { continue };
                let mut cell = input_to_cell(v, sheet, c, &mut cx.wb).unwrap_or_else(|_| Some(Cell::value(Value::text(v.as_str()))));
                let existing = cx.wb.sheet(sheet).and_then(|sh| sh.hyperlinks.get(&c));
                let was_auto_pasted = existing.is_some_and(|link| link.auto_pasted);
                let may_auto_link = existing.is_none() || was_auto_pasted;
                let mut hyperlink = None;
                if let Some(cl) = cell.as_mut() {
                    numeric_from_html(cl, v, html.get(ri).and_then(|r| r.get(ci)), &mut cx.wb);
                    if may_auto_link
                        && h == 1
                        && w == 1
                        && text.trim_end_matches(['\r', '\n']) == v.as_str()
                        && matches!(&cl.value, Value::Text(value) if value.as_ref() == v.as_str())
                        && crate::links::is_pasted_web_address(v)
                    {
                        apply_pasted_link_style(cx, sheet, c, cl)?;
                        hyperlink = Some(Hyperlink { target: v.clone(), tooltip: None, external: true, auto_pasted: true });
                    }
                }
                update_pasted_hyperlink(cx, sheet, c, hyperlink, cell.as_mut(), true)?;
                let sh = cx.sheet_mut(sheet)?;
                match cell {
                    Some(cell) => sh.set_cell(c, cell),
                    None => {
                        sh.remove_cell(c);
                    }
                }
                cx.touch(sheet, c);
            }
        }
        if h > 0 && w > 0 {
            let end = at.offset_clamped(h as i64 - 1, w as i64 - 1);
            *cx.sel = crate::Selection { active: at, anchor: at, ranges: vec![RangeRef::new(at, end)] };
        }
        Ok(())
    })?;
    Ok(json!({"rows": h, "cols": w}))
}

/// A pasted cell that came out as text ("Rp10,000.00" isn't en-US input) becomes the number the
/// source recorded for it in its HTML, with a format that shows the same text when one can be
/// inferred and the cell has none. The HTML cell must show the same text as the tab-separated
/// field, so HTML that belongs to another copy (or a table laid out differently) changes nothing.
fn numeric_from_html(cell: &mut Cell, field: &str, html: Option<&crate::clip_html::HtmlCell>, wb: &mut gridcraft_model::Workbook) {
    let Some(hc) = html else { return };
    let Some(n) = hc.num else { return };
    if cell.formula.is_some() || !matches!(cell.value, Value::Text(_)) || wb.styles.get(cell.style).num_fmt.as_str() == "@" {
        return;
    }
    if crate::clip_html::normalized(&hc.text) != crate::clip_html::normalized(field) {
        return;
    }
    cell.value = Value::number(n);
    if wb.styles.get(cell.style).num_fmt.as_str() == "General"
        && let Some(code) = crate::clip_html::format_for(field, n)
    {
        cell.style = wb.styles.derive(cell.style, |s| s.num_fmt = gridcraft_model::NumFmt::new(&code));
    }
}

/// Tab-separated text with Excel-style quoting.
pub(crate) fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    // Text read again as unquoted, ahead of the rest of the input: a field that opened with a
    // quote but turned out not to be quoted.
    let mut replay: std::collections::VecDeque<char> = std::collections::VecDeque::new();
    // Text is replayed at most as much as the input is long; past that, quotes are text, so
    // hostile input full of fields that only look quoted reads in linear time.
    let mut replay_budget = text.len();
    let mut quoted = false;
    let mut at_start = true;
    // A quoted field's text as it stands in the input, for a field that turns out not to be one.
    let mut raw = String::new();
    loop {
        let c = match replay.pop_front().or_else(|| chars.next()) {
            Some(c) => c,
            // A quote that never closes: the field is its text as written.
            None if quoted => {
                quoted = false;
                field.clear();
                field.push('"');
                replay_budget = replay_budget.saturating_sub(raw.len());
                replay.extend(raw.chars().skip(1));
                raw.clear();
                continue;
            }
            None => break,
        };
        if quoted {
            raw.push(c);
            if c == '"' {
                let next = replay.front().copied().or_else(|| chars.peek().copied());
                if next == Some('"') {
                    field.push('"');
                    raw.push('"');
                    if replay.pop_front().is_none() {
                        chars.next();
                    }
                } else {
                    quoted = false;
                    // A field is quoted only when its closing quote ends it, as Excel reads it:
                    // `"hi" there` is that text, quotes included, and a tab or line break inside
                    // it still ends the cell, as if the leading quote weren't there.
                    if !matches!(next, None | Some('\t' | '\n' | '\r')) {
                        field.clear();
                        field.push('"');
                        replay_budget = replay_budget.saturating_sub(raw.len());
                        let rest: Vec<char> = std::mem::take(&mut raw).chars().skip(1).collect();
                        for ch in rest.into_iter().rev() {
                            replay.push_front(ch);
                        }
                    }
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if at_start && replay_budget > 0 => {
                quoted = true;
                at_start = false;
                raw = String::from('"');
            }
            '\t' => {
                row.push(std::mem::take(&mut field));
                at_start = true;
            }
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            _ => {
                field.push(c);
                at_start = false;
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}
