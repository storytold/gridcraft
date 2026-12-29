//! Parent-child functions.
//!
//! `PATH` walks a parent-child hierarchy: starting at the current row's ID it follows the parent
//! column to the top and returns the IDs joined with `|`, top first. `PATHLENGTH`, `PATHCONTAINS`
//! and `PATHITEM` are plain path-string operations handled by the core evaluator's scalar switch.
//! `PATHITEMREVERSE` is the mirror image of `PATHITEM`: it indexes the delimited path from the
//! last item, so position 1 is the current item and position 2 its immediate parent. A position
//! below 1 or past the end of the path is BLANK, exactly like an out-of-range `PATHITEM`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::*;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "PATH" => Some(path(ev, name, args, ctx)),
        "PATHITEMREVERSE" => Some(item_reverse(ev, name, args, ctx)),
        _ => None,
    }
}

pub(crate) fn call_table(_ev: &Evaluator<'_>, _name: &str, _args: &[BoundExpr], _ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    None
}

/// The hierarchy separator of the parent-child functions.
const SEPARATOR: char = '|';

/// `PATH ( <ID_ColumnName>, <Parent_ColumnName> )`.
///
/// The two arguments are column references of one table. Starting from the current row's ID, the
/// parent column is followed to the top of the hierarchy and the IDs are joined with `|`, top
/// first. A blank ID is BLANK and a blank parent ends the chain. Following the catalog contract,
/// an ID containing the separator, an ID with two different parents, a parent that is not an ID,
/// and a cycle are all errors.
fn path(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let (id_table, id_column) = column_argument(ev, name, args, ctx, 0)?;
    let (parent_table, parent_column) = column_argument(ev, name, args, ctx, 1)?;
    if id_table != parent_table {
        return Err(EvalError::new(format!("{name} needs two columns of the same table")));
    }
    let id = ev.column_value(id_table, id_column, ctx)?;
    if id.is_blank() {
        return Ok(Scalar::Blank);
    }
    if id.to_text().contains(SEPARATOR) {
        return Err(EvalError::new(format!("{name} ID `{}` contains the hierarchy separator", id.to_text())));
    }
    let table = ev.model().tables.get(id_table).ok_or_else(|| EvalError::new(format!("{name} table is out of range")))?;
    // The catalog requires both columns to share a data type (integer or text). Check the
    // declared column types here so a mismatched pair is rejected even when every parent is
    // BLANK and the value-level check below would not fire.
    match (declared_hierarchy_type(table, id_column), declared_hierarchy_type(table, parent_column)) {
        (HierarchyType::Unsupported, _) | (_, HierarchyType::Unsupported) => {
            return Err(EvalError::new(format!("{name} columns must be declared text or an integer")));
        }
        (HierarchyType::Integer, HierarchyType::Text) => {
            return Err(EvalError::new(format!("{name} parent column must be an integer like the ID")));
        }
        (HierarchyType::Text, HierarchyType::Integer) => {
            return Err(EvalError::new(format!("{name} parent column must be a text like the ID")));
        }
        _ => {}
    }

    // The parent map and its validation depend only on the hierarchy columns, so one evaluation
    // builds them once: `ADDCOLUMNS(Sales, "Path", PATH(...))` would otherwise rescan the whole
    // hierarchy for every row. The evaluation-scoped scratch cache holds every hierarchy the
    // running calculation uses (dropped by the evaluator's public entry points), and the retained
    // cache reuses maps across evaluations while staying within `MAX_PARENT_ENTRIES` IDs. Both
    // hand out `Arc` copies, so a lookup never clones the map itself.
    let columns = (id_table, id_column, parent_column);
    let scratch = ev.parent_scratch_for_thread();
    let retained: ParentCache =
        ev.memoized(PARENT_RETAINED_TAG, || Arc::new(Mutex::new(VecDeque::new())), |cache| Ok::<ParentCache, EvalError>(Arc::clone(cache)))?;
    let parents: Arc<ParentMap> = parent_map_for(&scratch, &retained, MAX_PARENT_SCRATCH_ENTRIES, MAX_PARENT_ENTRIES, columns, |limit| {
        build_parent_map(name, table, id_column, parent_column, limit).map(Arc::new)
    })?;

    // Hierarchy identity follows the model's text collation: a filter spelling `"ROOT"` names the
    // same row as stored `"root"`. The map keeps each stored ID's spelling for the path output.
    let cycles = {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(cycles) = guard.cycles.get(&columns) {
            Some(Arc::clone(cycles))
        } else if guard.walk_only.contains(&columns) || (guard.cycles_dropped.contains(&columns) && guard.reconstruction_budget == 0) {
            // The map is still cached and the classification cannot be recomputed (the allowance
            // is spent, or the hierarchy's map fills the parking limit so no classification can be
            // kept beside it): let the per-row chain walk below detect a cycle without
            // reclassifying the whole hierarchy, and record only the nodes it proves to reach one.
            None
        } else {
            if guard.cycles_dropped.contains(&columns) {
                guard.reconstruction_budget -= 1;
                guard.reconstructions = guard.reconstructions.saturating_add(1);
                guard.cycles_dropped.remove(&columns);
            }
            let computed = Arc::new(hierarchy_cycles(&parents));
            guard.cycles.insert(columns, Arc::clone(&computed));
            Some(computed)
        }
    };
    let start = hierarchy_key(&id);
    let mut current = start.clone();
    let mut seen: BTreeSet<ScalarKey> = BTreeSet::new();
    let mut chain: Vec<Scalar> = Vec::new();
    let reaches_cycle = loop {
        if cycles.as_ref().is_some_and(|cycles| cycles.contains(&current)) {
            break true;
        }
        let Some((spelling, parent)) = parents.get(&current) else {
            let shown = if chain.is_empty() { id.to_text() } else { current.to_scalar().to_text() };
            return Err(EvalError::new(format!("{name} ID `{shown}` is not part of the hierarchy")));
        };
        if !seen.insert(current.clone()) {
            break true;
        }
        chain.push(spelling.clone());
        if matches!(parent, ScalarKey::Blank) {
            break false;
        }
        current = parent.clone();
    };
    if reaches_cycle {
        // Release this handle first, so extending the cached set does not copy it on every call.
        drop(cycles);
        // Only a walk without a full classification has nodes to add: remembering them stops the
        // next row from following the same cycle again.
        if !seen.is_empty() {
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            Arc::make_mut(guard.cycles.entry(columns).or_default()).extend(seen);
        }
        let spelling = parents.get(&start).map(|(spelling, _)| spelling.clone()).unwrap_or_else(|| id.clone());
        return Err(EvalError::new(format!("{name} hierarchy has a cycle at `{}`", spelling.to_text())));
    }
    chain.reverse();
    Ok(Scalar::String(chain.iter().map(Scalar::to_dax_text).collect::<Vec<_>>().join(&SEPARATOR.to_string())))
}

/// The hierarchy identity of an ID or parent: text folds under the model collation while integers
/// and BLANK keep their exact identity.
fn hierarchy_key(value: &Scalar) -> ScalarKey {
    match value {
        Scalar::String(_) => crate::value::folded_key(&ScalarKey::from(value)),
        other => ScalarKey::from(other),
    }
}

/// The parent map of one hierarchy, validated once per evaluation: one parent per ID, no ID with
/// two different parents, and every parent itself an ID of the hierarchy.
/// The caches keep the validation outcome, not only successful maps: a hierarchy with a bad
/// parent fails once and every later row returns the same error instead of rebuilding the map.
type ParentMap = BTreeMap<ScalarKey, (Scalar, ScalarKey)>;
type ParentOutcome = Result<Arc<ParentMap>, EvalError>;
pub(crate) type ParentKey = (usize, usize, usize);
/// A build failure keeps the budget refusal separate from validation text, so a validation
/// message that happens to quote model values can never select the recovery path.
enum ParentBuildError {
    Budget,
    Other(EvalError),
}

impl From<EvalError> for ParentBuildError {
    fn from(error: EvalError) -> Self {
        ParentBuildError::Other(error)
    }
}
/// The retained hierarchies in insertion order, so the oldest one is the first to go.
type ParentEntries = VecDeque<(ParentKey, ParentOutcome)>;
type ParentCache = Arc<Mutex<ParentEntries>>;
/// The hierarchies used by the running evaluation, in least-recently-used order. The evaluator's
/// public entry points clear this slot on entry and exit, so a map never outlives the calculation
/// that built it; the ordered cache bounds its total memory separately from cell/row counts.
type ParentScratchEntries = VecDeque<(ParentKey, ParentOutcome)>;
#[derive(Default)]
pub(crate) struct ParentScratchCache {
    /// The measure whose state is currently loaded in `entries` and the classifications, so a
    /// cell for another measure can park it before evaluating instead of inheriting its maps.
    active_measure: Option<String>,
    entries: ParentScratchEntries,
    /// Nodes whose parent chain reaches a cycle: classified once per hierarchy, or, when a
    /// dropped classification can no longer be recomputed, collected from the per-row walks.
    cycles: BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>,
    /// Retained parent maps whose cycle classification was dropped by parking; the next lookup
    /// must charge a reconstruction before recomputing the classification.
    cycles_dropped: BTreeSet<ParentKey>,
    /// Dropped classifications whose hierarchy map fills the parking limit: a later cell answers
    /// them with the per-row walk instead of charging the render-wide reconstruction allowance
    /// for a classification that parking drops again.
    walk_only: BTreeSet<ParentKey>,
    /// Hierarchies refused by the scratch budget in this evaluation, so an `IFERROR`-caught
    /// refusal is returned again instead of rebuilding the rejected map on every row.
    refused: BTreeSet<ParentKey>,
    /// Hierarchies whose validation failure could not be cached because the failure cache was
    /// full. Remembering them stops the next iterator row from rebuilding the same failure.
    capacity_refused: BTreeSet<ParentKey>,
    /// Number of PATH budget refusals returned by this scratch cache, including refusals caught
    /// by `IFERROR`/`ISERROR`. Renderers compare this counter around one evaluation to detect a
    /// masked refusal without being fooled by refusals remembered from an earlier cell.
    pub(crate) refusal_hits: u64,
    /// Successful scratch entries served during the current render attempt, used to verify that
    /// a saved intrinsic refusal matches the working set this cell actually requested.
    entry_hits: BTreeSet<ParentKey>,
    /// Distinct hierarchy keys touched in first-touch order during the current attempt; a saved
    /// intrinsic refusal is reusable only for a cell that requests the same order.
    touched: BTreeSet<ParentKey>,
    touch_order: Vec<ParentKey>,
    /// Cold hierarchy builds performed during the current attempt (including refused builds).
    builds: u64,
    /// Successful map keys dropped from a parked state that still need reconstruction.
    dropped: BTreeSet<ParentKey>,
    /// Remaining reconstruction builds allowed by the render-wide work bound for this cell.
    reconstruction_budget: usize,
    /// Reconstruction builds performed during the current attempt.
    reconstructions: u64,
}

/// A movable snapshot of one thread's PATH scratch cache, used by the render helper to keep a
/// handled intrinsic refusal's cached maps and remembered refusals across cells without letting
/// them interfere with other measures.
#[derive(Clone, Default)]
pub(crate) struct ParentScratchState {
    entries: ParentScratchEntries,
    refused: BTreeSet<ParentKey>,
    capacity_refused: BTreeSet<ParentKey>,
    refusal_hits: u64,
    dropped: BTreeSet<ParentKey>,
    cycles: BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>,
    cycles_dropped: BTreeSet<ParentKey>,
    walk_only: BTreeSet<ParentKey>,
}

impl ParentScratchState {
    /// The ID weight of the hierarchy maps parked in this state.
    pub(crate) fn weight(&self) -> usize {
        self.entries.iter().map(|(_, outcome)| outcome_weight(outcome)).sum::<usize>()
            + self.cycles.values().map(|cycles| cycles.len()).sum::<usize>()
    }

    /// Releases successful map entries (including oversized first maps) while keeping the
    /// zero-weight validation outcomes and remembered refusals, so a parked state always fits
    /// the aggregate budget without losing the information that prevents repeated refused builds.
    pub(crate) fn drop_maps(&mut self) {
        let mut dropped = Vec::new();
        self.entries.retain(|(key, outcome)| {
            if outcome_weight(outcome) == 0 {
                true
            } else {
                dropped.push(*key);
                false
            }
        });
        self.dropped.extend(dropped);
        // Every dropped classification keeps its marker. A cold map rebuild charges the hierarchy
        // once and clears the marker in `parent_map_for`; a map restored from the retained cache
        // skips that charge, so its classification must still pay through this marker.
        self.cycles_dropped.extend(self.cycles.keys().copied());
        self.cycles.clear();
    }

    pub(crate) fn has_dropped_work(&self) -> bool {
        !self.dropped.is_empty() || !self.cycles_dropped.is_empty()
    }

    /// Successful hierarchy maps held in this state (validation outcomes weigh zero).
    pub(crate) fn map_count(&self) -> usize {
        self.entries.iter().filter(|(_, outcome)| outcome_weight(outcome) > 0).count()
    }

    /// The weight this state would have after `restore_classifications` with the same input.
    ///
    /// Restoring a classification replaces the partial one the exhausted-allowance walk may have
    /// recorded for that key, so the replaced entries are subtracted instead of counted twice.
    pub(crate) fn weight_with_restored(&self, classified: &BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>) -> usize {
        let mut weight = self.weight();
        for (key, cycles) in classified {
            if !self.cycles_dropped.contains(key) {
                continue;
            }
            let replaced = self.cycles.get(key).map_or(0, |existing| existing.len());
            weight = weight.saturating_sub(replaced).saturating_add(cycles.len());
        }
        weight
    }

    /// Restores the dropped classifications that a later cell holds again, so the render-wide
    /// allowance is not spent twice on the same one. Returns whether any was restored.
    pub(crate) fn restore_classifications(&mut self, classified: &BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>) -> bool {
        let mut restored = false;
        for (key, cycles) in classified {
            if self.cycles_dropped.remove(key) {
                self.cycles.insert(*key, Arc::clone(cycles));
                self.walk_only.remove(key);
                restored = true;
            }
        }
        restored
    }

    /// Marks every dropped classification as walk-only: the state's maps alone exceed the parking
    /// limit, so a later cell can never keep a classification beside them and the per-row walk
    /// answers those hierarchies instead of the render-wide reconstruction allowance.
    pub(crate) fn walk_only_dropped_cycles(&mut self) {
        self.walk_only.extend(self.cycles_dropped.iter().copied());
    }

    /// Marks the dropped classifications a later cell reclassified as walk-only: the state plus
    /// the restoration exceeds the parking limit even with nothing else parked, so the
    /// restoration check would drop them again on every cell.
    pub(crate) fn walk_only_reclassified(&mut self, classified: &BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>) {
        for key in classified.keys() {
            if self.cycles_dropped.contains(key) {
                self.walk_only.insert(*key);
            }
        }
    }

    /// Drops cycle classifications while keeping the hierarchy maps and refusal memory they index.
    /// Empty classifications weigh nothing, so they are kept instead of forcing a charged rebuild.
    pub(crate) fn clear_cycles(&mut self) {
        let mut dropped = Vec::new();
        self.cycles.retain(|key, cycles| {
            cycles.is_empty() || {
                dropped.push(*key);
                false
            }
        });
        self.cycles_dropped.extend(dropped);
    }
}

/// One render-attempt observation of the scratch cache.
pub(crate) struct ParentScratchSnapshot {
    pub(crate) hits: u64,
    pub(crate) clean: bool,
    pub(crate) refused: BTreeSet<ParentKey>,
    pub(crate) entries: BTreeSet<ParentKey>,
    pub(crate) entry_hits: BTreeSet<ParentKey>,
    pub(crate) touches: Vec<ParentKey>,
    pub(crate) builds: u64,
    pub(crate) reconstructions: u64,
    pub(crate) cycles: BTreeMap<ParentKey, Arc<BTreeSet<ScalarKey>>>,
}

impl ParentScratchCache {
    /// The measure currently owning the active scratch state, when one was set by the renderer.
    pub(crate) fn active_measure(&self) -> Option<&str> {
        self.active_measure.as_deref()
    }

    /// Records which measure owns the active scratch state.
    pub(crate) fn set_active_measure(&mut self, measure: Option<String>) {
        self.active_measure = measure;
    }

    /// Whether the scratch cache has no state from any hierarchy lookup yet.
    pub(crate) fn is_clean(&self) -> bool {
        self.entries.is_empty()
            && self.refused.is_empty()
            && self.capacity_refused.is_empty()
            && self.cycles.is_empty()
            && self.cycles_dropped.is_empty()
    }

    pub(crate) fn take_state(&mut self) -> ParentScratchState {
        self.entry_hits.clear();
        self.touched.clear();
        self.touch_order.clear();
        self.builds = 0;
        self.reconstruction_budget = 0;
        self.reconstructions = 0;
        ParentScratchState {
            entries: std::mem::take(&mut self.entries),
            refused: std::mem::take(&mut self.refused),
            capacity_refused: std::mem::take(&mut self.capacity_refused),
            refusal_hits: std::mem::replace(&mut self.refusal_hits, 0),
            dropped: std::mem::take(&mut self.dropped),
            cycles: std::mem::take(&mut self.cycles),
            cycles_dropped: std::mem::take(&mut self.cycles_dropped),
            walk_only: std::mem::take(&mut self.walk_only),
        }
    }

    pub(crate) fn put_state(&mut self, state: ParentScratchState) {
        self.entries = state.entries;
        self.refused = state.refused;
        self.capacity_refused = state.capacity_refused;
        self.refusal_hits = state.refusal_hits;
        self.dropped = state.dropped;
        self.cycles = state.cycles;
        self.cycles_dropped = state.cycles_dropped;
        self.walk_only = state.walk_only;
        self.entry_hits.clear();
        self.touched.clear();
        self.touch_order.clear();
        self.builds = 0;
        self.reconstruction_budget = 0;
        self.reconstructions = 0;
    }

    pub(crate) fn arm_reconstruction(&mut self, budget: usize) {
        self.reconstruction_budget = budget;
        self.reconstructions = 0;
    }

    pub(crate) fn begin_attempt(&mut self) {
        self.entry_hits.clear();
        self.touched.clear();
        self.touch_order.clear();
        self.builds = 0;
        self.reconstructions = 0;
    }

    fn note_touch(&mut self, key: ParentKey) {
        if self.touched.insert(key) {
            self.touch_order.push(key);
        }
    }

    /// The current refusal-hit count, clean flag, cached-entry keys, refused keys, and served
    /// entry keys for one render attempt.
    pub(crate) fn attempt_snapshot(&self) -> ParentScratchSnapshot {
        ParentScratchSnapshot {
            hits: self.refusal_hits,
            clean: self.is_clean(),
            refused: self.refused.clone(),
            entries: self.entries.iter().map(|(key, _)| *key).collect(),
            entry_hits: self.entry_hits.clone(),
            touches: self.touch_order.clone(),
            builds: self.builds,
            reconstructions: self.reconstructions,
            cycles: self.cycles.clone(),
        }
    }
}
pub(crate) type ParentScratch = Arc<Mutex<ParentScratchCache>>;
/// Each thread/evaluation owns its scratch budget; pivot cells rendered on one thread share it.
pub(crate) type ParentScratchMap = Arc<Mutex<std::collections::HashMap<std::thread::ThreadId, ParentScratch>>>;
/// Scratch entries bound, counted in IDs like the retained cache. The first hierarchy admitted to
/// an empty scratch cache is exempt from this budget and may alone exceed it; later hierarchies
/// share the remaining budget. Validation failures occupy no scratch unit.
const MAX_PARENT_SCRATCH_ENTRIES: usize = MAX_PARENT_ENTRIES;
/// Memo tags for the two PATH caches.
pub(crate) const PARENT_RETAINED_TAG: &str = "parent_child_path";
pub(crate) const PARENT_SCRATCH_TAG: &str = "parent_child_scratch";
/// The most IDs the evaluator-lifetime cache retains across all parent maps. The cap is by size,
/// not by hierarchy count, and a map larger than the whole budget is never admitted. The
/// evaluation-scoped scratch cache is not limited by this budget: it holds the hierarchies the
/// running calculation uses (each built once, then dropped when the entry point returns), so a
/// working set larger than the retained budget does not rebuild maps on every row.
const MAX_PARENT_ENTRIES: usize = 2_000_000;

/// How many cap units an outcome occupies: a map holds one per ID, a validation failure none.
fn outcome_weight(outcome: &ParentOutcome) -> usize {
    outcome.as_ref().map_or(0, |map| map.len().max(1))
}

/// Upper bound on cached validation-failure entries, which consume no ID budget.
const MAX_PARENT_FAILURES: usize = 4096;

/// Returns the parent map for one hierarchy, building it at most once per evaluation.
///
/// The scratch cache is consulted first and holds every hierarchy the running evaluation touches,
/// so a working set larger than the retained budget builds each map once instead of rebuilding on
/// every row. The retained cache is reused across evaluations when the map fits its budget.
fn parent_map_for(
    scratch: &Mutex<ParentScratchCache>,
    retained: &Mutex<ParentEntries>,
    scratch_budget: usize,
    budget: usize,
    key: ParentKey,
    build: impl FnOnce(usize) -> Result<Arc<ParentMap>, ParentBuildError>,
) -> ParentOutcome {
    {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.note_touch(key);
        if guard.refused.contains(&key) {
            guard.refusal_hits = guard.refusal_hits.saturating_add(1);
            return Err(EvalError::new("PATH hierarchies exceeded the evaluation memory budget"));
        }
        if guard.capacity_refused.contains(&key) {
            return Err(EvalError::new("PATH hierarchy validation cache is full"));
        }
        if let Some(position) = guard.entries.iter().position(|(known, _)| *known == key)
            && let Some((_, outcome)) = guard.entries.remove(position)
        {
            guard.entries.push_back((key, outcome.clone()));
            guard.entry_hits.insert(key);
            return outcome;
        }
    }
    let reused = {
        let guard = retained.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.iter().find(|(known, _)| *known == key).map(|(_, outcome)| outcome.clone())
    };
    if let Some(outcome) = reused {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        // A retained map follows the same scratch admission as a cold build, so a PATH call has
        // the same result whether or not the retained cache was warmed first.
        admit_parent_scratch(&mut guard, scratch_budget, key, &outcome)?;
        return outcome;
    }
    let available = {
        let guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        // The first successful hierarchy is exempt from the budget; cached validation failures
        // weigh zero and must not consume that exception.
        if guard.entries.iter().all(|(_, outcome)| outcome_weight(outcome) == 0) {
            usize::MAX
        } else {
            let retained: usize = guard.entries.iter().map(|(_, outcome)| outcome_weight(outcome)).sum();
            scratch_budget.saturating_sub(retained)
        }
    };
    {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        if guard.dropped.contains(&key) {
            if guard.reconstruction_budget == 0 {
                // A refused reconstruction is still a refusal of this cell: record it so the
                // renderer's retry/refusal accounting sees that the saved state could not rebuild.
                guard.refused.insert(key);
                guard.refusal_hits = guard.refusal_hits.saturating_add(1);
                return Err(EvalError::new("PATH hierarchies exceeded the evaluation memory budget"));
            }
            guard.reconstruction_budget -= 1;
            guard.reconstructions = guard.reconstructions.saturating_add(1);
            guard.dropped.remove(&key);
            // Rebuilding the map already charges this hierarchy; its cycle classification is
            // rebuilt once as part of the same reconstruction and must not consume a second unit.
            guard.cycles_dropped.remove(&key);
            guard.walk_only.remove(&key);
        }
        guard.builds = guard.builds.saturating_add(1);
    }
    // The build is bounded to the remaining scratch budget, so an over-budget cold build fails
    // while creating the map instead of allocating all of it first.
    let built: ParentOutcome = match build(available) {
        Ok(map) => Ok(map),
        Err(ParentBuildError::Budget) => {
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            guard.refused.insert(key);
            guard.refusal_hits = guard.refusal_hits.saturating_add(1);
            return Err(EvalError::new("PATH hierarchies exceeded the evaluation memory budget"));
        }
        Err(ParentBuildError::Other(error)) => Err(error),
    };
    let scratch_admitted = {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        admit_parent_scratch(&mut guard, scratch_budget, key, &built)?
    };
    let retained_admitted = {
        let mut guard = retained.lock().unwrap_or_else(|poison| poison.into_inner());
        admit_parent_map(&mut guard, budget, key, &built)
    };
    if !scratch_admitted && !retained_admitted {
        let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.capacity_refused.insert(key);
    }
    built
}

/// Adds or renews one hierarchy in the evaluation scratch cache within `budget` IDs. A single
/// hierarchy larger than the budget is kept alone (evaluating it needs its map); a working set of
/// several hierarchies that exceeds the budget returns a clear error and records the refusal for
/// this evaluation instead of evicting and rebuilding every map on every row.
fn admit_parent_scratch(cache: &mut ParentScratchCache, budget: usize, key: ParentKey, outcome: &ParentOutcome) -> Result<bool, EvalError> {
    match push_parent_scratch(cache, budget, key, outcome) {
        Ok(admitted) => Ok(admitted),
        Err(error) => {
            cache.refused.insert(key);
            cache.refusal_hits = cache.refusal_hits.saturating_add(1);
            Err(error)
        }
    }
}

/// Inserts or renews one hierarchy in the scratch cache without recording a budget refusal.
/// `Ok(false)` means the validation-failure cache is full and the outcome was not retained.
fn push_parent_scratch(cache: &mut ParentScratchCache, budget: usize, key: ParentKey, outcome: &ParentOutcome) -> Result<bool, EvalError> {
    if let Some(position) = cache.entries.iter().position(|(known, _)| *known == key) {
        cache.entries.remove(position);
    }
    let incoming = outcome_weight(outcome);
    let retained: usize = cache.entries.iter().map(|(_, existing)| outcome_weight(existing)).sum();
    // The first successful map is exempt from the budget; a second map that would overflow it
    // errors. Validation failures cost no units and are bounded separately.
    if incoming == 0 {
        let failures = cache.entries.iter().filter(|(_, existing)| outcome_weight(existing) == 0).count();
        if failures >= MAX_PARENT_FAILURES {
            return Ok(false);
        }
    } else if retained > 0 && retained.saturating_add(incoming) > budget {
        return Err(EvalError::new("PATH hierarchies exceeded the evaluation memory budget"));
    }
    cache.entries.push_back((key, outcome.clone()));
    Ok(true)
}

/// Admits one built hierarchy to the retained cache when it fits `budget`, evicting the oldest
/// maps first. A map larger than the whole budget is never admitted, so the retained cache never
/// exceeds `budget` IDs and never evicts entries for a map it cannot keep. Returns false when the
/// validation-failure cache is full and the outcome was not retained.
fn admit_parent_map(cache: &mut ParentEntries, budget: usize, key: ParentKey, outcome: &ParentOutcome) -> bool {
    let incoming = outcome_weight(outcome);
    if incoming == 0 {
        let failures = cache.iter().filter(|(_, existing)| outcome_weight(existing) == 0).count();
        if failures >= MAX_PARENT_FAILURES {
            return false;
        }
    } else if incoming > budget {
        return true;
    }
    let mut retained: usize = cache.iter().map(|(_, existing)| outcome_weight(existing)).sum();
    while retained.saturating_add(incoming) > budget {
        let Some((_, evicted)) = cache.pop_front() else { break };
        retained = retained.saturating_sub(outcome_weight(&evicted));
    }
    cache.push_back((key, outcome.clone()));
    true
}

/// Nodes whose parent chain reaches a cycle; valid chains ending at BLANK are not included.
fn hierarchy_cycles(parents: &ParentMap) -> BTreeSet<ScalarKey> {
    // 1 = on the current walk, 2 = ends at BLANK, 3 = reaches a cycle.
    let mut color: BTreeMap<ScalarKey, u8> = BTreeMap::new();
    let mut cycles = BTreeSet::new();
    for start in parents.keys() {
        if color.contains_key(start) {
            continue;
        }
        let mut path = Vec::new();
        let mut current = start.clone();
        let reaches = loop {
            match color.get(&current).copied().unwrap_or(0) {
                2 => break false,
                3 | 1 => break true,
                _ => {}
            }
            let Some((_, parent)) = parents.get(&current) else { break false };
            color.insert(current.clone(), 1);
            path.push(current.clone());
            if matches!(parent, ScalarKey::Blank) {
                break false;
            }
            current = parent.clone();
        };
        let mark = if reaches { 3 } else { 2 };
        for key in path {
            color.insert(key.clone(), mark);
            if reaches {
                cycles.insert(key);
            }
        }
    }
    cycles
}

fn build_parent_map(
    name: &str,
    table: &crate::model::ModelTable,
    id_column: usize,
    parent_column: usize,
    limit: usize,
) -> Result<ParentMap, ParentBuildError> {
    // One parent per ID. The same ID with the same parent twice is Excel's common-parent case; a
    // second, different parent makes the hierarchy ambiguous.
    let mut parents: ParentMap = BTreeMap::new();
    for row in &table.rows {
        let Some(key) = row.get(id_column) else { continue };
        if key.is_blank() {
            continue;
        }
        if key.to_text().contains(SEPARATOR) {
            return Err(EvalError::new(format!("{name} ID `{}` contains the hierarchy separator", key.to_text())).into());
        }
        // The documented contract: IDs and parents are text or integers, and a parent has the
        // same type as its ID (BLANK is the root sentinel).
        let integer_id = matches!(key, Scalar::Integer(_));
        if !integer_id && !matches!(key, Scalar::String(_)) {
            return Err(EvalError::new(format!("{name} ID `{}` must be text or an integer", key.to_text())).into());
        }
        let parent_value = row.get(parent_column).unwrap_or(&Scalar::Blank);
        if !parent_value.is_blank()
            && (matches!(parent_value, Scalar::Integer(_)) != integer_id || !(integer_id || matches!(parent_value, Scalar::String(_))))
        {
            return Err(EvalError::new(format!(
                "{name} parent `{}` must be a {} like the ID",
                parent_value.to_text(),
                if integer_id { "integer" } else { "text" }
            ))
            .into());
        }
        let parent = hierarchy_key(parent_value);
        let spelling = key.clone();
        let key = hierarchy_key(key);
        match parents.get(&key) {
            Some((existing, existing_parent)) if *existing_parent != parent => {
                return Err(EvalError::new(format!("{name} ID `{}` has more than one parent", existing.to_text())).into());
            }
            Some(_) => {}
            None => {
                parents.insert(key, (spelling, parent));
                if parents.len() > limit {
                    return Err(ParentBuildError::Budget);
                }
            }
        }
    }
    for (_, parent) in parents.values() {
        if !matches!(parent, ScalarKey::Blank) && !parents.contains_key(parent) {
            return Err(EvalError::new(format!("{name} parent `{}` is not an ID of the hierarchy", parent.to_scalar().to_text())).into());
        }
    }
    Ok(parents)
}

/// The declared type family of a `PATH` column.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HierarchyType {
    Missing,
    Integer,
    Text,
    Unsupported,
}

fn declared_hierarchy_type(table: &crate::model::ModelTable, column: usize) -> HierarchyType {
    let Some(declared) = table.columns.get(column).and_then(|column| column.data_type.as_deref()) else {
        return HierarchyType::Missing;
    };
    match declared.trim().to_ascii_lowercase().as_str() {
        "int64" | "integer" | "int" | "whole" | "long" => HierarchyType::Integer,
        "string" | "text" => HierarchyType::Text,
        _ => HierarchyType::Unsupported,
    }
}

/// The table and column a `PATH` argument names; anything else is an error, as the catalog says.
fn column_argument(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &Context, index: usize) -> Result<(usize, usize), EvalError> {
    match args.get(index) {
        Some(BoundExpr::Column { table, column }) => Ok((*table, *column)),
        Some(BoundExpr::UnqualifiedColumn { name: column_name }) => {
            for frame in ctx.rows.iter().rev() {
                if let Some(position) = frame.names.iter().position(|candidate| candidate.eq_ignore_ascii_case(column_name)) {
                    if let Some(origin) = frame.model_columns.get(position).copied().flatten() {
                        return Ok(origin);
                    }
                    // The innermost matching name shadows any outer model column, and a derived
                    // column cannot back a hierarchy key.
                    return Err(EvalError::new(format!("{name} column `[{column_name}]` is a derived column without a model identity")));
                }
            }
            let tables = ev.model().tables_with_column(column_name);
            if tables.len() == 1 {
                let table = tables[0];
                if let Some(column) = ev.model().column_index(table, column_name) {
                    return Ok((table, column));
                }
            }
            Err(EvalError::new(format!("{name} could not resolve column `[{column_name}]`")))
        }
        _ => Err(EvalError::new(format!("{name} arguments must be column references"))),
    }
}

/// `PATHITEMREVERSE ( <Path>, <Position> [, <Type> ] )`.
///
/// The path is split on the hierarchy separator (`|`) and the item is taken at
/// `len - position`. `Type` selects the result: `TEXT` (or 0), the default, returns the item as
/// a string; `INTEGER` (or 1) converts it to an integer and errors when the item is not one.
fn item_reverse(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = super::support::eval_all(ev, args, ctx)?;
    let args = super::support::args(name, &values);
    let path = args.text(0)?;
    let position = args.number(1)?;
    let integer = match args.optional(2) {
        None => false,
        Some(Scalar::Blank) => false,
        Some(Scalar::String(text)) if text.eq_ignore_ascii_case("TEXT") => false,
        Some(Scalar::String(text)) if text.eq_ignore_ascii_case("INTEGER") => true,
        Some(value) => match value.to_number() {
            Some(0.0) => false,
            Some(1.0) => true,
            _ => return Err(EvalError::new(format!("{name} Type must be TEXT (0) or INTEGER (1)"))),
        },
    };
    // `PATH` of a blank ID is BLANK. Converting it to text first would split it into one empty
    // item, but the Type argument must still be validated before this early return.
    if values.first().is_some_and(Scalar::is_blank) {
        return Ok(Scalar::Blank);
    }

    // A path always has at least one item, so only positions below 1 or past the last item are
    // out of range. Non-finite positions cannot index anything.
    if !position.is_finite() || position < 1.0 {
        return Ok(Scalar::Blank);
    }
    let parts: Vec<&str> = path.split('|').collect();
    let position = position.trunc() as usize;
    let Some(item) = parts.len().checked_sub(position).and_then(|index| parts.get(index)) else {
        return Ok(Scalar::Blank);
    };

    if integer {
        item.trim().parse::<i64>().map(Scalar::Integer).map_err(|_| EvalError::new(format!("{name} item `{item}` is not an integer")))
    } else {
        Ok(Scalar::String((*item).to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_of(len: i64) -> ParentOutcome {
        let mut map = ParentMap::new();
        for index in 0..len {
            map.insert(ScalarKey::Integer(index), (Scalar::Integer(index), ScalarKey::Blank));
        }
        Ok(Arc::new(map))
    }

    #[test]
    fn oversized_maps_are_not_admitted_and_do_not_evict_retained_entries() {
        let mut cache = VecDeque::new();
        assert!(admit_parent_map(&mut cache, 2, (0, 0, 1), &map_of(3)), "oversized maps are skipped");
        assert!(cache.is_empty(), "a map larger than the whole budget is never retained");

        assert!(admit_parent_map(&mut cache, 2, (0, 0, 1), &map_of(1)), "a fitting map is admitted");
        assert!(admit_parent_map(&mut cache, 2, (0, 0, 2), &map_of(3)), "an oversized map is skipped");
        assert_eq!(cache.len(), 1, "an oversized map does not evict a retained entry");
        assert_eq!(cache[0].0, (0, 0, 1));

        assert!(admit_parent_map(&mut cache, 2, (0, 0, 2), &map_of(2)), "a fitting map is admitted");
        assert_eq!(cache.len(), 1, "a map that fits replaces the oldest entry within the budget");
        assert_eq!(cache[0].0, (0, 0, 2));
    }

    #[test]
    fn scratch_cache_bounds_memory_and_keeps_one_oversized_map() {
        let mut scratch = ParentScratchCache::default();
        admit_parent_scratch(&mut scratch, 2, (0, 0, 1), &map_of(2)).expect("first map fits");
        assert_eq!(scratch.entries.len(), 1);
        let error = admit_parent_scratch(&mut scratch, 2, (0, 0, 2), &map_of(2)).expect_err("working set over budget errors");
        assert!(error.message.contains("memory budget"), "{error}");
        assert_eq!(scratch.entries.len(), 1, "the refused map leaves the cache unchanged");
        assert!(scratch.refused.contains(&(0, 0, 2)), "the refusal is remembered for the evaluation");
        let mut oversized = ParentScratchCache::default();
        admit_parent_scratch(&mut oversized, 2, (0, 0, 3), &map_of(3)).expect("one oversized map is kept alone");
        assert_eq!(oversized.entries.len(), 1, "one oversized map is kept alone");
        assert_eq!(oversized.entries[0].0, (0, 0, 3));
    }

    #[test]
    fn retained_hit_uses_the_same_scratch_budget_as_a_cold_build() {
        let mut cache = ParentScratchCache::default();
        admit_parent_scratch(&mut cache, 2, (0, 0, 1), &map_of(2)).expect("first fits");
        let error = admit_parent_scratch(&mut cache, 2, (0, 0, 2), &map_of(2)).expect_err("a retained hit over budget is refused too");
        assert!(error.message.contains("memory budget"), "{error}");
        assert!(cache.refused.contains(&(0, 0, 2)));
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn validation_failure_does_not_block_the_first_oversized_hierarchy() {
        let table = crate::model::ModelTable {
            name: "Node".into(),
            columns: vec![
                crate::model::ModelColumn { name: "Id".into(), data_type: None },
                crate::model::ModelColumn { name: "Parent".into(), data_type: None },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Blank],
                vec![Scalar::Integer(2), Scalar::Integer(1)],
                vec![Scalar::Integer(3), Scalar::Integer(2)],
            ],
        };
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::new());
        let failed = parent_map_for(&scratch, &retained, 2, 2, (0, 0, 9), |_| Err(EvalError::new("bad hierarchy").into()));
        assert!(failed.is_err());
        let built = parent_map_for(&scratch, &retained, 2, 2, (0, 0, 1), |limit| build_parent_map("PATH", &table, 0, 1, limit).map(Arc::new));
        assert!(built.is_ok(), "an errored hierarchy must not consume the first-map exception");
    }

    #[test]
    fn full_failure_caches_preserve_the_diagnostic_and_remember_the_refusal() {
        let validation = || -> ParentOutcome { Err(EvalError::new("bad hierarchy")) };
        let mut scratch = ParentScratchCache::default();
        for key in 0..MAX_PARENT_FAILURES {
            assert!(admit_parent_scratch(&mut scratch, 2, (0, 0, key), &validation()).expect("failure fits until the cache is full"));
        }
        let overflow = (0, 0, MAX_PARENT_FAILURES);
        assert!(!admit_parent_scratch(&mut scratch, 2, overflow, &validation()).expect("full caches return not-retained"));
        let mut retained = VecDeque::new();
        for key in 0..MAX_PARENT_FAILURES {
            assert!(admit_parent_map(&mut retained, 2, (0, 0, key), &validation()), "failure fits until the cache is full");
        }
        assert!(!admit_parent_map(&mut retained, 2, overflow, &validation()), "retained failure cache is full");

        let scratch = Mutex::new(scratch);
        let retained = Mutex::new(retained);
        let mut stored = 0;
        let first = parent_map_for(&scratch, &retained, 2, 2, overflow, |_limit| {
            stored += 1;
            validation().map_err(ParentBuildError::Other)
        });
        assert_eq!(first.expect_err("validation error reaches the first caller").message, "bad hierarchy");
        assert_eq!(stored, 1);
        let remembered = parent_map_for(&scratch, &retained, 2, 2, overflow, |_limit| {
            stored += 1;
            validation().map_err(ParentBuildError::Other)
        });
        assert!(remembered.expect_err("remembered capacity refusal").message.contains("validation cache is full"));
        assert_eq!(stored, 1, "a remembered capacity refusal must not rebuild the hierarchy");
    }

    #[test]
    fn first_oversized_hierarchy_succeeds_through_parent_map_for() {
        let table = crate::model::ModelTable {
            name: "Node".into(),
            columns: vec![
                crate::model::ModelColumn { name: "Id".into(), data_type: None },
                crate::model::ModelColumn { name: "Parent".into(), data_type: None },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Blank],
                vec![Scalar::Integer(2), Scalar::Integer(1)],
                vec![Scalar::Integer(3), Scalar::Integer(2)],
            ],
        };
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::new());
        let first = parent_map_for(&scratch, &retained, 2, 2, (0, 0, 1), |limit| build_parent_map("PATH", &table, 0, 1, limit).map(Arc::new));
        assert!(first.is_ok(), "the first hierarchy may exceed the scratch budget");
        let second = parent_map_for(&scratch, &retained, 2, 2, (0, 0, 2), |limit| build_parent_map("PATH", &table, 0, 1, limit).map(Arc::new));
        assert!(second.is_err(), "a later hierarchy shares the remaining scratch budget");
    }

    #[test]
    fn over_budget_hierarchy_build_fails_before_completing() {
        let table = crate::model::ModelTable {
            name: "Node".into(),
            columns: vec![
                crate::model::ModelColumn { name: "Id".into(), data_type: None },
                crate::model::ModelColumn { name: "Parent".into(), data_type: None },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Blank],
                vec![Scalar::Integer(2), Scalar::Integer(1)],
                vec![Scalar::Integer(3), Scalar::Integer(2)],
            ],
        };
        let error = build_parent_map("PATH", &table, 0, 1, 2).expect_err("three IDs over budget two");
        assert!(matches!(error, ParentBuildError::Budget));
    }

    #[test]
    fn scratch_budget_refusal_is_returned_before_rebuilding() {
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::new());
        {
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            admit_parent_scratch(&mut guard, 2, (0, 0, 1), &map_of(2)).expect("first fits");
            let _ = admit_parent_scratch(&mut guard, 2, (0, 0, 2), &map_of(2)).expect_err("second refuses");
        }
        let built = std::sync::atomic::AtomicBool::new(false);
        let outcome = parent_map_for(&scratch, &retained, 2, 2, (0, 0, 2), |_limit| {
            built.store(true, std::sync::atomic::Ordering::SeqCst);
            map_of(2).map_err(ParentBuildError::Other)
        });
        assert!(outcome.is_err());
        assert!(!built.load(std::sync::atomic::Ordering::SeqCst), "a refused hierarchy is not rebuilt");
    }

    #[test]
    fn parent_maps_build_once_per_evaluation_when_the_working_set_exceeds_the_retained_budget() {
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::new());
        let mut builds = 0usize;
        let keys = [(0, 0, 1), (0, 1, 2), (0, 2, 3)];
        // The retained budget holds one two-ID map; three hierarchies cycle across rows.
        for _row in 0..5 {
            for key in keys {
                let outcome = parent_map_for(&scratch, &retained, MAX_PARENT_SCRATCH_ENTRIES, 2, key, |_limit| {
                    builds += 1;
                    map_of(2).map_err(ParentBuildError::Other)
                });
                assert!(outcome.is_ok());
            }
        }
        assert_eq!(builds, 3, "each hierarchy is built once in the evaluation, not once per row");
        assert_eq!(retained.lock().expect("retained lock").len(), 1, "the retained cache stays within its budget");
        assert_eq!(scratch.lock().expect("scratch lock").entries.len(), 3, "the evaluation scratch keeps the whole working set");
    }

    fn dropped_state_for(key: ParentKey) -> ParentScratchState {
        let mut state = ParentScratchState::default();
        state.entries.push_back((key, map_of(3)));
        state.cycles.insert(key, Arc::new(BTreeSet::new()));
        state.drop_maps();
        state
    }

    #[test]
    fn dropping_maps_keeps_the_classification_marker() {
        let key = (0, 0, 1);
        let state = dropped_state_for(key);
        assert!(state.dropped.contains(&key));
        assert!(state.cycles_dropped.contains(&key));
        assert!(state.cycles.is_empty());
    }

    #[test]
    fn dropping_maps_charges_a_hierarchy_once_for_its_map_and_cycle_set() {
        let key = (0, 0, 1);
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::new());
        {
            let mut guard = scratch.lock().expect("scratch lock");
            guard.put_state(dropped_state_for(key));
            guard.arm_reconstruction(2);
        }
        parent_map_for(&scratch, &retained, MAX_PARENT_SCRATCH_ENTRIES, 2, key, |_limit| map_of(3).map_err(ParentBuildError::Other))
            .expect("rebuilt");
        let guard = scratch.lock().expect("scratch lock");
        assert_eq!(guard.reconstructions, 1);
        assert_eq!(guard.reconstruction_budget, 1);
        assert!(!guard.cycles_dropped.contains(&key), "the map rebuild already pays for the classification");
    }

    #[test]
    fn a_dropped_map_restored_from_the_retained_cache_still_owes_its_classification() {
        let key = (0, 0, 1);
        let scratch = Mutex::new(ParentScratchCache::default());
        let retained = Mutex::new(VecDeque::from([(key, map_of(3))]));
        {
            let mut guard = scratch.lock().expect("scratch lock");
            guard.put_state(dropped_state_for(key));
            guard.arm_reconstruction(2);
        }
        parent_map_for(&scratch, &retained, MAX_PARENT_SCRATCH_ENTRIES, MAX_PARENT_ENTRIES, key, |_limit| {
            Err(ParentBuildError::Other(EvalError::new("a retained hit never builds")))
        })
        .expect("restored");
        let guard = scratch.lock().expect("scratch lock");
        assert_eq!(guard.reconstructions, 0);
        assert!(guard.cycles_dropped.contains(&key), "the classification is charged when the path recomputes it");
    }

    #[test]
    fn clearing_cycles_keeps_empty_sets_and_marks_only_dropped_work() {
        let empty_key = (0, 0, 1);
        let cycle_key = (0, 1, 2);
        let mut state = ParentScratchState::default();
        state.cycles.insert(empty_key, Arc::new(BTreeSet::new()));
        state.cycles.insert(cycle_key, Arc::new(BTreeSet::from([ScalarKey::Integer(1)])));
        state.clear_cycles();
        assert!(state.cycles.contains_key(&empty_key), "empty classifications occupy no weight");
        assert!(!state.cycles.contains_key(&cycle_key));
        assert!(state.cycles_dropped.contains(&cycle_key));
        assert!(state.has_dropped_work());
    }

    #[test]
    fn restoring_classifications_fills_only_the_dropped_ones() {
        let key = (0, 0, 1);
        let other = (0, 1, 2);
        let mut state = dropped_state_for(key);
        let set = Arc::new(BTreeSet::from([ScalarKey::Integer(1)]));
        assert!(!state.restore_classifications(&BTreeMap::from([(other, Arc::clone(&set))])), "a hierarchy the state never dropped is not adopted");
        assert!(state.cycles.is_empty());
        assert!(state.restore_classifications(&BTreeMap::from([(key, Arc::clone(&set)), (other, set)])));
        assert!(state.cycles.contains_key(&key));
        assert!(!state.cycles.contains_key(&other));
        assert!(!state.cycles_dropped.contains(&key), "a restored classification is not charged again");
    }

    #[test]
    fn the_weight_with_restored_counts_only_the_classifications_that_would_be_adopted() {
        let key = (0, 0, 1);
        let other = (0, 1, 2);
        let state = dropped_state_for(key);
        let set = Arc::new(BTreeSet::from([ScalarKey::Integer(1), ScalarKey::Integer(2)]));
        let classified = BTreeMap::from([(key, Arc::clone(&set)), (other, set)]);
        assert_eq!(state.weight_with_restored(&classified), state.weight() + 2);
        let mut restored = state.clone();
        assert!(restored.restore_classifications(&classified));
        assert_eq!(restored.weight(), state.weight_with_restored(&classified));
    }

    #[test]
    fn the_weight_with_restored_subtracts_the_classification_it_replaces() {
        let key = (0, 0, 1);
        let state = dropped_state_for(key);
        // A partial classification the exhausted-allowance walk recorded coexists with the marker.
        let mut partial = state.clone();
        partial.cycles.insert(key, Arc::new(BTreeSet::from([ScalarKey::Integer(1)])));
        let full = Arc::new(BTreeSet::from([ScalarKey::Integer(1), ScalarKey::Integer(2)]));
        let classified = BTreeMap::from([(key, full)]);
        assert_eq!(partial.weight_with_restored(&classified), partial.weight() + 1);
        let mut restored = partial.clone();
        assert!(restored.restore_classifications(&classified));
        assert_eq!(restored.weight(), partial.weight_with_restored(&classified));
    }

    #[test]
    fn a_walk_only_hierarchy_does_not_spend_the_reconstruction_allowance() {
        let row = |id: i64, parent: Scalar| vec![Scalar::Integer(id), parent];
        let model = crate::model::DataModel {
            tables: vec![crate::model::ModelTable {
                name: "Node".into(),
                columns: vec![
                    crate::model::ModelColumn { name: "Id".into(), data_type: None },
                    crate::model::ModelColumn { name: "Parent".into(), data_type: None },
                ],
                rows: vec![row(1, Scalar::Integer(2)), row(2, Scalar::Integer(1))],
            }],
            ..crate::model::DataModel::default()
        };
        let ev = Evaluator::new(&model).expect("evaluator");
        let key = (0, 0, 1);
        let scratch = ev.parent_scratch_for_thread();
        {
            let mut state = ParentScratchState::default();
            state.cycles_dropped.insert(key);
            state.walk_only_dropped_cycles();
            let mut guard = scratch.lock().expect("scratch lock");
            guard.put_state(state);
            guard.arm_reconstruction(2);
        }
        let args = [BoundExpr::Column { table: 0, column: 0 }, BoundExpr::Column { table: 0, column: 1 }];
        let run = |id: i64| {
            let frame = RowFrame {
                lineage: Some(0),
                names: vec!["Id".into(), "Parent".into()],
                values: model.tables[0].rows[id as usize - 1].clone(),
                model_columns: vec![Some((0, 0)), Some((0, 1))],
                position: None,
                table_rows: None,
                table_fingerprint: None,
                source_axis: None,
                cleared_filters: Vec::new(),
                iterated_table: None,
                unavailable_columns: Vec::new(),
                transition: true,
            };
            let mut ctx = Context {
                filters: FilterContext::default(),
                rows: vec![frame],
                vars: Vec::new(),
                grouping_scope: None,
                window_filters: None,
                depth: 0,
            };
            path(&ev, "PATH", &args, &mut ctx)
        };
        for id in [1, 2] {
            let error = run(id).expect_err("the ring is reported");
            assert_eq!(error.message, format!("PATH hierarchy has a cycle at `{id}`"));
        }
        let guard = scratch.lock().expect("scratch lock");
        assert_eq!(guard.reconstructions, 0, "the walk-only hierarchy spends no allowance");
        assert_eq!(guard.reconstruction_budget, 2, "the allowance is untouched");
        assert!(guard.walk_only.contains(&key), "the hierarchy stays walk-only");
    }

    #[test]
    fn a_spent_allowance_follows_each_cycle_only_once() {
        // 1 and 2 form a ring, 3 and 4 hang below it, and 5 is a root.
        let row = |id: i64, parent: Scalar| vec![Scalar::Integer(id), parent];
        let model = crate::model::DataModel {
            tables: vec![crate::model::ModelTable {
                name: "Node".into(),
                columns: vec![
                    crate::model::ModelColumn { name: "Id".into(), data_type: None },
                    crate::model::ModelColumn { name: "Parent".into(), data_type: None },
                ],
                rows: vec![
                    row(1, Scalar::Integer(2)),
                    row(2, Scalar::Integer(1)),
                    row(3, Scalar::Integer(1)),
                    row(4, Scalar::Integer(3)),
                    row(5, Scalar::Blank),
                ],
            }],
            ..crate::model::DataModel::default()
        };
        let ev = Evaluator::new(&model).expect("evaluator");
        let key = (0, 0, 1);
        let scratch = ev.parent_scratch_for_thread();
        {
            let mut state = ParentScratchState::default();
            state.cycles_dropped.insert(key);
            scratch.lock().expect("scratch lock").put_state(state);
        }
        let args = [BoundExpr::Column { table: 0, column: 0 }, BoundExpr::Column { table: 0, column: 1 }];
        let run = |id: i64| {
            let frame = RowFrame {
                lineage: Some(0),
                names: vec!["Id".into(), "Parent".into()],
                values: model.tables[0].rows[id as usize - 1].clone(),
                model_columns: vec![Some((0, 0)), Some((0, 1))],
                position: None,
                table_rows: None,
                table_fingerprint: None,
                source_axis: None,
                cleared_filters: Vec::new(),
                iterated_table: None,
                unavailable_columns: Vec::new(),
                transition: true,
            };
            let mut ctx = Context {
                filters: FilterContext::default(),
                rows: vec![frame],
                vars: Vec::new(),
                grouping_scope: None,
                window_filters: None,
                depth: 0,
            };
            path(&ev, "PATH", &args, &mut ctx)
        };
        let recorded = || scratch.lock().expect("scratch lock").cycles.get(&key).map(|cycles| cycles.len());

        assert_eq!(run(5), Ok(Scalar::String("5".into())));
        assert_eq!(recorded(), None, "an acyclic walk records nothing");
        for (id, known) in [(4, 4), (3, 4), (1, 4), (2, 4)] {
            let error = run(id).expect_err("the ring is reported");
            assert_eq!(error.message, format!("PATH hierarchy has a cycle at `{id}`"));
            assert_eq!(recorded(), Some(known), "row {id} reuses the recorded nodes");
        }
        assert_eq!(run(5), Ok(Scalar::String("5".into())));
        assert_eq!(scratch.lock().expect("scratch lock").reconstructions, 0, "the walks are not charged");
    }

    #[test]
    fn a_restored_map_keeps_the_classification_its_cell_paid_for() {
        let mut model = crate::model::DataModel {
            tables: vec![crate::model::ModelTable {
                name: "Node".into(),
                columns: vec![
                    crate::model::ModelColumn { name: "Id".into(), data_type: None },
                    crate::model::ModelColumn { name: "Parent".into(), data_type: None },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(1)]],
            }],
            measures: vec![crate::model::Measure {
                name: "Deepest".into(),
                formula: "MAXX(Node, LEN(PATH(Node[Id], Node[Parent])))".into(),
                table: Some("Node".into()),
                format: None,
                expr: None,
            }],
            ..crate::model::DataModel::default()
        };
        model.parse_formulas().expect("model parses");
        let ev = Evaluator::new(&model).expect("evaluator");
        let key = (0, 0, 1);
        let mut retries = 0;
        let mut cell = || {
            ev.evaluate_measure_with_scratch_retry("Deepest", FilterContext::default(), None, &mut retries, 4).expect("cell");
            retries
        };
        // The first cell builds the map the retained cache serves from then on.
        assert_eq!(cell(), 0);
        ev.reset_parent_scratch();
        let states = ev.intrinsic_scratch_states().expect("states");
        states
            .lock()
            .expect("states lock")
            .insert("Deepest".into(), crate::eval::ParkedScratchState { state: dropped_state_for(key), touches: Vec::new() });

        assert_eq!(cell(), 1, "the dropped classification is charged once");
        assert_eq!(cell(), 1, "a later cell reuses it");
        assert!(states.lock().expect("states lock")["Deepest"].state.cycles.contains_key(&key));
    }
}
