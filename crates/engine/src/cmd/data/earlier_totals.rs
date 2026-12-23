//! The rows an earlier Subtotal added to a list: finding them, and taking them out with their outline.

use std::collections::BTreeMap;

use gridcraft_core::{CellError, MAX_COLS};
use gridcraft_formula::{Expr, SheetSel};

use super::filter::rows_hidden_by_filters;
use super::grouping::{FUNCTIONS, set_hidden};
use super::{Anchor, AnchorMode, Cell, CellRef, RangeRef, Result, Session, Sheet, bad, edit, json};
use crate::EngineError;
use crate::cmd::sheet::anchor_corner;

const CMD: &str = "data.subtotal";

/// The SUBTOTAL of a total row: its function, and the rows it adds up (`None` once all are deleted).
#[derive(Clone, Copy, PartialEq)]
struct Total {
    function: f64,
    rows: Option<(u32, u32)>,
}

/// The total rows of a list, by row.
type Totals = BTreeMap<u32, Total>;

/// A list without its earlier totals.
pub(super) struct Untotalled {
    pub range: RangeRef,
    /// The column that held only the earlier captions, now blank over the list.
    pub caption_col: Option<u32>,
    /// The earlier grand total's row is still there, blank, right below `range`.
    pub grand_row_kept: bool,
}

/// The list a Subtotal is asked for: `range`, and the group and total columns, which may lie outside it.
pub(super) struct List<'a> {
    pub sheet: usize,
    pub range: RangeRef,
    pub header: bool,
    pub group_col: u32,
    pub total_cols: &'a [u32],
}

impl List<'_> {
    /// Removes the totals of an earlier Subtotal and the grouping they made. Refuses when the list
    /// isn't as Subtotal leaves it, or when anything else would go with them.
    pub fn remove_earlier_totals(mut self, s: &mut Session) -> Result<Untotalled> {
        let sh = s.doc()?.wb.sheet(self.sheet).ok_or(EngineError::NoDocument)?;
        let Some(grand) = self.grand_total(sh) else {
            self.refuse_subtotals_without_grand_total(sh)?;
            return Ok(Untotalled { range: self.range, caption_col: None, grand_row_kept: false });
        };
        self.end_at_grand_total(sh, grand)?;
        let totals = self.total_rows(sh)?;
        let range = self.range_without(&totals)?;
        let caption_col = self.blank_caption_col(sh, &totals);
        s.grouped("Subtotal", |s| self.take_out(s, &totals))?;
        Ok(Untotalled { range, caption_col, grand_row_kept: true })
    }

    /// Ungroups the list and takes its total rows out. The grand total, the last one, keeps its
    /// row, so what refers to it still does.
    fn take_out(&self, s: &mut Session, totals: &Totals) -> Result<()> {
        let grand = self.range.end.row;
        ungroup_totalled_rows(s, self.sheet, totals)?;
        // Checked with the rows shown again: which rows an object reaches depends on it.
        let sh = s.doc()?.wb.sheet(self.sheet).ok_or(EngineError::NoDocument)?;
        self.refuse_losing_user_content(sh, totals)?;
        let grand_cells: Vec<String> = self.cells(sh, grand).map(|(col, _)| CellRef::new(grand, col).a1()).collect();
        for cell in grand_cells {
            s.execute("cell.set", json!({"sheet": self.sheet, "cell": cell, "input": ""}))?;
        }
        let deleted: Vec<String> = totals.keys().filter(|row| **row != grand).map(|&row| RangeRef::rows(row, row).a1()).collect();
        if !deleted.is_empty() {
            s.execute("home.deleteRows", json!({"sheet": self.sheet, "rows": deleted.join(",")}))?;
        }
        Ok(())
    }

    /// The row an earlier Subtotal captioned "Grand Total", the sign that the list has its totals.
    /// One below the range that was typed by hand isn't part of the list.
    fn grand_total(&self, sh: &Sheet) -> Option<u32> {
        let end = self.range.end.row;
        let adds_up_the_list = |row: u32, total: Total| total.rows.map_or(row <= end, |(first, _)| (self.range.start.row..=end).contains(&first));
        let grand = (self.first_record()..=last_used_row(sh))
            .rev()
            .find(|&row| self.total_at(sh, row).is_some_and(|total| adds_up_the_list(row, total)) && names_in(sh, row).any(|name| name == "Grand"))?;
        (grand <= end || self.has_total(sh) || self.is_outlined(sh, grand)).then_some(grand)
    }

    fn has_total(&self, sh: &Sheet) -> bool {
        (self.first_record()..=self.range.end.row).any(|row| self.total_at(sh, row).is_some())
    }

    fn refuse_subtotals_without_grand_total(&self, sh: &Sheet) -> Result<()> {
        let is_subtotal = |row: &u32| self.is_outlined(sh, *row) && self.is_named_after_its_group(sh, *row);
        match (self.first_record()..=self.range.end.row.min(last_used_row(sh))).find(is_subtotal) {
            Some(row) => Err(bad(CMD, format!("row {} holds an earlier subtotal, but the list has no grand total; delete that row first", row + 1))),
            None => Ok(()),
        }
    }

    /// Whether the rows a total adds up are grouped under it.
    fn is_outlined(&self, sh: &Sheet, row: u32) -> bool {
        self.total_at(sh, row).and_then(|total| total.rows).is_some_and(|rows| is_grouped_under(sh, rows, row))
    }

    /// Whether a total is captioned "a Total" and adds up rows of "a".
    fn is_named_after_its_group(&self, sh: &Sheet, row: u32) -> bool {
        let Some((first, last)) = self.total_at(sh, row).and_then(|total| total.rows) else { return false };
        let is_label = |name: &str| name.is_empty() || (first..=last).any(|row| self.cells(sh, row).any(|(_, cell)| cell.value.display() == name));
        names_in(sh, row).any(is_label)
    }

    /// The first Subtotal made the list longer, so a range that stops at one of its totals still
    /// means the whole list.
    fn end_at_grand_total(&mut self, sh: &Sheet, grand: u32) -> Result<()> {
        let is_blank = |row: u32| self.cells(sh, row).next().is_none();
        let first_totalled = self.total_at(sh, grand).and_then(|total| total.rows).map_or(grand, |(first, _)| first);
        let filled_below = || sh.cells.iter_range(self.range).find(|(at, cell)| at.row > grand && cell.has_content()).map(|(at, _)| at.row);
        let gap = (self.first_record()..first_totalled).find(|row| is_blank(*row));
        if let Some(gap) = gap.or_else(|| filled_below().filter(|_| is_blank(grand + 1)).map(|_| grand + 1)) {
            return Err(bad(CMD, format!("row {} is blank and the range goes on below it; select one list at a time", gap + 1)));
        }
        if let Some(row) = filled_below() {
            return Err(bad(CMD, format!("row {} is below the grand total; move it above, or leave it out of the range", row + 1)));
        }
        if !self.has_total(sh) {
            return Err(bad(CMD, "the rows below the range already hold its subtotals; include them to replace them"));
        }
        self.range.end.row = grand;
        Ok(())
    }

    /// The total rows, when they are as Subtotal makes them: each adds up rows between the total
    /// before it and itself, and they are grouped under it or give it its caption.
    fn total_rows(&self, sh: &Sheet) -> Result<Totals> {
        let mut found = Totals::new();
        let mut group_start = self.first_record();
        for row in self.first_record()..=self.range.end.row {
            let Some(total) = self.total_at(sh, row) else { continue };
            let is_of_its_group = |(first, _)| {
                first >= group_start && (self.is_outlined(sh, row) || names_in(sh, row).next().is_none() || self.is_named_after_its_group(sh, row))
            };
            if row != self.range.end.row && !total.rows.is_none_or(is_of_its_group) {
                return Err(bad(CMD, format!("row {} holds a total that isn't of the group above it; delete or move that row first", row + 1)));
            }
            found.insert(row, total);
            group_start = row + 1;
        }
        Ok(found)
    }

    /// The total in the list's columns, or beside them on a row the list captions.
    fn total_at(&self, sh: &Sheet, row: u32) -> Option<Total> {
        let total_of = |(col, cell): (u32, &Cell)| subtotal_of_rows_above(CellRef::new(row, col), cell);
        let is_captioned = || self.cells(sh, row).any(|(_, cell)| is_caption(cell));
        self.cells(sh, row).find_map(total_of).or_else(|| row_content(sh, row).find_map(total_of).filter(|_| is_captioned()))
    }

    fn first_record(&self) -> u32 {
        self.range.start.row.saturating_add(u32::from(self.header))
    }

    fn cells<'s>(&'s self, sh: &'s Sheet, row: u32) -> impl Iterator<Item = (u32, &'s Cell)> + 's {
        row_content(sh, row).filter(|(col, _)| self.has_col(*col))
    }

    fn has_col(&self, col: u32) -> bool {
        (self.range.start.col..=self.range.end.col).contains(&col) || col == self.group_col || self.total_cols.contains(&col)
    }

    fn refuse_losing_user_content(&self, sh: &Sheet, totals: &Totals) -> Result<()> {
        let grand = self.range.end.row;
        let typed = totals.iter().find_map(|(&row, total)| self.typed_by_user(sh, row, total, row == grand));
        let lost = typed.map(|at| (at, "the entry")).or_else(|| lost_with_rows(sh, |row| totals.contains_key(&row) && row != grand));
        let Some((at, what)) = lost else { return Ok(()) };
        Err(bad(CMD, format!("replacing the earlier subtotals would delete {what} in {}; move or clear it first", at.a1())))
    }

    /// The first cell of a total row that Subtotal didn't write: it writes one total per column and
    /// one caption. What is beside the list stays when the row is kept.
    fn typed_by_user(&self, sh: &Sheet, row: u32, total: &Total, kept: bool) -> Option<CellRef> {
        let is_total = |col: u32, cell: &Cell| self.has_col(col) && subtotal_of_rows_above(CellRef::new(row, col), cell) == Some(*total);
        row_content(sh, row)
            .filter(|(col, cell)| !is_total(*col, cell) && (!kept || self.has_col(*col)))
            .enumerate()
            .find(|(nth, (col, cell))| *nth > 0 || !self.has_col(*col) || !is_caption(cell))
            .map(|(_, (col, _))| CellRef::new(row, col))
    }

    fn range_without(&self, totals: &Totals) -> Result<RangeRef> {
        let mut range = self.range;
        let removed = u32::try_from(totals.len()).unwrap_or(u32::MAX);
        if range.height() <= removed.saturating_add(u32::from(self.header)) {
            return Err(bad(CMD, "the list has no rows of data to subtotal; nothing was changed"));
        }
        range.end.row = range.end.row.saturating_sub(removed);
        Ok(range)
    }

    fn blank_caption_col(&self, sh: &Sheet, totals: &Totals) -> Option<u32> {
        let (col, _) = totals.keys().find_map(|&row| self.cells(sh, row).find(|(_, cell)| is_caption(cell)))?;
        let over_list = RangeRef::new(CellRef::new(self.range.start.row, col), CellRef::new(self.range.end.row, col));
        let blank = sh.cells.iter_range(over_list).all(|(at, cell)| totals.contains_key(&at.row) || !cell.has_content());
        (blank && col != self.group_col && !self.total_cols.contains(&col)).then_some(col)
    }
}

fn last_used_row(sh: &Sheet) -> u32 {
    sh.used_range().map_or(0, |used| used.end.row)
}

fn row_content(sh: &Sheet, row: u32) -> impl Iterator<Item = (u32, &Cell)> + '_ {
    sh.cells.row(row, 0, MAX_COLS - 1).filter(|(_, cell)| cell.has_content())
}

/// A text as Subtotal writes it: "a Total", "Grand Count".
fn is_caption(cell: &Cell) -> bool {
    caption_name(cell).is_some()
}

/// What a caption names: "a" for "a Total".
fn caption_name(cell: &Cell) -> Option<&str> {
    let text = cell.value.as_text().filter(|_| cell.formula.is_none() && cell.py.is_none())?;
    FUNCTIONS.iter().find_map(|(_, _, label)| text.strip_suffix(label)?.strip_suffix(' '))
}

/// What the captions of a row name.
fn names_in(sh: &Sheet, row: u32) -> impl Iterator<Item = &str> + '_ {
    row_content(sh, row).filter_map(|(_, cell)| caption_name(cell))
}

/// The total a `SUBTOTAL(n, cells)` in `at` makes, when the cells are above it in its own column.
fn subtotal_of_rows_above(at: CellRef, cell: &Cell) -> Option<Total> {
    let formula = cell.formula.as_ref().filter(|f| f.array.is_none())?;
    formula.with_expr(|expr| {
        let Expr::Call(name, args) = expr else { return None };
        match args.as_slice() {
            _ if name != "SUBTOTAL" => None,
            [Expr::Number(function), Expr::Error(CellError::Ref)] => Some(Total { function: *function, rows: None }),
            [Expr::Number(function), Expr::Ref(r)] if r.sheet == SheetSel::Current => {
                let cells = r.range();
                let above = cells.start.col == at.col && cells.end.col == at.col && cells.end.row < at.row;
                above.then_some(Total { function: *function, rows: Some((cells.start.row, cells.end.row)) })
            }
            _ => None,
        }
    })?
}

/// What the user attached to the `gone` rows, and so would go with them. A rule counts when one of
/// its ranges is on these rows alone.
fn lost_with_rows(sh: &Sheet, gone: impl Fn(u32) -> bool) -> Option<(CellRef, &'static str)> {
    let on_row = |at: &&CellRef| gone(at.row);
    let covers_rows = |ranges: &[RangeRef]| ranges.iter().find(|r| (r.start.row..=r.end.row).all(&gone)).map(|r| r.start);
    let has_edge = |a: &&Anchor| a.mode == AnchorMode::MoveAndSize && (gone(a.cell.row) || gone(anchor_corner(sh, a).1));
    let found = [
        (sh.comments.keys().find(on_row).copied(), "the comment"),
        (sh.hyperlinks.keys().find(on_row).copied(), "the link"),
        (sh.cell_pictures.keys().find(on_row).copied(), "the picture"),
        (sh.sparklines.iter().map(|line| &line.cell).find(on_row).copied(), "the sparkline"),
        (sh.validations.iter().find_map(|rule| covers_rows(&rule.ranges)), "the data validation"),
        (sh.cond_formats.iter().find_map(|rule| covers_rows(&rule.ranges)), "the conditional format"),
        (sh.edit_ranges.iter().find_map(|range| covers_rows(&range.ranges)), "the editable range"),
        (sh.merges.iter().find_map(|merge| covers_rows(&[*merge])), "the merged cells"),
        (sh.tables.iter().filter_map(|table| table.data_range()).find_map(|body| covers_rows(&[body])), "the table row"),
        (sh.object_anchors().find(has_edge).map(|anchor| anchor.cell), "part of the object"),
    ];
    found.into_iter().find_map(|(at, what)| Some((at?, what)))
}

/// Whether the outline has some of `rows` deeper than `total`, as Subtotal groups them.
fn is_grouped_under(sh: &Sheet, rows: (u32, u32), total: u32) -> bool {
    let level = |row: u32| sh.rows.get(&row).map_or(0, |line| line.outline);
    sh.rows.range(rows.0..=rows.1).any(|(_, line)| line.outline > level(total))
}

/// Takes back the outline level each total gave its rows. Rows a collapsed total hid show again,
/// except those a filter hides.
fn ungroup_totalled_rows(s: &mut Session, sheet: usize, totals: &Totals) -> Result<()> {
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let filtered = rows_hidden_by_filters(wb, sheet);
    let grouped: Vec<(u32, u32, u32)> = totals
        .iter()
        .filter_map(|(&row, total)| total.rows.map(|(a, b)| (row, a, b)))
        .filter(|&(row, a, b)| is_grouped_under(sh, (a, b), row))
        .collect();
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        for (row, a, b) in grouped {
            // A row added right above the total takes its collapsed mark, or loses it.
            let mut collapsed = (a..=b).all(|row| sh.is_row_hidden(row));
            for (_, line) in sh.rows.range_mut(b + 1..=row) {
                collapsed |= std::mem::take(&mut line.collapsed);
            }
            for (row, line) in sh.rows.range_mut(a..=b) {
                line.outline = line.outline.saturating_sub(1);
                if collapsed && !filtered.contains(row) {
                    set_hidden(line, false);
                }
            }
        }
        cx.structural = true; // rows shown again count in SUBTOTAL(10x)
        Ok(())
    })
}
