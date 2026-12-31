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

use crate::eval::{Area, Evaluator, Host, NameCache, precedents_with, stack_position};
use crate::spill_index::{SpillIndex, indexing_pays};

/// Changed cells (in one `cells_changed`) from which a sheet's spill areas may be indexed.
const INDEX_SPILLS_FROM: usize = 16;

/// Whether a sheet's spill areas are indexed for a batch of `batch` changed cells of which
/// `on_sheet` are on that sheet: the batch must be a paste, and registering the areas must cost
/// less than walking them once for each of the sheet's own changed cells.
fn index_spills<'a>(batch: usize, on_sheet: usize, areas: impl ExactSizeIterator<Item = &'a RangeRef>) -> bool {
    batch > INDEX_SPILLS_FROM && areas.len() > 0 && indexing_pays(areas, on_sheet)
}

mod graph;
mod parallel;
mod pass_host;
mod saved_formulas;

#[cfg(test)]
use graph::Intervals;
pub use graph::{FxHasher, Graph, Key, Plan};
use graph::{HashMap, HashSet, Node, Taken};
use pass_host::{PassHost, spills_as_before};
use saved_formulas::SavedFormula;
pub use saved_formulas::SavedFormulaReason;

/// Formulas in a level below this count stay on one thread.
const PARALLEL_MIN: usize = 512;

/// Calculation threads for `calc`: one on wasm, when multi-threaded calculation is off, or when
/// the machine has one processor; else the manual count or every processor, at most 64.
pub fn thread_count(calc: &gridcraft_model::CalcSettings) -> usize {
    if cfg!(target_arch = "wasm32") || !calc.multi_threaded {
        return 1;
    }
    let n = if calc.threads > 0 { calc.threads as usize } else { std::thread::available_parallelism().map(|p| p.get()).unwrap_or(1) };
    n.clamp(1, 64)
}

fn uses_random(e: &Expr) -> bool {
    let mut found = false;
    e.walk(&mut |x| {
        if let Expr::Call(n, _) = x
            && matches!(n.as_str(), "RAND" | "RANDBETWEEN" | "RANDARRAY")
        {
            found = true;
        }
    });
    found
}

fn held_back_on_host(graph: &Graph, k: Key) -> bool {
    // A node with no expression is a Python cell: its kept result is laid out on the host.
    graph.nodes.get(&k).is_some_and(|n| n.dynamic || n.expr.is_none() || n.expr.as_ref().is_some_and(|e| uses_random(e)))
}

fn flush_direct(host: &mut PassHost<'_>) {
    if host.direct.is_empty() {
        return;
    }
    for (k, v) in std::mem::take(&mut host.direct) {
        host.pending.remove(&k);
        host.results.insert(k, v);
    }
}

fn run_level(graph: &Graph, host: &mut PassHost<'_>, level: &[Key], threads: usize) {
    flush_direct(host);
    if threads <= 1 || level.len() < PARALLEL_MIN {
        for &k in level {
            host.calculate(k);
        }
        return;
    }
    let (host_side, parallel): (Vec<Key>, Vec<Key>) = level.iter().copied().partition(|k| {
        // A saved result is resolved on the caller: only that path turns a missing workbook into the saved value.
        held_back_on_host(graph, *k) || host.saved_formulas.is_some_and(|formulas| formulas.contains_key(k))
    });
    let mut deferred = Vec::new();
    if !parallel.is_empty() {
        // A worker that reads a dirty formula not yet calculated (this level or a later one)
        // must defer. The caller calculates it on demand, as one thread does.
        let pending = host.unresolved();
        if let Some(mut out) = parallel::eval_level(&parallel::LevelIn {
            wb: host.wb(),
            graph,
            keys: &parallel,
            prior: &host.results,
            spills: &host.spills,
            spill_index: host.spill_index(),
            now: host.now_value(),
            threads,
            pending: &pending,
            in_pass: host.in_pass(),
        }) {
            host.direct.append(&mut out.values);
            // Index before later formulas on this thread read spilled cells. Workers of this
            // level do not see each other's spills; readers of those tails are recalculated below.
            host.index_spills(&out.spills);
            let produced: Vec<Key> = out.spills.keys().copied().collect();
            host.spills.extend(out.spills);
            host.thread_log.extend(out.threads);
            let mut fresh = fresh_spills(host, &produced, 1);
            // Parallel tails only. Deferred criteria and host formulas draw later, in level order.
            settle_level_spills(host, graph, &parallel, &[], &mut fresh, &[]);
            deferred = out.deferred;
        } else {
            for k in &parallel {
                host.calculate(*k);
            }
        }
    }
    // Replay host formulas and deferred worker formulas in level order, so an earlier RAND
    // draws before a deferred criterion in the same level.
    if !host_side.is_empty() || !deferred.is_empty() {
        flush_direct(host);
        let follow: HashSet<Key> = host_side.iter().copied().chain(deferred.iter().copied()).collect();
        let mut calculated = Vec::new();
        for &k in level {
            if follow.contains(&k) {
                host.calculate(k);
                calculated.push(k);
            }
        }
        let mut fresh = fresh_spills(host, &calculated, 1);
        let rescan: Vec<Key> =
            host_side.iter().copied().filter(|&k| graph.nodes.get(&k).is_some_and(|n| n.expr.as_ref().is_some_and(|e| !uses_random(e)))).collect();
        settle_level_spills(host, graph, &parallel, &[], &mut fresh, &rescan);
    }
}

/// A spill laid out in this level. `epoch` grows each time the anchor is calculated again, so a
/// reader calculated against an older array is not left in place.
struct FreshSpill {
    epoch: u32,
    rect: RangeRef,
}

fn fresh_spills(host: &PassHost<'_>, anchors: &[Key], epoch: u32) -> HashMap<Key, FreshSpill> {
    let mut fresh = HashMap::default();
    for &k in anchors {
        if let Some(rect) = host.spill_rect(k) {
            fresh.insert(k, FreshSpill { epoch, rect });
        }
    }
    fresh
}

fn tail_hit(area: RangeRef, anchor: CellRef, spill: RangeRef) -> bool {
    matches!(area.intersection(&spill), Some(hit) if !(hit.is_single() && hit.start == anchor))
}

/// Anchors in `fresh` (and tombstones of spills that have since gone) whose tail `k` reads.
fn fresh_tails(
    host: &PassHost<'_>,
    graph: &Graph,
    k: Key,
    fresh: &HashMap<Key, FreshSpill>,
    tombstones: &[(Key, RangeRef, u32)],
    hits: &mut Vec<CellRef>,
) -> Vec<(Key, u32)> {
    let Some(node) = graph.nodes.get(&k) else { return Vec::new() };
    if node.areas.is_empty() || (fresh.is_empty() && tombstones.is_empty()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for area in &node.areas {
        host.spill_meeting(area.sheet, area.range, hits);
        for anchor in hits.iter() {
            let key = (area.sheet, *anchor);
            if key == k {
                continue;
            }
            let Some(spill) = fresh.get(&key) else { continue };
            if tail_hit(area.range, key.1, spill.rect) {
                out.push((key, spill.epoch));
            }
        }
        for (anchor, rect, epoch) in tombstones {
            if anchor.0 == area.sheet && *anchor != k && tail_hit(area.range, anchor.1, *rect) {
                out.push((*anchor, *epoch));
            }
        }
    }
    out
}

fn max_fresh_epoch(fresh: &HashMap<Key, FreshSpill>, tombstones: &[(Key, RangeRef, u32)]) -> u32 {
    let spill = fresh.values().map(|s| s.epoch).max().unwrap_or(0);
    let tomb = tombstones.iter().map(|(_, _, e)| *e).max().unwrap_or(0);
    spill.max(tomb)
}

fn tail_need(
    host: &PassHost<'_>,
    graph: &Graph,
    k: Key,
    fresh: &HashMap<Key, FreshSpill>,
    tombstones: &[(Key, RangeRef, u32)],
    hits: &mut Vec<CellRef>,
) -> u32 {
    fresh_tails(host, graph, k, fresh, tombstones, hits).into_iter().map(|(_, e)| e).max().unwrap_or(0)
}

/// Generation of rescan keys calculated before index `i`. Starts at 1 and grows by one each
/// time a rescan key is calculated. Later keys see that generation; earlier keys do not, or a
/// later spill would draw the whole chain again until the iteration cap.
struct RescanGen {
    before: Vec<u32>,
    generation: u32,
}

impl RescanGen {
    fn new(n: usize) -> Self {
        Self { before: vec![0; n], generation: 1 }
    }

    fn earlier(&self, i: usize) -> u32 {
        self.before.get(i).copied().unwrap_or(0)
    }

    fn note(&mut self, i: usize) {
        self.generation = self.generation.saturating_add(1);
        let g = self.generation;
        for b in self.before.iter_mut().skip(i.saturating_add(1)) {
            *b = (*b).max(g);
        }
    }
}

/// Spill epoch a key was calculated against, and for a dynamic rescan key the earlier
/// generation it has already seen. `spill == u32::MAX` means a later spill must not draw it again.
#[derive(Clone, Copy)]
struct SeenNeed {
    spill: u32,
    generation: u32,
}

struct WaitIn<'a> {
    host: &'a PassHost<'a>,
    graph: &'a Graph,
    fresh: &'a HashMap<Key, FreshSpill>,
    tombstones: &'a [(Key, RangeRef, u32)],
    seen_at: &'a HashMap<Key, SeenNeed>,
    dynamic_rescan: &'a HashSet<Key>,
    rescan_at: &'a HashMap<Key, usize>,
    gens: &'a RescanGen,
    hits: &'a mut Vec<CellRef>,
}

fn note_calculated_spill(
    host: &PassHost<'_>,
    fresh: &mut HashMap<Key, FreshSpill>,
    tombstones: &mut Vec<(Key, RangeRef, u32)>,
    k: Key,
    old: Option<RangeRef>,
    old_arr: Option<std::sync::Arc<Array>>,
    epoch: u32,
) {
    let new_arr = host.spills.get(&k).cloned();
    match host.spill_rect(k) {
        Some(rect) => {
            if let Some(prev) = old
                && prev != rect
            {
                tombstones.push((k, prev, epoch));
            }
            // Same rectangle and values: keep the epoch. A reader already calculated against
            // this array must not be drawn again.
            let same = old == Some(rect) && old_arr == new_arr;
            if !same {
                fresh.insert(k, FreshSpill { epoch, rect });
            }
        }
        None => {
            if let Some(rect) = old {
                tombstones.push((k, rect, epoch));
            }
            fresh.remove(&k);
        }
    }
}

/// Workers share the spills from earlier levels only. A formula that reads a tail produced in
/// this level is calculated here, after that anchor, so one recalculation matches a single thread
/// even when the chain is longer than the write-back rounds. `rescan` is host formulas that do
/// not draw (`RAND` / `RANDBETWEEN` / `RANDARRAY` stay out): a dynamic one names cells it does
/// not record, so it meets every fresh spill and tombstone.
fn settle_level_spills(
    host: &mut PassHost<'_>,
    graph: &Graph,
    parallel: &[Key],
    deferred: &[Key],
    fresh: &mut HashMap<Key, FreshSpill>,
    rescan: &[Key],
) {
    if fresh.is_empty() && deferred.is_empty() {
        return;
    }
    let rescan_at: HashMap<Key, usize> = rescan.iter().copied().enumerate().map(|(i, k)| (k, i)).collect();
    let dynamic_rescan: HashSet<Key> = rescan.iter().copied().filter(|k| graph.nodes.get(k).is_some_and(|n| n.dynamic)).collect();
    let start_epoch = max_fresh_epoch(fresh, &[]);
    let mut seen_at: HashMap<Key, SeenNeed> = HashMap::default();
    for &k in &dynamic_rescan {
        // Just calculated on the host against this epoch. Wait for a newer spill or an earlier rescan write.
        seen_at.insert(k, SeenNeed { spill: start_epoch, generation: 0 });
    }
    let mut gens = RescanGen::new(rescan.len());
    let mut still_deferred: HashSet<Key> = deferred.iter().copied().collect();
    let mut tombstones: Vec<(Key, RangeRef, u32)> = Vec::new();
    let mut drop_direct: HashSet<Key> = HashSet::default();
    let mut hits = Vec::new();
    let mut epoch = 1u32;
    let limit = parallel.len().saturating_add(rescan.len()).saturating_add(deferred.len()).saturating_add(2);
    for _ in 0..limit {
        let waiting = {
            let mut inp = WaitIn {
                host,
                graph,
                fresh,
                tombstones: &tombstones,
                seen_at: &seen_at,
                dynamic_rescan: &dynamic_rescan,
                rescan_at: &rescan_at,
                gens: &gens,
                hits: &mut hits,
            };
            keys_waiting(&mut inp, parallel, rescan, &still_deferred)
        };
        if waiting.is_empty() {
            break;
        }
        let ready = {
            let mut inp = WaitIn {
                host,
                graph,
                fresh,
                tombstones: &tombstones,
                seen_at: &seen_at,
                dynamic_rescan: &dynamic_rescan,
                rescan_at: &rescan_at,
                gens: &gens,
                hits: &mut hits,
            };
            ready_keys(&mut inp, &waiting)
        };
        epoch = epoch.saturating_add(1);
        for k in ready {
            drop_direct.insert(k);
            let old = host.spill_rect(k);
            let old_arr = host.spills.get(&k).cloned();
            host.results.remove(&k);
            host.calculate(k);
            still_deferred.remove(&k);
            if let Some(&i) = rescan_at.get(&k) {
                let earlier = gens.earlier(i);
                gens.note(i);
                if dynamic_rescan.contains(&k) {
                    // A later spill must not draw this key again: the chain would not reach the last anchor.
                    seen_at.insert(k, SeenNeed { spill: u32::MAX, generation: earlier });
                } else {
                    seen_at.insert(k, SeenNeed { spill: epoch, generation: 0 });
                }
            } else {
                seen_at.insert(k, SeenNeed { spill: epoch, generation: 0 });
            }
            note_calculated_spill(host, fresh, &mut tombstones, k, old, old_arr, epoch);
        }
    }
    if !drop_direct.is_empty() {
        host.direct.retain(|(k, _)| !drop_direct.contains(k));
    }
}

fn keys_waiting(inp: &mut WaitIn<'_>, parallel: &[Key], rescan: &[Key], still_deferred: &HashSet<Key>) -> Vec<Key> {
    let mut waiting = Vec::new();
    let mut marked: HashSet<Key> = HashSet::default();
    let max_epoch = max_fresh_epoch(inp.fresh, inp.tombstones);
    if !inp.fresh.is_empty() || !inp.tombstones.is_empty() {
        for &k in parallel {
            let need = tail_need(inp.host, inp.graph, k, inp.fresh, inp.tombstones, inp.hits);
            let seen = inp.seen_at.get(&k).map(|s| s.spill).unwrap_or(0);
            if need > seen && marked.insert(k) {
                waiting.push(k);
            }
        }
    }
    for &k in rescan {
        let seen = inp.seen_at.get(&k).map(|s| (s.spill, s.generation)).unwrap_or((0, 0));
        let due = if inp.dynamic_rescan.contains(&k) {
            let i = inp.rescan_at.get(&k).copied().unwrap_or(0);
            // No recorded area for the address INDIRECT or OFFSET names: every fresh spill and
            // tombstone counts, and so does an earlier rescan key that has since written.
            max_epoch > seen.0 || inp.gens.earlier(i) > seen.1
        } else {
            tail_need(inp.host, inp.graph, k, inp.fresh, inp.tombstones, inp.hits) > seen.0
        };
        if due && marked.insert(k) {
            waiting.push(k);
        }
    }
    for &k in still_deferred {
        if marked.insert(k) {
            waiting.push(k);
        }
    }
    waiting
}

fn ready_keys(inp: &mut WaitIn<'_>, waiting: &[Key]) -> Vec<Key> {
    let waiting_set: HashSet<Key> = waiting.iter().copied().collect();
    let nondynamic_waiting = waiting.iter().any(|k| !inp.dynamic_rescan.contains(k));
    let mut ready = Vec::new();
    for &k in waiting {
        if inp.dynamic_rescan.contains(&k) {
            // After every non-dynamic key. Several dynamics and nothing else: leave `ready` empty
            // so the caller runs `waiting[0]` alone and a later one sees the scalar just written.
            continue;
        }
        let blocked = fresh_tails(inp.host, inp.graph, k, inp.fresh, inp.tombstones, inp.hits).iter().any(|(p, _)| waiting_set.contains(p));
        if !blocked {
            ready.push(k);
        }
    }
    if ready.is_empty() {
        if nondynamic_waiting {
            if let Some(k) = waiting.iter().copied().find(|k| !inp.dynamic_rescan.contains(k)) {
                ready.push(k);
            }
        } else if let Some(&k) = waiting.first() {
            ready.push(k);
        }
    }
    ready
}

/// Calculation state kept beside a workbook.
#[derive(Clone, Debug)]
pub struct Calc {
    pub graph: Graph,
    rng: u64,
    /// Fixed "now" for deterministic tests; `None` = system clock.
    pub fixed_now: Option<f64>,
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
    /// Which thread evaluated each formula in the last recalculation pass (tests and diagnostics).
    pub last_formula_thread: HashMap<Key, std::thread::ThreadId>,
    /// Areas the formulas of the graph hold from names, so the budget on them holds across edits
    /// as well as within one build (see [`NameCache`]), and what each formula holding some was
    /// charged, given back when the formula is resolved again or removed.
    name_areas: usize,
    name_charges: HashMap<Key, usize>,
    /// The workbook's iterative calculation setting the graph was built for: while it is on, a
    /// formula holding a name is dynamic (see `precedents`). [`Calc::cells_changed`] and
    /// [`Calc::resolve_again`] build the graph again first when the workbook's setting differs.
    iterative: bool,
    saved_formulas: HashMap<Key, SavedFormula>,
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
            circular: vec![],
            last_recalc_cells: 0,
            standing: Standing::default(),
            spill_errors: SpillErrors::default(),
            last_formula_thread: HashMap::default(),
            name_areas: 0,
            name_charges: HashMap::default(),
            iterative: false,
            saved_formulas: HashMap::default(),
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

    /// Recalculates a loaded workbook while keeping saved scalar results for cells that
    /// need an unavailable external workbook or function. Call before normal calculation
    /// can overwrite the saved results. Returns each retained cell and the reason.
    /// A saved result remains an alternative for the original formula at its original
    /// cell until that formula is replaced. A reachable unavailable error can select it
    /// again after a successful calculation. Legacy arrays and saved spills calculate normally.
    pub fn recalc_all_with_saved_unavailable(&mut self, wb: &mut Workbook) -> Vec<(Key, SavedFormulaReason)> {
        self.saved_formulas.clear();
        let mut retained = HashMap::default();
        for (sheet, sh) in wb.sheets.iter().enumerate() {
            for (at, cell) in sh.cells.iter() {
                if let Some(saved) = SavedFormula::capture(wb, sheet, at, cell) {
                    if saved.unparsed_external {
                        retained.insert((sheet, at), SavedFormulaReason::ExternalWorkbook);
                    }
                    self.saved_formulas.insert((sheet, at), saved);
                }
            }
        }
        self.recalc_all_recording(wb, Some(&mut retained));
        let mut retained: Vec<_> = retained.into_iter().collect();
        retained.sort_by_key(|&((sheet, at), _)| (sheet, at.row, at.col));
        retained
    }

    fn now(&self) -> f64 {
        if let Some(n) = self.fixed_now {
            return n;
        }
        now_serial()
    }

    /// Rebuilds the graph from scratch.
    pub fn rebuild(&mut self, wb: &Workbook) {
        self.saved_formulas.retain(|&key, saved| saved.same_formula(wb, key));
        self.graph = Graph::default();
        self.iterative = wb.calc.iterative;
        let mut circ = Vec::new();
        self.spill_errors.clear();
        let mut names = NameCache::default();
        self.name_charges.clear();
        for (si, sheet) in wb.sheets.iter().enumerate() {
            for (c, cell) in sheet.cells.iter() {
                if cell.value == Value::Error(CellError::Spill) {
                    self.spill_errors.insert((si, c));
                }
                if let Some((areas, dynamic)) = self.resolve_charged(&mut names, wb, (si, c), cell.formula.as_deref()) {
                    let expr = cell.formula.as_ref().and_then(|f| f.expr_arc());
                    let legacy = cell.formula.as_ref().and_then(|f| f.array);
                    self.graph.insert((si, c), Node { areas, dynamic, expr, legacy });
                    if cell.value == Value::Error(CellError::Circ) {
                        circ.push((si, c));
                    }
                } else if cell.py.is_some() {
                    // A Python cell lays out its kept result, so it is calculated like a formula
                    // that reads nothing: its spill is blocked and unblocked like a formula's.
                    self.graph.insert((si, c), Node { areas: Vec::new(), dynamic: false, expr: None, legacy: None });
                }
            }
        }
        self.graph.settle();
        self.name_areas = names.stored();
        self.circular = if wb.calc.iterative { Vec::new() } else { self.loops_among(&circ) };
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
    fn resolve_charged(&mut self, names: &mut NameCache, wb: &Workbook, k: Key, formula: Option<&Formula>) -> Option<(Vec<Area>, bool)> {
        // Most workbooks charge no formula: then nothing is looked up.
        if !self.name_charges.is_empty()
            && let Some(old) = self.name_charges.remove(&k)
        {
            names.give_back(old);
        }
        let before = names.stored();
        let resolved = formula.and_then(|f| f.with_expr(|e| precedents_with(wb, k.0, e, names)))?;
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
        self.recalc_all_recording(wb, None);
    }

    fn recalc_all_recording(&mut self, wb: &mut Workbook, retained: Option<&mut HashMap<Key, SavedFormulaReason>>) {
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
        self.run_and_resolve(wb, all, true, retained);
        self.standing = Standing::default();
    }

    /// Runs a pass ([`Calc::run`]), full or incremental, then resolves the GETPIVOTDATA readers
    /// again if the pass built the value index of some report ([`Calc::resolve_indexed_readers`]).
    fn run_and_resolve(&mut self, wb: &mut Workbook, dirty: Vec<Key>, full: bool, retained: Option<&mut HashMap<Key, SavedFormulaReason>>) {
        let unindexed = Self::unindexed_reports(wb);
        self.run(wb, dirty, full, retained);
        if unindexed > 0 && Self::unindexed_reports(wb) < unindexed {
            self.resolve_indexed_readers(wb);
        }
    }

    /// After a pass that built the value index of some PivotTable report (one read from a
    /// file carries none, and its first GETPIVOTDATA lookup builds it), resolves the dynamic
    /// formulas mentioning GETPIVOTDATA again: the graph was built before the index, while a call
    /// on a plain reference into an unindexed report is dynamic, and with the index set it is a
    /// static reader of the report, as it is in a workbook whose report was refreshed. The values
    /// stay the pass's; only what later edits recalculate changes. A formula whose text only
    /// spells the word is resolved again to what it was.
    ///
    /// Cost: a look at the text of each dynamic formula, and a resolution of each one mentioning
    /// GETPIVOTDATA, once per pass that built an index.
    fn resolve_indexed_readers(&mut self, wb: &Workbook) {
        let readers: Vec<Key> = self
            .graph
            .dynamic
            .iter()
            .copied()
            .filter(|k| {
                wb.sheet(k.0)
                    .and_then(|s| s.cell(k.1))
                    .and_then(|c| c.formula.as_ref())
                    .is_some_and(|f| f.text.to_ascii_uppercase().contains("GETPIVOTDATA"))
            })
            .collect();
        if !readers.is_empty() {
            self.resolve_again(wb, &readers);
        }
    }

    /// The PivotTable reports of `wb` with a range and no value index yet: each builds its index
    /// at its first GETPIVOTDATA lookup ([`Calc::resolve_indexed_readers`]).
    fn unindexed_reports(wb: &Workbook) -> usize {
        wb.sheets.iter().flat_map(|s| &s.pivots).filter(|p| p.last_range.is_some() && p.data_index.cells().is_none()).count()
    }

    /// Resolves the precedents of the formulas at `keys` again from the workbook's current defined
    /// names, as [`Calc::cells_changed`] does, without calculating anything: for formulas whose
    /// names were rewritten in manual mode, whose values wait for the next calculation while Trace
    /// Precedents and the what-if trials read the graph at once. A formula that doesn't parse
    /// leaves the graph, as [`Calc::rebuild`] leaves it out; a cell without a formula is skipped.
    pub fn resolve_again(&mut self, wb: &Workbook, keys: &[Key]) {
        self.rebuild_for_iteration(wb);
        let mut names = NameCache::with_stored(self.name_areas);
        self.give_back_charges(&mut names, keys);
        for &k in keys {
            let Some(f) = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_deref()) else { continue };
            let expr = f.expr_arc();
            let legacy = f.array;
            match self.resolve_charged(&mut names, wb, k, Some(f)) {
                Some((areas, dynamic)) => self.graph.insert(k, Node { areas, dynamic, expr, legacy }),
                None => self.graph.remove(k),
            }
        }
        self.name_areas = names.stored();
        self.graph.settle();
    }

    /// Builds the graph again when the workbook's iterative calculation setting differs from the
    /// one it was built for (see [`Calc::iterative`]): the setting changed in manual mode, which
    /// calculates nothing, or the graph came with a copy of another workbook.
    fn rebuild_for_iteration(&mut self, wb: &Workbook) {
        if self.iterative != wb.calc.iterative {
            self.rebuild(wb);
        }
    }

    /// Updates the graph for cells whose content changed and recalculates what depends on them.
    pub fn cells_changed(&mut self, wb: &mut Workbook, changed: &[Key]) {
        self.rebuild_for_iteration(wb);
        let mut cleared: Vec<(usize, RangeRef)> = Vec::new();
        // The budget on areas taken from names counts on from what the graph's formulas hold: an
        // edited formula gives its charge back before it is resolved again, so editing or refilling
        // the same readers doesn't spend it. The whole batch gives its charges back first.
        let mut names = NameCache::with_stored(self.name_areas);
        self.give_back_charges(&mut names, changed);
        for &k in changed {
            if let Some(saved) = self.saved_formulas.get(&k) {
                if !saved.same_formula(wb, k) {
                    self.saved_formulas.remove(&k);
                } else if saved.unparsed_external {
                    continue;
                }
            }
            if wb.sheet(k.0).and_then(|s| s.cell(k.1)).is_some_and(|c| c.value == Value::Error(CellError::Spill)) {
                self.spill_errors.insert(k);
            } else {
                self.spill_errors.remove(&k);
            }
            let formula = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_deref());
            let expr = formula.and_then(|f| f.expr_arc());
            let legacy = formula.and_then(|f| f.array);
            let precedent = self.resolve_charged(&mut names, wb, k, formula);
            let py = wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.py.as_ref());
            let python = py.is_some();
            // A Python cell whose result (if any) is not an array spills nothing.
            let spills = py.and_then(|p| p.result_value()).is_some_and(|v| matches!(v, Value::Array(_)));
            match precedent {
                Some((areas, dynamic)) => {
                    self.graph.insert(k, Node { areas, dynamic, expr, legacy });
                }
                // See `rebuild`: its spill is laid out again from its result when it is calculated.
                None if python => {
                    self.graph.insert(k, Node { areas: Vec::new(), dynamic: false, expr: None, legacy: None });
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
        }
        self.name_areas = names.stored();
        self.graph.settle();
        if wb.calc.mode == CalcMode::Manual {
            // Only the edited formulas themselves are evaluated.
            let own: Vec<Key> = changed.iter().copied().filter(|k| self.graph.nodes.contains_key(k)).collect();
            self.run_and_resolve(wb, own, false, None);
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
        self.run_and_resolve(wb, dirty, false, None);
        if profile_enabled() {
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

    /// Evaluates the dirty set and writes results (and spills) back.
    fn run(&mut self, wb: &mut Workbook, mut dirty: Vec<Key>, full: bool, mut retained: Option<&mut HashMap<Key, SavedFormulaReason>>) {
        let mut dynamic_again = !self.graph.dynamic.is_empty();
        self.last_recalc_cells = 0;
        let mut seen: HashSet<Key> = HashSet::default();
        if !full {
            self.standing = Standing::default();
        }
        self.last_formula_thread.clear();
        for _round in 0..8 {
            debug_assert!(wb.names.parses_follow_texts(), "a defined name's stored parse is not its text's");
            if self.recalc_round(wb, &mut dirty, full, &mut dynamic_again, &mut seen, &mut retained) {
                break;
            }
        }
        if wb.calc.iterative {
            self.circular.clear();
        } else {
            self.circular.retain(|k| self.graph.nodes.contains_key(k));
        }
    }

    /// One pass over `dirty`. `true` when nothing further has to be calculated.
    fn recalc_round(
        &mut self,
        wb: &mut Workbook,
        dirty: &mut Vec<Key>,
        full: bool,
        dynamic_again: &mut bool,
        seen: &mut HashSet<Key>,
        retained: &mut Option<&mut HashMap<Key, SavedFormulaReason>>,
    ) -> bool {
        if dirty.is_empty() {
            return true;
        }
        if !full {
            // What each formula held before this calculation touched it.
            for &k in dirty.iter() {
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
        // Row-major order is a good topological guess; on-demand evaluation fixes the rest.
        dirty.sort_by_key(|(s, c)| (*s, c.row, c.col));
        dirty.dedup();
        // A Python cell is a graph node with no expression. With none in the workbook, no
        // dirty cell has a kept result to lay out.
        let python: HashMap<Key, Value> = if self.graph.python_nodes == 0 {
            HashMap::default()
        } else {
            dirty
                .iter()
                .filter_map(|k| wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.py.as_ref()).and_then(|p| p.result_value()).map(|v| (*k, v)))
                .collect()
        };
        let now = self.now();
        let mut rng = self.rng;
        let in_pass: HashSet<Key> = dirty.iter().copied().collect();
        let threads = if wb.calc.iterative { 1 } else { thread_count(&wb.calc) };
        let tp = prof_now();
        let plan = self.graph.levels(dirty);
        let (results, spills, cycles, direct) = {
            let mut host = PassHost::new(wb, &self.graph, &in_pass, &mut rng, now).with_python(python);
            if !self.saved_formulas.is_empty() {
                host.saved_formulas = Some(&self.saved_formulas);
                host.retained = retained.as_deref_mut();
            }
            host.standing = Some(&self.standing);
            host.iterate = wb.calc.iterative;
            for level in plan.levels() {
                run_level(&self.graph, &mut host, level, threads);
            }
            if !plan.rest().is_empty() || host.iterate {
                for (k, v) in std::mem::take(&mut host.direct) {
                    host.pending.remove(&k);
                    host.results.insert(k, v);
                }
            }
            for &k in plan.rest() {
                host.calculate(k);
            }
            if host.iterate && !host.members.is_empty() {
                let order: Vec<Key> = plan.levels().flatten().chain(plan.rest()).copied().collect();
                let passes = host.iterate_loops(&order, wb.calc.max_iterations, wb.calc.max_change);
                if profile_enabled() {
                    eprintln!("  iterative calculation: {} passes over {} formulas", passes, host.tainted.len());
                }
            }
            self.last_formula_thread.extend(host.thread_log.iter().map(|(k, id)| (*k, *id)));
            let direct = std::mem::take(&mut host.direct);
            (host.results, host.spills, host.cycles, direct)
        };
        self.rng = rng;
        if profile_enabled() {
            eprintln!("  eval {} formulas {:.1} ms", results.len() + direct.len(), prof_now() - tp);
        }
        let tw = prof_now();
        self.last_recalc_cells += results.len() + direct.len();
        if !self.circular.is_empty() {
            let evaluated: HashSet<Key> = dirty.iter().copied().collect();
            self.circular.retain(|k| !evaluated.contains(k));
        }
        self.circular.extend(cycles);
        let mut spill_changes = self.write_back(wb, dirty, results, &spills, direct);
        if *dynamic_again && !spills.is_empty() {
            *dynamic_again = false;
            spill_changes.extend(self.graph.dynamic.iter().copied());
        }
        if full {
            // Everything was already evaluated once; spill dependents need another pass.
        }
        if profile_enabled() {
            eprintln!("  write-back {:.1} ms", prof_now() - tw);
        }
        spill_changes.sort_by_key(|(s, c)| (*s, c.row, c.col));
        spill_changes.dedup();
        if spill_changes.is_empty() {
            return true;
        }
        *dirty = self.dirty_closure(wb, &spill_changes, &[]);
        false
    }

    fn write_back(
        &mut self,
        wb: &mut Workbook,
        dirty: &[Key],
        results: HashMap<Key, Value>,
        spills: &HashMap<Key, std::sync::Arc<Array>>,
        direct: Vec<(Key, Value)>,
    ) -> Vec<Key> {
        let mut spill_changes = Vec::new();
        let mut freed = Vec::new();
        // `results` follows `direct`, so a cell present in both keeps the value from this pass.
        let mut writes = direct;
        writes.extend(results);
        for (key, value) in &writes {
            // A blocked array is `#SPILL!` with nothing left in `spills`. Remember it, or
            // clearing the cell in its way never recalculates the anchor. The set stays empty
            // on a pass with no spill, so the removal is not looked up.
            if *value == Value::Error(CellError::Spill) {
                self.spill_errors.insert(*key);
            } else if !self.spill_errors.is_empty() {
                self.spill_errors.remove(key);
            }
        }
        writes.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(a.0.1.row.cmp(&b.0.1.row)).then(a.0.1.col.cmp(&b.0.1.col)));
        let mut start = 0;
        while start < writes.len() {
            let sheet_i = writes[start].0.0;
            let mut end = start + 1;
            while end < writes.len() && writes[end].0.0 == sheet_i {
                end += 1;
            }
            if let Some(sheet) = wb.sheet_mut(sheet_i) {
                let mut cells = Vec::with_capacity(end - start);
                for (key, value) in &mut writes[start..end] {
                    cells.push((key.1, std::mem::replace(value, Value::Empty)));
                }
                sheet.cells.write_existing(&mut cells);
            }
            start = end;
        }
        if spills.is_empty() && wb.sheets.iter().all(|sheet| sheet.spill.is_empty() && sheet.spill_ranges.is_empty()) {
            return spill_changes;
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
        spill_changes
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
    let graph = Graph::default();
    let in_pass = HashSet::default();
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let mut host = PassHost::new(wb, &graph, &in_pass, &mut rng, now_serial());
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
    let graph = Graph::default();
    let in_pass = HashSet::default();
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let mut host = PassHost::new(wb, &graph, &in_pass, &mut rng, now_serial());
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

pub(super) fn prof_now() -> f64 {
    gridcraft_core::date::unix_now_ms().unwrap_or(0.0)
}

pub(super) fn profile_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("GRIDCRAFT_PROFILE").is_some())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use gridcraft_core::{CellRef, RangeRef, Value};
    use gridcraft_model::{Cell, Formula, StyleId, Workbook};

    use super::{Calc, Graph, HashMap, HashSet, Host, Intervals, Key, PassHost, index_spills};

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

        let graph = Graph::default();
        let in_pass = HashSet::default();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &graph, &in_pass, &mut rng, 0.0);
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
        sh.set_cell(anchor.1, Cell::formula(source));
        sh.set_cell(target, Cell::formula(consumer));
        // Extend the read area before the new spill has been committed to the sheet.
        sh.set_cell(at("H5"), Cell::value(Value::Number(1.0)));

        let mut calc = Calc::new();
        calc.rebuild(&wb);
        let in_pass: HashSet<Key> = [anchor, (0, target)].into_iter().collect();
        let mut rng = 1u64;
        {
            let mut host = PassHost::new(&wb, &calc.graph, &in_pass, &mut rng, 0.0);
            host.calculate(anchor);
            host.calculate((0, target));
            assert_eq!(host.results.get(&(0, target)), Some(&Value::Number(5.0)), "new spill in the current pass");
        }

        Calc::new().recalc_all(&mut wb);
        let graph = Graph::default();
        let in_pass = HashSet::default();
        let mut host = PassHost::new(&wb, &graph, &in_pass, &mut rng, 0.0);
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
        let graph = Graph::default();
        let in_pass = HashSet::default();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &graph, &in_pass, &mut rng, 0.0).with_python(python);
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
            let graph = Graph::default();
            let in_pass = HashSet::default();
            let mut rng = 1u64;
            let mut host = PassHost::new(&wb, &graph, &in_pass, &mut rng, 0.0).with_python(python);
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
                calc.graph.insert(k, Node { areas, dynamic: false, expr: None, legacy: None });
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
        let put = |wb: &mut Workbook, at: String, text: String| {
            let at = CellRef::parse(&at).unwrap();
            wb.sheet_mut(0).unwrap().cells.set(at, Cell::formula(Formula::new(&text)));
        };
        // A1 reads A2, ..., A64 (the 64th formula deep) reads a wide range of formulas.
        for r in 1..64 {
            put(&mut wb, format!("A{r}"), format!("=A{}+1", r + 1));
        }
        put(&mut wb, "A64".to_string(), format!("=SUM(B1:B{WIDTH})"));
        for r in 1..=WIDTH {
            put(&mut wb, format!("B{r}"), format!("={r}*2"));
        }
        let mut calc = Calc::new();
        calc.rebuild(&wb);
        let in_pass: HashSet<Key> = calc.graph.nodes.keys().copied().collect();
        let mut rng = 1u64;
        let mut host = PassHost::new(&wb, &calc.graph, &in_pass, &mut rng, 0.0);
        host.calculate((0, CellRef::parse("A1").unwrap()));
        let total = (WIDTH * (WIDTH + 1)) as f64;
        assert_eq!(host.results.get(&(0, CellRef::parse("A1").unwrap())), Some(&Value::Number(total + 63.0)));
        assert!(host.cycles.is_empty());
        assert!(host.suspensions <= 3, "{} suspensions", host.suspensions);
    }

    /// For tests of `PassHost::visit_range`, which can't be reached from outside this module: the
    /// values it hands over for `range` while the formulas in `pending` (cell, formula) have not been
    /// calculated yet, or `None` when it declines the block.
    pub(crate) fn probe_visit_range(wb: &Workbook, pending: &[(&str, &str)], range: RangeRef) -> Option<Vec<Value>> {
        let mut calc = Calc::new();
        calc.rebuild(wb);
        let in_pass: HashSet<Key> = pending.iter().filter_map(|(at, _)| CellRef::parse(at).map(|c| (0, c))).collect();

        // A cell in `pending` is calculated the first time something reads it, which is the state
        // of a real pass partway through; `visit_range` has to cope with the formulas it reads
        // being calculated under it.
        let mut rng = 1u64;
        let mut host = PassHost::new(wb, &calc.graph, &in_pass, &mut rng, 0.0);

        let mut seen = Vec::new();
        host.visit_range(0, range, &mut |v| {
            seen.push(v.clone());
            true
        })
        .then_some(seen)
    }

    #[allow(clippy::type_complexity)]
    fn snapshot(wb: &Workbook) -> (Vec<(usize, u32, u32, Value)>, Vec<(usize, CellRef, Value)>) {
        let mut cells = Vec::new();
        let mut spill_vals = Vec::new();
        for (si, sheet) in wb.sheets.iter().enumerate() {
            for (c, _cell) in sheet.cells.iter() {
                cells.push((si, c.row, c.col, sheet.value(c)));
            }
            for (c, v) in &sheet.spill {
                spill_vals.push((si, *c, v.clone()));
            }
        }
        cells.sort_by_key(|(s, r, c, _)| (*s, *r, *c));
        spill_vals.sort_by_key(|(s, c, _)| (*s, c.row, c.col));
        (cells, spill_vals)
    }

    #[test]
    fn serial_and_parallel_paths_agree_on_a_mixed_workbook() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(10.0)));
            for r in 0..520 {
                sh.cells.set(CellRef::new(r, 2), Cell::formula(Formula::new(&format!("=$Z$1+{r}"))));
            }
            for r in 0..520 {
                let row = r + 1;
                for c in 4..10 {
                    sh.cells.set(CellRef::new(r, c), Cell::value(Value::Number(f64::from(r + 1))));
                }
                sh.cells.set(CellRef::new(r, 10), Cell::formula(Formula::new(&format!("=SUM(E{row}:J{row})+$Z$1"))));
            }
            sh.cells.set(CellRef::parse("A1").unwrap(), Cell::formula(Formula::new("=SEQUENCE(5)")));
            sh.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=SUM(A2:A5)")));
            sh.cells.set(CellRef::parse("F1").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"A4\")")));
            sh.cells.set(CellRef::parse("F2").unwrap(), Cell::formula(Formula::new("=OFFSET(A1,3,0)")));
            sh.cells.set(CellRef::parse("D1").unwrap(), Cell::value(Value::Number(5.0)));
            sh.cells.set(CellRef::parse("D2").unwrap(), Cell::formula(Formula::new("=D1*2")));
            wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Sheet2")));
            let sh2 = wb.sheet_mut(1).unwrap();
            sh2.cells.set(CellRef::parse("A1").unwrap(), Cell::formula(Formula::new("=Sheet1!D2+3")));
            sh2.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=A1+Sheet1!B1")));
        }
        let mut one = Workbook::new();
        build(&mut one);
        one.calc.multi_threaded = false;
        let mut calc_one = Calc::new();
        calc_one.recalc_all(&mut one);

        let mut eight = Workbook::new();
        build(&mut eight);
        eight.calc.multi_threaded = true;
        eight.calc.threads = 4;
        let mut calc_eight = Calc::new();
        calc_eight.recalc_all(&mut eight);

        assert_eq!(snapshot(&one), snapshot(&eight));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc_eight) > 1, "expected worker threads, got {:?}", calc_eight.last_formula_thread);
        let sh = eight.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("A1").unwrap()), Value::Number(1.0));
        assert_eq!(sh.value(CellRef::parse("A5").unwrap()), Value::Number(5.0));
        assert_eq!(sh.value(CellRef::parse("B1").unwrap()), Value::Number(14.0));
        assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::Number(4.0));
        assert_eq!(sh.value(CellRef::parse("F2").unwrap()), Value::Number(4.0));
        assert_eq!(eight.sheet(1).unwrap().value(CellRef::parse("A1").unwrap()), Value::Number(13.0));
        assert_eq!(eight.sheet(1).unwrap().value(CellRef::parse("B1").unwrap()), Value::Number(27.0));

        let c1 = CellRef::parse("C1").unwrap();
        one.sheet_mut(0).unwrap().cells.set(c1, Cell::value(Value::Number(50.0)));
        eight.sheet_mut(0).unwrap().cells.set(c1, Cell::value(Value::Number(50.0)));
        let key = (0, c1);
        calc_one.cells_changed(&mut one, &[key]);
        calc_eight.cells_changed(&mut eight, &[key]);
        assert_eq!(snapshot(&one), snapshot(&eight));
    }

    const VLOOKUP_IF_FORMULA: &str = r#"=IF(VLOOKUP(Data!$A$1,Data!$B$1:$C$2,2,FALSE)="alpha","yes"&Data!$A$1,"no")"#;

    fn build_chain_workbook(wb: &mut Workbook) {
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::new(0, 0), Cell::value(Value::Number(1.0)));
        sh.cells.set(CellRef::new(0, 1), Cell::formula(Formula::new("=A1+1")));
        for r in 1..200 {
            sh.cells.set(CellRef::new(r, 1), Cell::formula(Formula::new(&format!("=B{r}+1"))));
        }
    }

    fn build_vlookup_workbook(wb: &mut Workbook) {
        wb.sheet_mut(0).unwrap().name = "Data".into();
        {
            let data = wb.sheet_mut(0).unwrap();
            data.cells.set(CellRef::new(0, 0), Cell::value(Value::Number(2.0)));
            data.cells.set(CellRef::new(0, 1), Cell::value(Value::Number(1.0)));
            data.cells.set(CellRef::new(0, 2), Cell::value(Value::text("alpha")));
            data.cells.set(CellRef::new(1, 1), Cell::value(Value::Number(2.0)));
            data.cells.set(CellRef::new(1, 2), Cell::value(Value::text("beta")));
        }
        wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Calc")));
        let calc = wb.sheet_mut(1).unwrap();
        for r in 0..520 {
            calc.cells.set(CellRef::new(r, 0), Cell::formula(Formula::new(VLOOKUP_IF_FORMULA)));
        }
    }

    #[test]
    fn serial_and_parallel_paths_agree_on_chain_and_vlookup_workbooks() {
        let mut chain_one = Workbook::new();
        build_chain_workbook(&mut chain_one);
        chain_one.calc.multi_threaded = false;
        let mut calc_chain_one = Calc::new();
        calc_chain_one.recalc_all(&mut chain_one);

        let mut chain_eight = Workbook::new();
        build_chain_workbook(&mut chain_eight);
        chain_eight.calc.multi_threaded = true;
        chain_eight.calc.threads = 0;
        let mut calc_chain_eight = Calc::new();
        calc_chain_eight.recalc_all(&mut chain_eight);
        assert_eq!(snapshot(&chain_one), snapshot(&chain_eight));

        let a1 = (0, CellRef::new(0, 0));
        chain_one.sheet_mut(0).unwrap().cells.set(a1.1, Cell::value(Value::Number(3.0)));
        chain_eight.sheet_mut(0).unwrap().cells.set(a1.1, Cell::value(Value::Number(3.0)));
        calc_chain_one.cells_changed(&mut chain_one, &[a1]);
        calc_chain_eight.cells_changed(&mut chain_eight, &[a1]);
        assert_eq!(snapshot(&chain_one), snapshot(&chain_eight));
        let last = CellRef::new(199, 1);
        assert_eq!(chain_one.sheet(0).unwrap().value(last), Value::Number(203.0));
        assert_eq!(chain_eight.sheet(0).unwrap().value(last), Value::Number(203.0));

        let mut lookup_one = Workbook::new();
        build_vlookup_workbook(&mut lookup_one);
        lookup_one.calc.multi_threaded = false;
        let mut calc_lookup_one = Calc::new();
        calc_lookup_one.recalc_all(&mut lookup_one);

        let mut lookup_eight = Workbook::new();
        build_vlookup_workbook(&mut lookup_eight);
        lookup_eight.calc.multi_threaded = true;
        lookup_eight.calc.threads = 4;
        let mut calc_lookup_eight = Calc::new();
        calc_lookup_eight.recalc_all(&mut lookup_eight);
        assert_eq!(snapshot(&lookup_one), snapshot(&lookup_eight));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc_lookup_eight) > 1, "expected worker threads, got {:?}", calc_lookup_eight.last_formula_thread);
        let sample = CellRef::new(0, 0);
        assert_eq!(lookup_one.sheet(1).unwrap().value(sample), Value::text("no"));
        assert_eq!(lookup_eight.sheet(1).unwrap().value(sample), Value::text("no"));

        let data_a1 = (0, CellRef::new(0, 0));
        lookup_one.sheet_mut(0).unwrap().cells.set(data_a1.1, Cell::value(Value::Number(1.0)));
        lookup_eight.sheet_mut(0).unwrap().cells.set(data_a1.1, Cell::value(Value::Number(1.0)));
        calc_lookup_one.cells_changed(&mut lookup_one, &[data_a1]);
        calc_lookup_eight.cells_changed(&mut lookup_eight, &[data_a1]);
        assert_eq!(snapshot(&lookup_one), snapshot(&lookup_eight));
        assert_eq!(lookup_one.sheet(1).unwrap().value(sample), Value::text("yes1"));
        assert_eq!(lookup_eight.sheet(1).unwrap().value(sample), Value::text("yes1"));
    }

    fn fill_parallel_stress(wb: &mut Workbook) {
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(10.0)));
        for r in 0..520 {
            sh.cells.set(CellRef::new(r, 1), Cell::formula(Formula::new(&format!("=$Z$1+{r}"))));
        }
        sh.cells.set(CellRef::parse("A1").unwrap(), Cell::formula(Formula::new("=SEQUENCE(5)")));
        sh.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=SUM(A2:A5)")));
        sh.cells.set(CellRef::parse("F1").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"A4\")")));
        sh.cells.set(CellRef::parse("F2").unwrap(), Cell::formula(Formula::new("=OFFSET(A1,3,0)")));
        sh.cells.set(CellRef::parse("D1").unwrap(), Cell::value(Value::Number(5.0)));
        sh.cells.set(CellRef::parse("D2").unwrap(), Cell::formula(Formula::new("=D1*2")));
        wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Sheet2")));
        let sh2 = wb.sheet_mut(1).unwrap();
        sh2.cells.set(CellRef::parse("A1").unwrap(), Cell::formula(Formula::new("=Sheet1!D2+3")));
        sh2.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=A1+Sheet1!B1")));
    }

    fn distinct_thread_count(calc: &Calc) -> usize {
        let mut seen = HashSet::default();
        for id in calc.last_formula_thread.values() {
            seen.insert(*id);
        }
        seen.len()
    }

    #[test]
    fn parallel_level_records_multiple_threads() {
        let caller = std::thread::current().id();
        let mut wb_off = Workbook::new();
        fill_parallel_stress(&mut wb_off);
        wb_off.calc.multi_threaded = false;
        let mut calc_off = Calc::new();
        calc_off.recalc_all(&mut wb_off);

        let mut wb = Workbook::new();
        fill_parallel_stress(&mut wb);
        wb.calc.multi_threaded = true;
        // An explicit count, so a one-CPU runner still puts the level on workers.
        wb.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);

        assert_eq!(snapshot(&wb_off), snapshot(&wb));
        let sh = wb.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("A1").unwrap()), Value::Number(1.0));
        assert_eq!(sh.value(CellRef::parse("A5").unwrap()), Value::Number(5.0));
        assert_eq!(sh.value(CellRef::parse("B1").unwrap()), Value::Number(14.0));
        assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::Number(4.0));
        assert_eq!(sh.value(CellRef::parse("F2").unwrap()), Value::Number(4.0));
        assert_eq!(wb.sheet(1).unwrap().value(CellRef::parse("A1").unwrap()), Value::Number(13.0));
        assert_eq!(wb.sheet(1).unwrap().value(CellRef::parse("B1").unwrap()), Value::Number(27.0));

        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        assert!(calc_off.last_formula_thread.values().all(|id| *id == caller));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_level_of_512_does_not_spawn_one_chunk_per_handful() {
        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(1.0)));
        for r in 0..512 {
            sh.cells.set(CellRef::new(r, 1), Cell::formula(Formula::new(&format!("=$Z$1+{r}"))));
        }
        wb.calc.multi_threaded = true;
        wb.calc.threads = 64;
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);
        let n = distinct_thread_count(&calc);
        assert!(n > 1, "expected more than one worker, got {n}");
        assert!(n < 64, "spawned one chunk per handful ({n} threads)");
        assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(0, 1)), Value::Number(1.0));
        assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(511, 1)), Value::Number(512.0));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn thread_count_respects_workbook_settings() {
        let off = gridcraft_model::CalcSettings { multi_threaded: false, ..Default::default() };
        assert_eq!(super::thread_count(&off), 1);
        let manual = gridcraft_model::CalcSettings { threads: 3, ..Default::default() };
        assert_eq!(super::thread_count(&manual), 3);
        let every = gridcraft_model::CalcSettings { threads: 0, ..Default::default() };
        let expected = std::thread::available_parallelism().map(|p| p.get()).unwrap_or(1).clamp(1, 64);
        assert_eq!(super::thread_count(&every), expected);
        let capped = gridcraft_model::CalcSettings { threads: 1000, ..Default::default() };
        assert_eq!(super::thread_count(&capped), 64);
    }

    #[test]
    #[cfg(target_arch = "wasm32")]
    fn thread_count_is_one_on_wasm() {
        assert_eq!(super::thread_count(&gridcraft_model::CalcSettings::default()), 1);
    }

    #[test]
    fn random_formulas_evaluate_on_the_calling_thread() {
        let caller = std::thread::current().id();
        let mut wb = Workbook::new();
        fill_parallel_stress(&mut wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::new(520, 1), Cell::formula(Formula::new("=RAND()")));
        sh.cells.set(CellRef::new(521, 1), Cell::formula(Formula::new("=RANDBETWEEN(1,2)")));
        sh.cells.set(CellRef::new(522, 1), Cell::formula(Formula::new("=RANDARRAY(1,1)")));
        wb.calc.multi_threaded = true;
        wb.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);
        for key in [(0, CellRef::new(520, 1)), (0, CellRef::new(521, 1)), (0, CellRef::new(522, 1))] {
            assert_eq!(calc.last_formula_thread.get(&key), Some(&caller));
        }
        let worker_key = (0, CellRef::new(400, 1));
        assert_ne!(calc.last_formula_thread.get(&worker_key), Some(&caller));
    }

    #[test]
    fn iterative_recalc_stays_on_one_thread() {
        let caller = std::thread::current().id();
        let mut wb = Workbook::new();
        fill_parallel_stress(&mut wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::parse("C1").unwrap(), Cell::formula(Formula::new("=C2+1")));
        sh.cells.set(CellRef::parse("C2").unwrap(), Cell::formula(Formula::new("=C1+1")));
        wb.calc.iterative = true;
        wb.calc.multi_threaded = true;
        wb.calc.threads = 0;
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);
        assert!(calc.last_formula_thread.values().all(|id| *id == caller));
    }

    #[test]
    fn indirect_to_rand_and_later_level_match_serial_recalc() {
        let caller = std::thread::current().id();
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(10.0)));
            for r in 0..520 {
                sh.cells.set(CellRef::new(r, 1), Cell::formula(Formula::new(&format!("=$Z$1+{r}"))));
            }
            sh.cells.set(CellRef::parse("H1").unwrap(), Cell::formula(Formula::new("=RAND()")));
            sh.cells.set(CellRef::parse("I1").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"H1\")")));
            sh.cells.set(CellRef::parse("F1").unwrap(), Cell::formula(Formula::new("=$Z$1+1")));
            sh.cells.set(CellRef::parse("F2").unwrap(), Cell::formula(Formula::new("=F1*2")));
            sh.cells.set(CellRef::parse("G1").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"F2\")")));
            sh.cells.set(CellRef::parse("J1").unwrap(), Cell::formula(Formula::new("=OFFSET(F1,1,0)")));
        }
        let mut serial_wb = Workbook::new();
        build(&mut serial_wb);
        serial_wb.calc.multi_threaded = false;
        let mut serial_calc = Calc::new();
        serial_calc.recalc_all(&mut serial_wb);

        let mut parallel_wb = Workbook::new();
        build(&mut parallel_wb);
        parallel_wb.calc.multi_threaded = true;
        parallel_wb.calc.threads = 4;
        let mut parallel_calc = Calc::new();
        parallel_calc.recalc_all(&mut parallel_wb);

        assert_eq!(snapshot(&serial_wb), snapshot(&parallel_wb));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&parallel_calc) > 1, "expected worker threads, got {:?}", parallel_calc.last_formula_thread);
        let sh = parallel_wb.sheet(0).unwrap();
        let h1 = sh.value(CellRef::parse("H1").unwrap());
        let i1 = sh.value(CellRef::parse("I1").unwrap());
        let f2 = sh.value(CellRef::parse("F2").unwrap());
        let g1 = sh.value(CellRef::parse("G1").unwrap());
        assert_eq!(i1, h1);
        assert_ne!(i1, Value::Number(0.0));
        assert_eq!(g1, f2);
        assert_eq!(sh.value(CellRef::parse("J1").unwrap()), f2);
        let i1_key = (0, CellRef::parse("I1").unwrap());
        let g1_key = (0, CellRef::parse("G1").unwrap());
        let j1_key = (0, CellRef::parse("J1").unwrap());
        assert_eq!(parallel_calc.last_formula_thread.get(&i1_key), Some(&caller));
        assert_eq!(parallel_calc.last_formula_thread.get(&g1_key), Some(&caller));
        assert_eq!(parallel_calc.last_formula_thread.get(&j1_key), Some(&caller));
    }

    #[test]
    fn indirect_after_parallel_warm_up_finishes_on_main_thread() {
        let caller = std::thread::current().id();
        let mut wb = Workbook::new();
        fill_parallel_stress(&mut wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::parse("D600").unwrap(), Cell::formula(Formula::new("=$Z$1+5")));
        sh.cells.set(CellRef::parse("A600").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"D600\")+1")));
        wb.calc.multi_threaded = true;
        wb.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);
        let indirect = (0, CellRef::parse("A600").unwrap());
        assert_eq!(calc.last_formula_thread.get(&indirect), Some(&caller));
        let worker_key = (0, CellRef::new(200, 1));
        assert_ne!(calc.last_formula_thread.get(&worker_key), Some(&caller));
    }

    #[test]
    fn parallel_level_snaps_and_lays_out_like_the_caller() {
        const ULP: f64 = f64::EPSILON;
        fn build(wb: &mut Workbook) {
            use gridcraft_model::python::{PyCode, PyOutput};
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::new(0, 0), Cell::value(Value::Number(1.0)));
            sh.cells.set(CellRef::new(0, 1), Cell::value(Value::Number(-(1.0 + ULP))));
            sh.cells.set(CellRef::new(0, 2), Cell::value(Value::Number(1.0 + ULP)));
            let formulas = ["=A1+B1", "=(A1+B1)", "=SUM(A1,B1)", "=SUM(A1:B1)", "=SUM(A1,B1,0)", "=AVERAGE(A1:B1)", "=COUNT(A1:B1)", "=A1-C1"];
            for (row, f) in formulas.iter().enumerate() {
                sh.cells.set(CellRef::new(row as u32, 3), Cell::formula(Formula::new(f)));
            }
            for row in formulas.len()..520 {
                sh.cells.set(CellRef::new(row as u32, 3), Cell::formula(Formula::new("=A1*2")));
            }
            let anchor = CellRef::new(0, 26);
            sh.tables.push(gridcraft_model::Table {
                id: 1,
                name: "Table1".into(),
                range: RangeRef::new(anchor, anchor),
                header_row: false,
                totals_row: false,
                columns: vec![],
                style: String::new(),
                banded_rows: false,
                banded_cols: false,
                first_col: false,
                last_col: false,
                filter_button: false,
                filter: vec![],
                table_type: None,
                connection_id: None,
                query_table: None,
            });
            sh.cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1)")));
            let mut py = Cell::value(Value::Number(1.0));
            py.py = Some(std::sync::Arc::new(PyCode {
                output: Some(PyOutput { value: Value::Number(9.0), type_name: "int".into(), preview: String::new(), convertible: true }),
                ..PyCode::new("9")
            }));
            sh.cells.set(CellRef::new(0, 25), py);
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);
        assert_eq!(snapshot(&serial), snapshot(&parallel));

        let residue = 1.0 - (1.0 + ULP);
        let sh = parallel.sheet(0).unwrap();
        let at = |row: u32| sh.value(CellRef::new(row, 3));
        assert_eq!(at(0), Value::Number(0.0));
        assert_eq!(at(1), Value::Number(residue));
        assert_eq!(at(2), Value::Number(0.0));
        assert_eq!(at(3), Value::Number(0.0));
        assert_eq!(at(4), Value::Number(residue));
        assert_eq!(at(5), Value::Number(residue / 2.0));
        assert_eq!(at(6), Value::Number(2.0));
        assert_eq!(at(7), Value::Number(0.0));
        assert_eq!(at(100), Value::Number(2.0));
        assert_eq!(sh.value(CellRef::new(0, 26)), Value::Number(1.0));
        assert_eq!(sh.value(CellRef::new(0, 25)), Value::Number(9.0));

        let caller = std::thread::current().id();
        assert!(distinct_thread_count(&calc) > 1);
        assert_ne!(calc.last_formula_thread.get(&(0, CellRef::new(0, 3))), Some(&caller));
        assert_ne!(calc.last_formula_thread.get(&(0, CellRef::new(2, 3))), Some(&caller));
        assert_ne!(calc.last_formula_thread.get(&(0, CellRef::new(0, 26))), Some(&caller));
        assert_eq!(calc.last_formula_thread.get(&(0, CellRef::new(0, 25))), Some(&caller));
    }

    /// Spills produced on workers stay visible to a formula in a later level.
    #[test]
    fn parallel_worker_spills_are_visible_to_a_later_level() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            for row in 0..520 {
                sh.cells.set(CellRef::new(row, 0), Cell::formula(Formula::new("=SEQUENCE(1,2,1,1)")));
            }
            // Depends on A1, so it is a later level, and reads the spill in B1 rather than the anchor.
            sh.cells.set(CellRef::parse("C1").unwrap(), Cell::formula(Formula::new("=B1+(A1-A1)")));
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        assert_eq!(parallel.sheet(0).unwrap().value(CellRef::parse("B1").unwrap()), Value::Number(2.0));
        assert_eq!(parallel.sheet(0).unwrap().value(CellRef::parse("C1").unwrap()), Value::Number(2.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// Workers round to the cell format when precision-as-displayed is on, including inside a spill.
    #[test]
    fn parallel_precision_as_displayed_matches_the_caller() {
        fn build(wb: &mut Workbook) {
            let id = wb.styles.intern(gridcraft_model::Style { num_fmt: gridcraft_model::NumFmt::new("0.00"), ..Default::default() });
            let sh = wb.sheet_mut(0).unwrap();
            for row in 0..520 {
                let at = CellRef::new(row, 0);
                sh.cells.set(at, Cell::formula(Formula::new("=1/3")));
                sh.set_style(at, id);
            }
            let anchor = CellRef::parse("D1").unwrap();
            sh.cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,2,1/3,1/3)")));
            sh.set_style(anchor, id);
            sh.set_style(CellRef::parse("E1").unwrap(), id);
            // Later level: depends on the anchor D1 and reads the spilled cell E1.
            sh.cells.set(CellRef::parse("F1").unwrap(), Cell::formula(Formula::new("=E1+D1*0")));
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.precision_as_displayed = true;
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.precision_as_displayed = true;
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
        let sh = parallel.sheet(0).unwrap();
        // `=1/3` and the anchor display as 0.33. SEQUENCE steps by 1/3, so the spilled cell is
        // 2/3 and displays as 0.67. The later formula reads that spilled cell.
        assert_eq!(sh.value(CellRef::new(0, 0)), Value::Number(0.33));
        assert_ne!(sh.value(CellRef::new(0, 0)), Value::Number(1.0 / 3.0));
        assert_eq!(sh.value(CellRef::parse("D1").unwrap()), Value::Number(0.33));
        assert_eq!(sh.value(CellRef::parse("E1").unwrap()), Value::Number(0.67));
        assert_ne!(sh.value(CellRef::parse("E1").unwrap()), Value::Number(2.0 / 3.0));
        assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::Number(0.67));
    }

    /// Past the edge budget the whole dirty set is calculated on demand, and a short chain under
    /// the default budget still has levels.
    #[test]
    fn levels_over_budget_leave_the_whole_set_for_on_demand_calc() {
        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        sh.cells.set(CellRef::parse("A1").unwrap(), Cell::value(Value::Number(1.0)));
        sh.cells.set(CellRef::parse("A2").unwrap(), Cell::formula(Formula::new("=A1")));
        sh.cells.set(CellRef::parse("A3").unwrap(), Cell::formula(Formula::new("=A2")));
        let mut calc = Calc::new();
        calc.rebuild(&wb);
        let mut dirty: Vec<Key> = calc.graph.nodes.keys().copied().collect();
        dirty.sort_by_key(|(s, c)| (*s, c.row, c.col));

        let tight = calc.graph.levels_with_budget(&dirty, 0);
        assert!(tight.levels().next().is_none());
        let mut rest: Vec<Key> = tight.rest().to_vec();
        rest.sort_by_key(|(s, c)| (*s, c.row, c.col));
        assert_eq!(rest, dirty);

        let normal = calc.graph.levels(&dirty);
        assert!(normal.levels().next().is_some());
        assert!(normal.rest().is_empty());
    }

    /// A panic inside a worker chunk does not unwind `thread::scope`. The level is recalculated
    /// on the caller and matches a single-threaded run.
    #[test]
    fn parallel_worker_panic_falls_back_to_the_caller() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                super::parallel::test_panic_at(None);
            }
        }
        let _reset = Reset;

        // High rows, so the process-wide guard does not trip another test's worker.
        const ROW: u32 = 400_000;
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            for row in 0..520 {
                sh.cells.set(CellRef::new(ROW + row, 0), Cell::formula(Formula::new("=1+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        // An explicit count, so a one-CPU runner still puts the chunk on a worker.
        parallel.calc.threads = 2;
        super::parallel::test_panic_at(Some((0, CellRef::new(ROW + 10, 0))));
        Calc::new().recalc_all(&mut parallel);

        #[cfg(not(target_arch = "wasm32"))]
        assert!(super::parallel::WORKER_PANIC_HIT.load(std::sync::atomic::Ordering::Relaxed), "the worker never reached the panic");
        assert_eq!(snapshot(&serial), snapshot(&parallel));
        assert_eq!(parallel.sheet(0).unwrap().value(CellRef::new(ROW, 0)), Value::Number(2.0));
    }

    /// A legacy array is fitted to its range before each cell is rounded to the format it shows.
    #[test]
    fn parallel_legacy_precision_matches_the_caller() {
        fn build(wb: &mut Workbook) {
            let id = wb.styles.intern(gridcraft_model::Style { num_fmt: gridcraft_model::NumFmt::new("0.00"), ..Default::default() });
            let sh = wb.sheet_mut(0).unwrap();
            for row in 0..520 {
                sh.cells.set(CellRef::new(row, 0), Cell::formula(Formula::new("=1")));
            }
            let mut formula = Formula::new("=1/3");
            formula.array = Some(RangeRef::new(CellRef::parse("D1").unwrap(), CellRef::parse("E1").unwrap()));
            let anchor = CellRef::parse("D1").unwrap();
            sh.cells.set(anchor, Cell::formula(formula));
            sh.set_style(anchor, id);
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.precision_as_displayed = true;
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.precision_as_displayed = true;
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        Calc::new().recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("D1").unwrap()), Value::Number(0.33));
        assert_eq!(sh.value(CellRef::parse("E1").unwrap()), Value::Number(1.0 / 3.0));
    }

    /// `RAND` inside a computed criterion is drawn once per record, on the caller.
    #[test]
    fn parallel_rand_criterion_matches_the_caller() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("A1").unwrap(), Cell::value(Value::text("v")));
            for (row, n) in [10.0, 20.0, 30.0, 40.0].into_iter().enumerate() {
                sh.cells.set(CellRef::new(1 + row as u32, 0), Cell::value(Value::Number(n)));
            }
            sh.cells.set(CellRef::parse("C1").unwrap(), Cell::value(Value::text("Formula")));
            sh.cells.set(CellRef::parse("C2").unwrap(), Cell::formula(Formula::new("=RAND()<0.5")));
            sh.cells.set(CellRef::parse("E1").unwrap(), Cell::formula(Formula::new("=DSUM(A1:A5,\"v\",C1:C2)")));
            for col in 0..520 {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=C2*0+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let caller = std::thread::current().id();
            let dsum = (0, CellRef::parse("E1").unwrap());
            assert_eq!(calc.last_formula_thread.get(&dsum), Some(&caller));
            assert_ne!(calc.last_formula_thread.get(&(0, CellRef::new(10, 0))), Some(&caller));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// A flat `SUM` over a used range past the work limit is `#CALC!`, as on the caller.
    #[test]
    fn parallel_flat_sum_respects_the_work_limit() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("XFD20000").unwrap(), Cell::value(Value::Number(1.0)));
            for col in 0..520 {
                sh.cells.set(CellRef::new(20000, col), Cell::formula(Formula::new("=SUM(A1:XFD20000)")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        Calc::new().recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        assert_eq!(parallel.sheet(0).unwrap().value(CellRef::new(20000, 0)), Value::Error(gridcraft_core::CellError::Calc));
    }

    /// Each hop reads only the previous spill's tail, and the chain is longer than the eight
    /// write-back rounds. One parallel recalculation must match a single thread.
    #[test]
    fn parallel_spill_tail_chain_matches_the_caller() {
        const ROWS: u32 = 520;
        // A, C, E, … Q: nine anchors, eight tails between them.
        const HOPS: u32 = 9;
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            for row in 0..ROWS {
                for hop in 0..HOPS {
                    let col = hop * 2;
                    let formula = if hop == 0 {
                        "=SEQUENCE(1,2,1,1)".to_string()
                    } else {
                        let tail = CellRef::new(row, col - 1).a1();
                        format!("=SEQUENCE(1,2,{tail}+1)")
                    };
                    sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new(&formula)));
                }
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        Calc::new().recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        // Hop k anchors at 1+2k. Q is hop 8, so Q1 is 17 (a stale chain stops at 15).
        assert_eq!(sh.value(CellRef::parse("Q1").unwrap()), Value::Number(17.0));
        assert_eq!(sh.value(CellRef::parse("R1").unwrap()), Value::Number(18.0));
        assert_eq!(sh.value(CellRef::new(ROWS - 1, 16)), Value::Number(17.0));
    }

    /// A flat `SUM` over a dirty Python cell reads the kept result, not the value still stored.
    #[test]
    fn parallel_flat_sum_reads_the_python_result() {
        fn build(wb: &mut Workbook) {
            use gridcraft_model::python::{PyCode, PyOutput};
            let sh = wb.sheet_mut(0).unwrap();
            let mut py = Cell::value(Value::Number(1.0));
            py.py = Some(std::sync::Arc::new(PyCode {
                output: Some(PyOutput { value: Value::Number(9.0), type_name: "int".into(), preview: String::new(), convertible: true }),
                ..PyCode::new("9")
            }));
            sh.cells.set(CellRef::parse("A1").unwrap(), py);
            for col in 0..520 {
                sh.cells.set(CellRef::new(2, col), Cell::formula(Formula::new("=SUM(A1:A1)")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        Calc::new().recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("A1").unwrap()), Value::Number(9.0));
        assert_eq!(sh.value(CellRef::new(2, 0)), Value::Number(9.0));
        assert_ne!(sh.value(CellRef::new(2, 0)), Value::Number(1.0));
    }

    /// A computed criterion shifts onto a caller-thread formula in the same level. The worker
    /// defers; the caller calculates that formula on demand instead of reading the stored value.
    #[test]
    fn parallel_dsum_defers_an_unresolved_caller_formula() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("A1").unwrap(), Cell::value(Value::text("v")));
            sh.cells.set(CellRef::parse("A2").unwrap(), Cell::value(Value::Number(10.0)));
            sh.cells.set(CellRef::parse("A3").unwrap(), Cell::value(Value::Number(20.0)));
            sh.cells.set(CellRef::parse("C1").unwrap(), Cell::value(Value::text("Formula")));
            sh.cells.set(CellRef::parse("C2").unwrap(), Cell::formula(Formula::new("=H2>0")));
            sh.cells.set(CellRef::parse("H2").unwrap(), Cell::value(Value::Number(0.0)));
            sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(1.0)));
            // Dynamic, so it stays on the caller, and it depends on C2, so it shares DSUM's level.
            sh.cells.set(CellRef::parse("H3").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"Z1\")+(C2*0)")));
            sh.cells.set(CellRef::parse("E1").unwrap(), Cell::formula(Formula::new("=DSUM(A1:A3,\"v\",C1:C2)")));
            for col in 0..520 {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=C2*0+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 2;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("H3").unwrap()), Value::Number(1.0));
        assert_eq!(sh.value(CellRef::parse("E1").unwrap()), Value::Number(20.0));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let caller = std::thread::current().id();
            assert_eq!(calc.last_formula_thread.get(&(0, CellRef::parse("E1").unwrap())), Some(&caller));
            assert_eq!(calc.last_formula_thread.get(&(0, CellRef::parse("H3").unwrap())), Some(&caller));
            assert_ne!(calc.last_formula_thread.get(&(0, CellRef::new(10, 0))), Some(&caller));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// A parallel spill becomes a scalar once the host fills the cell the `IF` tests. The tail
    /// reader and an `INDIRECT` of that tail must both drop the old spilled value.
    #[test]
    fn parallel_scalar_replaces_a_spill_tail() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(1.0)));
            sh.cells.set(CellRef::parse("D1").unwrap(), Cell::formula(Formula::new("=RANDARRAY(1,2)")));
            sh.cells.set(CellRef::parse("F1").unwrap(), Cell::formula(Formula::new("=IF(E1=\"\",SEQUENCE(1,2),7)")));
            sh.cells.set(CellRef::parse("H1").unwrap(), Cell::formula(Formula::new("=G1")));
            sh.cells.set(CellRef::parse("I1").unwrap(), Cell::formula(Formula::new("=INDIRECT(\"G1\")")));
            for r in 0..520 {
                sh.cells.set(CellRef::new(r, 1), Cell::formula(Formula::new(&format!("=$Z$1+{r}"))));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::Number(7.0));
        assert_eq!(sh.value(CellRef::parse("H1").unwrap()), Value::Number(0.0));
        assert_eq!(sh.value(CellRef::parse("I1").unwrap()), Value::Number(0.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// Nine host anchors alternate with parallel spills. Each host anchor names the previous
    /// tail through `INDIRECT`, so the last anchor has to be recalculated after that tail is.
    #[test]
    fn parallel_indirect_spill_chain_matches_the_caller() {
        const ROWS: u32 = 520;
        const HOSTS: u32 = 9;
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            // Row 0 holds the seed. The anchors are 1×2 spills, so a chain on row 0 would cover Z1.
            sh.cells.set(CellRef::parse("Z1").unwrap(), Cell::value(Value::Number(1.0)));
            for row in 1..=ROWS {
                for host in 0..HOSTS {
                    let col = host * 4;
                    let formula = if host == 0 {
                        "=SEQUENCE(1,2,INDIRECT(\"Z1\"),1)".to_string()
                    } else {
                        let tail = CellRef::new(row, col - 1).a1();
                        format!("=SEQUENCE(1,2,{tail}+INDIRECT(\"Z1\"),0)")
                    };
                    sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new(&formula)));
                    if host + 1 < HOSTS {
                        let prev = CellRef::new(row, col + 1).a1();
                        let pcol = col + 2;
                        sh.cells.set(CellRef::new(row, pcol), Cell::formula(Formula::new(&format!("=SEQUENCE(1,2,{prev}+1,1)"))));
                    }
                }
                // No spill and no rescan, so the worker that calculated it stays in the log.
                sh.cells.set(CellRef::new(row, 40), Cell::formula(Formula::new("=1+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let ninth = CellRef::new(1, (HOSTS - 1) * 4);
        // Z1=1, then each parallel tail feeds the next host: the ninth anchor is 26.
        assert_eq!(serial.sheet(0).unwrap().value(ninth), Value::Number(26.0));
        assert_eq!(parallel.sheet(0).unwrap().value(ninth), Value::Number(26.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// `DSUM` criteria shift onto `H3`, which depends on `B3` and is a later level than `E1`.
    #[test]
    fn parallel_dsum_reads_a_later_level() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("A1").unwrap(), Cell::value(Value::text("v")));
            sh.cells.set(CellRef::parse("A2").unwrap(), Cell::value(Value::Number(10.0)));
            sh.cells.set(CellRef::parse("A3").unwrap(), Cell::value(Value::Number(20.0)));
            sh.cells.set(CellRef::parse("C1").unwrap(), Cell::value(Value::text("Formula")));
            sh.cells.set(CellRef::parse("C2").unwrap(), Cell::formula(Formula::new("=H2>0")));
            sh.cells.set(CellRef::parse("H2").unwrap(), Cell::value(Value::Number(0.0)));
            sh.cells.set(CellRef::parse("B1").unwrap(), Cell::value(Value::Number(1.0)));
            sh.cells.set(CellRef::parse("B2").unwrap(), Cell::formula(Formula::new("=B1+1")));
            sh.cells.set(CellRef::parse("B3").unwrap(), Cell::formula(Formula::new("=B2+1")));
            sh.cells.set(CellRef::parse("H3").unwrap(), Cell::formula(Formula::new("=B3+10")));
            sh.cells.set(CellRef::parse("E1").unwrap(), Cell::formula(Formula::new("=DSUM(A1:A3,\"v\",C1:C2)")));
            for col in 0..520 {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=C2*0+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        // B1=1, B2=2, B3=3, so H3 is 13. The shifted criterion keeps A3.
        assert_eq!(sh.value(CellRef::parse("H3").unwrap()), Value::Number(13.0));
        assert_eq!(sh.value(CellRef::parse("E1").unwrap()), Value::Number(20.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// An earlier `RAND` in the level draws before a deferred `DSUM` that redraws its criterion.
    #[test]
    fn parallel_rand_draws_before_a_deferred_dsum() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("A1").unwrap(), Cell::value(Value::text("v")));
            sh.cells.set(CellRef::parse("A2").unwrap(), Cell::value(Value::Number(10.0)));
            sh.cells.set(CellRef::parse("A3").unwrap(), Cell::value(Value::Number(20.0)));
            sh.cells.set(CellRef::parse("A4").unwrap(), Cell::value(Value::Number(30.0)));
            sh.cells.set(CellRef::parse("A5").unwrap(), Cell::value(Value::Number(40.0)));
            sh.cells.set(CellRef::parse("C1").unwrap(), Cell::value(Value::text("Formula")));
            sh.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=1+1")));
            sh.cells.set(CellRef::parse("C2").unwrap(), Cell::formula(Formula::new("=RAND()<0.5")));
            sh.cells.set(CellRef::parse("D1").unwrap(), Cell::formula(Formula::new("=B1+RAND()")));
            sh.cells.set(CellRef::parse("E1").unwrap(), Cell::formula(Formula::new("=DSUM(A1:A5,\"v\",C1:C2)")));
            for col in 0..520 {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=C2*0+1")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// `COUNT` over a used range past the work limit is the stored count, not `#CALC!`.
    #[test]
    fn parallel_flat_count_over_a_wide_range_matches_the_caller() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("XFD20000").unwrap(), Cell::value(Value::Number(1.0)));
            for col in 0..520 {
                sh.cells.set(CellRef::new(20000, col), Cell::formula(Formula::new("=COUNT(A1:XFD20000)")));
            }
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        assert_eq!(parallel.sheet(0).unwrap().value(CellRef::new(20000, 0)), Value::Number(1.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// Two spills from a short earlier level overlap at B2 (3 from B1, 101 from A2). A later
    /// level reads that cell and a sum of the overlap. The later anchor wins the pass read.
    #[test]
    fn parallel_overlapping_spills_keep_the_later_anchor() {
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            sh.cells.set(CellRef::parse("B1").unwrap(), Cell::formula(Formula::new("=SEQUENCE(3,2,1,1)")));
            sh.cells.set(CellRef::parse("A2").unwrap(), Cell::formula(Formula::new("=SEQUENCE(2,2,100,1)")));
            for col in 0..520 {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=B2+(B1-B1)")));
            }
            sh.cells.set(CellRef::parse("A12").unwrap(), Cell::formula(Formula::new("=SUM(B2:B3)+(B1-B1)")));
        }
        let mut serial = Workbook::new();
        build(&mut serial);
        serial.calc.multi_threaded = false;
        Calc::new().recalc_all(&mut serial);

        let mut parallel = Workbook::new();
        build(&mut parallel);
        parallel.calc.multi_threaded = true;
        parallel.calc.threads = 4;
        let mut calc = Calc::new();
        calc.recalc_all(&mut parallel);

        assert_eq!(snapshot(&serial), snapshot(&parallel));
        let sh = parallel.sheet(0).unwrap();
        // A pass read of the overlap keeps the later anchor (101 from A2, not 3 from B1).
        // The sheet then keeps the earlier spill, so the cell that remains is B1's 3, and the
        // sum of what's left in B2:B3 is 3+5. Both paths have to agree on that.
        assert_eq!(serial.sheet(0).unwrap().value(CellRef::parse("B2").unwrap()), Value::Number(3.0));
        assert_eq!(sh.value(CellRef::parse("B2").unwrap()), Value::Number(3.0));
        assert_eq!(sh.value(CellRef::new(10, 0)), Value::Number(3.0));
        assert_eq!(sh.value(CellRef::parse("A12").unwrap()), Value::Number(8.0));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }

    /// A number typed over a spill, with that spill entry left on the map (manual calculation
    /// has not laid the array out again). One thread and several threads both keep the typed
    /// number. The worker used to read the leftover spill instead.
    #[test]
    fn parallel_sum_keeps_a_number_typed_over_a_spill() {
        const LEVEL: u32 = 512;
        const TYPED: f64 = 99.0;
        const LEFTOVER: f64 = 10.0;
        const BESIDE: f64 = 20.0;
        fn build(wb: &mut Workbook) {
            let sh = wb.sheet_mut(0).unwrap();
            let b1 = CellRef::parse("B1").unwrap();
            let b2 = CellRef::parse("B2").unwrap();
            sh.spill.insert(b1, Value::Number(LEFTOVER));
            sh.spill.insert(b2, Value::Number(BESIDE));
            // The type-over stores a number and does not clear the spill entry under it.
            sh.cells.set(b1, Cell::value(Value::Number(TYPED)));
            // An empty stored cell still shows the spill beside the typed number.
            sh.cells.set(b2, Cell::styled(Value::Empty, StyleId(1)));
            for col in 0..LEVEL {
                sh.cells.set(CellRef::new(10, col), Cell::formula(Formula::new("=SUM(B1:B2)")));
            }
        }
        fn pass(threads: u32) -> (Workbook, Calc) {
            let mut wb = Workbook::new();
            build(&mut wb);
            wb.calc.multi_threaded = true;
            wb.calc.threads = threads;
            let mut calc = Calc::new();
            calc.rebuild(&wb);
            calc.cells_changed(&mut wb, &[(0, CellRef::parse("B1").unwrap())]);
            (wb, calc)
        }
        let (serial, _) = pass(1);
        let (parallel, calc) = pass(4);
        let at = CellRef::new(10, 0);
        let sum = |wb: &Workbook| wb.sheet(0).unwrap().value(at);
        let kept = Value::Number(TYPED + BESIDE);
        assert_eq!(sum(&serial), kept, "one thread drops the leftover spill");
        assert_eq!(sum(&parallel), kept, "several threads drop the leftover spill");
        assert_ne!(sum(&parallel), Value::Number(LEFTOVER + BESIDE));
        assert_eq!(snapshot(&serial), snapshot(&parallel));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(distinct_thread_count(&calc) > 1, "expected worker threads, got {:?}", calc.last_formula_thread);
        #[cfg(target_arch = "wasm32")]
        let _ = calc;
    }
}
