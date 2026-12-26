use super::clipboard::{What, update_pasted_hyperlink};
use super::{
    Cell, CellRef, EngineError, Formula, Json, RangeRef, Result, Session, StyleId, Value, bad, bool_param, cell_param_on, edit, json, str_param,
    target_sheet,
};

/// The most cells one tiled paste may write (tiles × block): the bound the fill commands put on
/// their writes, which repeat a block the same way.
pub(crate) const MAX_TILED_PASTE_CELLS: u64 = crate::fill::MAX_FILL_CELLS;

/// How many times a block `len` long fits exactly into `span`; `None` when it doesn't.
fn repeats(span: u32, len: u32) -> Option<u32> {
    (span.checked_rem(len)? == 0).then(|| span.checked_div(len)).flatten()
}

/// Refuses a tiled paste that would change more than [`MAX_TILED_PASTE_CELLS`] cells: the
/// `per_tile` cells each tile changes (every cell it writes and every cell its merged areas cover,
/// a cell that is both counted once), plus the `cleared` cells the destination already holds,
/// which a blank source cell clears or reformats. One bound for all of them, so written and merged
/// cells can't each take the whole bound. A paste that takes the block once is the copy's own size
/// and is not limited here.
fn check_tiled_size(tiles_r: u32, tiles_c: u32, per_tile: u64, cleared: u64) -> Result<()> {
    if u64::from(tiles_r).saturating_mul(u64::from(tiles_c)) <= 1 {
        return Ok(());
    }
    let changed = u64::from(tiles_r).checked_mul(u64::from(tiles_c)).and_then(|n| n.checked_mul(per_tile)).and_then(|n| n.checked_add(cleared));
    match changed {
        Some(n) if n <= MAX_TILED_PASTE_CELLS => Ok(()),
        _ => Err(EngineError::Other(format!(
            "The paste is too large: repeating the copied cells over this selection would change more than {MAX_TILED_PASTE_CELLS} cells, so nothing was pasted. Select a smaller area."
        ))),
    }
}

/// The destination coordinates inside `pasted` that hold something — a stored cell or a cell
/// picture. The tiled-paste bound counts these as the cells a blank source cell would clear.
/// A coordinate holding both a cell and a picture appears once: it is one destination, however
/// many maps hold it.
pub(super) fn held_coords<'a>(sh: &'a gridcraft_model::Sheet, pasted: RangeRef) -> impl Iterator<Item = CellRef> + 'a {
    sh.cells.iter_range(pasted).map(|(c, _)| c).chain(sh.cell_pictures.keys().copied().filter(move |c| pasted.contains(*c) && sh.cell(*c).is_none()))
}

#[cfg(test)]
thread_local! {
    /// Destination cells the tile loop of [`paste_special`] visited on this thread: tests count
    /// the work a tiled paste does instead of timing it.
    pub(super) static VISITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Ranges sorted by start row, then start column, answering "does any range
/// here intersect this one?" without scanning every candidate.
///
/// Rows first: the ranges are grouped by start row, and a tree holding each
/// group's largest end row finds the groups that start at or above the query's
/// last row and reach down to its first, skipping every other group. One tall
/// range therefore costs its own group only; a single window as tall as the
/// tallest range made every query walk every earlier start row.
///
/// Then columns: a wide tiled paste puts thousands of ranges on a single row.
/// Within a start-row group a binary search drops the ones starting past the
/// query's last column, and the group's running maximum end column stops the
/// backward scan once no earlier candidate can reach the query's first column.
pub(super) struct RangeIndex {
    sorted: Vec<RangeRef>,
    /// Per entry, the largest end column among its start-row group up to and
    /// including it.
    end_col_prefix_max: Vec<u32>,
    /// The start-row groups in order: the start row and the entries
    /// `sorted[first..end]`.
    groups: Vec<(u32, usize, usize)>,
    /// The largest end row of each group, as a binary max-tree whose leaves
    /// start at `leaves` (node `n` covers nodes `2n` and `2n + 1`; unused leaves
    /// hold 0 and lie past every group, so the search never reaches them).
    end_row_tree: Vec<u32>,
    leaves: usize,
}

impl RangeIndex {
    pub(super) fn new(mut ranges: Vec<RangeRef>) -> Self {
        ranges.sort_by_key(|r| (r.start.row, r.start.col));
        let mut end_col_prefix_max: Vec<u32> = Vec::with_capacity(ranges.len());
        let mut groups: Vec<(u32, usize, usize)> = Vec::new();
        let mut group_end_rows: Vec<u32> = Vec::new();
        for (i, r) in ranges.iter().enumerate() {
            match (groups.last_mut(), group_end_rows.last_mut(), end_col_prefix_max.last().copied()) {
                (Some(group), Some(end_row), Some(prev)) if group.0 == r.start.row => {
                    group.2 = i + 1;
                    *end_row = (*end_row).max(r.end.row);
                    end_col_prefix_max.push(prev.max(r.end.col));
                }
                _ => {
                    groups.push((r.start.row, i, i + 1));
                    group_end_rows.push(r.end.row);
                    end_col_prefix_max.push(r.end.col);
                }
            }
        }
        let leaves = groups.len().next_power_of_two();
        let mut end_row_tree = vec![0; leaves.saturating_mul(2)];
        for (slot, end_row) in end_row_tree.iter_mut().skip(leaves).zip(&group_end_rows) {
            *slot = *end_row;
        }
        for node in (1..leaves).rev() {
            let reach = end_row_tree.get(2 * node).copied().unwrap_or(0).max(end_row_tree.get(2 * node + 1).copied().unwrap_or(0));
            if let Some(slot) = end_row_tree.get_mut(node) {
                *slot = reach;
            }
        }
        RangeIndex { sorted: ranges, end_col_prefix_max, groups, end_row_tree, leaves }
    }

    fn any_intersects(&self, q: &RangeRef) -> bool {
        self.search(q).0
    }

    /// Whether any range intersects `q`, and how many start-row groups the
    /// search examined (the work the row tree is there to keep small).
    pub(super) fn search(&self, q: &RangeRef) -> (bool, usize) {
        let mut visited = 0;
        // Groups starting below the query's last row cannot reach it.
        let hi = self.groups.partition_point(|g| g.0 <= q.end.row);
        if hi == 0 {
            return (false, visited);
        }
        // Walk the tree, leftmost first, into the subtrees holding a group that
        // reaches the query's first row. The stack holds at most one pending
        // right sibling per level of the tree.
        let mut stack: Vec<(usize, usize, usize)> = Vec::with_capacity(usize::BITS as usize + 1);
        stack.push((1, 0, self.leaves));
        while let Some((node, first, end)) = stack.pop() {
            if first >= hi || self.end_row_tree.get(node).is_none_or(|&reach| reach < q.start.row) {
                continue;
            }
            if end - first > 1 {
                let mid = first + (end - first) / 2;
                stack.push((2 * node + 1, mid, end));
                stack.push((2 * node, first, mid));
                continue;
            }
            let Some(&(_, group_start, group_end)) = self.groups.get(first) else { continue };
            visited += 1;
            let Some(group) = self.sorted.get(group_start..group_end) else { continue };
            let col_hi = group_start + group.partition_point(|m| m.start.col <= q.end.col);
            let mut i = col_hi;
            while i > group_start {
                i -= 1;
                if self.end_col_prefix_max.get(i).is_none_or(|&reach| reach < q.start.col) {
                    break;
                }
                if self.sorted.get(i).is_some_and(|m| m.intersects(q)) {
                    return (true, visited);
                }
            }
        }
        (false, visited)
    }
}

/// Copy the block's merged areas to every tile of a tiled paste, at the same pitch as
/// the cell writes. A paste that takes the block once is a single tile at the anchor
/// itself. The source merges are collected once and the destination merges they
/// displace are dropped in one pass: rescanning the destination list for every tile
/// made a tall tiled paste unresponsive.
#[allow(clippy::too_many_arguments)]
fn copy_merges_tiled(
    cx: &mut crate::cmd::Ctx,
    dest_sheet: usize,
    src_sheet: &gridcraft_model::Sheet,
    src: RangeRef,
    at: CellRef,
    what: What,
    transpose: bool,
    tiles_r: u32,
    tiles_c: u32,
    pitch_h: u32,
    pitch_w: u32,
    skip_rows: &std::collections::BTreeSet<u32>,
) -> Result<()> {
    if !matches!(what, What::All | What::Formats) || transpose {
        return Ok(());
    }
    let src_merges: Vec<RangeRef> = src_sheet.merges.iter().filter(|merge| src.contains_range(merge)).copied().collect();
    if src_merges.is_empty() {
        return Ok(());
    }
    // A table can't hold merged cells (Excel removes the table on open), so a merge a
    // tile would land inside one is not copied; the cells are pasted there unmerged.
    let tables = RangeIndex::new(cx.wb.sheet(dest_sheet).map(|sh| sh.tables.iter().map(|t| t.range).collect()).unwrap_or_default());
    let mut moved: Vec<RangeRef> = Vec::new();
    for tr in 0..tiles_r {
        for tc in 0..tiles_c {
            let row = i64::from(tr).saturating_mul(i64::from(pitch_h));
            let col = i64::from(tc).saturating_mul(i64::from(pitch_w));
            let Some(anchor) = at.offset(row, col) else { continue };
            if skip_rows.contains(&anchor.row) {
                continue;
            }
            let row_offset = anchor.row as i64 - src.start.row as i64;
            let col_offset = anchor.col as i64 - src.start.col as i64;
            for merge in &src_merges {
                if let (Some(start), Some(end)) = (merge.start.offset(row_offset, col_offset), merge.end.offset(row_offset, col_offset)) {
                    let placed = RangeRef::new(start, end);
                    if !tables.any_intersects(&placed) {
                        moved.push(placed);
                    }
                }
            }
        }
    }
    if moved.is_empty() {
        return Ok(());
    }
    // Tile merges never overlap and each spans at most the block's height, so an
    // index by start row and column lets a destination merge check only the tiles
    // that can reach it — a repeat paste over an area already holding a tile's
    // worth of merges stays near-linear instead of existing × moved, on tall and
    // wide pastes alike.
    let moved_index = RangeIndex::new(moved.clone());
    // The rows a filter hides are left as they are, so a destination merge that reaches into one
    // can't be displaced: unmerging it would change the hidden row. Refused inside the edit, so
    // nothing the paste wrote so far is kept.
    if !skip_rows.is_empty()
        && cx
            .wb
            .sheet(dest_sheet)
            .is_some_and(|sh| sh.merges.iter().any(|m| skip_rows.range(m.start.row..=m.end.row).next().is_some() && moved_index.any_intersects(m)))
    {
        return Err(EngineError::Other(
            "The paste would unmerge cells in rows the filter hides, so nothing was pasted. Unmerge them or clear the filter first.".into(),
        ));
    }
    let sheet = cx.sheet_mut(dest_sheet)?;
    let mut removed: Vec<RangeRef> = Vec::new();
    sheet.merges.retain(|existing| {
        let displaced = moved_index.any_intersects(existing);
        if displaced {
            removed.push(*existing);
        }
        !displaced
    });
    sheet.merges.extend(moved.iter().copied());
    // A merged cell blocks a dynamic array's spill: spills over the areas whose merging
    // changed, and blocked ones that could reach them, are evaluated again, as in
    // format::merge. A displaced merge can cover cells the paste never wrote.
    let areas: Vec<RangeRef> = removed.iter().copied().chain(moved.iter().copied()).collect();
    let areas_index = RangeIndex::new(areas.clone());
    let mut touched: Vec<(usize, CellRef)> =
        sheet.spill_ranges.iter().filter(|(_, r)| areas_index.any_intersects(r)).map(|(anchor, _)| (dest_sheet, *anchor)).collect();
    if let Some(reach_end) = areas.iter().map(|a| a.end).reduce(|acc, e| CellRef::new(acc.row.max(e.row), acc.col.max(e.col))) {
        let reach = RangeRef::new(CellRef::new(0, 0), reach_end);
        touched.extend(
            sheet
                .cells
                .iter_range(reach)
                // A Python cell's result is blocked and unblocked like a formula's.
                .filter(|(_, x)| (x.formula.is_some() || x.py.is_some()) && x.value == gridcraft_core::Value::Error(gridcraft_core::CellError::Spill))
                .map(|(c, _)| (dest_sheet, c)),
        );
    }
    cx.changed.extend(touched);
    Ok(())
}

#[allow(clippy::cognitive_complexity)] // The command applies the selected paste mode in one atomic edit.
pub(super) fn paste_special(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(clip) = s.clipboard.clone() else { return Err(EngineError::Other("Nothing to paste.".into())) };
    let what = match str_param(p, "what").unwrap_or("all") {
        "all" => What::All,
        "formulas" => What::Formulas,
        "values" => What::Values,
        "formats" => What::Formats,
        "comments" | "notes" => What::Comments,
        "validation" => What::Validation,
        "allExceptBorders" => What::AllExceptBorders,
        "columnWidths" => What::ColumnWidths,
        "formulasAndNumberFormats" => What::FormulasAndNumberFormats,
        "valuesAndNumberFormats" => What::ValuesAndNumberFormats,
        other => return Err(bad("edit.pasteSpecial", format!("unknown `what`: {other}"))),
    };
    let op = str_param(p, "operation").unwrap_or("none").to_string();
    let skip_blanks = bool_param(p, "skipBlanks").unwrap_or(false);
    let transpose = bool_param(p, "transpose").unwrap_or(false);
    let link = bool_param(p, "link").unwrap_or(false);
    if link && !clip.areas.is_empty() {
        return Err(EngineError::Other("This action won't work on multiple selections.".into()));
    }
    let dest_sheet = target_sheet(s, p)?;
    let sel = s.doc()?.selection.current();
    let at = cell_param_on(s, p, "at", dest_sheet)?.unwrap_or(sel.start);
    // Whole columns or rows paste whole (the copy keeps only their used part as its text), so
    // what the destination columns hold further down is replaced too, as in Excel. The cells are
    // visited sparsely below, so this costs what the columns hold, not 1,048,576 rows.
    let whole = clip.areas.is_empty() && (clip.selected.is_full_cols() || clip.selected.is_full_rows()) && clip.selected.contains_range(&clip.range);
    let src = if whole { clip.selected } else { clip.range };
    let (h, w) = if transpose { (src.width(), src.height()) } else { (src.height(), src.width()) };
    // Tile the copy over a larger destination that is a multiple of its size. A selection
    // narrower than the copy but a multiple of its height takes it down every row, at the copy's
    // width (and a shorter one a multiple of its width across), as in Excel.
    let multiple = sel.height() % h == 0 && sel.width() % w == 0;
    let down = sel.width() < w && sel.height() > h && sel.height() % h == 0;
    let across = sel.height() < h && sel.width() > w && sel.width() % w == 0;
    // The cells the tiles cover: the selection itself, or for `down`/`across` the selection at the
    // copy's width/height, which can be much larger than what was selected.
    let area = if down {
        u64::from(sel.height()) * u64::from(w)
    } else if across {
        u64::from(h) * u64::from(sel.width())
    } else {
        sel.count()
    };
    // An explicit `at` and a single cell take the copy once. Whole columns repeat it across only
    // (each column gets it once, at the top, and stays blank below), whole rows down only; the
    // block repeats at the size it was copied, which `src` already is (`A:D` with data only in
    // A:B still repeats every 4 columns, and a copy of the whole sheet pasted over the whole
    // sheet lands once). `bounded` marks the modes whose size is refused past the write bound
    // below; `down`/`across` keep their covered-area gate and fall back to pasting once.
    let (tiles_r, tiles_c, bounded) = if cell_param_on(s, p, "at", dest_sheet)?.is_some() || sel.is_single() {
        (1, 1, false)
    } else if sel.is_full_cols() {
        repeats(sel.width(), w).map_or((1, 1, false), |tc| (1, tc, true))
    } else if sel.is_full_rows() {
        repeats(sel.height(), h).map_or((1, 1, false), |tr| (tr, 1, true))
    } else if multiple {
        (sel.height() / h, sel.width() / w, true)
    } else if (down || across) && area <= 4_000_000 {
        ((sel.height() / h).max(1), (sel.width() / w).max(1), false)
    } else {
        (1, 1, false)
    };
    // Refused before anything is written when the tiles would change too many cells. The bound
    // counts the copy's used part (`clip.range`) at every tile: the rest of whole copied columns or
    // rows is blank, and the cells are visited sparsely below. A blank source cell still clears what
    // the destination holds under it, so the cells held in the pasted area outside the used part of
    // every tile count too (only as far as the bound, so the count costs no more than the paste it
    // allows). A mid-grid tile is all used part, so this adds only for whole columns and rows.
    if bounded && u64::from(tiles_r).saturating_mul(u64::from(tiles_c)) > 1 {
        let (used_h, used_w) = if transpose { (clip.range.width(), clip.range.height()) } else { (clip.range.height(), clip.range.width()) };
        let visits_destination = !link && !matches!(what, What::Validation | What::ColumnWidths);
        let cleared = match s.doc()?.wb.sheet(dest_sheet) {
            Some(sh) if visits_destination => {
                let pasted = RangeRef::new(
                    at,
                    at.offset_clamped(i64::from(tiles_r).saturating_mul(i64::from(h)) - 1, i64::from(tiles_c).saturating_mul(i64::from(w)) - 1),
                );
                // Whether a destination cell lies under the copy's used part in its tile, where the
                // block's own count already covers it.
                let under_used = |d: CellRef| {
                    let lr = d.row.saturating_sub(at.row).checked_rem(h).unwrap_or(0);
                    let lc = d.col.saturating_sub(at.col).checked_rem(w).unwrap_or(0);
                    let (sr, sc) = if transpose { (lc, lr) } else { (lr, lc) };
                    clip.range.contains(CellRef::new(src.start.row.saturating_add(sr), src.start.col.saturating_add(sc)))
                };
                // With `skipBlanks`, the write loop leaves a destination cell alone when the source
                // cell that would land on it is blank — unless it carries a note in Comments or All
                // mode, which still pastes onto the destination cell.
                let src_sh = clip.wb.sheet(clip.sheet);
                let pastes_notes = matches!(what, What::Comments | What::All);
                let leaves_unchanged = |d: CellRef| {
                    if !skip_blanks {
                        return false;
                    }
                    let lr = d.row.saturating_sub(at.row).checked_rem(h).unwrap_or(0);
                    let lc = d.col.saturating_sub(at.col).checked_rem(w).unwrap_or(0);
                    let (sr, sc) = if transpose { (lc, lr) } else { (lr, lc) };
                    let sref = CellRef::new(src.start.row.saturating_add(sr), src.start.col.saturating_add(sc));
                    match src_sh {
                        Some(ssh) => {
                            !(pastes_notes && ssh.comments.contains_key(&sref))
                                && !ssh.cell_pictures.contains_key(&sref)
                                && ssh.value(sref).is_empty()
                                && ssh.cell(sref).is_none_or(|x| x.formula.is_none() && x.py.is_none())
                        }
                        None => true,
                    }
                };
                let limit = usize::try_from(MAX_TILED_PASTE_CELLS).unwrap_or(usize::MAX).saturating_add(1);
                held_coords(sh, pasted).filter(|d| !under_used(*d) && !leaves_unchanged(*d)).take(limit).count() as u64
            }
            _ => 0,
        };
        // The copy's merged areas travel to every tile (as `copy_merges_tiled` copies them), and a
        // merged cell changes whether or not anything is written to it.
        let src_sh = clip.wb.sheet(clip.sheet);
        let src_merges: Vec<RangeRef> = match src_sh {
            Some(ssh) if matches!(what, What::All | What::Formats) && !transpose => {
                ssh.merges.iter().filter(|m| src.contains_range(m)).copied().collect()
            }
            _ => Vec::new(),
        };
        let merged_cells = src_merges.iter().fold(0u64, |n, m| n.saturating_add(m.count()));
        // With `skipBlanks`, blank source cells write nothing unless they carry a note in
        // Comments or All mode, so the bounding used range overcounts in the same way: count the
        // copy's non-blank cells plus those note-only cells (the same rule as the write loop),
        // and among them the ones a merged area covers, which the merged count already holds.
        let (non_blank, non_blank_merged) = match src_sh {
            Some(ssh) if skip_blanks && !link => {
                let merges_index = RangeIndex::new(src_merges.clone());
                let held = ssh
                    .cells
                    .iter_range(clip.range)
                    .filter(|(c, cell)| ssh.cell_pictures.contains_key(c) || !ssh.value(*c).is_empty() || cell.formula.is_some() || cell.py.is_some())
                    .map(|(c, _)| c);
                let pics = ssh.cell_pictures.keys().copied().filter(|c| clip.range.contains(*c) && ssh.cell(*c).is_none());
                // Spilled results hold no cell of their own, so the scan above misses
                // them, but the write loop visits them (its offsets include the spill
                // keys) and writes them, since `value` reads the spill. Count the ones
                // inside the copy whose value is not blank, the write loop's own rule;
                // a spill key with a stored cell was already counted above.
                let spills = ssh.spill.iter().filter(|(c, v)| clip.range.contains(**c) && ssh.cell(**c).is_none() && !v.is_empty()).map(|(c, _)| *c);
                // In Comments and All modes, a note on an otherwise blank cell still pastes onto
                // the destination, so count those note-only cells too (notes on non-blank cells
                // were already counted above).
                let notes = matches!(what, What::Comments | What::All).then(|| {
                    ssh.comments.keys().copied().filter(|c| {
                        src.contains(*c)
                            && !ssh.cell_pictures.contains_key(c)
                            && ssh.value(*c).is_empty()
                            && ssh.cell(*c).is_none_or(|x| x.formula.is_none() && x.py.is_none())
                    })
                });
                held.chain(pics).chain(spills).chain(notes.into_iter().flatten()).fold((0u64, 0u64), |(n, in_merge), c| {
                    (n.saturating_add(1), in_merge.saturating_add(u64::from(merges_index.any_intersects(&RangeRef::new(c, c)))))
                })
            }
            _ => (0, 0),
        };
        let per_tile = if non_blank > 0 {
            non_blank.saturating_add(merged_cells.saturating_sub(non_blank_merged))
        } else {
            // Without `skipBlanks` every tile writes the copy's used part. With it and nothing
            // to write, the tile loops still walk every tile, so the traversal itself is the
            // work: bound it by the copied area at every tile, as the check did before the
            // non-blank count, instead of letting an empty paste walk a whole-sheet
            // selection. A merged area inside the used part is already in its count.
            let used = clip.range;
            let outside_used =
                src_merges.iter().fold(0u64, |n, m| n.saturating_add(m.count().saturating_sub(m.intersection(&used).map_or(0, |x| x.count()))));
            u64::from(used_h).saturating_mul(u64::from(used_w)).saturating_add(outside_used)
        };
        check_tiled_size(tiles_r, tiles_c, per_tile, cleared)?;
    }
    let tiled = u64::from(tiles_r).saturating_mul(u64::from(tiles_c)) > 1;
    // A single cell or row repeated down a filtered selection skips the rows the filter hides; a
    // taller block is pasted straight down, hidden rows included, as in Excel.
    let skip_rows = match s.doc()?.wb.sheet(dest_sheet) {
        Some(sh) if tiled && h == 1 => super::filtered_rows(sh, sel),
        _ => Default::default(),
    };
    // Excel refuses a paste that would run off the sheet (whole columns pasted below row 1, whole
    // rows right of column A, a whole column transposed) instead of pasting part of it. Checked
    // before anything is written, so a cut that overflows the grid loses nothing.
    if at.offset(i64::from(tiles_r) * i64::from(h) - 1, i64::from(tiles_c) * i64::from(w) - 1).is_none() {
        return Err(EngineError::Other("The copied cells don't fit here: paste them where the whole copied area fits on the sheet.".into()));
    }
    // Paste Link writes a formula into every cell, blank ones included, so it is the one paste
    // whose work grows with the area rather than with what the source holds.
    let link_src = clip.range;
    if link && link_src.count().saturating_mul(u64::from(tiles_r) * u64::from(tiles_c)) > MAX_PASTE_LINK_CELLS {
        return Err(EngineError::Other("Too many cells to paste as links at once.".into()));
    }
    let same_doc = s.doc()?.uid == clip.doc_uid;
    // A cut in this workbook moves its cells: the source is emptied before the destination is
    // written. As in Excel, it moves only as a plain Paste onto one cell or an area of its own size
    // and shape. Every other way (a Paste Special option, tiling over a larger or differently shaped
    // area, a row the filter hides) would write the cut cells somewhere other than one place, or not
    // at all, after their source was gone, so it is refused here, before anything changes, and the
    // cut stays pending.
    let cut_move = clip.cut && same_doc;
    if cut_move {
        let plain = what == What::All && !link && !skip_blanks && !transpose && op == "none";
        if !plain {
            return Err(EngineError::Other("Cut cells can only be pasted with Paste. To use Paste Special, copy them instead.".into()));
        }
        let anchored = cell_param_on(s, p, "at", dest_sheet)?.is_some() || sel.is_single();
        if !anchored && (sel.height() != h || sel.width() != w) {
            return Err(EngineError::Other(
                "The cut cells and the paste area aren't the same size and shape: select one cell, or an area the size of the cut cells.".into(),
            ));
        }
        // The rows the cut itself would land on, whatever the paste would skip: an anchored or
        // taller block is pasted straight down, so `skip_rows` (which only a tiled single row uses)
        // can't tell whether it would write into a hidden row.
        if let Some(end) = at.offset(i64::from(h) - 1, i64::from(w) - 1) {
            let dest = RangeRef::new(at, end);
            if s.doc()?.wb.sheet(dest_sheet).is_some_and(|sh| !super::filtered_rows(sh, dest).is_empty()) {
                return Err(EngineError::Other("The cut area can't be pasted into rows the filter hides.".into()));
            }
        }
    }
    let src_wb = clip.wb.clone();
    let Some(src_sheet) = src_wb.sheet(clip.sheet) else { return Err(EngineError::Other("The copied sheet no longer exists.".into())) };
    // Tabs moved, inserted or deleted since the copy change the source's index, so a cut takes its
    // cells from, and a link names, the sheet found by identity, never whatever sits at the old
    // index (#3867).
    let live_src = if same_doc { clip.live_sheet(&s.doc()?.wb) } else { None };
    if cut_move && live_src.is_none() {
        return Err(EngineError::Other("The cut cells' sheet no longer exists.".into()));
    }
    let src_index = live_src.unwrap_or(clip.sheet);
    let src_sheet_name = live_src.and_then(|i| s.doc().ok()?.wb.sheet(i).map(|sh| sh.name.clone())).unwrap_or_else(|| src_sheet.name.clone());
    // A cut moves its block as it is, as Excel's does: it can't be transposed, tiled over a
    // larger selection or pasted skipping blanks (the move's references, rules and arrays follow
    // the whole block unturned, and its rules replace the destination's under every cell).
    if cut_move && (transpose || skip_blanks || tiles_r > 1 || tiles_c > 1) {
        return Err(EngineError::Other("The cut area can only be pasted as it is: paste it without Transpose or Skip Blanks, into one cell.".into()));
    }
    // Notes on a protected sheet are locked: refuse the paste that would add or replace one.
    let notes_locked = crate::cmd::insert::links::check_notes_unlocked(s, dest_sheet).is_err();
    // Only a plain Paste All replaces the destination's notes and hyperlinks: Paste Link and a
    // paste with an operation keep them, as they keep the cell's format.
    let replace_notes = what == What::All && !link && op == "none";
    let unlocked = s.doc()?.unlocked_ranges.clone();
    edit(s, |cx| {
        // Notes and column widths write no cell, formats and validation none unless linked (a linked
        // paste writes a formula into every cell): only the rest is an entry that grows a table.
        let writes_content = !(matches!(what, What::Comments | What::ColumnWidths) || (!link && matches!(what, What::Formats | What::Validation)));
        cx.entry = writes_content;
        // Styles from another workbook must be re-interned.
        let dest_name = cx.wb.sheet(dest_sheet).map(|sh| sh.name.clone()).unwrap_or_default();
        let mut style_map = std::collections::HashMap::new();
        let mut map_style = |id: StyleId, wb: &mut gridcraft_model::Workbook| -> StyleId {
            if same_doc {
                return id;
            }
            *style_map.entry(id).or_insert_with(|| wb.styles.intern(src_wb.styles.get(id).clone()))
        };
        let mut moved_formulas = std::collections::BTreeMap::new();
        let mut moved_pictures = std::collections::BTreeMap::new();
        // A cut moves the rules its cells hold now, not the clipboard's: rules cleared or added
        // since the cut would otherwise come back or be lost.
        let live_source = if cut_move { cx.wb.sheet(src_index).cloned() } else { None };
        if cut_move {
            // Remove the source first (contents and formats), and fix references to it.
            let source = cx.sheet_mut(src_index)?;
            moved_pictures = source.cell_pictures.iter().filter(|(c, _)| src.contains(**c)).map(|(c, p)| (*c, p.clone())).collect();
            let taken = source.take_cells(src);
            // Notes, hyperlinks and merged areas sit beside the cells, and a cut takes them
            // with the block: the destination is written from the clipboard snapshot taken
            // before the cut, so removing them here loses nothing and leaves the old place
            // clean instead of leaving one merged block and one note behind.
            source.comments.retain(|c, _| !src.contains(*c));
            source.hyperlinks.retain(|c, _| !src.contains(*c));
            source.merges.retain(|m| !src.contains_range(m));
            for (c, _) in &taken {
                cx.touch(src_index, *c);
            }
            moved_formulas = taken.into_iter().collect();
        }
        // Under Skip Blanks a blank source cell writes nothing: the loop below skips it.
        let blank_source = |sc: CellRef| {
            let cell = if cut_move { moved_formulas.get(&sc) } else { src_sheet.cell(sc) };
            let picture = if cut_move { moved_pictures.contains_key(&sc) } else { src_sheet.cell_pictures.contains_key(&sc) };
            !picture && src_sheet.value(sc).is_empty() && cell.is_none_or(|x| x.formula.is_none() && x.py.is_none())
        };
        // The cells of the copied block that hold something (or that a link reads), as offsets
        // inside it. Blank source cells matter only where the destination holds something.
        let source_offsets: std::collections::BTreeSet<(u32, u32)> = if link {
            (0..link_src.height()).flat_map(|r| (0..link_src.width()).map(move |c| (r, c))).collect()
        } else {
            let offset = |c: CellRef| (c.row - src.start.row, c.col - src.start.col);
            let mut held: std::collections::BTreeSet<(u32, u32)> = src_sheet.cells.iter_range(src).map(|(c, _)| offset(c)).collect();
            let side =
                src_sheet.spill.keys().chain(src_sheet.cell_pictures.keys()).chain(src_sheet.comments.keys()).chain(src_sheet.hyperlinks.keys());
            held.extend(side.chain(moved_formulas.keys()).chain(moved_pictures.keys()).filter(|c| src.contains(**c)).map(|c| offset(*c)));
            // Under Skip Blanks a blank cell writes nothing unless it carries a note in Comments
            // or All mode, so all other blanks (such as formatted empty cells) stay out of the
            // visit: every tile then walks only the cells the size check counted, not the whole
            // copied block, which can be a thousand formatted blanks around one value.
            if skip_blanks {
                let pastes_notes = matches!(what, What::Comments | What::All);
                held.retain(|&(r, c)| {
                    let sc = CellRef::new(src.start.row + r, src.start.col + c);
                    !blank_source(sc) || (pastes_notes && src_sheet.comments.contains_key(&sc))
                });
            }
            held
        };
        let skip_cells = matches!(what, What::Validation | What::ColumnWidths);
        // A blank source cell clears (or reformats) a destination cell that holds something, so
        // those cells join the visit. One scan of the whole pasted area sorts them by tile. Under
        // Skip Blanks a blank source cell writes nothing, so they stay out: the size check doesn't
        // count them, and scanning them would cost what the destination holds.
        let mut dest_held: std::collections::BTreeMap<(u32, u32), Vec<(u32, u32)>> = Default::default();
        if !link && !skip_cells && !skip_blanks {
            let pasted = RangeRef::new(at, at.offset_clamped(i64::from(tiles_r * h) - 1, i64::from(tiles_c * w) - 1));
            let held = cx.wb.sheet(dest_sheet).into_iter().flat_map(|sh| {
                // A cell holding only a note or hyperlink joins the visit only when the paste
                // replaces those; otherwise a blank source would write into it (an operation
                // turns empty plus empty into 0).
                let notes = replace_notes.then(|| sh.comments.keys().chain(sh.hyperlinks.keys())).into_iter().flatten();
                sh.cells
                    .iter_range(pasted)
                    .map(|(c, _)| c)
                    .chain(sh.cell_pictures.keys().copied().filter(|c| pasted.contains(*c)))
                    .chain(notes.copied().filter(|c| pasted.contains(*c)))
            });
            for d in held.collect::<Vec<_>>() {
                let (dr, dc) = (d.row - at.row, d.col - at.col);
                let local = (dr % h, dc % w);
                dest_held.entry((dr / h, dc / w)).or_default().push(if transpose { (local.1, local.0) } else { local });
            }
        }
        let no_cells = std::collections::BTreeSet::new();
        for tr in 0..tiles_r {
            for tc in 0..tiles_c {
                let merged;
                let offsets = match dest_held.get(&(tr, tc)) {
                    Some(extra) => {
                        merged = source_offsets.iter().chain(extra).copied().collect::<std::collections::BTreeSet<_>>();
                        &merged
                    }
                    None if skip_cells => &no_cells,
                    None => &source_offsets,
                };
                for &(r, c) in offsets {
                    #[cfg(test)]
                    VISITED.with(|n| n.set(n.get() + 1));
                    let sc = CellRef::new(src.start.row + r, src.start.col + c);
                    let (dr, dc) = if transpose { (c, r) } else { (r, c) };
                    let Some(dest) = at.offset((tr * h + dr) as i64, (tc * w + dc) as i64) else { continue };
                    if skip_rows.contains(&dest.row) {
                        continue;
                    }
                    let src_cell = if cut_move { moved_formulas.get(&sc).cloned() } else { src_sheet.cell(sc).cloned() };
                    let src_val = src_sheet.value(sc);
                    let src_picture = if cut_move { moved_pictures.get(&sc) } else { src_sheet.cell_pictures.get(&sc) }.cloned();
                    if skip_blanks && blank_source(sc) {
                        // A note on an otherwise blank cell still pastes in Comments and All modes,
                        // while leaving the destination cell's value and formula untouched.
                        if matches!(what, What::Comments | What::All)
                            && let Some(cm) = src_sheet.comments.get(&sc).cloned()
                        {
                            if notes_locked {
                                return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
                            }
                            cx.sheet_mut(dest_sheet)?.comments.insert(dest, cm);
                            cx.touch(dest_sheet, dest);
                        }
                        continue;
                    }
                    let old = cx.wb.sheet(dest_sheet).and_then(|sh| sh.cell(dest)).cloned().unwrap_or_default();
                    let old_picture = cx.wb.sheet(dest_sheet).and_then(|sh| sh.cell_pictures.get(&dest)).cloned();
                    let mut new_picture = old_picture.clone();
                    let mut new = old.clone();
                    let shift = |cell: &Cell| -> Option<std::sync::Arc<Formula>> {
                        let f = cell.formula.as_ref()?;
                        let e = f.expr()?;
                        if cut_move {
                            // A moved formula still reads cells on its original sheet. Qualify
                            // those references before the workbook-wide move adjustment below.
                            let e = if dest_sheet != src_index {
                                e.map(&mut |x| match x {
                                    gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                                        r.sheet = gridcraft_formula::SheetSel::Named(src_sheet_name.clone());
                                        gridcraft_formula::Expr::Ref(r)
                                    }
                                    other => other,
                                })
                            } else {
                                e
                            };
                            let mut moved = Formula::from_expr(e);
                            // The array range moves with its formula.
                            let (dr, dc) = (dest.row as i64 - sc.row as i64, dest.col as i64 - sc.col as i64);
                            moved.array = f.array.and_then(|a| Some(RangeRef::new(a.start.offset(dr, dc)?, a.end.offset(dr, dc)?)));
                            moved.dynamic = f.dynamic;
                            return Some(std::sync::Arc::new(moved));
                        }
                        let moved = if transpose {
                            // A transposed paste turns the references instead of shifting them (#2450).
                            gridcraft_formula::adjust::transpose_relative(e, sc, dest)
                        } else {
                            gridcraft_formula::adjust::shift_relative(e, dest.row as i64 - sc.row as i64, dest.col as i64 - sc.col as i64)
                        };
                        Some(std::sync::Arc::new(Formula { dynamic: f.dynamic, ..Formula::from_expr(moved) }))
                    };
                    let moved_py = |cell: &Cell| -> Result<Option<std::sync::Arc<gridcraft_model::PyCode>>> {
                        let Some(py) = cell.py.clone() else { return Ok(None) };
                        if !cut_move || dest_sheet == src_index {
                            return Ok(Some(py));
                        }
                        let qualified = gridcraft_model::python::rewrite_xl(&py.code, |reference| {
                            let e = gridcraft_formula::parse(reference).ok()?.map(&mut |x| match x {
                                gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                                    r.sheet = gridcraft_formula::SheetSel::Named(src_sheet_name.clone());
                                    gridcraft_formula::Expr::Ref(r)
                                }
                                other => other,
                            });
                            Some(gridcraft_formula::print(&e))
                        });
                        Ok(Some(match qualified {
                            Some(code) => {
                                let moved = gridcraft_model::PyCode { code, ..(*py).clone() };
                                check_python_fits(&moved, &dest_name, dest)?;
                                std::sync::Arc::new(moved)
                            }
                            None => py,
                        }))
                    };
                    if link {
                        let sheet_prefix = if live_src == Some(dest_sheet) {
                            String::new()
                        } else {
                            format!("{}!", gridcraft_formula::quote_sheet(&src_sheet_name))
                        };
                        new.formula = Some(std::sync::Arc::new(Formula::new(&format!("={sheet_prefix}{}", sc.a1()))));
                        new.value = Value::Empty;
                        new.py = None;
                        new_picture = None;
                    } else {
                        let sc_cell = src_cell.clone().unwrap_or_default();
                        match what {
                            What::All | What::AllExceptBorders => {
                                new_picture = src_picture.clone();
                                new.formula = shift(&sc_cell);
                                new.value = if new.formula.is_some() { Value::Empty } else { sc_cell.value.clone() };
                                new.py = moved_py(&sc_cell)?;
                                let st = map_style(sc_cell.style, &mut cx.wb);
                                new.style = if what == What::AllExceptBorders {
                                    let borders = cx.wb.styles.get(old.style).borders;
                                    cx.wb.styles.derive(st, |s| s.borders = borders)
                                } else {
                                    st
                                };
                            }
                            What::Formulas | What::FormulasAndNumberFormats => {
                                new_picture = src_picture.clone();
                                new.formula = shift(&sc_cell);
                                new.value = if new.formula.is_some() { Value::Empty } else { sc_cell.value.clone() };
                                new.py = moved_py(&sc_cell)?;
                                if what == What::FormulasAndNumberFormats {
                                    let nf = src_wb.styles.get(sc_cell.style).num_fmt.clone();
                                    new.style = cx.wb.styles.derive(old.style, |s| s.num_fmt = nf);
                                }
                            }
                            What::Values | What::ValuesAndNumberFormats => {
                                new_picture = src_picture.clone();
                                new.formula = None;
                                new.py = None;
                                new.value = src_val.clone();
                                if what == What::ValuesAndNumberFormats {
                                    let nf = src_wb.styles.get(sc_cell.style).num_fmt.clone();
                                    new.style = cx.wb.styles.derive(old.style, |s| s.num_fmt = nf);
                                }
                            }
                            What::Formats => new.style = map_style(sc_cell.style, &mut cx.wb),
                            What::Comments | What::Validation | What::ColumnWidths => {}
                        }
                        // Operations combine numbers with what is already there.
                        if op != "none"
                            && matches!(what, What::All | What::Values | What::ValuesAndNumberFormats | What::Formulas)
                            && new.formula.is_none()
                            && new.py.is_none()
                        {
                            if old_picture.is_some() || new_picture.is_some() {
                                new_picture = None;
                                new.value = Value::Error(gridcraft_core::CellError::Value);
                            }
                            let a = old.value.clone();
                            let b = new.value.clone();
                            // Numbers stored as text take part (multiplying by 1 turns them into
                            // numbers); other text and errors stay as they are.
                            if let (Ok(x), Ok(y)) = (a.to_number(), b.to_number())
                                && (a.is_number() || a.is_empty() || a.is_text())
                                && (b.is_number() || b.is_empty())
                            {
                                new.value = match op.as_str() {
                                    "add" => Value::number(x + y),
                                    "subtract" => Value::number(x - y),
                                    "multiply" => Value::number(x * y),
                                    "divide" => {
                                        if y == 0.0 {
                                            Value::Error(gridcraft_core::CellError::Div0)
                                        } else {
                                            Value::number(x / y)
                                        }
                                    }
                                    _ => b.clone(),
                                };
                            } else if (a.is_text() || a.is_error()) && (b.is_number() || b.is_empty()) {
                                new.value = a;
                            }
                            // A formula already there is kept and combined with the pasted number.
                            if let Some(f) = &old.formula
                                && let Ok(y) = b.to_number()
                                && (b.is_number() || b.is_empty())
                                && let Some(sym) = match op.as_str() {
                                    "add" => Some('+'),
                                    "subtract" => Some('-'),
                                    "multiply" => Some('*'),
                                    "divide" => Some('/'),
                                    _ => None,
                                }
                            {
                                let text = format!("=({}){sym}{}", f.text, gridcraft_core::number_to_text(y));
                                new.formula = Some(std::sync::Arc::new(Formula::new(&text)));
                                new.value = Value::Empty;
                            }
                        }
                    }
                    let hyperlink = if what == What::All { src_sheet.hyperlinks.get(&sc).cloned() } else { None };
                    let src_note = src_sheet.comments.get(&sc).cloned();
                    // The protection check after the edit compares cell contents only, so removing
                    // a locked cell's note or link is refused here, as Clear does.
                    if replace_notes
                        && let Some(sh) = cx.wb.sheet(dest_sheet)
                        && sh.is_protected()
                        && ((src_note.is_none() && sh.comments.contains_key(&dest)) || (hyperlink.is_none() && sh.hyperlinks.contains_key(&dest)))
                        && cx.wb.styles.get(sh.style_id(dest)).protection.locked
                        && let Some(m) = super::locked_cell_error(sh, dest, &unlocked)
                    {
                        return Err(EngineError::Other(m));
                    }
                    if hyperlink.is_some() || writes_content {
                        let inherits_style = !matches!(what, What::All | What::AllExceptBorders);
                        update_pasted_hyperlink(cx, dest_sheet, dest, hyperlink.clone(), Some(&mut new), inherits_style)?;
                    }
                    if what == What::Comments && notes_locked && src_note.is_some() {
                        return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
                    }
                    let sh = cx.sheet_mut(dest_sheet)?;
                    if replace_notes && hyperlink.is_none() {
                        sh.hyperlinks.remove(&dest);
                    }
                    if matches!(what, What::All | What::Comments) {
                        match src_note {
                            Some(comment) => {
                                sh.comments.insert(dest, comment);
                            }
                            None if replace_notes => {
                                sh.comments.remove(&dest);
                            }
                            None => {}
                        }
                    }
                    if what != What::Comments {
                        sh.set_cell(dest, new);
                    }
                    if let Some(picture) = new_picture {
                        sh.cell_pictures.insert(dest, picture);
                    }
                    cx.touch(dest_sheet, dest);
                }
            }
        }
        let pasted = RangeRef::new(at, at.offset_clamped(i64::from(tiles_r * h) - 1, i64::from(tiles_c * w) - 1));
        // A cut takes its rules along itself (`move_cut_rules`, below).
        if !link && !cut_move && matches!(what, What::All | What::AllExceptBorders | What::Validation) {
            paste_validations(cx, src_sheet, src, dest_sheet, pasted, PasteMode { transpose, skip_blanks, skip_rows: &skip_rows })?;
        }
        if what == What::ColumnWidths {
            // Each pasted column takes the width of the column copied to it (transposed, the
            // copied rows land in columns and all take the last copied column's width).
            let cols = cx.sheet_mut(dest_sheet)?;
            for dc in 0..pasted.width() {
                let info = if transpose {
                    (0..src.width()).rev().find_map(|c| src_sheet.cols.get(&(src.start.col + c)).copied())
                } else {
                    src_sheet.cols.get(&(src.start.col + dc % w)).copied()
                };
                if let Some(info) = info {
                    cols.cols.insert(pasted.start.col + dc, info);
                }
            }
        }
        // Merged areas inside the copied block travel with it, at every tile.
        copy_merges_tiled(cx, dest_sheet, src_sheet, src, at, what, transpose, tiles_r, tiles_c, h, w, &skip_rows)?;
        if let Some(live) = &live_source {
            move_cut_rules(cx, live, (src_index, dest_sheet), src, at)?;
            // References elsewhere to the moved block now point to its new place.
            let e = if dest_sheet == src_index {
                gridcraft_formula::adjust::Edit::Move { from: src, to_row: at.row, to_col: at.col }
            } else {
                gridcraft_formula::adjust::Edit::MoveToSheet { from: src, to_sheet: dest_name.clone(), to_row: at.row, to_col: at.col }
            };
            rewrite_all_formulas(&mut cx.wb, &src_sheet_name, &e)?;
            cx.structural = true;
        }
        // A tiled paste keeps the selection it filled (whole columns stay whole columns); one
        // pasted block is selected on its own. A `down`/`across` paste fills the area at the
        // copy's width/height, which is not the selection, so that area is what stays selected.
        let selected = if tiled && !(down || across) { sel } else { pasted };
        *cx.sel = crate::Selection { active: at, anchor: at, ranges: vec![selected] };
        Ok(())
    })?;
    // Formulas and validation from an untrusted file leave the destination untrusted; plain values,
    // formats (cell styles and merged areas, no conditional formats), column widths and notes
    // carry nothing active. A linked paste writes a formula into every cell whatever `what` says,
    // except for column widths and notes, which write no cells at all.
    let passive =
        matches!(what, What::ColumnWidths | What::Comments) || (!link && matches!(what, What::Formats | What::Values | What::ValuesAndNumberFormats));
    if !same_doc && !passive {
        let d = s.doc_mut()?;
        d.trust = d.trust.receive(clip.trust);
    }
    if cut_move {
        s.clipboard = None;
    }
    Ok(json!({"pasted": s.doc()?.selection.a1()}))
}

/// Most cells one Paste Link writes (it writes a formula into every cell of the copied area,
/// blank ones included).
const MAX_PASTE_LINK_CELLS: u64 = 1_048_576;
/// Most validation ranges one paste adds (a rule covering part of a small block tiled over a huge
/// selection makes one range per tile).
const MAX_PASTE_VALIDATION_RANGES: usize = 100_000;

/// How a validation paste lays the rules out: transposed or not, keeping the destination's rule under
/// blank source cells, and leaving the rows a filter hides as they are.
#[derive(Clone, Copy)]
struct PasteMode<'a> {
    transpose: bool,
    skip_blanks: bool,
    skip_rows: &'a std::collections::BTreeSet<u32>,
}

/// `range` less the rows in `skip`: the runs of rows between them, as ranges of its columns.
fn without_rows(range: RangeRef, skip: &std::collections::BTreeSet<u32>) -> Vec<RangeRef> {
    let mut out = Vec::new();
    let mut next = range.start.row;
    for &row in skip.range(range.start.row..=range.end.row) {
        if row > next {
            out.push(RangeRef::new(CellRef::new(next, range.start.col), CellRef::new(row - 1, range.end.col)));
        }
        next = row + 1;
    }
    if next <= range.end.row {
        out.push(RangeRef::new(CellRef::new(next, range.start.col), CellRef::new(range.end.row, range.end.col)));
    }
    out
}

/// Pasting validation works on ranges, as Excel stores it: the pasted rectangle is cut out of the
/// destination's rules (cells whose source had no rule end up with none), then each source rule
/// that covers part of the copied block `src` comes along as one rule over the translated parts.
/// `size` is one tile's (height, width) at the destination; `pasted` is all the tiles together.
fn paste_validations(
    cx: &mut crate::cmd::Ctx<'_>,
    src_sheet: &gridcraft_model::Sheet,
    src: RangeRef,
    dest_sheet: usize,
    pasted: RangeRef,
    mode: PasteMode<'_>,
) -> Result<()> {
    let PasteMode { transpose, skip_blanks, skip_rows } = mode;
    let (h, w) = if transpose { (src.width(), src.height()) } else { (src.height(), src.width()) };
    let (tiles_r, tiles_c) = (pasted.height() / h.max(1), pasted.width() / w.max(1));
    let mut rules = Vec::new();
    // Under Skip Blanks the destination keeps its rule below a blank source cell that has none, so
    // only the destination of cells that hold something (and of the rules) is cleared. Nothing is
    // collected when no destination rule is under the paste.
    let mut cleared: Vec<RangeRef> = Vec::new();
    let dest_rules =
        cx.wb.sheet(dest_sheet).is_some_and(|sh| sh.validations.iter().any(|dv| dv.ranges.iter().any(|r| r.intersection(&pasted).is_some())));
    if skip_blanks && dest_rules {
        let mut cells = Vec::new();
        for (sc, cell) in src_sheet.cells.iter_range(src) {
            if cell.formula.is_none() && cell.py.is_none() && src_sheet.value(sc).is_empty() {
                continue;
            }
            let (r, c) = (sc.row - src.start.row, sc.col - src.start.col);
            let (r, c) = if transpose { (c, r) } else { (r, c) };
            for tr in 0..tiles_r {
                for tc in 0..tiles_c {
                    if let Some(d) = pasted.start.offset(i64::from(tr * h + r), i64::from(tc * w + c))
                        && !skip_rows.contains(&d.row)
                    {
                        cells.push((d.row, d.col));
                    }
                }
            }
        }
        // Coalesce populated cells into horizontal runs, then join identical runs in adjacent
        // rows. The range limit applies to the cuts, not the number of populated cells.
        cells.sort_unstable();
        let mut runs: Vec<RangeRef> = Vec::new();
        let mut i = 0;
        while i < cells.len() {
            let (row, start_col) = cells[i];
            let mut end_col = start_col;
            i += 1;
            while i < cells.len() && cells[i].0 == row && cells[i].1 <= end_col.saturating_add(1) {
                end_col = end_col.max(cells[i].1);
                i += 1;
            }
            runs.push(RangeRef::new(CellRef::new(row, start_col), CellRef::new(row, end_col)));
        }
        let mut last_run_by_columns = std::collections::BTreeMap::<(u32, u32), usize>::new();
        for run in runs {
            let columns = (run.start.col, run.end.col);
            if let Some(&index) = last_run_by_columns.get(&columns)
                && cleared[index].end.row.saturating_add(1) == run.start.row
            {
                cleared[index].end.row = run.end.row;
            } else {
                let index = cleared.len();
                cleared.push(run);
                last_run_by_columns.insert(columns, index);
            }
        }
    }
    let mut total = 0usize;
    for dv in &src_sheet.validations {
        let parts: Vec<RangeRef> = dv.ranges.iter().filter_map(|r| r.intersection(&src)).collect();
        let Some(first) = dv.ranges.first().map(|r| r.start) else { continue };
        if parts.is_empty() {
            continue;
        }
        let mut ranges = Vec::new();
        if parts.contains(&src) {
            ranges.push(pasted);
        } else {
            total = total.saturating_add(parts.len().saturating_mul(tiles_r as usize).saturating_mul(tiles_c as usize));
            if total > MAX_PASTE_VALIDATION_RANGES {
                return Err(EngineError::Other("Too many separate validation areas to paste at once.".into()));
            }
            for tr in 0..tiles_r {
                for tc in 0..tiles_c {
                    let Some(origin) = pasted.start.offset(i64::from(tr * h), i64::from(tc * w)) else { continue };
                    for p in &parts {
                        let (r0, c0) = (p.start.row - src.start.row, p.start.col - src.start.col);
                        let (r1, c1) = (p.end.row - src.start.row, p.end.col - src.start.col);
                        let ((r0, c0), (r1, c1)) = if transpose { ((c0, r0), (c1, r1)) } else { ((r0, c0), (r1, c1)) };
                        let Some(a) = origin.offset(i64::from(r0), i64::from(c0)) else { continue };
                        let b = origin.offset_clamped(i64::from(r1), i64::from(c1));
                        ranges.push(RangeRef::new(a, b));
                    }
                }
            }
        }
        // The rows a filter hides keep what they have.
        let ranges: Vec<RangeRef> = ranges.into_iter().flat_map(|r| without_rows(r, skip_rows)).collect();
        let Some(anchor) = ranges.first().map(|r| r.start) else { continue };
        let mut rule = dv.clone();
        // Relative references move with the rule, as pasted formulas do: they are written for the
        // rule's first cell.
        rule.f1 = super::super::data::move_rule_formula(&dv.f1, first, anchor);
        rule.f2 = dv.f2.as_ref().map(|f| super::super::data::move_rule_formula(f, first, anchor));
        rule.ranges = ranges;
        rules.push(rule);
    }
    if cleared.len() > MAX_PASTE_VALIDATION_RANGES {
        return Err(EngineError::Other("Too many separate validation areas to paste at once.".into()));
    }
    let sh = cx.sheet_mut(dest_sheet)?;
    if skip_blanks {
        cleared.extend(rules.iter().flat_map(|r| r.ranges.iter().copied()));
        super::super::data::remove_validation_cells(&mut sh.validations, &cleared);
    } else {
        super::super::data::remove_validation_cells(&mut sh.validations, &without_rows(pasted, skip_rows));
    }
    sh.validations.extend(rules);
    Ok(())
}

/// A cut, or Move Columns, takes its cells' conditional formats and validation with it, from
/// sheet `from` to the block at `at` on sheet `to`, replacing the rules there. The moved parts'
/// formulas are handled as the moved cells' are: kept written for where their cells were (on
/// another sheet, with their references to it named), so the reference rewrite for the move
/// shifts those into the block once. `snapshot` is the source sheet before the block moved.
pub(crate) fn move_cut_rules(
    cx: &mut crate::cmd::Ctx,
    snapshot: &gridcraft_model::Sheet,
    (from, to): (usize, usize),
    src: RangeRef,
    at: CellRef,
) -> Result<()> {
    let mut cfs: Vec<gridcraft_model::CondFormat> = crate::cmd::data::moved_rule_parts(&snapshot.cond_formats, src, at);
    let mut dvs: Vec<gridcraft_model::Validation> = crate::cmd::data::moved_rule_parts(&snapshot.validations, src, at);
    if from != to {
        let name = |t: &mut String| {
            if let Ok(e) = gridcraft_formula::parse(t.trim_start_matches('=')) {
                let e = e.map(&mut |x| match x {
                    gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                        r.sheet = gridcraft_formula::SheetSel::Named(snapshot.name.clone());
                        gridcraft_formula::Expr::Ref(r)
                    }
                    other => other,
                });
                *t = format!("{}{}", if t.starts_with('=') { "=" } else { "" }, gridcraft_formula::print(&e));
            }
        };
        // Every formula, thresholds included: an unnamed reference would read the destination sheet.
        cfs.iter_mut().flat_map(|r| r.rule.formulas_mut()).for_each(name);
        dvs.iter_mut().flat_map(|r| r.formulas_mut()).for_each(name);
    }
    place_moved_rules(cx, (from, to), src, at, (cfs, dvs))
}

/// Takes the rules off the cells of `src` on sheet `from` and puts `parts` (the moved parts of
/// them, as [`move_cut_rules`] builds them) on the block at `at` on sheet `to`, in place of the
/// rules there.
pub(crate) fn place_moved_rules(
    cx: &mut crate::cmd::Ctx,
    (from, to): (usize, usize),
    src: RangeRef,
    at: CellRef,
    (cfs, dvs): (Vec<gridcraft_model::CondFormat>, Vec<gridcraft_model::Validation>),
) -> Result<()> {
    let source = cx.sheet_mut(from)?;
    crate::cmd::data::remove_rule_cells(&mut source.cond_formats, &[src]);
    crate::cmd::data::remove_rule_cells(&mut source.validations, &[src]);
    let block = RangeRef::new(at, at.offset_clamped(i64::from(src.height()) - 1, i64::from(src.width()) - 1));
    let dest = cx.sheet_mut(to)?;
    crate::cmd::data::remove_rule_cells(&mut dest.cond_formats, &[block]);
    crate::cmd::data::remove_rule_cells(&mut dest.validations, &[block]);
    dest.cond_formats.extend(cfs);
    dest.validations.extend(dvs);
    Ok(())
}

/// Applies a reference adjustment to every reference the workbook holds
/// ([`Workbook::rewrite_references`]) and its Python cells, and moves the legacy array ranges
/// on `target`.
///
/// [`Workbook::rewrite_references`]: gridcraft_model::Workbook::rewrite_references
pub(crate) fn rewrite_all_formulas(wb: &mut gridcraft_model::Workbook, target: &str, e: &gridcraft_formula::adjust::Edit) -> Result<()> {
    rewrite_all_formulas_many(wb, target, std::slice::from_ref(e))
}

/// [`rewrite_all_formulas`] for several edits applied in order, visiting each formula once.
pub(crate) fn rewrite_all_formulas_many(wb: &mut gridcraft_model::Workbook, target: &str, edits: &[gridcraft_formula::adjust::Edit]) -> Result<()> {
    use gridcraft_formula::adjust::Edit;
    let adjust_all =
        |host: &str, expr: gridcraft_formula::Expr| edits.iter().fold(expr, |expr, e| gridcraft_formula::adjust::adjust(expr, host, target, e));
    wb.rewrite_references(&|host, expr| adjust_all(host.name, expr));
    // Rows and columns inserted or deleted on the target sheet move its legacy array ranges too
    // (a cut moves its arrays itself).
    let moves_arrays = |e: &&Edit| matches!(e, Edit::Insert { .. } | Edit::Delete { .. } | Edit::InsertCells { .. } | Edit::DeleteCells { .. });
    if edits.iter().any(|e| moves_arrays(&e))
        && let Some(si) = wb.sheet_index(target)
        && let Some(sheet) = wb.sheet_mut(si)
    {
        let arrays: Vec<(CellRef, std::sync::Arc<Formula>)> =
            sheet.cells.iter().filter_map(|(c, cell)| cell.formula.clone().filter(|f| f.array.is_some()).map(|f| (c, f))).collect();
        for (c, f) in arrays {
            let array = edits.iter().filter(moves_arrays).fold(f.array, |a, e| a.and_then(|a| crate::cmd::sheet::map_range(a, e)));
            if array != f.array
                && let Some(cell) = sheet.cells.get_mut(c)
            {
                cell.formula = Some(std::sync::Arc::new(Formula { array, ..(*f).clone() }));
            }
        }
    }
    rewrite_python_refs(wb, &adjust_all)
}

/// Rewrites the `xl("…")` literals in every Python cell with `f`, which maps a reference held on
/// sheet `host` to its new form. Every reference-moving edit (insert and delete of lines or cells,
/// cut-move, sheet rename and delete) runs it, as it adjusts formulas. A literal is only replaced
/// when the reference it names changed, and text that doesn't parse is kept. A cell's cached
/// result is kept while its references still name the same data (a rename, a move); a reference
/// the edit deleted (`#REF!`), or one that grew or shrank (rows or columns inserted or deleted
/// inside it), leaves the result stale, so the cell is new code (`#BLOCKED!`) and the
/// recalculation removes its spill. A rewrite that would
/// make a cell's code longer than one cell holds (a longer sheet name, `Z1` becoming `AA1`) refuses
/// the whole edit, which then changes nothing: see [`check_python_fits`].
pub(crate) fn rewrite_python_refs(
    wb: &mut gridcraft_model::Workbook,
    f: &impl Fn(&str, gridcraft_formula::Expr) -> gridcraft_formula::Expr,
) -> Result<()> {
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let host = sh.name.clone();
        let mut new_code: Vec<(CellRef, String, bool)> = Vec::new();
        for (c, cell) in sh.cells.iter() {
            let Some(py) = &cell.py else { continue };
            let mut lost = false;
            let changed = gridcraft_model::python::rewrite_xl(&py.code, |reference| {
                let expr = gridcraft_formula::parse(reference).ok()?;
                let before = gridcraft_formula::print(&expr);
                let after = gridcraft_formula::print(&f(&host, expr));
                lost |= (after.contains("#REF!") && !before.contains("#REF!")) || area_shape(&before) != area_shape(&after);
                (after != before).then_some(after)
            });
            if let Some(code) = changed {
                check_python_fits(&gridcraft_model::PyCode { code: code.clone(), object: py.object, ..Default::default() }, &host, c)?;
                new_code.push((c, code, lost));
            }
        }
        if new_code.is_empty() {
            continue;
        }
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for (c, code, lost) in new_code {
            if let Some(cell) = sh.cells.get_mut(c)
                && let Some(py) = cell.py.as_mut()
            {
                let py = std::sync::Arc::make_mut(py);
                py.code = code;
                if lost {
                    py.output = None;
                    cell.value = Value::Error(gridcraft_core::CellError::Blocked);
                }
            }
        }
    }
    Ok(())
}

/// The rows and columns a printed reference covers (`A1:B3`, `Sheet2!$A$1`, `C:E`), or `None`
/// for any other form (a name, an error).
fn area_shape(reference: &str) -> Option<(u32, u32)> {
    let r = RangeRef::parse(reference.rsplit('!').next()?)?;
    Some((r.height(), r.width()))
}

/// Refuses Python code an edit has made longer than one cell holds: the limit `python.set`
/// enforces and opening a file applies (code over it is dropped to its value on open). The edit
/// is refused rather than made, so no code is lost and none keeps a reference the edit moved.
pub(crate) fn check_python_fits(py: &gridcraft_model::PyCode, sheet: &str, at: CellRef) -> Result<()> {
    if py.fits() {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "The edit would make the Python code in {}!{} longer than Excel's {}-character formula limit, so nothing was changed. Shorten the code first.",
        gridcraft_formula::quote_sheet(sheet),
        at.a1(),
        gridcraft_model::python::MAX_FORMULA_CHARS
    )))
}
