use super::graph::{HashMap, HashSet, Key};
use super::{Evaluator, Host, SavedFormula, SavedFormulaReason, Workbook, stack_position};
use crate::eval::NameLookup;
use crate::spill_index::{Cover, SpillIndex};
use gridcraft_core::{Array, CellError, CellRef, RangeRef, Value};
use gridcraft_formula::{BinOp, Expr, RefKind, SheetSel, UnOp};

/// Formulas a formula may calculate on demand one inside the other (each needing one another's
/// value before it is done). Each level takes stack, so a chain deeper than this is suspended and
/// calculated from the top instead (see [`PassHost::calculate`]): long dependency chains calculate
/// whatever order they come in, with bounded stack.
const MAX_NESTED: usize = 64;

/// Formula evaluations iterative calculation may spend on one recalculation (passes × formulas
/// evaluated again), however high Maximum Iterations is.
const MAX_ITERATION_WORK: usize = 10_000_000;
/// A block's results by last row: its sum and count, or `None` when it can't be summed from constants.
type BlockSums = std::collections::BTreeMap<u32, Option<(f64, u64)>>;

pub(super) struct PassHost<'a> {
    wb: &'a Workbook,
    exprs: &'a HashMap<Key, std::sync::Arc<Expr>>,
    pub(super) results: HashMap<Key, Value>,
    pub(super) saved_formulas: Option<&'a HashMap<Key, SavedFormula>>,
    pub(super) retained: Option<&'a mut HashMap<Key, SavedFormulaReason>>,
    pending: HashSet<Key>,
    in_progress: HashSet<Key>,
    /// New spills found during the pass: anchor → array.
    pub(super) spills: HashMap<Key, std::sync::Arc<Array>>,
    /// Where the areas in `spills` are, so a read finds the ones it meets without scanning them all.
    spill_index: SpillIndex,
    /// Used range per sheet: the workbook doesn't change during a pass, and working it out walks
    /// every row, so once per sheet rather than once per range read.
    used: HashMap<usize, Option<RangeRef>>,
    rng: &'a mut u64,
    /// Who held a spill before the calculation; unset: every formula did (reading order decides).
    pub(super) standing: Option<&'a super::Standing>,
    now: f64,
    cycle: bool,
    pub(super) cycles: Vec<Key>,
    pub(super) depth: usize,
    /// A formula needed at [`MAX_NESTED`] levels deep: the evaluations in progress are abandoned
    /// and it is calculated first.
    suspend: Option<Key>,
    /// Formulas whose evaluation was abandoned for another one, to be calculated again after it.
    /// They all need it, so reading one of them while it is calculated is a circular reference,
    /// as reading a formula in progress is.
    waiting: HashSet<Key>,
    /// The formulas abandoned since the last suspension.
    abandoned: Vec<Key>,
    /// Other formulas read at [`MAX_NESTED`] levels deep by the evaluations being abandoned. They
    /// are calculated along with the suspended one, rather than one per restart (a wide range
    /// read at the limit would restart the abandoned evaluations once per cell in it).
    also: Vec<Key>,
    /// Suspensions so far (tests check that a wide read at the limit needs one, not one per cell).
    #[cfg(test)]
    pub(super) suspensions: usize,
    /// Spilled values looked at by range reads (tests check that a read outside a large spill
    /// looks at none of it).
    #[cfg(test)]
    pub(super) spill_visits: usize,
    /// Number of value slots allocated by dense range reads.
    #[cfg(test)]
    pub(super) materialized_range_cells: usize,
    /// Candidate/tree probe steps performed by deferred blank-cell spill lookups.
    #[cfg(test)]
    pub(super) spill_probe_visits: usize,
    /// Initialization work steps performed while building `pending_spillers`.
    #[cfg(test)]
    pub(super) spill_init_visits: usize,
    /// The formulas in `cycles`.
    cycle_seen: HashSet<Key>,
    /// Active spill candidates with uncertain coverage skipped while computing another cell in
    /// non-iterative mode: `anchor -> target blank cells`. Checked when `anchor` finishes so it is
    /// added to `cycles` only if its final spill actually covers one of those targets.
    deferred_spill_cycles: HashMap<Key, HashSet<CellRef>>,
    /// Monotonic counter incremented whenever a new unblocked spill is added to `self.spills`.
    spill_epoch: u64,
    /// Iterative calculation: a circular reference reads the cell's previous value instead of
    /// giving `#CIRC!`.
    pub(super) iterate: bool,
    /// Values from the previous iteration; cells not in it read their stored value.
    prev: HashMap<Key, Value>,
    /// Formulas being evaluated, innermost last (kept only when iterating).
    stack: Vec<Key>,
    /// Formulas found on a circular reference (when iterating).
    pub(super) members: HashSet<Key>,
    /// Results that read a previous value, directly or through other formulas.
    pub(super) tainted: HashSet<Key>,
    /// Whether the formula being evaluated has read a previous value.
    taint: bool,
    /// "Set precision as displayed" is on: results are rounded to their cells' formats before
    /// they are stored or read by other formulas.
    precision: Option<crate::DisplayedPrecision>,
    /// `stack_position()` where the outermost formula being calculated started.
    pub(super) stack_top: usize,
    /// Whether an evaluation ran past the stack budget since the innermost formula started.
    out_of_stack: bool,
    /// Sum and count of blocks that hold only constants, for `range_sum`. Keyed by sheet, first
    /// cell and last column; each value maps a last row to the block's result (`None`: the block
    /// has a formula, a Python cell, an error value or a spilled value, so every longer one has too).
    sums: HashMap<(usize, CellRef, u32), BlockSums>,
    /// The kept results of the Python cells in the pass: a Python cell isn't evaluated, its
    /// result is laid out (an array spills from the cell, as a formula's does). Each one is in
    /// `pending` until it is laid out, so a formula that reads it first gets its new value.
    python: HashMap<Key, Value>,
    /// Finds the workbook's names for the round (see [`NameLookup`]); built again in each round.
    name_lookup: NameLookup,
    /// Pending cells that may spill (or hold a stored/legacy/Python spill), indexed per sheet
    /// with fixed-area spatial lookup and reachability-pruned dynamic bounds on the first
    /// unoccupied deferred range read.
    pub(super) pending_spillers: Option<HashMap<usize, SheetPendingSpillers>>,
    /// Active callers captured while speculatively resolving outside pending spillers for blank
    /// criteria cells: hitting any key in this set aborts the speculative evaluation cleanly
    /// without recording a circular reference.
    speculative_outer: Option<HashSet<Key>>,
    /// Set when a speculative outside-spiller evaluation hit an outer active caller or stack
    /// limit and must unwind without committing partial results.
    speculative_aborted: bool,
    /// Set alongside `speculative_aborted` when the abort came from `STACK_BUDGET` or `MAX_NESTED`
    /// rather than a dependency on `speculative_outer`, so callers suspend or report unresolved
    /// instead of treating the spiller as resolved.
    speculative_stack_abort: bool,
    /// `depth` at entry to the current `try_compute_spiller` worklist so nested `out_of_stack`
    /// suspensions unwind to the speculative worklist without looping on its outermost frame.
    speculative_base_depth: usize,
    /// Set for a one-shot evaluation by `evaluate_expr_at` (behind `evaluate_expr` and
    /// `evaluate_inner_expr`: a conditional format per painted cell, a validation, a filter
    /// criterion per row) and by `evaluate_bounded` (a validation list's search source), which get a
    /// fresh host at every call: `name_expr` then scans the workbook's names at every lookup instead
    /// of going through `name_lookup`, whose index would cost a String and a hash insert per defined
    /// name at each call.
    pub(super) one_shot: bool,
}

impl<'a> PassHost<'a> {
    pub(super) fn new(wb: &'a Workbook, exprs: &'a HashMap<Key, std::sync::Arc<Expr>>, rng: &'a mut u64, now: f64) -> Self {
        PassHost {
            wb,
            exprs,
            results: HashMap::with_capacity_and_hasher(exprs.len(), Default::default()),
            saved_formulas: None,
            retained: None,
            pending: exprs.keys().copied().collect(),
            in_progress: HashSet::default(),
            spills: HashMap::default(),
            spill_index: SpillIndex::default(),
            used: HashMap::default(),
            rng,
            standing: None,
            now,
            cycle: false,
            cycles: vec![],
            depth: 0,
            suspend: None,
            waiting: HashSet::default(),
            abandoned: Vec::new(),
            also: Vec::new(),
            #[cfg(test)]
            suspensions: 0,
            #[cfg(test)]
            spill_visits: 0,
            #[cfg(test)]
            materialized_range_cells: 0,
            #[cfg(test)]
            spill_probe_visits: 0,
            #[cfg(test)]
            spill_init_visits: 0,
            cycle_seen: HashSet::default(),
            deferred_spill_cycles: HashMap::default(),
            spill_epoch: 0,
            iterate: false,
            prev: HashMap::default(),
            stack: Vec::new(),
            members: HashSet::default(),
            tainted: HashSet::default(),
            taint: false,
            precision: wb.calc.precision_as_displayed.then(crate::DisplayedPrecision::new),
            stack_top: 0,
            out_of_stack: false,
            sums: HashMap::default(),
            python: HashMap::default(),
            name_lookup: NameLookup::default(),
            pending_spillers: None,
            speculative_outer: None,
            speculative_aborted: false,
            speculative_stack_abort: false,
            speculative_base_depth: 0,
            one_shot: false,
        }
    }

    /// Adds the dirty Python cells of the pass and their kept results: like the formulas, they
    /// are pending until laid out, so every read path calculates them before reading them.
    pub(super) fn with_python(mut self, python: HashMap<Key, Value>) -> Self {
        self.pending.extend(python.keys().copied());
        self.python = python;
        self
    }
}

/// Most spill areas a range read meets before they are checked for overlapping one another by
/// walking all of the pass's spills instead of comparing pairs.
const MAX_UNORDERED_HITS: usize = 16;

/// Whether an array at `anchor` covers `c`.
fn spill_covers(anchor: CellRef, arr: &Array, c: CellRef) -> bool {
    c.row >= anchor.row && c.col >= anchor.col && ((c.row - anchor.row) as usize) < arr.rows && ((c.col - anchor.col) as usize) < arr.cols
}

/// Whether two of the spill areas anchored at `hits` share a cell inside `range`.
fn spill_hits_overlap(index: &SpillIndex, sheet: usize, hits: &[CellRef], range: RangeRef) -> bool {
    let rects: Vec<RangeRef> = hits.iter().filter_map(|a| index.area(sheet, *a)).filter(|(_, empty)| !empty).map(|(r, _)| r).collect();
    rects.iter().enumerate().any(|(i, a)| {
        rects.iter().skip(i + 1).any(|b| {
            a.intersects(b)
                && RangeRef::new(
                    CellRef::new(a.start.row.max(b.start.row), a.start.col.max(b.start.col)),
                    CellRef::new(a.end.row.min(b.end.row), a.end.col.min(b.end.col)),
                )
                .intersects(&range)
        })
    })
}

/// Whether an array result at `k` can't spill: it is in a table (a one-value result is shown
/// there, as in Excel), or its area runs off the sheet,
/// overlaps merged cells, holds other cells, or the spill of another formula that outranks it on
/// a cell they share (see `Standing`; unless that formula is recalculated in this pass, and so
/// may spill elsewhere now). A spill it outranks gives way to it when written back.
fn spill_blocked(host: &PassHost<'_>, (sheet, anchor): Key, a: &Array) -> bool {
    let Some(sh) = host.wb.sheet(sheet) else { return false };
    let end =
        CellRef::new(anchor.row.saturating_add((a.rows as u32).saturating_sub(1)), anchor.col.saturating_add((a.cols as u32).saturating_sub(1)));
    let range = RangeRef::new(anchor, end);
    let own = sh.spill_ranges.get(&anchor);
    let default = super::Standing::default();
    let standing = host.standing.unwrap_or(&default);
    let spilled_over = |c: CellRef| {
        !own.is_some_and(|o| o.contains(c))
            && sh.spill_ranges.iter().any(|(o, r)| {
                // A formula or Python cell recalculated in this pass lays its array out again.
                *o != anchor
                    && r.contains(c)
                    && !host.exprs.contains_key(&(sheet, *o))
                    && !host.python.contains_key(&(sheet, *o))
                    && standing.outranks_at(((sheet, *o), Some(*r)), ((sheet, anchor), own.copied()), c)
            })
    };
    end.row >= gridcraft_core::MAX_ROWS
        || end.col >= gridcraft_core::MAX_COLS
        || sh.merges.iter().any(|m| m.intersects(&range))
        || (a.data.len() > 1 && sh.tables.iter().any(|t| t.range.contains(anchor)))
        || sh.cells.iter_range(range).any(|(c, cell)| c != anchor && (!cell.value.is_empty() || cell.formula.is_some()))
        || sh.spill.range(range.start..=range.end).any(|(c, _)| range.contains(*c) && spilled_over(*c))
}

/// Whether `arr`, anchored at `anchor`, would spill exactly what the sheet already holds over
/// `range`: the same area, nothing new in the way, and the same values.
pub(super) fn spills_as_before(sheet: &gridcraft_model::Sheet, anchor: CellRef, range: RangeRef, arr: &Array) -> bool {
    let end =
        CellRef::new(anchor.row.saturating_add((arr.rows as u32).saturating_sub(1)), anchor.col.saturating_add((arr.cols as u32).saturating_sub(1)));
    RangeRef::new(anchor, end) == range
        && !sheet.merges.iter().any(|m| m.intersects(&range))
        && (arr.data.len() <= 1 || !sheet.tables.iter().any(|t| t.range.contains(anchor)))
        && range
            .iter()
            .enumerate()
            .all(|(i, c)| c == anchor || (!sheet.cells.has(c) && sheet.spill.get(&c) == Some(arr.data.get(i).unwrap_or(&Value::Empty))))
}

/// The spilled values `sheet` stores inside `range`, passed to `f` until it returns false. Values
/// outside the range are not walked: with fewer rows in the range than spilled values, each row
/// is looked up on its own; otherwise one ordered scan visits each spilled value at most once.
/// Returns how many values were looked at.
fn stored_spill_in<'s>(sheet: &'s gridcraft_model::Sheet, range: RangeRef, f: &mut dyn FnMut(CellRef, &'s Value) -> bool) -> usize {
    let mut seen = 0usize;
    if sheet.spill.is_empty() {
        return 0;
    }
    if (range.height() as usize) < sheet.spill.len() {
        for row in range.start.row..=range.end.row {
            for (c, v) in sheet.spill.range(CellRef::new(row, range.start.col)..=CellRef::new(row, range.end.col)) {
                seen += 1;
                if !f(*c, v) {
                    return seen;
                }
            }
        }
    } else {
        for (c, v) in sheet.spill.range(range.start..=range.end) {
            seen += 1;
            if range.contains(*c) && !f(*c, v) {
                return seen;
            }
        }
    }
    seen
}

impl PassHost<'_> {
    fn range_has_spill(&mut self, sheet: usize, range: RangeRef) -> bool {
        let mut arrays = Vec::new();
        self.spill_index.meeting(sheet, range, &mut arrays);
        if !arrays.is_empty() {
            return true;
        }
        let Some(sh) = self.wb.sheet(sheet) else { return false };
        let mut stored = false;
        let _seen = stored_spill_in(sh, range, &mut |_, _| {
            stored = true;
            false
        });
        #[cfg(test)]
        {
            self.spill_visits += _seen;
        }
        stored
    }

    /// Calculates `k` (and the formulas it reads) with bounded stack: when [`Self::compute`] would
    /// go deeper than [`MAX_NESTED`], it suspends what is in progress, the formula it needed is
    /// calculated from here, then the suspended ones again (reading the results kept so far).
    pub(super) fn calculate(&mut self, k: Key) {
        // Formulas to calculate, innermost last, each with the ones abandoned to calculate the
        // next.
        let mut work: Vec<(Key, Vec<Key>)> = vec![(k, Vec::new())];
        while let Some(&(top, _)) = work.last() {
            self.compute(top);
            match self.suspend.take() {
                Some(next) => {
                    #[cfg(test)]
                    {
                        self.suspensions += 1;
                    }
                    let held = std::mem::take(&mut self.abandoned);
                    self.waiting.extend(held.iter().copied());
                    if let Some(entry) = work.last_mut() {
                        entry.1 = held;
                    }
                    // The other formulas read at the limit are calculated after `next`, before the
                    // held evaluations restart. Each has nothing held of its own, so the held ones
                    // are released only when the last of them is done.
                    let mut seen: HashSet<Key> = HashSet::default();
                    seen.insert(next);
                    for s in std::mem::take(&mut self.also) {
                        if seen.insert(s) {
                            work.push((s, Vec::new()));
                        }
                    }
                    work.push((next, Vec::new()));
                }
                None => {
                    work.pop();
                    if let Some(entry) = work.last_mut() {
                        for a in entry.1.drain(..) {
                            self.waiting.remove(&a);
                        }
                    }
                }
            }
        }
    }

    fn compute(&mut self, k: Key) -> Value {
        if let Some(v) = self.results.get(&k) {
            let v = v.clone();
            if self.iterate && self.tainted.contains(&k) {
                self.taint = true;
            }
            return v;
        }
        if let Some(result) = self.python.get(&k).cloned() {
            return self.python_result(k, result);
        }
        let Some(expr) = self.exprs.get(&k) else {
            return self.wb.sheet(k.0).map(|s| s.value(k.1)).unwrap_or_default();
        };
        if self.suspend.is_some() {
            // Unwinding to `calculate`: the value is thrown away. A formula read at the limit is
            // calculated with the suspended one, so the evaluations are not restarted for each.
            if self.depth >= MAX_NESTED && !self.in_progress.contains(&k) && !self.waiting.contains(&k) {
                self.also.push(k);
            }
            return Value::Error(CellError::Calc);
        }
        if self.speculative_aborted {
            return Value::Error(CellError::Calc);
        }
        if self.speculative_outer.as_ref().is_some_and(|outer| outer.contains(&k)) {
            self.speculative_aborted = true;
            return Value::Error(CellError::Calc);
        }
        if self.in_progress.contains(&k) || self.waiting.contains(&k) {
            self.cycle = true;
            if self.iterate {
                return self.circular_read(k);
            }
            // Once each, though a suspended evaluation meets it again.
            if self.cycle_seen.insert(k) {
                self.cycles.push(k);
            }
            return Value::Error(CellError::Circ);
        }
        if self.depth >= MAX_NESTED {
            self.suspend = Some(k);
            return Value::Error(CellError::Calc);
        }
        if self.depth == 0 {
            self.stack_top = stack_position();
        }
        self.in_progress.insert(k);
        self.depth += 1;
        let outer_taint = std::mem::replace(&mut self.taint, false);
        if self.iterate {
            self.stack.push(k);
        }
        let expr = std::sync::Arc::clone(expr);
        let outer_out_of_stack = std::mem::replace(&mut self.out_of_stack, false);
        let saved = self.saved_formulas.and_then(|formulas| formulas.get(&k));
        let v = {
            let mut ev = Evaluator::new(self, k.0, k.1);
            if saved.is_some() {
                ev.track_unavailable();
            }
            ev.value_root(&expr)
        };
        let out_of_stack = std::mem::replace(&mut self.out_of_stack, outer_out_of_stack);
        let min_suspend_depth = if self.speculative_outer.is_some() { self.speculative_base_depth + 1 } else { 1 };
        let spec_stack_abort = out_of_stack && self.speculative_outer.is_some() && self.depth <= min_suspend_depth;
        if self.speculative_aborted || spec_stack_abort {
            self.speculative_aborted = true;
            if spec_stack_abort {
                self.speculative_stack_abort = true;
            }
            return self.unwind_compute(k, outer_taint, false);
        }
        if out_of_stack && self.depth > min_suspend_depth && self.suspend.is_none() {
            // It ran out of the stack left below the formulas that read it: it is calculated
            // from the top instead, as a formula needed at `MAX_NESTED` levels deep is.
            self.suspend = Some(k);
            return self.unwind_compute(k, outer_taint, false);
        }
        if self.suspend.is_some() {
            // Abandoned: `calculate` evaluates this formula again once the one it needs is done.
            return self.unwind_compute(k, outer_taint, true);
        }
        // Resolve the fallback before storing the value or letting dependents read it.
        let v = if let Some(saved) = saved {
            let (value, reason) = saved.resolve(v);
            if let Some(retained) = &mut self.retained {
                if let Some(reason) = reason {
                    retained.insert(k, reason);
                } else {
                    retained.remove(&k);
                }
            }
            value
        } else {
            v
        };
        // A legacy array formula fills the range it was entered in.
        let legacy = self.wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_ref()).and_then(|f| f.array);
        let v = match legacy {
            Some(range) => fit_to_range(v, range),
            None => v,
        };
        self.depth -= 1;
        self.in_progress.remove(&k);
        self.pending.remove(&k);
        self.mark_spiller_resolved(k);
        if self.iterate {
            self.stack.pop();
            if self.taint {
                self.tainted.insert(k);
            } else {
                self.tainted.remove(&k);
            }
        }
        self.taint |= outer_taint;
        // A blank cell shows as 0 in a formula's result, inside an array as well (`=A1:A3`,
        // FILTER or SORT of a range with blanks). GROUPBY and PIVOTBY lay out blank cells
        // of their own, which stay blank.
        let keep_blanks = matches!(&*expr, Expr::Call(n, _) if matches!(n.as_str(), "GROUPBY" | "PIVOTBY"));
        let v = match v {
            Value::Array(a) => {
                let a = if keep_blanks || !a.data.iter().any(|x| matches!(x, Value::Empty)) {
                    a
                } else {
                    let data = a.data.iter().map(|x| if matches!(x, Value::Empty) { Value::Number(0.0) } else { x.clone() }).collect();
                    Array::new(a.rows, a.cols, data).map(std::sync::Arc::new).unwrap_or(a)
                };
                // Precision as displayed: each element takes the format of the cell it lands in.
                let a = match self.precision.as_mut() {
                    Some(p) if a.data.iter().any(|x| matches!(x, Value::Number(_))) => {
                        let cols = a.cols.max(1);
                        let data = a
                            .data
                            .iter()
                            .enumerate()
                            .map(|(i, x)| {
                                let at = CellRef::new(k.1.row.saturating_add((i / cols) as u32), k.1.col.saturating_add((i % cols) as u32));
                                p.round_value(self.wb, k.0, at, x.clone())
                            })
                            .collect();
                        Array::new(a.rows, a.cols, data).map(std::sync::Arc::new).unwrap_or(a)
                    }
                    _ => a,
                };
                // A dynamic-array formula anchors a spill range even while its result is one
                // value -- a FILTER matching one row, a SORT or UNIQUE over one item -- so `C1#`
                // is the 1 x 1 range and `ROWS(C1#)` is 1, as in Excel (#1491). A formula that
                // returns a scalar never reaches this arm, so it does not become an anchor.
                self.spill_index.insert(k, a.rows, a.cols);
                self.spills.insert(k, a.clone());
                a.data.first().cloned().unwrap_or_default()
            }
            Value::Empty => Value::Number(0.0),
            v @ Value::Number(_) => match self.precision.as_mut() {
                Some(p) => p.round_value(self.wb, k.0, k.1, v),
                None => v,
            },
            v => v,
        };
        // An array that can't spill is #SPILL! for the formulas evaluated after it in this pass too.
        let v = match self.spills.get(&k) {
            Some(a) if spill_blocked(self, k, a) => {
                self.spills.remove(&k);
                self.spill_index.remove(k);
                Value::Error(CellError::Spill)
            }
            Some(_) => {
                self.spill_epoch = self.spill_epoch.saturating_add(1);
                v
            }
            None => v,
        };
        self.record_deferred_spill_cycle(k);
        self.results.insert(k, v.clone());
        v
    }

    /// Records `k` as circular if an active-anchor blank-cell read deferred a cycle check for `k`
    /// and `k`'s final unblocked spill actually covers one of those target cells.
    fn record_deferred_spill_cycle(&mut self, k: Key) {
        if let Some(targets) = self.deferred_spill_cycles.remove(&k)
            && let Some(arr) = self.spills.get(&k)
            && targets.iter().any(|&target| spill_covers(k.1, arr, target))
        {
            self.cycle = true;
            if self.cycle_seen.insert(k) {
                self.cycles.push(k);
            }
        }
    }

    /// A Python cell's kept result as its value: an array spills from the cell unless it is
    /// blocked, malformed or larger than [`gridcraft_model::python::MAX_RESULT_CELLS`] (only a
    /// crafted file holds one), which shows `#SPILL!`.
    fn python_result(&mut self, k: Key, result: Value) -> Value {
        self.pending.remove(&k);
        self.mark_spiller_resolved(k);
        let v = match result {
            Value::Array(a) => {
                let sane = a.rows >= 1
                    && a.cols >= 1
                    && a.rows.checked_mul(a.cols).is_some_and(|n| n == a.data.len() && n <= gridcraft_model::python::MAX_RESULT_CELLS);
                if sane {
                    self.spill_index.insert(k, a.rows, a.cols);
                    self.spills.insert(k, a.clone());
                    a.data.first().cloned().unwrap_or_default()
                } else {
                    Value::Error(CellError::Spill)
                }
            }
            v => v,
        };
        let v = match self.spills.get(&k) {
            Some(a) if spill_blocked(self, k, a) => {
                self.spills.remove(&k);
                self.spill_index.remove(k);
                Value::Error(CellError::Spill)
            }
            Some(_) => {
                self.spill_epoch = self.spill_epoch.saturating_add(1);
                v
            }
            None => v,
        };
        self.results.insert(k, v.clone());
        v
    }

    /// Restores call-frame state when `compute` unwinds without committing a result.
    fn unwind_compute(&mut self, k: Key, outer_taint: bool, abandon: bool) -> Value {
        self.depth -= 1;
        self.in_progress.remove(&k);
        self.deferred_spill_cycles.remove(&k);
        if abandon {
            self.abandoned.push(k);
        }
        if self.iterate {
            self.stack.pop();
        }
        self.taint = outer_taint;
        Value::Error(CellError::Calc)
    }

    /// Evaluates pending spiller `k` speculatively with a local iterative worklist so deep acyclic
    /// chains (`> MAX_NESTED`) resolve cleanly, while any dependency on an outer active/waiting
    /// caller aborts without committing partial results or recording `#CIRC!`.
    ///
    /// Returns `true` if `k` could not be evaluated because it hit `STACK_BUDGET` at top-level
    /// caller depth (`depth <= 1`) where the caller cannot suspend for a fresh stack budget.
    fn try_compute_spiller(&mut self, k: Key) -> bool {
        if self.suspend.is_some()
            || self.speculative_aborted
            || !self.pending.contains(&k)
            || self.in_progress.contains(&k)
            || self.waiting.contains(&k)
        {
            return false;
        }
        if self.depth >= MAX_NESTED {
            let min_suspend_depth = if self.speculative_outer.is_some() { self.speculative_base_depth + 1 } else { 1 };
            if self.depth > min_suspend_depth {
                self.out_of_stack = true;
            } else {
                self.speculative_aborted = true;
                self.speculative_stack_abort = true;
            }
            return false;
        }
        let mut outer: HashSet<Key> = HashSet::with_capacity_and_hasher(self.in_progress.len() + self.waiting.len(), Default::default());
        outer.extend(self.in_progress.iter().copied());
        outer.extend(self.waiting.iter().copied());
        let prev_outer = self.speculative_outer.replace(outer);
        let prev_aborted = std::mem::replace(&mut self.speculative_aborted, false);
        let prev_stack_abort = std::mem::replace(&mut self.speculative_stack_abort, false);
        let prev_base_depth = std::mem::replace(&mut self.speculative_base_depth, self.depth);
        let prev_taint = self.taint;
        let prev_abandoned = std::mem::take(&mut self.abandoned);
        let prev_also = std::mem::take(&mut self.also);

        let mut work: Vec<(Key, Vec<Key>)> = vec![(k, Vec::new())];
        while let Some(&(top, _)) = work.last() {
            self.compute(top);
            if self.speculative_aborted {
                self.suspend = None;
                self.abandoned.clear();
                self.also.clear();
                break;
            }
            match self.suspend.take() {
                Some(next) => {
                    #[cfg(test)]
                    {
                        self.suspensions += 1;
                    }
                    let held = std::mem::take(&mut self.abandoned);
                    self.waiting.extend(held.iter().copied());
                    if let Some(entry) = work.last_mut() {
                        entry.1 = held;
                    }
                    let mut seen: HashSet<Key> = HashSet::default();
                    seen.insert(next);
                    for s in std::mem::take(&mut self.also) {
                        if seen.insert(s) {
                            work.push((s, Vec::new()));
                        }
                    }
                    work.push((next, Vec::new()));
                }
                None => {
                    work.pop();
                    if let Some(entry) = work.last_mut() {
                        for a in entry.1.drain(..) {
                            self.waiting.remove(&a);
                        }
                    }
                }
            }
        }
        for (_, held) in work {
            for a in held {
                self.waiting.remove(&a);
            }
        }
        let stack_abort = self.speculative_stack_abort;
        self.abandoned = prev_abandoned;
        self.also = prev_also;
        self.taint = prev_taint;
        self.speculative_base_depth = prev_base_depth;
        self.speculative_outer = prev_outer;
        if stack_abort {
            if self.speculative_outer.is_some() {
                self.speculative_aborted = true;
                self.speculative_stack_abort = true;
                return false;
            }
            self.speculative_aborted = prev_aborted;
            self.speculative_stack_abort = prev_stack_abort;
            if self.depth > 1 {
                self.out_of_stack = true;
                return false;
            }
            return true;
        }
        self.speculative_aborted = prev_aborted;
        self.speculative_stack_abort = prev_stack_abort;
        false
    }

    /// Marks `k` resolved in `pending_spillers` so future blank-cell queries skip it in O(log S).
    fn mark_spiller_resolved(&mut self, k: Key) {
        if let Some(by_sheet) = self.pending_spillers.as_mut()
            && let Some(sp) = by_sheet.get_mut(&k.0)
        {
            sp.mark_resolved(k.0, k.1);
        }
    }

    /// A formula's previous value for iterative calculation: from the last iteration, else the
    /// value it shows. Blank, and the `#CIRC!` of a loop calculated with iteration off, are 0.
    fn previous(&self, k: Key) -> Value {
        let v = match self.prev.get(&k) {
            Some(v) => v.clone(),
            None => self.wb.sheet(k.0).map(|s| s.value(k.1)).unwrap_or_default(),
        };
        if matches!(v, Value::Empty | Value::Error(CellError::Circ)) { Value::Number(0.0) } else { v }
    }

    /// Reading `k` while it is being evaluated, with iterative calculation on: its previous value.
    /// The formulas around the loop are the ones whose changes decide when iteration stops.
    fn circular_read(&mut self, k: Key) -> Value {
        self.taint = true;
        match self.stack.iter().rposition(|s| *s == k) {
            Some(i) => self.members.extend(self.stack.get(i..).unwrap_or_default().iter().copied()),
            // Too deep to follow: the formula itself is watched.
            None => {
                self.members.insert(k);
            }
        }
        self.previous(k)
    }

    /// Iterative calculation, after a first pass over `order` that met circular references. The
    /// formulas that read a previous value (the loops and what depends on them) are evaluated
    /// again in the same order, each pass starting from the last one's values and reading what it
    /// has already produced (Gauss-Seidel), until no formula on a loop changes by `max_change` or
    /// more, or after `max_iterations` passes in all. Returns the number of passes.
    pub(super) fn iterate_loops(&mut self, order: &[Key], max_iterations: u32, max_change: f64) -> u32 {
        let again: Vec<Key> = order.iter().copied().filter(|k| self.tainted.contains(k)).collect();
        let set: HashSet<Key> = again.iter().copied().collect();
        // Bounds the work whatever Maximum Iterations says.
        let max_passes = u32::try_from(MAX_ITERATION_WORK / again.len().max(1)).unwrap_or(u32::MAX).max(1);
        let mut passes = 1u32;
        while passes < max_iterations.min(max_passes) && !self.converged(max_change) {
            self.prev = again.iter().filter_map(|k| self.results.remove(k).map(|v| (*k, v))).collect();
            self.pending = set.clone();
            self.pending_spillers = None;
            self.deferred_spill_cycles.clear();
            let gone: Vec<Key> = self.spills.keys().filter(|a| set.contains(a)).copied().collect();
            for a in gone {
                self.spills.remove(&a);
                self.spill_index.remove(a);
            }
            for k in &again {
                self.calculate(*k);
            }
            passes += 1;
        }
        passes
    }

    /// Whether every formula on a loop changed by less than `max_change` in the last pass (text,
    /// logical and error values: not at all).
    fn converged(&self, max_change: f64) -> bool {
        self.members.iter().all(|k| {
            let Some(new) = self.results.get(k) else { return true };
            match (new, &self.previous(*k)) {
                (Value::Number(a), Value::Number(b)) => {
                    let d = (a - b).abs();
                    d < max_change || d == 0.0
                }
                (new, old) => new == old,
            }
        })
    }
}

/// A legacy (Ctrl+Shift+Enter) array formula's result fitted to the range it was entered in, as
/// Excel does: a single row or column repeats across the range, a single value fills it, cells
/// past the result show `#N/A`, and a result larger than the range is cut off.
fn fit_to_range(v: Value, range: RangeRef) -> Value {
    if range.count() > crate::eval::MAX_CELLS {
        return Value::Error(CellError::Num);
    }
    let (h, w) = (range.height() as usize, range.width() as usize);
    let Value::Array(a) = v else {
        return if h * w == 1 { v } else { Array::new(h, w, vec![v; h * w]).map(Value::from).unwrap_or(Value::Error(CellError::Value)) };
    };
    if h * w == 1 {
        return a.data.first().cloned().unwrap_or_default();
    }
    let mut data = Vec::with_capacity(h * w);
    for r in 0..h {
        for c in 0..w {
            let (r, c) = (if a.rows == 1 { 0 } else { r }, if a.cols == 1 { 0 } else { c });
            data.push(a.get(r, c).cloned().unwrap_or(Value::Error(CellError::NA)));
        }
    }
    Array::new(h, w, data).map(Value::from).unwrap_or(Value::Error(CellError::Value))
}

impl Host for PassHost<'_> {
    fn workbook(&self) -> &Workbook {
        self.wb
    }
    fn stack_top(&self) -> Option<usize> {
        (self.depth > 1).then_some(self.stack_top)
    }
    fn stack_exhausted(&mut self) {
        self.out_of_stack = true;
    }
    fn is_suspended(&self) -> bool {
        self.suspend.is_some() || self.speculative_aborted || (self.out_of_stack && (self.depth > 1 || self.speculative_outer.is_some()))
    }
    fn spill_epoch(&self) -> u64 {
        self.spill_epoch
    }
    fn cell_value_in_range(&mut self, sheet: usize, within: RangeRef, c: CellRef, work_budget: u64, probes: &mut u64) -> Value {
        if self.speculative_aborted {
            return Value::Error(CellError::Calc);
        }
        let k = (sheet, c);
        if self.pending.contains(&k) || self.results.contains_key(&k) {
            return self.compute(k);
        }
        if self.suspend.is_some() {
            return Value::Error(CellError::Calc);
        }
        if !self.pending.is_empty()
            && let Some(sh) = self.wb.sheet(sheet)
        {
            let occupied = sh.cells.get(c).is_some_and(cell_is_occupied);
            if !occupied {
                if self.pending_spillers.is_none() {
                    let before_init = *probes;
                    let built = build_pending_spillers(self.wb, &self.pending, self.exprs, &self.python, work_budget, probes);
                    #[cfg(test)]
                    {
                        self.spill_init_visits = self.spill_init_visits.saturating_add((*probes - before_init) as usize);
                    }
                    let _ = before_init;
                    match built {
                        Some(map) => self.pending_spillers = Some(map),
                        None => return Value::Error(CellError::Calc),
                    }
                }
                let mut candidates: Vec<(Key, bool)> = Vec::new();
                let mut exhausted = false;
                if let Some(sp) = self.pending_spillers.as_mut().and_then(|m| m.get_mut(&sheet)) {
                    let before = *probes;
                    let query = CandidateQuery { sheet, sh, pending: &self.pending, within, c, work_budget };
                    exhausted = sp.query_candidates(&query, probes, &mut candidates);
                    #[cfg(test)]
                    {
                        self.spill_probe_visits = self.spill_probe_visits.saturating_add((*probes - before) as usize);
                    }
                    let _ = before;
                }
                if exhausted {
                    return Value::Error(CellError::Calc);
                }
                let mut cycle_err = false;
                for (ak, certain_cover) in candidates {
                    if !self.pending.contains(&ak) {
                        continue;
                    }
                    if self.speculative_outer.as_ref().is_some_and(|outer| outer.contains(&ak)) {
                        self.speculative_aborted = true;
                        return Value::Error(CellError::Calc);
                    }
                    let active = self.in_progress.contains(&ak) || self.waiting.contains(&ak);
                    if active && !certain_cover && !self.iterate {
                        if self.suspend.is_none() && !self.speculative_aborted {
                            self.deferred_spill_cycles.entry(ak).or_default().insert(c);
                        }
                        continue;
                    }
                    let v = self.compute(ak);
                    if self.speculative_aborted {
                        return Value::Error(CellError::Calc);
                    }
                    if self.suspend.is_some() {
                        continue;
                    }
                    if certain_cover && active && !self.iterate && v == Value::Error(CellError::Circ) {
                        cycle_err = true;
                    }
                }
                if self.suspend.is_some() || self.speculative_aborted {
                    return Value::Error(CellError::Calc);
                }
                if cycle_err {
                    return Value::Error(CellError::Circ);
                }
            }
        }
        self.cell_value(sheet, c)
    }
    fn resolve_pending_spills_in_range(&mut self, sheet: usize, rect: RangeRef, work_budget: u64, probes: &mut u64) -> bool {
        if self.suspend.is_some() || self.speculative_aborted || self.pending.is_empty() {
            return false;
        }
        let Some(sh) = self.wb.sheet(sheet) else {
            return false;
        };
        if rect.is_single() && sh.cells.get(rect.start).is_some_and(cell_is_occupied) {
            return false;
        }
        if self.pending_spillers.is_none() {
            let before_init = *probes;
            let built = build_pending_spillers(self.wb, &self.pending, self.exprs, &self.python, work_budget, probes);
            #[cfg(test)]
            {
                self.spill_init_visits = self.spill_init_visits.saturating_add((*probes - before_init) as usize);
            }
            let _ = before_init;
            match built {
                Some(map) => self.pending_spillers = Some(map),
                None => return true,
            }
        }
        let mut candidates: Vec<Key> = Vec::new();
        let mut exhausted = false;
        if let Some(sp) = self.pending_spillers.as_mut().and_then(|m| m.get_mut(&sheet)) {
            let before = *probes;
            let query = RangeCandidateQuery { sheet, sh, pending: &self.pending, rect, work_budget };
            exhausted = sp.query_range_candidates(&query, probes, &mut candidates);
            #[cfg(test)]
            {
                self.spill_probe_visits = self.spill_probe_visits.saturating_add((*probes - before) as usize);
            }
            let _ = before;
        }
        if exhausted {
            return true;
        }
        for ak in candidates {
            if self.try_compute_spiller(ak) {
                return true;
            }
            if self.is_suspended() {
                break;
            }
        }
        false
    }
    /// Found through `name_lookup`, which scans the workbook's names for the round's first lookups
    /// and then indexes them once, as they don't change while it runs (the index is built again in
    /// each round); in a one-shot evaluation always by a scan (see `one_shot`).
    fn name_position(&mut self, name: &str, scope_sheet: usize) -> Option<usize> {
        let wb = self.wb;
        if self.one_shot {
            // See `one_shot`.
            wb.name_position(name, scope_sheet)
        } else {
            self.name_lookup.find(wb, name, scope_sheet)
        }
    }
    /// As `name_position`, for a workbook-qualified `[0]!Name`.
    fn workbook_name_position(&mut self, name: &str) -> Option<usize> {
        let wb = self.wb;
        if self.one_shot { wb.workbook_name_position(name) } else { self.name_lookup.find_workbook(wb, name) }
    }
    fn spill_range(&mut self, sheet: usize, anchor: CellRef) -> Option<RangeRef> {
        let k = (sheet, anchor);
        if !(self.pending.contains(&k) || self.results.contains_key(&k)) {
            return self.wb.sheet(sheet)?.spill_ranges.get(&anchor).copied();
        }
        // Recalculated in this pass: its new array, unless something blocks it (#SPILL!).
        self.compute(k);
        let arr = self.spills.get(&k)?;
        let end = CellRef::new(
            anchor.row.saturating_add((arr.rows as u32).saturating_sub(1)),
            anchor.col.saturating_add((arr.cols as u32).saturating_sub(1)),
        );
        let range = RangeRef::new(anchor, end);
        let sh = self.wb.sheet(sheet)?;
        let blocked = end.row >= gridcraft_core::MAX_ROWS
            || end.col >= gridcraft_core::MAX_COLS
            || sh.cells.iter_range(range).any(|(c, cell)| c != anchor && (cell.formula.is_some() || !cell.value.is_empty()))
            || sh.merges.iter().any(|m| m.intersects(&range));
        (!blocked).then_some(range)
    }
    fn cell_value(&mut self, sheet: usize, c: CellRef) -> Value {
        let k = (sheet, c);
        if self.pending.contains(&k) || self.results.contains_key(&k) {
            return self.compute(k);
        }
        // A cell covered by a spill computed in this pass. Where several overlap, the first in
        // `spills`' iteration order counts, as it always has.
        let covering = match self.spill_index.covering(sheet, c) {
            Cover::None => None,
            Cover::One(a) => self.spills.get_key_value(&(sheet, a)),
            Cover::Many => self.spills.iter().find(|(a, arr)| a.0 == sheet && spill_covers(a.1, arr, c)),
        };
        if let Some((anchor, arr)) = covering {
            let (dr, dc) = ((c.row - anchor.1.row) as usize, (c.col - anchor.1.col) as usize);
            if self.iterate && self.tainted.contains(anchor) {
                self.taint = true;
            }
            return arr.get(dr, dc).cloned().unwrap_or_default();
        }
        self.wb.sheet(sheet).map(|s| s.value(c)).unwrap_or_default()
    }
    fn range_values(&mut self, sheet: usize, range: RangeRef) -> Vec<Value> {
        let (h, w) = (range.height() as usize, range.width() as usize);
        #[cfg(test)]
        {
            self.materialized_range_cells += h * w;
        }
        let mut out = vec![Value::Empty; h * w];
        let Some(sh) = self.wb.sheet(sheet) else { return out };
        // Sparse walk: only stored cells; formula and Python cells that are (or were) dirty go
        // through `compute`, constants are copied straight from the store.
        let mut formulas: Vec<(usize, CellRef)> = Vec::new();
        for (c, cell) in sh.cells.iter_range(range) {
            let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
            if cell.formula.is_some() || cell.py.is_some() {
                formulas.push((i, c));
            } else if let Some(slot) = out.get_mut(i) {
                *slot = cell.value.clone();
            }
        }
        let _seen = stored_spill_in(sh, range, &mut |c, v| {
            let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
            if let Some(slot) = out.get_mut(i)
                && slot.is_empty()
            {
                *slot = v.clone();
            }
            true
        });
        #[cfg(test)]
        {
            self.spill_visits += _seen;
        }
        for (i, c) in formulas {
            let v = self.cell_value(sheet, c);
            if let Some(slot) = out.get_mut(i) {
                *slot = v;
            }
        }
        if !self.spills.is_empty() {
            let mut hits = Vec::new();
            self.spill_index.meeting(sheet, range, &mut hits);
            // Iterating: an array spilled by a formula that read a previous value.
            if self.iterate && hits.iter().any(|a| self.tainted.contains(&(sheet, *a))) {
                self.taint = true;
            }
            // Where areas overlap inside the range, the last in `spills`' iteration order wins,
            // as it always has; otherwise the order doesn't matter.
            let ordered = hits.len() > MAX_UNORDERED_HITS || spill_hits_overlap(&self.spill_index, sheet, &hits, range);
            let mut put = |anchor: CellRef, arr: &Array| {
                if arr.rows == 0 || arr.cols == 0 {
                    return;
                }
                let (r0, c0) = (range.start.row.max(anchor.row), range.start.col.max(anchor.col));
                let r1 = range.end.row.min(anchor.row.saturating_add((arr.rows as u32).saturating_sub(1)));
                let c1 = range.end.col.min(anchor.col.saturating_add((arr.cols as u32).saturating_sub(1)));
                for r in r0..=r1 {
                    for cc in c0..=c1 {
                        if (r, cc) != (anchor.row, anchor.col)
                            && let Some(slot) = out.get_mut((r - range.start.row) as usize * w + (cc - range.start.col) as usize)
                        {
                            *slot = arr.get((r - anchor.row) as usize, (cc - anchor.col) as usize).cloned().unwrap_or_default();
                        }
                    }
                }
            };
            if ordered {
                let wanted: HashSet<Key> = hits.iter().map(|a| (sheet, *a)).collect();
                for (a, arr) in &self.spills {
                    if wanted.contains(a) {
                        put(a.1, arr);
                    }
                }
            } else {
                for a in &hits {
                    if let Some(arr) = self.spills.get(&(sheet, *a)) {
                        put(*a, arr);
                    }
                }
            }
        }
        out
    }
    fn visit_range(&mut self, sheet: usize, range: RangeRef, f: &mut dyn FnMut(&Value) -> bool) -> bool {
        let wb = self.wb;
        let Some(sh) = wb.sheet(sheet) else { return false };
        // Formula and Python cells first, in row-major order like `range_values`: reading one
        // calculates it (a Python cell lays out its result) and the pass remembers the value, so
        // the walk below gets the same value again without this method holding any.
        for (c, cell) in sh.cells.iter_range(range) {
            if cell.formula.is_some() || cell.py.is_some() {
                let _ = self.cell_value(sheet, c);
            }
        }
        // Spilled values sit between the stored cells (and the formulas just calculated may have
        // produced some): leave such blocks to `range_values`.
        if self.range_has_spill(sheet, range) {
            return false;
        }
        for (c, cell) in sh.cells.iter_range(range) {
            let go = if cell.formula.is_some() || cell.py.is_some() { f(&self.cell_value(sheet, c)) } else { f(&cell.value) };
            if !go {
                break;
            }
        }
        true
    }
    fn range_nonempty_bounds(&mut self, sheet: usize, range: RangeRef) -> Option<Option<RangeRef>> {
        if self.iterate || self.range_has_spill(sheet, range) {
            return None;
        }
        let sh = self.wb.sheet(sheet)?;
        // When fewer calculations are in play than cells to inspect, check their coordinates
        // first. A formula near the bottom of a dense range would otherwise cost two walks.
        let pass_cells = self.pending.len() + self.results.len();
        let checked_pass = (pass_cells as u64) < range.count() && pass_cells < sh.cells.len();
        if checked_pass && self.pending.iter().chain(self.results.keys()).any(|&(s, c)| s == sheet && range.contains(c)) {
            return None;
        }
        let mut bounds: Option<RangeRef> = None;
        for (c, cell) in sh.cells.iter_range(range) {
            // With no pending or computed results in the block, formula and Python readers
            // see the stored values as well. Otherwise leave their evaluation to range_values.
            if !checked_pass && (cell.formula.is_some() || cell.py.is_some()) {
                return None;
            }
            if !cell.value.is_empty() {
                let cell_range = RangeRef::cell(c);
                bounds = Some(bounds.map_or(cell_range, |b| b.union(&cell_range)));
            }
        }
        Some(bounds)
    }
    fn range_sum(&mut self, sheet: usize, range: RangeRef) -> Option<(f64, u64)> {
        // Constants can't change during a pass, so a block's result stays valid for it. Spills
        // found in this pass (and iteration, which tracks what a read depends on) go the long way.
        if self.iterate || self.spills.keys().any(|a| a.0 == sheet) {
            return None;
        }
        let sh = self.wb.sheet(sheet)?;
        let (key, last) = ((sheet, range.start, range.end.col), range.end.row);
        let known = self.sums.entry(key).or_default();
        if let Some(r) = known.get(&last) {
            return *r;
        }
        // Start from the longest shorter block of the same rows from the top: summing row-major
        // from there on is the same additions in the same order as one walk from the start.
        let (from, mut sum, mut count) = match known.range(..last).next_back() {
            Some((_, None)) => {
                known.insert(last, None);
                return None;
            }
            Some((&row, &Some((sum, count)))) => (row + 1, sum, count),
            None => (range.start.row, 0.0, 0),
        };
        let rest = RangeRef::new(CellRef::new(from, range.start.col), range.end);
        let mut plain = sh.spill.range(rest.start..=rest.end).all(|(c, _)| !rest.contains(*c));
        if plain {
            for (_, cell) in sh.cells.iter_range(rest) {
                match &cell.value {
                    _ if cell.formula.is_some() || cell.py.is_some() => plain = false,
                    Value::Error(_) => plain = false,
                    Value::Number(n) => {
                        sum += n;
                        count = u64::saturating_add(count, 1);
                    }
                    _ => {}
                }
                if !plain {
                    break;
                }
            }
        }
        let result = plain.then_some((sum, count));
        known.insert(last, result);
        result
    }
    fn used_range(&mut self, sheet: usize) -> Option<RangeRef> {
        let wb = self.wb;
        *self.used.entry(sheet).or_insert_with(|| wb.sheet(sheet).and_then(|s| s.used_range()))
    }
    fn now_serial(&self) -> f64 {
        self.now
    }
    fn random(&mut self) -> f64 {
        // xorshift64*
        let mut x = *self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *self.rng = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Whether `expr` can evaluate to a dynamic-array spill (conservative: returns `false` only when
/// every sub-expression is guaranteed to produce a scalar value).
fn expr_may_spill(expr: &Expr) -> bool {
    let mut stack = vec![expr];
    while let Some(e) = stack.pop() {
        match e {
            Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Missing => {}
            Expr::Ref(r) if matches!(r.kind, RefKind::Cell(_)) && !matches!(r.sheet, SheetSel::Span(_, _)) => {}
            Expr::Paren(inner) => stack.push(inner),
            Expr::Unary(UnOp::At, _) => {}
            Expr::Unary(UnOp::Neg | UnOp::Plus | UnOp::Percent, inner) => stack.push(inner),
            Expr::Binary(op, l, r) if !matches!(op, BinOp::Range | BinOp::Union | BinOp::Intersect) => {
                stack.push(l);
                stack.push(r);
            }
            Expr::Call(name, args) => match name.as_str() {
                "IF" | "IFS" | "IFERROR" | "IFNA" | "CHOOSE" | "SWITCH" | "TEXT" => {
                    stack.extend(args.iter());
                }
                "N" => {
                    if let Some(arg) = args.first() {
                        stack.push(arg);
                    }
                }
                "SUM" | "AVERAGE" | "AVERAGEA" | "COUNT" | "COUNTA" | "COUNTBLANK" | "MIN" | "MINA" | "MAX" | "MAXA" | "PRODUCT" | "MEDIAN"
                | "SUMPRODUCT" | "SUMSQ" | "AND" | "OR" | "XOR" | "SUBTOTAL" | "AGGREGATE" | "ROWS" | "COLUMNS" | "AREAS" | "ISREF" | "ISFORMULA"
                | "FORMULATEXT" | "SHEET" | "SHEETS" | "ISOMITTED" | "NOW" | "TODAY" | "RAND" | "NA" | "TRUE" | "FALSE" => {}
                other => {
                    let Some(spec) = gridcraft_functions::lookup(other) else {
                        return true;
                    };
                    if matches!(spec.category, gridcraft_functions::Category::Lookup)
                        || spec.scalar_args.is_empty()
                        || matches!(
                            spec.name,
                            "SEQUENCE"
                                | "RANDARRAY"
                                | "MUNIT"
                                | "MMULT"
                                | "MINVERSE"
                                | "FREQUENCY"
                                | "LINEST"
                                | "LOGEST"
                                | "TREND"
                                | "GROWTH"
                                | "MODE.MULT"
                                | "TEXTSPLIT"
                                | "REGEXEXTRACT"
                        )
                    {
                        return true;
                    }
                    for (i, arg) in args.iter().enumerate() {
                        if spec.is_scalar_arg(i) {
                            stack.push(arg);
                        }
                    }
                }
            },
            _ => return true,
        }
    }
    false
}

/// Whether a stored cell blocks a dynamic spill (or is itself occupied).
fn cell_is_occupied(cell: &gridcraft_model::Cell) -> bool {
    cell.formula.is_some() || cell.py.is_some() || !cell.value.is_empty()
}

#[derive(Clone, Copy)]
struct DynamicSpiller {
    anchor: CellRef,
    max_row: u32,
    max_col: u32,
    /// Most recent strictly down-right occupied cell observed blocking a 2D path from `anchor`.
    blocked_corner: Option<CellRef>,
}

#[derive(Clone, Copy)]
struct SpillerNode {
    /// `max(max_row + 1)` over live (still-pending) spillers in this subtree; `0` means none live.
    max_row_p1: u32,
    /// `max(max_col + 1)` over live spillers in this subtree; `0` means none live.
    max_col_p1: u32,
    /// `min(anchor.col)` over live spillers in this subtree; `u32::MAX` means none live.
    min_col: u32,
    /// `max(anchor.col + 1)` over live spillers in this subtree; `0` means none live.
    max_anchor_col_p1: u32,
}

impl SpillerNode {
    const EMPTY: Self = Self { max_row_p1: 0, max_col_p1: 0, min_col: u32::MAX, max_anchor_col_p1: 0 };

    fn from_spiller(d: &DynamicSpiller) -> Self {
        Self {
            max_row_p1: d.max_row.saturating_add(1),
            max_col_p1: d.max_col.saturating_add(1),
            min_col: d.anchor.col,
            max_anchor_col_p1: d.anchor.col.saturating_add(1),
        }
    }

    fn merge(a: Self, b: Self) -> Self {
        Self {
            max_row_p1: a.max_row_p1.max(b.max_row_p1),
            max_col_p1: a.max_col_p1.max(b.max_col_p1),
            min_col: a.min_col.min(b.min_col),
            max_anchor_col_p1: a.max_anchor_col_p1.max(b.max_anchor_col_p1),
        }
    }
}

fn charge_probes(probes: &mut u64, work_budget: u64, units: u64) -> bool {
    *probes = probes.saturating_add(units);
    *probes <= work_budget
}

fn canonical_nodes(cap: usize, l: usize, r: usize, out: &mut Vec<usize>) {
    out.clear();
    let mut a = cap + l;
    let mut b = cap + r;
    while a < b {
        if a & 1 == 1 {
            out.push(a);
            a += 1;
        }
        if b & 1 == 1 {
            b -= 1;
            out.push(b);
        }
        a >>= 1;
        b >>= 1;
    }
}

fn strict_ancestors(canon: &[usize], out: &mut Vec<usize>) {
    out.clear();
    for &c in canon {
        let mut u = c >> 1;
        while u >= 1 {
            out.push(u);
            u >>= 1;
        }
    }
    out.sort_unstable();
    out.dedup();
}

/// Whether any interval `(start, _)` in `slice` (sorted by `start` with `.1 = prefix_max_end`)
/// intersects `[lo, hi_bound]`.
fn slice_intersects_range(slice: &[(u32, u32)], lo: u32, hi_bound: u32) -> bool {
    if slice.is_empty() {
        return false;
    }
    let idx = slice.partition_point(|&(start, _)| start <= hi_bound);
    idx.checked_sub(1).and_then(|i| slice.get(i)).is_some_and(|&(_, max_end)| max_end >= lo)
}

/// Builds a compressed-interval segment tree over `coords` (length >= 2) storing each merge on its
/// O(log M) canonical cover nodes (and optionally on strict ancestors in `sub` for 2D intersection).
struct ColMergeTree {
    xs: Vec<u64>,
    cap: usize,
    cover_off: Vec<usize>,
    /// Per node: `(start_row, prefix_max_end_row)` sorted by `start_row` ascending.
    cover_by_start: Vec<(u32, u32)>,
    /// Per node: `end_row` sorted ascending (shares `cover_off` with `cover_by_start`).
    cover_ends: Vec<u32>,
    sub_off: Vec<usize>,
    /// Per node: `(start_row, prefix_max_end_row)` for merges stored in strict descendants.
    sub_by_start: Vec<(u32, u32)>,
}

impl ColMergeTree {
    fn empty() -> Self {
        Self {
            xs: Vec::new(),
            cap: 0,
            cover_off: Vec::new(),
            cover_by_start: Vec::new(),
            cover_ends: Vec::new(),
            sub_off: Vec::new(),
            sub_by_start: Vec::new(),
        }
    }

    fn build(merges: &[RangeRef], work_budget: u64, probes: &mut u64) -> Option<Self> {
        if merges.is_empty() {
            return Some(Self::empty());
        }
        let mut xs = Vec::with_capacity(merges.len() * 2);
        for m in merges {
            xs.push(u64::from(m.start.col));
            xs.push(u64::from(m.end.col) + 1);
        }
        xs.sort_unstable();
        xs.dedup();
        if xs.len() < 2 {
            return Some(Self::empty());
        }
        let cap = (xs.len() - 1).next_power_of_two();
        let num_nodes = cap * 2;
        let mut cover_counts = vec![0usize; num_nodes];
        let mut sub_counts = vec![0usize; num_nodes];
        let mut canon = Vec::with_capacity(32);
        let mut ancs = Vec::with_capacity(32);

        for m in merges {
            let l = xs.partition_point(|&x| x < u64::from(m.start.col));
            let r = xs.partition_point(|&x| x < u64::from(m.end.col) + 1);
            canonical_nodes(cap, l, r, &mut canon);
            strict_ancestors(&canon, &mut ancs);
            if !charge_probes(probes, work_budget, (canon.len() + ancs.len()).max(1) as u64) {
                return None;
            }
            for &u in &canon {
                if let Some(c) = cover_counts.get_mut(u) {
                    *c += 1;
                }
            }
            for &u in &ancs {
                if let Some(c) = sub_counts.get_mut(u) {
                    *c += 1;
                }
            }
        }

        let mut cover_off = vec![0usize; num_nodes + 1];
        let mut sub_off = vec![0usize; num_nodes + 1];
        let mut total_cover = 0usize;
        let mut total_sub = 0usize;
        for u in 0..num_nodes {
            cover_off[u] = total_cover;
            total_cover += cover_counts[u];
            sub_off[u] = total_sub;
            total_sub += sub_counts[u];
        }
        cover_off[num_nodes] = total_cover;
        sub_off[num_nodes] = total_sub;

        if !charge_probes(probes, work_budget, (total_cover as u64).saturating_mul(2).saturating_add(total_sub as u64)) {
            return None;
        }

        let mut cover_by_start = vec![(0u32, 0u32); total_cover];
        let mut cover_ends = vec![0u32; total_cover];
        let mut sub_by_start = vec![(0u32, 0u32); total_sub];
        let mut cover_cur = cover_off[..num_nodes].to_vec();
        let mut sub_cur = sub_off[..num_nodes].to_vec();

        for m in merges {
            let l = xs.partition_point(|&x| x < u64::from(m.start.col));
            let r = xs.partition_point(|&x| x < u64::from(m.end.col) + 1);
            canonical_nodes(cap, l, r, &mut canon);
            strict_ancestors(&canon, &mut ancs);
            for &u in &canon {
                if let Some(pos) = cover_cur.get_mut(u) {
                    let idx = *pos;
                    *pos += 1;
                    if let Some(slot) = cover_by_start.get_mut(idx) {
                        *slot = (m.start.row, m.end.row);
                    }
                    if let Some(slot) = cover_ends.get_mut(idx) {
                        *slot = m.end.row;
                    }
                }
            }
            for &u in &ancs {
                if let Some(pos) = sub_cur.get_mut(u) {
                    let idx = *pos;
                    *pos += 1;
                    if let Some(slot) = sub_by_start.get_mut(idx) {
                        *slot = (m.start.row, m.end.row);
                    }
                }
            }
        }

        for u in 1..num_nodes {
            let (cs, ce) = (cover_off[u], cover_off[u + 1]);
            if ce - cs > 1 {
                let len = ce - cs;
                if !charge_probes(probes, work_budget, (len as u64).saturating_mul(u64::from(len.ilog2()) + 1)) {
                    return None;
                }
                if let Some(slice) = cover_by_start.get_mut(cs..ce) {
                    slice.sort_unstable_by_key(|&(sr, _)| sr);
                    let mut max_end = 0u32;
                    for entry in slice {
                        max_end = max_end.max(entry.1);
                        entry.1 = max_end;
                    }
                }
                if let Some(slice) = cover_ends.get_mut(cs..ce) {
                    slice.sort_unstable();
                }
            }
            let (ss, se) = (sub_off[u], sub_off[u + 1]);
            if se - ss > 1 {
                let len = se - ss;
                if !charge_probes(probes, work_budget, (len as u64).saturating_mul(u64::from(len.ilog2()) + 1)) {
                    return None;
                }
                if let Some(slice) = sub_by_start.get_mut(ss..se) {
                    slice.sort_unstable_by_key(|&(sr, _)| sr);
                    let mut max_end = 0u32;
                    for entry in slice {
                        max_end = max_end.max(entry.1);
                        entry.1 = max_end;
                    }
                }
            }
        }

        Some(Self { xs, cap, cover_off, cover_by_start, cover_ends, sub_off, sub_by_start })
    }

    fn elem_for_col(&self, col: u32) -> Option<usize> {
        let c = u64::from(col);
        if self.xs.len() < 2 || c < *self.xs.first()? || c >= *self.xs.last()? {
            return None;
        }
        Some(self.xs.partition_point(|&x| x <= c).saturating_sub(1))
    }

    fn cover_starts(&self, u: usize) -> &[(u32, u32)] {
        let (Some(&s), Some(&e)) = (self.cover_off.get(u), self.cover_off.get(u + 1)) else { return &[] };
        self.cover_by_start.get(s..e).unwrap_or(&[])
    }

    fn cover_ends_slice(&self, u: usize) -> &[u32] {
        let (Some(&s), Some(&e)) = (self.cover_off.get(u), self.cover_off.get(u + 1)) else { return &[] };
        self.cover_ends.get(s..e).unwrap_or(&[])
    }

    fn sub_starts(&self, u: usize) -> &[(u32, u32)] {
        let (Some(&s), Some(&e)) = (self.sub_off.get(u), self.sub_off.get(u + 1)) else { return &[] };
        self.sub_by_start.get(s..e).unwrap_or(&[])
    }
}

struct RowMergeTree {
    ys: Vec<u64>,
    cap: usize,
    cover_off: Vec<usize>,
    cover_starts: Vec<u32>,
    cover_ends: Vec<u32>,
}

impl RowMergeTree {
    fn empty() -> Self {
        Self { ys: Vec::new(), cap: 0, cover_off: Vec::new(), cover_starts: Vec::new(), cover_ends: Vec::new() }
    }

    fn build(merges: &[RangeRef], work_budget: u64, probes: &mut u64) -> Option<Self> {
        if merges.is_empty() {
            return Some(Self::empty());
        }
        let mut ys = Vec::with_capacity(merges.len() * 2);
        for m in merges {
            ys.push(u64::from(m.start.row));
            ys.push(u64::from(m.end.row) + 1);
        }
        ys.sort_unstable();
        ys.dedup();
        if ys.len() < 2 {
            return Some(Self::empty());
        }
        let cap = (ys.len() - 1).next_power_of_two();
        let num_nodes = cap * 2;
        let mut cover_counts = vec![0usize; num_nodes];
        let mut canon = Vec::with_capacity(32);

        for m in merges {
            let l = ys.partition_point(|&y| y < u64::from(m.start.row));
            let r = ys.partition_point(|&y| y < u64::from(m.end.row) + 1);
            canonical_nodes(cap, l, r, &mut canon);
            if !charge_probes(probes, work_budget, canon.len().max(1) as u64) {
                return None;
            }
            for &u in &canon {
                if let Some(c) = cover_counts.get_mut(u) {
                    *c += 1;
                }
            }
        }

        let mut cover_off = vec![0usize; num_nodes + 1];
        let mut total_cover = 0usize;
        for u in 0..num_nodes {
            cover_off[u] = total_cover;
            total_cover += cover_counts[u];
        }
        cover_off[num_nodes] = total_cover;

        if !charge_probes(probes, work_budget, (total_cover as u64).saturating_mul(2)) {
            return None;
        }

        let mut cover_starts = vec![0u32; total_cover];
        let mut cover_ends = vec![0u32; total_cover];
        let mut cover_cur = cover_off[..num_nodes].to_vec();

        for m in merges {
            let l = ys.partition_point(|&y| y < u64::from(m.start.row));
            let r = ys.partition_point(|&y| y < u64::from(m.end.row) + 1);
            canonical_nodes(cap, l, r, &mut canon);
            for &u in &canon {
                if let Some(pos) = cover_cur.get_mut(u) {
                    let idx = *pos;
                    *pos += 1;
                    if let Some(slot) = cover_starts.get_mut(idx) {
                        *slot = m.start.col;
                    }
                    if let Some(slot) = cover_ends.get_mut(idx) {
                        *slot = m.end.col;
                    }
                }
            }
        }

        for u in 1..num_nodes {
            let (cs, ce) = (cover_off[u], cover_off[u + 1]);
            if ce - cs > 1 {
                let len = ce - cs;
                if !charge_probes(probes, work_budget, (len as u64).saturating_mul(u64::from(len.ilog2()) + 1)) {
                    return None;
                }
                if let Some(slice) = cover_starts.get_mut(cs..ce) {
                    slice.sort_unstable();
                }
                if let Some(slice) = cover_ends.get_mut(cs..ce) {
                    slice.sort_unstable();
                }
            }
        }

        Some(Self { ys, cap, cover_off, cover_starts, cover_ends })
    }

    fn elem_for_row(&self, row: u32) -> Option<usize> {
        let r = u64::from(row);
        if self.ys.len() < 2 || r < *self.ys.first()? || r >= *self.ys.last()? {
            return None;
        }
        Some(self.ys.partition_point(|&y| y <= r).saturating_sub(1))
    }

    fn cover_starts_slice(&self, u: usize) -> &[u32] {
        let (Some(&s), Some(&e)) = (self.cover_off.get(u), self.cover_off.get(u + 1)) else { return &[] };
        self.cover_starts.get(s..e).unwrap_or(&[])
    }

    fn cover_ends_slice(&self, u: usize) -> &[u32] {
        let (Some(&s), Some(&e)) = (self.cover_off.get(u), self.cover_off.get(u + 1)) else { return &[] };
        self.cover_ends.get(s..e).unwrap_or(&[])
    }
}

/// Per-sheet static spatial index over merged ranges, built once per sheet when pending dynamic
/// spillers exist. Compressed column-interval and row-interval segment trees guarantee O(log^2 M)
/// worst-case containment, 1D ray reach, and 2D intersection queries and reject column/row gaps
/// without scanning unrelated merges.
struct MergeIndex {
    col_tree: ColMergeTree,
    row_tree: RowMergeTree,
}

impl MergeIndex {
    fn empty() -> Self {
        Self { col_tree: ColMergeTree::empty(), row_tree: RowMergeTree::empty() }
    }

    fn build(merges: &[RangeRef], work_budget: u64, probes: &mut u64) -> Option<Self> {
        if merges.is_empty() {
            return Some(Self::empty());
        }
        if !charge_probes(probes, work_budget, (merges.len() as u64).saturating_mul(2)) {
            return None;
        }
        let col_tree = ColMergeTree::build(merges, work_budget, probes)?;
        let row_tree = RowMergeTree::build(merges, work_budget, probes)?;
        Some(Self { col_tree, row_tree })
    }

    /// Returns `Some(true)` if any merge contains `cell`, `Some(false)` if none, `None` on budget exhaustion.
    fn contains(&self, cell: CellRef, work_budget: u64, probes: &mut u64) -> Option<bool> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(pos) = self.col_tree.elem_for_col(cell.col) else {
            return Some(false);
        };
        let mut node = self.col_tree.cap + pos;
        while node >= 1 {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            if slice_intersects_range(self.col_tree.cover_starts(node), cell.row, cell.row) {
                return Some(true);
            }
            node >>= 1;
        }
        Some(false)
    }

    /// Returns `Some(true)` if any merge intersects `rect`, `Some(false)` if none, `None` on budget exhaustion.
    fn intersects(&self, rect: RangeRef, work_budget: u64, probes: &mut u64) -> Option<bool> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let xs = &self.col_tree.xs;
        if xs.len() < 2 {
            return Some(false);
        }
        let c0 = u64::from(rect.start.col);
        let c1 = u64::from(rect.end.col);
        if c1 < xs[0] || c0 >= xs[xs.len() - 1] {
            return Some(false);
        }
        let ql = xs.partition_point(|&x| x <= c0).saturating_sub(1);
        let qr = xs.partition_point(|&x| x <= c1).min(xs.len() - 1);
        if ql >= qr {
            return Some(false);
        }
        let mut canon = Vec::with_capacity(32);
        let mut ancs = Vec::with_capacity(32);
        canonical_nodes(self.col_tree.cap, ql, qr, &mut canon);
        strict_ancestors(&canon, &mut ancs);
        for &u in &ancs {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            if slice_intersects_range(self.col_tree.cover_starts(u), rect.start.row, rect.end.row) {
                return Some(true);
            }
        }
        for &u in &canon {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            if slice_intersects_range(self.col_tree.cover_starts(u), rect.start.row, rect.end.row)
                || slice_intersects_range(self.col_tree.sub_starts(u), rect.start.row, rect.end.row)
            {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Smallest `m.start.row > row` among merges spanning `col`. `None` indicates budget exhaustion.
    fn next_row_below(&self, col: u32, row: u32, work_budget: u64, probes: &mut u64) -> Option<Option<u32>> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(pos) = self.col_tree.elem_for_col(col) else {
            return Some(None);
        };
        let mut best: Option<u32> = None;
        let mut node = self.col_tree.cap + pos;
        while node >= 1 {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            let slice = self.col_tree.cover_starts(node);
            if !slice.is_empty() {
                let idx = slice.partition_point(|&(sr, _)| sr <= row);
                if let Some(&(sr, _)) = slice.get(idx) {
                    best = Some(best.map_or(sr, |b| b.min(sr)));
                }
            }
            node >>= 1;
        }
        Some(best)
    }

    /// Largest `m.end.row < row` among merges spanning `col`. `None` indicates budget exhaustion.
    fn prev_row_above(&self, col: u32, row: u32, work_budget: u64, probes: &mut u64) -> Option<Option<u32>> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(pos) = self.col_tree.elem_for_col(col) else {
            return Some(None);
        };
        let mut best: Option<u32> = None;
        let mut node = self.col_tree.cap + pos;
        while node >= 1 {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            let slice = self.col_tree.cover_ends_slice(node);
            if !slice.is_empty() {
                let idx = slice.partition_point(|&er| er < row);
                if let Some(&er) = idx.checked_sub(1).and_then(|i| slice.get(i)) {
                    best = Some(best.map_or(er, |b| b.max(er)));
                }
            }
            node >>= 1;
        }
        Some(best)
    }

    /// Smallest `m.start.col > col` among merges spanning `row`. `None` indicates budget exhaustion.
    fn next_col_right(&self, row: u32, col: u32, work_budget: u64, probes: &mut u64) -> Option<Option<u32>> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(pos) = self.row_tree.elem_for_row(row) else {
            return Some(None);
        };
        let mut best: Option<u32> = None;
        let mut node = self.row_tree.cap + pos;
        while node >= 1 {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            let slice = self.row_tree.cover_starts_slice(node);
            if !slice.is_empty() {
                let idx = slice.partition_point(|&sc| sc <= col);
                if let Some(&sc) = slice.get(idx) {
                    best = Some(best.map_or(sc, |b| b.min(sc)));
                }
            }
            node >>= 1;
        }
        Some(best)
    }

    /// Largest `m.end.col < col` among merges spanning `row`. `None` indicates budget exhaustion.
    fn prev_col_left(&self, row: u32, col: u32, work_budget: u64, probes: &mut u64) -> Option<Option<u32>> {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(pos) = self.row_tree.elem_for_row(row) else {
            return Some(None);
        };
        let mut best: Option<u32> = None;
        let mut node = self.row_tree.cap + pos;
        while node >= 1 {
            if !charge_probes(probes, work_budget, 1) {
                return None;
            }
            let slice = self.row_tree.cover_ends_slice(node);
            if !slice.is_empty() {
                let idx = slice.partition_point(|&ec| ec < col);
                if let Some(&ec) = idx.checked_sub(1).and_then(|i| slice.get(i)) {
                    best = Some(best.map_or(ec, |b| b.max(ec)));
                }
            }
            node >>= 1;
        }
        Some(best)
    }
}

/// Per-sheet index of pending spill-capable cells for deferred range reads.
pub(super) struct SheetPendingSpillers {
    /// Fixed-area pending spillers (legacy CSE arrays, Python arrays, and stored spill ranges).
    fixed: SpillIndex,
    /// Whether each fixed-area anchor has certain coverage (true for legacy/Python, false for stored).
    fixed_certain: HashMap<CellRef, bool>,
    /// Sorted occupied row numbers per column (only built when `dynamic` is non-empty).
    occ_by_col: HashMap<u32, Vec<u32>>,
    /// Sorted occupied column numbers per row (only built when `dynamic` is non-empty).
    occ_by_row: HashMap<u32, Vec<u32>>,
    /// Static spatial index over merged ranges (only built when `dynamic` is non-empty).
    merges: MergeIndex,
    /// Dynamic spill-capable pending formulas sorted row-major, each with precomputed 1D reach bounds.
    dynamic: Vec<DynamicSpiller>,
    /// Index of each dynamic anchor in `dynamic`, for O(log S) removal when resolved.
    dynamic_pos: HashMap<CellRef, usize>,
    /// Power-of-two leaf capacity of `tree`.
    cap: usize,
    /// Iterative segment tree over `dynamic` pruning unreachable and resolved anchors in O(log S).
    tree: Vec<SpillerNode>,
}

enum SpillPathCheck {
    Clear,
    BlockedCell(CellRef),
    BlockedMerge,
    Exhausted,
}

fn find_spill_path_blocker(
    sh: &gridcraft_model::Sheet,
    merges: &MergeIndex,
    anchor: CellRef,
    target: CellRef,
    work_budget: u64,
    probes: &mut u64,
) -> SpillPathCheck {
    let rect = RangeRef::new(anchor, target);
    for (pos, cell) in sh.cells.iter_range(rect) {
        if !charge_probes(probes, work_budget, 1) {
            return SpillPathCheck::Exhausted;
        }
        if pos != anchor && cell_is_occupied(cell) {
            return SpillPathCheck::BlockedCell(pos);
        }
    }
    match merges.intersects(rect, work_budget, probes) {
        None => SpillPathCheck::Exhausted,
        Some(true) => SpillPathCheck::BlockedMerge,
        Some(false) => SpillPathCheck::Clear,
    }
}

fn build_pending_spillers(
    wb: &Workbook,
    pending: &HashSet<Key>,
    exprs: &HashMap<Key, std::sync::Arc<Expr>>,
    python: &HashMap<Key, Value>,
    work_budget: u64,
    probes: &mut u64,
) -> Option<HashMap<usize, SheetPendingSpillers>> {
    let mut fixed_by_sheet: HashMap<usize, Vec<(CellRef, RangeRef, bool)>> = HashMap::default();
    let mut dyn_by_sheet: HashMap<usize, Vec<CellRef>> = HashMap::default();

    for &(s, anchor) in pending {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        let Some(sh) = wb.sheet(s) else { continue };
        let ak = (s, anchor);
        if let Some(legacy_rect) = sh.cells.get(anchor).and_then(|cell| cell.formula.as_ref()).and_then(|f| f.array) {
            fixed_by_sheet.entry(s).or_default().push((anchor, legacy_rect, true));
            continue;
        }
        if let Some(py_val) = python.get(&ak) {
            if let Value::Array(arr) = py_val
                && arr.rows > 0
                && arr.cols > 0
            {
                let end = CellRef::new(
                    anchor.row.saturating_add((arr.rows as u32).saturating_sub(1)),
                    anchor.col.saturating_add((arr.cols as u32).saturating_sub(1)),
                );
                fixed_by_sheet.entry(s).or_default().push((anchor, RangeRef::new(anchor, end), true));
            }
            continue;
        }
        if let Some(&stored_rect) = sh.spill_ranges.get(&anchor) {
            fixed_by_sheet.entry(s).or_default().push((anchor, stored_rect, false));
        }
        if exprs.get(&ak).is_some_and(|e| expr_may_spill(e)) {
            dyn_by_sheet.entry(s).or_default().push(anchor);
        }
    }

    let mut sheets: HashSet<usize> = HashSet::default();
    sheets.extend(fixed_by_sheet.keys().copied());
    sheets.extend(dyn_by_sheet.keys().copied());

    let mut out: HashMap<usize, SheetPendingSpillers> = HashMap::default();
    for s in sheets {
        let Some(sh) = wb.sheet(s) else { continue };
        let mut fixed = SpillIndex::default();
        let mut fixed_certain: HashMap<CellRef, bool> = HashMap::default();
        if let Some(items) = fixed_by_sheet.remove(&s) {
            for (anchor, rect, certain) in items {
                if !charge_probes(probes, work_budget, 1) {
                    return None;
                }
                fixed.insert_rect((s, anchor), rect, false);
                fixed_certain.entry(anchor).and_modify(|c| *c |= certain).or_insert(certain);
            }
        }

        let mut occ_by_col: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut occ_by_row: HashMap<u32, Vec<u32>> = HashMap::default();
        let (merges, dynamic) = match dyn_by_sheet.remove(&s) {
            Some(raw_dyn) if !raw_dyn.is_empty() => build_dynamic_spillers(sh, raw_dyn, &mut occ_by_col, &mut occ_by_row, work_budget, probes)?,
            _ => (MergeIndex::empty(), Vec::new()),
        };

        if fixed_certain.is_empty() && dynamic.is_empty() {
            continue;
        }

        let mut dynamic_pos: HashMap<CellRef, usize> = HashMap::with_capacity_and_hasher(dynamic.len(), Default::default());
        for (i, d) in dynamic.iter().enumerate() {
            dynamic_pos.insert(d.anchor, i);
        }
        let (cap, tree) = if dynamic.is_empty() {
            (0, Vec::new())
        } else {
            let cap = dynamic.len().next_power_of_two();
            if !charge_probes(probes, work_budget, (dynamic.len() as u64).saturating_add(cap as u64)) {
                return None;
            }
            let mut tree = vec![SpillerNode::EMPTY; cap * 2];
            for (i, d) in dynamic.iter().enumerate() {
                if let Some(slot) = tree.get_mut(cap + i) {
                    *slot = SpillerNode::from_spiller(d);
                }
            }
            for node in (1..cap).rev() {
                let left = tree.get(node * 2).copied().unwrap_or(SpillerNode::EMPTY);
                let right = tree.get(node * 2 + 1).copied().unwrap_or(SpillerNode::EMPTY);
                if let Some(slot) = tree.get_mut(node) {
                    *slot = SpillerNode::merge(left, right);
                }
            }
            (cap, tree)
        };

        out.insert(s, SheetPendingSpillers { fixed, fixed_certain, occ_by_col, occ_by_row, merges, dynamic, dynamic_pos, cap, tree });
    }
    Some(out)
}

fn build_dynamic_spillers(
    sh: &gridcraft_model::Sheet,
    raw_dyn: Vec<CellRef>,
    occ_by_col: &mut HashMap<u32, Vec<u32>>,
    occ_by_row: &mut HashMap<u32, Vec<u32>>,
    work_budget: u64,
    probes: &mut u64,
) -> Option<(MergeIndex, Vec<DynamicSpiller>)> {
    // `sh.cells.iter()` yields stored cells in strictly ascending (row, col) order.
    for (pos, cell) in sh.cells.iter() {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        if cell_is_occupied(cell) {
            occ_by_col.entry(pos.col).or_default().push(pos.row);
            occ_by_row.entry(pos.row).or_default().push(pos.col);
        }
    }
    let merges = MergeIndex::build(&sh.merges, work_budget, probes)?;
    let mut dynamic = Vec::with_capacity(raw_dyn.len());
    for anchor in raw_dyn {
        if !charge_probes(probes, work_budget, 1) {
            return None;
        }
        if merges.contains(anchor, work_budget, probes)? {
            continue;
        }
        let max_row = max_reach_row(&merges, occ_by_col, anchor, work_budget, probes)?;
        let max_col = max_reach_col(&merges, occ_by_row, anchor, work_budget, probes)?;
        // Blocked immediately both below and to the right: cannot spill onto any other cell.
        if max_row == anchor.row && max_col == anchor.col {
            continue;
        }
        dynamic.push(DynamicSpiller { anchor, max_row, max_col, blocked_corner: None });
    }
    dynamic.sort_by_key(|d| (d.anchor.row, d.anchor.col));
    Some((merges, dynamic))
}

fn max_reach_row(merges: &MergeIndex, occ_by_col: &HashMap<u32, Vec<u32>>, anchor: CellRef, work_budget: u64, probes: &mut u64) -> Option<u32> {
    let mut max_row = gridcraft_core::MAX_ROWS - 1;
    if let Some(rows) = occ_by_col.get(&anchor.col) {
        let next = rows.partition_point(|&r| r <= anchor.row);
        if let Some(&r) = rows.get(next) {
            max_row = max_row.min(r.saturating_sub(1));
        }
    }
    if let Some(start_row) = merges.next_row_below(anchor.col, anchor.row, work_budget, probes)? {
        max_row = max_row.min(start_row.saturating_sub(1));
    }
    Some(max_row)
}

fn max_reach_col(merges: &MergeIndex, occ_by_row: &HashMap<u32, Vec<u32>>, anchor: CellRef, work_budget: u64, probes: &mut u64) -> Option<u32> {
    let mut max_col = gridcraft_core::MAX_COLS - 1;
    if let Some(cols) = occ_by_row.get(&anchor.row) {
        let next = cols.partition_point(|&col| col <= anchor.col);
        if let Some(&col) = cols.get(next) {
            max_col = max_col.min(col.saturating_sub(1));
        }
    }
    if let Some(start_col) = merges.next_col_right(anchor.row, anchor.col, work_budget, probes)? {
        max_col = max_col.min(start_col.saturating_sub(1));
    }
    Some(max_col)
}

struct CandidateQuery<'a> {
    sheet: usize,
    sh: &'a gridcraft_model::Sheet,
    pending: &'a HashSet<Key>,
    within: RangeRef,
    c: CellRef,
    work_budget: u64,
}

struct RangeCandidateQuery<'a> {
    sheet: usize,
    sh: &'a gridcraft_model::Sheet,
    pending: &'a HashSet<Key>,
    rect: RangeRef,
    work_budget: u64,
}

impl SheetPendingSpillers {
    fn mark_resolved(&mut self, sheet: usize, anchor: CellRef) {
        if self.fixed_certain.remove(&anchor).is_some() {
            self.fixed.remove((sheet, anchor));
        }
        if let Some(&idx) = self.dynamic_pos.get(&anchor)
            && self.cap > 0
        {
            let mut pos = self.cap + idx;
            if let Some(slot) = self.tree.get_mut(pos) {
                *slot = SpillerNode::EMPTY;
            }
            pos /= 2;
            while pos >= 1 {
                let left = self.tree.get(pos * 2).copied().unwrap_or(SpillerNode::EMPTY);
                let right = self.tree.get(pos * 2 + 1).copied().unwrap_or(SpillerNode::EMPTY);
                if let Some(slot) = self.tree.get_mut(pos) {
                    *slot = SpillerNode::merge(left, right);
                }
                pos /= 2;
            }
        }
    }

    /// Collects pending spillers inside `within` that may cover `c`, charging probes against
    /// `work_budget`. Returns `true` if `work_budget` was exhausted.
    fn query_candidates(&mut self, q: &CandidateQuery<'_>, probes: &mut u64, out: &mut Vec<(Key, bool)>) -> bool {
        let (sheet, sh, pending, within, c, work_budget) = (q.sheet, q.sh, q.pending, q.within, q.c, q.work_budget);
        if !self.fixed_certain.is_empty() {
            let mut hits = Vec::new();
            self.fixed.meeting(sheet, RangeRef::cell(c), &mut hits);
            for anchor in hits {
                *probes = probes.saturating_add(1);
                if *probes > work_budget {
                    return true;
                }
                if anchor == c || anchor.row < within.start.row || anchor.col < within.start.col {
                    continue;
                }
                let ak = (sheet, anchor);
                if !pending.contains(&ak) {
                    continue;
                }
                let certain = self.fixed_certain.get(&anchor).copied().unwrap_or(false);
                out.push((ak, certain));
            }
        }

        let root = self.tree.get(1).copied().unwrap_or(SpillerNode::EMPTY);
        if self.dynamic.is_empty() || self.cap == 0 || root.max_row_p1 <= c.row || root.max_col_p1 <= c.col {
            return false;
        }

        // Nearest occupied cell strictly above `c` in `c.col`, and strictly left of `c` in `c.row`.
        let r_up = self.occ_by_col.get(&c.col).and_then(|rows| {
            let idx = rows.partition_point(|&r| r < c.row);
            idx.checked_sub(1).and_then(|i| rows.get(i).copied())
        });
        let c_left = self.occ_by_row.get(&c.row).and_then(|cols| {
            let idx = cols.partition_point(|&col| col < c.col);
            idx.checked_sub(1).and_then(|i| cols.get(i).copied())
        });

        let mut r_min = within.start.row.max(r_up.unwrap_or(0));
        let mut c_min = within.start.col.max(c_left.unwrap_or(0));
        match self.merges.contains(c, work_budget, probes) {
            None => return true,
            Some(true) => return false,
            Some(false) => {}
        }
        match self.merges.prev_row_above(c.col, c.row, work_budget, probes) {
            None => return true,
            Some(Some(end_row)) => r_min = r_min.max(end_row.saturating_add(1)),
            Some(None) => {}
        }
        match self.merges.prev_col_left(c.row, c.col, work_budget, probes) {
            None => return true,
            Some(Some(end_col)) => c_min = c_min.max(end_col.saturating_add(1)),
            Some(None) => {}
        }
        if r_min > c.row || c_min > c.col {
            return false;
        }

        let lo = self.dynamic.partition_point(|d| d.anchor.row < r_min);
        let hi = self.dynamic.partition_point(|d| d.anchor.row <= c.row);
        if lo >= hi {
            return false;
        }

        let fixed_len = out.len();
        let mut stack: Vec<(usize, usize, usize)> = Vec::with_capacity(32);
        stack.push((1, 0, self.cap));
        while let Some((node, l, r)) = stack.pop() {
            if r <= lo || l >= hi {
                continue;
            }
            let info = self.tree.get(node).copied().unwrap_or(SpillerNode::EMPTY);
            if info.max_row_p1 <= c.row || info.max_col_p1 <= c.col || info.min_col > c.col || info.max_anchor_col_p1 <= c_min {
                continue;
            }
            *probes = probes.saturating_add(1);
            if *probes > work_budget {
                return true;
            }
            if r - l == 1 {
                let idx = l;
                let Some(d) = self.dynamic.get_mut(idx) else { continue };
                let anchor = d.anchor;
                if anchor == c || anchor.col < c_min || anchor.col > c.col || d.max_row < c.row || d.max_col < c.col {
                    continue;
                }
                if r_up.is_some_and(|ru| anchor.row == ru && anchor.col != c.col) || c_left.is_some_and(|cl| anchor.col == cl && anchor.row != c.row)
                {
                    continue;
                }
                let ak = (sheet, anchor);
                if !pending.contains(&ak) {
                    continue;
                }
                if d.blocked_corner.is_some_and(|b| b.row <= c.row && b.col <= c.col) {
                    continue;
                }
                // 1D vertical or horizontal paths are already guaranteed clear by max_row/max_col.
                if anchor.row < c.row && anchor.col < c.col {
                    match find_spill_path_blocker(sh, &self.merges, anchor, c, work_budget, probes) {
                        SpillPathCheck::Clear => {}
                        SpillPathCheck::BlockedCell(pos) => {
                            if pos.row > anchor.row && pos.col > anchor.col {
                                d.blocked_corner = Some(pos);
                            }
                            continue;
                        }
                        SpillPathCheck::BlockedMerge => continue,
                        SpillPathCheck::Exhausted => return true,
                    }
                }
                if fixed_len > 0 && out.get(..fixed_len).is_some_and(|prev| prev.iter().any(|(k, _)| *k == ak)) {
                    continue;
                }
                out.push((ak, false));
            } else {
                let mid = l + (r - l) / 2;
                // Push right before left so leaves are visited in row-major order.
                stack.push((node * 2 + 1, mid, r));
                stack.push((node * 2, l, mid));
            }
        }
        false
    }

    /// Collects pending spillers anywhere on `sheet` that could spill onto at least one blank cell
    /// inside `rect`, charging probes against `work_budget`. Returns `true` on budget exhaustion.
    fn query_range_candidates(&mut self, q: &RangeCandidateQuery<'_>, probes: &mut u64, out: &mut Vec<Key>) -> bool {
        let (sheet, sh, pending, rect, work_budget) = (q.sheet, q.sh, q.pending, q.rect, q.work_budget);
        if rect.is_single() {
            let mut pairs = Vec::new();
            let within = RangeRef::new(CellRef::new(0, 0), rect.start);
            let q = CandidateQuery { sheet, sh, pending, within, c: rect.start, work_budget };
            let exhausted = self.query_candidates(&q, probes, &mut pairs);
            out.extend(pairs.into_iter().map(|(k, _)| k));
            return exhausted;
        }
        if !self.fixed_certain.is_empty() {
            let mut hits = Vec::new();
            self.fixed.meeting(sheet, rect, &mut hits);
            for anchor in hits {
                if !charge_probes(probes, work_budget, 1) {
                    return true;
                }
                let ak = (sheet, anchor);
                if pending.contains(&ak) {
                    out.push(ak);
                }
            }
        }
        let root = self.tree.get(1).copied().unwrap_or(SpillerNode::EMPTY);
        if self.dynamic.is_empty() || self.cap == 0 || root.max_row_p1 <= rect.start.row || root.max_col_p1 <= rect.start.col {
            return false;
        }
        let hi = self.dynamic.partition_point(|d| d.anchor.row <= rect.end.row);
        if hi == 0 {
            return false;
        }
        let fixed_len = out.len();
        let mut stack: Vec<(usize, usize, usize)> = Vec::with_capacity(32);
        stack.push((1, 0, self.cap));
        while let Some((node, l, r)) = stack.pop() {
            if l >= hi {
                continue;
            }
            let info = self.tree.get(node).copied().unwrap_or(SpillerNode::EMPTY);
            if info.max_row_p1 <= rect.start.row || info.max_col_p1 <= rect.start.col || info.min_col > rect.end.col {
                continue;
            }
            if !charge_probes(probes, work_budget, 1) {
                return true;
            }
            if r - l == 1 {
                let Some(d) = self.dynamic.get_mut(l) else { continue };
                let anchor = d.anchor;
                if anchor.col > rect.end.col || d.max_row < rect.start.row || d.max_col < rect.start.col {
                    continue;
                }
                let ak = (sheet, anchor);
                if !pending.contains(&ak) {
                    continue;
                }
                let reach = RangeRef::new(
                    CellRef::new(anchor.row.max(rect.start.row), anchor.col.max(rect.start.col)),
                    CellRef::new(d.max_row.min(rect.end.row), d.max_col.min(rect.end.col)),
                );
                if reach.is_single() && anchor == reach.start {
                    continue;
                }
                if d.blocked_corner.is_some_and(|b| b.row <= reach.start.row && b.col <= reach.start.col) {
                    continue;
                }
                if anchor.row < reach.start.row && anchor.col < reach.start.col {
                    match find_spill_path_blocker(sh, &self.merges, anchor, reach.start, work_budget, probes) {
                        SpillPathCheck::Clear => {}
                        SpillPathCheck::BlockedCell(pos) => {
                            if pos.row > anchor.row && pos.col > anchor.col {
                                d.blocked_corner = Some(pos);
                            }
                            continue;
                        }
                        SpillPathCheck::BlockedMerge => continue,
                        SpillPathCheck::Exhausted => return true,
                    }
                }
                if fixed_len > 0 && out.get(..fixed_len).is_some_and(|prev| prev.contains(&ak)) {
                    continue;
                }
                out.push(ak);
            } else {
                let mid = l + (r - l) / 2;
                stack.push((node * 2 + 1, mid, r));
                stack.push((node * 2, l, mid));
            }
        }
        false
    }
}

#[cfg(test)]
mod merge_index_tests {
    use super::*;

    #[test]
    fn merge_index_matches_linear_scan_on_mixed_and_overlapping_merges() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as u32 % n
        };
        let mut merges = vec![
            RangeRef::new(CellRef::new(0, 0), CellRef::new(0, 0)),
            RangeRef::new(CellRef::new(0, 2), CellRef::new(5, 2)),
            RangeRef::new(CellRef::new(1, 0), CellRef::new(1, 10)),
            RangeRef::new(CellRef::new(2, 1), CellRef::new(6, 4)),
            RangeRef::new(CellRef::new(3, 2), CellRef::new(4, 3)),
        ];
        for _ in 0..80 {
            let r0 = next(30);
            let c0 = next(30);
            let r1 = r0 + next(6);
            let c1 = c0 + next(6);
            merges.push(RangeRef::new(CellRef::new(r0, c0), CellRef::new(r1, c1)));
        }
        let mut probes = 0u64;
        let ix = MergeIndex::build(&merges, u64::MAX, &mut probes).expect("build succeeds");
        assert!(probes > 0);

        for r in 0..36u32 {
            for c in 0..36u32 {
                let cell = CellRef::new(r, c);
                let exp_contains = merges.iter().any(|m| m.contains(cell));
                let exp_next_row = merges.iter().filter(|m| m.start.col <= c && c <= m.end.col && m.start.row > r).map(|m| m.start.row).min();
                let exp_prev_row = merges.iter().filter(|m| m.start.col <= c && c <= m.end.col && m.end.row < r).map(|m| m.end.row).max();
                let exp_next_col = merges.iter().filter(|m| m.start.row <= r && r <= m.end.row && m.start.col > c).map(|m| m.start.col).min();
                let exp_prev_col = merges.iter().filter(|m| m.start.row <= r && r <= m.end.row && m.end.col < c).map(|m| m.end.col).max();

                assert_eq!(ix.contains(cell, u64::MAX, &mut probes), Some(exp_contains), "contains({r},{c})");
                assert_eq!(ix.next_row_below(c, r, u64::MAX, &mut probes), Some(exp_next_row), "next_row_below({c},{r})");
                assert_eq!(ix.prev_row_above(c, r, u64::MAX, &mut probes), Some(exp_prev_row), "prev_row_above({c},{r})");
                assert_eq!(ix.next_col_right(r, c, u64::MAX, &mut probes), Some(exp_next_col), "next_col_right({r},{c})");
                assert_eq!(ix.prev_col_left(r, c, u64::MAX, &mut probes), Some(exp_prev_col), "prev_col_left({r},{c})");
            }
        }
        for _ in 0..300 {
            let r0 = next(36);
            let c0 = next(36);
            let r1 = r0 + next(12);
            let c1 = c0 + next(12);
            let rect = RangeRef::new(CellRef::new(r0, c0), CellRef::new(r1, c1));
            let exp_intersects = merges.iter().any(|m| m.intersects(&rect));
            assert_eq!(ix.intersects(rect, u64::MAX, &mut probes), Some(exp_intersects), "intersects({rect:?})");
        }
    }

    #[test]
    fn merge_index_rejects_alternating_column_and_row_gaps_in_logarithmic_probes() {
        const N: u32 = 2_000;
        let mut col_gap_merges = Vec::with_capacity(N as usize);
        let mut row_gap_merges = Vec::with_capacity(N as usize);
        for i in 0..N {
            if i % 2 == 0 {
                col_gap_merges.push(RangeRef::new(CellRef::new(i, 0), CellRef::new(i, 1)));
                row_gap_merges.push(RangeRef::new(CellRef::new(0, i), CellRef::new(1, i)));
            } else {
                col_gap_merges.push(RangeRef::new(CellRef::new(i, 24), CellRef::new(i, 25)));
                row_gap_merges.push(RangeRef::new(CellRef::new(24, i), CellRef::new(25, i)));
            }
        }
        let mut build_probes = 0u64;
        let col_ix = MergeIndex::build(&col_gap_merges, u64::MAX, &mut build_probes).expect("col build");
        let row_ix = MergeIndex::build(&row_gap_merges, u64::MAX, &mut build_probes).expect("row build");

        let mut q_probes = 0u64;
        for i in 0..N {
            assert_eq!(col_ix.next_row_below(12, i, u64::MAX, &mut q_probes), Some(None));
            assert_eq!(col_ix.prev_row_above(12, i, u64::MAX, &mut q_probes), Some(None));
            assert_eq!(col_ix.contains(CellRef::new(i, 12), u64::MAX, &mut q_probes), Some(false));
            assert_eq!(row_ix.next_col_right(12, i, u64::MAX, &mut q_probes), Some(None));
            assert_eq!(row_ix.prev_col_left(12, i, u64::MAX, &mut q_probes), Some(None));
        }
        assert_eq!(col_ix.intersects(RangeRef::new(CellRef::new(0, 12), CellRef::new(N, 13)), u64::MAX, &mut q_probes), Some(false));
        // 5 * 2000 point/ray queries + 1 rect query in empty gap columns/rows: O(log M) each.
        assert!(q_probes < 100_000, "gap queries must stay O(log M), saw {q_probes} probes");
    }
}
