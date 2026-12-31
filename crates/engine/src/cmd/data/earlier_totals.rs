//! The rows an earlier Subtotal added to a list: finding them, and taking them out with their outline.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gridcraft_core::{CellError, MAX_COLS, col_to_letters};
use gridcraft_formula::{Expr, SheetSel};

use super::filter::rows_hidden_by_filters;
use super::grouping::{FUNCTIONS, refuse_unless_outline_allowed, set_hidden};
use super::{Anchor, AnchorMode, Cell, CellRef, RangeRef, Result, Session, Sheet, bad, edit, json};
use crate::EngineError;
use crate::cmd::sheet::anchor_corner;
use crate::outline::MAX_LEVEL;

const CMD: &str = "data.subtotal";

/// SUBTOTAL's number for a count of texts and numbers, and the one that leaves out hidden rows.
const COUNT: u32 = 3;
const COUNT_VISIBLE: u32 = 103;

/// The SUBTOTAL of a total row: its function, and the rows it adds up (`None` once all are deleted).
#[derive(Clone, Copy, PartialEq)]
struct Formula {
    function: f64,
    rows: Option<(u32, u32)>,
}

/// A total row's formula, and the first row of its group: a record added on top is above the formula's.
#[derive(Clone, Copy)]
struct Total {
    formula: Formula,
    start: u32,
}

/// The total rows of a list, by row.
type Totals = BTreeMap<u32, Total>;

/// A list ready for new totals.
pub(super) struct Prepared {
    /// The list, without its grand totals.
    pub range: RangeRef,
    /// The column for the captions: the grouping field's, or one that holds only captions already.
    pub caption_col: Option<u32>,
    pub grand_row: GrandRow,
    pub kept: KeptTotals,
}

/// What is right below the list.
pub(super) enum GrandRow {
    /// No earlier grand total.
    Missing,
    /// The earlier grand total's row, now blank.
    Blank,
    /// An earlier grand total that stays, at this outline level.
    Kept { level: u8 },
}

/// The earlier totals that stay in the list.
#[derive(Default)]
pub(super) struct KeptTotals {
    /// The first row of each total's group, by its own row.
    rows: BTreeMap<u32, u32>,
    /// The rows of the totals captioned with a name in a column, in order.
    by_caption: HashMap<(u32, String), Vec<u32>>,
}

impl KeptTotals {
    fn new(sh: &Sheet, totals: &Totals) -> Self {
        let mut kept = Self::default();
        for (&row, total) in totals {
            kept.rows.insert(row, total.start);
            if let Some((col, name)) = captions_in(sh, row).next() {
                kept.by_caption.entry((col, name.to_string())).or_default().push(row);
            }
        }
        kept
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn has(&self, row: u32) -> bool {
        self.rows.contains_key(&row)
    }

    /// The row of the nearest total captioned `name` in `col` whose group `row` is in.
    pub fn of_group(&self, col: u32, name: &str, row: u32) -> Option<u32> {
        let rows = self.by_caption.get(&(col, name.to_string()))?;
        let total = *rows.get(rows.partition_point(|&total| total <= row))?;
        (self.rows.get(&total)? <= &row).then_some(total)
    }
}

/// The list a Subtotal is asked for: `range`, and the group and total columns, which may lie outside it.
pub(super) struct List<'a> {
    pub sheet: usize,
    pub range: RangeRef,
    pub header: bool,
    pub group_col: u32,
    pub total_cols: &'a [u32],
    /// The SUBTOTAL function number asked for.
    pub function: u32,
}

impl List<'_> {
    /// Leaves the totals of an earlier Subtotal in place, to add others beside or inside them.
    /// Refuses when the list isn't as Subtotal leaves it.
    pub fn keep_earlier_totals(mut self, s: &mut Session) -> Result<Prepared> {
        let sh = s.doc()?.wb.sheet(self.sheet).ok_or(EngineError::NoDocument)?;
        let Some(totals) = self.earlier_totals(sh)? else { return Ok(self.without_totals()) };
        let caption_col = self.caption_col(sh, &totals);
        self.refuse_counting_captions(sh, &totals, caption_col)?;
        self.refuse_records_left_out(sh, &totals)?;
        let grand = first_grand_total(sh, &totals, self.range.end.row);
        let level = outline_level(sh, grand);
        let kept = KeptTotals::new(sh, &totals.range(..grand).map(|(&row, &total)| (row, total)).collect());
        refuse_unless_outline_allowed(s, self.sheet, true)?;
        show_collapsed_rows(s, self.sheet, &totals)?;
        group_added_records(s, self.sheet, &totals)?;
        self.range.end.row = grand.saturating_sub(1);
        Ok(Prepared { range: self.range, caption_col, grand_row: GrandRow::Kept { level }, kept })
    }

    /// A record added at the edge of a group is in none of the group's kept totals.
    fn refuse_records_left_out(&self, sh: &Sheet, totals: &Totals) -> Result<()> {
        let is_record = |row: &u32| !totals.contains_key(row) && self.cells(sh, *row).next().is_some();
        let left_out = totals.iter().find_map(|(&total_row, total)| {
            // The user's own formulas beside the list don't count.
            let formulas = self.cells(sh, total_row).filter_map(|(col, cell)| subtotal_of_rows_above(CellRef::new(total_row, col), cell));
            let added_up: Vec<_> = formulas.chain([total.formula]).filter_map(|formula| formula.rows).collect();
            let is_left_out = |row: &u32| added_up.iter().any(|(first, last)| !(first..=last).contains(&row));
            (total.start..total_row).filter(is_record).find(is_left_out).map(|row| (row, total_row))
        });
        let Some((row, total_row)) = left_out else { return Ok(()) };
        Err(bad(CMD, format!("the total in row {} leaves out row {}; replace the current subtotals first", total_row + 1, row + 1)))
    }

    /// A count takes in every text, and so the captions of the totals inside its groups.
    fn refuse_counting_captions(&self, sh: &Sheet, totals: &Totals, new_captions: Option<u32>) -> Result<()> {
        let counted = |col: u32, row: u32| {
            let formula = sh.cell(CellRef::new(row, col)).and_then(|cell| subtotal_of_rows_above(CellRef::new(row, col), cell));
            formula.is_some_and(|formula| [COUNT, COUNT_VISIBLE].map(f64::from).contains(&formula.function))
        };
        let kept_count = new_captions.filter(|&col| totals.keys().any(|&row| counted(col, row)));
        let captioned = caption_cols(sh, totals);
        let new_count = self.total_cols.iter().copied().find(|col| self.function == COUNT && captioned.contains(col));
        let Some(col) = kept_count.or(new_count) else { return Ok(()) };
        Err(bad(CMD, format!("a count of column {} would include the labels of the subtotals; count another column", col_to_letters(col))))
    }

    /// Removes the totals of an earlier Subtotal and the grouping they made. Refuses when the list
    /// isn't as Subtotal leaves it, or when anything else would go with them.
    pub fn remove_earlier_totals(mut self, s: &mut Session) -> Result<Prepared> {
        let sh = s.doc()?.wb.sheet(self.sheet).ok_or(EngineError::NoDocument)?;
        let Some(totals) = self.earlier_totals(sh)? else { return Ok(self.without_totals()) };
        let range = self.range_without(&totals)?;
        let caption_col = self.caption_col(sh, &totals);
        s.grouped("Subtotal", |s| self.take_out(s, &totals))?;
        Ok(Prepared { range, caption_col, grand_row: GrandRow::Blank, kept: KeptTotals::default() })
    }

    fn without_totals(&self) -> Prepared {
        Prepared { range: self.range, caption_col: self.group_caption_col(), grand_row: GrandRow::Missing, kept: KeptTotals::default() }
    }

    /// The totals the list has, once its range is known to end at the last grand total.
    fn earlier_totals(&mut self, sh: &Sheet) -> Result<Option<Totals>> {
        let Some(grand) = self.grand_total(sh) else {
            self.refuse_subtotals_without_grand_total(sh)?;
            return Ok(None);
        };
        self.end_at_grand_total(sh, grand)?;
        self.total_rows(sh).map(Some)
    }

    /// Ungroups the list and takes its total rows out. The grand total, the last one, keeps its
    /// row, so what refers to it still does.
    fn take_out(&self, s: &mut Session, totals: &Totals) -> Result<()> {
        let grand = self.range.end.row;
        show_collapsed_rows(s, self.sheet, totals)?;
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
        let adds_up_the_list = |row: u32, total: Formula| total.rows.map_or(row <= end, |(first, _)| (self.range.start.row..=end).contains(&first));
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
            None => self.refuse_subtotals_with_other_labels(sh),
        }
    }

    /// Another program labels its totals in its own language ("a Ergebnis"), but they are nested
    /// the same way: a later outlined total adds up the first one's rows and that total itself.
    fn refuse_subtotals_with_other_labels(&self, sh: &Sheet) -> Result<()> {
        let mut outlined = (self.first_record()..=last_used_row(sh)).filter(|row| self.is_outlined(sh, *row));
        let Some(first_total) = outlined.next().filter(|row| *row <= self.range.end.row) else { return Ok(()) };
        let covers_first_total = |row: u32| self.total_at(sh, row).and_then(|total| total.rows).is_some_and(|(a, b)| (a..=b).contains(&first_total));
        if !outlined.any(covers_first_total) {
            return Ok(());
        }
        Err(bad(
            CMD,
            format!("row {} holds an earlier subtotal under a label that isn't recognized; delete the earlier total rows first", first_total + 1),
        ))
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
            return Err(bad(CMD, "the rows below the range already hold its subtotals; include them in the range"));
        }
        self.range.end.row = grand;
        Ok(())
    }

    /// The total rows, when they are as Subtotal makes them: each adds up rows between the total
    /// before it and itself, and they are grouped under it or give it its caption. One that adds up
    /// the rows of earlier totals too needs both.
    fn total_rows(&self, sh: &Sheet) -> Result<Totals> {
        let mut found = Totals::new();
        let mut group_start = self.first_record();
        for row in self.first_record()..=self.range.end.row {
            let Some(total) = self.total_at(sh, row) else { continue };
            let start = total.rows.map_or(row, |(first, _)| self.group_start(sh, &found, row, first));
            let is_of_its_group = |_| {
                if start >= group_start {
                    self.is_outlined(sh, row) || names_in(sh, row).next().is_none() || self.is_named_after_its_group(sh, row)
                } else {
                    self.is_outlined(sh, row) && self.is_named(sh, row) && self.holds_whole_groups(sh, &found, start)
                }
            };
            if row != self.range.end.row && !total.rows.is_none_or(is_of_its_group) {
                return Err(bad(CMD, format!("row {} holds a total that isn't of the group above it; delete or move that row first", row + 1)));
            }
            found.insert(row, Total { formula: total, start });
            group_start = row + 1;
        }
        Ok(found)
    }

    /// The first row of a total's group: the one after the total above the rows it adds up, past
    /// the totals of finer groups added on top of them.
    fn group_start(&self, sh: &Sheet, earlier: &Totals, row: u32, first: u32) -> u32 {
        let caption_col = |row: u32| captions_in(sh, row).next().map(|(col, _)| col);
        let is_finer = |above: u32| outline_level(sh, above) > outline_level(sh, row) && caption_col(above) != caption_col(row);
        let end_of_group_above = earlier.range(..first).rev().map(|(&above, _)| above).find(|above| !is_finer(*above));
        end_of_group_above.map_or(self.first_record(), |above| above + 1).min(first)
    }

    /// Whether the rows from `start` on hold the groups of the `earlier` totals there whole, each with its caption.
    fn holds_whole_groups(&self, sh: &Sheet, earlier: &Totals, start: u32) -> bool {
        earlier.range(start..).all(|(&row, total)| total.formula.rows.is_none() || (total.start >= start && self.is_named(sh, row)))
    }

    fn is_named(&self, sh: &Sheet, row: u32) -> bool {
        self.is_named_after_its_group(sh, row) || names_in(sh, row).any(|name| name == "Grand")
    }

    /// The total in the list's columns, or beside them on a row the list captions.
    fn total_at(&self, sh: &Sheet, row: u32) -> Option<Formula> {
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
        let typed = totals.iter().find_map(|(&row, total)| self.typed_by_user(sh, row, &total.formula, row == grand));
        let lost = typed.map(|at| (at, "the entry")).or_else(|| lost_with_rows(sh, |row| totals.contains_key(&row) && row != grand));
        let Some((at, what)) = lost else { return Ok(()) };
        Err(bad(CMD, format!("replacing the earlier subtotals would delete {what} in {}; move or clear it first", at.a1())))
    }

    /// The first cell of a total row that Subtotal didn't write: it writes one total per column and
    /// one caption. What is beside the list stays when the row is kept.
    fn typed_by_user(&self, sh: &Sheet, row: u32, total: &Formula, kept: bool) -> Option<CellRef> {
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

    /// The grouping field's column, unless totals fill it.
    fn group_caption_col(&self) -> Option<u32> {
        Some(self.group_col).filter(|col| !self.total_cols.contains(col))
    }

    fn caption_col(&self, sh: &Sheet, totals: &Totals) -> Option<u32> {
        let holds_only_captions = |col: &u32| {
            let over_list = RangeRef::new(CellRef::new(self.range.start.row, *col), CellRef::new(self.range.end.row, *col));
            sh.cells.iter_range(over_list).all(|(at, cell)| totals.contains_key(&at.row) || !cell.has_content())
        };
        let is_free = |col: &u32| self.has_col(*col) && !self.total_cols.contains(col);
        self.group_caption_col().or_else(|| caption_cols(sh, totals).into_iter().filter(is_free).find(holds_only_captions))
    }
}

/// The columns that hold the captions of the totals.
fn caption_cols(sh: &Sheet, totals: &Totals) -> BTreeSet<u32> {
    totals.keys().flat_map(|&row| captions_in(sh, row).map(|(col, _)| col)).collect()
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
    captions_in(sh, row).map(|(_, name)| name)
}

fn captions_in(sh: &Sheet, row: u32) -> impl Iterator<Item = (u32, &str)> + '_ {
    row_content(sh, row).filter_map(|(col, cell)| Some((col, caption_name(cell)?)))
}

/// The total a `SUBTOTAL(n, cells)` in `at` makes, when the cells are above it in its own column.
fn subtotal_of_rows_above(at: CellRef, cell: &Cell) -> Option<Formula> {
    let formula = cell.formula.as_ref().filter(|f| f.array.is_none())?;
    formula.with_expr(|expr| {
        let Expr::Call(name, args) = expr else { return None };
        match args.as_slice() {
            _ if name != "SUBTOTAL" => None,
            [Expr::Number(function), Expr::Error(CellError::Ref)] => Some(Formula { function: *function, rows: None }),
            [Expr::Number(function), Expr::Ref(r)] if r.sheet == SheetSel::Current => {
                let cells = r.range();
                let above = cells.start.col == at.col && cells.end.col == at.col && cells.end.row < at.row;
                above.then_some(Formula { function: *function, rows: Some((cells.start.row, cells.end.row)) })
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

/// The first of the grand totals that end the list at `last`, one per kept Subtotal.
fn first_grand_total(sh: &Sheet, totals: &Totals, last: u32) -> u32 {
    let start_of = |row: u32| totals.get(&row).map(|total| total.start);
    let is_grand = |row: &u32| {
        start_of(*row).is_some()
            && start_of(*row) == start_of(last)
            && outline_level(sh, *row) == outline_level(sh, last)
            && names_in(sh, *row).any(|name| name == "Grand")
    };
    (0..=last).rev().take_while(is_grand).last().unwrap_or(last)
}

fn outline_level(sh: &Sheet, row: u32) -> u8 {
    sh.rows.get(&row).map_or(0, |line| line.outline)
}

/// Whether the outline has some of `rows` deeper than `total`, as Subtotal groups them.
fn is_grouped_under(sh: &Sheet, rows: (u32, u32), total: u32) -> bool {
    sh.rows.range(rows.0..=rows.1).any(|(_, line)| line.outline > outline_level(sh, total))
}

/// Shows the rows a collapsed total hid again, except those a filter hides.
fn show_collapsed_rows(s: &mut Session, sheet: usize, totals: &Totals) -> Result<()> {
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let filtered = rows_hidden_by_filters(wb, sheet);
    let last_below = |row: u32, last: u32| (last + 1..row).take_while(|between| totals.contains_key(between)).last().unwrap_or(last);
    let grouped: Vec<_> = totals
        .iter()
        .filter_map(|(&row, total)| total.formula.rows.map(|(first, last)| (row, first, last_below(row, last))))
        .filter(|&(row, a, b)| is_grouped_under(sh, (a, b), row))
        .map(|(row, a, b)| (row, a, b, (a..=b).all(|row| sh.is_row_hidden(row))))
        .collect();
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        for (row, a, b, mut collapsed) in grouped {
            // A row added right above the total takes its collapsed mark, or loses it.
            for (_, line) in sh.rows.range_mut(b + 1..=row) {
                collapsed |= std::mem::take(&mut line.collapsed);
            }
            if collapsed {
                sh.rows.range_mut(a..=b).filter(|(row, _)| !filtered.contains(row)).for_each(|(_, line)| set_hidden(line, false));
            }
        }
        cx.structural = true; // rows shown again count in SUBTOTAL(10x)
        Ok(())
    })
}

/// Puts the records added since under the totals of their groups, the outer ones first.
fn group_added_records(s: &mut Session, sheet: usize, totals: &Totals) -> Result<()> {
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        for (&total_row, total) in totals.iter().rev() {
            let level = outline_level(sh, total_row);
            for row in (total.start..total_row).filter(|row| !totals.contains_key(row)) {
                let line = sh.rows.entry(row).or_default();
                line.outline = line.outline.max(level + 1).min(MAX_LEVEL);
            }
        }
        cx.structural = true;
        Ok(())
    })
}

/// Takes back the outline level each total gave its rows. Totals side by side at one level share it.
fn ungroup_totalled_rows(s: &mut Session, sheet: usize, totals: &Totals) -> Result<()> {
    let sh = s.doc()?.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let grouped: Vec<_> = totals.iter().map(|(&row, total)| (outline_level(sh, row), total.start, row)).collect();
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        let mut done_to: HashMap<u8, u32> = HashMap::new();
        for (level, start, total_row) in grouped {
            let done = done_to.entry(level).or_default();
            let rows = start.max(*done).min(total_row)..total_row;
            sh.rows.range_mut(rows).filter(|(_, line)| line.outline > level).for_each(|(_, line)| line.outline -= 1);
            *done = total_row;
        }
        cx.structural = true;
        Ok(())
    })
}
