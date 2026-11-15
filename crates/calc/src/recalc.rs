//! Dependency graph and recalculation.
//!
//! The graph maps every formula cell to its static precedents (resolved areas). A reverse index
//! answers "which formulas read this cell?": single-cell precedents in a hash map, ranges as row
//! intervals per column (wide ranges per sheet), each an interval index so a lookup costs
//! O(log n + matches) however many ranges share the column. After an edit, the dirty set is the
//! transitive closure of dependents; it is evaluated in topological order, with on-demand
//! evaluation as a safety net for dynamic references. Cycles produce `#CIRC!` unless iterative
//! calculation is on: then a formula read while it is being evaluated gives its previous value,
//! and the formulas that read one are evaluated again until the loop settles
//! (`PassHost::iterate_loops`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use gridcraft_core::{Array, CellError, CellRef, RangeRef, Value};
use gridcraft_formula::Expr;
use gridcraft_model::{CalcMode, Formula, Workbook};

use crate::eval::{Area, Evaluator, Host, NameCache, precedents_drawing, stack_position};
use crate::spill_index::{SpillIndex, indexing_pays};

/// Changed cells (in one `cells_changed`) from which a sheet's spill areas may be indexed.
const INDEX_SPILLS_FROM: usize = 16;

/// Whether a sheet's spill areas are indexed for a batch of `batch` changed cells of which
/// `on_sheet` are on that sheet: the batch must be a paste, and registering the areas must cost
/// less than walking them once for each of the sheet's own changed cells.
fn index_spills<'a>(batch: usize, on_sheet: usize, areas: impl ExactSizeIterator<Item = &'a RangeRef>) -> bool {
    batch > INDEX_SPILLS_FROM && areas.len() > 0 && indexing_pays(areas, on_sheet)
}

/// For `Calc::rebuild`: takes the old node at `k` out of `before` and compares it with `node`,
/// the new one; `before` is let go at the first difference (or a key it doesn't hold).
fn take_if_same(before: &mut Option<HashMap<Key, Node>>, k: Key, node: &Node) {
    if let Some(nodes) = before
        && nodes.remove(&k).as_ref() != Some(node)
    {
        *before = None;
    }
}

mod draws;
mod graph;
mod pass_host;
mod threads;

#[cfg(test)]
pub(crate) use draws::NAME_TEXT_SCANS;
use draws::names_may_draw;
pub(crate) use draws::{Draws, call_draws, mentions_rand, random_use};
#[cfg(test)]
use graph::Intervals;
#[cfg(test)]
pub(crate) use graph::NoPlan;
pub use graph::{FxHasher, Graph, Key};
use graph::{HashMap, HashSet, Node, Taken};
#[cfg(test)]
pub(crate) use graph::{PLAN_SPANS_PEAK, RANGE_LOOK_UP_WORK};
pub(crate) use pass_host::name_lookups;
#[cfg(test)]
pub(crate) use pass_host::{ARRAYS_OVER_LOOKUPS, COVER_CHECKS, MARKING_PROBES, NAME_LOOKUP_WALKS, NAMES_PARSED};
use pass_host::{PassHost, Watch, array_as_stored, spills_as_before};
use threads::parallel_min;
#[cfg(test)]
pub(crate) use threads::processors_used;
pub(crate) use threads::thread_count;

/// What a round's formulas gave, the arrays they laid out, the circular references found, and
/// for a planned round what [`Calc::agrees_with_row_major`] looks at.
#[derive(Default)]
struct RoundOut {
    results: HashMap<Key, Value>,
    spills: HashMap<Key, std::sync::Arc<Array>>,
    cycles: Vec<Key>,
    watch: Watch,
}

/// Why a planned round was calculated again in row-major order (see [`Calc::run`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Redo {
    /// A formula of a level met a circular reference.
    Cycle,
    /// Two arrays of the round, or an array and another anchor's stored spill, meet.
    Overlap,
    /// A formula read cells its own array covers or covered.
    OwnArea,
    /// A formula read cells of an array laid out differently from what the workbook stores, and
    /// the plan and row-major order don't surely agree on whether it read them before or after
    /// the array was laid out.
    Order,
    /// What the dynamic formulas of the round read is unknown (noting it would have cost more
    /// than the round's index-work budget), or checking it would, and an array of the round
    /// changed.
    Budget,
}

/// Calculation state kept beside a workbook.
#[derive(Clone, Debug)]
pub struct Calc {
    pub graph: Graph,
    rng: u64,
    /// Fixed "now" for deterministic tests; `None` = system clock.
    pub fixed_now: Option<f64>,
    /// A clock for tests that moves on by one at each reading, so a test sees how many times
    /// and when it was read (see [`Calc::run`]).
    #[cfg(test)]
    pub(crate) ticking_now: Option<f64>,
    /// Cells whose formulas have errors from cycles.
    pub circular: Vec<Key>,
    pub last_recalc_cells: usize,
    /// Which anchors held a spill when the current calculation started (see [`Standing`]).
    standing: Standing,
    /// The cells whose value is `#SPILL!`, kept so that finding the formulas an emptied cell or a
    /// freed spill area may unblock doesn't walk every formula or window of cells. Filled in
    /// `rebuild`, kept up to date by `cells_changed` and by the write-back of a run; an entry is
    /// always checked against the workbook before it is used.
    spill_errors: SpillErrors,
    /// Areas the formulas of the graph hold from names, so the budget on them holds across edits
    /// as well as within one build (see [`NameCache`]), and what each formula holding some was
    /// charged, given back when the formula is resolved again or removed.
    name_areas: usize,
    name_charges: HashMap<Key, usize>,
    /// The formulas [`Calc::mark_spill_reader`] put in the graph's dynamic set.
    spill_readers: HashSet<Key>,
    /// Levels with fewer formulas than this are calculated on the main thread (see
    /// [`PARALLEL_MIN`]); tests lower it to put every level on worker threads.
    pub(crate) parallel_min: usize,
    /// Levels calculated on worker threads in the last recalculation, for tests.
    #[cfg(test)]
    pub(crate) worker_levels: usize,
    /// Levels whose worker threads could not be started or failed, calculated on the main
    /// thread instead, in the last recalculation, for tests.
    #[cfg(test)]
    pub(crate) worker_fallbacks: usize,
    /// Formulas a worker thread handed back in the last recalculation: they read a formula of
    /// their own level that wasn't done (INDIRECT, OFFSET, a spill range) or drew a random
    /// number, and the main thread calculated them once the level was merged. For tests.
    #[cfg(test)]
    pub(crate) handed_back: usize,
    /// Levels in which formulas after an array laid out differently from what the workbook
    /// stores (or lost) were calculated again on the main thread, rather than merged from the
    /// workers, in the last recalculation (see [`PassHost::run_level`]), for tests.
    #[cfg(test)]
    pub(crate) relaid_levels: usize,
    /// Makes every worker thread fail, to test the fallback.
    #[cfg(test)]
    pub(crate) fail_workers: bool,
    /// Formulas a worker takes at a time, to spread small workbooks over the workers.
    #[cfg(test)]
    pub(crate) chunk: Option<usize>,
    /// The bytes a level's workers may keep, in place of `CACHE_BYTES_BUDGET`.
    #[cfg(test)]
    pub(crate) level_bytes: Option<usize>,
    /// The most bytes of arrays and text results the workers of one level handed in, in the last
    /// recalculation (see `PassHost::run_level`).
    #[cfg(test)]
    pub(crate) peak_worker_bytes: usize,
    /// Formulas of threaded levels the main thread calculated at their turn, in the last
    /// recalculation (see [`PassHost::run_level`]).
    #[cfg(test)]
    pub(crate) level_formulas_on_main: usize,
    /// Of those, the ones whose worker result was thrown away because an array before them was
    /// laid out differently from what the workbook stores.
    #[cfg(test)]
    pub(crate) level_formulas_redone: usize,
    /// Levels calculated on worker threads in which looking up the readers of arrays laid out
    /// differently from what the workbook stores ran out of the round's budget, in the last
    /// recalculation (see [`PassHost::run_level`]).
    #[cfg(test)]
    pub(crate) marking_given_up: usize,
    /// Formulas calculated in the last recalculation over every round (a round calculated again
    /// in row-major order counts once).
    #[cfg(test)]
    pub(crate) formulas_calculated: usize,
    /// Rounds calculated in the last recalculation.
    #[cfg(test)]
    pub(crate) rounds_calculated: usize,
    /// Planned rounds calculated again in row-major order in the last recalculation, and why
    /// (see [`Calc::run`]).
    #[cfg(test)]
    pub(crate) rounds_redone_in_row_major: usize,
    #[cfg(test)]
    pub(crate) redo_reasons: Vec<Redo>,
    /// A planned round of this pass or an earlier one was calculated again in row-major order, or
    /// planning a round passed its budget of index work: rounds run in row-major order from the
    /// start, without a plan, until a formula cell is entered, edited, removed or passed as changed,
    /// or the workbook becomes able to draw random numbers (see [`Calc::run`]).
    pub(crate) row_major_only: bool,
    /// The last pass found that no formula of the graph and no defined name of the workbook may
    /// draw a random number (see [`Calc::run`]).
    drawless: bool,
    /// Plans a round on one thread although the workbook can't draw random numbers, as several
    /// threads do, so a test can compare the plan's decisions across thread counts.
    #[cfg(test)]
    pub(crate) plan_one_thread: bool,
    /// The most parsed definition text a pass kept at once, workers included, in the last
    /// recalculation.
    #[cfg(test)]
    pub(crate) peak_names_text: usize,
    /// Blocks of constants summed by walking the store, workers included, in the last
    /// recalculation (see `PassHost::range_sum`).
    #[cfg(test)]
    pub(crate) block_walks: usize,
    /// Walks of the store workers made, in the last recalculation, for formulas they had
    /// already decided to hand back (see `PassHost::blocked`).
    #[cfg(test)]
    pub(crate) blocked_walks: usize,
    /// Volatile and dynamic-reference functions workers called, in the last recalculation, in
    /// formulas they had already decided to hand back (see `PassHost::blocked`).
    #[cfg(test)]
    pub(crate) blocked_calls: usize,
    /// Reads of cells and random draws workers were asked for, in the last recalculation, in
    /// formulas they had already decided to hand back (see `PassHost::blocked_reads`).
    #[cfg(test)]
    pub(crate) blocked_reads: usize,
    /// Formulas worker threads calculated in the last recalculation, those they then handed back
    /// included (see `PassHost::run_level`).
    #[cfg(test)]
    pub(crate) worker_calculated: usize,
    /// Reads worker threads served from their copied blocks in the last recalculation (see
    /// `PassHost::read_values`).
    #[cfg(test)]
    pub(crate) copies_read: usize,
    /// Pairs the planned rounds of the last recalculation noted in `Watch::unforced`.
    #[cfg(test)]
    pub(crate) unforced_noted: usize,
    /// Calculation threads regardless of the settings, the environment and the processors
    /// present, so a test means what it says on any machine.
    #[cfg(test)]
    pub(crate) threads: Option<usize>,
    /// Caps the planner's index work, to test the row-major fallback.
    #[cfg(test)]
    pub(crate) plan_budget: Option<usize>,
    /// Caps the reads a planned round notes, in place of `Plan::note_limit`.
    #[cfg(test)]
    pub(crate) note_cap: Option<usize>,
    /// Plans made in the last recalculation.
    #[cfg(test)]
    pub(crate) plans_made: usize,
    /// For each planned round checked against row-major order in the last recalculation: the
    /// reads its dynamic formulas noted (entries kept), and whether they weren't all noted.
    #[cfg(test)]
    pub(crate) watched: Vec<(usize, bool)>,
    /// Index work the checks against row-major order spent in the last recalculation.
    #[cfg(test)]
    pub(crate) check_work: usize,
}

/// Who gets the cells when two arrays want the same ones. Excel (measured by a reviewer on
/// PR #2483) lets the spill that already exists keep its cells, whichever anchor comes first;
/// the other formula shows `#SPILL!`, and clearing the winner lets it spill. The rule here, for
/// each cell both want:
///
/// 1. the anchor whose spill held that cell before this calculation keeps it, so an array that
///    grows into another's area is `#SPILL!` even when it held a spill of its own;
/// 2. otherwise an anchor that held a spill before this calculation outranks one that did not;
/// 3. otherwise the anchor first in reading order (row, then column) wins.
///
/// Rule 3 alone decides when nothing is remembered, so the result never depends on hash order
/// or evaluation order. A full recalculation remembers the layout the sheet held before it
/// started, so it agrees with the incremental one; a workbook that is calculated for the first
/// time has no such layout (rule 3 only). The xlsx reader restores the area each dynamic array
/// was saved spilling over, so a workbook opened from a file keeps the layout it was saved with.
#[derive(Clone, Debug, Default)]
struct Standing {
    /// `true`: `keys` are the anchors that held a spill (full recalculation, which lays every
    /// spill out afresh). `false`: `keys` are the formulas that held none (incremental).
    held: bool,
    keys: HashSet<Key>,
    /// The area each anchor that held a spill filled before this calculation, for the anchors the
    /// calculation lays out again (full: all of them; incremental: the formulas it recalculates).
    /// Any other anchor still fills the area the sheet shows.
    areas: HashMap<Key, RangeRef>,
}

impl Standing {
    fn had_spill(&self, k: Key) -> bool {
        self.keys.contains(&k) == self.held
    }

    /// Whether `a` takes cells from `b` when both want them and neither held them (rules 2, 3).
    fn outranks(&self, a: Key, b: Key) -> bool {
        match (self.had_spill(a), self.had_spill(b)) {
            (true, false) => true,
            (false, true) => false,
            _ => (a.1.row, a.1.col) < (b.1.row, b.1.col),
        }
    }

    /// Whether `k`'s spill held `cell` before this calculation; `now` is the area the sheet
    /// shows for `k`.
    fn held_cell(&self, k: Key, now: Option<RangeRef>, cell: CellRef) -> bool {
        self.had_spill(k) && self.areas.get(&k).copied().or(now).is_some_and(|r| r.contains(cell))
    }

    /// Whether `a` takes `cell` from `b` when both want it (rule 1, then [`Self::outranks`]). Each
    /// anchor comes with the area the sheet shows for it.
    fn outranks_at(&self, (a, a_now): (Key, Option<RangeRef>), (b, b_now): (Key, Option<RangeRef>), cell: CellRef) -> bool {
        match (self.held_cell(a, a_now, cell), self.held_cell(b, b_now, cell)) {
            (true, false) => true,
            (false, true) => false,
            _ => self.outranks(a, b),
        }
    }
}

/// A set of cells by row, each row's columns in their own set: a window of rows and columns is
/// found by one column range per row that has an entry, so the cost follows the cells in the
/// window, not those to the side of it in the same rows.
#[derive(Clone, Debug, Default)]
struct SpillErrors {
    rows: BTreeMap<(usize, u32), BTreeSet<u32>>,
}

impl SpillErrors {
    fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn clear(&mut self) {
        self.rows.clear();
    }

    fn insert(&mut self, (sheet, c): Key) {
        self.rows.entry((sheet, c.row)).or_default().insert(c.col);
    }

    fn remove(&mut self, (sheet, c): &Key) {
        if let Some(cols) = self.rows.get_mut(&(*sheet, c.row)) {
            cols.remove(&c.col);
            if cols.is_empty() {
                self.rows.remove(&(*sheet, c.row));
            }
        }
    }

    /// The cells of `sheet` in `rows` x `cols` (both inclusive), in row-major order.
    fn range(&self, sheet: usize, rows: (u32, u32), cols: (u32, u32)) -> impl Iterator<Item = CellRef> + '_ {
        self.rows
            .range((sheet, rows.0)..=(sheet, rows.1))
            .flat_map(move |(&(_, row), set)| set.range(cols.0..=cols.1).map(move |&col| CellRef::new(row, col)))
    }
}

impl Default for Calc {
    fn default() -> Self {
        Calc {
            graph: Graph::default(),
            rng: 0x9E37_79B9_7F4A_7C15,
            fixed_now: None,
            #[cfg(test)]
            ticking_now: None,
            circular: vec![],
            last_recalc_cells: 0,
            standing: Standing::default(),
            spill_errors: SpillErrors::default(),
            name_areas: 0,
            name_charges: HashMap::default(),
            spill_readers: HashSet::default(),
            parallel_min: parallel_min(),
            #[cfg(test)]
            worker_levels: 0,
            #[cfg(test)]
            worker_fallbacks: 0,
            #[cfg(test)]
            handed_back: 0,
            #[cfg(test)]
            relaid_levels: 0,
            #[cfg(test)]
            fail_workers: false,
            #[cfg(test)]
            chunk: None,
            #[cfg(test)]
            level_bytes: None,
            #[cfg(test)]
            peak_worker_bytes: 0,
            #[cfg(test)]
            level_formulas_on_main: 0,
            #[cfg(test)]
            level_formulas_redone: 0,
            #[cfg(test)]
            marking_given_up: 0,
            #[cfg(test)]
            formulas_calculated: 0,
            #[cfg(test)]
            rounds_calculated: 0,
            #[cfg(test)]
            rounds_redone_in_row_major: 0,
            #[cfg(test)]
            redo_reasons: Vec::new(),
            row_major_only: false,
            drawless: false,
            #[cfg(test)]
            plan_one_thread: false,
            #[cfg(test)]
            peak_names_text: 0,
            #[cfg(test)]
            block_walks: 0,
            #[cfg(test)]
            blocked_walks: 0,
            #[cfg(test)]
            blocked_calls: 0,
            #[cfg(test)]
            blocked_reads: 0,
            #[cfg(test)]
            worker_calculated: 0,
            #[cfg(test)]
            copies_read: 0,
            #[cfg(test)]
            unforced_noted: 0,
            #[cfg(test)]
            threads: None,
            #[cfg(test)]
            plan_budget: None,
            #[cfg(test)]
            note_cap: None,
            #[cfg(test)]
            plans_made: 0,
            #[cfg(test)]
            watched: Vec::new(),
            #[cfg(test)]
            check_work: 0,
        }
    }
}

/// Pops one finished component off Tarjan's stack, labelling its nodes with `comp_index`. The
/// component is everything up to and including `root`.
fn pop_component(stack: &mut Vec<usize>, on_stack: &mut [bool], comp: &mut [usize], comp_index: usize, root: usize) {
    while let Some(w) = stack.pop() {
        on_stack[w] = false;
        comp[w] = comp_index;
        if w == root {
            break;
        }
    }
}

/// Strongly connected components of a graph given as adjacency lists (Tarjan, iterative): each
/// node's component index, and the number of nodes in each component.
fn components(edges: &[Vec<usize>]) -> (Vec<usize>, Vec<usize>) {
    let n = edges.len();
    let (mut low, mut num) = (vec![0usize; n], vec![usize::MAX; n]);
    let (mut on_stack, mut stack, mut comp) = (vec![false; n], Vec::new(), vec![usize::MAX; n]);
    let (mut next, mut comps) = (0usize, 0usize);
    for root in 0..n {
        if num[root] != usize::MAX {
            continue;
        }
        let mut call: Vec<(usize, usize)> = vec![(root, 0)];
        num[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(top) = call.last_mut() {
            let v = top.0;
            if let Some(&w) = edges.get(v).and_then(|e| e.get(top.1)) {
                top.1 += 1;
                if num[w] == usize::MAX {
                    num[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    call.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(num[w]);
                }
                continue;
            }
            call.pop();
            if let Some(&(u, _)) = call.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == num[v] {
                pop_component(&mut stack, &mut on_stack, &mut comp, comps, v);
                comps += 1;
            }
        }
    }
    let mut size = vec![0usize; comps];
    for &c in &comp {
        if let Some(s) = size.get_mut(c) {
            *s += 1;
        }
    }
    (comp, size)
}

impl Calc {
    pub fn new() -> Self {
        Self::default()
    }

    fn now(&mut self) -> f64 {
        #[cfg(test)]
        if let Some(n) = self.ticking_now.as_mut() {
            let read = *n;
            *n += 1.0;
            return read;
        }
        if let Some(n) = self.fixed_now {
            return n;
        }
        now_serial()
    }

    /// Rebuilds the graph from scratch.
    pub fn rebuild(&mut self, wb: &Workbook) {
        // The formulas and their references (the nodes), kept while row-major order holds to see
        // whether they changed (see `row_major_only`); the rest of the old graph (its indexes) is
        // let go before the new one is built. Each new node is compared with the old one at its
        // key as it is inserted, which takes that one out, so the old nodes shrink as the new
        // ones grow; at the first difference they are let go.
        let holding = self.row_major_only;
        let mut before = holding.then(|| std::mem::take(&mut self.graph.nodes));
        #[cfg(test)]
        let whole_before = before.clone();
        self.graph = Graph::default();
        let mut circ = Vec::new();
        self.spill_errors.clear();
        let mut names = NameCache::default();
        self.name_charges.clear();
        for (si, sheet) in wb.sheets.iter().enumerate() {
            for (c, cell) in sheet.cells.iter() {
                if cell.value == Value::Error(CellError::Spill) {
                    self.spill_errors.insert((si, c));
                }
                if let Some((areas, dynamic, drawn, lookups)) = self.resolve_charged(&mut names, wb, (si, c), cell.formula.as_deref()) {
                    let node = Node::drawing(areas, dynamic, cell.formula.clone(), Some((drawn, lookups)));
                    take_if_same(&mut before, (si, c), &node);
                    self.graph.insert((si, c), node);
                    if cell.value == Value::Error(CellError::Circ) {
                        circ.push((si, c));
                    }
                } else if cell.py.is_some() {
                    // A Python cell lays out its kept result, so it is calculated like a formula
                    // that reads nothing: its spill is blocked and unblocked like a formula's.
                    let node = Node::new(Vec::new(), false, None);
                    take_if_same(&mut before, (si, c), &node);
                    self.graph.insert((si, c), node);
                }
            }
        }
        self.graph.settle();
        self.name_areas = names.stored();
        // From the arrays the sheets hold now (a rebuild after undo or redo calculates nothing).
        self.spill_readers.clear();
        for (si, sheet) in wb.sheets.iter().enumerate() {
            for anchor in sheet.spill_ranges.keys() {
                self.mark_spill_reader(wb, (si, *anchor));
            }
        }
        self.circular = if wb.calc.iterative { Vec::new() } else { self.loops_among(&circ) };
        // The same formulas (the same text where not the same `Arc`) with the same references:
        // row-major order still holds. A formula replaced by one that reads the same cells
        // counts as a change (see `Node`'s `PartialEq`). Every new node matched an old one at its
        // key, so the old nodes are the same when none is left over.
        let same = before.is_some_and(|nodes| nodes.is_empty());
        #[cfg(test)]
        assert_eq!(same, whole_before.is_some_and(|nodes| nodes == self.graph.nodes), "the nodes compared as they are inserted");
        if holding && !same {
            self.row_major_only = false;
        }
    }

    /// Gives back to `names` what the formulas at `keys` were charged, each key once: a batch does
    /// this for all its cells before it resolves any, so whether a new reader fits within the budget
    /// doesn't depend on whether a cell it replaces comes before or after it.
    fn give_back_charges(&mut self, names: &mut NameCache, keys: &[Key]) {
        if self.name_charges.is_empty() {
            return;
        }
        for k in keys {
            if let Some(old) = self.name_charges.remove(k) {
                names.give_back(old);
            }
        }
    }

    /// Resolves the precedents of the formula at `k` (none when `formula` is `None` or doesn't
    /// parse) against `names`, giving back what the cell was charged before (a key met twice in one
    /// batch) and recording what it is charged now, so the running total in `names` stays the sum
    /// of the charges in `name_charges`.
    fn resolve_charged(&mut self, names: &mut NameCache, wb: &Workbook, k: Key, formula: Option<&Formula>) -> Option<(Vec<Area>, bool, Draws, u8)> {
        // Most workbooks charge no formula: then nothing is looked up.
        if !self.name_charges.is_empty()
            && let Some(old) = self.name_charges.remove(&k)
        {
            names.give_back(old);
        }
        let before = names.stored();
        let resolved = formula.and_then(|f| f.with_expr(|e| precedents_drawing(wb, k.0, e, names)))?;
        let charge = names.stored().saturating_sub(before);
        if charge > 0 {
            self.name_charges.insert(k, charge);
        }
        Some(resolved)
    }

    /// The circular references of a rebuilt workbook (after undo, redo or a rollback, which put
    /// back cells without calculating them), from the formulas whose cached value is `#CIRC!`:
    /// the listed cells still on a loop, and one cell of each loop none of them is on.
    fn loops_among(&self, circ: &[Key]) -> Vec<Key> {
        if circ.is_empty() {
            return Vec::new();
        }
        let n = circ.len();
        let index: HashMap<Key, usize> = circ.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        // Edges from a cell to the `#CIRC!` formulas that read it; loops are the same either way.
        let mut deps = Vec::new();
        let edges: Vec<Vec<usize>> = circ
            .iter()
            .map(|k| {
                deps.clear();
                self.graph.dependents(k.0, k.1, &mut deps);
                let mut e: Vec<usize> = deps.iter().filter_map(|d| index.get(d).copied()).collect();
                e.sort_unstable();
                e.dedup();
                e
            })
            .collect();
        // Loop members: nodes in a component of more than one, or with an edge to themselves.
        let (comp, size) = components(&edges);
        let on_loop = |i: usize| comp.get(i).and_then(|c| size.get(*c)).is_some_and(|s| *s > 1) || edges.get(i).is_some_and(|e| e.contains(&i));
        // A formula with dynamic references (INDIRECT, OFFSET) may close a loop the graph can't see.
        let mut out: Vec<Key> =
            self.circular.iter().copied().filter(|k| index.get(k).is_some_and(|&i| on_loop(i) || self.graph.dynamic.contains(k))).collect();
        let mut covered: HashSet<usize> = out.iter().filter_map(|k| index.get(k)).filter_map(|&i| comp.get(i).copied()).collect();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| circ.get(i).map(|(s, c)| (*s, c.row, c.col)));
        for i in order {
            if let (Some(&c), Some(&k)) = (comp.get(i), circ.get(i))
                && on_loop(i)
                && covered.insert(c)
            {
                out.push(k);
            }
        }
        out
    }

    /// The cells of `sheet` in `rows` x `cols` (inclusive, `cols` a lower and an upper column) that
    /// show `#SPILL!`, in row-major order.
    fn spill_errors_in(&self, wb: &Workbook, sheet: usize, rows: (u32, u32), cols: (u32, u32)) -> Vec<CellRef> {
        let Some(sh) = wb.sheet(sheet) else { return Vec::new() };
        self.spill_errors.range(sheet, rows, cols).filter(|c| sh.cells.get(*c).is_some_and(|x| x.value == Value::Error(CellError::Spill))).collect()
    }

    /// The formulas showing `#SPILL!` on `sheet` at or above and to the left of `end`: what a
    /// cell emptied or a spill area freed there may unblock.
    fn unblock_candidates(&self, wb: &Workbook, sheet: usize, end: CellRef) -> Vec<Key> {
        let cells = self.spill_errors_in(wb, sheet, (0, end.row), (0, end.col));
        cells.into_iter().filter(|c| self.graph.nodes.contains_key(&(sheet, *c))).map(|c| (sheet, c)).collect()
    }

    /// Recalculates every formula (F9 / Ctrl+Alt+F9, and after loading).
    pub fn recalc_all(&mut self, wb: &mut Workbook) {
        self.rebuild(wb);
        // The layout the sheets hold now decides who keeps cells two arrays both want.
        // (A Python cell that holds a spill counts too, as it does in the incremental pass.)
        let mut areas: HashMap<Key, RangeRef> = HashMap::default();
        for i in 0..wb.sheets.len() {
            if let Some(sh) = wb.sheet(i) {
                areas.extend(
                    sh.spill_ranges
                        .iter()
                        .filter(|(a, _)| sh.cell(**a).is_some_and(|c| c.formula.is_some() || c.py.is_some()))
                        .map(|(a, r)| ((i, *a), *r)),
                );
            }
        }
        let held = areas.keys().copied().collect();
        // Spills are laid out again from the formulas where they are now (a structural edit moves
        // or deletes the formulas, not the values they spilled).
        for i in 0..wb.sheets.len() {
            if wb.sheet(i).is_some_and(|s| !s.spill_ranges.is_empty() || !s.spill.is_empty())
                && let Some(sh) = wb.sheet_mut(i)
            {
                sh.spill.clear();
                sh.spill_ranges.clear();
            }
        }
        let all: Vec<Key> = self.graph.nodes.keys().copied().collect();
        self.standing = Standing { held: true, keys: held, areas };
        self.run(wb, all, true);
        self.standing = Standing::default();
    }

    /// Resolves the precedents of the formulas at `keys` again from the workbook's current defined
    /// names, as [`Calc::cells_changed`] does, without calculating anything: for formulas whose
    /// names were rewritten in manual mode, whose values wait for the next calculation while Trace
    /// Precedents and the what-if trials read the graph at once. A formula that doesn't parse
    /// leaves the graph, as [`Calc::rebuild`] leaves it out; a cell without a formula is skipped.
    pub fn resolve_again(&mut self, wb: &Workbook, keys: &[Key]) {
        // The formulas' references may change: the next pass plans again (see `row_major_only`).
        self.row_major_only = false;
        let mut names = NameCache::with_stored(self.name_areas);
        self.give_back_charges(&mut names, keys);
        for &k in keys {
            let Some(f) = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_ref()) else { continue };
            match self.resolve_charged(&mut names, wb, k, Some(&**f)) {
                Some((areas, dynamic, drawn, lookups)) => {
                    self.graph.insert(k, Node::drawing(areas, dynamic, Some(f.clone()), Some((drawn, lookups))))
                }
                None => self.graph.remove(k),
            }
            self.mark_spill_reader(wb, k);
        }
        self.name_areas = names.stored();
        self.graph.settle();
    }

    /// Updates the graph for cells whose content changed and recalculates what depends on them.
    pub fn cells_changed(&mut self, wb: &mut Workbook, changed: &[Key]) {
        let mut cleared: Vec<(usize, RangeRef)> = Vec::new();
        // The budget on areas taken from names counts on from what the graph's formulas hold: an
        // edited formula gives its charge back before it is resolved again, so editing or refilling
        // the same readers doesn't spend it. The whole batch gives its charges back first.
        let mut names = NameCache::with_stored(self.name_areas);
        self.give_back_charges(&mut names, changed);
        for &k in changed {
            if wb.sheet(k.0).and_then(|s| s.cell(k.1)).is_some_and(|c| c.value == Value::Error(CellError::Spill)) {
                self.spill_errors.insert(k);
            } else {
                self.spill_errors.remove(&k);
            }
            let formula = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_ref());
            // A formula (or Python cell) entered, changed or removed: the next pass plans again
            // (see `row_major_only`).
            if formula.is_some() || self.graph.nodes.contains_key(&k) || wb.sheet(k.0).and_then(|s| s.cell(k.1)).is_some_and(|c| c.py.is_some()) {
                self.row_major_only = false;
            }
            let precedent = self.resolve_charged(&mut names, wb, k, formula.map(|f| &**f));
            let py = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.py.as_ref());
            let python = py.is_some();
            // A Python cell whose result (if any) is not an array spills nothing.
            let spills = py.and_then(|p| p.result_value()).is_some_and(|v| matches!(v, Value::Array(_)));
            match precedent {
                Some((areas, dynamic, drawn, lookups)) => {
                    self.graph.insert(k, Node::drawing(areas, dynamic, formula.cloned(), Some((drawn, lookups))))
                }
                // See `rebuild`: its spill is laid out again from its result when it is calculated.
                None if python => {
                    self.graph.insert(k, Node::new(Vec::new(), false, None));
                    // New code has no result yet: the spill the cell had (its old result's, or a
                    // formula's) goes, and what read it is recalculated, as for a formula
                    // replaced by a constant.
                    if !spills
                        && let Some(sh) = wb.sheet_mut(k.0)
                        && let Some(r) = sh.spill_ranges.remove(&k.1)
                    {
                        sh.clear_spill(r);
                        cleared.push((k.0, r));
                    }
                }
                None => {
                    self.graph.remove(k);
                    // A formula replaced by a constant (or cleared) takes its spilled values with it.
                    if let Some(sh) = wb.sheet_mut(k.0)
                        && let Some(r) = sh.spill_ranges.remove(&k.1)
                    {
                        for c in r.iter() {
                            sh.spill.remove(&c);
                        }
                        cleared.push((k.0, r));
                    }
                    // A formula that doesn't parse evaluates to #NAME?.
                    if let Some(cell) = wb.sheet_mut(k.0).and_then(|s| s.cells.get_mut(k.1))
                        && cell.formula.is_some()
                    {
                        cell.value = Value::Error(CellError::Name);
                        self.spill_errors.remove(&k);
                    }
                }
            }
            self.mark_spill_reader(wb, k);
        }
        self.name_areas = names.stored();
        self.graph.settle();
        if wb.calc.mode == CalcMode::Manual {
            // Only the edited formulas themselves are evaluated.
            let own: Vec<Key> = changed.iter().copied().filter(|k| self.graph.nodes.contains_key(k)).collect();
            self.run(wb, own, false);
            return;
        }
        let mut seeds: Vec<Key> = changed.to_vec();
        let mut emptied: Vec<Key> = Vec::new();
        // Typing into (or clearing) a cell a dynamic array spills over (or would spill over)
        // re-evaluates the anchor, which may now be blocked or unblocked.
        // With many changed cells (a paste) a sheet's spill areas are indexed once instead of being
        // walked for each one, when registering them costs less than walking them would.
        let mut areas = SpillIndex::default();
        let mut strategy: HashMap<usize, bool> = HashMap::default();
        let mut per_sheet: HashMap<usize, usize> = HashMap::default();
        for k in changed {
            *per_sheet.entry(k.0).or_insert(0) += 1;
        }
        let mut at = Vec::new();
        for &k in changed {
            if let Some(sh) = wb.sheet(k.0) {
                let indexed = *strategy.entry(k.0).or_insert_with(|| {
                    let indexed = index_spills(changed.len(), per_sheet[&k.0], sh.spill_ranges.values());
                    if indexed {
                        for (anchor, r) in &sh.spill_ranges {
                            areas.insert_rect((k.0, *anchor), *r, false);
                        }
                    }
                    indexed
                });
                if indexed {
                    // Anchor order, as walking `spill_ranges` gives.
                    areas.meeting(k.0, RangeRef::new(k.1, k.1), &mut at);
                    seeds.extend(at.iter().filter(|a| **a != k.1).map(|a| (k.0, *a)));
                } else {
                    for (anchor, r) in &sh.spill_ranges {
                        if *anchor != k.1 && r.contains(k.1) {
                            seeds.push((k.0, *anchor));
                        }
                    }
                }
                if !self.spill_errors.is_empty() {
                    let (r0, c0) = (k.1.row.saturating_sub(64), k.1.col.saturating_sub(64));
                    seeds.extend(self.spill_errors_in(wb, k.0, (r0, k.1.row), (c0, k.1.col)).into_iter().filter(|c| *c != k.1).map(|c| (k.0, c)));
                }
                if !sh.cells.has(k.1) {
                    match emptied.iter_mut().find(|x| x.0 == k.0) {
                        Some(x) => x.1 = CellRef::new(x.1.row.max(k.1.row), x.1.col.max(k.1.col)),
                        None => emptied.push(k),
                    }
                }
            }
        }
        // So can the area a removed formula spilled over.
        for (si, r) in &cleared {
            match emptied.iter_mut().find(|x| x.0 == *si) {
                Some(x) => x.1 = CellRef::new(x.1.row.max(r.end.row), x.1.col.max(r.end.col)),
                None => emptied.push((*si, r.end)),
            }
        }
        // An emptied cell can unblock an anchor any distance above or to the left of it.
        for (si, end) in emptied {
            seeds.extend(self.unblock_candidates(wb, si, end));
        }
        // Spill areas of changed anchors also change. They stay rectangles: one seed per spilled
        // cell listed the formulas reading the area once per cell.
        let mut areas: Vec<(usize, RangeRef)> = cleared;
        for &k in changed {
            if let Some(r) = wb.sheet(k.0).and_then(|s| s.spill_ranges.get(&k.1)) {
                areas.push((k.0, *r));
            }
        }
        let t0 = prof_now();
        let dirty = self.dirty_closure(wb, &seeds, &areas);
        let t1 = prof_now();
        let n = dirty.len();
        self.run(wb, dirty, false);
        if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
            eprintln!("recalc: {} seeds, closure {} cells {:.1} ms, run {:.1} ms", seeds.len(), n, t1 - t0, prof_now() - t1);
        }
    }

    /// The formulas to recalculate after `seeds` and every cell of `areas` changed: the seeds
    /// that are formulas, and everything that reads them, directly or through other formulas.
    fn dirty_closure(&self, wb: &Workbook, seeds: &[Key], areas: &[(usize, RangeRef)]) -> Vec<Key> {
        let mut seen: HashSet<Key> = HashSet::default();
        let mut queue: VecDeque<Key> = VecDeque::new();
        // Each range-index entry is listed once in the whole walk: many changed cells under one
        // broad reference (or many formulas inside one) would otherwise list every formula reading
        // it once per cell, which squared the work.
        let mut taken = Taken::default();
        let mut deps = Vec::new();
        for k in seeds {
            if self.graph.nodes.contains_key(k) && seen.insert(*k) {
                queue.push_back(*k);
            }
            deps.clear();
            self.graph.dependents_untaken(k.0, k.1, &mut taken, &mut deps);
            for d in deps.drain(..) {
                if seen.insert(d) {
                    queue.push_back(d);
                }
            }
        }
        for &(si, r) in areas {
            if let Some(sh) = wb.sheet(si) {
                for (c, _) in sh.cells.iter_range(r) {
                    if self.graph.nodes.contains_key(&(si, c)) && seen.insert((si, c)) {
                        queue.push_back((si, c));
                    }
                }
            }
            deps.clear();
            self.graph.dependents_of_range(si, r, &mut deps);
            for d in deps.drain(..) {
                if seen.insert(d) {
                    queue.push_back(d);
                }
            }
        }
        for k in &self.graph.dynamic {
            if seen.insert(*k) {
                queue.push_back(*k);
            }
        }
        while let Some(k) = queue.pop_front() {
            deps.clear();
            self.graph.dependents_untaken(k.0, k.1, &mut taken, &mut deps);
            for d in deps.drain(..) {
                if seen.insert(d) {
                    queue.push_back(d);
                }
            }
        }
        seen.into_iter().collect()
    }

    /// Evaluates the dirty set and writes results (and spills) back, in rounds: a round
    /// calculates the dirty formulas, writes them back, and the formulas that read an array laid
    /// out differently from what the workbook stored (and, once, every dynamic formula) make up
    /// the next one. At most 8 rounds, as without a plan.
    ///
    /// A round is planned (levels, wide ones on worker threads) or calculated in row-major order.
    /// A planned round is kept only when it gives what a row-major round gives from the same
    /// state (`agrees_with_row_major`): where it may not (a formula of a level met a circular
    /// reference, two arrays meet, or a formula read cells of an array laid out differently from
    /// what the workbook stores where the two orders don't surely agree on whether the array was
    /// laid out by then), it is calculated again in row-major order before anything is written,
    /// from the same random seed. Every round then ends as a row-major round would, so the pass
    /// does: the plan, the thread count and unrelated formulas don't change where a loop through
    /// arrays, INDIRECT or OFFSET ends.
    ///
    /// Once a planned round has been calculated again, the rest of the pass and the passes after
    /// it run in row-major order from the start, without a plan (`row_major_only`): the round
    /// would most likely be calculated twice again. So do they once planning a round passed its
    /// budget of index work, which the next edit would most likely spend again. That lasts until
    /// a formula cell is entered, edited, removed or passed as changed, as the readers of a
    /// changed defined name are (`cells_changed`, `resolve_again`, or a `rebuild` that finds the
    /// graph's formulas changed); a full recalculation alone keeps it. A row-major
    /// round gives what a kept planned round gives, so only the cost and the order RAND draws in
    /// change.
    ///
    /// On one thread a round is calculated in row-major order without a plan while no formula of
    /// the graph and no defined name may draw a random number (`Node::may_draw`, `names_may_draw`,
    /// both wider than the draws they stand for): the plan would cost the round time and, with
    /// no draws to order, change none of its values. So do several threads for a round of fewer
    /// dirty formulas than a level needs to go to worker threads (`parallel_min`): none of its
    /// levels could. Several threads plan the larger rounds of such a workbook, and may set the
    /// hold where one thread doesn't; the hold is let go on every thread count when the workbook
    /// becomes able to draw, so from then on the passes plan, hold and draw alike on any thread
    /// count, as long as it stays able to.
    ///
    /// The stale-reader rule: when an array comes out differently from what the workbook stores
    /// for it (new, moved, grown, shrunk, gone, or other values), a formula that read its area
    /// before it was laid out is stale and is calculated again in the next round. These places
    /// enforce it:
    /// - The planner (`spill_waits` in `Graph::levels`) puts the static readers of a dirty
    ///   anchor's stored spill range after it, and a reader after the nearest dirty formula above
    ///   its area in each of the area's columns, unless a cell between blocks it.
    /// - `PassHost::run_level`, in a level calculated on worker threads: a worker reads the state
    ///   from before the level, so the formulas after such an array in the level whose references
    ///   meet its new area, and every dynamic formula after it, are calculated again on the main
    ///   thread at their turn, as one thread would see them.
    /// - `write_back` sends the static readers of every changed spill area round again; every
    ///   dynamic formula runs again once, after the first round that laid out arrays, as without
    ///   a plan.
    fn run(&mut self, wb: &mut Workbook, mut dirty: Vec<Key>, full: bool) {
        self.last_recalc_cells = 0;
        let mut seen: HashSet<Key> = HashSet::default();
        if !full {
            self.standing = Standing::default();
        }
        #[cfg(test)]
        {
            self.worker_levels = 0;
            self.worker_fallbacks = 0;
            self.handed_back = 0;
            self.relaid_levels = 0;
            self.level_formulas_redone = 0;
            self.marking_given_up = 0;
            self.peak_names_text = 0;
            self.peak_worker_bytes = 0;
            self.block_walks = 0;
            self.blocked_walks = 0;
            self.blocked_calls = 0;
            self.blocked_reads = 0;
            self.worker_calculated = 0;
            self.copies_read = 0;
            self.unforced_noted = 0;
            self.formulas_calculated = 0;
            self.rounds_calculated = 0;
            self.rounds_redone_in_row_major = 0;
            self.redo_reasons.clear();
            self.watched.clear();
            self.check_work = 0;
            self.plans_made = 0;
            self.level_formulas_on_main = 0;
        }
        // Formulas and names don't change during a pass: the answer holds for all its rounds. The
        // names' texts are not looked through while a formula may draw.
        let drawless = !self.graph.may_draw() && !names_may_draw(wb);
        if self.drawless && !drawless {
            self.row_major_only = false;
        }
        self.drawless = drawless;
        // Iterative calculation reads previous values as it goes: one thread keeps that simple.
        let threads = if wb.calc.iterative { 1 } else { self.calc_threads(wb) };
        let mut dynamic_again = !self.graph.dynamic.is_empty();
        for _round in 0..8 {
            if dirty.is_empty() {
                break;
            }
            if !full {
                self.note_standing(wb, &dirty, &mut seen);
            }
            // Row-major order is a good topological guess; on-demand evaluation fixes the rest.
            dirty.sort_by_key(|(s, c)| (*s, c.row, c.col));
            let mut exprs: HashMap<Key, std::sync::Arc<Expr>> = HashMap::with_capacity_and_hasher(dirty.len(), Default::default());
            for k in &dirty {
                if let Some(e) = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_ref()).and_then(|f| f.expr_arc()) {
                    exprs.insert(*k, e);
                }
            }
            let tp = prof_now();
            // Planned on one thread too while the workbook can draw random numbers, so they are
            // drawn in the same order whatever the machine and the setting (without draws, one
            // thread, or a round too small for worker threads, runs in row-major order, which
            // gives a kept plan's values; see above). Not
            // planned with iterative calculation on: a loop closed through INDIRECT or OFFSET is
            // one the plan can't see, and in the plan's order it would be entered at a different
            // cell than in row-major order and end on different values.
            let plan = if wb.calc.iterative || self.row_major_only || self.skips_plan(threads, drawless, dirty.len()) {
                None
            } else {
                match self.plan(wb, &dirty) {
                    Ok(plan) => Some(plan),
                    // Planning passed its budget: the next edit would most likely spend it again,
                    // so what follows runs in row-major order until a formula changes, as after a
                    // round calculated again (see `row_major_only`).
                    Err(graph::NoPlan::Budget { work }) => {
                        self.row_major_only = true;
                        if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
                            eprintln!("  planning given up after {work} index work: row-major order until a formula changes");
                        }
                        None
                    }
                    Err(graph::NoPlan::Other) => None,
                }
            };
            #[cfg(test)]
            {
                self.plans_made += usize::from(plan.is_some());
            }
            if std::env::var_os("GRIDCRAFT_PROFILE").is_some()
                && let Some(p) = &plan
            {
                let sizes: Vec<usize> = p.level_sizes().take(12).collect();
                eprintln!(
                    "  plan: {} levels over {} formulas, {} behind cycles, {} of {} index work, {} wide readers, level sizes {:?}, {} threads, {:.1} ms",
                    p.bounds.len(),
                    p.leveled,
                    p.order.len() - p.leveled,
                    p.work(),
                    p.budget(),
                    p.wide,
                    sizes,
                    threads,
                    prof_now() - tp
                );
            }
            let te = prof_now();
            let mut rng = self.rng;
            // One reading of the clock a round, as without a plan: a round calculated again in
            // row-major order reads the time its planned try read.
            let now = self.now();
            let planned = self.calculate_round(wb, &exprs, &dirty, plan.as_ref(), threads, &mut rng, now);
            let redo = match (&planned, &plan) {
                (None, _) => Some(Redo::Cycle),
                (Some(out), Some(p)) => {
                    let mut budget = p.budget();
                    let agrees = self.agrees_with_row_major(wb, &dirty, out, &mut budget);
                    #[cfg(test)]
                    {
                        self.watched.push((out.watch.reads.len(), out.watch.unknown));
                        self.unforced_noted += out.watch.unforced.len();
                        self.check_work += p.budget().saturating_sub(budget);
                    }
                    agrees.err()
                }
                (Some(_), None) => None,
            };
            // Nothing reads the plan after the check: it is let go before a round calculated again
            // in row-major order holds its results.
            drop(plan);
            let out = match (planned, redo) {
                (Some(out), None) => out,
                (planned, why) => {
                    // No value of the planned try is kept: the round is calculated in row-major
                    // order from the same random seed, as a round without a plan is, and so is
                    // what follows until a formula changes (see `row_major_only`). Its output is
                    // released first, so the two calculations never hold their results at once.
                    drop(planned);
                    self.row_major_only = true;
                    if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
                        eprintln!("  round calculated again in row-major order: {why:?}");
                    }
                    #[cfg(test)]
                    {
                        self.rounds_redone_in_row_major += 1;
                        if let Some(why) = why {
                            self.redo_reasons.push(why);
                        }
                    }
                    rng = self.rng;
                    self.calculate_round(wb, &exprs, &dirty, None, threads, &mut rng, now).unwrap_or_default()
                }
            };
            let RoundOut { results, spills, cycles, watch: _ } = out;
            #[cfg(test)]
            {
                self.formulas_calculated += results.len();
                self.rounds_calculated += 1;
            }
            self.rng = rng;
            if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
                eprintln!("  eval {} formulas {:.1} ms", results.len(), prof_now() - te);
            }
            let tw = prof_now();
            self.last_recalc_cells += results.len();
            // The loops this round finds replace the ones listed for the formulas it evaluated.
            if !self.circular.is_empty() {
                let evaluated: HashSet<Key> = dirty.iter().copied().collect();
                self.circular.retain(|k| !evaluated.contains(k));
            }
            self.circular.extend(cycles);
            let mut spill_changes = self.write_back(wb, &dirty, results, &spills);
            // Formulas with references only known while evaluating (INDIRECT, OFFSET) may have read
            // a spill area before it was laid out: they are evaluated once more.
            if dynamic_again && !spills.is_empty() {
                dynamic_again = false;
                spill_changes.extend(self.graph.dynamic.iter().copied());
            }
            if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
                eprintln!("  write-back {:.1} ms", prof_now() - tw);
            }
            spill_changes.sort_by_key(|(s, c)| (*s, c.row, c.col));
            spill_changes.dedup();
            if spill_changes.is_empty() {
                break;
            }
            dirty = self.dirty_closure(wb, &spill_changes, &[]);
        }
        // Loops among formulas the run did not evaluate stay listed while they are still formulas.
        // Iterative calculation reports none.
        if wb.calc.iterative {
            self.circular.clear();
        } else {
            self.circular.retain(|k| self.graph.nodes.contains_key(k));
        }
    }

    /// Calculation threads for `wb` (see [`thread_count`]), or the count a test set (`threads`).
    fn calc_threads(&self, wb: &Workbook) -> usize {
        #[cfg(test)]
        if let Some(n) = self.threads {
            return n;
        }
        thread_count(&wb.calc)
    }

    /// Whether a round of `formulas` on `threads` threads is calculated without a plan because the
    /// workbook can't draw random numbers (`drawless`, see [`Calc::run`]): on one thread, or when
    /// the round has fewer formulas than a level needs to go to worker threads (`parallel_min`),
    /// so that no level of it could; not in a test that set `plan_one_thread`.
    fn skips_plan(&self, threads: usize, drawless: bool, formulas: usize) -> bool {
        #[cfg(test)]
        if self.plan_one_thread {
            return false;
        }
        drawless && (threads == 1 || formulas < self.parallel_min)
    }

    /// The plan of a round over `dirty` (see [`Graph::levels`]), or in a test within the index
    /// work `plan_budget` allows.
    fn plan(&self, wb: &Workbook, dirty: &[Key]) -> Result<graph::Plan, graph::NoPlan> {
        #[cfg(test)]
        if self.plan_budget.is_some() {
            return self.graph.levels_within(wb, dirty, self.plan_budget);
        }
        self.graph.levels(wb, dirty)
    }

    /// The reads a round planned as `plan` may note (see [`graph::Plan::note_limit`]), or the cap
    /// a test set (`note_cap`).
    fn note_limit(&self, plan: &graph::Plan) -> usize {
        #[cfg(test)]
        if let Some(n) = self.note_cap {
            return n;
        }
        plan.note_limit()
    }

    /// What each formula of `dirty` held before this calculation touched it (an incremental
    /// one; see [`Standing`]): for the ones not in `seen` yet, the area each spill held, and the
    /// ones that held none.
    fn note_standing(&mut self, wb: &Workbook, dirty: &[Key], seen: &mut HashSet<Key>) {
        for &k in dirty {
            if seen.insert(k) {
                match wb.sheet(k.0).and_then(|s| s.spill_ranges.get(&k.1)) {
                    Some(r) => {
                        self.standing.areas.insert(k, *r);
                    }
                    None => {
                        self.standing.keys.insert(k);
                    }
                }
            }
        }
    }

    /// Calculates one round's formulas: in `plan`'s order, or in row-major order (`dirty`)
    /// without one, with `NOW()` and `TODAY()` reading `now`. What they gave, the arrays laid
    /// out and the circular references found, or `None` when a formula of a level met a cycle
    /// (only with a plan; the round is then calculated again without it, see `run`).
    #[allow(clippy::too_many_arguments)]
    fn calculate_round(
        &mut self,
        wb: &Workbook,
        exprs: &HashMap<Key, std::sync::Arc<Expr>>,
        dirty: &[Key],
        plan: Option<&graph::Plan>,
        threads: usize,
        rng: &mut u64,
        now: f64,
    ) -> Option<RoundOut> {
        let python: HashMap<Key, Value> = dirty
            .iter()
            .filter_map(|k| wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.py.as_ref()).and_then(|p| p.result_value()).map(|v| (*k, v)))
            .collect();
        let mut host = PassHost::new(wb, exprs, Some(&self.graph), rng, now).with_python(python);
        host.standing = Some(&self.standing);
        host.iterate = wb.calc.iterative;
        // A planned round notes when each formula was calculated and what the dynamic ones read,
        // for `agrees_with_row_major`, as many reads as `Plan::note_limit` allows.
        host.watch = plan.is_some();
        if host.watch {
            // One time for each formula of the round.
            host.watch_out.times.reserve(dirty.len());
            host.index_stored();
        }
        host.watch_out.budget = plan.map_or(0, |p| self.note_limit(p));
        // Looking up the readers of the arrays a level on worker threads lays out differently
        // from what is stored may cost as much as checking the round (`Plan::budget`), on its own
        // count: a one-thread round makes no such look-ups, and the check's outcome must not
        // depend on the thread count.
        host.marks_left = plan.map_or(0, graph::Plan::budget);
        #[cfg(test)]
        {
            host.fail_workers = self.fail_workers;
            if let Some(n) = self.chunk {
                host.chunk = n;
            }
            host.level_bytes = self.level_bytes;
        }
        // Whether a formula of a level met a cycle: listed in `cycles` (with iteration on there
        // is no plan; see `run`). The levels after it and the formulas on or behind cycles are
        // not calculated, as the round starts again.
        let mut met_cycle = false;
        match plan {
            Some(plan) => {
                met_cycle = plan.levels().any(|level| {
                    host.run_level(level, threads, self.parallel_min);
                    !host.cycles.is_empty()
                });
                if !met_cycle {
                    for &k in plan.rest() {
                        host.calculate(k);
                    }
                }
            }
            None => {
                for k in dirty {
                    host.calculate(*k);
                }
            }
        }
        if host.iterate && !host.members.is_empty() {
            // With iteration on there is no plan (see `run`): the loops go round in row-major order.
            let passes = host.iterate_loops(dirty, wb.calc.max_iterations, wb.calc.max_change);
            if std::env::var_os("GRIDCRAFT_PROFILE").is_some() {
                eprintln!("  iterative calculation: {} passes over {} formulas", passes, host.tainted.len());
            }
        }
        #[cfg(test)]
        {
            self.worker_levels += host.worker_levels;
            self.worker_fallbacks += host.fallbacks;
            self.handed_back += host.handed_back;
            self.relaid_levels += host.relaid_levels;
            self.level_formulas_redone += host.redone;
            self.marking_given_up += host.marks_given_up;
            self.peak_names_text = self.peak_names_text.max(host.peak_names_text);
            self.peak_worker_bytes = self.peak_worker_bytes.max(host.peak_worker_bytes);
            self.level_formulas_on_main += host.on_main;
            self.block_walks += host.block_walks;
            self.blocked_walks += host.blocked_walks;
            self.blocked_calls += host.blocked_calls;
            self.blocked_reads += host.blocked_reads;
            self.worker_calculated += host.worker_calculated;
            self.copies_read += host.copies_read;
        }
        if met_cycle {
            return None;
        }
        let watch = std::mem::take(&mut host.watch_out);
        Some(RoundOut { results: host.results, spills: host.spills, cycles: host.cycles, watch })
    }

    /// Whether the planned round `out` (over `dirty`, in row-major order) gives what a round in
    /// row-major order gives from the same state, or why it may not (see `run`).
    ///
    /// A formula reads the same thing in both orders except where what it reads depends on
    /// whether a formula was calculated by then. A formula cell isn't such a read: reading one
    /// calculates it first in both. A cell an array of the round covers, or its anchor's stored
    /// spill covered, is, when that array reads differently from what the workbook stores (new,
    /// moved, resized, gone, other values): before it is laid out the cell reads as stored, after
    /// as the new array. So for each such array, each formula that may read its cells besides the
    /// anchor (by its references, which the graph lists, or as a dynamic formula of the round read
    /// them, which the host noted) must surely read them before the array is laid out in both
    /// orders, or surely after in both:
    /// - planned: from when each was calculated (`Watch::times`): the array before the reader
    ///   started, or after it finished;
    /// - row-major: a formula is calculated at its turn, or earlier inside the calculation of a
    ///   formula before it that reads it, never before the first formula in row-major order that
    ///   may read it, directly or through others (`forcing_roots`): the array's turn before the
    ///   reader could start, or the reader's turn before the array could start;
    /// - or the reader comes before the anchor in row-major order, is planned after the array and
    ///   read its cells only through blocks holding the anchor: in row-major order such a read
    ///   calculates the anchor before it takes a value, so it reads them laid out in both orders
    ///   (`Watch::unforced` lists the readers before an anchor that read them any other way: one
    ///   cell, or a block the array reaches into from outside).
    ///
    /// Two arrays of the round that meet, or an array over another anchor's stored spill, make
    /// what a cell reads depend on which of them is done; such a round isn't kept either (the
    /// checks above miss one shape of it, an array laid out as stored that meets a new one; see
    /// the code). By induction over the row-major order, a round that passes reads the same
    /// values in both orders and gives the same results and arrays; the random draws are the
    /// exception (they come in the plan's order).
    ///
    /// What it costs: a pass over the round's arrays, and for each changed array the readers of
    /// its cells, looked up through the graph for each of its two areas (the old and the new)
    /// in two parts (the rest of the anchor's row, and the rows below): up to four look-ups an
    /// array where `write_back` makes one. The look-ups, a unit per noted read, per array and
    /// block its look-up inspects and per array it meets, and, only when a reader is found, the
    /// walk of `forcing_roots` are charged to `budget` by the budget rule (`Plan::budget`, see
    /// `index_budget`), which also says why the look-ups' per-cell probes are not. A round whose reads weren't all noted
    /// (`Plan::note_limit`), or whose check runs out of `budget`, isn't kept when an array of it
    /// changed; one in which no array changed is kept without looking at them.
    fn agrees_with_row_major(&self, wb: &Workbook, dirty: &[Key], out: &RoundOut, budget: &mut usize) -> Result<(), Redo> {
        // Arrays that meet another array of the round or another anchor's stored spill. This scan
        // runs before the "no array changed" return below on purpose, though it costs more: two
        // arrays that both read as stored can still have stored areas that cross, since the xlsx
        // reader keeps Python spill areas unchecked, and such a round must go back to row-major
        // order (see `two_arrays_stored_across_each_other_send_the_round_back`).
        let mut laid = SpillIndex::default();
        for (k, a) in &out.spills {
            laid.insert(*k, a.rows, a.cols);
        }
        let mut hits = Vec::new();
        for (k, a) in &out.spills {
            let range = RangeRef::new(k.1, spill_end(k.1, a));
            if range.start == range.end {
                continue;
            }
            // Two arrays of the round that meet. When both read differently from what is stored,
            // each is in `changed` below, and every reader of the cells they share is checked
            // against both, so it sees the same of the two laid out in both orders and reads the
            // same (of two, the one anchored first). When one of them reads as stored, it is not
            // in `changed`, yet laying it out still changes what the shared cells read if it is
            // anchored first and the other is already laid out: the checks below miss that round
            // (see `a_read_under_an_unchanged_array_and_a_new_one_meeting_it_ends_as_in_row_major_order`).
            // This return and the next both send it back (its stored spill is under the other
            // array), so each is a cheap early exit while the other stands, and one of the two
            // must stay.
            laid.meeting(k.0, range, &mut hits);
            if hits.iter().any(|h| *h != k.1) {
                return Err(Redo::Overlap);
            }
            // An array over another anchor's stored spill. That anchor's array laid out as stored
            // is the case above, which this return catches too. Otherwise the anchor lays out no
            // array in the round, or one that is in `changed`, as this array is: what the shared
            // cells read changes only when an array in `changed` is laid out, and the checks
            // below cover their readers, so this return only sends back early a round they would
            // decide.
            if let Some(sh) = wb.sheet(k.0) {
                let own = sh.spill_ranges.get(&k.1);
                let mut other = false;
                pass_host::stored_spill_in(sh, range, &mut |c, _| {
                    other = !own.is_some_and(|o| o.contains(c));
                    !other
                });
                if other {
                    return Err(Redo::Overlap);
                }
            }
        }
        // The arrays that read differently from what is stored, each with the area its anchor's
        // stored spill covered and the one it covers now. A cell in neither reads the same before
        // and after the array is laid out.
        let mut changed: Vec<(Key, [Option<RangeRef>; 2])> = Vec::new();
        for &k in dirty {
            let arr = out.spills.get(&k);
            if array_as_stored(wb, k, arr) {
                continue;
            }
            let stored = wb.sheet(k.0).and_then(|s| s.spill_ranges.get(&k.1)).copied();
            let now = arr.map(|a| RangeRef::new(k.1, spill_end(k.1, a)));
            let areas = match (stored, now) {
                // One area inside the other: the readers of the larger are all of them.
                (Some(s), Some(n)) if s.contains_range(&n) => [Some(s), None],
                (Some(s), Some(n)) if n.contains_range(&s) => [Some(n), None],
                (s, n) => [s, n],
            };
            // An area of the anchor alone: reading it calculates the anchor first, in both orders.
            if areas.iter().flatten().any(|r| r.end != k.1) {
                changed.push((k, areas));
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        if out.watch.unknown {
            return Err(Redo::Budget);
        }
        // When each formula ran, by formula, built at the first reader checked (of two entries
        // for one formula the later one counts, as when the host kept a map).
        let mut times: Option<HashMap<Key, (u64, u64)>> = None;
        // The pairs of `Watch::unforced`, as a set (see `Watch::paired`).
        let unforced = &out.watch.paired;
        #[cfg(test)]
        assert_eq!(*unforced, out.watch.unforced.iter().copied().collect::<HashSet<(Key, Key)>>(), "the pairs and their set");
        // Each dirty formula's turn in row-major order, built at the first reader that needs it.
        let mut turn: Option<HashMap<Key, usize>> = None;
        let mut roots: Option<HashMap<Key, usize>> = None;
        let mut check = |reader: Key, anchor: Key, budget: &mut usize| -> Result<(), Redo> {
            if reader == anchor {
                return Err(Redo::OwnArea);
            }
            let times = times.get_or_insert_with(|| out.watch.times.iter().map(|&(k, started, done)| (k, (started, done))).collect());
            // A formula not calculated in the round read nothing in it.
            let Some(&(r0, r1)) = times.get(&reader) else { return Ok(()) };
            let Some(&(a0, a1)) = times.get(&anchor) else { return Err(Redo::Order) };
            let planned_after = if a1 < r0 {
                true
            } else if a0 > r1 {
                false
            } else {
                return Err(Redo::Order);
            };
            let turn = turn.get_or_insert_with(|| dirty.iter().enumerate().map(|(i, k)| (*k, i)).collect());
            let (Some(&rt), Some(&at)) = (turn.get(&reader), turn.get(&anchor)) else { return Err(Redo::Order) };
            // Planned after the array, the reader read its cells laid out. A reader before the
            // anchor in row-major order that read them only through blocks holding the anchor
            // (`Watch::unforced` lists the readers before an anchor that read them any other way)
            // reads them laid out in row-major order too: such a read calculates every formula in
            // the block, the anchor among them, before it takes a value, in both orders
            // (`PassHost::read_range`). A cell only the stored spill covered reads as stored in
            // both: the workbook doesn't change during the round. A reader after the anchor is
            // decided below, as it may be calculated before the anchor inside another formula.
            if planned_after && rt < at && !unforced.contains(&(reader, anchor)) {
                return Ok(());
            }
            if roots.is_none() {
                roots = Some(self.forcing_roots(dirty, &out.watch.reads, budget).ok_or(Redo::Budget)?);
            }
            let Some(roots) = roots.as_ref() else { return Err(Redo::Budget) };
            let first = |k: &Key, t: usize| roots.get(k).copied().unwrap_or(t);
            let row_major_after = if at < first(&reader, rt) {
                true
            } else if rt < first(&anchor, at) {
                false
            } else {
                return Err(Redo::Order);
            };
            if planned_after == row_major_after { Ok(()) } else { Err(Redo::Order) }
        };
        let mut deps = Vec::new();
        for &(a, areas) in &changed {
            deps.clear();
            // The cells of each area besides the anchor: the rest of its row, and the rows below.
            for area in areas.into_iter().flatten() {
                if area.end.col > a.1.col {
                    let right = RangeRef::new(CellRef::new(a.1.row, a.1.col.saturating_add(1)), CellRef::new(a.1.row, area.end.col));
                    *budget = budget.checked_sub(1).ok_or(Redo::Budget)?;
                    if !self.graph.dependents_of_range_within(a.0, right, &mut deps, budget) {
                        return Err(Redo::Budget);
                    }
                }
                if area.end.row > a.1.row {
                    let below = RangeRef::new(CellRef::new(a.1.row.saturating_add(1), a.1.col), area.end);
                    *budget = budget.checked_sub(1).ok_or(Redo::Budget)?;
                    if !self.graph.dependents_of_range_within(a.0, below, &mut deps, budget) {
                        return Err(Redo::Budget);
                    }
                }
            }
            deps.sort_unstable();
            deps.dedup();
            for &reader in &deps {
                check(reader, a, budget)?;
            }
        }
        if !out.watch.reads.is_empty() {
            // Each array by the rectangle around its areas; a read meeting that rectangle is
            // checked when it meets one of the areas.
            let mut boxes = SpillIndex::default();
            let mut areas_of: HashMap<Key, [Option<RangeRef>; 2]> = HashMap::default();
            for &(a, areas) in &changed {
                let around = areas.into_iter().flatten().reduce(|x, y| x.union(&y)).unwrap_or(RangeRef::new(a.1, a.1));
                boxes.insert_rect(a, around, false);
                areas_of.insert(a, areas);
            }
            for &(reader, sheet, range) in &out.watch.reads {
                // In order, as `forcing_roots` takes it: the look-up's block walk takes the height
                // as end minus start, and its area test misses a backward range.
                let range = RangeRef::new(range.start, range.end);
                // The look-up, the arrays and blocks it inspects, and the arrays it meets.
                let left = budget.checked_sub(1).ok_or(Redo::Budget)?;
                let inspected = boxes.meeting_within(sheet, range, &mut hits, left).ok_or(Redo::Budget)?;
                *budget = budget.checked_sub(inspected.saturating_add(hits.len()).saturating_add(1)).ok_or(Redo::Budget)?;
                for &anchor in &hits {
                    let meets = areas_of.get(&(sheet, anchor)).is_some_and(|areas| areas.iter().flatten().any(|r| r.intersects(&range)));
                    // Reading the anchor alone calculates it first, in both orders.
                    if meets && (range.start != anchor || range.end != anchor) {
                        check(reader, (sheet, anchor), budget)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// For the formulas of `dirty` (in row-major order) that a formula before them in that order
    /// may read, directly or through others: the position of the first such formula. A round in
    /// row-major order calculates a formula at its turn, or earlier inside the calculation of a
    /// formula before it that reads it; a formula reads within its references (the graph's), and
    /// a dynamic formula of the round what it read (`reads`, the same reads in both orders while
    /// it reads the same values). So a formula is never calculated before the position given here
    /// (its own when not listed). Each formula is reached once, and its references and noted
    /// reads are looked up once each, through the dirty formulas not reached yet in each column
    /// they cover. Every look-up, column walked and formula reached costs a unit of `budget`;
    /// `None` when it runs out (a wide read over many dirty columns, noted many times).
    fn forcing_roots(&self, dirty: &[Key], reads: &[(Key, usize, RangeRef)], budget: &mut usize) -> Option<HashMap<Key, usize>> {
        // The formulas not reached yet, by sheet and column.
        let mut left: BTreeMap<(usize, u32), BTreeSet<u32>> = BTreeMap::new();
        for k in dirty {
            left.entry((k.0, k.1.col)).or_default().insert(k.1.row);
        }
        let mut read_by: HashMap<Key, Vec<(usize, RangeRef)>> = HashMap::default();
        for &(k, sheet, range) in reads {
            read_by.entry(k).or_default().push((sheet, range));
        }
        let take =
            |left: &mut BTreeMap<(usize, u32), BTreeSet<u32>>, sheet: usize, range: RangeRef, out: &mut Vec<Key>, budget: &mut usize| -> Option<()> {
                // In order: a read noted from a range the workbook holds (an anchor's spill range)
                // is in order when a file is read, but one built in memory can hold its corners
                // either way round, and the look-ups below panic on a start past the end.
                let range = RangeRef::new(range.start, range.end);
                let cols: Vec<(usize, u32)> =
                    left.range((sheet, range.start.col)..=(sheet, range.end.col)).map(|(c, _)| *c).take(budget.saturating_add(1)).collect();
                *budget = budget.checked_sub(cols.len().saturating_add(1))?;
                for col in cols {
                    if let Some(rows) = left.get_mut(&col) {
                        let found: Vec<u32> = rows.range(range.start.row..=range.end.row).copied().take(budget.saturating_add(1)).collect();
                        *budget = budget.checked_sub(found.len())?;
                        for r in found {
                            rows.remove(&r);
                            out.push((sheet, CellRef::new(r, col.1)));
                        }
                        if rows.is_empty() {
                            left.remove(&col);
                        }
                    }
                }
                Some(())
            };
        let mut roots: HashMap<Key, usize> = HashMap::default();
        let mut stack: Vec<Key> = Vec::new();
        let mut found = Vec::new();
        for (i, &first) in dirty.iter().enumerate() {
            found.clear();
            take(&mut left, first.0, RangeRef::new(first.1, first.1), &mut found, budget)?;
            if found.is_empty() {
                continue;
            }
            stack.push(first);
            while let Some(x) = stack.pop() {
                found.clear();
                for a in self.graph.nodes.get(&x).map(|nd| nd.areas.as_slice()).unwrap_or(&[]) {
                    take(&mut left, a.sheet, a.range, &mut found, budget)?;
                }
                for &(sheet, range) in read_by.get(&x).map(Vec::as_slice).unwrap_or(&[]) {
                    take(&mut left, sheet, range, &mut found, budget)?;
                }
                for &k in &found {
                    roots.insert(k, i);
                }
                stack.extend(found.iter().copied());
            }
        }
        Some(roots)
    }

    fn write_back(
        &mut self,
        wb: &mut Workbook,
        dirty: &[Key],
        results: HashMap<Key, Value>,
        spills: &HashMap<Key, std::sync::Arc<Array>>,
    ) -> Vec<Key> {
        let mut spill_changes = Vec::new();
        let mut freed = Vec::new();
        for (key, value) in results {
            let Some(sheet) = wb.sheet_mut(key.0) else { continue };
            if let Some(cell) = sheet.cells.get_mut(key.1) {
                if value == Value::Error(CellError::Spill) {
                    self.spill_errors.insert(key);
                } else {
                    self.spill_errors.remove(&key);
                }
                if cell.value != value {
                    cell.value = value;
                }
            }
        }
        for key in dirty {
            let new = spills.get(key);
            let Some(sheet) = wb.sheet_mut(key.0) else { continue };
            let old = sheet.spill_ranges.get(&key.1).copied();
            if old.is_none() && new.is_none() {
                continue;
            }
            // An unchanged spill does not alter any values its dependents read.
            if let (Some(range), Some(array)) = (old, new)
                && spills_as_before(sheet, key.1, range, array)
            {
                continue;
            }
            if let Some(range) = old {
                for cell in range.iter() {
                    sheet.spill.remove(&cell);
                }
                sheet.spill_ranges.remove(&key.1);
            }
            let mut changed_range = old;
            if let Some(array) = new {
                let end = CellRef::new(key.1.row.saturating_add(array.rows as u32 - 1), key.1.col.saturating_add(array.cols as u32 - 1));
                let range = RangeRef::new(key.1, end);
                // Two arrays that want the same cells (see [`Standing`]): a spill already laid out
                // that this anchor outranks on every cell they share is taken over, and recalculated.
                let standing = &self.standing;
                // A spill can only be in the way where it has cells besides its anchor, and an
                // anchor itself blocks the array. When no spilled cell lies in the range, the owners
                // are not scanned: a full recalculation of many disjoint spills stays linear.
                let outranked: Vec<(CellRef, RangeRef)> = if range.iter().any(|cell| cell != key.1 && sheet.spill.contains_key(&cell)) {
                    #[cfg(test)]
                    OWNER_SCANS.with(|n| n.set(n.get() + 1));
                    sheet
                        .spill_ranges
                        .iter()
                        .filter(|(o, r)| {
                            **o != key.1
                                && r.intersection(&range).is_some_and(|shared| {
                                    shared.iter().all(|cell| standing.outranks_at((*key, old), ((key.0, **o), Some(**r)), cell))
                                })
                        })
                        .map(|(o, r)| (*o, *r))
                        .collect()
                } else {
                    Vec::new()
                };
                let blocked = spill_is_blocked(sheet, (*key, old), range, end, standing, array.data.len());
                if !blocked {
                    for (o, r) in outranked {
                        for c in r.iter() {
                            sheet.spill.remove(&c);
                        }
                        sheet.spill_ranges.remove(&o);
                        if let Some(cell) = sheet.cells.get_mut(o) {
                            cell.value = Value::Error(CellError::Spill);
                            self.spill_errors.insert((key.0, o));
                        }
                        spill_changes.push((key.0, o));
                        self.graph.dependents_of_range(key.0, r, &mut spill_changes);
                        freed.push((key.0, r));
                    }
                }
                if blocked {
                    if let Some(cell) = sheet.cells.get_mut(key.1) {
                        cell.value = Value::Error(CellError::Spill);
                        self.spill_errors.insert(*key);
                    }
                    let mut blocked_dependents = Vec::new();
                    self.graph.dependents_of_range(key.0, range, &mut blocked_dependents);
                    spill_changes.extend(blocked_dependents.into_iter().filter(|dependent| dependent != key));
                } else {
                    fill_spill(sheet, key.1, range, array);
                    changed_range = Some(changed_range.map_or(range, |previous| previous.union(&range)));
                }
            }
            if let Some(range) = changed_range {
                let mut dependents = Vec::new();
                self.graph.dependents_of_range(key.0, range, &mut dependents);
                let freed_old_range = match (old, sheet.spill_ranges.get(&key.1)) {
                    (Some(previous), Some(current)) => !(current.contains(previous.start) && current.contains(previous.end)),
                    (_, None) => true,
                    (None, Some(_)) => false,
                };
                spill_changes.extend(dependents.into_iter().filter(|dependent| dependent != key || freed_old_range));
            }
            if let Some(previous) = old
                && !sheet.spill_ranges.get(&key.1).is_some_and(|current| current.contains(previous.start) && current.contains(previous.end))
            {
                freed.push((key.0, previous));
            }
        }
        for (sheet_index, range) in freed {
            spill_changes.extend(self.unblock_candidates(wb, sheet_index, range.end));
        }
        // A formula newly found reading its own array is evaluated once more, now dynamic. Only the
        // formulas that laid out an array can be newly marked; the marked ones are checked again.
        for key in spills.keys() {
            if self.mark_spill_reader(wb, *key) {
                spill_changes.push(*key);
            }
        }
        if !self.spill_readers.is_empty() {
            let marked: Vec<Key> = self.spill_readers.iter().copied().collect();
            for key in marked {
                self.mark_spill_reader(wb, key);
            }
        }
        spill_changes
    }

    /// Keeps the formula at `k` in the graph's dynamic set while its array is laid out over cells
    /// it reads statically and it mentions a name (a defined name, a LET or LAMBDA name, or a call
    /// of a LAMBDA name), and takes it out again when that ends. Such a formula is then evaluated on
    /// every pass, and once more after its array is laid out, as a formula with dynamic references
    /// is. A formula reading cells of its own array reads its previous result there in an
    /// incremental pass and empty cells in a full one (#4470). Evaluated on every pass, the two
    /// agree where the array's cells don't read one another: the second evaluation reads the cells
    /// the first laid out, in both. Kept to formulas mentioning a name, whose values it keeps as
    /// they were while a name made a formula dynamic; a formula reading its own array through
    /// plain references is left to #4470. Returns whether `k` was newly put in the set.
    ///
    /// Cost: a lookup in the sheet's spill areas for each call; for an anchor, a scan of its own
    /// areas, and a walk of its formula only when one of them overlaps the array and `k` is not
    /// marked yet.
    fn mark_spill_reader(&mut self, wb: &Workbook, k: Key) -> bool {
        let spill = wb.sheet(k.0).and_then(|s| s.spill_ranges.get(&k.1));
        // Most formulas hold no array, and most workbooks no marked formula.
        if spill.is_none() && self.spill_readers.is_empty() {
            return false;
        }
        let overlaps = |node: &Node, area: &RangeRef| !node.dynamic && node.areas.iter().any(|a| a.sheet == k.0 && a.range.intersects(area));
        let reads_own_array = spill.is_some_and(|area| self.graph.nodes.get(&k).is_some_and(|node| overlaps(node, area)));
        if !reads_own_array {
            if self.spill_readers.remove(&k) && self.graph.nodes.get(&k).is_some_and(|n| !n.dynamic) {
                self.graph.dynamic.remove(&k);
            }
            return false;
        }
        if self.spill_readers.contains(&k) && self.graph.dynamic.contains(&k) {
            return false;
        }
        let mentions_name = wb
            .sheet(k.0)
            .and_then(|s| s.cell(k.1))
            .and_then(|c| c.formula.as_deref())
            .and_then(|f| {
                f.with_expr(|e| {
                    let mut found = false;
                    e.walk(&mut |x| found |= matches!(x, Expr::Name(_)) || matches!(x, Expr::Call(n, _) if !crate::eval::is_known_function(n)));
                    found
                })
            })
            .unwrap_or(false);
        if !mentions_name {
            if self.spill_readers.remove(&k) {
                self.graph.dynamic.remove(&k);
            }
            return false;
        }
        self.spill_readers.insert(k);
        self.graph.dynamic.insert(k)
    }
}

// Owner scans done by `write_back`, to check that disjoint spills never walk every owner.
#[cfg(test)]
thread_local! {
    pub(crate) static OWNER_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the array at `anchor` (with the area the sheet showed for it) can't be laid out over
/// `range`. A spill already laid out that `anchor` outranks does not block it: it is taken over
/// when written back.
fn spill_is_blocked(
    sheet: &gridcraft_model::Sheet,
    (anchor, now): (Key, Option<RangeRef>),
    range: RangeRef,
    end: CellRef,
    standing: &Standing,
    array_len: usize,
) -> bool {
    let outranked = |cell: CellRef| {
        sheet
            .spill_ranges
            .iter()
            .any(|(o, r)| *o != anchor.1 && r.contains(cell) && standing.outranks_at((anchor, now), ((anchor.0, *o), Some(*r)), cell))
    };
    end.row >= gridcraft_core::MAX_ROWS
        || end.col >= gridcraft_core::MAX_COLS
        || range.iter().any(|cell| cell != anchor.1 && (sheet.cells.has(cell) || (sheet.spill.contains_key(&cell) && !outranked(cell))))
        || sheet.merges.iter().any(|merge| merge.intersects(&range))
        || (array_len > 1 && sheet.tables.iter().any(|table| table.range.contains(anchor.1)))
}

/// The bottom-right cell of `array` laid out from `anchor`.
fn spill_end(anchor: CellRef, array: &Array) -> CellRef {
    CellRef::new(anchor.row.saturating_add((array.rows as u32).saturating_sub(1)), anchor.col.saturating_add((array.cols as u32).saturating_sub(1)))
}

fn fill_spill(sheet: &mut gridcraft_model::Sheet, anchor: CellRef, range: RangeRef, array: &Array) {
    for (index, cell) in range.iter().enumerate() {
        if cell != anchor {
            sheet.spill.insert(cell, array.data.get(index).cloned().unwrap_or_default());
        }
    }
    sheet.spill_ranges.insert(anchor, range);
}

/// Current date-time as a serial (1900 system), from the system clock (browser clock on wasm).
/// UTC; the local offset isn't available without platform calls. Falls back to a fixed date only
/// when no clock is available.
pub fn now_serial() -> f64 {
    gridcraft_core::date::unix_now_ms().map_or(46302.5, gridcraft_core::date::serial_from_unix_ms)
}

/// Evaluates a formula in the context of a cell without storing it (conditional formats, data
/// validation, Evaluate Formula, Name Manager previews, the CLI `eval`).
pub fn evaluate(wb: &Workbook, sheet: usize, at: CellRef, formula: &str) -> Value {
    let body = formula.strip_prefix('=').unwrap_or(formula);
    let Ok(expr) = gridcraft_formula::parse(body) else { return Value::Error(CellError::Name) };
    evaluate_expr(wb, sheet, at, &expr)
}

pub fn evaluate_expr(wb: &Workbook, sheet: usize, at: CellRef, expr: &Expr) -> Value {
    evaluate_expr_at(wb, sheet, at, expr, true)
}

/// Like [`evaluate_expr`] for a sub-expression of a larger formula (Evaluate Formula's steps): Excel's
/// snap to zero applies at a formula's root only, so an inner `A1-B1` keeps its IEEE residue.
pub fn evaluate_inner_expr(wb: &Workbook, sheet: usize, at: CellRef, expr: &Expr) -> Value {
    evaluate_expr_at(wb, sheet, at, expr, false)
}

fn evaluate_expr_at(wb: &Workbook, sheet: usize, at: CellRef, expr: &Expr, root: bool) -> Value {
    let exprs = HashMap::default();
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let mut host = PassHost::new(wb, &exprs, None, &mut rng, now_serial());
    host.one_shot = true;
    let mut ev = Evaluator::new(&mut host, sheet, at);
    if root { ev.value_root(expr) } else { ev.value(expr) }
}

/// What [`evaluate_bounded`] found: the formula's reference (not read), its value, or that it ran
/// out of work.
#[derive(Clone, Debug)]
pub enum Bounded {
    /// The formula is a reference (`$B$1:$B$9`, a name for one, `OFFSET(…)`): its areas, unread.
    Areas(Vec<crate::eval::Area>),
    Value(Value),
    /// The formula needed more than the work it was given.
    Exhausted,
}

/// Evaluates a formula in the context of a cell with at most `work` units of work (one per
/// expression evaluated, per cell read, …), keeping a reference result as its areas so the caller
/// can read as much of them as it needs (a validation list's search source).
pub fn evaluate_bounded(wb: &Workbook, sheet: usize, at: CellRef, formula: &str, work: u64) -> Bounded {
    let body = formula.strip_prefix('=').unwrap_or(formula);
    let Ok(expr) = gridcraft_formula::parse(body) else { return Bounded::Value(Value::Error(CellError::Name)) };
    let exprs = HashMap::default();
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let mut host = PassHost::new(wb, &exprs, None, &mut rng, now_serial());
    host.one_shot = true;
    let mut ev = Evaluator::new(&mut host, sheet, at).with_work(work);
    let r = ev.eval(&expr);
    if ev.is_exhausted() {
        return Bounded::Exhausted;
    }
    match r {
        crate::eval::Ev::R(areas) => Bounded::Areas(areas),
        crate::eval::Ev::V(v) => Bounded::Value(v),
        crate::eval::Ev::L(_) => Bounded::Value(Value::Error(CellError::Calc)),
    }
}

fn prof_now() -> f64 {
    gridcraft_core::date::unix_now_ms().unwrap_or(0.0)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use gridcraft_core::{CellRef, RangeRef, Value};
    use gridcraft_model::{Cell, Formula, Workbook};

    use super::{Calc, HashMap, Host, Intervals, Key, PassHost, index_spills};

    /// xorshift64 for repeatable pseudo-random cases.
    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn found(iv: &Intervals<u32>, a: u32, b: u32) -> Vec<u32> {
        let mut v = Vec::new();
        iv.query(a, b, &mut |t| v.push(*t));
        v.sort_unstable();
        v
    }

    /// A formula `J1` reading `area` and a dirty formula `B2` inside it, on the first sheet: the
    /// two in row-major order, and the calculation state that holds them.
    fn reader_over(area: RangeRef) -> (Workbook, Calc, Vec<Key>) {
        use super::Node;
        use crate::eval::Area;
        let mut wb = Workbook::new();
        let mut calc = Calc::new();
        let (reader, inside) = ((0, CellRef::new(0, 9)), (0, CellRef::new(1, 1)));
        for k in [reader, inside] {
            if let Some(sh) = wb.sheet_mut(0) {
                sh.cells.set(k.1, Cell::formula(Formula::new("=1")));
            }
        }
        calc.graph.insert(reader, Node::new(vec![Area { sheet: 0, range: area }], false, None));
        calc.graph.insert(inside, Node::new(Vec::new(), false, None));
        (wb, calc, vec![reader, inside])
    }

    /// The levels of a formula `J1` reading `area`, of dirty formulas at `formulas` that read
    /// nothing, and of constants at `constants`, on the first sheet.
    fn levels_over(area: RangeRef, formulas: &[CellRef], constants: &[CellRef]) -> Result<Vec<Vec<Key>>, String> {
        use super::Node;
        use crate::eval::Area;
        let mut wb = Workbook::new();
        let mut calc = Calc::new();
        let reader = (0, CellRef::new(0, 9));
        let mut dirty = vec![reader];
        calc.graph.insert(reader, Node::new(vec![Area { sheet: 0, range: area }], false, None));
        for &at in formulas {
            dirty.push((0, at));
            calc.graph.insert((0, at), Node::new(Vec::new(), false, None));
        }
        let sh = wb.sheet_mut(0).ok_or("no sheet")?;
        for &(_, at) in &dirty {
            sh.cells.set(at, Cell::formula(Formula::new("=1")));
        }
        for &at in constants {
            sh.cells.set(at, Cell::value(Value::Number(1.0)));
        }
        dirty.sort_unstable();
        let plan = calc.graph.levels(&wb, &dirty).map_err(|e| format!("{e:?}"))?;
        Ok(plan.levels().map(<[Key]>::to_vec).collect())
    }

    /// `area` the wrong way round: both corners swapped, the rows only, and the columns only.
    fn backward(area: RangeRef) -> [RangeRef; 3] {
        let (top, bottom) = (area.start, area.end);
        [
            RangeRef { start: bottom, end: top },
            RangeRef { start: CellRef::new(bottom.row, top.col), end: CellRef::new(top.row, bottom.col) },
            RangeRef { start: CellRef::new(top.row, bottom.col), end: CellRef::new(bottom.row, top.col) },
        ]
    }

    /// An area with its corners the wrong way round (start after end), as a range built in memory
    /// can be, is planned as the same area in order, whichever of its rows and columns are
    /// backward: the column walk took the width as end minus start and overflowed, and the rows
    /// taken as they came gave an empty span, so the reader missed the formula inside. A constant
    /// at `B3`, under that formula, blocks the spill wait that otherwise held the reader back
    /// anyway. A reader of more formulas than get an exact list (counted again as levels complete)
    /// waits for them too.
    #[test]
    fn an_area_the_wrong_way_round_is_planned_as_the_area_in_order() {
        let (reader, inside) = ((0, CellRef::new(0, 9)), (0, CellRef::new(1, 1)));
        let ordered = RangeRef::new(CellRef::new(0, 0), CellRef::new(5, 5));
        for constants in [&[][..], &[CellRef::new(2, 1)]] {
            let levels = |area| levels_over(area, &[inside.1], constants);
            assert_eq!(levels(ordered), Ok(vec![vec![inside], vec![reader]]), "{constants:?}");
            for area in backward(ordered) {
                assert_eq!(levels(area), levels(ordered), "{area:?}, constants {constants:?}");
            }
        }
        let column = RangeRef::new(CellRef::new(0, 0), CellRef::new(99, 0));
        let many: Vec<CellRef> = (1..=70).map(|r| CellRef::new(r, 0)).collect();
        let first: Vec<Key> = many.iter().map(|&c| (0, c)).collect();
        assert_eq!(levels_over(column, &many, &[]), Ok(vec![first, vec![reader]]));
        for area in backward(column) {
            assert_eq!(levels_over(area, &many, &[]), levels_over(column, &many, &[]), "{area:?}");
        }
    }

    /// A reader of an area the wrong way round waits for the dirty formula above the area, which
    /// spills into it, as it would for the area in order: the wait looks at the cell at the top
    /// of the area (`B6`, empty here), not at its start as it came (`B10`, which holds a value).
    /// With the spans of the area's columns kept, and with the area over more dirty columns than
    /// are kept (visited again).
    #[test]
    fn a_reader_of_an_area_the_wrong_way_round_waits_for_the_spill_above_it() {
        let (reader, above) = ((0, CellRef::new(0, 9)), (0, CellRef::new(2, 1)));
        let bottom = CellRef::new(9, 1);
        for width in [5u32, 75] {
            let ordered = RangeRef::new(CellRef::new(5, 1), CellRef::new(9, width));
            // Below the area, in its columns: they read nothing and have nothing over them.
            let mut formulas: Vec<CellRef> = (2..=width).filter(|&c| c != 9).map(|c| CellRef::new(20, c)).collect();
            formulas.push(above.1);
            let mut first: Vec<Key> = formulas.iter().map(|&c| (0, c)).collect();
            first.sort_unstable();
            assert_eq!(levels_over(ordered, &formulas, &[bottom]), Ok(vec![first, vec![reader]]), "{width} columns");
            for area in backward(ordered) {
                assert_eq!(levels_over(area, &formulas, &[bottom]), levels_over(ordered, &formulas, &[bottom]), "{area:?}");
            }
        }
    }

    /// The order check looks a read or a reference up as the same range in order, whichever way
    /// round its corners came: a backward range made the sorted maps it searches panic ("range
    /// start is greater than range end").
    #[test]
    fn a_read_the_wrong_way_round_is_looked_up_as_the_range_in_order() {
        let ordered = RangeRef::new(CellRef::new(0, 0), CellRef::new(5, 5));
        let backward = RangeRef { start: ordered.end, end: ordered.start };
        let roots = |area: RangeRef, read: RangeRef| {
            let (_, calc, dirty) = reader_over(area);
            let reads = [(dirty[0], 0, read)];
            calc.forcing_roots(&dirty, &reads, &mut 1_000)
        };
        let expected: HashMap<Key, usize> = [((0, CellRef::new(1, 1)), 0)].into_iter().collect();
        assert_eq!(roots(ordered, ordered), Some(expected.clone()));
        // Through the graph's areas, and through the noted reads.
        assert_eq!(roots(backward, ordered), Some(expected.clone()));
        assert_eq!(roots(RangeRef::cell(CellRef::new(0, 9)), backward), Some(expected));
    }

    /// The order check looks a noted read up among the round's arrays as the same range in
    /// order, whichever way round its corners came, as `forcing_roots` does: `J1`, planned before
    /// the new array at `D10` and reading its cells, sends the round back. The block walk took a
    /// backward read's height as end minus start and overflowed, and in a build without overflow
    /// checks the read met no array and the round was kept.
    #[test]
    fn a_noted_read_the_wrong_way_round_meets_the_array_it_covers() {
        use super::{Node, Redo, RoundOut, pass_host::Watch};
        let (reader, anchor) = ((0, CellRef::new(0, 9)), (0, CellRef::new(9, 3)));
        let mut calc = Calc::new();
        for k in [reader, anchor] {
            calc.graph.insert(k, Node::new(Vec::new(), false, None));
        }
        let wb = Workbook::new();
        let dirty = [reader, anchor];
        let check = |read: RangeRef| {
            let column = gridcraft_core::Array::new(3, 1, vec![Value::Number(1.0); 3]).ok_or("no array")?;
            let watch = Watch { times: vec![(reader, 0, 1), (anchor, 2, 3)], reads: vec![(reader, 0, read)], ..Default::default() };
            let out = RoundOut {
                results: HashMap::default(),
                spills: [(anchor, std::sync::Arc::new(column))].into_iter().collect(),
                cycles: Vec::new(),
                watch,
            };
            Ok::<_, String>(calc.agrees_with_row_major(&wb, &dirty, &out, &mut 1_000))
        };
        let ordered = RangeRef::new(CellRef::new(0, 3), CellRef::new(299, 3));
        assert_eq!(check(ordered), Ok(Err(Redo::Order)));
        assert_eq!(check(RangeRef { start: ordered.end, end: ordered.start }), check(ordered));
    }

    /// One changed cell on a sheet with many small spills does not index them just because the
    /// batch (mostly on another sheet) is large; the sheet's own share of the batch decides.
    #[test]
    fn the_spill_index_is_chosen_from_the_sheets_own_changed_cells() {
        let small: Vec<RangeRef> = (0..1_000).map(|i| RangeRef::new(CellRef::new(i * 3, 0), CellRef::new(i * 3 + 2, 0))).collect();
        // Same areas, same batch of 5000: indexed when 5000 of them are on the sheet, walked when 1 is.
        assert!(index_spills(5_000, 5_000, small.iter()));
        assert!(!index_spills(5_000, 1, small.iter()));
        // Not a paste, or nothing to index: never.
        assert!(!index_spills(16, 16, small.iter()));
        assert!(!index_spills(5_000, 5_000, [].iter()));
    }

    #[test]
    fn trim_references_skip_the_dense_grid_for_sparse_stored_values() {
        use crate::eval::{Area, Ev, Evaluator};
        use gridcraft_core::CellError;
        use gridcraft_model::StyleId;

        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        let at = |s: &str| CellRef::parse(s).unwrap();
        sh.set_cell(at("C3"), Cell::value(Value::Number(0.0)));
        let mut cached = Cell::formula(Formula::new("\"\""));
        cached.value = Value::text("");
        sh.set_cell(at("N39999"), cached);
        sh.set_cell(at("Q40001"), Cell::styled(Value::Empty, StyleId(1)));
        // These cells keep the sheet's used extent wide and tall without being in the trim range.
        sh.set_cell(at("Q1"), Cell::value(Value::Number(1.0)));
        sh.set_cell(at("A40001"), Cell::value(Value::Number(1.0)));

        let exprs = HashMap::default();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut ev = Evaluator::new(&mut host, 0, at("S1"));
        for (src, expected) in [("B2.:.Q40001", "C3:N39999"), ("TRIMRANGE(B2:Q40001,1,2)", "B3:N40001")] {
            let expr = gridcraft_formula::parse(src).unwrap();
            let result = ev.eval(&expr);
            let area = Area { sheet: 0, range: RangeRef::parse(expected).unwrap() };
            assert!(matches!(&result, Ev::R(areas) if areas.as_slice() == [area]), "{src}: {result:?}");
        }
        let blank = gridcraft_formula::parse("TRIMRANGE(O2:Q40001)").unwrap();
        assert!(matches!(ev.eval(&blank), Ev::V(Value::Error(CellError::Calc))));
        assert_eq!(host.materialized_range_cells, 0, "bounds reads must not allocate a dense grid");
    }

    #[test]
    fn trim_range_includes_a_spill_from_outside_the_block() {
        use crate::eval::Evaluator;

        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        let at = |s: &str| CellRef::parse(s).unwrap();
        let anchor = (0, at("C1"));
        let target = at("I1");
        let source = Formula::new("SEQUENCE(2,5)");
        let consumer = Formula::new("COLUMNS(TRIMRANGE(C2:G4))");
        let exprs = [(anchor, source.expr_arc().unwrap()), ((0, target), consumer.expr_arc().unwrap())].into_iter().collect();
        sh.set_cell(anchor.1, Cell::formula(source));
        sh.set_cell(target, Cell::formula(consumer));
        // Extend the read area before the new spill has been committed to the sheet.
        sh.set_cell(at("H5"), Cell::value(Value::Number(1.0)));

        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        host.calculate(anchor);
        host.calculate((0, target));
        assert_eq!(host.results.get(&(0, target)), Some(&Value::Number(5.0)), "new spill in the current pass");

        Calc::new().recalc_all(&mut wb);
        let exprs = HashMap::default();
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let consumer = gridcraft_formula::parse("COLUMNS(TRIMRANGE(C2:G4))").unwrap();
        let result = Evaluator::new(&mut host, 0, target).value(&consumer);
        assert_eq!(result, Value::Number(5.0), "stored spill from a completed recalculation");
    }

    /// A 1,000 x 1,000 Python result laid out from A1 in a pass, with the same values already
    /// spilled on the sheet from the last calculation, as a full recalculation finds them.
    fn big_python_spill() -> (Workbook, HashMap<Key, Value>) {
        let n = 1_000usize;
        let data: Vec<Value> = (0..n * n).map(|i| Value::Number(i as f64)).collect();
        let array = gridcraft_core::Array::new(n, n, data.clone()).unwrap();
        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        let anchor = CellRef::new(0, 0);
        let py = gridcraft_model::PyCode::new("big");
        sh.set_cell(anchor, Cell { value: Value::Number(0.0), py: Some(std::sync::Arc::new(py)), ..Cell::default() });
        let area = RangeRef::new(anchor, CellRef::new(n as u32 - 1, n as u32 - 1));
        sh.spill_ranges.insert(anchor, area);
        for (i, c) in area.iter().enumerate().skip(1) {
            sh.spill.insert(c, data[i].clone());
        }
        let mut python = HashMap::default();
        python.insert((0, anchor), Value::Array(std::sync::Arc::new(array)));
        (wb, python)
    }

    #[test]
    fn a_read_beside_a_large_spill_walks_none_of_it() {
        let (wb, python) = big_python_spill();
        let exprs = HashMap::default();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0).with_python(python);
        assert_eq!(host.cell_value(0, CellRef::new(0, 0)), Value::Number(0.0));
        // Beside the spill (column ALM, the 1,001st), over the rows it covers.
        let beside = RangeRef::parse("ALM1:ALM1000").unwrap();
        host.spill_visits = 0;
        assert!(host.range_values(0, beside).iter().all(Value::is_empty));
        assert!(host.visit_range(0, beside, &mut |_| true), "a disjoint read takes the fast path");
        assert_eq!(host.spill_visits, 0, "nothing of the spill is walked");
        // A read inside it still sees the spilled values, walking only the cells it reads.
        let inside = RangeRef::parse("B2:C3").unwrap();
        host.spill_visits = 0;
        assert_eq!(host.range_values(0, inside), [1_001.0, 1_002.0, 2_001.0, 2_002.0].map(Value::Number).to_vec());
        assert!(host.spill_visits <= 8, "{}", host.spill_visits);
        assert!(!host.visit_range(0, inside, &mut |_| true), "an overlapping read leaves the block to range_values");
    }

    /// A Python array laid out in this pass is seen by the indexed readers, whether the sheet
    /// has no spill from before or an older, smaller one.
    #[test]
    fn a_python_spill_found_in_the_pass_is_read_through_the_index() {
        for stale in [false, true] {
            let mut wb = Workbook::new();
            let sh = wb.sheet_mut(0).unwrap();
            let anchor = CellRef::new(0, 0);
            let py = gridcraft_model::PyCode::new("grid");
            sh.set_cell(anchor, Cell { value: Value::Number(0.0), py: Some(std::sync::Arc::new(py)), ..Cell::default() });
            if stale {
                // The last calculation spilled a 2 x 2 block of 100s.
                sh.spill_ranges.insert(anchor, RangeRef::new(anchor, CellRef::new(1, 1)));
                for c in RangeRef::new(anchor, CellRef::new(1, 1)).iter().skip(1) {
                    sh.spill.insert(c, Value::Number(100.0));
                }
            }
            let data: Vec<Value> = (1..=9).map(|i| Value::Number(f64::from(i))).collect();
            let array = gridcraft_core::Array::new(3, 3, data).unwrap();
            let mut python = HashMap::default();
            python.insert((0, anchor), Value::Array(std::sync::Arc::new(array)));
            let exprs = HashMap::default();
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0).with_python(python);
            assert_eq!(host.cell_value(0, anchor), Value::Number(1.0));
            let all = RangeRef::parse("A1:C3").unwrap();
            let sum: f64 = host.range_values(0, all).iter().map(|v| if let Value::Number(n) = v { *n } else { 0.0 }).sum();
            assert_eq!(sum, 45.0, "stale={stale}: a SUM over the new 3 x 3 spill reads all of it");
            assert_eq!(host.cell_value(0, CellRef::new(2, 2)), Value::Number(9.0), "stale={stale}");
            assert!(!host.visit_range(0, all, &mut |_| true), "stale={stale}: the new spill leaves the block to range_values");
        }
    }

    #[test]
    fn intervals_match_a_linear_scan() {
        let mut iv: Intervals<u32> = Intervals::default();
        let mut model: Vec<(u32, u32, u32)> = Vec::new();
        let mut s = 0x9E37_79B9_7F4A_7C15;
        for step in 0..20_000u32 {
            let roll = rng(&mut s) % 10;
            if roll < 6 || model.is_empty() {
                let r0 = (rng(&mut s) % 500) as u32;
                let r1 = r0 + (rng(&mut s) % 40) as u32;
                if !model.contains(&(r0, r1, step)) {
                    iv.insert(r0, r1, step);
                    model.push((r0, r1, step));
                }
            } else {
                let i = (rng(&mut s) % model.len() as u64) as usize;
                let (r0, r1, t) = model.swap_remove(i);
                iv.remove(r0, r1, t);
                if roll == 9 {
                    // Removed and put back before the next merge.
                    iv.insert(r0, r1, t);
                    model.push((r0, r1, t));
                }
            }
            if rng(&mut s).is_multiple_of(50) {
                iv.settle();
            }
            if step.is_multiple_of(97) {
                let a = (rng(&mut s) % 560) as u32;
                let b = a + (rng(&mut s) % 30) as u32;
                let mut want: Vec<u32> = model.iter().filter(|(r0, r1, _)| *r0 <= b && *r1 >= a).map(|(_, _, t)| *t).collect();
                want.sort_unstable();
                assert_eq!(found(&iv, a, b), want, "rows {a}..={b} at step {step}");
            }
        }
        iv.settle();
        for row in 0..560 {
            let mut want: Vec<u32> = model.iter().filter(|(r0, r1, _)| *r0 <= row && row <= *r1).map(|(_, _, t)| *t).collect();
            want.sort_unstable();
            assert_eq!(found(&iv, row, row), want, "row {row}");
        }
        for (r0, r1, t) in std::mem::take(&mut model) {
            iv.remove(r0, r1, t);
        }
        iv.settle();
        assert!(iv.is_empty());
    }

    #[test]
    fn interval_queries_cost_log_n_plus_matches() {
        // 40k one-row ranges (like =SUM(E1:J1) down a column) and 1k ranges over everything:
        // a point query visits O(log n) tree nodes per match, not every range in the column.
        let n = 40_000u32;
        let mut iv: Intervals<u32> = Intervals::default();
        for r in 0..n {
            iv.insert(r, r, r);
        }
        for t in 0..1_000 {
            iv.insert(0, n, n + t);
        }
        iv.settle();
        let mut worst = 0;
        for row in (0..n).step_by(7) {
            let mut k = 0;
            let visited = iv.query(row, row, &mut |_| k += 1);
            assert_eq!(k, 1_001);
            worst = worst.max(visited);
        }
        // 1,001 matches in a tree of depth 16: well under 4 nodes per match plus the path.
        assert!(worst < 4 * 1_001 + 64, "visited {worst} nodes");
        let mut k = 0;
        let visited = iv.query(n + 1, n + 5, &mut |_| k += 1);
        assert_eq!(k, 0);
        assert!(visited < 64, "visited {visited} nodes for no match");
    }

    #[test]
    fn untaken_queries_list_each_interval_once_in_all() {
        // 1,000 ranges over every row of 5,000: point queries at every row used to list all 1,000
        // each time (5 million matches); sharing `taken`, each range is listed once in all.
        let n = 5_000u32;
        let mut iv: Intervals<u32> = Intervals::default();
        for t in 0..1_000 {
            iv.insert(0, n, t);
        }
        for r in 0..n {
            iv.insert(r, r, 10_000 + r);
        }
        iv.settle();
        let mut taken = Vec::new();
        let mut listed = Vec::new();
        for row in 0..=n + 3 {
            iv.query_untaken(row, row, &mut taken, &mut |t| {
                listed.push(*t);
                true
            });
        }
        listed.sort_unstable();
        let want: Vec<u32> = (0..1_000).chain(10_000..10_000 + n).collect();
        assert_eq!(listed, want);
        // An entry the caller declines is offered again.
        let mut taken = Vec::new();
        let mut offered = 0;
        for _ in 0..3 {
            iv.query_untaken(7, 7, &mut taken, &mut |t| {
                if *t == 10_007 {
                    offered += 1;
                }
                *t != 10_007
            });
        }
        assert_eq!(offered, 3);
    }

    #[test]
    fn dirty_closure_matches_a_walk_of_every_cell() {
        // Random formulas over single cells, narrow ranges and wide (over 64 columns) ranges, some
        // removed or left unsettled: the closure equals the one found by listing every dependent
        // of every changed cell, area cells included, as before `taken` and areas existed.
        use super::{HashSet, Node};
        use crate::eval::Area;
        use std::collections::VecDeque;
        let mut s = 0x2545_F491_4F6C_DD1D;
        for case in 0..40 {
            let mut wb = Workbook::new();
            let mut calc = Calc::new();
            let pick = |s: &mut u64, n: u64| (rng(s) % n) as u32;
            let mut keys: Vec<Key> = Vec::new();
            for _ in 0..300 {
                let k = (0, CellRef::new(pick(&mut s, 120), pick(&mut s, 150)));
                let mut areas = Vec::new();
                for _ in 0..1 + pick(&mut s, 3) {
                    let start = CellRef::new(pick(&mut s, 120), pick(&mut s, 150));
                    let end = match pick(&mut s, 3) {
                        0 => start,
                        1 => CellRef::new(start.row + pick(&mut s, 40), start.col + pick(&mut s, 5)),
                        _ => CellRef::new(start.row + pick(&mut s, 20), start.col + 65 + pick(&mut s, 30)),
                    };
                    areas.push(Area { sheet: 0, range: RangeRef::new(start, end) });
                }
                if let Some(sh) = wb.sheet_mut(0) {
                    sh.cells.set(k.1, Cell::formula(Formula::new("=1")));
                }
                calc.graph.insert(k, Node::new(areas, false, None));
                keys.push(k);
                if rng(&mut s).is_multiple_of(7) {
                    calc.graph.settle();
                }
            }
            for _ in 0..30 {
                let k = keys[(rng(&mut s) % keys.len() as u64) as usize];
                calc.graph.remove(k);
                if let Some(sh) = wb.sheet_mut(0) {
                    sh.cells.remove(k.1);
                }
            }
            if case % 2 == 0 {
                calc.graph.settle();
            }
            let seeds: Vec<Key> = (0..1 + pick(&mut s, 25)).map(|_| (0, CellRef::new(pick(&mut s, 140), pick(&mut s, 220)))).collect();
            let areas: Vec<(usize, RangeRef)> = (0..pick(&mut s, 3))
                .map(|_| {
                    let start = CellRef::new(pick(&mut s, 120), pick(&mut s, 150));
                    (0, RangeRef::new(start, CellRef::new(start.row + pick(&mut s, 30), start.col + pick(&mut s, 80))))
                })
                .collect();
            let got: HashSet<Key> = calc.dirty_closure(&wb, &seeds, &areas).into_iter().collect();
            // The walk before: every area cell is a seed, and every cell lists all its dependents.
            let mut all = seeds.clone();
            for (si, r) in &areas {
                all.extend(r.iter().map(|c| (*si, c)));
            }
            let mut want: HashSet<Key> = HashSet::default();
            let mut queue: VecDeque<Key> = VecDeque::new();
            let mut deps = Vec::new();
            for k in &all {
                if calc.graph.nodes.contains_key(k) && want.insert(*k) {
                    queue.push_back(*k);
                }
                deps.clear();
                calc.graph.dependents(k.0, k.1, &mut deps);
                queue.extend(deps.iter().copied().filter(|d| want.insert(*d)));
            }
            while let Some(k) = queue.pop_front() {
                deps.clear();
                calc.graph.dependents(k.0, k.1, &mut deps);
                queue.extend(deps.iter().copied().filter(|d| want.insert(*d)));
            }
            assert_eq!(got, want, "case {case}");
        }
    }

    #[test]
    fn clearing_a_spill_recalculates_formulas_reading_it_once_each() {
        // 300 formulas read the area an anchor spills into; clearing the anchor changes all of it
        // and every one of them is recalculated (they were listed once per spilled cell).
        let mut wb = Workbook::new();
        let mut calc = Calc::new();
        let set = |wb: &mut Workbook, calc: &mut Calc, at: CellRef, input: &str| {
            if let Some(sh) = wb.sheet_mut(0) {
                if input.is_empty() {
                    sh.cells.remove(at);
                } else {
                    sh.cells.set(at, Cell::formula(Formula::new(input)));
                }
            }
            calc.cells_changed(wb, &[(0, at)]);
        };
        set(&mut wb, &mut calc, CellRef::new(0, 0), "=SEQUENCE(2000)");
        for r in 0..300 {
            set(&mut wb, &mut calc, CellRef::new(r, 2), "=COUNT(A1:A2000)");
        }
        assert_eq!(wb.sheet(0).map(|s| s.value(CellRef::new(299, 2))), Some(Value::Number(2000.0)));
        set(&mut wb, &mut calc, CellRef::new(0, 0), "");
        for r in 0..300 {
            assert_eq!(wb.sheet(0).map(|s| s.value(CellRef::new(r, 2))), Some(Value::Number(0.0)), "row {r}");
        }
    }

    /// `rows` rows of six numbers (E:J) and `=SUM(E{r}:J{r})` in K.
    fn sum_rows(rows: u32) -> Workbook {
        let mut wb = Workbook::new();
        if let Some(sh) = wb.sheet_mut(0) {
            for r in 0..rows {
                for c in 4..10 {
                    sh.cells.set(CellRef::new(r, c), Cell::value(Value::Number(f64::from(r % 97 + c))));
                }
                sh.cells.set(CellRef::new(r, 10), Cell::formula(Formula::new(&format!("=SUM(E{0}:J{0})", r + 1))));
            }
        }
        wb
    }

    /// Opening (full recalc), changing every value of a column, and re-entering every formula.
    fn open_and_bulk_edit(rows: u32) -> Duration {
        let mut wb = sum_rows(rows);
        let mut calc = Calc::new();
        let started = gridcraft_core::date::unix_now_ms().unwrap_or(0.0);
        calc.recalc_all(&mut wb);
        let values: Vec<Key> = (0..rows).map(|r| (0, CellRef::new(r, 4))).collect();
        if let Some(sh) = wb.sheet_mut(0) {
            for (_, c) in &values {
                sh.cells.set(*c, Cell::value(Value::Number(1.0)));
            }
        }
        calc.cells_changed(&mut wb, &values);
        let formulas: Vec<Key> = (0..rows).map(|r| (0, CellRef::new(r, 10))).collect();
        calc.cells_changed(&mut wb, &formulas);
        let ended = gridcraft_core::date::unix_now_ms().unwrap_or(started);
        let elapsed = Duration::from_secs_f64((ended - started).max(0.0) / 1000.0);
        let last = wb.sheet(0).map(|s| s.value(CellRef::new(rows - 1, 10)));
        let r = rows - 1;
        assert_eq!(last, Some(Value::Number(f64::from(1 + (5..10).map(|c| r % 97 + c).sum::<u32>()))));
        elapsed
    }

    #[test]
    fn range_formulas_recalc_and_bulk_edit_correctly() {
        // The values behind the timing test below, checked on every run.
        open_and_bulk_edit(500);
    }

    #[test]
    #[ignore = "timing-sensitive; run with --ignored in release"]
    fn recalc_with_range_formulas_scales_linearly() {
        // Each row's SUM reads a range in the same columns. Recalculating on open used to walk
        // every row per range read (the used range), and finding a cell's dependents scanned
        // every range in its column: 4x the rows took 16x the time. Linear is 4x; allow 8x.
        let best = |rows| (0..3).map(|_| open_and_bulk_edit(rows)).min().unwrap_or_default();
        let small = best(5_000);
        let large = best(20_000);
        assert!(large < small * 8 + Duration::from_millis(100), "5k rows {small:?}, 20k rows {large:?}");
    }

    /// A thousand formulas in row 1 (`=SEQUENCE(2)+$DLM$1` with `arrays`, else `=1+$DLM$1`) and
    /// 20,000 readers of two-cell blocks in rows 11 to 1,010 that none of the arrays reach.
    fn arrays_beside_readers(arrays: bool) -> Workbook {
        let mut wb = Workbook::new();
        if let Some(sh) = wb.sheet_mut(0) {
            let anchor = if arrays { "=SEQUENCE(2)+$DLM$1" } else { "=1+$DLM$1" };
            for col in 0..1_000 {
                sh.cells.set(CellRef::new(0, col), Cell::formula(Formula::new(anchor)));
            }
            for row in 10..1_010 {
                for col in 0..20 {
                    let block = RangeRef::new(CellRef::new(row, 100 + 2 * col), CellRef::new(row, 101 + 2 * col));
                    sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new(&format!("=SUM({})+$DLM$1", block.a1()))));
                }
            }
        }
        wb
    }

    /// The fastest of three edits of `at` after opening `wb`, on `threads` threads.
    #[allow(clippy::disallowed_methods)] // a native-only timing test: the clock is read off wasm
    fn edit_time(wb: &Workbook, at: CellRef, threads: usize) -> Duration {
        (0..3)
            .map(|i| {
                let mut wb = wb.clone();
                let mut calc = Calc::new();
                calc.threads = Some(threads);
                calc.parallel_min = 512;
                calc.recalc_all(&mut wb);
                if let Some(sh) = wb.sheet_mut(0) {
                    sh.cells.set(at, Cell::value(Value::Number(f64::from(10 + i))));
                }
                let t = Instant::now();
                calc.cells_changed(&mut wb, &[(0, at)]);
                let elapsed = t.elapsed();
                // The path the timing is about: on several threads the edit's level runs on
                // the workers (a hold left by opening, or a skipped plan, would run it in
                // row-major order at about one thread's cost and pass unseen).
                if threads > 1 {
                    assert!(!calc.row_major_only, "the edit left row-major order held");
                    assert!(calc.worker_levels > 0, "the edit calculated no level on worker threads");
                }
                elapsed
            })
            .min()
            .unwrap_or_default()
    }

    #[test]
    #[ignore = "timing-sensitive; run with --ignored in release"]
    fn range_reads_beside_many_arrays_walk_only_the_arrays_that_reach_them() {
        // Each range read lays the pass's arrays over the block: each array is checked once and
        // only the part reaching the block is walked. Walking every cell of every array on each
        // read costs the arrays' cells times the reads, and sorting all of them on each read
        // their count times the reads; laying over only what reaches the block costs about what
        // the reads do. The assertion allows ten times the edit beside no arrays.
        let dlm = CellRef::parse("DLM1").unwrap();
        let none = edit_time(&arrays_beside_readers(false), dlm, 1);
        let many = edit_time(&arrays_beside_readers(true), dlm, 1);
        eprintln!("one edit, one thread: beside no arrays {none:?}, beside a thousand {many:?}");
        assert!(many < none * 10 + Duration::from_millis(20), "beside no arrays {none:?}, beside a thousand {many:?}");
    }

    #[test]
    #[ignore = "timing-sensitive; run with --ignored in release"]
    fn arrays_with_new_values_in_their_place_cost_eight_threads_no_more_than_one() {
        // A thousand arrays with new values in the area they had: none of the readers in their
        // level reads them, so the workers' results stand and the level costs one worker pass,
        // with a dynamic formula after the arrays too (it alone is calculated again). Running
        // the workers again after each such array would take eight threads to about 1.25 times
        // one thread's time, and to 1.7 times with the dynamic formula.
        let dlm = CellRef::parse("DLM1").unwrap();
        let mut with_dynamic = arrays_beside_readers(true);
        if let Some(sh) = with_dynamic.sheet_mut(0) {
            sh.cells.set(CellRef::new(5_000, 0), Cell::formula(Formula::new("=INDIRECT(\"A1\")+$DLM$1")));
        }
        for (what, wb) in [("no dynamic formula", arrays_beside_readers(true)), ("a dynamic formula after them", with_dynamic)] {
            let one = edit_time(&wb, dlm, 1);
            let eight = edit_time(&wb, dlm, 8);
            eprintln!("one edit, {what}: one thread {one:?}, eight threads {eight:?}");
            assert!(eight < one + one / 10 + Duration::from_millis(10), "{what}: one thread {one:?}, eight threads {eight:?}");
        }
    }

    #[test]
    #[ignore = "timing-sensitive; run with --ignored in release"]
    #[allow(clippy::disallowed_methods)] // a native-only timing test: the clock is read off wasm
    fn new_arrays_at_the_top_of_a_wide_level_cost_eight_threads_no_more_than_one() {
        // Opening lays every array out anew. 200 arrays above 100,000 formulas of the same level
        // that don't read them: the formulas keep their worker results. Running the workers
        // again over the rest of the level after each new array, eight times, then finishing it
        // on the main thread, would take eight threads to about 2.2 times one thread's time.
        let mut wb = Workbook::new();
        if let Some(sh) = wb.sheet_mut(0) {
            for col in 0..200 {
                sh.cells.set(CellRef::new(0, col), Cell::formula(Formula::new("=SEQUENCE(2)+$ZZ$1")));
            }
            for row in 10..10_010 {
                for col in 0..10 {
                    sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new("=ROW()*2+$ZZ$1")));
                }
            }
        }
        let open = |threads: usize| {
            (0..3)
                .map(|_| {
                    let mut wb = wb.clone();
                    let mut calc = Calc::new();
                    calc.threads = Some(threads);
                    calc.parallel_min = 512;
                    let t = Instant::now();
                    calc.recalc_all(&mut wb);
                    let elapsed = t.elapsed();
                    // Opening on several threads runs the wide level on the workers (see
                    // `edit_time`).
                    if threads > 1 {
                        assert!(!calc.row_major_only, "opening left row-major order held");
                        assert!(calc.worker_levels > 0, "opening calculated no level on worker threads");
                    }
                    elapsed
                })
                .min()
                .unwrap_or_default()
        };
        let (one, eight) = (open(1), open(8));
        eprintln!("opening 200 arrays above 100,000 formulas: one thread {one:?}, eight threads {eight:?}");
        assert!(eight < one + one / 10 + Duration::from_millis(10), "one thread {one:?}, eight threads {eight:?}");
    }

    #[test]
    fn two_arrays_over_one_cell_read_as_the_one_anchored_first() {
        // Two 3x3 arrays of the pass, the second anchored one row and one column after the
        // first, overlap over four cells. Where neither held a spill before, the write-back keeps
        // the array anchored first in row-major order, so a read of one cell and a read of a
        // block get the first array's values there and the second's where only it reaches,
        // whatever order the pass's map holds them in: over several pairs of anchors the map
        // yields the later one first for some of them, which the test checks it has met.
        let wb = Workbook::new();
        let exprs = HashMap::default();
        let array =
            |base: f64| std::sync::Arc::new(gridcraft_core::Array::new(3, 3, (0..9).map(|i| Value::Number(base + f64::from(i))).collect()).unwrap());
        let area = |a: CellRef| RangeRef::new(a, CellRef::new(a.row + 2, a.col + 2));
        let mut later_first = 0;
        for (row, col) in [(0, 0), (1, 1), (2, 2), (1, 0), (0, 1), (0, 3), (4, 0), (4, 4), (7, 2), (3, 6)] {
            let first = CellRef::new(row, col);
            let later = CellRef::new(row + 1, col + 1);
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
            host.insert_spill((0, first), array(0.0));
            host.insert_spill((0, later), array(100.0));
            if host.spills.keys().next() == Some(&(0, later)) {
                later_first += 1;
            }
            let want = |c: CellRef| {
                let (f, l) = (area(first), area(later));
                if f.contains(c) {
                    Value::Number(f64::from((c.row - first.row) * 3 + c.col - first.col))
                } else if l.contains(c) {
                    Value::Number(100.0 + f64::from((c.row - later.row) * 3 + c.col - later.col))
                } else {
                    Value::Empty
                }
            };
            let around = RangeRef::new(first, CellRef::new(later.row + 3, later.col + 3));
            for c in around.iter() {
                assert_eq!(host.cell_value(0, c), want(c), "anchors {} and {}: {}", first.a1(), later.a1(), c.a1());
            }
            // A block leaves out the anchor of the array it reads (that cell is the formula's), and
            // the later anchor lies under the first array, so it reads the first array's value.
            let parts = [around, RangeRef::new(later, CellRef::new(later.row + 1, later.col + 1)), area(later), RangeRef::new(first, first)];
            for block in parts {
                let values = host.range_values(0, block);
                let cells: Vec<Value> = block.iter().map(|c| if c == first { Value::Empty } else { want(c) }).collect();
                assert_eq!(values, cells, "anchors {} and {}: block {}", first.a1(), later.a1(), block.a1());
            }
        }
        assert!(later_first > 0, "the map yielded the later anchor first for none of the pairs, so the pick wasn't tested");
    }

    /// On a worker, an array of its own and one the main thread laid out can cover the same
    /// cell. A read of that cell gets the array anchored first in row-major order, whichever
    /// host holds it: here two 3x3 arrays anchored at A1 and B2 overlap over B2:C3, and C3 reads
    /// the A1 array's last value, once with the main thread's array first and once with the
    /// worker's own first.
    #[test]
    fn a_worker_reads_one_cell_under_its_own_array_and_the_main_threads_from_the_one_anchored_first() {
        let wb = Workbook::new();
        let exprs = HashMap::default();
        let array =
            |base: f64| std::sync::Arc::new(gridcraft_core::Array::new(3, 3, (0..9).map(|i| Value::Number(base + f64::from(i))).collect()).unwrap());
        let (first, later) = (CellRef::new(0, 0), CellRef::new(1, 1));
        let target = CellRef::parse("C3").unwrap();
        for main_first in [true, false] {
            let (on_main, on_worker) = if main_first { (first, later) } else { (later, first) };
            let (main_base, worker_base) = if main_first { (0.0, 100.0) } else { (100.0, 0.0) };
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
            host.insert_spill((0, on_main), array(main_base));
            let mut worker_rng = 1u64;
            let mut worker = host.worker(&mut worker_rng, 0);
            worker.insert_spill((0, on_worker), array(worker_base));
            let layout = if main_first { "main thread's array first" } else { "worker's own array first" };
            assert_eq!(worker.cell_value(0, target), Value::Number(8.0), "{layout}: one cell");
            assert_eq!(worker.range_values(0, RangeRef::new(target, target)), vec![Value::Number(8.0)], "{layout}: a block of that cell");
        }
    }

    /// Only a formula or Python cell of the pass is ever pending or has a result, so a read of
    /// any other cell asks no more than whether it is one (`read_cell`, the hottest path of a
    /// pass, and `spill_range` for an anchor). A result planted for such a cell, which a pass
    /// never stores, is not read: the cell gives the value and the spill area the workbook
    /// holds, on the main thread and on a worker. A formula of the pass with a result gives that
    /// result.
    #[test]
    fn a_cell_that_is_no_formula_of_the_pass_is_read_from_the_store_whatever_the_results_hold() {
        let mut wb = Workbook::new();
        let (constant, formula) = (CellRef::parse("A1").unwrap(), CellRef::parse("B1").unwrap());
        let stored_area = RangeRef::parse("A1:A3").unwrap();
        let sheet = wb.sheet_mut(0).unwrap();
        sheet.set_cell(constant, Cell::value(Value::Number(5.0)));
        sheet.set_cell(formula, Cell::formula(Formula::new("=A1*2")));
        sheet.spill_ranges.insert(constant, stored_area);
        let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> =
            [((0, formula), std::sync::Arc::new(gridcraft_formula::parser::parse("=A1*2").unwrap()))].into_iter().collect();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        host.results.insert((0, constant), Value::Number(99.0));
        host.results.insert((0, formula), Value::Number(42.0));
        assert_eq!(host.cell_value(0, constant), Value::Number(5.0), "main thread: a constant");
        assert_eq!(host.spill_range(0, constant), Some(stored_area), "main thread: an anchor not of the pass");
        assert_eq!(host.cell_value(0, formula), Value::Number(42.0), "main thread: a formula done");
        let mut worker_rng = 1u64;
        let mut worker = host.worker(&mut worker_rng, 0);
        assert_eq!(worker.cell_value(0, constant), Value::Number(5.0), "worker: a constant");
        assert_eq!(worker.spill_range(0, constant), Some(stored_area), "worker: an anchor not of the pass");
        assert_eq!(worker.cell_value(0, formula), Value::Number(42.0), "worker: a formula the main thread has done");
    }

    /// A formula of the pass is pending exactly while it has no result: no other record of it is
    /// kept. Read before its turn, it is calculated first, inside the reader, so its random draw
    /// comes before the reader's own; read again, its result is read, with no draw. When its
    /// result is taken away, as iterative calculation does before each pass (`iterate_loops`),
    /// the next read calculates it again rather than reading what the workbook stores.
    #[test]
    fn a_formula_of_the_pass_is_pending_exactly_while_it_has_no_result() {
        let mut wb = Workbook::new();
        let (reader, read) = (CellRef::parse("A1").unwrap(), CellRef::parse("B1").unwrap());
        let sheet = wb.sheet_mut(0).unwrap();
        sheet.set_cell(reader, Cell::formula(Formula::new("=B1+RAND()")));
        let mut stored = Cell::formula(Formula::new("=RAND()"));
        stored.value = Value::Number(-1.0);
        sheet.set_cell(read, stored);
        let parse = |text: &str| std::sync::Arc::new(gridcraft_formula::parser::parse(text).unwrap());
        let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> =
            [((0, reader), parse("=B1+RAND()")), ((0, read), parse("=RAND()"))].into_iter().collect();
        let draws: Vec<f64> = {
            let (empty, mut rng) = (HashMap::default(), 7u64);
            let mut drawer = PassHost::new(&wb, &empty, None, &mut rng, 0.0);
            (0..3).map(|_| drawer.random()).collect()
        };
        let mut rng = 7u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        assert_eq!(host.compute((0, reader)), Value::Number(draws[0] + draws[1]), "B1 drew first, inside A1");
        assert_eq!(host.results.get(&(0, read)), Some(&Value::Number(draws[0])));
        assert_eq!(host.cell_value(0, read), Value::Number(draws[0]), "done: its result, no draw");
        host.results.remove(&(0, read));
        assert_eq!(host.cell_value(0, read), Value::Number(draws[2]), "its result taken away: calculated again, not read as stored");
        assert_eq!(host.results.get(&(0, read)), Some(&Value::Number(draws[2])));
    }

    /// A sum over a block of constants is remembered for the pass (`range_sum`), which a block
    /// an array of the pass reaches can't use: on a worker, an array the main thread laid out
    /// counts as much as its own, or the sum would leave the array's values out.
    #[test]
    fn a_worker_sums_a_block_with_the_main_threads_array_in_it() {
        let mut wb = Workbook::new();
        wb.sheet_mut(0).unwrap().set_cell(CellRef::new(4, 0), Cell::value(Value::Number(10.0)));
        let exprs = HashMap::default();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let column = gridcraft_core::Array::new(3, 1, vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]).unwrap();
        host.insert_spill((0, CellRef::new(0, 0)), std::sync::Arc::new(column));
        let block = RangeRef::parse("A2:A10").unwrap();
        assert_eq!(host.range_sum(0, block), None, "the main thread's own array");
        let mut worker_rng = 1u64;
        let mut worker = host.worker(&mut worker_rng, 0);
        assert_eq!(worker.range_sum(0, block), None, "the main thread's array, read on a worker");
        let sum = gridcraft_formula::parser::parse("=SUM(A2:A10)").unwrap();
        let v = crate::eval::Evaluator::new(&mut worker, 0, CellRef::new(0, 5)).value(&sum);
        assert_eq!(v, Value::Number(2.0 + 3.0 + 10.0));
    }

    /// The sums a level's workers work out are merged into the main thread's, and the workers of
    /// the levels after it read them there; an array the main thread lays out over the block in
    /// between turns them off for the workers, as it does for the main thread itself, so the
    /// second level gives on four threads what it gives on one. Counted: COUNT reads a block's remembered sum and count; SUM and AVERAGE walk every block, so that SUM can snap its last addition.
    #[test]
    fn a_block_sum_from_an_earlier_level_is_not_read_over_an_array_laid_out_since() {
        let mut wb = Workbook::new();
        for r in 0..990 {
            wb.sheet_mut(0).unwrap().set_cell(CellRef::new(r, 1), Cell::value(Value::Number(1.0)));
        }
        let sum = std::sync::Arc::new(gridcraft_formula::parser::parse("=COUNT($B$1:$B$1000)+ROW()").unwrap());
        let first: Vec<Key> = (0..600).map(|r| (0, CellRef::new(r, 3))).collect();
        let second: Vec<Key> = (0..600).map(|r| (0, CellRef::new(r, 4))).collect();
        let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> = first.iter().chain(&second).map(|k| (*k, sum.clone())).collect();
        // Spilled from A996 across B996, inside the summed block.
        let array = std::sync::Arc::new(gridcraft_core::Array::new(1, 2, vec![Value::Number(5.0), Value::Number(7.0)]).unwrap());
        let run = |threads: usize| {
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
            host.run_level(&first, threads, 1);
            let walks = host.block_walks;
            host.insert_spill((0, CellRef::parse("A996").unwrap()), array.clone());
            host.run_level(&second, threads, 1);
            let values: Vec<Option<Value>> = second.iter().map(|k| host.results.get(k).cloned()).collect();
            (values, walks, host.worker_levels)
        };
        let (one, one_walks, _) = run(1);
        let (four, four_walks, levels) = run(4);
        assert_eq!(levels, 2, "both levels on workers");
        assert_eq!(one_walks, 1);
        assert!(four_walks <= 4, "the first level summed the block {four_walks} times");
        assert_eq!(one.first(), Some(&Some(Value::Number(990.0 + 1.0 + 1.0))));
        assert!(four == one, "the second level on four threads: D1 {:?}, on one thread {:?}", four.first(), one.first());
    }

    #[test]
    fn range_dependents_after_edits() {
        // Formulas that read ranges, wide ranges and whole columns, found again after edits.
        let mut wb = Workbook::new();
        let mut calc = Calc::new();
        let set = |wb: &mut Workbook, calc: &mut Calc, at: &str, input: &str| {
            let c = CellRef::parse(at).unwrap();
            let cell = if input.starts_with('=') { Cell::formula(Formula::new(input)) } else { Cell::value(Value::Number(input.parse().unwrap())) };
            wb.sheet_mut(0).unwrap().cells.set(c, cell);
            calc.cells_changed(wb, &[(0, c)]);
        };
        let num = |wb: &Workbook, at: &str| {
            let v = wb.sheet(0).unwrap().value(CellRef::parse(at).unwrap());
            v.as_f64().unwrap_or_else(|| panic!("{at} = {v:?}"))
        };
        set(&mut wb, &mut calc, "A1", "1");
        set(&mut wb, &mut calc, "B2", "2");
        set(&mut wb, &mut calc, "CZ3", "3");
        set(&mut wb, &mut calc, "DA5", "=SUM(A1:B2)");
        set(&mut wb, &mut calc, "DA6", "=SUM(A1:CZ3)");
        set(&mut wb, &mut calc, "DA7", "=SUM(B:B)");
        set(&mut wb, &mut calc, "DA8", "=SUM(2:2)");
        assert_eq!((num(&wb, "DA5"), num(&wb, "DA6"), num(&wb, "DA7"), num(&wb, "DA8")), (3.0, 6.0, 2.0, 2.0));
        set(&mut wb, &mut calc, "B2", "20");
        assert_eq!((num(&wb, "DA5"), num(&wb, "DA6"), num(&wb, "DA7"), num(&wb, "DA8")), (21.0, 24.0, 20.0, 20.0));
        // Re-entering a formula with another range drops the old one.
        set(&mut wb, &mut calc, "DA5", "=SUM(A1:A2)");
        set(&mut wb, &mut calc, "B2", "5");
        assert_eq!(num(&wb, "DA5"), 1.0);
        let mut deps = Vec::new();
        calc.graph.dependents(0, CellRef::parse("B2").unwrap(), &mut deps);
        deps.sort_unstable();
        let at = |s: &str| (0, CellRef::parse(s).unwrap());
        assert_eq!(deps, vec![at("DA6"), at("DA7"), at("DA8")]);
        deps.clear();
        calc.graph.dependents_of_range(0, RangeRef::new(CellRef::parse("A1").unwrap(), CellRef::parse("A9").unwrap()), &mut deps);
        deps.sort_unstable();
        deps.dedup();
        assert_eq!(deps, vec![at("DA5"), at("DA6"), at("DA8")]);
        set(&mut wb, &mut calc, "CZ3", "30");
        assert_eq!(num(&wb, "DA6"), 36.0);
        // Ranges on another sheet.
        wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Data")));
        set(&mut wb, &mut calc, "DA9", "=SUM(Data!A1:A3)+SUM(Data!A:CZ)");
        assert_eq!(num(&wb, "DA9"), 0.0);
        wb.sheet_mut(1).unwrap().cells.set(CellRef::parse("A2").unwrap(), Cell::value(Value::Number(4.0)));
        calc.cells_changed(&mut wb, &[(1, CellRef::parse("A2").unwrap())]);
        assert_eq!(num(&wb, "DA9"), 8.0);
        deps.clear();
        calc.graph.dependents(1, CellRef::parse("A2").unwrap(), &mut deps);
        assert_eq!(deps, vec![at("DA9"), at("DA9")]);
    }

    /// A formula at the nesting limit reading thousands of formulas not calculated yet suspends the
    /// evaluations in progress once, not once per formula read.
    #[test]
    fn wide_read_at_the_nesting_limit_suspends_once() {
        const WIDTH: u32 = 3000;
        let mut wb = Workbook::new();
        let mut exprs = HashMap::default();
        let mut put = |wb: &mut Workbook, at: String, text: String| {
            let at = CellRef::parse(&at).unwrap();
            wb.sheet_mut(0).unwrap().cells.set(at, Cell::formula(Formula::new(&text)));
            exprs.insert((0, at), std::sync::Arc::new(gridcraft_formula::parse(&text[1..]).unwrap()));
        };
        // A1 reads A2, ..., A64 (the 64th formula deep) reads a wide range of formulas.
        for r in 1..64 {
            put(&mut wb, format!("A{r}"), format!("=A{}+1", r + 1));
        }
        put(&mut wb, "A64".to_string(), format!("=SUM(B1:B{WIDTH})"));
        for r in 1..=WIDTH {
            put(&mut wb, format!("B{r}"), format!("={r}*2"));
        }
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        host.calculate((0, CellRef::parse("A1").unwrap()));
        let total = (WIDTH * (WIDTH + 1)) as f64;
        assert_eq!(host.results.get(&(0, CellRef::parse("A1").unwrap())), Some(&Value::Number(total + 63.0)));
        assert!(host.cycles.is_empty());
        assert!(host.suspensions <= 3, "{} suspensions", host.suspensions);
    }

    /// A pass keeps the parsed definitions of names while their text stays within
    /// MAX_PASS_NAME_TEXT (1 MiB), all names together; a name past it is parsed again at each use,
    /// with the same result. A long name read first fills the budget up to the last three bytes,
    /// or two: the three bytes of `small_sum` then fit exactly, or go one past. The long name is
    /// longer than a formula may be (8,192 characters), so it doesn't parse and reads #NAME?, but
    /// its text counts all the same.
    #[test]
    fn a_pass_keeps_parsed_names_up_to_its_text_limit() {
        const LIMIT: usize = 1 << 20;
        for (filler, small_kept) in [(LIMIT - 3, true), (LIMIT - 2, false)] {
            let mut wb = Workbook::new();
            for (name, formula) in [("long_filler", format!("1{}", " ".repeat(filler - 1))), ("small_sum", "2+3".to_string())] {
                wb.names_mut().push(gridcraft_model::DefinedName { name: name.into(), scope: None, formula, comment: String::new(), hidden: false });
            }
            let (first, second) = (CellRef::parse("A1").unwrap(), CellRef::parse("A2").unwrap());
            let mut exprs = HashMap::default();
            for (at, text) in [(first, "=long_filler"), (second, "=small_sum")] {
                wb.sheet_mut(0).unwrap().cells.set(at, Cell::formula(Formula::new(text)));
                exprs.insert((0, at), std::sync::Arc::new(gridcraft_formula::parse(text).unwrap()));
            }
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
            host.calculate((0, first));
            host.calculate((0, second));
            assert_eq!(host.results.get(&(0, first)), Some(&Value::Error(gridcraft_core::CellError::Name)), "{filler}");
            assert_eq!(host.results.get(&(0, second)), Some(&Value::Number(5.0)), "{filler}: evaluated, kept or not");
            assert!(host.keeps_name(0), "{filler}: the long name is kept");
            assert_eq!(host.keeps_name(1), small_kept, "{filler}: the small name is kept only within the limit");
        }
    }

    #[test]
    fn a_workers_record_of_blocks_read_once_stays_within_its_share() {
        // A worker notes each large block it reads once, so that a second read copies it. The
        // table of those blocks is charged to the worker's share of the bytes it may keep: past
        // the share, a block read for the first time is not noted (nor copied), and its reads
        // still give its values.
        let mut wb = Workbook::new();
        for row in 0..200u32 {
            wb.sheet_mut(0).unwrap().cells.set(CellRef::new(row, 0), Cell::value(Value::Number(f64::from(row))));
        }
        let exprs = HashMap::default();
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let share = 4_096;
        let mut w = host.worker(&mut worker_rng, share);
        let blocks = 5_000u32;
        for first in 0..blocks {
            let block = RangeRef::new(CellRef::new(first % 100, 0), CellRef::new(first % 100 + 63, first / 100));
            let values = w.range_values(0, block);
            assert_eq!(values.first(), Some(&Value::Number(f64::from(first % 100))));
            assert!(w.cached_bytes + w.seen_bytes <= share, "{} + {} past {share}", w.cached_bytes, w.seen_bytes);
        }
        assert!(w.seen_bytes > 0 && w.seen.len() < usize::try_from(blocks).unwrap(), "{} blocks noted in {} bytes", w.seen.len(), w.seen_bytes);
        let entry = std::mem::size_of::<(usize, RangeRef)>() + 1;
        assert!(w.seen.capacity() * entry <= share && w.seen_bytes == w.seen.capacity() * entry);
        // A share with room for two entries, less than the table's first allocation holds: the
        // table goes again each time, and the share holds.
        drop(w);
        let tiny = 2 * entry;
        let mut w = host.worker(&mut worker_rng, tiny);
        for first in 0..10u32 {
            let block = RangeRef::new(CellRef::new(first, 0), CellRef::new(first + 63, 0));
            assert_eq!(w.range_values(0, block).first(), Some(&Value::Number(f64::from(first))));
            assert!(w.seen.capacity() * entry <= tiny && w.cached_bytes + w.seen_bytes <= tiny, "a table of {} entries", w.seen.capacity());
        }
    }

    #[test]
    fn a_workers_copied_block_is_dropped_by_its_own_spill() {
        let mut wb = Workbook::new();
        let mut exprs = HashMap::default();
        let anchor = CellRef::parse("A2").unwrap();
        wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,200)")));
        exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,200)").unwrap()));
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let mut w = host.worker(&mut worker_rng, 1 << 20);
        let block = RangeRef::parse("B2:CW2").unwrap();
        // The first read only notes the (empty) block; the second copies it, and the copy
        // serves the reads after that.
        assert!(w.range_values(0, block).iter().all(Value::is_empty));
        assert_eq!((w.copied_blocks().len(), w.seen.len(), w.cached_bytes), (0, 1, 0));
        assert!(w.range_values(0, block).iter().all(Value::is_empty));
        assert_eq!((w.copied_blocks().len(), w.cached_bytes), (1, 100 * std::mem::size_of::<Value>()));
        // The worker's own spill lands in it: the copy goes, the next read sees the array.
        w.blocked = false;
        w.compute((0, anchor));
        assert!(!w.blocked && w.spills.contains_key(&(0, anchor)));
        assert!(w.copied_blocks().is_empty() && w.cached_bytes == 0);
        let fresh = w.range_values(0, block);
        assert_eq!((fresh.first(), fresh.last()), (Some(&Value::Number(2.0)), Some(&Value::Number(101.0))));
        // A block holding a formula not done yet: the read is handed back, nothing is copied.
        let reader = CellRef::parse("D1").unwrap();
        let mut second_book = Workbook::new();
        second_book.sheet_mut(0).unwrap().cells.set(reader, Cell::formula(Formula::new("=5")));
        let mut second_exprs = HashMap::default();
        second_exprs.insert((0, reader), std::sync::Arc::new(gridcraft_formula::parse("5").unwrap()));
        let mut second_rng = 1u64;
        let second_host = PassHost::new(&second_book, &second_exprs, None, &mut second_rng, 0.0);
        let mut second_worker_rng = 1u64;
        let mut second_worker = second_host.worker(&mut second_worker_rng, 1 << 20);
        second_worker.depth = 1;
        let _ = second_worker.range_values(0, RangeRef::parse("B1:CW1").unwrap());
        let _ = second_worker.range_values(0, RangeRef::parse("B1:CW1").unwrap());
        assert!(second_worker.blocked && second_worker.copied_blocks().is_empty());
        // A block of long text past the worker's share of the byte budget is not copied.
        let mut third_book = Workbook::new();
        for col in 0..100u32 {
            third_book.sheet_mut(0).unwrap().cells.set(CellRef::new(0, col), Cell::value(Value::Text("x".repeat(20_000).into())));
        }
        let third_exprs = HashMap::default();
        let mut third_rng = 1u64;
        let third_host = PassHost::new(&third_book, &third_exprs, None, &mut third_rng, 0.0);
        let mut third_worker_rng = 1u64;
        let mut third_worker = third_host.worker(&mut third_worker_rng, 1 << 20);
        let wide = RangeRef::parse("A1:CV1").unwrap();
        let _ = third_worker.range_values(0, wide);
        let _ = third_worker.range_values(0, wide);
        assert!(third_worker.copied_blocks().is_empty() && third_worker.cached_bytes == 0);
    }

    #[test]
    fn an_array_away_from_a_workers_copied_blocks_does_not_look_at_them() {
        // Three arrays one row tall on Sheet1, at A2, A3 and A4, and three blocks a worker copies:
        // one in row 2, one in B5:B100 below the arrays, one on another sheet. The array at A2
        // looks only at the block starting in its rows and drops it; the block below starts
        // after every array's last row and the third is on another sheet, so no array looks at
        // either, and both stay copied.
        let mut wb = Workbook::new();
        wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Data")));
        let mut exprs = HashMap::default();
        let anchors = ["A2", "A3", "A4"].map(|at| CellRef::parse(at).unwrap());
        for anchor in anchors {
            wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,200)")));
            exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,200)").unwrap()));
        }
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let mut w = host.worker(&mut worker_rng, 1 << 20);
        let blocks = [(0, "B2:CW2"), (0, "B5:B100"), (1, "A1:A64")].map(|(sheet, at)| (sheet, RangeRef::parse(at).unwrap()));
        for (sheet, block) in blocks {
            let _ = w.range_values(sheet, block);
            let _ = w.range_values(sheet, block);
        }
        assert_eq!(w.copied_blocks().len(), 3);
        let mut checked = Vec::new();
        for anchor in anchors {
            w.blocked = false;
            w.compute((0, anchor));
            assert!(!w.blocked && w.spills.contains_key(&(0, anchor)), "{anchor:?}");
            checked.push(w.blocks_checked);
        }
        assert_eq!(checked, [1, 1, 1], "only the array at A2 looks at a copied block, the one in row 2");
        let copied = w.copied_blocks();
        assert!(!copied.contains(&blocks[0]) && copied.contains(&blocks[1]) && copied.contains(&blocks[2]));
    }

    #[test]
    fn a_workers_copied_blocks_far_apart_are_each_dropped_by_an_array_landing_in_them() {
        // A worker copies two tall blocks far apart on Sheet1, B2:B100 and Z2:Z100, then a block
        // one row tall, D150:CY150, which the array at C150 drops. The arrays anchored at A60 and
        // Y40, beside the tall blocks, each spill one cell into one of them, well below its top:
        // both blocks must go, or the reads after the arrays get the copies from before them.
        let mut wb = Workbook::new();
        let mut exprs = HashMap::default();
        let arrays =
            [("C150", "SEQUENCE(1,200)"), ("A60", "SEQUENCE(1,2)"), ("Y40", "SEQUENCE(1,2)")].map(|(at, text)| (CellRef::parse(at).unwrap(), text));
        for (anchor, text) in arrays {
            wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new(&format!("={text}"))));
            exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse(text).unwrap()));
        }
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let mut w = host.worker(&mut worker_rng, 1 << 20);
        let blocks = ["B2:B100", "Z2:Z100", "D150:CY150"].map(|at| RangeRef::parse(at).unwrap());
        for block in blocks {
            let _ = w.range_values(0, block);
            let _ = w.range_values(0, block);
        }
        assert_eq!(w.copied_blocks().len(), 3);
        let mut checked = Vec::new();
        for (anchor, _) in arrays {
            w.blocked = false;
            w.compute((0, anchor));
            assert!(!w.blocked && w.spills.contains_key(&(0, anchor)), "{anchor:?}");
            checked.push(w.blocks_checked);
        }
        assert_eq!(checked, [1, 3, 4], "C150 looks at the block in its row, A60 at both tall blocks, Y40 at the one left");
        assert!(w.copied_blocks().is_empty(), "every block was dropped by the array landing in it");
        let (first, second) = (w.range_values(0, blocks[0]), w.range_values(0, blocks[1]));
        assert_eq!(first.get(58), Some(&Value::Number(2.0)), "B60 read after the array at A60");
        assert_eq!(second.get(38), Some(&Value::Number(2.0)), "Z40 read after the array at Y40");
    }

    #[test]
    fn a_workers_tall_copied_block_does_not_make_each_array_look_at_the_blocks_within_its_height() {
        // A worker copies Z1:Z5000, then, row by row, the block B:BM of that row, and lays out a
        // one-cell array in column A of the row, which meets no copied block. Each array looks at
        // the tall block and the block of its own row, not at the rows above it within the tall
        // block's height: two blocks an array, however many rows are copied.
        let rows = 400u32;
        let mut wb = Workbook::new();
        let mut exprs = HashMap::default();
        for row in 0..rows {
            let anchor = CellRef::new(row, 0);
            wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,1)")));
            exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,1)").unwrap()));
        }
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let mut w = host.worker(&mut worker_rng, 1 << 30);
        let tall = RangeRef::new(CellRef::new(0, 25), CellRef::new(4_999, 25));
        let _ = w.range_values(0, tall);
        let _ = w.range_values(0, tall);
        for row in 0..rows {
            let block = RangeRef::new(CellRef::new(row, 1), CellRef::new(row, 64));
            let _ = w.range_values(0, block);
            let _ = w.range_values(0, block);
            w.blocked = false;
            w.compute((0, CellRef::new(row, 0)));
            assert!(!w.blocked && w.spills.contains_key(&(0, CellRef::new(row, 0))), "row {row}");
        }
        assert_eq!(w.copied_blocks().len(), rows as usize + 1, "no array meets a copied block");
        assert_eq!(w.blocks_checked, 2 * rows as usize, "each array looks at the tall block and its own row's");
    }

    #[test]
    fn an_array_beside_a_workers_copied_blocks_in_other_columns_does_not_look_at_them() {
        // A worker copies, row by row, the block EA:GL of that row (columns 131 to 194), and lays
        // out a one-cell array in column A of the row: the blocks share its rows but not its
        // columns, and no array looks at any of them, however many rows are copied. Then the
        // array at CW6 (columns 101 to 140) lands in row 6's block and drops it, looking at that
        // block alone.
        let rows = 400u32;
        let mut wb = Workbook::new();
        let mut exprs = HashMap::default();
        let wide = CellRef::new(5, 100);
        let arrays = (0..rows).map(|row| (CellRef::new(row, 0), "SEQUENCE(1,1)")).chain([(wide, "SEQUENCE(1,40)")]);
        for (anchor, text) in arrays {
            wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new(&format!("={text}"))));
            exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse(text).unwrap()));
        }
        let mut rng = 1u64;
        let host = PassHost::new(&wb, &exprs, None, &mut rng, 0.0);
        let mut worker_rng = 1u64;
        let mut w = host.worker(&mut worker_rng, 1 << 30);
        let block = |row: u32| RangeRef::new(CellRef::new(row, 130), CellRef::new(row, 193));
        for row in 0..rows {
            let _ = w.range_values(0, block(row));
            let _ = w.range_values(0, block(row));
            w.blocked = false;
            w.compute((0, CellRef::new(row, 0)));
            assert!(!w.blocked && w.spills.contains_key(&(0, CellRef::new(row, 0))), "row {row}");
        }
        assert_eq!(w.copied_blocks().len(), rows as usize, "no array meets a copied block");
        assert_eq!(w.blocks_checked, 0, "no array looks at a block in other columns");
        w.blocked = false;
        w.compute((0, wide));
        assert!(!w.blocked && w.spills.contains_key(&(0, wide)));
        assert_eq!(w.blocks_checked, 1, "the array at CW6 looks at the block it lands in");
        let copied = w.copied_blocks();
        assert!(copied.len() == rows as usize - 1 && !copied.contains(&(0, block(5))), "row 6's block was dropped");
    }

    /// A workbook defining names whose spellings or definitions mention RAND, or don't.
    fn drawing_names_book() -> Workbook {
        let mut wb = Workbook::new();
        for (name, formula) in
            [("Seed", "RAND()"), ("BrandName", "1"), ("Total", "A1+1"), ("RandomPick", "LAMBDA(x,x+1)"), ("Shift", "LAMBDA(x,RAND()+x)")]
        {
            wb.names_mut().push(gridcraft_model::DefinedName {
                name: name.into(),
                scope: None,
                formula: formula.into(),
                comment: String::new(),
                hidden: false,
            });
        }
        wb
    }

    /// One formula text from a small grammar that reaches the parts of a tree the precedent walk
    /// visits and those it doesn't (LAMBDA parameters, LET variables, LET pairs not starting with a
    /// name), with functions and names spelled with RAND in them or not.
    fn drawing_formula(state: &mut u64, depth: u32) -> String {
        const FUNCTIONS: [&str; 16] = [
            "RAND",
            "rand",
            "RANDBETWEEN",
            "randBetween",
            "RANDARRAY",
            "_xlfn.RANDARRAY",
            "_xlfn._xlfn.RANDARRAY",
            "_xlws._xlfn.RANDBETWEEN",
            "_xlfn.rand",
            "OPERAND",
            "BRAND",
            "Randomize",
            "RandomPick",
            "SUM",
            "ABS",
            "Shift",
        ];
        const NAMES: [&str; 9] = ["Seed", "BrandName", "Total", "Operands", "randy", "RANDARRAY", "RANDBETWEEN", "SUM", "Shift"];
        const VARIABLES: [&str; 5] = ["randVar", "item", "Brand", "operand_value", "total"];
        let mut pick = |n: usize| (rng(state) % n as u64) as usize;
        let leaf = pick(4);
        if depth == 0 {
            return match leaf {
                0 => "1".to_string(),
                1 => "A1".to_string(),
                2 => "B2:C3".to_string(),
                _ => NAMES[pick(NAMES.len())].to_string(),
            };
        }
        let shape = pick(11);
        let variable = VARIABLES[pick(VARIABLES.len())];
        let other = VARIABLES[pick(VARIABLES.len())];
        let uses = pick(2) == 0;
        match shape {
            0 => {
                let function = FUNCTIONS[pick(FUNCTIONS.len())];
                let count = pick(3);
                let args: Vec<String> = (0..count).map(|_| drawing_formula(state, depth - 1)).collect();
                format!("{function}({})", args.join(","))
            }
            1 => format!("({}+{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
            2 => {
                let value = drawing_formula(state, depth - 1);
                let result = if uses { variable.to_string() } else { drawing_formula(state, depth - 1) };
                format!("LET({variable},{value},{result})")
            }
            3 => {
                let (first, second) = (drawing_formula(state, depth - 1), drawing_formula(state, depth - 1));
                let result = if uses { format!("{variable}+{other}") } else { drawing_formula(state, depth - 1) };
                format!("LET({variable},{first},{other},{second},{result})")
            }
            // A pair whose first part is not a name, which the walk doesn't visit.
            4 => format!("LET({},{},{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
            5 => {
                let body = if uses { format!("{variable}*2") } else { drawing_formula(state, depth - 1) };
                format!("LAMBDA({variable},{body})({})", drawing_formula(state, depth - 1))
            }
            // A parameter that is not a name.
            6 => format!("LAMBDA({},{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
            7 => format!("MAKEARRAY(1,1,{})", ["RANDARRAY", "RANDBETWEEN", "SUM", "Shift", "LAMBDA(r,c,RAND())"][pick(5)]),
            8 => format!("A1:INDEX(B1:B3,{})", drawing_formula(state, depth - 1)),
            9 => "{1,2;3,4}".to_string(),
            _ => format!("-{}%", drawing_formula(state, depth - 1)),
        }
    }

    /// The random-draw flags and the name lookups taken from the precedent walk are those
    /// `random_use` and `name_lookups` give for the same tree, over generated formulas, a few fixed
    /// ones and a tree past the walk's node bound; and the graph's nodes keep them, for a full build
    /// and for formulas entered later.
    #[test]
    fn the_draw_flags_from_the_precedent_walk_match_a_walk_of_their_own() {
        use super::Draws;
        use crate::eval::{NameCache, precedents_drawing};
        use gridcraft_formula::Expr;

        let wb = drawing_names_book();
        let folded = |text: &str| {
            let tree = gridcraft_formula::parse(text).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
            let (_, _, drawn, lookups) = precedents_drawing(&wb, 0, &tree, &mut NameCache::default());
            assert_eq!(drawn, super::random_use(&tree), "{text:?}");
            assert_eq!(usize::from(lookups), super::name_lookups(&tree, crate::eval::NAME_LOOKUPS_SCANNED), "{text:?}");
            drawn
        };
        let both = Draws { calls: true, may_draw: true };
        let may = Draws { calls: false, may_draw: true };
        let none = Draws::default();
        let fixed: &[(&str, Draws)] = &[
            ("RAND()", both),
            ("rand()+1", both),
            ("_xlfn.RANDARRAY(2)", both),
            ("_xlfn._xlfn.RANDARRAY(2)", both),
            ("_xlws._xlfn.RANDBETWEEN(1,6)", both),
            ("OPERAND(1)", may),
            ("BRAND(1)", may),
            ("SUM(A1:B2)", none),
            ("Seed", none),
            ("Operands", may),
            ("Seed+BrandName", may),
            ("RandomPick(1)", may),
            ("MAKEARRAY(1,1,RANDARRAY)", may),
            ("LET(randVar,1,2)", may),
            ("LET(x,1,randVar,2,x)", may),
            ("LET(RAND(),1,2)", both),
            ("LET(1,RAND(),2)", both),
            ("LAMBDA(randParam,1)(2)", may),
            ("LAMBDA(RAND(),1)", both),
            ("LAMBDA(x,RAND())(1)", both),
        ];
        for (text, expected) in fixed {
            assert_eq!(folded(text), *expected, "{text:?}");
        }

        // Generated formulas: each kind of answer comes up many times.
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut texts = Vec::new();
        let mut kinds = [0usize; 3];
        for _ in 0..4_000 {
            let depth = 1 + (rng(&mut state) % 4) as u32;
            let text = drawing_formula(&mut state, depth);
            let Ok(tree) = gridcraft_formula::parse(&text) else { continue };
            let (_, _, drawn, lookups) = precedents_drawing(&wb, 0, &tree, &mut NameCache::default());
            assert_eq!(drawn, super::random_use(&tree), "{text:?}");
            assert_eq!(usize::from(lookups), super::name_lookups(&tree, crate::eval::NAME_LOOKUPS_SCANNED), "{text:?}");
            kinds[usize::from(drawn.calls) + usize::from(drawn.may_draw)] += 1;
            texts.push(text);
        }
        assert!(texts.len() > 3_500, "{} of 4000 generated formulas parsed", texts.len());
        assert!(kinds.iter().all(|&n| n > 300), "no draw, may draw, draws: {kinds:?}");

        // Past the node bound the walk stops visiting (the formula is dynamic), and the flags and
        // the name lookups come from walks of the whole tree: the RAND and the name after the bound
        // count.
        let mut args = vec![Expr::Number(1.0); 1_000_001];
        args.push(Expr::Call("RAND".into(), Vec::new()));
        args.push(Expr::Name("Seed".into()));
        let long = Expr::Call("SUM".into(), args);
        let (_, dynamic, drawn, lookups) = precedents_drawing(&wb, 0, &long, &mut NameCache::default());
        assert!(dynamic, "the tree is past the node bound");
        assert_eq!((drawn, lookups), (both, 1));

        // The graph's nodes: a full build, then formulas entered over the first ones.
        let mut book = drawing_names_book();
        let cells: Vec<CellRef> = (0..texts.len().min(600) as u32).map(|i| CellRef::new(i, 0)).collect();
        for (at, text) in cells.iter().zip(&texts) {
            book.sheet_mut(0).unwrap().cells.set(*at, Cell::formula(Formula::new(text)));
        }
        // A formula keeping no parsed tree may draw and is not taken to call RAND.
        let bare = CellRef::new(0, 2);
        book.sheet_mut(0).unwrap().cells.set(bare, Cell::formula(Formula { text: "RAND()".into(), expr: None, array: None, dynamic: false }));
        let mut calc = Calc::new();
        calc.recalc_all(&mut book);
        let check = |calc: &Calc, book: &Workbook| {
            for at in &cells {
                let node = calc.graph.nodes.get(&(0, *at)).unwrap_or_else(|| panic!("{at:?} has a node"));
                let tree = book.sheet(0).unwrap().cell(*at).unwrap().formula.as_ref().unwrap().expr.clone().unwrap();
                let drawn = super::random_use(&tree);
                assert_eq!((node.random, node.may_draw), (drawn.calls, drawn.may_draw), "{at:?}");
            }
            let node = calc.graph.nodes.get(&(0, bare)).unwrap();
            assert_eq!((node.random, node.may_draw), (false, true), "no parsed tree");
        };
        check(&calc, &book);
        let mut changed = Vec::new();
        for (at, text) in cells.iter().zip(texts.iter().rev()) {
            book.sheet_mut(0).unwrap().cells.set(*at, Cell::formula(Formula::new(text)));
            changed.push((0, *at));
        }
        calc.cells_changed(&mut book, &changed);
        check(&calc, &book);
    }

    /// The planner's walk (`precedents_drawing`) and the evaluator's (`random_use`) take the rule
    /// for a call that draws from one place, `call_draws`: on calls of every registered function and
    /// every function the evaluator runs itself, under the spellings the parser leaves (any case,
    /// `_xlfn.` and `_xlws.` prefixes), at the top of a formula and inside another call, the two
    /// agree, and a call is taken to draw exactly where `call_draws` says so.
    #[test]
    fn the_planner_and_the_evaluator_take_draws_from_one_rule() {
        use crate::eval::{NameCache, SPECIAL_FUNCTIONS, precedents_drawing};

        let wb = drawing_names_book();
        let names: Vec<&str> = gridcraft_functions::all().iter().map(|f| f.name).chain(SPECIAL_FUNCTIONS.iter().copied()).collect();
        let mut drawing = Vec::new();
        for name in &names {
            let lower = name.to_ascii_lowercase();
            for spelled in [name.to_string(), lower.clone(), format!("_xlfn.{name}"), format!("_xlws._xlfn.{lower}")] {
                let draws = super::call_draws(&spelled);
                for text in [format!("{spelled}()"), format!("{spelled}(1,2)"), format!("SUM({spelled}(1),1)")] {
                    let Ok(tree) = gridcraft_formula::parse(&text) else { continue };
                    let planned = precedents_drawing(&wb, 0, &tree, &mut NameCache::default()).2;
                    let evaluated = super::random_use(&tree);
                    assert_eq!(planned, evaluated, "{text:?}");
                    assert_eq!(evaluated.calls, draws, "{text:?}");
                    assert!(!draws || evaluated.may_draw, "{text:?}");
                }
            }
            if super::call_draws(name) {
                drawing.push(*name);
            }
        }
        drawing.sort_unstable();
        assert_eq!(drawing, ["RAND", "RANDARRAY", "RANDBETWEEN"], "the registry's functions that draw");
    }

    /// For tests of `PassHost::visit_range`, which can't be reached from outside this module: the
    /// values it hands over for `range` while the formulas in `pending` (cell, formula) have not been
    /// calculated yet, or `None` when it declines the block.
    pub(crate) fn probe_visit_range(wb: &Workbook, pending: &[(&str, &str)], range: RangeRef) -> Option<Vec<Value>> {
        let mut exprs = HashMap::default();
        for (at, formula) in pending {
            let expr = gridcraft_formula::parse(formula.strip_prefix('=').unwrap_or(formula)).ok()?;
            exprs.insert((0, CellRef::parse(at)?), std::sync::Arc::new(expr));
        }

        // A cell in `pending` is calculated the first time something reads it, which is the state
        // of a real pass partway through; `visit_range` has to cope with the formulas it reads
        // being calculated under it.
        let mut rng = 1u64;
        let mut host = PassHost::new(wb, &exprs, None, &mut rng, 0.0);

        let mut seen = Vec::new();
        host.visit_range(0, range, &mut |v| {
            seen.push(v.clone());
            true
        })
        .then_some(seen)
    }
}
