//! Taking back the data-model edits an undo group made.
//!
//! `Session::dax_model`, `Session::dax_metadata` and `Session::dax_view` are session state, not
//! the document's, and the `dataModel.*` editing commands change them without an undo step of
//! their own. An undo group therefore records the inverse of every data-model edit made while it
//! is the innermost group on the active document: one [`Change`] per entity of that state the
//! edit changed — a measure, a relationship, a table, a column's declared type, a metadata entry,
//! a Data View setting.
//!
//! The writes to an entity are a log ([`Writes`]): each records the value the entity held before
//! it and the value it left. A rollback takes back the writes of the group it rolls back and
//! leaves the other groups' writes alone — the entity keeps the value the newest write left. When
//! the writes above an undone one are gone, that one is undone too, so a rollback of two groups
//! that edited the same entity leaves the value from before the first of them. Comparing values
//! alone cannot tell the two apart: another group can write the same value back (CodeRabbit,
//! #3412).
//!
//! Restoring one snapshot of the whole state, as an undo group used to, would throw the other
//! group's work away: the state is shared by every document, so a snapshot cannot tell whose
//! edits are in it.

use std::collections::{HashMap, HashSet};

use gridcraft_dax::model::ModelMetadata;
use gridcraft_dax::{Binder, DataModel, Expr, Measure, ModelTable, Relationship, Scalar};

use crate::cmd::dax::{ColumnFilter, ModelView, TableSort, TableView};

/// What identifies one entity of the data-model state. Names are lowercased: the model matches
/// table, column, measure and relationship names case-insensitively.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Key {
    /// The whole model: it was absent, or the edit replaced more than an entity can hold (a load).
    Model,
    /// The whole metadata, for the same reason (a load adds or drops tables and columns).
    Metadata,
    Table(String),
    /// One table's inline rows, independently of its columns and their types.
    TableRows(String),
    /// The order of the model's tables (surviving tables moved by a load).
    TableOrder,
    /// The order of the model's measures.
    MeasureOrder,
    /// The order of the model's relationships.
    RelationshipOrder,
    ColumnType(String, String),
    /// A measure as a whole: added, removed or renamed.
    Measure(String),
    /// An explicit claim of a measure's name (an equal-name `updateMeasure`): it stops an earlier
    /// rename rollback from undoing the name, but never restores a formula or format value.
    MeasureName(String),
    /// One measure's formula (and parsed expression), independently of its format.
    MeasureFormula(String),
    /// One measure's format code, independently of its formula.
    MeasureFormat(String),
    Relationship(RelKey),
    TableDate(String),
    ColumnHidden(String, String),
    ColumnSummarize(String, String),
    TableSort(String),
    TableFilter(String, String),
    ShowHidden,
    ShowImplicitMeasures,
}

/// A relationship's identity: its four names, lowercased, plus the flags that distinguish two
/// relationships sharing the same endpoints (active vs inactive, one-way vs bidirectional).
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct RelKey {
    from_table: String,
    from_column: String,
    to_table: String,
    to_column: String,
    bidirectional: bool,
    inactive: bool,
}

impl RelKey {
    /// The identity of `relationship` with all four names lowercased, the form
    /// [`RelKey::matches`] compares against.
    fn of(relationship: &Relationship) -> RelKey {
        RelKey {
            from_table: relationship.from_table.to_ascii_lowercase(),
            from_column: relationship.from_column.to_ascii_lowercase(),
            to_table: relationship.to_table.to_ascii_lowercase(),
            to_column: relationship.to_column.to_ascii_lowercase(),
            bidirectional: relationship.bidirectional,
            inactive: relationship.inactive,
        }
    }

    /// Whether `relationship` joins these endpoints with these flags, matching names
    /// case-insensitively (as the model does).
    fn matches(&self, relationship: &Relationship) -> bool {
        self.from_table.eq_ignore_ascii_case(&relationship.from_table)
            && self.from_column.eq_ignore_ascii_case(&relationship.from_column)
            && self.to_table.eq_ignore_ascii_case(&relationship.to_table)
            && self.to_column.eq_ignore_ascii_case(&relationship.to_column)
            && self.bidirectional == relationship.bidirectional
            && self.inactive == relationship.inactive
    }
}

/// The value of one entity, absent (`None`) when the collection it lives in has no entry for it.
#[derive(Clone, Debug, PartialEq)]
enum Entity {
    Model(Option<DataModel>),
    Metadata(ModelMetadata),
    Table(Option<ModelTable>),
    TableRows(Option<Vec<Vec<Scalar>>>),
    TableOrder(Vec<String>),
    MeasureOrder(Vec<String>),
    RelationshipOrder(Vec<RelKey>),
    ColumnType(Option<String>),
    Measure(Option<Measure>),
    /// Ownership of a measure's name only: a revert releases the claim without touching values.
    MeasureName,
    MeasureFormula(String, Option<Expr>),
    MeasureFormat(Option<String>),
    Relationship(Option<Relationship>),
    TableDate(Option<String>),
    ColumnHidden(bool),
    ColumnSummarize(Option<String>),
    TableSort(Option<TableSort>),
    TableFilter(Option<ColumnFilter>),
    ShowHidden(bool),
    ShowImplicitMeasures(bool),
}

/// One data-model edit: the entity, what it held before and after, and where it sat in its
/// collection.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    key: Key,
    before: Entity,
    after: Entity,
    /// Where `before` sat in its collection, for a rollback that has to put a dropped value back.
    at: usize,
    /// The identity of the write this change made, and of the write it replaced. Two edits can
    /// leave the same value, so only the write's identity says which edit an entity holds
    /// (CodeRabbit, #3412).
    pub(crate) write: u64,
    previous: u64,
    /// For a measure removal that came from a rename: the lowercased name it was renamed to.
    rename_to: Option<String>,
}

impl Change {
    /// A change of `key` from `before` to `after`, at position `at` in its collection.
    fn new(key: Key, before: Entity, after: Entity, at: usize) -> Change {
        Change { key, before, after, at, write: 0, previous: 0, rename_to: None }
    }
}

/// Which write each entity of the session's data-model state holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Writes {
    next: u64,
    current: HashMap<Key, u64>,
    /// Writes whose group's rollback found a later write over the entity: they go back once that
    /// write does (CodeRabbit, #3412).
    blocked: HashMap<u64, Change>,
    /// Every write made so far, so a blocked whole-model rollback can find the child write that
    /// changed its value and wait for that write instead of dropping the rollback.
    history: HashMap<u64, Change>,
    /// Writes no live undo group can revert: an older change must not wait for them.
    permanent: HashSet<u64>,
    /// Whole-model rollbacks waiting for a child write to be taken back.
    deferred: HashMap<u64, Vec<Change>>,
    /// Child stamps a layout-changing load removed, held by that load's marker write so they
    /// become current again only when the load itself is rolled back.
    layout_children: HashMap<u64, Vec<(Key, u64)>>,
    /// Stamps removed from `current` by a layout load before its marker has parked them.
    taken_stamps: HashSet<u64>,
}

/// The table name shared by table, column-type, column-metadata and date-key keys; view state
/// has none.
fn table_of(key: &Key) -> Option<&str> {
    match key {
        Key::Table(t) | Key::TableRows(t) | Key::ColumnType(t, _) | Key::ColumnHidden(t, _) | Key::ColumnSummarize(t, _) | Key::TableDate(t) => {
            Some(t)
        }
        _ => None,
    }
}

/// The measure name shared by a measure's whole, formula and format keys.
fn measure_of(key: &Key) -> Option<&str> {
    match key {
        Key::Measure(name) | Key::MeasureName(name) | Key::MeasureFormula(name) | Key::MeasureFormat(name) => Some(name),
        _ => None,
    }
}

/// Whether a key belongs to a model or metadata child entity (everything a whole-model or
/// whole-metadata write can subsume).
fn is_child_key(key: &Key) -> bool {
    matches!(
        key,
        Key::Table(_)
            | Key::TableRows(_)
            | Key::TableOrder
            | Key::MeasureOrder
            | Key::RelationshipOrder
            | Key::ColumnType(..)
            | Key::Measure(_)
            | Key::MeasureName(_)
            | Key::MeasureFormula(_)
            | Key::MeasureFormat(_)
            | Key::Relationship(_)
            | Key::TableDate(_)
            | Key::ColumnHidden(..)
            | Key::ColumnSummarize(..)
    )
}

/// Entity equality for snapshots: derived equality reports two identical NaN payloads as unequal,
/// which would retire an unchanged load inverse (CodeRabbit, #3412).
fn entities_equal(left: &Entity, right: &Entity) -> bool {
    left == right || format!("{left:?}") == format!("{right:?}")
}

fn entity_is(value: &Option<Entity>, expected: &Entity) -> bool {
    value.as_ref().is_some_and(|value| entities_equal(value, expected))
}

/// Whether a model/metadata entity's formula references the measure `target`.
fn entity_references_measure(model: &DataModel, entity: &Entity, target: &str) -> bool {
    match entity {
        Entity::Measure(Some(measure)) => measure.expr.as_ref().is_some_and(|expr| crate::cmd::dax::measure_references_target(model, expr, target)),
        Entity::MeasureFormula(_, Some(expr)) => crate::cmd::dax::measure_references_target(model, expr, target),
        Entity::MeasureFormula(formula, None) => {
            gridcraft_dax::parse_expression(formula).is_ok_and(|expr| crate::cmd::dax::measure_references_target(model, &expr, target))
        }
        _ => false,
    }
}

/// Whether a key records one of the collection orders rather than an entity value.
fn is_order_key(key: &Key) -> bool {
    matches!(key, Key::TableOrder | Key::MeasureOrder | Key::RelationshipOrder)
}

/// The order a joint restore applies its changes: whole-state snapshots first, then child changes
/// by write order, so a rebased snapshot is not overwritten by an older child inverse.
fn joint_cycle_order(cycle: &[Change]) -> Vec<&Change> {
    let mut ordered: Vec<&Change> = cycle.iter().collect();
    ordered.sort_by_key(|pending| (u8::from(!matches!(pending.key, Key::Model | Key::Metadata)), pending.write));
    ordered
}

/// Whether two keys refer to overlapping model entities, so a rollback of one may have to wait
/// for a write to the other. View toggles and unrelated entities do not overlap; a table's sort
/// and each per-column filter are independent keys (CodeRabbit, #3412).
fn overlaps(a: &Key, b: &Key) -> bool {
    if matches!(a, Key::Model | Key::Metadata) || matches!(b, Key::Model | Key::Metadata) {
        return true;
    }
    if let (Some(x), Some(y)) = (table_of(a), table_of(b)) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (measure_of(a), measure_of(b)) {
        return x == y;
    }
    match (a, b) {
        (Key::TableSort(x), Key::TableSort(y)) => x == y,
        (Key::TableFilter(x, xc), Key::TableFilter(y, yc)) => x == y && xc == yc,
        _ => a == b,
    }
}

/// Why a change cannot be applied yet: a live write will release it when taken back, or a
/// permanent write has superseded it so it can never be restored.
enum Blocker {
    Wait(u64),
    Superseded,
}

impl Writes {
    /// Stamps `changes` as the writes they make: each becomes the write its entity holds, and
    pub(crate) fn record(&mut self, changes: &mut [Change]) {
        for change in changes {
            change.previous = self.current.get(&change.key).copied().unwrap_or(0);
            self.next = self.next.saturating_add(1);
            change.write = self.next;
            self.current.insert(change.key.clone(), change.write);
            self.history.insert(change.write, change.clone());
        }
        self.prune_permanent();
    }

    /// The number of writes recorded so far: a change stamped above this was made after the point
    /// a snapshot of the log took (see [`crate::Session::restore_dax`]).
    pub(crate) fn recorded(&self) -> u64 {
        self.next
    }

    /// The write the whole-model entity currently holds.
    pub(crate) fn model_marker(&self) -> Option<u64> {
        self.current.get(&Key::Model).copied()
    }

    /// Removes the child stamps a layout-changing load replaces, returning them for the load
    /// marker to hold.
    pub(crate) fn take_child_stamps(&mut self) -> Vec<(Key, u64)> {
        let mut out = Vec::new();
        self.current.retain(|key, id| {
            if is_child_key(key) {
                out.push((key.clone(), *id));
                false
            } else {
                true
            }
        });
        for (_, id) in &out {
            self.taken_stamps.insert(*id);
        }
        out
    }

    /// The live load marker that currently parks `key`'s stamp, if any.
    fn parked_marker(&self, key: &Key) -> Option<u64> {
        self.layout_children
            .iter()
            .find(|(marker, stamps)| self.is_live(**marker) && stamps.iter().any(|(parked, _)| parked == key))
            .map(|(marker, _)| *marker)
    }

    /// Holds child stamps under the layout-changing load's marker write.
    pub(crate) fn hold_child_stamps(&mut self, marker: u64, stamps: Vec<(Key, u64)>) {
        self.taken_stamps.clear();
        if !stamps.is_empty() {
            self.layout_children.insert(marker, stamps);
        }
    }

    /// Whether this marker was already a permanent (ungrouped) write when it was recorded.
    pub(crate) fn marker_is_permanent(&self, marker: u64) -> bool {
        self.permanent.contains(&marker)
    }

    /// Releases stamps parked under a marker that can never be rolled back.
    pub(crate) fn release_parked(&mut self, marker: u64) {
        let mut done = HashSet::new();
        let mut queue = Vec::new();
        if let Some(stamps) = self.layout_children.remove(&marker) {
            for (_, id) in stamps {
                if let Some(stamp) = self.history.get(&id).cloned() {
                    queue.push(stamp);
                } else {
                    self.blocked.remove(&id);
                    if let Some(waiting) = self.deferred.remove(&id) {
                        queue.extend(waiting);
                    }
                }
            }
        }
        while let Some(change) = queue.pop() {
            self.supersede(&change, &mut done, &mut queue);
        }
    }

    /// Every view key any live or historical write touched, plus both toggles. A load resets the
    /// whole view and must claim these keys even when their current value is already `None`
    /// (CodeRabbit, #3412).
    pub(crate) fn view_targets(&self) -> Vec<ExplicitView> {
        let mut out = vec![ExplicitView::ShowHidden, ExplicitView::ShowImplicitMeasures];
        let mut seen: HashSet<String> = HashSet::new();
        let keys = self.current.keys().chain(self.history.values().map(|change| &change.key));
        for key in keys {
            let target = match key {
                Key::TableSort(table) => ExplicitView::TableSort(table.clone()),
                Key::TableFilter(table, column) => ExplicitView::TableFilter(table.clone(), column.clone()),
                _ => continue,
            };
            let identity = format!("{target:?}");
            if seen.insert(identity) {
                out.push(target);
            }
        }
        out
    }

    /// Every filter key any live or historical write touched for `table`; `clearFilters` claims
    /// these even when the table currently has no active filter (CodeRabbit, #3412).
    pub(crate) fn filter_targets(&self, table: &str) -> Vec<ExplicitView> {
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let keys = self.current.keys().chain(self.history.values().map(|change| &change.key));
        for key in keys {
            if let Key::TableFilter(name, column) = key
                && name.eq_ignore_ascii_case(table)
                && seen.insert(column.clone())
            {
                out.push(ExplicitView::TableFilter(table.to_string(), column.clone()));
            }
        }
        out
    }

    /// Whether write `id` is still held by a live group and can be taken back.
    fn is_live(&self, id: u64) -> bool {
        id != 0 && !self.permanent.contains(&id) && self.history.contains_key(&id)
    }

    /// Retires permanent IDs no rollback can reach: only the current write of a key and the
    /// previous write a live change can restore to are kept, so repeated edits with no open group
    /// do not grow the set the panic snapshot copies (CodeRabbit, #3412).
    fn prune_permanent(&mut self) {
        let mut keep: HashSet<u64> = self.current.values().copied().collect();
        keep.extend(self.taken_stamps.iter().copied());
        for (_, id) in self.layout_children.values().flatten() {
            keep.insert(*id);
        }
        for change in self.history.values() {
            if !self.permanent.contains(&change.write) {
                keep.insert(change.previous);
            }
        }
        self.permanent.retain(|id| keep.contains(id));
    }

    /// Marks writes that no open group can take back, so blocked rollbacks do not keep them alive.
    pub(crate) fn mark_permanent(&mut self, writes: &[Change]) {
        self.mark_permanent_with(writes, None, None, None);
    }

    /// Marks permanent writes while the committed head is available, so a pending measure
    /// removal waiting on a formula that just became reference-free is retried instead of retired.
    pub(crate) fn mark_permanent_with(
        &mut self,
        writes: &[Change],
        mut model: Option<&mut Option<DataModel>>,
        mut metadata: Option<&mut ModelMetadata>,
        mut view: Option<&mut ModelView>,
    ) {
        let mut released = Vec::new();
        let mut retired = Vec::new();
        for change in writes {
            self.permanent.insert(change.write);
            if let Key::Measure(name) = &change.key {
                let lower = name.to_ascii_lowercase();
                for key in [Key::MeasureFormula(lower.clone()), Key::MeasureFormat(lower)] {
                    if let Some(&id) = self.current.get(&key)
                        && id < change.write
                        && let Some(formula) = self.history.get(&id).cloned()
                    {
                        retired.push(formula);
                    }
                }
            }
            if let Some(stamps) = self.layout_children.remove(&change.write) {
                for (_, id) in stamps {
                    if let Some(stamp) = self.history.get(&id).cloned() {
                        retired.push(stamp);
                    } else {
                        self.blocked.remove(&id);
                        if let Some(waiting) = self.deferred.remove(&id) {
                            released.extend(waiting);
                        }
                    }
                }
            }
            // Permanent writes can never be rolled back, so their payloads are no longer needed.
            self.history.remove(&change.write);
            if let Some(waiting) = self.deferred.remove(&change.write) {
                released.extend(waiting);
            }
            if let Some(inverse) = self.blocked.remove(&change.previous) {
                retired.push(inverse);
            }
            if let Some(waiting) = self.deferred.remove(&change.previous) {
                released.extend(waiting);
            }
        }
        // Waiters cannot follow a permanent write; retry them, and retire only parked stamps.
        let stamps: HashSet<u64> = retired.iter().map(|change| change.write).collect();
        let mut done = HashSet::new();
        let mut queue = released;
        queue.extend(retired);
        while let Some(change) = queue.pop() {
            if !stamps.contains(&change.write)
                && let (Some(model), Some(metadata), Some(view)) = (model.as_deref_mut(), metadata.as_deref_mut(), view.as_deref_mut())
            {
                self.revert(&change, model, metadata, view);
                continue;
            }
            self.supersede(&change, &mut done, &mut queue);
        }
        self.prune_permanent();
    }

    /// A later child write of the model or metadata prevents a whole-state change. A live child
    /// write is waited for; a permanent one means the child survives the rollback, so the whole
    /// metadata must stay with the model that remains (CodeRabbit, #3412).
    fn child_blocker(&self, change: &Change) -> Option<Blocker> {
        let mut wait: Option<u64> = None;
        let mut permanent = false;
        for (key, id) in &self.current {
            if *id <= change.write || !is_child_key(key) {
                continue;
            }
            // A child inverse already deferred on this whole-model write depends on it: do not
            // let the model wait for the child it is about to release (CodeRabbit, #3412).
            if self.deferred.get(&change.write).is_some_and(|waiting| waiting.iter().any(|pending| pending.write == *id)) {
                continue;
            }
            if self.is_live(*id) {
                wait = Some(wait.map_or(*id, |current| current.max(*id)));
            } else if self.permanent.contains(id) {
                permanent = true;
            }
        }
        if let Some(id) = wait {
            Some(Blocker::Wait(id))
        } else if permanent {
            Some(Blocker::Superseded)
        } else {
            None
        }
    }

    /// Retires snapshot writes no surviving group owns, so a restored snapshot cannot wait on a
    /// live inverse whose group is already gone (CodeRabbit, #3412).
    pub(crate) fn retire_unowned(&mut self, owned: &HashSet<u64>) {
        let mut keep = owned.clone();
        // A blocked or deferred change is live rollback work even when its group token is gone.
        for waiting in self.blocked.values() {
            keep.insert(waiting.write);
        }
        for waiting in self.deferred.values().flatten() {
            keep.insert(waiting.write);
        }
        // A kept change may restore to its predecessor, so that write is still reachable.
        loop {
            let mut added = false;
            for change in self.history.values() {
                if keep.contains(&change.write) && change.previous != 0 && keep.insert(change.previous) {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        let retired: Vec<Change> =
            self.history.iter().filter(|(id, _)| !keep.contains(*id) && !self.permanent.contains(id)).map(|(_, change)| change.clone()).collect();
        self.mark_permanent(&retired);
    }

    /// Whether restoring a table's before snapshot would make a surviving date mark invalid.
    fn table_breaks_date_mark(&self, change: &Change, model: &Option<DataModel>, metadata: &ModelMetadata) -> bool {
        if !metadata.tables.iter().any(|table| table.date_column.is_some()) {
            return false;
        }
        let (Key::Table(name), Entity::Table(Some(candidate))) = (&change.key, &change.before) else { return false };
        let Some(mut probe) = model.clone() else { return false };
        let Some(index) = probe.table_index(name) else { return false };
        probe.tables[index] = candidate.clone();
        crate::cmd::dax::validate_loaded_date_tables(&probe, metadata).is_err()
    }

    /// The blocker for a date mark that a candidate restoration would invalidate.
    fn date_mark_blocker(&self, change: &Change, table: Option<&str>) -> Blocker {
        let mut wait: Option<u64> = None;
        for (key, id) in &self.current {
            if !matches!(key, Key::TableDate(_))
                || *id <= change.write
                || table.is_some_and(|table| !matches!(key, Key::TableDate(name) if name.eq_ignore_ascii_case(table)))
            {
                continue;
            }
            if self.is_live(*id) {
                wait = Some(wait.map_or(*id, |current| current.max(*id)));
            }
        }
        wait.map_or(Blocker::Superseded, Blocker::Wait)
    }

    /// Keeps a table addition reverted only while a surviving relationship still references it.
    fn table_dependency_blocker(&self, change: &Change, name: &str, model: &Option<DataModel>) -> Option<Blocker> {
        if !matches!(change.before, Entity::Table(None)) || !matches!(change.after, Entity::Table(Some(_))) {
            return None;
        }
        let model = model.as_ref()?;
        let mut wait: Option<u64> = None;
        for relationship in &model.relationships {
            if relationship.from_table.eq_ignore_ascii_case(name) || relationship.to_table.eq_ignore_ascii_case(name) {
                let key = Key::Relationship(RelKey::of(relationship));
                if let Some(&id) = self.current.get(&key)
                    && id > change.write
                {
                    if self.is_live(id) {
                        wait = Some(wait.map_or(id, |current| current.max(id)));
                    } else {
                        return Some(Blocker::Superseded);
                    }
                }
            }
        }
        wait.map(Blocker::Wait)
    }

    /// Validates a restored table's rows against surviving date marks and column types.
    fn table_rows_dependency_blocker(&self, change: &Change, name: &str, model: &Option<DataModel>, metadata: &ModelMetadata) -> Option<Blocker> {
        if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
            return Some(blocker);
        }
        if let Some(blocker) = self.parent_blocker(change, &Key::Table(name.to_string())) {
            return Some(blocker);
        }
        let Entity::TableRows(Some(rows)) = &change.before else { return None };
        let model = model.as_ref()?;
        let table = model.table_index(name)?;
        if metadata.tables.iter().any(|table| table.date_column.is_some()) {
            let mut probe = model.clone();
            probe.tables[table].rows = rows.clone();
            if crate::cmd::dax::validate_loaded_date_tables(&probe, metadata).is_err() && !self.paired_date_restore_valid(change, &probe, metadata) {
                return Some(self.date_mark_blocker(change, Some(name)));
            }
        }
        for row in rows {
            for (index, value) in row.iter().enumerate() {
                // The loader accepts rows with trailing cells past the columns, so a restored row
                // may carry cells that have no column to check a type against: only the columns
                // that exist are validated, and the accepted rows come back (CodeRabbit, #3412).
                let Some(column) = model.tables[table].columns.get(index) else { break };
                if column.data_type.as_deref().is_some_and(|kind| !crate::cmd::dax::model_value_fits(kind, value)) {
                    let key = Key::ColumnType(name.to_string(), column.name.to_ascii_lowercase());
                    if let Some(id) = self.current.get(&key).copied().filter(|id| *id > change.write) {
                        return Some(if self.is_live(id) { Blocker::Wait(id) } else { Blocker::Superseded });
                    }
                    // No type write followed the load: the loader accepted these rows for this
                    // type, so restoring them cannot violate a later type guarantee.
                }
            }
        }
        None
    }

    /// Restoring a column type must not leave rows that cannot be held as it: wait for a live
    /// row inverse from the same load or a later row write, or keep the type when a later row
    /// write is permanent; an older permanent row stamp is the accepted snapshot (CodeRabbit,
    /// #3412).
    fn column_type_rows_blocker(&self, change: &Change, table: &str, column: &str, declared: &str, model: &Option<DataModel>) -> Option<Blocker> {
        let model = model.as_ref()?;
        let table_index = model.table_index(table)?;
        let column_index = model.column_index(table_index, column)?;
        let incompatible = model.tables[table_index]
            .rows
            .iter()
            .any(|row| row.get(column_index).is_some_and(|value| !crate::cmd::dax::model_value_fits(declared, value)));
        if !incompatible {
            return None;
        }
        let rows_key = Key::TableRows(table.to_ascii_lowercase());
        let id = self.current.get(&rows_key).copied().filter(|id| *id != change.write)?;
        if id > change.write {
            return Some(if self.is_live(id) { Blocker::Wait(id) } else { Blocker::Superseded });
        }
        self.is_live(id).then_some(Blocker::Wait(id))
    }

    /// A measure removed by a recorded rename must not come back when a later equal-name claim
    /// holds the name it was renamed to: the claim owns the name, so the rename rollback is
    /// superseded (CodeRabbit, #3412). Only the recorded rename association identifies the
    /// occupant: a matching position and payload alone do not establish a rename.
    fn claimed_name_blocker(&self, change: &Change, model: &Option<DataModel>) -> Option<Blocker> {
        let target = change.rename_to.as_deref()?;
        let Entity::Measure(Some(removed)) = &change.before else { return None };
        let model = model.as_ref()?;
        let occupant = &model.measures[model.measure_index(target)?];
        if occupant.name.eq_ignore_ascii_case(&removed.name) {
            return None;
        }
        let mut wait: Option<u64> = None;
        let mut permanent = false;
        for (key, id) in &self.current {
            if !matches!(key, Key::MeasureName(name) if name.eq_ignore_ascii_case(&occupant.name)) || *id <= change.write {
                continue;
            }
            if self.is_live(*id) {
                wait = Some(wait.map_or(*id, |current| current.max(*id)));
            } else if self.permanent.contains(id) {
                permanent = true;
            }
        }
        if let Some(id) = wait { Some(Blocker::Wait(id)) } else { permanent.then_some(Blocker::Superseded) }
    }

    /// Whether a date-mark restore already waiting on this write makes these rows valid: when a
    /// load's row inverse and date-mark inverse validate each other, applying this write first
    /// breaks the cycle (CodeRabbit, #3412).
    fn paired_date_restore_valid(&self, change: &Change, probe: &DataModel, metadata: &ModelMetadata) -> bool {
        let Some(waiting) = self.deferred.get(&change.write) else { return false };
        waiting.iter().any(|pending| {
            let (Key::TableDate(name), Entity::TableDate(mark)) = (&pending.key, &pending.before) else { return false };
            let Some(table) = metadata.tables.iter().find(|table| table.name.eq_ignore_ascii_case(name)) else { return false };
            let mut candidate = metadata.clone();
            if let Some(entry) = candidate.tables.iter_mut().find(|entry| entry.name == table.name) {
                entry.date_column = mark.clone();
            }
            crate::cmd::dax::validate_loaded_date_tables(probe, &candidate).is_ok()
        })
    }

    /// The newest live write to one of the removed references, not merely any newer write.
    fn missing_reference_blocker(&self, change: &Change, missing: &[(String, String)]) -> Blocker {
        let mut wait: Option<u64> = None;
        for (table, name) in missing {
            let table = table.to_ascii_lowercase();
            let name = name.to_ascii_lowercase();
            for key in [Key::Table(table.clone()), Key::ColumnType(table.clone(), name.clone()), Key::Measure(name.clone()), Key::Model] {
                if let Some(&id) = self.current.get(&key)
                    && id != change.write
                    && self.is_live(id)
                {
                    wait = Some(wait.map_or(id, |current| current.max(id)));
                }
            }
        }
        wait.map_or(Blocker::Superseded, Blocker::Wait)
    }

    /// The newest live write that can release a restored formula's cycle or bind failure.
    fn formula_wait_blocker(&self, change: &Change) -> Blocker {
        let mut wait: Option<u64> = None;
        for (key, id) in &self.current {
            if *id <= change.write
                || !matches!(key, Key::MeasureFormula(_) | Key::Measure(_) | Key::MeasureName(_) | Key::Table(_) | Key::ColumnType(..) | Key::Model)
            {
                continue;
            }
            if self.is_live(*id) {
                wait = Some(wait.map_or(*id, |current| current.max(*id)));
            }
        }
        wait.map_or(Blocker::Superseded, Blocker::Wait)
    }

    /// Keeps a restored measure out when its formula would close a cycle with a later write.
    fn restored_measure_cycle_blocker(&self, change: &Change, name: &str, model: &Option<DataModel>) -> Option<Blocker> {
        let Entity::Measure(Some(measure)) = &change.before else { return None };
        if !matches!(&change.after, Entity::Measure(None | Some(_))) {
            return None;
        }
        let model = model.as_ref()?;
        let mut candidate = model.clone();
        if let Some(index) = candidate.measure_index(&measure.name) {
            candidate.measures[index] = measure.clone();
        } else {
            candidate.measures.insert(change.at.min(candidate.measures.len()), measure.clone());
        }
        let missing = crate::cmd::dax::formula_missing_references(&candidate, &measure.formula);
        if !missing.is_empty() {
            return Some(self.missing_reference_blocker(change, &missing));
        }
        if !crate::cmd::dax::introduces_measure_cycle(&candidate, name) {
            return None;
        }
        let mut wait: Option<u64> = None;
        for (key, id) in &self.current {
            if *id <= change.write || !matches!(key, Key::MeasureFormula(_) | Key::Measure(_) | Key::MeasureName(_)) || !self.is_live(*id) {
                continue;
            }
            // Only a later write whose payload contributes a reference to the restored measure
            // can close the cycle; an unrelated formula write must not hold the rollback forever
            // (CodeRabbit, #3412).
            let Some(written) = self.history.get(id) else { continue };
            if entity_references_measure(&candidate, &written.before, name) || entity_references_measure(&candidate, &written.after, name) {
                wait = Some(wait.map_or(*id, |current| current.max(*id)));
            }
        }
        Some(wait.map_or(Blocker::Superseded, Blocker::Wait))
    }

    /// Keeps a removed measure while a surviving dependent formula still refers to it.
    fn measure_dependency_blocker(&self, change: &Change, name: &str, model: &Option<DataModel>) -> Option<Blocker> {
        if !matches!(change.before, Entity::Measure(None)) || !matches!(change.after, Entity::Measure(Some(_))) {
            return None;
        }
        let model = model.as_ref()?;
        let mut wait: Option<u64> = None;
        let mut permanent = false;
        let consider = |id: u64, wait: &mut Option<u64>, permanent: &mut bool| {
            if id <= change.write {
                return;
            }
            if self.is_live(id) {
                *wait = Some((*wait).map_or(id, |current| current.max(id)));
            } else if self.permanent.contains(&id) {
                *permanent = true;
            }
        };
        for measure in &model.measures {
            if measure.name.eq_ignore_ascii_case(name) {
                continue;
            }
            let Some(expr) = measure.expr.as_ref() else { continue };
            let references = Binder::new(model).bind_measure(&measure.name).map_or_else(
                |_| crate::cmd::dax::measure_references_target(model, expr, name),
                |bound| bound.dependencies.iter().any(|dependency| dependency.eq_ignore_ascii_case(name)),
            );
            if !references {
                continue;
            }
            for key in [Key::Measure(measure.name.to_ascii_lowercase()), Key::MeasureFormula(measure.name.to_ascii_lowercase())] {
                if let Some(&id) = self.current.get(&key) {
                    consider(id, &mut wait, &mut permanent);
                }
            }
        }
        // A dependent a later group deleted still has a live inverse that will restore it; its
        // formula is in the write's before/after payload rather than the current model
        // (CodeRabbit, #3412).
        for (key, id) in &self.current {
            if !matches!(key, Key::Measure(_) | Key::MeasureName(_) | Key::MeasureFormula(_)) {
                continue;
            }
            let Some(written) = self.history.get(id) else { continue };
            if entity_references_measure(model, &written.before, name) || entity_references_measure(model, &written.after, name) {
                consider(*id, &mut wait, &mut permanent);
            }
        }
        if let Some(id) = wait {
            return Some(Blocker::Wait(id));
        }
        permanent.then_some(Blocker::Superseded)
    }

    /// A later write to `parent` (a whole model, metadata or table) supersedes a child change that
    /// still has the same value: wait for it when it is live, or report it superseded when a
    /// permanent write replaced the parent (CodeRabbit, #3412).
    fn parent_blocker(&self, change: &Change, parent: &Key) -> Option<Blocker> {
        let id = self.current.get(parent).copied().unwrap_or(0);
        if id <= change.write || id == change.write || id == 0 {
            return None;
        }
        if self.is_live(id) { Some(Blocker::Wait(id)) } else { Some(Blocker::Superseded) }
    }

    /// Dependencies the value-equality check alone would miss: a table removed while a surviving
    /// relationship references it, a measure removed under a dependent formula, a date mark
    /// restored on a non-date column, a column type restored into a replaced table, or a model
    /// removed while a later child edit is live (CodeRabbit, #3412).
    fn dependency_blocker(&self, change: &Change, model: &Option<DataModel>, metadata: &ModelMetadata) -> Option<Blocker> {
        match &change.key {
            Key::Model => {
                if let Some(blocker) = self.child_blocker(change) {
                    return Some(blocker);
                }
                // A load rollback must not restore rows that make a surviving date-table mark
                // invalid. Wait for the mark's live write, or keep the current model when the
                // mark is permanent (CodeRabbit, #3412).
                if let Entity::Model(Some(candidate)) = &change.before
                    && crate::cmd::dax::validate_loaded_date_tables(candidate, metadata).is_err()
                {
                    return Some(self.date_mark_blocker(change, None));
                }
                None
            }
            Key::Metadata => self.child_blocker(change),
            Key::TableRows(name) => self.table_rows_dependency_blocker(change, name, model, metadata),
            Key::Table(name) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                if self.table_breaks_date_mark(change, model, metadata) {
                    return Some(self.date_mark_blocker(change, Some(name)));
                }
                self.table_dependency_blocker(change, name, model)
            }
            Key::ColumnType(table, column) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                if let Some(blocker) = self.parent_blocker(change, &Key::Table(table.clone())) {
                    return Some(blocker);
                }
                // Restoring a non-date type under a surviving date-table mark would leave a mark
                // `markDateTable` refuses: wait for the mark's live write, or keep the type when
                // the mark is permanent (CodeRabbit, #3412).
                if let Entity::ColumnType(Some(declared)) = &change.before
                    && !crate::cmd::dax::model_type_is_date(declared)
                    && metadata.table(table).and_then(|table| table.date_column.as_deref()).is_some_and(|date| date.eq_ignore_ascii_case(column))
                {
                    if let Some(&id) = self.current.get(&Key::TableDate(table.to_ascii_lowercase()))
                        && id > change.write
                    {
                        return Some(if self.is_live(id) { Blocker::Wait(id) } else { Blocker::Superseded });
                    }
                    return Some(Blocker::Superseded);
                }
                if let Entity::ColumnType(Some(declared)) = &change.before
                    && let Some(blocker) = self.column_type_rows_blocker(change, table, column, declared, model)
                {
                    return Some(blocker);
                }
                None
            }
            Key::ColumnHidden(table, _) | Key::ColumnSummarize(table, _) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                let _ = table;
                self.parent_blocker(change, &Key::Metadata)
            }
            Key::TableDate(table) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                if let Some(blocker) = self.parent_blocker(change, &Key::Metadata) {
                    return Some(blocker);
                }
                // Restoring a mark must not put it on a column whose current type is not a date.
                if let Entity::TableDate(Some(column)) = &change.before
                    && let Some(model) = model.as_ref()
                    && let Some(table_index) = model.table_index(table)
                    && let Some(column_index) = model.column_index(table_index, column)
                {
                    let declared = model.tables[table_index].columns[column_index].data_type.as_deref();
                    let compatible = declared.is_none_or(crate::cmd::dax::model_type_is_date);
                    if compatible && crate::cmd::dax::validate_date_column(model, "dataModel.markDateTable", table_index, column_index).is_err() {
                        // A row inverse already waiting on this mark makes it valid once both are
                        // back: restore the mark first to break the cycle (CodeRabbit, #3412).
                        let paired = match &change.before {
                            Entity::TableDate(mark) => self.deferred.get(&change.write).is_some_and(|waiting| {
                                waiting.iter().any(|pending| match (&pending.key, &pending.before) {
                                    (Key::TableRows(name), Entity::TableRows(Some(rows))) if name.eq_ignore_ascii_case(table) => {
                                        let mut probe = model.clone();
                                        probe.tables[table_index].rows = rows.clone();
                                        let mut candidate = metadata.clone();
                                        if let Some(entry) = candidate.tables.iter_mut().find(|entry| entry.name.eq_ignore_ascii_case(table)) {
                                            entry.date_column = mark.clone();
                                        }
                                        crate::cmd::dax::validate_loaded_date_tables(&probe, &candidate).is_ok()
                                    }
                                    _ => false,
                                })
                            }),
                            _ => false,
                        };
                        if !paired {
                            for key in [Key::TableRows(table.to_string()), Key::Model] {
                                if let Some(&id) = self.current.get(&key)
                                    && id != change.write
                                {
                                    // A load records its row inverse before its date-mark inverse.
                                    // When the rows are still the invalid ones, wait for that earlier
                                    // row restoration rather than retiring the mark (CodeRabbit, #3412).
                                    return Some(if self.is_live(id) { Blocker::Wait(id) } else { Blocker::Superseded });
                                }
                            }
                            return Some(Blocker::Superseded);
                        }
                    }
                    if !compatible {
                        if let Some(&id) = self.current.get(&Key::ColumnType(table.to_ascii_lowercase(), column.to_ascii_lowercase()))
                            && id != change.write
                        {
                            if self.is_live(id) {
                                return Some(Blocker::Wait(id));
                            }
                            return Some(Blocker::Superseded);
                        }
                        if let Some(blocker) = self.parent_blocker(change, &Key::Table(table.to_ascii_lowercase())) {
                            return Some(blocker);
                        }
                        return Some(Blocker::Superseded);
                    }
                }
                None
            }
            Key::MeasureFormula(name) | Key::MeasureFormat(name) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                let blocker = self.parent_blocker(change, &Key::Measure(name.to_ascii_lowercase()));
                // Restoring a formula must not create a cycle with formulas another group wrote
                // since; wait for the newest live formula write, or keep the current formula when
                // no rollback can release the cycle (CodeRabbit, #3412).
                if blocker.is_none()
                    && matches!(&change.key, Key::MeasureFormula(_))
                    && let Entity::MeasureFormula(formula, expr) = &change.before
                    && let Some(model) = model.as_ref()
                    && let Some(index) = model.measure_index(name)
                {
                    let mut candidate = model.clone();
                    if let Some(measure) = candidate.measures.get_mut(index) {
                        measure.formula = formula.clone();
                        measure.expr = expr.clone();
                    }
                    if crate::cmd::dax::introduces_measure_cycle(&candidate, name) {
                        return Some(self.formula_wait_blocker(change));
                    }
                    // The restored text must still resolve: another group may have deleted the
                    // column or measure it names. Check that before binding, so a bind failure
                    // does not fall back to the newest unrelated write.
                    let missing = crate::cmd::dax::formula_missing_references(&candidate, formula);
                    if !missing.is_empty() {
                        return Some(self.missing_reference_blocker(change, &missing));
                    }
                    if let Err(error) = gridcraft_dax::bind_formula(&candidate, formula)
                        && !error.message.starts_with("unknown DAX function")
                    {
                        return Some(self.formula_wait_blocker(change));
                    }
                }
                blocker
            }
            Key::Relationship(_) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                // Restoring a relationship needs both endpoint tables and columns in the model.
                if let Entity::Relationship(Some(relationship)) = &change.before
                    && let Some(model) = model.as_ref()
                {
                    let present = |table: &str, column: &str| model.table_index(table).and_then(|index| model.column_index(index, column)).is_some();
                    if !present(&relationship.from_table, &relationship.from_column) || !present(&relationship.to_table, &relationship.to_column) {
                        return Some(Blocker::Superseded);
                    }
                }
                None
            }
            Key::Measure(name) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                let lower = name.to_ascii_lowercase();
                // A later equal-name claim owns the name: an earlier rename must not invert it
                // (CodeRabbit, #3412).
                if let Some(blocker) = self.parent_blocker(change, &Key::MeasureName(lower.clone())) {
                    return Some(blocker);
                }
                if let Some(blocker) = self.claimed_name_blocker(change, model) {
                    return Some(blocker);
                }
                for key in [Key::MeasureFormula(lower.clone()), Key::MeasureFormat(lower)] {
                    if let Some(blocker) = self.parent_blocker(change, &key) {
                        return Some(blocker);
                    }
                }
                if let Some(blocker) = self.restored_measure_cycle_blocker(change, name, model) {
                    return Some(blocker);
                }
                self.measure_dependency_blocker(change, name, model)
            }
            Key::MeasureName(name) => {
                if let Some(blocker) = self.parent_blocker(change, &Key::Model) {
                    return Some(blocker);
                }
                self.parent_blocker(change, &Key::Measure(name.to_ascii_lowercase()))
            }
            Key::TableOrder | Key::MeasureOrder | Key::RelationshipOrder => self.parent_blocker(change, &Key::Model),
            _ => None,
        }
    }

    /// Puts `change`'s `before` value back, but only while its write is the write the entity
    /// holds: an edit another group made since stands, even one that left the same value
    /// (CodeRabbit, #3412).
    pub(crate) fn revert(&mut self, change: &Change, model: &mut Option<DataModel>, metadata: &mut ModelMetadata, view: &mut ModelView) {
        // Deferred changes are drained in a loop: a long chain of writes to one measure must not
        // add one stack frame per write (CodeRabbit, #3412).
        let mut queue = vec![change.clone()];
        // A deferred change is retried when the write that held its target is taken back, so only
        // a change whose value was actually restored is done. Remembering every attempted change
        // would drop that retry (CodeRabbit, #3412).
        let mut done = HashSet::new();
        while let Some(change) = queue.pop() {
            if done.contains(&change.write) {
                continue;
            }
            let current = self.current.get(&change.key).copied().unwrap_or(0);
            if current != change.write {
                // A later write holds the entity: wait for it only when some live group can
                // still take it back; a permanent write would never release this change.
                if self.is_live(current) || self.parked_marker(&change.key).is_some() {
                    self.blocked.entry(change.write).or_insert_with(|| change.clone());
                } else {
                    // No live group can take the current write back, so this inverse can never run:
                    // retire it, but re-queue writes waiting on it so they can be superseded.
                    if let Some(waiting) = self.deferred.remove(&change.write) {
                        queue.extend(waiting);
                    }
                    if let Some(inverse) = self.blocked.remove(&change.write) {
                        queue.push(inverse);
                    }
                    self.supersede(&change, &mut done, &mut queue);
                }
                continue;
            }
            match self.dependency_blocker(&change, model, metadata) {
                Some(Blocker::Wait(id)) => {
                    // A cycle of inverses, each waiting on the next, only a joint restore can
                    // satisfy: apply the whole cycle when its combined before-state is valid
                    // (CodeRabbit, #3412).
                    if let Some(cycle) = self.wait_cycle(&change, id)
                        && self.joint_restore_is_valid(&cycle, model, metadata)
                    {
                        let before_restore = model.clone();
                        for pending in joint_cycle_order(&cycle) {
                            write(model, metadata, view, &pending.key, pending.before.clone(), pending.at);
                        }
                        for pending in cycle.iter().filter(|pending| pending.key == Key::Model) {
                            self.overlay_surviving_entities(model, pending.write, &cycle, &before_restore, metadata, view);
                        }
                        for pending in &cycle {
                            self.finish_reverted(pending, &mut done, &mut queue);
                        }
                        continue;
                    }
                    self.deferred.entry(id).or_default().push(change);
                    continue;
                }
                Some(Blocker::Superseded) => {
                    self.supersede(&change, &mut done, &mut queue);
                    continue;
                }
                None => {}
            }
            if is_order_key(&change.key) {
                write(model, metadata, view, &change.key, change.before.clone(), change.at);
                self.finish_reverted(&change, &mut done, &mut queue);
                continue;
            }
            if entity_is(&read(model, metadata, view, &change.key), &change.before) {
                // Entity inverses already restored this write's before-state, so the load marker
                // becomes its predecessor without deferring (CodeRabbit, #3412).
                self.finish_reverted(&change, &mut done, &mut queue);
                continue;
            }
            // A whole-measure inverse after a case-only rename: the newer explicit formula/format
            // inverses already restored those fields, so only the old spelling remains to restore.
            let explicit_restored = match (&change.before, &change.after, read(model, metadata, view, &change.key)) {
                (Entity::Measure(Some(before)), Entity::Measure(Some(_)), Some(Entity::Measure(Some(current)))) => {
                    current.name.eq_ignore_ascii_case(&before.name) && current.formula == before.formula && current.format == before.format
                }
                _ => false,
            };
            if explicit_restored {
                write(model, metadata, view, &change.key, change.before.clone(), change.at);
                if entity_is(&read(model, metadata, view, &change.key), &change.before) {
                    self.finish_reverted(&change, &mut done, &mut queue);
                    continue;
                }
            }
            if !entity_is(&read(model, metadata, view, &change.key), &change.after) {
                // A whole-model write whose value a child edit since replaced, or a target a
                // later write removed, stays pending: retry it when that write is taken back
                // (CodeRabbit, #3412).
                self.defer(&change, &mut done, &mut queue);
                continue;
            }
            write(model, metadata, view, &change.key, change.before.clone(), change.at);
            if !entity_is(&read(model, metadata, view, &change.key), &change.before) {
                // The restoration did not reach its target (the table or column it needs is
                // gone): keep the write pending until the write that holds the target goes.
                self.defer(&change, &mut done, &mut queue);
                continue;
            }
            self.finish_reverted(&change, &mut done, &mut queue);
        }
    }

    /// Completes a reverted change: advances the entity's current write to the previous one and
    /// releases the changes waiting for this write or for the write it replaced.
    fn finish_reverted(&mut self, change: &Change, done: &mut HashSet<u64>, queue: &mut Vec<Change>) {
        if change.key == Key::Model
            && let Some(stamps) = self.layout_children.remove(&change.write)
        {
            for (key, id) in stamps {
                if self.history.contains_key(&id) || self.permanent.contains(&id) {
                    self.current.insert(key, id);
                    if let Some(waiting) = self.blocked.remove(&id) {
                        queue.push(waiting);
                    }
                }
            }
        }
        done.insert(change.write);
        if change.previous == 0 {
            self.current.remove(&change.key);
        } else {
            self.current.insert(change.key.clone(), change.previous);
        }
        if let Some(waiting) = self.blocked.remove(&change.previous) {
            queue.push(waiting);
        }
        if let Some(waiting) = self.deferred.remove(&change.write) {
            queue.extend(waiting);
        }
        // This write has been reverted, so its payload is no longer needed as a blocker.
        self.history.remove(&change.write);
        self.prune_permanent();
    }

    /// Retires a change a permanent parent write superseded: it is never applied, and nothing
    /// waits for it again.
    fn supersede(&mut self, change: &Change, done: &mut HashSet<u64>, queue: &mut Vec<Change>) {
        done.insert(change.write);
        if let Some(stamps) = self.layout_children.remove(&change.write) {
            for (_, id) in stamps {
                if let Some(stamp) = self.history.get(&id).cloned() {
                    queue.push(stamp);
                } else {
                    self.blocked.remove(&id);
                    if let Some(waiting) = self.deferred.remove(&id) {
                        queue.extend(waiting);
                    }
                }
            }
        }
        if self.current.get(&change.key) == Some(&change.write) {
            self.current.remove(&change.key);
        }
        self.history.remove(&change.write);
        if let Some(waiting) = self.deferred.remove(&change.write) {
            queue.extend(waiting);
        }
        if let Some(waiting) = self.blocked.remove(&change.previous) {
            queue.push(waiting);
        }
        self.prune_permanent();
    }

    /// Parks `change` until the newest later live write that still holds a target it overlaps is
    /// taken back. A write with no such blocker is superseded by a permanent write: it is retired
    /// without applying.
    fn defer(&mut self, change: &Change, done: &mut HashSet<u64>, queue: &mut Vec<Change>) {
        let blocker = self
            .history
            .iter()
            .filter(|(id, later)| {
                **id > change.write
                    && later.key != change.key
                    && overlaps(&change.key, &later.key)
                    && self.current.get(&later.key) == Some(id)
                    && !self.permanent.contains(id)
            })
            .max_by_key(|(id, _)| **id)
            .map(|(id, _)| *id);
        if let Some(blocker) = blocker {
            self.deferred.entry(blocker).or_default().push(change.clone());
        } else {
            self.supersede(change, done, queue);
        }
    }

    /// The chain of deferred changes that wait, one on the next, back on `change`'s write, plus
    /// any deferred changes waiting on a member of the cycle (restoring the cycle releases them,
    /// so they are validated and restored together).
    fn wait_cycle(&self, change: &Change, first: u64) -> Option<Vec<Change>> {
        let mut cycle = vec![change.clone()];
        let mut write = first;
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(write) {
                return None;
            }
            if write == change.write {
                break;
            }
            let (next, blocker) = self.deferred.iter().find_map(|(blocker, waiting)| {
                waiting
                    .iter()
                    .find(|pending| pending.write == write && self.current.get(&pending.key) == Some(&pending.write))
                    .map(|pending| (pending.clone(), *blocker))
            })?;
            cycle.push(next);
            write = blocker;
        }
        loop {
            let ids: HashSet<u64> = cycle.iter().map(|pending| pending.write).collect();
            let mut added = false;
            for (blocker, waiting) in &self.deferred {
                if !ids.contains(blocker) {
                    continue;
                }
                for pending in waiting {
                    // Whole-state snapshots must not join the joint restore: writing the old
                    // metadata/model snapshot would overwrite a child write owned by a surviving
                    // group (CodeRabbit, #3412).
                    if !matches!(pending.key, Key::Model | Key::Metadata)
                        && self.current.get(&pending.key) == Some(&pending.write)
                        && !cycle.iter().any(|member| member.write == pending.write)
                    {
                        cycle.push(pending.clone());
                        added = true;
                    }
                }
            }
            if !added {
                break;
            }
        }
        Some(cycle)
    }

    /// Re-applies surviving child writes newer than a whole-model snapshot, so a joint restore
    /// cannot drop an entity a later permanent write owns (CodeRabbit, #3412).
    fn overlay_surviving_entities(
        &self,
        target: &mut Option<DataModel>,
        model_write: u64,
        cycle: &[Change],
        current_model: &Option<DataModel>,
        metadata: &ModelMetadata,
        view: &ModelView,
    ) {
        let cycle_keys: HashSet<&Key> = cycle.iter().map(|pending| &pending.key).collect();
        let mut later: Vec<(u64, &Key)> = self
            .current
            .iter()
            .filter(|(key, id)| {
                **id > model_write
                    && !cycle_keys.contains(key)
                    && matches!(
                        key,
                        Key::Table(_)
                            | Key::TableRows(_)
                            | Key::TableOrder
                            | Key::MeasureOrder
                            | Key::RelationshipOrder
                            | Key::ColumnType(..)
                            | Key::Measure(_)
                            | Key::MeasureName(_)
                            | Key::MeasureFormula(_)
                            | Key::MeasureFormat(_)
                            | Key::Relationship(_)
                    )
            })
            .map(|(key, id)| (*id, key))
            .collect();
        later.sort_unstable_by_key(|(id, _)| *id);
        let mut dummy_metadata = metadata.clone();
        let mut dummy_view = view.clone();
        for (_, key) in later {
            if let Some(entity) = read(current_model, metadata, view, key) {
                // Missing tables, measures and relationships insert at their live position, not
                // at zero, so several later additions keep the order the session shows.
                let at = match key {
                    Key::Table(name) => current_model.as_ref().and_then(|model| model.table_index(name)).unwrap_or(0),
                    Key::Measure(name) => current_model.as_ref().and_then(|model| model.measure_index(name)).unwrap_or(0),
                    Key::Relationship(relationship) => {
                        current_model.as_ref().and_then(|model| model.relationships.iter().position(|entry| relationship.matches(entry))).unwrap_or(0)
                    }
                    _ => 0,
                };
                write(target, &mut dummy_metadata, &mut dummy_view, key, entity, at);
            }
        }
    }

    /// Whether every measure formula that resolves after a restore also resolved before it: a
    /// joint restore must not leave a surviving dependent measure without its prerequisite. A
    /// formula restored by a cycle member is exempt only for references its own restored text
    /// already left unresolved in the pre-rollback model (CodeRabbit, #3412).
    fn measure_dependencies_preserved(before: &Option<DataModel>, after: &DataModel, cycle: &[Change]) -> bool {
        let Some(before_model) = before.as_ref() else { return true };
        let mut restored: HashMap<String, String> = HashMap::new();
        for pending in cycle {
            match (&pending.key, &pending.before) {
                (Key::Measure(_), Entity::Measure(Some(measure))) => {
                    restored.insert(measure.name.to_ascii_lowercase(), measure.formula.clone());
                }
                (Key::MeasureFormula(name), Entity::MeasureFormula(formula, _)) => {
                    restored.insert(name.to_ascii_lowercase(), formula.clone());
                }
                (Key::Model, Entity::Model(Some(model))) => {
                    for measure in &model.measures {
                        restored.insert(measure.name.to_ascii_lowercase(), measure.formula.clone());
                    }
                }
                _ => {}
            }
        }
        for measure in &after.measures {
            let missing = crate::cmd::dax::formula_missing_references(after, &measure.formula);
            if missing.is_empty() {
                continue;
            }
            let key = measure.name.to_ascii_lowercase();
            let cycle_restored = restored.get(&key).is_some_and(|formula| formula == &measure.formula);
            let before_missing = if cycle_restored {
                crate::cmd::dax::formula_missing_references(before_model, &measure.formula)
            } else {
                let Some(previous) = before_model.measures.iter().find(|old| old.name.eq_ignore_ascii_case(&measure.name)) else {
                    return false;
                };
                crate::cmd::dax::formula_missing_references(before_model, &previous.formula)
            };
            if missing.iter().any(|reference| !before_missing.contains(reference)) {
                return false;
            }
        }
        true
    }

    /// Whether restoring every change of a wait cycle together leaves valid state: each entity
    /// reads back its before-value, the surviving date marks hold, and restored rows satisfy the
    /// column types that survive or are restored with the cycle.
    fn joint_restore_is_valid(&self, cycle: &[Change], model: &Option<DataModel>, metadata: &ModelMetadata) -> bool {
        let mut candidate_model = model.clone();
        let mut candidate_metadata = metadata.clone();
        let mut candidate_view = ModelView::default();
        for pending in joint_cycle_order(cycle) {
            write(&mut candidate_model, &mut candidate_metadata, &mut candidate_view, &pending.key, pending.before.clone(), pending.at);
        }
        let model_in_cycle = cycle.iter().any(|pending| pending.key == Key::Model);
        let children_in_cycle = cycle.iter().any(|pending| pending.key != Key::Model && pending.key != Key::Metadata);
        if !cycle.iter().all(|pending| {
            if model_in_cycle && children_in_cycle && pending.key == Key::Model {
                return true;
            }
            entity_is(&read(&candidate_model, &candidate_metadata, &candidate_view, &pending.key), &pending.before)
        }) {
            return false;
        }
        if model_in_cycle {
            for pending in cycle.iter().filter(|pending| pending.key == Key::Model) {
                self.overlay_surviving_entities(&mut candidate_model, pending.write, cycle, model, metadata, &ModelView::default());
            }
        }
        let Some(candidate_model) = candidate_model.as_ref() else { return false };
        if model_in_cycle && children_in_cycle {
            // A whole-model inverse's before-value predates the cycle's child inverses; rebase
            // it against them instead of requiring the conflicting snapshot (CodeRabbit, #3412).
            let mut children: Vec<&Change> = cycle.iter().filter(|pending| pending.key != Key::Model && pending.key != Key::Metadata).collect();
            children.sort_by_key(|pending| pending.write);
            for pending in cycle.iter().filter(|pending| pending.key == Key::Model) {
                let Entity::Model(before) = &pending.before else { return false };
                let mut expected = before.clone();
                let mut dummy_metadata = ModelMetadata::default();
                let mut dummy_view = ModelView::default();
                for child in &children {
                    write(&mut expected, &mut dummy_metadata, &mut dummy_view, &child.key, child.before.clone(), child.at);
                }
                self.overlay_surviving_entities(&mut expected, pending.write, cycle, model, metadata, &ModelView::default());
                if !entity_is(&Some(Entity::Model(Some(candidate_model.clone()))), &Entity::Model(expected)) {
                    return false;
                }
            }
        }
        if crate::cmd::dax::validate_loaded_date_tables(candidate_model, &candidate_metadata).is_err() {
            return false;
        }
        if !Self::measure_dependencies_preserved(model, candidate_model, cycle) {
            return false;
        }
        for pending in cycle {
            let (Key::TableRows(table), Entity::TableRows(Some(rows))) = (&pending.key, &pending.before) else { continue };
            let Some(table_index) = candidate_model.table_index(table) else { return false };
            let candidate_table = &candidate_model.tables[table_index];
            for row in rows {
                for (index, value) in row.iter().enumerate() {
                    let Some(column) = candidate_table.columns.get(index) else { break };
                    let Some(kind) = column.data_type.as_deref() else { continue };
                    if crate::cmd::dax::model_value_fits(kind, value) {
                        continue;
                    }
                    let key = Key::ColumnType(candidate_table.name.to_ascii_lowercase(), column.name.to_ascii_lowercase());
                    if cycle.iter().any(|member| member.key == key) {
                        continue;
                    }
                    let current_type = self.current.get(&key).copied().unwrap_or(0);
                    if current_type > pending.write {
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// The changes that take `after` back to `before` for the model.
pub(crate) fn model_changes(before: &Option<DataModel>, after: Option<&DataModel>) -> Vec<Change> {
    let mut out = Vec::new();
    match (before.as_ref(), after) {
        (None, None) => {}
        (Some(before), Some(after)) => {
            if before == after {
                return out;
            }
            model_entities(before, after, &mut out);

            // A change no entity explains (tables or measures re-ordered by a load) is the whole
            // model's.
            if out.is_empty() {
                out.push(Change::new(Key::Model, Entity::Model(Some(before.clone())), Entity::Model(Some(after.clone())), 0));
            }
        }
        _ => out.push(Change::new(Key::Model, Entity::Model(before.clone()), Entity::Model(after.cloned()), 0)),
    }
    out
}

/// A whole-model replacement a load records even when the loaded model equals the current one: a
/// later load in another document then owns the model write, so an earlier group's rollback does
/// not unload it (CodeRabbit, #3412).
pub(crate) fn load_model_change(before: &Option<DataModel>, after: Option<&DataModel>) -> Change {
    Change::new(Key::Model, Entity::Model(before.clone()), Entity::Model(after.cloned()), 0)
}

/// A whole-metadata replacement a load records, alongside [`load_model_change`].
pub(crate) fn load_metadata_change(before: &ModelMetadata, after: &ModelMetadata) -> Change {
    Change::new(Key::Metadata, Entity::Metadata(before.clone()), Entity::Metadata(after.clone()), 0)
}

/// An explicit model field a command assigned, recorded even when the value did not change.
#[derive(Clone, Debug)]
pub(crate) enum ExplicitModel {
    MeasureName(String),
    MeasureFormula(String),
    MeasureFormat(String),
    ColumnType { table: String, column: String },
}

/// A metadata entry a command assigned explicitly, so an unchanged value still records a write
/// (CodeRabbit, #3412).
#[derive(Clone, Debug)]
pub(crate) enum ExplicitMeta {
    TableDate(String),
    ColumnHidden(String, String),
    ColumnSummarize(String, String),
}

/// A Data View setting a command assigned explicitly, so an unchanged value still records a write
/// (CodeRabbit, #3412).
#[derive(Clone, Debug)]
pub(crate) enum ExplicitView {
    TableSort(String),
    TableFilter(String, String),
    ShowHidden,
    ShowImplicitMeasures,
}

impl Change {
    /// Whether this change already records the named explicit model target.
    pub(crate) fn is_explicit_model(&self, target: &ExplicitModel) -> bool {
        match (&self.key, target) {
            (Key::MeasureFormula(name), ExplicitModel::MeasureFormula(target)) => name.eq_ignore_ascii_case(target),
            (Key::MeasureFormat(name), ExplicitModel::MeasureFormat(target)) => name.eq_ignore_ascii_case(target),
            (Key::Measure(name), ExplicitModel::MeasureName(target)) => name.eq_ignore_ascii_case(target),
            (Key::ColumnType(table, column), ExplicitModel::ColumnType { table: target_table, column: target_column }) => {
                table.eq_ignore_ascii_case(target_table) && column.eq_ignore_ascii_case(target_column)
            }
            _ => false,
        }
    }

    /// Whether this change is the named metadata entry's.
    pub(crate) fn is_metadata(&self, target: &ExplicitMeta) -> bool {
        match (&self.key, target) {
            (Key::TableDate(name), ExplicitMeta::TableDate(table)) => name.eq_ignore_ascii_case(table),
            (Key::ColumnHidden(table, column), ExplicitMeta::ColumnHidden(target_table, target_column))
            | (Key::ColumnSummarize(table, column), ExplicitMeta::ColumnSummarize(target_table, target_column)) => {
                table.eq_ignore_ascii_case(target_table) && column.eq_ignore_ascii_case(target_column)
            }
            _ => false,
        }
    }

    /// Whether this change is the named Data View setting.
    pub(crate) fn is_view(&self, target: &ExplicitView) -> bool {
        match (&self.key, target) {
            (Key::TableSort(name), ExplicitView::TableSort(table)) => name.eq_ignore_ascii_case(table),
            (Key::TableFilter(table, column), ExplicitView::TableFilter(target_table, target_column)) => {
                table.eq_ignore_ascii_case(target_table) && column.eq_ignore_ascii_case(target_column)
            }
            (Key::ShowHidden, ExplicitView::ShowHidden) | (Key::ShowImplicitMeasures, ExplicitView::ShowImplicitMeasures) => true,
            _ => false,
        }
    }
}

/// Records an explicitly assigned measure name even when the assignment left the same name. The
/// record is name ownership only: reverting it cannot restore a formula or format value.
pub(crate) fn explicit_measure_name_change(before: &Option<DataModel>, after: &DataModel, name: &str) -> Option<Change> {
    let before = before.as_ref()?;
    let at = after.measure_index(name)?;
    before.measures.get(at)?;
    Some(Change::new(Key::MeasureName(name.to_ascii_lowercase()), Entity::MeasureName, Entity::MeasureName, at))
}

/// Marks the removed-measure change a rename produced with the name it was renamed to, so a rollback
/// only lets a later name claim block that genuine rename.
pub(crate) fn mark_measure_rename(before: &Option<DataModel>, after: &DataModel, name: &str, changes: &mut [Change]) {
    let Some(before) = before.as_ref() else { return };
    let Some(at) = after.measure_index(name) else { return };
    let Some(was) = before.measures.get(at) else { return };
    if was.name.eq_ignore_ascii_case(name) {
        return;
    }
    let old = was.name.to_ascii_lowercase();
    let target = name.to_ascii_lowercase();
    for change in changes.iter_mut() {
        if matches!(&change.key, Key::Measure(key) if *key == old) {
            change.rename_to = Some(target.clone());
        }
    }
}

/// Records an explicitly assigned measure formula even when its value did not change: the write's
/// identity is what lets a later rollback put back the right value (CodeRabbit, #3412).
pub(crate) fn explicit_measure_formula_change(before: &Option<DataModel>, after: &DataModel, name: &str) -> Option<Change> {
    let before = before.as_ref()?;
    let at = before.measure_index(name)?;
    let was = before.measures.get(at)?;
    let is = after.measures.get(after.measure_index(name)?)?;
    Some(Change::new(
        Key::MeasureFormula(name.to_ascii_lowercase()),
        Entity::MeasureFormula(was.formula.clone(), was.expr.clone()),
        Entity::MeasureFormula(is.formula.clone(), is.expr.clone()),
        at,
    ))
}

/// Records an explicitly assigned measure format even when its value did not change (CodeRabbit,
/// #3412).
pub(crate) fn explicit_measure_format_change(before: &Option<DataModel>, after: &DataModel, name: &str) -> Option<Change> {
    let before = before.as_ref()?;
    let at = before.measure_index(name)?;
    let was = before.measures.get(at)?;
    let is = after.measures.get(after.measure_index(name)?)?;
    Some(Change::new(
        Key::MeasureFormat(name.to_ascii_lowercase()),
        Entity::MeasureFormat(was.format.clone()),
        Entity::MeasureFormat(is.format.clone()),
        at,
    ))
}

/// Records an explicitly assigned column type even when its value did not change (CodeRabbit,
/// #3412).
pub(crate) fn explicit_column_type_change(before: &Option<DataModel>, after: &DataModel, table: &str, column: &str) -> Option<Change> {
    let before = before.as_ref()?;
    let before_table = before.table_index(table)?;
    let at = before.column_index(before_table, column)?;
    let was = before.tables[before_table].columns[at].data_type.clone();
    let after_table = after.table_index(table)?;
    let after_column = after.column_index(after_table, column)?;
    let is = after.tables[after_table].columns[after_column].data_type.clone();
    Some(Change::new(Key::ColumnType(table.to_ascii_lowercase(), column.to_ascii_lowercase()), Entity::ColumnType(was), Entity::ColumnType(is), at))
}

/// Records an explicitly assigned metadata entry even when its value did not change (CodeRabbit,
/// #3412). `None` when either side has no such entry: the diff already records that difference.
pub(crate) fn explicit_metadata_change(before: &ModelMetadata, after: &ModelMetadata, target: &ExplicitMeta) -> Option<Change> {
    match target {
        ExplicitMeta::TableDate(table) => {
            let (was, is) = (before.table(table)?, after.table(table)?);
            Some(Change::new(
                Key::TableDate(table.to_ascii_lowercase()),
                Entity::TableDate(was.date_column.clone()),
                Entity::TableDate(is.date_column.clone()),
                0,
            ))
        }
        ExplicitMeta::ColumnHidden(table, column) => {
            let (was, is) = (before.column(table, column)?, after.column(table, column)?);
            Some(Change::new(
                Key::ColumnHidden(table.to_ascii_lowercase(), column.to_ascii_lowercase()),
                Entity::ColumnHidden(was.hidden),
                Entity::ColumnHidden(is.hidden),
                0,
            ))
        }
        ExplicitMeta::ColumnSummarize(table, column) => {
            let (was, is) = (before.column(table, column)?, after.column(table, column)?);
            Some(Change::new(
                Key::ColumnSummarize(table.to_ascii_lowercase(), column.to_ascii_lowercase()),
                Entity::ColumnSummarize(was.summarize_by.clone()),
                Entity::ColumnSummarize(is.summarize_by.clone()),
                0,
            ))
        }
    }
}

/// Records an explicitly assigned Data View setting even when its value did not change
/// (CodeRabbit, #3412).
pub(crate) fn explicit_view_change(before: &ModelView, after: &ModelView, target: &ExplicitView) -> Change {
    match target {
        ExplicitView::TableSort(table) => {
            let name = table.to_ascii_lowercase();
            Change::new(
                Key::TableSort(name.clone()),
                Entity::TableSort(before.tables.get(&name).and_then(|state| state.sort.clone())),
                Entity::TableSort(after.tables.get(&name).and_then(|state| state.sort.clone())),
                0,
            )
        }
        ExplicitView::TableFilter(table, column) => {
            let name = table.to_ascii_lowercase();
            let column_key = column.to_ascii_lowercase();
            let at = after
                .tables
                .get(&name)
                .and_then(|state| state.filters.iter().position(|filter| filter.column.eq_ignore_ascii_case(column)))
                .unwrap_or(0);
            let find = |view: &ModelView| {
                view.tables.get(&name).and_then(|state| state.filters.iter().find(|filter| filter.column.eq_ignore_ascii_case(column)).cloned())
            };
            let was_filter = find(before);
            let is_filter = find(after);
            Change::new(Key::TableFilter(name, column_key), Entity::TableFilter(was_filter), Entity::TableFilter(is_filter), at)
        }
        ExplicitView::ShowHidden => Change::new(Key::ShowHidden, Entity::ShowHidden(before.show_hidden), Entity::ShowHidden(after.show_hidden), 0),
        ExplicitView::ShowImplicitMeasures => Change::new(
            Key::ShowImplicitMeasures,
            Entity::ShowImplicitMeasures(before.show_implicit_measures),
            Entity::ShowImplicitMeasures(after.show_implicit_measures),
            0,
        ),
    }
}

/// Appends one change per table, column type, measure and relationship the two models differ in.
/// A table whose columns and rows match is compared column type by column type; any other
/// difference is a change of the whole table.
///
/// A collection's removed entities are emitted before its other changes and by descending index:
/// a rollback reverts the newest change first, so the removals come back by ascending index and
/// the entities end up in their original order (CodeRabbit, #3412). Editing additions before the
/// removals would instead insert each entity at an index the still-present addition shifted.
fn model_entities(before: &DataModel, after: &DataModel, out: &mut Vec<Change>) {
    // Tables: a load's reorder of surviving tables is its own change, so a content edit never
    // moves an entity and a reorder rolls back with the content changes (CodeRabbit, #3412).
    let before_tables: Vec<String> = before.tables.iter().map(|table| table.name.to_ascii_lowercase()).collect();
    let after_tables: Vec<String> = after.tables.iter().map(|table| table.name.to_ascii_lowercase()).collect();
    let mut collection: Vec<Change> = Vec::new();
    if relative_order_changed(&before_tables, &after_tables) {
        collection.push(Change::new(Key::TableOrder, Entity::TableOrder(before_tables.clone()), Entity::TableOrder(after_tables.clone()), 0));
    }
    let mut removed: Vec<Change> = Vec::new();
    let mut changed: Vec<Change> = Vec::new();
    for name in names_union(before.tables.iter().map(|table| &table.name), after.tables.iter().map(|table| &table.name)) {
        let found = (before.table_index(&name), after.table_index(&name));
        let at = found.0.or(found.1).unwrap_or(0);
        let (was, is) = (found.0.map(|i| &before.tables[i]), found.1.map(|i| &after.tables[i]));
        match (was, is) {
            (Some(was), Some(is)) => {
                if was == is {
                    continue;
                }
                if same_table_shape(was, is) {
                    if !rows_equal(&was.rows, &is.rows) {
                        changed.push(Change::new(
                            Key::TableRows(name.clone()),
                            Entity::TableRows(Some(was.rows.clone())),
                            Entity::TableRows(Some(is.rows.clone())),
                            at,
                        ));
                    }
                    column_types(&name, was, is, &mut changed);
                } else {
                    changed.push(Change::new(Key::Table(name), Entity::Table(Some(was.clone())), Entity::Table(Some(is.clone())), at));
                }
            }
            (Some(was), None) => removed.push(Change::new(Key::Table(name), Entity::Table(Some(was.clone())), Entity::Table(None), at)),
            (None, Some(is)) => changed.push(Change::new(Key::Table(name), Entity::Table(None), Entity::Table(Some(is.clone())), at)),
            (None, None) => {}
        }
    }
    collection.extend(removed.drain(..).rev());
    collection.extend(changed);
    out.extend(collection);

    // Measures: formula and format are separate keys so one group's format edit cannot take
    // ownership of another group's formula edit (CodeRabbit, #3412).
    let before_measures: Vec<String> = before.measures.iter().map(|measure| measure.name.to_ascii_lowercase()).collect();
    let after_measures: Vec<String> = after.measures.iter().map(|measure| measure.name.to_ascii_lowercase()).collect();
    let mut collection: Vec<Change> = Vec::new();
    if relative_order_changed(&before_measures, &after_measures) {
        collection.push(Change::new(
            Key::MeasureOrder,
            Entity::MeasureOrder(before_measures.clone()),
            Entity::MeasureOrder(after_measures.clone()),
            0,
        ));
    }
    let mut removed: Vec<Change> = Vec::new();
    let mut changed: Vec<Change> = Vec::new();
    for name in names_union(before.measures.iter().map(|measure| &measure.name), after.measures.iter().map(|measure| &measure.name)) {
        let found = (before.measure_index(&name), after.measure_index(&name));
        let (was, is) = (found.0.map(|i| &before.measures[i]), found.1.map(|i| &after.measures[i]));
        if was == is {
            continue;
        }
        match (was, is) {
            (Some(was), Some(is)) if was.name == is.name && was.table == is.table => {
                let at = found.0.unwrap_or(0);
                if was.formula != is.formula || was.expr != is.expr {
                    changed.push(Change::new(
                        Key::MeasureFormula(name.clone()),
                        Entity::MeasureFormula(was.formula.clone(), was.expr.clone()),
                        Entity::MeasureFormula(is.formula.clone(), is.expr.clone()),
                        at,
                    ));
                }
                if was.format != is.format {
                    changed.push(Change::new(
                        Key::MeasureFormat(name.clone()),
                        Entity::MeasureFormat(was.format.clone()),
                        Entity::MeasureFormat(is.format.clone()),
                        at,
                    ));
                }
            }
            _ => {
                let at = found.0.unwrap_or(0);
                let change = Change::new(Key::Measure(name), Entity::Measure(was.cloned()), Entity::Measure(is.cloned()), at);
                if is.is_none() { removed.push(change) } else { changed.push(change) }
            }
        }
    }
    collection.extend(removed.drain(..).rev());
    collection.extend(changed);
    out.extend(collection);

    let before_relationships: Vec<RelKey> = before.relationships.iter().map(RelKey::of).collect();
    let after_relationships: Vec<RelKey> = after.relationships.iter().map(RelKey::of).collect();
    let mut collection: Vec<Change> = Vec::new();
    if relative_order_changed(&before_relationships, &after_relationships) {
        collection.push(Change::new(
            Key::RelationshipOrder,
            Entity::RelationshipOrder(before_relationships.clone()),
            Entity::RelationshipOrder(after_relationships.clone()),
            0,
        ));
    }
    let mut removed: Vec<Change> = Vec::new();
    let mut changed: Vec<Change> = Vec::new();
    for key in relationship_keys(before, after) {
        let found = (
            before.relationships.iter().position(|relationship| key.matches(relationship)),
            after.relationships.iter().position(|relationship| key.matches(relationship)),
        );
        let (was, is) = (found.0.map(|i| &before.relationships[i]), found.1.map(|i| &after.relationships[i]));
        if was == is {
            continue;
        }
        let change = Change::new(Key::Relationship(key), Entity::Relationship(was.cloned()), Entity::Relationship(is.cloned()), found.0.unwrap_or(0));
        if is.is_none() { removed.push(change) } else { changed.push(change) }
    }
    collection.extend(removed.drain(..).rev());
    collection.extend(changed);
    out.extend(collection);
}

/// Whether the items present on both sides appear in a different relative order.
fn relative_order_changed<T: PartialEq>(before: &[T], after: &[T]) -> bool {
    let before_common: Vec<&T> = before.iter().filter(|item| after.contains(item)).collect();
    let after_common: Vec<&T> = after.iter().filter(|item| before.contains(item)).collect();
    before_common != after_common
}

/// A table whose columns are the same on both sides: its rows and each declared type can change
/// independently, so each is a change of its own.
fn rows_equal(was: &[Vec<Scalar>], is: &[Vec<Scalar>]) -> bool {
    was.len() == is.len()
        && was.iter().zip(is).all(|(left, right)| {
            left.len() == right.len()
                && left.iter().zip(right).all(|(left, right)| match (left, right) {
                    (Scalar::Decimal(a), Scalar::Decimal(b)) | (Scalar::DateTime(a), Scalar::DateTime(b)) => a == b || (a.is_nan() && b.is_nan()),
                    _ => left == right,
                })
        })
}

fn same_table_shape(was: &ModelTable, is: &ModelTable) -> bool {
    was.name == is.name && was.columns.len() == is.columns.len() && was.columns.iter().zip(&is.columns).all(|(was, is)| was.name == is.name)
}

/// Appends a change for every column of a same-shape table whose declared type differs.
fn column_types(table: &str, was: &ModelTable, is: &ModelTable, out: &mut Vec<Change>) {
    for (index, (was, is)) in was.columns.iter().zip(&is.columns).enumerate() {
        if was.data_type == is.data_type {
            continue;
        }
        out.push(Change::new(
            Key::ColumnType(table.to_string(), was.name.to_ascii_lowercase()),
            Entity::ColumnType(was.data_type.clone()),
            Entity::ColumnType(is.data_type.clone()),
            index,
        ));
    }
}

/// The changes that take `after` back to `before` for the model metadata.
pub(crate) fn metadata_changes(before: &ModelMetadata, after: &ModelMetadata) -> Vec<Change> {
    let mut out = Vec::new();
    if before == after {
        return out;
    }
    // A load can add or drop tables and columns; a date column and a column's settings can only
    // change where both sides have the entry.
    if !same_metadata_layout(before, after) {
        out.push(Change::new(Key::Metadata, Entity::Metadata(before.clone()), Entity::Metadata(after.clone()), 0));
        return out;
    }
    for name in names_union(before.tables.iter().map(|table| &table.name), after.tables.iter().map(|table| &table.name)) {
        let (Some(was), Some(is)) = (before.table(&name), after.table(&name)) else { continue };
        if was.date_column != is.date_column {
            out.push(Change::new(
                Key::TableDate(name.clone()),
                Entity::TableDate(was.date_column.clone()),
                Entity::TableDate(is.date_column.clone()),
                0,
            ));
        }
        for column in names_union(was.columns.iter().map(|column| &column.name), is.columns.iter().map(|column| &column.name)) {
            let (Some(was), Some(is)) = (
                was.columns.iter().find(|entry| entry.name.eq_ignore_ascii_case(&column)),
                is.columns.iter().find(|entry| entry.name.eq_ignore_ascii_case(&column)),
            ) else {
                continue;
            };
            // Visibility and summarization are independent keys, so one group's hide and another
            // group's summarization change both roll back on their own (CodeRabbit, #3412).
            if was.hidden != is.hidden {
                out.push(Change::new(
                    Key::ColumnHidden(name.clone(), column.to_ascii_lowercase()),
                    Entity::ColumnHidden(was.hidden),
                    Entity::ColumnHidden(is.hidden),
                    0,
                ));
            }
            if was.summarize_by != is.summarize_by {
                out.push(Change::new(
                    Key::ColumnSummarize(name.clone(), column.to_ascii_lowercase()),
                    Entity::ColumnSummarize(was.summarize_by.clone()),
                    Entity::ColumnSummarize(is.summarize_by.clone()),
                    0,
                ));
            }
        }
    }
    // The layout matched, so a change no entity explains is the metadata as a whole's.
    if out.is_empty() {
        out.push(Change::new(Key::Metadata, Entity::Metadata(before.clone()), Entity::Metadata(after.clone()), 0));
    }
    out
}

/// Both sides hold the same tables and the same columns in them, so only the settings of an entry
/// can have changed.
fn same_metadata_layout(before: &ModelMetadata, after: &ModelMetadata) -> bool {
    before.tables.len() == after.tables.len()
        && before.tables.iter().all(|table| {
            after.table(&table.name).is_some_and(|other| {
                table.columns.len() == other.columns.len()
                    && table.columns.iter().all(|column| other.columns.iter().any(|entry| entry.name.eq_ignore_ascii_case(&column.name)))
            })
        })
}

/// The changes that take `after` back to `before` for the Data View.
pub(crate) fn view_changes(before: &ModelView, after: &ModelView) -> Vec<Change> {
    let mut out = Vec::new();
    if before == after {
        return out;
    }
    if before.show_hidden != after.show_hidden {
        out.push(Change::new(Key::ShowHidden, Entity::ShowHidden(before.show_hidden), Entity::ShowHidden(after.show_hidden), 0));
    }
    if before.show_implicit_measures != after.show_implicit_measures {
        out.push(Change::new(
            Key::ShowImplicitMeasures,
            Entity::ShowImplicitMeasures(before.show_implicit_measures),
            Entity::ShowImplicitMeasures(after.show_implicit_measures),
            0,
        ));
    }
    for name in names_union(before.tables.keys(), after.tables.keys()) {
        let was = before.tables.get(&name);
        let is = after.tables.get(&name);
        let was_sort = was.and_then(|state| state.sort.clone());
        let is_sort = is.and_then(|state| state.sort.clone());
        if was_sort != is_sort {
            out.push(Change::new(Key::TableSort(name.clone()), Entity::TableSort(was_sort), Entity::TableSort(is_sort), 0));
        }
        // Each column's filter is its own key: a sort and a filter on another column, or two
        // filters on different columns, are independent edits (CodeRabbit, #3412).
        let mut columns: Vec<String> = Vec::new();
        for filter in was.into_iter().flat_map(|state| state.filters.iter()).chain(is.into_iter().flat_map(|state| state.filters.iter())) {
            let key = filter.column.to_ascii_lowercase();
            if !columns.contains(&key) {
                columns.push(key);
            }
        }
        let mut removed_filters: Vec<(usize, String, Option<ColumnFilter>)> = Vec::new();
        let mut changed_filters: Vec<(usize, String, Option<ColumnFilter>, Option<ColumnFilter>)> = Vec::new();
        for column in columns {
            let find = |state: Option<&TableView>| {
                state.and_then(|state| state.filters.iter().find(|filter| filter.column.eq_ignore_ascii_case(&column)).cloned())
            };
            let was_filter = find(was);
            let is_filter = find(is);
            if was_filter == is_filter {
                continue;
            }
            let at = was
                .and_then(|state| state.filters.iter().position(|filter| filter.column.eq_ignore_ascii_case(&column)))
                .or_else(|| is.and_then(|state| state.filters.iter().position(|filter| filter.column.eq_ignore_ascii_case(&column))))
                .unwrap_or(0);
            if was_filter.is_some() && is_filter.is_none() {
                removed_filters.push((at, column, was_filter));
            } else {
                changed_filters.push((at, column, was_filter, is_filter));
            }
        }
        // A clear-all removes several filters; emitting the removals in reverse original order
        // lets the rollback reinsert them at ascending indices and keeps their order
        // (CodeRabbit, #3412).
        removed_filters.sort_by_key(|(at, _, _)| std::cmp::Reverse(*at));
        for (at, column, was_filter) in removed_filters {
            out.push(Change::new(Key::TableFilter(name.clone(), column), Entity::TableFilter(was_filter), Entity::TableFilter(None), at));
        }
        for (at, column, was_filter, is_filter) in changed_filters {
            out.push(Change::new(Key::TableFilter(name.clone(), column), Entity::TableFilter(was_filter), Entity::TableFilter(is_filter), at));
        }
    }
    out
}

/// Every name spelled on either side, once, in the order first seen (matching ignores case).
fn names_union<'a>(before: impl Iterator<Item = &'a String>, after: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in before.chain(after) {
        let lower = name.to_ascii_lowercase();
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    out
}

/// Every relationship on either side, once, in the order first seen.
fn relationship_keys(before: &DataModel, after: &DataModel) -> Vec<RelKey> {
    let mut out: Vec<RelKey> = Vec::new();
    for relationship in before.relationships.iter().chain(&after.relationships) {
        let key = RelKey::of(relationship);
        if !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// The state's current value for `key`, or `None` when the collection the key belongs to has no
/// entry for it at all. An absent table or column is not a present one whose value is unset: a
/// rollback that mistook one for the other would retire a write it never restored (CodeRabbit,
/// #3412).
fn read(model: &Option<DataModel>, metadata: &ModelMetadata, view: &ModelView, key: &Key) -> Option<Entity> {
    Some(match key {
        Key::Model => Entity::Model(model.clone()),
        Key::Metadata => Entity::Metadata(metadata.clone()),
        Key::Table(name) => {
            let model = model.as_ref()?;
            Entity::Table(model.table_index(name).map(|index| model.tables[index].clone()))
        }
        Key::TableRows(name) => {
            let model = model.as_ref()?;
            let table = model.table_index(name)?;
            Entity::TableRows(Some(model.tables[table].rows.clone()))
        }
        Key::TableOrder => {
            let model = model.as_ref()?;
            Entity::TableOrder(model.tables.iter().map(|table| table.name.clone()).collect())
        }
        Key::MeasureOrder => {
            let model = model.as_ref()?;
            Entity::MeasureOrder(model.measures.iter().map(|measure| measure.name.clone()).collect())
        }
        Key::RelationshipOrder => {
            let model = model.as_ref()?;
            Entity::RelationshipOrder(model.relationships.iter().map(RelKey::of).collect())
        }
        Key::ColumnType(table, column) => {
            let model = model.as_ref()?;
            let table = model.table_index(table)?;
            let column = model.column_index(table, column)?;
            Entity::ColumnType(model.tables[table].columns[column].data_type.clone())
        }
        Key::Measure(name) => {
            let model = model.as_ref()?;
            Entity::Measure(model.measure_index(name).map(|index| model.measures[index].clone()))
        }
        Key::MeasureName(name) => {
            let model = model.as_ref()?;
            model.measure_index(name)?;
            Entity::MeasureName
        }
        Key::MeasureFormula(name) => {
            let model = model.as_ref()?;
            let measure = model.measures.get(model.measure_index(name)?)?;
            Entity::MeasureFormula(measure.formula.clone(), measure.expr.clone())
        }
        Key::MeasureFormat(name) => {
            let model = model.as_ref()?;
            let measure = model.measures.get(model.measure_index(name)?)?;
            Entity::MeasureFormat(measure.format.clone())
        }
        Key::Relationship(key) => {
            let model = model.as_ref()?;
            Entity::Relationship(model.relationships.iter().find(|entry| key.matches(entry)).cloned())
        }
        Key::TableDate(name) => Entity::TableDate(metadata.table(name)?.date_column.clone()),
        Key::ColumnHidden(table, column) => {
            let table = metadata.table(table)?;
            let entry = table.columns.iter().find(|entry| entry.name.eq_ignore_ascii_case(column))?;
            Entity::ColumnHidden(entry.hidden)
        }
        Key::ColumnSummarize(table, column) => {
            let table = metadata.table(table)?;
            let entry = table.columns.iter().find(|entry| entry.name.eq_ignore_ascii_case(column))?;
            Entity::ColumnSummarize(entry.summarize_by.clone())
        }
        Key::TableSort(name) => Entity::TableSort(view.tables.get(name).and_then(|state| state.sort.clone())),
        Key::TableFilter(table, column) => Entity::TableFilter(
            view.tables.get(table).and_then(|state| state.filters.iter().find(|filter| filter.column.eq_ignore_ascii_case(column)).cloned()),
        ),
        Key::ShowHidden => Entity::ShowHidden(view.show_hidden),
        Key::ShowImplicitMeasures => Entity::ShowImplicitMeasures(view.show_implicit_measures),
    })
}

/// Puts `value` back at `key`, inserting a value whose collection lost it at `at`. A key whose
/// model or metadata side has since gone (no model loaded, table dropped) is left alone.
fn write(model: &mut Option<DataModel>, metadata: &mut ModelMetadata, view: &mut ModelView, key: &Key, value: Entity, at: usize) {
    match (key, value) {
        (Key::Model, Entity::Model(state)) => *model = state,
        (Key::Metadata, Entity::Metadata(state)) => *metadata = state,
        (Key::Table(name), Entity::Table(state)) => {
            let Some(model) = model.as_mut() else { return };
            let found = model.table_index(name);
            match (state, found) {
                (Some(table), Some(index)) => model.tables[index] = table,
                (Some(table), None) => model.tables.insert(at.min(model.tables.len()), table),
                (None, Some(index)) => {
                    model.tables.remove(index);
                }
                (None, None) => {}
            }
        }
        (Key::TableRows(name), Entity::TableRows(rows)) => {
            let Some(model) = model.as_mut() else { return };
            let Some(table) = model.table_index(name) else { return };
            if let Some(rows) = rows {
                model.tables[table].rows = rows;
            }
        }
        (Key::TableOrder, Entity::TableOrder(names)) => {
            let Some(model) = model.as_mut() else { return };
            let mut slots: Vec<usize> = model
                .tables
                .iter()
                .enumerate()
                .filter(|(_, table)| names.iter().any(|name| name.eq_ignore_ascii_case(&table.name)))
                .map(|(slot, _)| slot)
                .collect();
            slots.sort_unstable();
            let mut ordered: Vec<ModelTable> = slots.iter().map(|slot| model.tables[*slot].clone()).collect();
            ordered.sort_by_key(|table| names.iter().position(|name| name.eq_ignore_ascii_case(&table.name)).unwrap_or(usize::MAX));
            for (slot, table) in slots.into_iter().zip(ordered) {
                model.tables[slot] = table;
            }
        }
        (Key::MeasureOrder, Entity::MeasureOrder(names)) => {
            let Some(model) = model.as_mut() else { return };
            let mut slots: Vec<usize> = model
                .measures
                .iter()
                .enumerate()
                .filter(|(_, measure)| names.iter().any(|name| name.eq_ignore_ascii_case(&measure.name)))
                .map(|(slot, _)| slot)
                .collect();
            slots.sort_unstable();
            let mut ordered: Vec<Measure> = slots.iter().map(|slot| model.measures[*slot].clone()).collect();
            ordered.sort_by_key(|measure| names.iter().position(|name| name.eq_ignore_ascii_case(&measure.name)).unwrap_or(usize::MAX));
            for (slot, measure) in slots.into_iter().zip(ordered) {
                model.measures[slot] = measure;
            }
        }
        (Key::RelationshipOrder, Entity::RelationshipOrder(keys)) => {
            let Some(model) = model.as_mut() else { return };
            let mut slots: Vec<usize> = model
                .relationships
                .iter()
                .enumerate()
                .filter(|(_, relationship)| keys.iter().any(|key| key.matches(relationship)))
                .map(|(slot, _)| slot)
                .collect();
            slots.sort_unstable();
            let mut ordered: Vec<Relationship> = slots.iter().map(|slot| model.relationships[*slot].clone()).collect();
            ordered.sort_by_key(|relationship| keys.iter().position(|key| key.matches(relationship)).unwrap_or(usize::MAX));
            for (slot, relationship) in slots.into_iter().zip(ordered) {
                model.relationships[slot] = relationship;
            }
        }
        (Key::ColumnType(table, column), Entity::ColumnType(data_type)) => {
            let Some(model) = model.as_mut() else { return };
            let Some(table) = model.table_index(table) else { return };
            let Some(column) = model.column_index(table, column) else { return };
            model.tables[table].columns[column].data_type = data_type;
        }
        (Key::Measure(name), Entity::Measure(state)) => {
            let Some(model) = model.as_mut() else { return };
            let found = model.measure_index(name);
            match (state, found) {
                (Some(measure), Some(index)) => model.measures[index] = measure,
                (Some(measure), None) => model.measures.insert(at.min(model.measures.len()), measure),
                (None, Some(index)) => {
                    model.measures.remove(index);
                }
                (None, None) => {}
            }
        }
        (Key::MeasureName(_), Entity::MeasureName) => {}
        (Key::MeasureFormula(name), Entity::MeasureFormula(formula, expr)) => {
            let Some(model) = model.as_mut() else { return };
            let Some(index) = model.measure_index(name) else { return };
            model.measures[index].formula = formula;
            model.measures[index].expr = expr;
        }
        (Key::MeasureFormat(name), Entity::MeasureFormat(format)) => {
            let Some(model) = model.as_mut() else { return };
            let Some(index) = model.measure_index(name) else { return };
            model.measures[index].format = format;
        }
        (Key::Relationship(key), Entity::Relationship(state)) => {
            let Some(model) = model.as_mut() else { return };
            let found = model.relationships.iter().position(|entry| key.matches(entry));
            match (state, found) {
                (Some(relationship), Some(index)) => model.relationships[index] = relationship,
                (Some(relationship), None) => model.relationships.insert(at.min(model.relationships.len()), relationship),
                (None, Some(index)) => {
                    model.relationships.remove(index);
                }
                (None, None) => {}
            }
        }
        (Key::TableDate(table), Entity::TableDate(date)) => {
            if let Some(table) = metadata.table_mut(table) {
                table.date_column = date;
            }
        }
        (Key::ColumnHidden(table, column), Entity::ColumnHidden(hidden)) => {
            let Some(table) = metadata.table_mut(table) else { return };
            let Some(entry) = table.columns.iter_mut().find(|entry| entry.name.eq_ignore_ascii_case(column)) else { return };
            entry.hidden = hidden;
        }
        (Key::ColumnSummarize(table, column), Entity::ColumnSummarize(summarize)) => {
            let Some(table) = metadata.table_mut(table) else { return };
            let Some(entry) = table.columns.iter_mut().find(|entry| entry.name.eq_ignore_ascii_case(column)) else { return };
            entry.summarize_by = summarize;
        }
        (Key::TableSort(name), Entity::TableSort(sort)) => match sort {
            Some(sort) => {
                view.tables.entry(name.clone()).or_default().sort = Some(sort);
            }
            None => {
                if let Some(state) = view.tables.get_mut(name) {
                    state.sort = None;
                    if state.filters.is_empty() {
                        view.tables.remove(name);
                    }
                }
            }
        },
        (Key::TableFilter(table, column), Entity::TableFilter(filter)) => match filter {
            Some(filter) => {
                let state = view.tables.entry(table.clone()).or_default();
                if let Some(index) = state.filters.iter().position(|entry| entry.column.eq_ignore_ascii_case(&filter.column)) {
                    state.filters[index] = filter;
                } else {
                    state.filters.insert(at.min(state.filters.len()), filter);
                }
            }
            None => {
                if let Some(state) = view.tables.get_mut(table) {
                    state.filters.retain(|entry| !entry.column.eq_ignore_ascii_case(column));
                    if state.sort.is_none() && state.filters.is_empty() {
                        view.tables.remove(table);
                    }
                }
            }
        },
        (Key::ShowHidden, Entity::ShowHidden(show)) => {
            view.show_hidden = show;
        }
        (Key::ShowImplicitMeasures, Entity::ShowImplicitMeasures(show)) => {
            view.show_implicit_measures = show;
        }
        // A key and a value of different entities never pair up: the diff builds both.
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use gridcraft_dax::model::{ModelMetadata, ModelTable};

    use super::*;

    const MODEL: &str = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                    "rows":[["East",10],["West",20]]}],
        "relationships": [],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;

    /// The [`MODEL`] fixture parsed as a model.
    fn loaded_model() -> DataModel {
        serde_json::from_str(MODEL).expect("model json")
    }

    /// The metadata [`MODEL`] carries, read the way `dataModel.load` reads it.
    fn loaded_metadata() -> ModelMetadata {
        ModelMetadata::from_model_json(MODEL).expect("metadata json")
    }

    /// A measure with no table, format or parsed expression, for diffs that compare values only.
    fn measure(name: &str, formula: &str) -> Measure {
        Measure { name: name.into(), formula: formula.into(), table: None, format: None, expr: None }
    }

    /// Reverts the changes newest first, as
    /// [`Session::group_rollback`](crate::Session::group_rollback) does.
    fn revert_all(changes: &[Change], model: &mut Option<DataModel>, metadata: &mut ModelMetadata, view: &mut ModelView) {
        let mut changes = changes.to_vec();
        let mut writes = Writes::default();
        writes.record(&mut changes);
        for change in changes.iter().rev() {
            writes.revert(change, model, metadata, view);
        }
    }

    /// A later write that leaves the same contents is still a different edit: rolling back the
    /// older one must not undo it (CodeRabbit, #3412).
    #[test]
    fn an_equal_later_write_is_not_mistaken_for_an_earlier_one() {
        let zero = Some(DataModel { measures: vec![measure("M", "0")], ..DataModel::default() });
        let one = Some(DataModel { measures: vec![measure("M", "1")], ..DataModel::default() });
        let two = Some(DataModel { measures: vec![measure("M", "2")], ..DataModel::default() });
        // The first group writes "1", the second writes "2" and then "1" again.
        let first = model_changes(&zero, one.as_ref());
        let second = model_changes(&one, two.as_ref());
        let third = model_changes(&two, one.as_ref());
        assert_eq!(first.len(), 1, "one measure changed");
        assert_eq!(second.len(), 1, "one measure changed");
        assert_eq!(third.len(), 1, "one measure changed");

        let mut current = one.clone();
        let mut writes = Writes::default();
        let mut first = first.clone();
        let mut second = second.clone();
        let mut third = third.clone();
        writes.record(&mut first);
        writes.record(&mut second);
        writes.record(&mut third);

        // The first group's write is not the newest one, though the measure holds the value it
        // left: its rollback must not undo the second group's write.
        writes.revert(&first[0], &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, one, "the later group's write stays");

        // Undoing the second group's writes newest first restores the value before them, and the
        // first group's write, which waited for them, comes back with it.
        writes.revert(&third[0], &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, two, "the second group's newer write came back");
        writes.revert(&second[0], &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, zero, "the waiting first group's write came back too");
    }

    /// A measure edit reverts that measure only: one another edit added since stays.
    #[test]
    fn a_measure_edit_reverts_its_own_measure_only() {
        // The state is session-wide, so a rollback must put back what its edit changed and
        // nothing else.
        let before = Some(loaded_model());
        let mut after = before.clone();
        after.as_mut().expect("model").measures.push(measure("Double", "1"));
        let changes = model_changes(&before, after.as_ref());
        assert_eq!(changes.len(), 1, "one measure changed");

        // Another group added a measure of its own since: the rollback leaves it.
        let mut current = after.clone();
        current.as_mut().expect("model").measures.push(measure("Other", "2"));
        let mut metadata = ModelMetadata::default();
        let mut view = ModelView::default();
        revert_all(&changes, &mut current, &mut metadata, &mut view);
        let names: Vec<&str> = current.as_ref().expect("model").measures.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Total Sales", "Other"], "the group's measure went, the other group's stayed");

        // With nothing else in the way the state is exactly as it was.
        let mut current = after;
        revert_all(&changes, &mut current, &mut metadata, &mut view);
        assert_eq!(current, before);
    }

    /// Loading a model over none reverts to no model, no metadata and the empty view.
    #[test]
    fn a_load_reverts_to_no_model_with_its_metadata_and_view() {
        let model = None;
        let metadata = ModelMetadata::default();
        let view = ModelView::default();
        let model_changes = model_changes(&model, Some(&loaded_model()));
        let metadata_changes = metadata_changes(&metadata, &loaded_metadata());
        let mut loaded = Some(loaded_model());
        let mut loaded_metadata = loaded_metadata();
        let mut loaded_view = ModelView { show_hidden: true, ..ModelView::default() };
        let view_changes = view_changes(&view, &loaded_view);

        revert_all(&model_changes, &mut loaded, &mut loaded_metadata, &mut loaded_view);
        revert_all(&metadata_changes, &mut loaded, &mut loaded_metadata, &mut loaded_view);
        revert_all(&view_changes, &mut loaded, &mut loaded_metadata, &mut loaded_view);
        assert_eq!(loaded, model, "no model again");
        assert_eq!(loaded_metadata, metadata, "no metadata again");
        assert_eq!(loaded_view, view, "the view is back");
    }

    /// A column type edit reverts that column only: a type another edit set since stays.
    #[test]
    fn a_column_type_edit_reverts_that_column_only() {
        let mut before = Some(loaded_model());
        before.as_mut().expect("model").tables[0].columns[1].data_type = Some("Double".into());
        let mut after = before.clone();
        after.as_mut().expect("model").tables[0].columns[0].data_type = Some("String".into());
        let changes = model_changes(&before, after.as_ref());
        assert_eq!(changes.len(), 1, "one column type changed");

        // A second group sets the other column's type afterwards: it survives.
        let mut current = after;
        current.as_mut().expect("model").tables[0].columns[1].data_type = Some("Currency".into());
        let mut metadata = ModelMetadata::default();
        let mut view = ModelView::default();
        revert_all(&changes, &mut current, &mut metadata, &mut view);
        let columns = &current.as_ref().expect("model").tables[0].columns;
        assert_eq!(columns[0].data_type, None, "the group's column type went");
        assert_eq!(columns[1].data_type.as_deref(), Some("Currency"), "the other group's type stayed");
    }

    /// A collection replaced wholesale reverts to its original entities, in their original order.
    #[test]
    fn a_replaced_collection_reverts_to_its_original_order() {
        let table = |name: &str| ModelTable { name: name.into(), columns: Vec::new(), rows: Vec::new() };

        let before = Some(DataModel { tables: vec![table("A"), table("B"), table("C")], ..DataModel::default() });
        let after = Some(DataModel { tables: vec![table("D")], ..DataModel::default() });
        let changes = model_changes(&before, after.as_ref());
        let mut current = after;
        revert_all(&changes, &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, before, "the tables come back in their original order");

        // An entity added ahead of a surviving one must not shift the restored one.
        let before = Some(DataModel { tables: vec![table("A"), table("B")], ..DataModel::default() });
        let after = Some(DataModel { tables: vec![table("D"), table("A")], ..DataModel::default() });
        let changes = model_changes(&before, after.as_ref());
        let mut current = after;
        revert_all(&changes, &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, before, "the removal is restored behind the survivor");
    }

    /// A view edit reverts that table's sort and filters only: a toggle another edit set stays.
    #[test]
    fn a_view_edit_reverts_its_own_table_only() {
        let before = ModelView::default();
        let mut after = before.clone();
        after.tables.entry("sales".into()).or_default().sort = Some(crate::cmd::dax::TableSort {
            column: "Amount".into(),
            by_table: None,
            by_column: None,
            by_key_column: None,
            by_from_table: None,
            descending: true,
        });
        let changes = view_changes(&before, &after);
        assert_eq!(changes.len(), 1, "one table's view changed");

        // Another edit turned on a toggle since: the table's state comes back, the toggle stays.
        let mut current = after;
        current.show_hidden = true;
        let mut model = None;
        let mut metadata = ModelMetadata::default();
        revert_all(&changes, &mut model, &mut metadata, &mut current);
        assert_eq!(current.tables, before.tables, "the sort went");
        assert!(current.show_hidden, "the other edit's toggle stayed");
    }
    /// A reorder of surviving entities is recorded even when value changes exist: a load that
    /// reorders the tables while adding a measure rolls back to the original order.
    #[test]
    fn a_reorder_of_surviving_tables_rolls_back_with_value_changes() {
        let table = |name: &str| ModelTable { name: name.into(), columns: Vec::new(), rows: Vec::new() };
        let before = Some(DataModel { tables: vec![table("A"), table("B")], measures: vec![measure("M", "1")], ..DataModel::default() });
        let after =
            Some(DataModel { tables: vec![table("B"), table("A")], measures: vec![measure("M", "1"), measure("X", "2")], ..DataModel::default() });
        let changes = model_changes(&before, after.as_ref());
        let mut current = after;
        revert_all(&changes, &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        assert_eq!(current, before, "the reorder rolls back with the added measure");
    }

    /// Each display toggle reverts on its own: rolling back one group's toggle keeps the other
    /// group's toggle.
    #[test]
    fn each_display_toggle_reverts_on_its_own() {
        let before = ModelView::default();
        let mut after = before.clone();
        after.show_hidden = true;
        let changes = view_changes(&before, &after);
        assert_eq!(changes.len(), 1, "only the toggled toggle changed");

        // Another group enabled the other toggle since: it survives the rollback.
        let mut current = after;
        current.show_implicit_measures = true;
        let mut model = None;
        let mut metadata = ModelMetadata::default();
        revert_all(&changes, &mut model, &mut metadata, &mut current);
        assert!(!current.show_hidden, "the group's toggle went");
        assert!(current.show_implicit_measures, "the other group's toggle stayed");
    }
    /// A content-only change restores the value where the entity sits: with `[M, N]`, a group
    /// changing `N`'s formula while another group inserts `X` ahead must roll back to
    /// `[X, M, N]`, not move `N` back to index 1 (CodeRabbit, #3412).
    #[test]
    fn a_content_only_change_does_not_reposition_its_entity() {
        let before = Some(DataModel { tables: Vec::new(), measures: vec![measure("M", "1"), measure("N", "1")], ..DataModel::default() });
        let mut edited = before.clone();
        edited.as_mut().expect("model").measures[1].formula = "2".into();
        let changes = model_changes(&before, edited.as_ref());
        assert_eq!(changes.len(), 1, "one measure changed");
        // Another group inserted X ahead: N's formula still matches `after`, so the guard
        // passes, but the restore must not move N back to index 1.
        let mut current =
            Some(DataModel { tables: Vec::new(), measures: vec![measure("X", "0"), measure("M", "1"), measure("N", "2")], ..DataModel::default() });
        revert_all(&changes, &mut current, &mut ModelMetadata::default(), &mut ModelView::default());
        let names: Vec<&str> = current.as_ref().expect("model").measures.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["X", "M", "N"], "the insert stays, nothing reordered");
        assert_eq!(current.as_ref().expect("model").measures[2].formula, "1", "the formula went back");
    }

    #[test]
    fn a_child_edit_releases_a_deferred_model_rollback() {
        let empty = None;
        let loaded = Some(loaded_model());
        let mut with_measure = loaded.clone();
        with_measure.as_mut().expect("model").measures.push(measure("Extra", "1"));
        let mut load = model_changes(&empty, loaded.as_ref());
        let mut child = model_changes(&loaded, with_measure.as_ref());
        assert_eq!((load.len(), child.len()), (1, 1));

        let mut writes = Writes::default();
        writes.record(&mut load);
        writes.record(&mut child);
        let mut current = with_measure.clone();
        let mut metadata = loaded_metadata();
        let mut view = ModelView::default();
        writes.revert(&load[0], &mut current, &mut metadata, &mut view);
        assert!(current.is_some(), "the child edit still stands");
        writes.revert(&child[0], &mut current, &mut metadata, &mut view);
        assert!(current.is_none(), "the deferred model rollback ran after the child edit went");
    }

    #[test]
    fn a_blocked_change_is_not_kept_for_a_permanent_write() {
        let zero = Some(DataModel { measures: vec![measure("M", "0")], ..DataModel::default() });
        let one = Some(DataModel { measures: vec![measure("M", "1")], ..DataModel::default() });
        let two = Some(DataModel { measures: vec![measure("M", "2")], ..DataModel::default() });
        let mut first = model_changes(&zero, one.as_ref());
        let mut second = model_changes(&one, two.as_ref());
        let mut writes = Writes::default();
        writes.record(&mut first);
        writes.record(&mut second);
        writes.mark_permanent(&second);
        let mut current = two;
        let mut metadata = ModelMetadata::default();
        let mut view = ModelView::default();
        writes.revert(&first[0], &mut current, &mut metadata, &mut view);
        assert!(writes.blocked.is_empty(), "a permanent write can never release this change");
    }

    #[test]
    fn a_reference_free_commit_retries_a_pending_measure_removal() {
        let base = Some(DataModel { measures: vec![measure("D", "2")], ..DataModel::default() });
        let mut added = base.clone();
        added.as_mut().expect("model").measures.push(measure("M", "1"));
        let mut referenced = added.clone();
        referenced.as_mut().expect("model").measures[0].formula = "[M]".into();
        let mut free = referenced.clone();
        free.as_mut().expect("model").measures[0].formula = "2".into();
        let mut add = model_changes(&base, added.as_ref());
        let mut reference = model_changes(&added, referenced.as_ref());
        let mut rewrite = model_changes(&referenced, free.as_ref());

        let mut writes = Writes::default();
        writes.record(&mut add);
        writes.record(&mut reference);
        let mut current = referenced.clone();
        let mut metadata = ModelMetadata::default();
        let mut view = ModelView::default();
        // Group A's removal waits on group B's live formula that still names M.
        writes.revert(&add[0], &mut current, &mut metadata, &mut view);
        assert!(current.as_ref().expect("model").measures.iter().any(|entry| entry.name == "M"), "M waits for the reference");

        // B rewrites the formula without the reference and commits: A's removal must run.
        writes.record(&mut rewrite);
        current = free;
        writes.mark_permanent_with(&[reference.remove(0), rewrite.remove(0)], Some(&mut current), Some(&mut metadata), Some(&mut view));
        assert!(
            !current.as_ref().expect("model").measures.iter().any(|entry| entry.name == "M"),
            "the pending removal runs once the dependent formula no longer names M"
        );
    }
}
