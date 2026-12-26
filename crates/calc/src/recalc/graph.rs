use super::RangeRef;
use crate::eval::Area;
use gridcraft_core::CellRef;
use std::collections::BTreeSet;
use std::hash::{BuildHasherDefault, Hasher};

/// A fast, non-cryptographic hasher for cell keys (FxHash-style multiply-rotate).
#[derive(Default, Clone, Copy)]
pub struct FxHasher(u64);

impl Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(*b as u64);
        }
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
}

pub(super) type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<FxHasher>>;

pub(super) type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<FxHasher>>;

pub type Key = (usize, CellRef);

#[derive(Clone, Debug, Default)]
pub(super) struct Node {
    pub(super) areas: Vec<Area>,
    pub(super) dynamic: bool,
    /// Areas the formula read at runtime in its most recent evaluation, recorded for a dynamic
    /// formula, whose reads are only known while evaluating (INDIRECT, OFFSET, ...). They index
    /// dependents like the static `areas`, so the settling freeze in `run` can tell an anchor
    /// fed through a runtime read from a head. The record is replaced at every evaluation, so
    /// a formula whose target moved leaves no stale edge behind.
    pub(super) runtime: Vec<Area>,
    /// Bounds of the reads one evaluation made past the runtime record's bound, one per
    /// sheet, drawn from the coordinates of those reads (see `RuntimeRecord::wide`). They
    /// index dependents like `runtime` does — a change inside a bound still schedules the
    /// formula — but a bound overstates what the formula read, so the settling freeze's
    /// reachability never takes one as evidence for an edge (see `Graph::edge_is_exact`).
    pub(super) runtime_wide: Vec<Area>,
}

/// One dynamic formula's runtime record from its latest evaluation (see `Node::runtime`
/// and `Node::runtime_wide`): the areas it read, up to the record's bound, and the
/// per-sheet bounds of the reads past it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RuntimeRecord {
    pub(super) areas: Vec<Area>,
    pub(super) wide: Vec<Area>,
}

/// Ranges wider than this many columns go to the per-sheet wide index instead of per-column ones.
const WIDE: u32 = 64;

/// Insertions an [`Intervals`] keeps aside (scanned by every query) before merging them in.
const PENDING: usize = 32;

/// Row intervals `[r0, r1]`, each with a payload, answering "which intervals overlap rows
/// `a..=b`?" in O(log n + k).
///
/// The intervals are sorted by start with an implicit segment tree of their largest end, so a query
/// only descends into subtrees that hold a match. Removals mark entries dead (re-inserting one
/// revives it); insertions wait in a small sorted set. [`Intervals::settle`] merges them and drops
/// dead entries once either grows, so mutations cost O(log n) amortised.
#[derive(Clone, Debug)]
pub(super) struct Intervals<T> {
    /// Sorted, without duplicates.
    items: Vec<(u32, u32, T)>,
    dead: Vec<bool>,
    dead_count: usize,
    /// Segment tree over `items`: node `i` has children `2i` and `2i + 1`, leaves start at
    /// `max_end.len() / 2`. Each node holds the largest end below it (dead entries included).
    max_end: Vec<u32>,
    /// Inserted since the last merge.
    pending: BTreeSet<(u32, u32, T)>,
}

impl<T> Default for Intervals<T> {
    fn default() -> Self {
        Intervals { items: Vec::new(), dead: Vec::new(), dead_count: 0, max_end: Vec::new(), pending: BTreeSet::new() }
    }
}

impl<T: Copy + Ord> Intervals<T> {
    pub(super) fn is_empty(&self) -> bool {
        self.items.len() == self.dead_count && self.pending.is_empty()
    }

    pub(super) fn insert(&mut self, r0: u32, r1: u32, t: T) {
        let it = (r0, r1, t);
        if let Ok(i) = self.items.binary_search(&it) {
            if let Some(d) = self.dead.get_mut(i)
                && *d
            {
                *d = false;
                self.dead_count -= 1;
            }
            return;
        }
        self.pending.insert(it);
    }

    pub(super) fn remove(&mut self, r0: u32, r1: u32, t: T) {
        let it = (r0, r1, t);
        if let Ok(i) = self.items.binary_search(&it) {
            if let Some(d) = self.dead.get_mut(i)
                && !*d
            {
                *d = true;
                self.dead_count += 1;
            }
            return;
        }
        self.pending.remove(&it);
    }

    /// Merges pending insertions and drops dead entries when there are enough of them.
    pub(super) fn settle(&mut self) {
        if self.pending.len() <= PENDING && self.dead_count <= (self.items.len() / 2).max(PENDING) {
            return;
        }
        let mut all: Vec<(u32, u32, T)> = Vec::with_capacity(self.items.len() - self.dead_count + self.pending.len());
        all.extend(self.items.iter().zip(&self.dead).filter(|(_, d)| !**d).map(|(it, _)| *it));
        all.extend(std::mem::take(&mut self.pending));
        // Two sorted runs: the stable sort merges them in linear time.
        all.sort();
        all.dedup();
        let size = all.len().next_power_of_two();
        let mut max_end = vec![0; 2 * size];
        if let Some(leaves) = max_end.get_mut(size..) {
            for (slot, it) in leaves.iter_mut().zip(&all) {
                *slot = it.1;
            }
        }
        for i in (1..size).rev() {
            let m = max_end.get(2 * i).copied().unwrap_or(0).max(max_end.get(2 * i + 1).copied().unwrap_or(0));
            if let Some(slot) = max_end.get_mut(i) {
                *slot = m;
            }
        }
        self.dead = vec![false; all.len()];
        self.dead_count = 0;
        self.items = all;
        self.max_end = max_end;
    }

    /// Calls `f` for every interval overlapping rows `a..=b` (`r0 <= b && r1 >= a`). Returns the
    /// number of tree nodes visited.
    pub(super) fn query(&self, a: u32, b: u32, f: &mut dyn FnMut(&T)) -> usize {
        for it in &self.pending {
            if it.0 <= b && it.1 >= a {
                f(&it.2);
            }
        }
        // Entries before `p` start at or before row `b`.
        let p = self.items.partition_point(|it| it.0 <= b);
        if p == 0 {
            return 0;
        }
        self.walk(1, 0, self.max_end.len() / 2, p, a, f)
    }

    /// [`Intervals::query`] that skips entries an earlier call with the same `taken` already
    /// took (and whole subtrees of them), so that a series of queries lists each interval once in
    /// all. `f` answers whether it took the entry; one it declines is offered again later.
    /// `taken` belongs to this index as it is now and holds the generation stamps of one
    /// [`Taken`]; a slot not stamped `generation` is untaken. Pending insertions (a few at
    /// most after [`Intervals::settle`]) are offered every time.
    pub(super) fn query_untaken(&self, a: u32, b: u32, taken: &mut Vec<u32>, generation: u32, f: &mut dyn FnMut(&T) -> bool) {
        for it in &self.pending {
            if it.0 <= b && it.1 >= a {
                f(&it.2);
            }
        }
        let p = self.items.partition_point(|it| it.0 <= b);
        if p == 0 {
            return;
        }
        if taken.len() != self.max_end.len() {
            *taken = vec![0; self.max_end.len()];
        }
        self.walk_untaken(1, 0, self.max_end.len() / 2, p, a, taken, generation, f);
    }

    /// Returns whether everything under `node` has now been reported (or is dead).
    #[allow(clippy::too_many_arguments)]
    fn walk_untaken(
        &self,
        node: usize,
        lo: usize,
        hi: usize,
        p: usize,
        a: u32,
        taken: &mut [u32],
        generation: u32,
        f: &mut dyn FnMut(&T) -> bool,
    ) -> bool {
        if taken.get(node).is_none_or(|s| *s == generation) {
            return true;
        }
        if lo >= p || self.max_end.get(node).is_none_or(|m| *m < a) {
            return false;
        }
        let done = if hi - lo <= 1 {
            match (self.items.get(lo), self.dead.get(lo)) {
                (Some(it), Some(false)) if it.1 >= a => f(&it.2),
                (Some(_), Some(true)) => true,
                _ => false,
            }
        } else {
            let mid = lo + (hi - lo) / 2;
            let left = self.walk_untaken(2 * node, lo, mid, p, a, taken, generation, f);
            let right = self.walk_untaken(2 * node + 1, mid, hi, p, a, taken, generation, f);
            left && right
        };
        if done && let Some(slot) = taken.get_mut(node) {
            *slot = generation;
        }
        done
    }

    fn walk(&self, node: usize, lo: usize, hi: usize, p: usize, a: u32, f: &mut dyn FnMut(&T)) -> usize {
        if lo >= p || self.max_end.get(node).is_none_or(|m| *m < a) {
            return 1;
        }
        if hi - lo <= 1 {
            if let (Some(it), Some(false)) = (self.items.get(lo), self.dead.get(lo))
                && it.1 >= a
            {
                f(&it.2);
            }
            return 1;
        }
        let mid = lo + (hi - lo) / 2;
        1 + self.walk(2 * node, lo, mid, p, a, f) + self.walk(2 * node + 1, mid, hi, p, a, f)
    }
}

/// Range-index entries one dependency walk has already listed (see [`Graph::dependents_untaken`]).
///
/// The flags are generation stamps, not booleans: a slot holds the generation of the
/// walk that took it, and a slot stamped by an older generation reads as untaken.
/// [`Taken::reset`] therefore starts a new generation instead of clearing every flag
/// in every buffer — the buffers are sized by the largest range index a walk has met,
/// so clearing them per walk made the reset's cost grow with the square of the
/// range-reading formulas on the sheet (see the range-reader scaling test). The
/// buffers keep their sizes for reuse; the stamps cost four bytes a slot where the
/// booleans cost one.
pub(super) struct Taken {
    cols: HashMap<(usize, u32), Vec<u32>>,
    wide: HashMap<usize, Vec<u32>>,
    generation: u32,
}

impl Default for Taken {
    fn default() -> Self {
        // Generation 0 is no generation: fresh buffers are zeroed, so the first
        // generation is 1.
        Taken { cols: HashMap::default(), wide: HashMap::default(), generation: 1 }
    }
}

impl Taken {
    /// Forgets what earlier calls listed, keeping the flag buffers sized for
    /// reuse. As for the calls themselves, the graph must be the one the
    /// flags were taken against.
    pub(super) fn reset(&mut self) {
        self.generation += 1;
        if self.generation == u32::MAX {
            // The stamps have run out (four billion walks on one scratch): clear the
            // buffers and start the generations over, so a stamp can never alias the
            // live generation.
            for flags in self.cols.values_mut().chain(self.wide.values_mut()) {
                flags.iter_mut().for_each(|f| *f = 0);
            }
            self.generation = 1;
        }
        // A generation bump clears no flag; the probe is told, so its count stays
        // comparable with the clearing reset this replaced.
        #[cfg(test)]
        super::reach_probe_note_flags(0);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub(super) nodes: HashMap<Key, Node>,
    /// single cell → dependents
    cell_deps: HashMap<Key, HashSet<Key>>,
    /// (sheet, col) → row intervals of the ranges (up to `WIDE` columns) that cover the column
    col_deps: HashMap<(usize, u32), Intervals<Key>>,
    /// sheet → row intervals of wider ranges, with their columns: (first, last, dependent)
    wide_deps: HashMap<usize, Intervals<(u32, u32, Key)>>,
    pub(super) dynamic: HashSet<Key>,
    /// Range indexes changed since the last [`Graph::settle`].
    unsettled_cols: HashSet<(usize, u32)>,
    unsettled_wide: HashSet<usize>,
}

/// A formula's precedents split by shape: single cells, column intervals and wide ranges.
type Entries = (Vec<Key>, Vec<(usize, u32, u32, u32)>, Vec<(usize, RangeRef)>);

impl Graph {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Index entries of a formula's precedents, without duplicates: single cells, column
    /// intervals and wide ranges.
    fn entries(areas: &[Area]) -> Entries {
        let (mut cells, mut cols, mut wide) = (Vec::new(), Vec::new(), Vec::new());
        for a in areas {
            if a.range.is_single() {
                cells.push((a.sheet, a.range.start));
            } else if a.range.width() > WIDE {
                wide.push((a.sheet, a.range));
            } else {
                for c in a.range.start.col..=a.range.end.col {
                    cols.push((a.sheet, c, a.range.start.row, a.range.end.row));
                }
            }
        }
        cells.sort_unstable();
        cells.dedup();
        cols.sort_unstable();
        cols.dedup();
        wide.sort_unstable_by_key(|(s, r)| (*s, r.start, r.end));
        wide.dedup();
        (cells, cols, wide)
    }

    /// Index entries of a formula's precedents, the static areas and the runtime record
    /// together, without duplicates.
    fn entries_of(node: &Node) -> Entries {
        if node.runtime.is_empty() && node.runtime_wide.is_empty() {
            return Self::entries(&node.areas);
        }
        let mut all = node.areas.clone();
        all.extend_from_slice(&node.runtime);
        all.extend_from_slice(&node.runtime_wide);
        Self::entries(&all)
    }

    /// Adds a formula's precedent footprint to the reverse indexes for `k`.
    fn index(&mut self, k: Key, entries: &Entries) {
        let (cells, cols, wide) = entries;
        for c in cells {
            self.cell_deps.entry(*c).or_default().insert(k);
        }
        for (s, c, r0, r1) in cols {
            self.col_deps.entry((*s, *c)).or_default().insert(*r0, *r1, k);
            self.unsettled_cols.insert((*s, *c));
        }
        for (s, r) in wide {
            self.wide_deps.entry(*s).or_default().insert(r.start.row, r.end.row, (r.start.col, r.end.col, k));
            self.unsettled_wide.insert(*s);
        }
    }

    /// Removes a formula's precedent footprint from the reverse indexes for `k`.
    fn unindex(&mut self, k: Key, entries: &Entries) {
        let (cells, cols, wide) = entries;
        for c in cells {
            if let Some(v) = self.cell_deps.get_mut(c) {
                v.remove(&k);
                if v.is_empty() {
                    self.cell_deps.remove(c);
                }
            }
        }
        for (s, c, r0, r1) in cols {
            if let Some(v) = self.col_deps.get_mut(&(*s, *c)) {
                v.remove(*r0, *r1, k);
                self.unsettled_cols.insert((*s, *c));
            }
        }
        for (s, r) in wide {
            if let Some(v) = self.wide_deps.get_mut(s) {
                v.remove(r.start.row, r.end.row, (r.start.col, r.end.col, k));
                self.unsettled_wide.insert(*s);
            }
        }
    }

    pub(super) fn insert(&mut self, k: Key, node: Node) {
        self.remove(k);
        self.index(k, &Self::entries_of(&node));
        if node.dynamic {
            self.dynamic.insert(k);
        }
        self.nodes.insert(k, node);
    }

    pub(super) fn remove(&mut self, k: Key) {
        let Some(old) = self.nodes.remove(&k) else { return };
        self.unindex(k, &Self::entries_of(&old));
        self.dynamic.remove(&k);
    }

    /// Replaces the record of what formula `k` read at runtime in its most recent
    /// evaluation (see [`Node::runtime`]): the reverse indexes lose the old record and
    /// gain the new one, so a formula whose dynamic target moved keeps no edge to what
    /// it read before. A formula outside the graph, or a record that didn't change,
    /// costs nothing.
    pub(super) fn set_runtime(&mut self, k: Key, record: RuntimeRecord) {
        let Some(mut node) = self.nodes.remove(&k) else { return };
        if node.runtime != record.areas || node.runtime_wide != record.wide {
            self.unindex(k, &Self::entries_of(&node));
            node.runtime = record.areas;
            node.runtime_wide = record.wide;
            self.index(k, &Self::entries_of(&node));
        }
        self.nodes.insert(k, node);
    }

    /// Whether the edge from cell `c` of `sheet` to the formula at `k` rests on the
    /// formula's own areas — its static ones or its runtime record's — and not only on
    /// a wide runtime bound. The settling freeze's reachability asks this of every edge
    /// it follows: a bound overstates what a formula read, so it must never be the
    /// evidence that a change loops back to its anchor. A formula with no wide bound
    /// passes without a scan.
    pub(super) fn edge_is_exact(&self, k: Key, sheet: usize, c: CellRef) -> bool {
        let Some(n) = self.nodes.get(&k) else { return false };
        n.runtime_wide.is_empty() || n.areas.iter().chain(&n.runtime).any(|a| a.sheet == sheet && a.range.contains(c))
    }

    /// As `edge_is_exact`, for an edge from any cell of `range`.
    pub(super) fn edge_is_exact_for_range(&self, k: Key, sheet: usize, range: RangeRef) -> bool {
        let Some(n) = self.nodes.get(&k) else { return false };
        n.runtime_wide.is_empty() || n.areas.iter().chain(&n.runtime).any(|a| a.sheet == sheet && a.range.intersects(&range))
    }

    /// Tidies the range indexes changed by `insert`/`remove`/`set_runtime` (queries stay correct
    /// just slower).
    pub(super) fn settle(&mut self) {
        for key in std::mem::take(&mut self.unsettled_cols) {
            if let Some(v) = self.col_deps.get_mut(&key) {
                v.settle();
                if v.is_empty() {
                    self.col_deps.remove(&key);
                }
            }
        }
        for key in std::mem::take(&mut self.unsettled_wide) {
            if let Some(v) = self.wide_deps.get_mut(&key) {
                v.settle();
                if v.is_empty() {
                    self.wide_deps.remove(&key);
                }
            }
        }
    }

    /// Whether the formula at `k` is evaluated on every recalc (its references aren't known
    /// statically: INDIRECT, OFFSET, tables, unresolvable names). The tests read it.
    #[cfg(test)]
    pub(crate) fn is_dynamic(&self, k: Key) -> bool {
        self.dynamic.contains(&k)
    }
    /// Formulas that read cell `c` of `sheet`.
    pub fn dependents(&self, sheet: usize, c: CellRef, out: &mut Vec<Key>) {
        if let Some(v) = self.cell_deps.get(&(sheet, c)) {
            out.extend(v.iter().copied());
        }
        if let Some(v) = self.col_deps.get(&(sheet, c.col)) {
            v.query(c.row, c.row, &mut |k| out.push(*k));
        }
        if let Some(v) = self.wide_deps.get(&sheet) {
            v.query(c.row, c.row, &mut |(c0, c1, k)| {
                if *c0 <= c.col && c.col <= *c1 {
                    out.push(*k);
                }
            });
        }
    }

    /// [`Graph::dependents`] leaving out the formulas whose range reads an earlier call with the
    /// same `taken` already listed. A walk over many changed cells that a few broad ranges cover
    /// then lists those formulas once, instead of once per cell (which squared the work). The
    /// graph must not change while `taken` is in use.
    pub(super) fn dependents_untaken(&self, sheet: usize, c: CellRef, taken: &mut Taken, out: &mut Vec<Key>) {
        let generation = taken.generation;
        if let Some(v) = self.cell_deps.get(&(sheet, c)) {
            out.extend(v.iter().copied());
        }
        if let Some(v) = self.col_deps.get(&(sheet, c.col)) {
            v.query_untaken(c.row, c.row, taken.cols.entry((sheet, c.col)).or_default(), generation, &mut |k| {
                out.push(*k);
                true
            });
        }
        if let Some(v) = self.wide_deps.get(&sheet) {
            // A wide entry is taken once it covers the cell's column too.
            v.query_untaken(c.row, c.row, taken.wide.entry(sheet).or_default(), generation, &mut |(c0, c1, k)| {
                let hit = *c0 <= c.col && c.col <= *c1;
                if hit {
                    out.push(*k);
                }
                hit
            });
        }
    }

    /// Formulas that read any cell of `range` (a formula can be listed more than once).
    pub fn dependents_of_range(&self, sheet: usize, range: RangeRef, out: &mut Vec<Key>) {
        if range.count() <= 4096 {
            for c in range.iter() {
                if let Some(v) = self.cell_deps.get(&(sheet, c)) {
                    out.extend(v.iter().copied());
                }
            }
        } else {
            for ((s, c), v) in &self.cell_deps {
                if *s == sheet && range.contains(*c) {
                    out.extend(v.iter().copied());
                }
            }
        }
        let (r0, r1) = (range.start.row, range.end.row);
        if (range.width() as usize) <= self.col_deps.len() {
            for col in range.start.col..=range.end.col {
                if let Some(v) = self.col_deps.get(&(sheet, col)) {
                    v.query(r0, r1, &mut |k| out.push(*k));
                }
            }
        } else {
            for ((s, col), v) in &self.col_deps {
                if *s == sheet && range.start.col <= *col && *col <= range.end.col {
                    v.query(r0, r1, &mut |k| out.push(*k));
                }
            }
        }
        if let Some(v) = self.wide_deps.get(&sheet) {
            v.query(r0, r1, &mut |(c0, c1, k)| {
                if *c0 <= range.end.col && range.start.col <= *c1 {
                    out.push(*k);
                }
            });
        }
    }

    /// Precedent areas of a formula cell (for Trace Precedents).
    pub fn precedents_of(&self, k: Key) -> Vec<Area> {
        self.nodes.get(&k).map(|n| n.areas.clone()).unwrap_or_default()
    }
}
