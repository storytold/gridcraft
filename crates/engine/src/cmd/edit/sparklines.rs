//! Sparklines copied along with their cells by Paste and Fill.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use gridcraft_formula::{Expr, SheetSel, adjust};
use gridcraft_model::{Sheet, Sparkline, SparklineGroup};

use super::paste_special::PasteMode;
use super::{CellRef, Clipboard, EngineError, RangeRef, Result};
use crate::cmd::Ctx;

/// The most sparklines one paste or fill adds.
const MAX_COPIED_SPARKLINES: usize = 100_000;

/// `sp`, held by a sheet named `from`, as copied to the cell `to` of the sheet named `dest`. Its data
/// range moves as a copied formula's references do. `None` when it would lie outside the sheet.
fn copy_sparkline(sp: &Sparkline, (from, dest): (&str, &str), to: CellRef, transpose: bool) -> Option<Sparkline> {
    let mut copy = Sparkline { cell: to, ..sp.clone() };
    let Ok(source) = gridcraft_formula::parse(sp.source.trim_start_matches('=')) else { return Some(copy) };
    let source = rename_own_sheet(source, from, dest);
    let broken_before = ref_errors(&source);
    let moved = if transpose {
        adjust::transpose_relative(source, sp.cell, to)
    } else {
        adjust::shift_relative(source, i64::from(to.row) - i64::from(sp.cell.row), i64::from(to.col) - i64::from(sp.cell.col))
    };
    if ref_errors(&moved) > broken_before {
        return None;
    }
    let equals = if sp.source.starts_with('=') { "=" } else { "" };
    copy.source = format!("{equals}{}", gridcraft_formula::print(&moved));
    Some(copy)
}

/// Files name a sparkline's own sheet in its data range. A copy on another sheet names that sheet, so
/// it reads there, as an unnamed reference does.
fn rename_own_sheet(source: Expr, from: &str, dest: &str) -> Expr {
    source.map(&mut |e| match e {
        Expr::Ref(mut r) => {
            if matches!(&r.sheet, SheetSel::Named(name) if gridcraft_formula::same_name(name, from)) {
                r.sheet = SheetSel::Named(dest.to_string());
            }
            Expr::Ref(r)
        }
        other => other,
    })
}

fn ref_errors(e: &Expr) -> usize {
    let mut count = 0;
    e.walk(&mut |x| count += usize::from(matches!(x, Expr::Error(gridcraft_core::CellError::Ref))));
    count
}

/// The copies as a list, refused when there are too many.
fn collect_copies(copies: impl Iterator<Item = Sparkline>) -> Result<Vec<Sparkline>> {
    let copies: Vec<Sparkline> = copies.take(MAX_COPIED_SPARKLINES + 1).collect();
    if copies.len() > MAX_COPIED_SPARKLINES {
        return Err(EngineError::Other("Too many sparklines to copy at once.".into()));
    }
    Ok(copies)
}

/// Puts `copies` on `sheet` in place of the sparklines in the cells that `replaced` picks. Refused
/// when a locked cell of a protected sheet would get another sparkline or lose its own.
fn replace_sparklines(cx: &mut Ctx<'_>, sheet: usize, replaced: impl Fn(CellRef) -> bool, copies: Vec<Sparkline>) -> Result<()> {
    let Some(sh) = cx.wb.sheet(sheet) else { return Ok(()) };
    if sh.is_protected() {
        let before = looks_by_cell(sh.sparklines.iter().filter(|sp| replaced(sp.cell)));
        let after = looks_by_cell(copies.iter());
        for cell in before.keys().chain(after.keys()).filter(|c| before.get(c) != after.get(c)) {
            cx.require_cell_editable(sheet, *cell)?;
        }
    }
    let changes = !copies.is_empty() || sh.sparklines.iter().any(|sp| replaced(sp.cell));
    if changes {
        let sparklines = &mut cx.sheet_mut(sheet)?.sparklines;
        sparklines.retain(|sp| !replaced(sp.cell));
        sparklines.extend(copies);
    }
    Ok(())
}

/// What each cell's sparklines show: their data range however it is spelled, and their group's
/// settings whatever its number.
fn looks_by_cell<'a>(sparklines: impl Iterator<Item = &'a Sparkline>) -> BTreeMap<CellRef, Vec<Sparkline>> {
    let mut by_cell: BTreeMap<CellRef, Vec<Sparkline>> = BTreeMap::new();
    for sp in sparklines {
        by_cell.entry(sp.cell).or_default().push(Sparkline {
            source: respelled(&sp.source),
            group: sp.group.map(|g| SparklineGroup { id: 0, ..g }),
            ..sp.clone()
        });
    }
    by_cell
}

/// A data range as a copy spells it: `a1:c1` is `A1:C1`.
fn respelled(source: &str) -> String {
    gridcraft_formula::parse(source.trim_start_matches('=')).map_or_else(|_| source.to_string(), |e| gridcraft_formula::print(&e))
}

/// Repeats the sparklines of `src` over the `filled` cells of `target`, as Fill repeats its cells. A
/// filled sparkline joins the group of the one it repeats.
pub(crate) fn fill_sparklines(
    cx: &mut Ctx<'_>,
    sheet: usize,
    (src, target): (RangeRef, RangeRef),
    filled: impl Iterator<Item = CellRef>,
) -> Result<()> {
    let area = src.union(&target);
    let Some(sh) = cx.wb.sheet(sheet).filter(|sh| sh.sparklines.iter().any(|sp| area.contains(sp.cell))) else { return Ok(()) };
    let mut in_source: BTreeMap<CellRef, Vec<&Sparkline>> = BTreeMap::new();
    for sp in sh.sparklines.iter().filter(|sp| src.contains(sp.cell)) {
        in_source.entry(sp.cell).or_default().push(sp);
    }
    let filled: BTreeSet<CellRef> = filled.collect();
    let names = (sh.name.as_str(), sh.name.as_str());
    let repeated = |to: CellRef| in_source.get(&repeated_cell(src, to)).into_iter().flatten().map(move |sp| (*sp, to));
    let copies = collect_copies(filled.iter().flat_map(|to| repeated(*to)).filter_map(|(sp, to)| copy_sparkline(sp, names, to, false)))?;
    replace_sparklines(cx, sheet, |c| filled.contains(&c), copies)
}

/// The cell of `src` that lands on `to` when copies of `src` are laid side by side over the sheet.
fn repeated_cell(src: RangeRef, to: CellRef) -> CellRef {
    let line = |at: u32, first: u32, count: u32| first + (i64::from(at) - i64::from(first)).rem_euclid(i64::from(count)) as u32;
    CellRef::new(line(to.row, src.start.row, src.height()), line(to.col, src.start.col, src.width()))
}

/// Pastes the sparklines of the copied block `src` with its cells. They replace the ones in `pasted`,
/// which is one or more tiles of the block.
pub(super) fn paste_sparklines(
    cx: &mut Ctx<'_>,
    clip: &Clipboard,
    src: RangeRef,
    (dest_sheet, pasted): (usize, RangeRef),
    mode: PasteMode<'_>,
) -> Result<()> {
    let Some(src_sheet) = clip.wb.sheet(clip.sheet) else { return Ok(()) };
    let copied = copied_sparklines(clip, src_sheet, src);
    let turned = |(r, c): (u32, u32)| if mode.transpose { (c, r) } else { (r, c) };
    let (h, w) = turned((src.height(), src.width()));
    let Some(dest) = cx.wb.sheet(dest_sheet) else { return Ok(()) };
    let tiles = (pasted.start.row..=pasted.end.row)
        .step_by(h as usize)
        .flat_map(|row| (pasted.start.col..=pasted.end.col).step_by(w as usize).map(move |col| CellRef::new(row, col)));
    let pasted_cells = tiles.flat_map(|tile| {
        copied.iter().map(move |(place, sp)| {
            let (r, c) = turned(*place);
            (*sp, CellRef::new(tile.row + r, tile.col + c))
        })
    });
    let names = (src_sheet.name.as_str(), dest.name.as_str());
    let shown = pasted_cells.filter(|(_, to)| !mode.skip_rows.contains(&to.row));
    let mut copies = collect_copies(shown.filter_map(|(sp, to)| copy_sparkline(sp, names, to, mode.transpose)))?;
    separate_groups(&mut copies, dest);
    let with_sparkline: HashSet<(u32, u32)> = copied.iter().map(|(place, _)| *place).collect();
    let kept_by_skip_blanks = |at: CellRef| {
        let place = turned(((at.row - pasted.start.row) % h, (at.col - pasted.start.col) % w));
        mode.skip_blanks && is_blank(src_sheet, CellRef::new(src.start.row + place.0, src.start.col + place.1)) && !with_sparkline.contains(&place)
    };
    let replaced = |at: CellRef| pasted.contains(at) && !mode.skip_rows.contains(&at.row) && !kept_by_skip_blanks(at);
    replace_sparklines(cx, dest_sheet, replaced, copies)
}

fn is_blank(sh: &Sheet, at: CellRef) -> bool {
    sh.value(at).is_empty() && !sh.cell_pictures.contains_key(&at) && sh.cell(at).is_none_or(|x| x.formula.is_none() && x.py.is_none())
}

/// The sparklines in the copied cells, each with its row and column inside the block `src`. Whole
/// columns can hold more in rows that a filter hides, which weren't copied.
fn copied_sparklines<'a>(clip: &Clipboard, sh: &'a Sheet, src: RangeRef) -> Vec<((u32, u32), &'a Sparkline)> {
    let areas = if clip.areas.is_empty() { std::slice::from_ref(&src) } else { clip.areas.as_slice() };
    let place = place_in_packed_areas(areas);
    let copied = |sp: &&Sparkline| !clip.areas.is_empty() || clip.range.contains(sp.cell);
    sh.sparklines.iter().filter(copied).filter_map(|sp| Some((place(sp.cell)?, sp))).collect()
}

/// Where a cell of the copied areas lies in the block they were packed into. The copy's sheet still
/// has the sparklines where they were, so their references move once, by the whole distance.
fn place_in_packed_areas(areas: &[RangeRef]) -> impl Fn(CellRef) -> Option<(u32, u32)> + use<> {
    let across = areas.windows(2).all(|w| matches!(w, [a, b] if a.start.row == b.start.row && a.end.row == b.end.row));
    let line = move |c: CellRef| if across { c.col } else { c.row };
    let mut sorted = areas.to_vec();
    sorted.sort_by_key(|a| line(a.start));
    let mut next = 0;
    let packed: Vec<(RangeRef, u32)> = sorted
        .into_iter()
        .map(|a| {
            let at = next;
            next += if across { a.width() } else { a.height() };
            (a, at)
        })
        .collect();
    move |c| {
        let i = packed.partition_point(|(a, _)| line(a.start) <= line(c)).checked_sub(1)?;
        let (area, at) = packed.get(i).filter(|(a, _)| a.contains(c))?;
        let (r, c) = (c.row - area.start.row, c.col - area.start.col);
        Some(if across { (r, at + c) } else { (at + r, c) })
    }
}

/// Pasted sparklines of one group stay a group, apart from the groups on the sheet they land on:
/// a group can share one scale.
fn separate_groups(copies: &mut [Sparkline], dest: &Sheet) {
    let free = dest.sparklines.iter().filter_map(|sp| sp.group).map(|g| g.id + 1).max().unwrap_or(0);
    let mut ids: BTreeMap<usize, usize> = BTreeMap::new();
    for group in copies.iter_mut().filter_map(|sp| sp.group.as_mut()) {
        let next = free + ids.len();
        group.id = *ids.entry(group.id).or_insert(next);
    }
}
