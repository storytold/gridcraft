//! A small, deterministic DAX evaluator over an in-memory [`DataModel`].
//!
//! Supported today: literals, operators, variables, column/measure/table references, the 22
//! aggregation functions, `CALCULATE`/`FILTER`/`ALL`/`VALUES`/`DISTINCT`/`SELECTEDVALUE`, common
//! logical/table/relationship/date/text/math/information functions, and basic pivot grouping.
//! Functions outside this subset return [`EvalError::not_implemented`]; the parser and catalog
//! still accept them.
//!
//! # Columnar evaluation substrate
//!
//! [`Evaluator::new`] materializes the model once into [`ModelStorage`]: typed columns with null
//! bitmaps and dictionaries plus [`RelationshipIndex`] key indexes. Evaluation then reads those
//! columns instead of rescanning [`crate::model::ModelTable::rows`]:
//!
//! * column filters are applied with [`TableStorage::filter_rows`] and intersected, and row sets
//!   stay row ids until a function actually needs row slices;
//! * filters propagate across relationships through [`RelationshipIndex::rows_from`] /
//!   [`RelationshipIndex::rows_to`], so key columns are never rescanned;
//! * `SUM`/`AVERAGE`/`PRODUCT`/`MIN`/`MAX`, `COUNT`/`COUNTA`/`COUNTBLANK`, `DISTINCTCOUNT` and the
//!   `*X` iterators whose expression is a plain column are answered from columns;
//! * `VALUES`/`DISTINCT` dedupe through column storage (and the string dictionary);
//! * `COUNTROWS`, `RELATED`, `RELATEDTABLE` and pivot grouping use row ids and the indexes.
//!
//! The substitution is only made when [`ModelStorage::is_faithful`] holds, i.e. the columnar copy
//! is lossless and rectangular. Models with ragged rows or promoted columns (mixed numeric
//! families, booleans mixed with other values, NaNs) keep the row-scan path, and so do the
//! functions that evaluate an expression per row (`FILTER`, `ADDCOLUMNS`, `TOPN`, measure
//! iterators) because they need a row context. [`Evaluator::storage_stats`] reports which path
//! served a call.

// Every family module shares the evaluator's vocabulary through `use super::*` (`Evaluator`,
// `Context`, `Scalar`, `TableValue`, `EvalError`, the value helpers), so each one reads as DAX
// functions rather than an import list.
#![allow(clippy::wildcard_imports)]

mod support;

// The evaluator families link themselves in here and in `FAMILIES` below. Each family owns one
// marker line in both lists, in `ALL_FAMILIES` order, so a family branch replaces exactly its own
// line instead of inserting at a shared anchor and conflicting with its siblings.
mod aggregation;
mod date_time;
// filter
mod financial;
mod information;
mod logical;
mod math_trig;
mod model_info;
// other
// parent_child
// statistical
// table_manipulation
mod text;
mod time_intelligence;
// visual

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::ast::{BinaryOp, Literal, UnaryOp};
use crate::binder::{BindError, Binder, BoundExpr};
use crate::model::DataModel;
use crate::storage::{ColumnKind, ModelStorage, StorageError, TableStorage};
use crate::value::{EvalError, Scalar, ScalarKey, TableColumn, TableValue, distinct_key, fold_intersect, folded_key, relationship_key_of};

use support::*;

/// A family's scalar dispatch: `None` means "not my function", so the next family is asked.
type ScalarDispatch = fn(&Evaluator<'_>, &str, &[BoundExpr], &mut Context) -> Option<Result<Scalar, EvalError>>;
/// A family's table-function dispatch, asked after the scalar families.
type TableDispatch = fn(&Evaluator<'_>, &str, &[BoundExpr], &mut Context) -> Option<Result<TableValue, EvalError>>;

/// One evaluator family: the name it reports and the two dispatch entries it owns.
struct Family {
    name: &'static str,
    scalar: ScalarDispatch,
    table: TableDispatch,
}

/// Every evaluator family the crate splits its function semantics into.
///
/// Each family is one module under `src/eval/`; a build links a family by adding a [`Family`]
/// entry to [`FAMILIES`] below.
pub const ALL_FAMILIES: &[&str] = &[
    "aggregation",
    "date_time",
    "filter",
    "financial",
    "information",
    "logical",
    "math_trig",
    "model_info",
    "other",
    "parent_child",
    "statistical",
    "table_manipulation",
    "text",
    "time_intelligence",
    "visual",
];

/// The evaluator families linked into this build, in dispatch order.
///
/// The catalog-wide audits in `tests/` read this to tell a function whose family is not linked
/// from one that genuinely lacks an evaluator path: the "every catalogued function evaluates"
/// assertion only holds for a build that links all of [`ALL_FAMILIES`]. Each family replaces its
/// own marker line below with its `Family` entry.
const FAMILIES: &[Family] = &[
    Family { name: "aggregation", scalar: aggregation::call, table: aggregation::call_table },
    Family { name: "date_time", scalar: date_time::call, table: date_time::call_table },
    // filter
    Family { name: "financial", scalar: financial::call, table: financial::call_table },
    Family { name: "information", scalar: information::call, table: information::call_table },
    Family { name: "logical", scalar: logical::call, table: logical::call_table },
    Family { name: "math_trig", scalar: math_trig::call, table: math_trig::call_table },
    Family { name: "model_info", scalar: model_info::call, table: model_info::call_table },
    // other
    // parent_child
    // statistical
    // table_manipulation
    Family { name: "text", scalar: text::call, table: text::call_table },
    Family { name: "time_intelligence", scalar: time_intelligence::call, table: time_intelligence::call_table },
    // visual
];

/// The names of the evaluator families linked into this build, in dispatch order.
pub fn linked_families() -> impl Iterator<Item = &'static str> {
    FAMILIES.iter().map(|family| family.name)
}

/// How filters pass across one relationship under the current filter context.
///
/// DAX's default is the one-to-many direction: a filter on the one side (`to_table`, the lookup
/// table) restricts the many side (`from_table`, the fact table). `CROSSFILTER` can add the
/// reverse direction (`BOTH`/`TWOWAY`), turn propagation off (`NONE`), or name a single direction
/// (`ONEWAY_LEFTFILTERSRIGHT`/`ONEWAY_RIGHTFILTERSLEFT`), which is why both directions are flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationshipFlow {
    /// Filters pass from the one side to the many side (the default direction).
    pub one_to_many: bool,
    /// Filters pass from the many side back to the one side.
    pub many_to_one: bool,
}

impl RelationshipFlow {
    /// No propagation: `CROSSFILTER ( ..., NONE )` or an inactive relationship.
    pub const NONE: Self = Self { one_to_many: false, many_to_one: false };
    /// The default direction: one side filters the many side.
    pub const ONE_TO_MANY: Self = Self { one_to_many: true, many_to_one: false };
    /// The reverse direction only: many side filters the one side.
    pub const MANY_TO_ONE: Self = Self { one_to_many: false, many_to_one: true };
    /// Both directions: `CROSSFILTER ( ..., BOTH )` or a bidirectional relationship.
    pub const BOTH: Self = Self { one_to_many: true, many_to_one: true };

    /// The flow of a relationship without a `USERELATIONSHIP`/`CROSSFILTER` modifier.
    fn from_flags(inactive: bool, bidirectional: bool) -> Self {
        if inactive {
            Self::NONE
        } else if bidirectional {
            Self::BOTH
        } else {
            Self::ONE_TO_MANY
        }
    }
}

/// Per-column key sets of a filter context, keyed by `(table, column)`.
type ColumnKeyMap = BTreeMap<(usize, usize), BTreeSet<ScalarKey>>;

/// A tuple-membership constraint recorded by a table filter. The filter context only stores
/// per-column key sets, which can admit cross-combinations. A proof over one table is validated
/// against the final context after every CALCULATE/CALCULATETABLE argument has been applied; a
/// proof whose targets span several tables (an arbitrary-shaped mixed-table `TREATAS`) restricts
/// the rows of every table that reaches all of its target columns.
#[derive(Clone, Debug, PartialEq)]
pub struct TupleFilter {
    /// One `(table, column)` per tuple coordinate, in coordinate order.
    pub targets: Vec<(usize, usize)>,
    /// The table of the first target; kept when every coordinate has been projected away so the
    /// emptied proof can still be validated against that table.
    pub table: usize,
    /// Every table the proof's coordinates have covered, kept when coordinates are projected away
    /// so an unsatisfied zero-coordinate proof still knows which tables it rejects.
    pub owner_tables: BTreeSet<usize>,
    pub tuples: BTreeSet<Vec<ScalarKey>>,
    /// CALCULATE/CALCULATETABLE scope that installed the proof; inherited proofs are retired by
    /// a replacement, sibling proofs from the same scope are not.
    pub scope: usize,
    /// Whether the proof is enforced while filtering rows (a mixed-table filter or one of its
    /// per-table projections) instead of being validated against its table's rows, so it never
    /// rejects a selection the complete cross-table filter already handles.
    pub enforced: bool,
}

impl TupleFilter {
    /// The single table every target belongs to, or `None` for a cross-table proof.
    fn single_table(&self) -> Option<usize> {
        if self.targets.is_empty() {
            return Some(self.table);
        }
        let first = self.targets[0].0;
        self.targets.iter().all(|target| target.0 == first).then_some(first)
    }

    /// Whether the proof constrains any column of `table`.
    fn touches_table(&self, table: usize) -> bool {
        self.targets.iter().any(|target| target.0 == table)
    }
}

/// How a cross-table tuple proof reads coordinates from a row of the table being filtered: its
/// own column, or coordinates of one related row reached over a many-to-one relationship chain
/// keyed on the row's foreign key. Coordinates read through the same chain stay grouped so they
/// come from one related row: a duplicate one-side key yields complete related-row tuples
/// instead of a coordinate-wise union.
enum CrossTupleSource {
    /// The coordinate at `position` in the proof tuple, read from the filtered row's column.
    Own { position: usize, column: usize },
    /// Coordinates read from one related row reached over the same chain: `positions` maps each
    /// `value_columns` entry to its coordinate in the proof tuple.
    Chain { positions: Vec<usize>, hops: Vec<ChainHop>, value_columns: Vec<usize> },
}

/// The row-enforced sources for one table of a tuple proof: `sources` read the proof's
/// reachable coordinates compactly at `0..coordinates.len()`, and `coordinates` are the
/// original target positions kept in the projected accepted tuples.
struct CrossTupleSources {
    sources: Vec<CrossTupleSource>,
    coordinates: Vec<usize>,
}

/// One hop of a relationship chain: `(from_column, to_table, to_column)`.
type ChainHop = (usize, usize, usize);

/// Whether accepted `tuples` projected onto `positions` form the full Cartesian product of
/// their per-coordinate values, which per-column filter sets already represent exactly. The
/// count is over distinct reachable projections, not full tuples, so unreachable coordinates or
/// duplicate full tuples cannot hide a correlation among the reachable coordinates.
fn projection_is_cartesian_complete(tuples: &BTreeSet<Vec<ScalarKey>>, positions: &[usize]) -> bool {
    if positions.is_empty() {
        return true;
    }
    // Caller-provided TupleFilter tuples can carry spellings the row matcher folds, so fold both
    // the projected keys and the per-coordinate sets before counting.
    let mut sets: Vec<BTreeSet<ScalarKey>> = vec![BTreeSet::new(); positions.len()];
    let mut projections: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    for tuple in tuples {
        let projection: Vec<ScalarKey> = positions.iter().filter_map(|position| tuple.get(*position).map(folded_key)).collect();
        if projection.len() != positions.len() {
            continue;
        }
        for (slot, key) in projection.iter().enumerate() {
            sets[slot].insert(key.clone());
        }
        projections.insert(projection);
    }
    let product = sets.iter().map(BTreeSet::len).fold(1usize, usize::saturating_mul);
    product > 0 && projections.len() >= product
}

/// A model row's cell within the declared schema, treating a missing cell of a ragged row as
/// BLANK; `None` when the column is not declared.
fn padded_cell(model_table: &crate::model::ModelTable, row: &[Scalar], column: usize) -> Option<Scalar> {
    if column >= model_table.columns.len() {
        return None;
    }
    Some(row.get(column).cloned().unwrap_or(Scalar::Blank))
}

/// A copy of `filters` without tuple proofs, retaining column filters and relationship overrides.
fn without_tuple_proofs(filters: &FilterContext) -> FilterContext {
    let mut without = filters.clone();
    without.tuple_filters.clear();
    without
}

/// Result of searching for the shortest active many-to-one chain between two tables.
enum ChainSearch {
    Unreachable,
    Ambiguous,
    Unique(Vec<ChainHop>),
}
/// Maps a join-key value to the complete tuples of target-column values reachable through a
/// relationship chain.
type ValueLookup = BTreeMap<ScalarKey, BTreeSet<Vec<ScalarKey>>>;
/// One source's lookup: `None` for coordinates read from the filtered row's own column.
type TupleLookup = Option<ValueLookup>;

/// One source's candidate values for a row of the filtered table.
enum RowCandidate<'a> {
    Own { value: ScalarKey },
    Chain { values: &'a BTreeSet<Vec<ScalarKey>> },
}

/// Builds one row's candidate values for every proof source. `own` reads a folded value from the
/// row's own column; `foreign` reads the row's raw join key of the first chain hop.
fn row_tuple_candidates<'a>(
    sources: &'a [CrossTupleSource],
    lookups: &'a [TupleLookup],
    mut own: impl FnMut(usize) -> Option<ScalarKey>,
    mut foreign: impl FnMut(usize) -> Option<ScalarKey>,
) -> Option<Vec<RowCandidate<'a>>> {
    let mut candidates = Vec::with_capacity(sources.len());
    for (source, lookup) in sources.iter().zip(lookups) {
        match source {
            CrossTupleSource::Own { column, .. } => {
                candidates.push(RowCandidate::Own { value: own(*column)? });
            }
            CrossTupleSource::Chain { hops, .. } => {
                let key = relationship_key_of(&foreign(hops[0].0)?);
                let values = lookup.as_ref()?.get(&key)?;
                candidates.push(RowCandidate::Chain { values });
            }
        }
    }
    Some(candidates)
}

/// One source's accepted-tuple index: each projection value maps to the indices of the accepted
/// tuples with that projection, and the source's compact coordinates place its values in the
/// complete tuple.
enum IndexedSource {
    Own { position: usize, index: BTreeMap<ScalarKey, Vec<usize>> },
    Chain { positions: Vec<usize>, index: BTreeMap<Vec<ScalarKey>, Vec<usize>> },
}

/// Indexed matcher for one enforced tuple proof against rows of one table. Built once per proof
/// and table: a row whose sources each have one candidate checks one complete tuple with indexed
/// set membership; genuinely multi-valued sources intersect the accepted tuples their candidates
/// reach, so duplicate one-side keys across independent chains cannot multiply candidates into a
/// Cartesian product.
struct TupleProofMatcher<'a> {
    sources: Vec<IndexedSource>,
    allowed: &'a BTreeSet<Vec<ScalarKey>>,
    width: usize,
}

impl<'a> TupleProofMatcher<'a> {
    fn new(sources: &[CrossTupleSource], allowed: &'a BTreeSet<Vec<ScalarKey>>, width: usize) -> Self {
        let sources = sources
            .iter()
            .map(|source| match source {
                CrossTupleSource::Own { position, .. } => {
                    let mut index: BTreeMap<ScalarKey, Vec<usize>> = BTreeMap::new();
                    for (tuple_index, tuple) in allowed.iter().enumerate() {
                        if let Some(value) = tuple.get(*position) {
                            index.entry(value.clone()).or_default().push(tuple_index);
                        }
                    }
                    IndexedSource::Own { position: *position, index }
                }
                CrossTupleSource::Chain { positions, .. } => {
                    let mut index: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
                    for (tuple_index, tuple) in allowed.iter().enumerate() {
                        if positions.iter().all(|position| *position < tuple.len()) {
                            let projection: Vec<ScalarKey> = positions.iter().map(|position| tuple[*position].clone()).collect();
                            index.entry(projection).or_default().push(tuple_index);
                        }
                    }
                    IndexedSource::Chain { positions: positions.clone(), index }
                }
            })
            .collect();
        Self { sources, allowed, width }
    }

    /// Whether some accepted tuple matches every source's row candidates. A singleton row builds
    /// the complete tuple and uses the indexed accepted set; a row with multi-valued chain
    /// candidates intersects the accepted-tuple indices those candidates reach.
    fn matches(&self, candidates: &[RowCandidate<'_>]) -> bool {
        let single = candidates.iter().all(|candidate| match candidate {
            RowCandidate::Own { .. } => true,
            RowCandidate::Chain { values } => values.len() == 1,
        });
        if single {
            let mut tuple = vec![ScalarKey::Blank; self.width];
            for (source, candidate) in self.sources.iter().zip(candidates) {
                match (source, candidate) {
                    (IndexedSource::Own { position, .. }, RowCandidate::Own { value }) => tuple[*position] = value.clone(),
                    (IndexedSource::Chain { positions, .. }, RowCandidate::Chain { values }) => {
                        let Some(values) = values.iter().next() else { return false };
                        for (position, value) in positions.iter().zip(values) {
                            tuple[*position] = value.clone();
                        }
                    }
                    _ => return false,
                }
            }
            return self.allowed.contains(&tuple);
        }
        let mut reachable: Vec<BTreeSet<usize>> = Vec::with_capacity(self.sources.len());
        for (source, candidate) in self.sources.iter().zip(candidates) {
            let mut indices: BTreeSet<usize> = BTreeSet::new();
            match (source, candidate) {
                (IndexedSource::Own { index, .. }, RowCandidate::Own { value }) => {
                    let Some(matched) = index.get(value) else { return false };
                    indices.extend(matched.iter().copied());
                }
                (IndexedSource::Chain { index, .. }, RowCandidate::Chain { values }) => {
                    for candidate in *values {
                        if let Some(matched) = index.get(candidate) {
                            indices.extend(matched.iter().copied());
                        }
                    }
                    if indices.is_empty() {
                        return false;
                    }
                }
                _ => return false,
            }
            reachable.push(indices);
        }
        let Some((smallest_position, smallest)) = reachable.iter().enumerate().min_by_key(|(_, set)| set.len()) else {
            return true;
        };
        smallest
            .iter()
            .any(|tuple_index| reachable.iter().enumerate().all(|(position, set)| position == smallest_position || set.contains(tuple_index)))
    }
}

/// A set of column-value filters. A column with several keys is an OR; different columns are
/// ANDed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterContext {
    pub filters: BTreeMap<(usize, usize), BTreeSet<ScalarKey>>,
    /// Relationship behaviour set by `USERELATIONSHIP`/`CROSSFILTER` inside CALCULATE:
    /// relationship index -> [`RelationshipFlow`].
    pub relationships: BTreeMap<usize, RelationshipFlow>,
    /// Same-table tuple constraints that per-column sets cannot represent exactly.
    pub tuple_filters: Vec<TupleFilter>,
    /// Monotonic CALCULATE scope used to distinguish inherited and sibling tuple proofs.
    pub tuple_scope: usize,
    /// Columns already filtered by a sibling argument in the current CALCULATE; a second filter
    /// on one of them intersects instead of replacing.
    pub sibling_columns: BTreeSet<(usize, usize)>,
}

impl FilterContext {
    pub fn clear(&mut self) {
        self.filters.clear();
        self.tuple_filters.clear();
        self.sibling_columns.clear();
    }

    /// Sets a column filter. The keys keep their own variant and spelling; `matches` compares the
    /// represented values through [`folded_key`] (case-insensitive text, numeric value across
    /// variants) instead of the stored representation.
    pub fn set(&mut self, table: usize, column: usize, values: impl IntoIterator<Item = ScalarKey>) {
        self.filters.insert((table, column), values.into_iter().collect());
    }

    /// Projects tuple proofs onto a replaced column's new key set. Tuples whose replaced
    /// coordinate falls outside the new keys are dropped; when that empties the proof the
    /// replacement is disjoint from the accepted selection, so it is rejected instead of being
    /// silently widened. Untouched coordinates remain constrained.
    ///
    /// A replacement that drops a proof's final coordinate supersedes the whole proof when the
    /// proof is inherited (an older CALCULATE scope, `scope < self.tuple_scope`) or when
    /// `retire_emptied` marks a row transition that owns the replaced column. A same-scope
    /// sibling proof stays (possibly zero-coordinate) so validation rejects a cross-pair
    /// selection in either argument order, and `KEEPFILTERS` keeps its intersection semantics.
    fn restrict_tuple_proofs(
        &mut self,
        table: usize,
        column: usize,
        keys: &BTreeSet<ScalarKey>,
        intersection: bool,
        retire_emptied: bool,
    ) -> Result<(), EvalError> {
        let allowed: BTreeSet<ScalarKey> = keys.iter().map(folded_key).collect();
        let scope = self.tuple_scope;
        let replace = !intersection && !keys.is_empty();
        self.tuple_filters.retain_mut(|tuple_filter| {
            let Some(position) = tuple_filter.targets.iter().position(|target| *target == (table, column)) else {
                return true;
            };
            let last_coordinate = tuple_filter.targets.len() == 1;
            let projected: BTreeSet<Vec<ScalarKey>> = tuple_filter
                .tuples
                .iter()
                .filter(|tuple| tuple.get(position).is_some_and(|key| allowed.contains(&folded_key(key))))
                .map(|tuple| {
                    let mut coordinates = tuple.clone();
                    coordinates.remove(position);
                    coordinates
                })
                .collect();
            if projected.is_empty() {
                // An empty replacement (no value matches anywhere), an empty KEEPFILTERS
                // intersection, or a disjoint replacement is only invalid if the completed
                // context still admits rows outside the proof; keep an empty proof and let final
                // validation decide. Untouched coordinates are preserved when there are no keys.
                tuple_filter.targets.remove(position);
                tuple_filter.tuples = if replace {
                    BTreeSet::new()
                } else {
                    tuple_filter
                        .tuples
                        .iter()
                        .map(|tuple| {
                            let mut coordinates = tuple.clone();
                            if position < coordinates.len() {
                                coordinates.remove(position);
                            }
                            coordinates
                        })
                        .collect()
                };
            } else {
                tuple_filter.targets.remove(position);
                tuple_filter.tuples = projected;
            }
            !(last_coordinate && !intersection && (retire_emptied || tuple_filter.scope < scope))
        });
        Ok(())
    }

    /// Drops one coordinate from tuple proofs on `table`, keeping correlations on the remaining
    /// columns. Proofs that become zero-column are removed: after their last constrained column
    /// is cleared there is no longer anything to validate, the same as a whole-table removal.
    fn remove_tuple_column(&mut self, table: usize, column: usize) {
        self.tuple_filters.retain_mut(|tuple_filter| {
            let Some(position) = tuple_filter.targets.iter().position(|target| *target == (table, column)) else {
                return true;
            };
            tuple_filter.targets.remove(position);
            tuple_filter.tuples = tuple_filter
                .tuples
                .iter()
                .map(|tuple| {
                    let mut coordinates = tuple.clone();
                    if position < coordinates.len() {
                        coordinates.remove(position);
                    }
                    coordinates
                })
                .collect();
            // Only a proof emptied by this removal is retired; an already zero-coordinate proof
            // owned elsewhere stays for final validation.
            !tuple_filter.targets.is_empty()
        });
    }

    /// Projects only proofs inherited from an older CALCULATE scope, retaining proofs installed
    /// by the current call until final validation. A proof whose last coordinate is dropped is
    /// retired, matching [`Self::remove_tuple_column`].
    fn remove_inherited_tuple_column(&mut self, table: usize, column: usize) {
        let scope = self.tuple_scope;
        self.tuple_filters.retain_mut(|tuple_filter| {
            if tuple_filter.scope >= scope {
                return true;
            }
            let Some(position) = tuple_filter.targets.iter().position(|target| *target == (table, column)) else {
                return true;
            };
            tuple_filter.targets.remove(position);
            tuple_filter.tuples = tuple_filter
                .tuples
                .iter()
                .map(|tuple| {
                    let mut coordinates = tuple.clone();
                    if position < coordinates.len() {
                        coordinates.remove(position);
                    }
                    coordinates
                })
                .collect();
            !tuple_filter.targets.is_empty()
        });
    }

    pub fn remove_table(&mut self, table: usize) {
        self.filters.retain(|(t, _), _| *t != table);
        self.retire_table_proofs(table);
    }

    /// Drops the tuple coordinates that belong to `table`, retiring proofs left without a
    /// coordinate. A cross-table proof keeps its remaining coordinates.
    pub(crate) fn retire_table_proofs(&mut self, table: usize) {
        self.tuple_filters.retain_mut(|tuple_filter| {
            // A zero-coordinate proof kept for final validation belongs to no removed table here.
            if !tuple_filter.touches_table(table) {
                return true;
            }
            for position in (0..tuple_filter.targets.len()).rev() {
                if tuple_filter.targets[position].0 == table {
                    tuple_filter.targets.remove(position);
                    tuple_filter.tuples = tuple_filter
                        .tuples
                        .iter()
                        .map(|tuple| {
                            let mut coordinates = tuple.clone();
                            if position < coordinates.len() {
                                coordinates.remove(position);
                            }
                            coordinates
                        })
                        .collect();
                }
            }
            !tuple_filter.targets.is_empty()
        });
    }

    fn matches(&self, table: usize, column: usize, value: &Scalar) -> bool {
        match self.filters.get(&(table, column)) {
            // Both sides fold through the same rule, so text ignores case and a numeric key
            // matches its other variants (a caller may insert keys into the public map directly).
            Some(values) => {
                // Fast path: the exact key is usually in the set; only a miss folds.
                let exact = ScalarKey::from(value);
                values.contains(&exact) || {
                    let wanted = folded_key(&exact);
                    values.iter().any(|allowed| folded_key(allowed) == wanted)
                }
            }
            None => true,
        }
    }
}

/// One row of the evaluation row context.
///
/// `values` is the row's data, never a position in a derived table: iterators over `FILTER` or
/// `ADDCOLUMNS` results must still resolve the original values. `names` mirrors `values` so
/// unqualified `[Column]` references can find columns added by `ADDCOLUMNS`/`SELECTCOLUMNS`.
/// `model_columns` maps a value back to its model column in `lineage` (`None` for computed
/// columns), which lets a measure's context transition turn the row back into filters without
/// guessing from positions.
#[derive(Clone, Debug)]
pub(crate) struct RowFrame {
    pub(crate) lineage: Option<usize>,
    pub(crate) names: Vec<String>,
    pub(crate) values: Vec<Scalar>,
    /// The model `(table, column)` each value comes from; `None` for computed columns. A
    /// mixed-table projection can map columns from several tables in one frame.
    pub(crate) model_columns: Vec<Option<(usize, usize)>>,
}

impl RowFrame {
    fn get_column(&self, table: usize, column: usize) -> Option<&Scalar> {
        self.model_columns.iter().position(|candidate| *candidate == Some((table, column))).and_then(|index| self.values.get(index))
    }

    fn get_name(&self, name: &str) -> Option<Scalar> {
        self.names.iter().position(|candidate| candidate.eq_ignore_ascii_case(name)).and_then(|index| self.values.get(index)).cloned()
    }

    /// Model tables this frame maps at least one value from, in column order.
    ///
    /// A plain row frame maps one table; a mixed-table `TREATAS` projection maps each source
    /// column to its own table, so relationship navigation must consider every mapped table.
    fn mapped_tables(&self) -> impl Iterator<Item = usize> + '_ {
        self.model_columns.iter().enumerate().filter_map(|(index, mapped)| {
            let (table, _) = (*mapped)?;
            let duplicate = self.model_columns[..index].iter().any(|earlier| matches!(earlier, Some((earlier_table, _)) if *earlier_table == table));
            (!duplicate).then_some(table)
        })
    }
}

/// Instrumentation counters for the columnar evaluation substrate.
///
/// Every counter counts *calls served by* [`ModelStorage`], not bytes or timing, so a test can
/// assert that a formula really took the storage path. [`Evaluator::storage_stats`] snapshots
/// them. They are atomic, so an [`Evaluator`] stays `Sync` and can be shared; an evaluation itself
/// never reads them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageStats {
    /// Column aggregate fast paths (`SUM`, `AVERAGE`, `PRODUCT`, `MIN`, `MAX`, `COUNT`, `COUNTA`,
    /// `COUNTBLANK`, `DISTINCTCOUNT`, `APPROXIMATEDISTINCTCOUNT`).
    pub aggregates: u64,
    /// `*X` iterators answered from a column instead of a per-row frame.
    pub iterators: u64,
    /// `COUNTROWS` answered from a filtered row-id set.
    pub count_rows: u64,
    /// `RELATED` resolved through a [`RelationshipIndex`](crate::storage::RelationshipIndex).
    pub related: u64,
    /// `RELATEDTABLE` answered through a relationship index.
    pub related_table: u64,
    /// `VALUES`/`DISTINCT` served from column storage (string columns via the dictionary).
    pub distinct_values: u64,
    /// Pivot rows grouped from columns.
    pub pivot_group_rows: u64,
    /// Column filter scans executed by [`TableStorage::filter_rows`].
    pub filter_scans: u64,
    /// Relationship index probes (`rows_from`/`rows_to`).
    pub relationship_lookups: u64,
    /// Model rows served from columns instead of materialized model row vectors.
    pub rows_from_storage: u64,
    /// Calls that had to fall back to a model row scan because the storage is absent, not
    /// faithful, or cannot answer the call.
    pub row_scan_fallbacks: u64,
}

#[derive(Debug, Default)]
struct StorageCounters {
    aggregates: AtomicU64,
    iterators: AtomicU64,
    count_rows: AtomicU64,
    related: AtomicU64,
    related_table: AtomicU64,
    distinct_values: AtomicU64,
    pivot_group_rows: AtomicU64,
    filter_scans: AtomicU64,
    relationship_lookups: AtomicU64,
    rows_from_storage: AtomicU64,
    row_scan_fallbacks: AtomicU64,
}

impl StorageCounters {
    fn bump(&self, counter: fn(&StorageCounters) -> &AtomicU64) {
        counter(self).fetch_add(1, AtomicOrdering::Relaxed);
    }

    fn add(&self, counter: fn(&StorageCounters) -> &AtomicU64, amount: usize) {
        let amount = u64::try_from(amount).unwrap_or(u64::MAX);
        counter(self).fetch_add(amount, AtomicOrdering::Relaxed);
    }

    fn snapshot(&self) -> StorageStats {
        StorageStats {
            aggregates: self.aggregates.load(AtomicOrdering::Relaxed),
            iterators: self.iterators.load(AtomicOrdering::Relaxed),
            count_rows: self.count_rows.load(AtomicOrdering::Relaxed),
            related: self.related.load(AtomicOrdering::Relaxed),
            related_table: self.related_table.load(AtomicOrdering::Relaxed),
            distinct_values: self.distinct_values.load(AtomicOrdering::Relaxed),
            pivot_group_rows: self.pivot_group_rows.load(AtomicOrdering::Relaxed),
            filter_scans: self.filter_scans.load(AtomicOrdering::Relaxed),
            relationship_lookups: self.relationship_lookups.load(AtomicOrdering::Relaxed),
            rows_from_storage: self.rows_from_storage.load(AtomicOrdering::Relaxed),
            row_scan_fallbacks: self.row_scan_fallbacks.load(AtomicOrdering::Relaxed),
        }
    }
}

/// An evaluator with pre-bound measures and one columnar copy of the model.
pub struct Evaluator<'a> {
    model: &'a DataModel,
    measures: Vec<BoundExpr>,
    /// The columnar substrate, when [`ModelStorage::from_model`] succeeded.
    storage: Option<ModelStorage>,
    /// Why no substrate exists. Kept instead of failing evaluation: a model with duplicate table
    /// names or a relationship naming a missing table still evaluates through the row scan, which
    /// is the behaviour this evaluator had before storage existed.
    storage_error: Option<StorageError>,
    counters: StorageCounters,
    /// One memo slot a family may fill with an expensive per-evaluation value (a BM25 corpus, an
    /// index). It lives on the `Evaluator`, so it is built once per evaluation and cannot leak
    /// across models — a thread-local would survive a second evaluation on the same stack.
    #[allow(dead_code)] // the family that fills it (a corpus statistic) ships in its own slice
    memo: std::sync::Mutex<Option<(&'static str, Box<dyn std::any::Any + Send>)>>,
}

impl<'a> Evaluator<'a> {
    pub fn new(model: &'a DataModel) -> Result<Self, BindError> {
        let binder = Binder::new(model);
        // Reject cyclic measure dependencies here: `eval_measure` recurses through measure
        // references and would otherwise overflow the stack on every evaluation path.
        binder.dependency_graph()?;
        let mut measures = Vec::with_capacity(model.measures.len());
        for measure in &model.measures {
            let Some(expr) = &measure.expr else {
                return Err(BindError { message: format!("measure `{}` has no parsed formula", measure.name), span: crate::Span::empty() });
            };
            measures.push(binder.bind_expression(expr)?);
        }
        // One columnar copy for the evaluator's lifetime. A model that cannot be materialized is
        // not an evaluation error: the row-scan path stays available and the reason is reported by
        // `storage_error`.
        let (storage, storage_error) = match ModelStorage::from_model(model) {
            Ok(storage) => (Some(storage), None),
            Err(error) => (None, Some(error)),
        };
        Ok(Evaluator { model, measures, storage, storage_error, counters: StorageCounters::default(), memo: std::sync::Mutex::new(None) })
    }

    /// Runs `with` against the value memoized under `tag`, building it with `build` on first use.
    ///
    /// A family that needs an expensive statistic once per evaluation (a corpus, an index) stores
    /// it here. `T` is cloned out of the slot, so `with` cannot deadlock on the lock; a slot
    /// written for another tag is replaced.
    #[allow(dead_code)]
    pub(crate) fn memoized<T: 'static + Send + Clone, R>(&self, tag: &'static str, build: impl FnOnce() -> T, with: impl FnOnce(&T) -> R) -> R {
        let cached = {
            let slot = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
            match slot.as_ref() {
                Some((existing, value)) if *existing == tag => value.downcast_ref::<T>().cloned(),
                _ => None,
            }
        };
        let value = match cached {
            Some(value) => value,
            None => {
                let built = build();
                let mut slot = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
                *slot = Some((tag, Box::new(built.clone())));
                built
            }
        };
        with(&value)
    }

    /// The columnar substrate, when the model could be materialized.
    pub fn storage(&self) -> Option<&ModelStorage> {
        self.storage.as_ref()
    }

    /// Why the columnar substrate is absent, when it is.
    ///
    /// Absent storage is deliberately not a construction error: a model with duplicate table or
    /// column names, or a relationship naming a missing endpoint, used to evaluate through the row
    /// scan and still does. The evaluator reports the reason here (and counts every fallback in
    /// [`StorageStats::row_scan_fallbacks`]) instead of failing every formula in such a model.
    pub fn storage_error(&self) -> Option<&StorageError> {
        self.storage_error.as_ref()
    }

    /// A snapshot of the storage instrumentation counters.
    pub fn storage_stats(&self) -> StorageStats {
        self.counters.snapshot()
    }

    /// The substrate when it is a transparent substitute for the model rows.
    ///
    /// Every caller that asks and does not get one takes the row-scan path, which is exactly the
    /// `row_scan_fallbacks` counter.
    fn substrate(&self) -> Option<&ModelStorage> {
        let storage = self.storage.as_ref().filter(|storage| storage.is_faithful());
        if storage.is_none() {
            self.bump(|counters| &counters.row_scan_fallbacks);
        }
        storage
    }

    fn bump(&self, counter: fn(&StorageCounters) -> &AtomicU64) {
        self.counters.bump(counter);
    }

    fn note_rows(&self, rows: usize) {
        self.counters.add(|counters| &counters.rows_from_storage, rows);
    }

    /// Records that pivot grouping read `rows` source rows from columns.
    pub(crate) fn note_pivot_rows(&self, rows: usize) {
        self.counters.add(|counters| &counters.pivot_group_rows, rows);
    }

    pub fn model(&self) -> &'a DataModel {
        self.model
    }

    /// Evaluates an expression with an empty filter context.
    pub fn evaluate(&self, expr: &BoundExpr) -> Result<Scalar, EvalError> {
        self.evaluate_with(expr, FilterContext::default())
    }

    pub fn evaluate_with(&self, expr: &BoundExpr, filters: FilterContext) -> Result<Scalar, EvalError> {
        self.validate_tuple_filters(&filters)?;
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope: None, measure_depth: 0 };
        self.eval(expr, &mut ctx)
    }

    pub fn evaluate_table(&self, expr: &BoundExpr) -> Result<TableValue, EvalError> {
        let mut ctx = Context { filters: FilterContext::default(), rows: Vec::new(), vars: Vec::new(), grouping_scope: None, measure_depth: 0 };
        self.validate_tuple_filters(&ctx.filters)?;
        self.eval_table(expr, &mut ctx)
    }

    pub fn evaluate_measure(&self, name: &str, filters: FilterContext) -> Result<Scalar, EvalError> {
        let index = self.model.measure_index(name).ok_or_else(|| EvalError::new(format!("unknown measure `{name}`")))?;
        self.validate_tuple_filters(&filters)?;
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope: None, measure_depth: 0 };
        self.eval_measure(index, &mut ctx)
    }

    pub(crate) fn eval(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<Scalar, EvalError> {
        match expr {
            BoundExpr::Literal(literal) => Ok(literal_value(literal)),
            BoundExpr::Column { table, column } => self.column_value(*table, *column, ctx),
            BoundExpr::UnqualifiedColumn { name } => self.unqualified_column(name, ctx),
            BoundExpr::Measure(index) => self.eval_measure(*index, ctx),
            BoundExpr::Table(_) => Err(EvalError::new("a table expression cannot be used as a scalar")),
            BoundExpr::Call { spec, args } => self.call(spec.name, args, ctx),
            BoundExpr::Unary { op, expr } => {
                let value = self.eval(expr, ctx)?;
                unary(*op, value)
            }
            BoundExpr::Binary { op, left, right } => {
                if *op == BinaryOp::In {
                    return self.eval_in(left, right, ctx);
                }
                let left = self.eval(left, ctx)?;
                let right = self.eval(right, ctx)?;
                binary(*op, left, right)
            }
            BoundExpr::TableConstructor(_) => Err(EvalError::new("a table constructor cannot be used as a scalar")),
            BoundExpr::Tuple(_) => Err(EvalError::new("a row constructor cannot be used as a scalar")),
            BoundExpr::Variable { index, .. } => {
                ctx.vars.get(*index).cloned().ok_or_else(|| EvalError::new(format!("variable index {index} is out of scope")))
            }
            BoundExpr::Keyword(name) => Ok(Scalar::String(name.clone())),
            BoundExpr::VarReturn { vars, body } => {
                let saved = ctx.vars.len();
                let mut failure = None;
                for var in vars {
                    match self.eval(&var.expr, ctx) {
                        Ok(value) => ctx.vars.push(value),
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    }
                }
                let result = match failure {
                    Some(error) => Err(error),
                    None => self.eval(body, ctx),
                };
                // Truncate on initializer failure too, so an `IFERROR` alternative in the caller
                // never reads variables left behind by the abandoned block.
                ctx.vars.truncate(saved);
                result
            }
        }
    }

    /// DAX context transition: every active row frame becomes an equivalent filter context.
    ///
    /// `CALCULATE`/`CALCULATETABLE` and measure references both start from this context: each
    /// active row frame's model columns become single-value filters, outermost first so an inner
    /// frame replaces an outer frame's filter on the same column, and the caller then evaluates
    /// with the row frames cleared. This matches `all_row_filters` for `RELATEDTABLE`. Computed
    /// columns (`ADDCOLUMNS`/`SELECTCOLUMNS`) carry no model column, so they contribute no
    /// filter. A mixed-table projection maps each column to its own `(table, column)` pair and
    /// contributes a filter for each mapped column.
    pub(crate) fn transitioned_filters(&self, ctx: &Context) -> FilterContext {
        let mut filters = ctx.filters.clone();
        // An inner frame replaces an outer frame's value on the same mapped column, so resolve
        // the innermost value per column before restricting tuple proofs; applying the outer
        // value to a proof first would leave a stale projection after the inner frame replaces
        // the column it was projected from.
        let mut resolved: BTreeMap<(usize, usize), ScalarKey> = BTreeMap::new();
        for frame in &ctx.rows {
            for (index, mapped) in frame.model_columns.iter().enumerate() {
                if let (Some((table, column)), Some(value)) = (mapped, frame.values.get(index))
                    && self.model.tables.get(*table).is_some()
                {
                    resolved.insert((*table, *column), ScalarKey::from(value));
                }
            }
        }
        for ((table, column), key) in resolved {
            filters.set(table, column, [key.clone()]);
            // A row replacement keeps the inherited proofs that still agree with the resolved row
            // value, projecting away the replaced coordinate. Only a proof whose final coordinate
            // this transition removed is retired; a pre-existing zero-coordinate proof owned by
            // another filter stays for validation.
            let keys = BTreeSet::from([key]);
            let _ = filters.restrict_tuple_proofs(table, column, &keys, false, true);
        }
        filters
    }

    /// Filter context produced by every active row frame, outermost first.
    ///
    /// Both `RELATEDTABLE` here and `transitioned_filters` for `CALCULATE`/measure references
    /// convert every active row frame, so nested iterators restrict each other in both forms: a
    /// store iterator around a product iterator must not count every store's rows per product.
    /// A row frame **replaces** an existing filter on the same model column, matching
    /// `transitioned_filters` and DAX context-transition precedence; it does not intersect with
    /// it. The index and scan paths both consume this context, so they agree.
    fn all_row_filters(&self, ctx: &Context) -> FilterContext {
        let mut filters = ctx.filters.clone();
        for frame in &ctx.rows {
            for (index, mapped) in frame.model_columns.iter().enumerate() {
                if let (Some((table, column)), Some(value)) = (mapped, frame.values.get(index))
                    && self.model.tables.get(*table).is_some()
                {
                    filters.set(*table, *column, [ScalarKey::from(value)]);
                }
            }
        }
        filters
    }

    pub(crate) fn eval_measure(&self, index: usize, ctx: &mut Context) -> Result<Scalar, EvalError> {
        let expr = self.measures.get(index).ok_or_else(|| EvalError::new(format!("measure index {index} is out of range")))?;
        // The binder proves the acyclic chain, but evaluation still recurses per link; cap the
        // nesting so a hostile chain returns an error rather than aborting the process.
        const MAX_MEASURE_DEPTH: usize = 256;
        let depth = ctx.measure_depth;
        if depth >= MAX_MEASURE_DEPTH {
            return Err(EvalError::new("measure chain is too deep to evaluate"));
        }
        let mut filters = self.transitioned_filters(ctx);
        filters.tuple_scope += 1;
        self.validate_tuple_filters(&filters)?;
        // A measure keeps the grouping scope it is called from.
        let mut inner = Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope: ctx.grouping_scope.clone(), measure_depth: depth + 1 };
        self.eval(expr, &mut inner)
    }

    pub(crate) fn column_value(&self, table: usize, column: usize, ctx: &mut Context) -> Result<Scalar, EvalError> {
        // A projection can carry the table's lineage without exposing every column (for example
        // `TREATAS(..., Products[Color])` inside a Products row iterator); a frame that lacks the
        // column must not shadow an outer row that carries it. Mixed-table projections carry a
        // per-column mapping instead of a single table lineage.
        if let Some(value) = ctx.rows.iter().rev().find_map(|frame| frame.get_column(table, column)) {
            return Ok(value.clone());
        }
        // Without a row frame the answer must be a genuine singleton of the *visible* column, with
        // the `VALUES` collation: a filter of `{"missing"}` that matches no row, or one that matches
        // both `"A"` and `"a"` (one value), must not answer as if the column held one value. The
        // storage path reads only this column of the visible rows and stops at the second distinct
        // value; the row scan is the fallback when storage cannot answer.
        let mut first: Option<(ScalarKey, Scalar)> = None;
        let mut single = true;
        let mut visit = |value: Scalar| {
            let key = distinct_key(&value);
            match &first {
                None => first = Some((key, value)),
                Some((seen, _)) if *seen != key => single = false,
                Some(_) => {}
            }
            single
        };
        if let Some(storage) = self.substrate()
            && let Some(rows) = self.filtered_row_ids(table, &ctx.filters)
        {
            self.bump(|counters| &counters.distinct_values);
            self.note_rows(rows.len());
            for row in rows {
                if !visit(storage.value(table, column, row).unwrap_or(Scalar::Blank)) {
                    break;
                }
            }
        } else {
            for value in self.table(table, &ctx.filters).column(column) {
                if !visit(value) {
                    break;
                }
            }
        }
        match first {
            Some((_, value)) if single => Ok(value),
            _ => Err(EvalError::new("a column reference needs a row or a single-value filter context")),
        }
    }

    pub(crate) fn unqualified_column(&self, name: &str, ctx: &mut Context) -> Result<Scalar, EvalError> {
        for frame in ctx.rows.iter().rev() {
            if let Some(value) = frame.get_name(name) {
                return Ok(value);
            }
            if let Some(table) = frame.lineage
                && let Some(column) = self.model.column_index(table, name)
                && let Some(value) = frame.get_column(table, column)
            {
                return Ok(value.clone());
            }
        }
        let tables = self.model.tables_with_column(name);
        if tables.len() == 1 {
            let table = tables[0];
            if let Some(column) = self.model.column_index(table, name) {
                return self.column_value(table, column, ctx);
            }
        }
        Err(EvalError::new(format!("column `[{name}]` is ambiguous or out of row context")))
    }

    /// Rows of `table` that survive `filters`, in ascending row order, computed from storage.
    ///
    /// Column filters are applied with [`TableStorage::filter_rows`] and intersected; filters on
    /// related tables propagate through [`RelationshipIndex`](crate::storage::RelationshipIndex)
    /// key indexes instead of rescanning key columns. `None` means the row scan must answer
    /// instead: no substrate, a model that is not faithfully materialized, or a filter or
    /// relationship the storage cannot resolve.
    pub(crate) fn filtered_row_ids(&self, table: usize, filters: &FilterContext) -> Option<Vec<usize>> {
        let rows = self.filtered_row_ids_inner(table, filters, &mut BTreeSet::new());
        if rows.is_none() {
            self.bump(|counters| &counters.row_scan_fallbacks);
        }
        rows
    }

    /// [`Self::filtered_row_ids`] with the relationship propagation path.
    ///
    /// `visited` mirrors the recursion of the row-based filter: a chain that leads back to a table
    /// already being filtered contributes no rows, exactly like the scan path.
    fn filtered_row_ids_inner(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> Option<Vec<usize>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        if !visited.insert(table) {
            return Some(Vec::new());
        }
        let rows = self.collect_filtered_rows(storage, table_storage, table, filters, visited);
        visited.remove(&table);
        rows
    }

    /// Applies direct filters and relationship propagation to `table`. Split out of
    /// [`Self::filtered_row_ids_inner`] so the `visited` bookkeeping happens on every exit.
    fn collect_filtered_rows(
        &self,
        storage: &ModelStorage,
        table_storage: &TableStorage,
        table: usize,
        filters: &FilterContext,
        visited: &mut BTreeSet<usize>,
    ) -> Option<Vec<usize>> {
        let column_count = self.model.tables.get(table).map_or(0, |model_table| model_table.columns.len());
        let mut rows: Option<Vec<usize>> = None;
        for ((filter_table, column), keys) in &filters.filters {
            if *filter_table != table {
                continue;
            }
            // The scan path ignores a filter on a column the table does not have; storage cannot
            // express that, so hand the call back.
            if *column >= column_count {
                return None;
            }
            let wanted: Vec<ScalarKey> = keys.iter().cloned().collect();
            let matched = match table_storage.filter_rows(*column, &wanted) {
                Ok(matched) => matched,
                Err(_) => return None,
            };
            self.bump(|counters| &counters.filter_scans);
            rows = Some(match rows {
                None => matched,
                Some(current) => intersect_rows(current, &matched),
            });
        }
        let mut rows = rows.unwrap_or_else(|| (0..table_storage.row_count()).collect());

        for (index, relationship) in storage.relationships().iter().enumerate() {
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            // `other` is the side whose filters reach `table`: the one side when filters flow
            // one-to-many (this table is the many side), the many side for the reverse direction.
            let (other, self_column, other_column) = if relationship.from_table == table {
                if !flow.one_to_many {
                    continue;
                }
                (relationship.to_table, relationship.from_column, relationship.to_column)
            } else if relationship.to_table == table {
                if !flow.many_to_one {
                    continue;
                }
                (relationship.from_table, relationship.to_column, relationship.from_column)
            } else {
                continue;
            };
            let mut probe = visited.clone();
            if visited.contains(&other) || !self.table_has_filter(other, filters, &mut probe) {
                continue;
            }
            let other_rows = self.filtered_row_ids_inner(other, filters, visited)?;
            self.bump(|counters| &counters.relationship_lookups);
            // Both sides use the relationship key rule, so an `Integer` key on one side joins a
            // `Decimal` or `Currency` key on the other.
            let keys: BTreeSet<ScalarKey> = other_rows
                .iter()
                .filter_map(|row| storage.value(other, other_column, *row))
                .map(|value| relationship_key_of(&ScalarKey::from(&value)))
                .filter(|key| !crate::value::is_nan_key(key))
                .collect();
            let mut retained = Vec::with_capacity(rows.len());
            for row in rows {
                let Some(value) = storage.value(table, self_column, row) else { continue };
                let key = ScalarKey::from(&value);
                // A BLANK foreign key never joins a one-side row, whatever the related table
                // holds: it is an orphan, exactly as `column_field_value` reads it.
                if key == ScalarKey::Blank || crate::value::is_nan_key(&key) {
                    continue;
                }
                if keys.contains(&relationship_key_of(&key)) {
                    retained.push(row);
                }
            }
            rows = retained;
        }
        // Mixed-table tuple proofs restrict the rows of a table that reaches the proof's target
        // columns, preserving the projected correlation of every reachable target. The fixed
        // point applies every enforced proof to every table so a chain lookup cannot read a row
        // another proof excluded.
        if filters.tuple_filters.iter().any(|proof| proof.enforced) {
            let chain_filters = without_tuple_proofs(filters);
            let base_rows = |table: usize| self.filtered_row_ids(table, &chain_filters).unwrap_or_default();
            let read = |table: usize, column: usize, row: usize| storage.value(table, column, row);
            if let Some(retained) = self.proof_retained_rows(table, filters, &base_rows, &read)
                && let Some(keep) = retained.get(table)
            {
                let keep: BTreeSet<usize> = keep.iter().copied().collect();
                rows.retain(|row| keep.contains(row));
            }
        }
        Some(rows)
    }

    /// Whether an emptied proof still constrains `table`: the proof owned one of the table's
    /// columns, or the table reaches an owned table over the same permitted many-to-one chains a
    /// non-empty proof reads its coordinates through. An unrelated table keeps its rows.
    fn proof_rejects_table(&self, proof: &TupleFilter, table: usize, filters: &FilterContext) -> bool {
        proof.owner_tables.iter().any(|&owner| owner == table || !matches!(self.relationship_chain(filters, table, owner), ChainSearch::Unreachable))
    }

    /// How a cross-table tuple proof reads the coordinates reachable from `table`: its own
    /// column, or coordinates of a related row reached by following a chain of active
    /// many-to-one relationships from the row's foreign key. `None` when the proof does not
    /// constrain this table (a single-table proof, no reachable target, or only ambiguous
    /// targets with no constraint left to project). Unreachable targets are dropped while the
    /// reachable projection is preserved; an ambiguous reachable target is refused when a
    /// reachable constraint would otherwise be dropped.
    fn cross_tuple_sources(&self, proof: &TupleFilter, table: usize, filters: &FilterContext) -> Result<Option<CrossTupleSources>, EvalError> {
        if !proof.enforced {
            // A single-table proof is validated against its table's rows instead of row-filtered.
            return Ok(None);
        }
        if proof.targets.is_empty() {
            // A zero-coordinate proof is either satisfied by the accepted empty tuple or rejects
            // every row when no tuple is accepted; the row filter distinguishes the two. Which
            // tables it rejects is its ownership scope: an emptied proof still constrains the
            // tables it owned and the tables that reach them over a permitted chain, never an
            // unrelated table.
            if !self.proof_rejects_table(proof, table, filters) {
                return Ok(None);
            }
            return Ok(Some(CrossTupleSources { sources: Vec::new(), coordinates: Vec::new() }));
        }
        let mut sources: Vec<CrossTupleSource> = Vec::with_capacity(proof.targets.len());
        let mut coordinates: Vec<usize> = Vec::with_capacity(proof.targets.len());
        let mut ambiguous: Option<(usize, usize)> = None;
        let mut ambiguous_positions: Vec<usize> = Vec::new();
        for (target_position, &(target_table, target_column)) in proof.targets.iter().enumerate() {
            if target_table == table {
                let position = coordinates.len();
                coordinates.push(target_position);
                sources.push(CrossTupleSource::Own { position, column: target_column });
                continue;
            }
            match self.relationship_chain(filters, table, target_table) {
                ChainSearch::Unreachable => continue,
                ChainSearch::Ambiguous => {
                    ambiguous_positions.push(target_position);
                    ambiguous.get_or_insert((table, target_table));
                }
                ChainSearch::Unique(hops) => {
                    let position = coordinates.len();
                    coordinates.push(target_position);
                    let grouped = sources.iter_mut().find_map(|source| match source {
                        CrossTupleSource::Chain { positions, value_columns, hops: existing } if *existing == hops => Some((positions, value_columns)),
                        _ => None,
                    });
                    match grouped {
                        Some((positions, value_columns)) => {
                            positions.push(position);
                            value_columns.push(target_column);
                        }
                        None => sources.push(CrossTupleSource::Chain { positions: vec![position], hops, value_columns: vec![target_column] }),
                    }
                }
            }
        }
        if let Some((from, to)) = ambiguous {
            // A single reachable coordinate, or a reachable projection that is already the full
            // Cartesian product of its per-column filter sets, carries no correlation to lose.
            // Any other reachable projection would silently drop correlation and is refused.
            let mut reachable_positions = coordinates.clone();
            reachable_positions.extend(ambiguous_positions.iter().copied());
            reachable_positions.sort_unstable();
            if reachable_positions.len() <= 1 || projection_is_cartesian_complete(&proof.tuples, &reachable_positions) {
                return Ok(None);
            }
            return Err(EvalError::new(format!(
                "the cross-table tuple filter is ambiguous: {} reaches {} over several equally short relationship chains",
                self.model.tables[from].name, self.model.tables[to].name
            )));
        }
        if coordinates.is_empty() {
            return Ok(None);
        }
        Ok(Some(CrossTupleSources { sources, coordinates }))
    }

    /// The shortest chain of active many-to-one relationships leading from `from` to `to`, as
    /// `(from_column, to_table, to_column)` hops. An inactive link is skipped unless
    /// `USERELATIONSHIP`/`CROSSFILTER` activated it for this call, matching the propagation walk.
    /// Two equally short chains to the target are reported as `Ambiguous` instead of picking one
    /// by declaration order.
    fn relationship_chain(&self, filters: &FilterContext, from: usize, to: usize) -> ChainSearch {
        // Level-by-level BFS with one frontier entry per table: the entry keeps a representative
        // shortest path and the number of shortest paths reaching the table, capped at two, so
        // the frontier stays bounded by the table count instead of the path count.
        let mut visited = BTreeSet::from([from]);
        let mut level: Vec<(usize, Vec<ChainHop>, u8)> = vec![(from, Vec::new(), 1)];
        loop {
            let mut next_level: Vec<(usize, Vec<ChainHop>, u8)> = Vec::new();
            for (table, path, paths_to_table) in &level {
                for (index, relationship) in self.model.relationships.iter().enumerate() {
                    let flow = filters
                        .relationships
                        .get(&index)
                        .copied()
                        .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
                    if !flow.one_to_many || self.model.table_index(&relationship.from_table) != Some(*table) {
                        continue;
                    }
                    let Some(next) = self.model.table_index(&relationship.to_table) else { continue };
                    if visited.contains(&next) {
                        continue;
                    }
                    let (Some(from_column), Some(to_column)) =
                        (self.model.column_index(*table, &relationship.from_column), self.model.column_index(next, &relationship.to_column))
                    else {
                        continue;
                    };
                    if let Some((_, _, count)) = next_level.iter_mut().find(|(candidate, _, _)| *candidate == next) {
                        *count = count.saturating_add(*paths_to_table).min(2);
                    } else {
                        let mut next_path = path.clone();
                        next_path.push((from_column, next, to_column));
                        next_level.push((next, next_path, (*paths_to_table).min(2)));
                    }
                }
            }
            if let Some((_, path, count)) = next_level.iter().find(|(table, _, _)| *table == to) {
                return if *count > 1 { ChainSearch::Ambiguous } else { ChainSearch::Unique(path.clone()) };
            }
            if next_level.is_empty() {
                return ChainSearch::Unreachable;
            }
            for (table, _, _) in &next_level {
                visited.insert(*table);
            }
            level = next_level;
        }
    }

    /// Maps each join key of the first hop to the complete target-value tuples reachable through
    /// `hops` from the related rows retained by the filter context. Coordinates grouped in one
    /// source come from the same retained row, so a duplicate one-side key yields separate tuples
    /// instead of a coordinate-wise union, and an excluded row cannot satisfy a tuple proof. Only
    /// the needed cells are read from each retained row.
    fn chain_lookup(
        hops: &[ChainHop],
        value_columns: &[usize],
        rows: &[Vec<usize>],
        read: &dyn Fn(usize, usize, usize) -> Option<Scalar>,
    ) -> Option<ValueLookup> {
        let last = *hops.last()?;
        let mut acc: ValueLookup = BTreeMap::new();
        for &row in rows.get(last.1)? {
            let Some(key) = read(last.1, last.2, row) else { continue };
            let values: Option<Vec<ScalarKey>> =
                value_columns.iter().map(|column| read(last.1, *column, row).map(|value| folded_key(&ScalarKey::from(&value)))).collect();
            let Some(values) = values else { continue };
            // Relationship join keys stay case-sensitive; only the tuple values are folded.
            acc.entry(relationship_key_of(&ScalarKey::from(&key))).or_default().insert(values);
        }
        for index in (1..hops.len()).rev() {
            let table = hops[index - 1].1;
            let key_column = hops[index - 1].2;
            let foreign_column = hops[index].0;
            let mut next: ValueLookup = BTreeMap::new();
            for &row in rows.get(table)? {
                let (Some(key), Some(foreign)) = (read(table, key_column, row), read(table, foreign_column, row)) else {
                    continue;
                };
                if let Some(values) = acc.get(&relationship_key_of(&ScalarKey::from(&foreign))) {
                    next.entry(relationship_key_of(&ScalarKey::from(&key))).or_default().extend(values.iter().cloned());
                }
            }
            acc = next;
        }
        Some(acc)
    }

    /// Whether `table` is filtered by a column key, an enforced tuple proof targeted at it, or an
    /// owned table of an unsatisfied zero-coordinate proof, following the same permitted
    /// filter-flow edges as `table_has_filter`. `visited` carries path exclusion so a table's own
    /// proof or filter cannot feed back through a cycle, while a proof on a related table still
    /// counts through a permitted chain (for example `D` reached from `F` reached from `A`).
    fn has_filter_source(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> bool {
        if !visited.insert(table) {
            return false;
        }
        if filters.filters.keys().any(|(filtered, _)| *filtered == table) {
            return true;
        }
        if filters.tuple_filters.iter().any(|proof| {
            proof.enforced
                && (proof.targets.iter().any(|(target, _)| *target == table)
                    || (proof.targets.is_empty() && proof.tuples.is_empty() && proof.owner_tables.contains(&table)))
        }) {
            return true;
        }
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let (Some(from), Some(to)) = (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table)) else {
                continue;
            };
            let next = if from == table {
                flow.one_to_many.then_some(to)
            } else if to == table {
                flow.many_to_one.then_some(from)
            } else {
                None
            };
            if let Some(next) = next
                && next != table
                && self.has_filter_source(next, filters, visited)
            {
                return true;
            }
        }
        false
    }

    /// Tables targeted by an enforced proof (or, once every coordinate has been projected away,
    /// its former owners) or connected to one over an active relationship. The proof fixed point
    /// only materializes row ids inside this closure, so an unrelated table is never scanned or
    /// cloned on every filtered read, and a former owner is not materialized while the proof
    /// still targets another table. The owner tables survive the projection of every coordinate,
    /// so an emptied proof still reaches the tables it constrains.
    fn proof_relevant_tables(&self, filters: &FilterContext) -> BTreeSet<usize> {
        let mut relevant: BTreeSet<usize> = BTreeSet::new();
        for proof in filters.tuple_filters.iter().filter(|proof| proof.enforced) {
            if proof.targets.is_empty() {
                relevant.extend(proof.owner_tables.iter().copied());
            } else {
                relevant.extend(proof.targets.iter().map(|(table, _)| *table));
            }
        }
        relevant.retain(|table| *table < self.model.tables.len());
        let mut frontier: Vec<usize> = relevant.iter().copied().collect();
        while let Some(table) = frontier.pop() {
            for (index, relationship) in self.model.relationships.iter().enumerate() {
                let flow = filters
                    .relationships
                    .get(&index)
                    .copied()
                    .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
                if !flow.one_to_many && !flow.many_to_one {
                    continue;
                }
                let (Some(from), Some(to)) = (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table))
                else {
                    continue;
                };
                let next = if from == table {
                    Some(to)
                } else if to == table {
                    Some(from)
                } else {
                    None
                };
                if let Some(next) = next
                    && relevant.insert(next)
                {
                    frontier.push(next);
                }
            }
        }
        relevant
    }

    /// Row ids retained per table after applying every enforced tuple proof to a fixed point over
    /// the base (column/relationship) row sets. Chain lookups inside a proof read this map, so a
    /// row excluded by another proof cannot supply a lookup value. Returns `None` when the target
    /// table is outside the proof's dependency closure.
    fn proof_retained_rows(
        &self,
        target_table: usize,
        filters: &FilterContext,
        base_rows: &dyn Fn(usize) -> Vec<usize>,
        read: &dyn Fn(usize, usize, usize) -> Option<Scalar>,
    ) -> Option<Vec<Vec<usize>>> {
        let relevant = self.proof_relevant_tables(filters);
        if !relevant.contains(&target_table) {
            return None;
        }
        let table_count = self.model.tables.len();
        let mut rows: Vec<Vec<usize>> = vec![Vec::new(); table_count];
        for &table in &relevant {
            rows[table] = base_rows(table);
        }
        let tables: Vec<usize> = relevant.iter().copied().collect();
        let proofs: Vec<&TupleFilter> = filters.tuple_filters.iter().filter(|proof| proof.enforced).collect();
        loop {
            let mut changed = false;
            for &table in &tables {
                for proof in &proofs {
                    if rows[table].is_empty() {
                        continue;
                    }
                    let projected = match self.cross_tuple_sources(proof, table, filters) {
                        Ok(Some(projected)) => projected,
                        Ok(None) => continue,
                        Err(_) => {
                            rows[table].clear();
                            changed = true;
                            continue;
                        }
                    };
                    let CrossTupleSources { sources, coordinates } = projected;
                    let allowed: BTreeSet<Vec<ScalarKey>> = proof
                        .tuples
                        .iter()
                        .map(|tuple| coordinates.iter().map(|position| tuple.get(*position).map(folded_key).unwrap_or(ScalarKey::Blank)).collect())
                        .collect();
                    if allowed.is_empty() {
                        rows[table].clear();
                        changed = true;
                        continue;
                    }
                    if sources.is_empty() {
                        continue;
                    }
                    let current = rows[table].clone();
                    let matcher = TupleProofMatcher::new(&sources, &allowed, coordinates.len());
                    let lookups: Vec<TupleLookup> = sources
                        .iter()
                        .map(|source| match source {
                            CrossTupleSource::Own { .. } => None,
                            CrossTupleSource::Chain { hops, value_columns, .. } => Self::chain_lookup(hops, value_columns, &rows, read),
                        })
                        .collect();
                    let retained: Vec<usize> = current
                        .iter()
                        .copied()
                        .filter(|&row| {
                            let candidates = row_tuple_candidates(
                                &sources,
                                &lookups,
                                |column| read(table, column, row).map(|value| folded_key(&ScalarKey::from(&value))),
                                |column| read(table, column, row).map(|value| ScalarKey::from(&value)),
                            );
                            candidates.is_some_and(|candidates| matcher.matches(&candidates))
                        })
                        .collect();
                    if retained.len() != current.len() {
                        rows[table] = retained;
                        changed = true;
                    }
                }
                // A proof can remove rows after the base propagation already used the marginal
                // column filters. Re-propagate across active relationships from the currently
                // retained rows, excluding paths through this table so a table's own filter
                // cannot flow around a cycle and drop its orphan rows.
                for (index, relationship) in self.model.relationships.iter().enumerate() {
                    let (Some(from), Some(to)) = (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table))
                    else {
                        continue;
                    };
                    let flow = filters
                        .relationships
                        .get(&index)
                        .copied()
                        .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
                    let candidates = [
                        (from, to, flow.one_to_many, relationship.from_column.as_str(), relationship.to_column.as_str()),
                        (to, from, flow.many_to_one, relationship.to_column.as_str(), relationship.from_column.as_str()),
                    ];
                    for (source, related, enabled, self_column, other_column) in candidates {
                        if source != table || !enabled {
                            continue;
                        }
                        let mut probe = BTreeSet::from([table]);
                        if !self.has_filter_source(related, filters, &mut probe) {
                            continue;
                        }
                        let (Some(self_col), Some(other_col)) =
                            (self.model.column_index(table, self_column), self.model.column_index(related, other_column))
                        else {
                            continue;
                        };
                        let keys: BTreeSet<ScalarKey> = rows[related]
                            .iter()
                            .filter_map(|&row| read(related, other_col, row))
                            .map(|value| relationship_key_of(&ScalarKey::from(&value)))
                            .filter(|key| !crate::value::is_nan_key(key))
                            .collect();
                        let previous_len = rows[table].len();
                        rows[table].retain(|&row| match read(table, self_col, row) {
                            Some(value) => {
                                let key = ScalarKey::from(&value);
                                key != ScalarKey::Blank && !crate::value::is_nan_key(&key) && keys.contains(&relationship_key_of(&key))
                            }
                            None => false,
                        });
                        if rows[table].len() != previous_len {
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        Some(rows)
    }

    /// Row ids of `table` retained by the column filters and relationship propagation (without
    /// tuple proofs), mirroring the scan path's padding of ragged rows. The visited set keeps
    /// cycles bounded.
    fn scan_filtered_row_ids(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> Vec<usize> {
        let Some(model_table) = self.model.tables.get(table) else { return Vec::new() };
        if !visited.insert(table) {
            return Vec::new();
        }
        let mut ids: Vec<usize> = model_table
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                model_table.columns.iter().enumerate().all(|(column, _)| match padded_cell(model_table, row, column) {
                    Some(value) => filters.matches(table, column, &value),
                    None => true,
                })
            })
            .map(|(row, _)| row)
            .collect();
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            let (Some(from), Some(to)) = (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table)) else {
                continue;
            };
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let (other, self_column, other_column) = if from == table {
                if !flow.one_to_many {
                    continue;
                }
                (to, &relationship.from_column, &relationship.to_column)
            } else if to == table {
                if !flow.many_to_one {
                    continue;
                }
                (from, &relationship.to_column, &relationship.from_column)
            } else {
                continue;
            };
            let mut probe = visited.clone();
            if visited.contains(&other) || !self.table_has_filter(other, filters, &mut probe) {
                continue;
            }
            let (Some(self_col), Some(other_col)) = (self.model.column_index(table, self_column), self.model.column_index(other, other_column))
            else {
                continue;
            };
            let Some(other_table) = self.model.tables.get(other) else { continue };
            let keys: BTreeSet<ScalarKey> = self
                .scan_filtered_row_ids(other, filters, visited)
                .into_iter()
                .filter_map(|row| other_table.rows.get(row).and_then(|cells| padded_cell(other_table, cells, other_col)))
                .map(|value| relationship_key_of(&ScalarKey::from(&value)))
                .filter(|key| !crate::value::is_nan_key(key))
                .collect();
            ids.retain(|&row| {
                let Some(value) = model_table.rows.get(row).and_then(|cells| padded_cell(model_table, cells, self_col)) else {
                    return false;
                };
                let key = ScalarKey::from(&value);
                key != ScalarKey::Blank && !crate::value::is_nan_key(&key) && keys.contains(&relationship_key_of(&key))
            });
        }
        visited.remove(&table);
        ids
    }

    pub(crate) fn table(&self, table: usize, filters: &FilterContext) -> TableValue {
        self.table_inner(table, filters, &mut BTreeSet::new())
    }

    fn table_inner(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> TableValue {
        let Some(model_table) = self.model.tables.get(table) else {
            return TableValue::new(Vec::new(), Vec::new());
        };
        // Row ids keep the filtered set in storage hands; rows are only materialized here because
        // this method's contract is a row slice.
        if let Some(storage) = self.substrate()
            && let Some(ids) = self.filtered_row_ids_inner(table, filters, visited)
        {
            let rows: Vec<Vec<Scalar>> = ids
                .iter()
                .map(|row| (0..model_table.columns.len()).map(|column| storage.value(table, column, *row).unwrap_or(Scalar::Blank)).collect())
                .collect();
            self.note_rows(ids.len());
            return TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), rows)
                .with_lineage(table);
        }
        // Row ids keep the scan path's padding and filtering consistent with the storage path;
        // the proof fixed point intersects with the rows retained by every enforced proof.
        let mut ids = self.scan_filtered_row_ids(table, filters, visited);
        if filters.tuple_filters.iter().any(|proof| proof.enforced) {
            let chain_filters = without_tuple_proofs(filters);
            let base_rows = |table: usize| self.scan_filtered_row_ids(table, &chain_filters, &mut BTreeSet::new());
            let read = |table: usize, column: usize, row: usize| -> Option<Scalar> {
                let model_table = self.model.tables.get(table)?;
                padded_cell(model_table, model_table.rows.get(row)?, column)
            };
            if let Some(retained) = self.proof_retained_rows(table, filters, &base_rows, &read)
                && let Some(keep) = retained.get(table)
            {
                let keep: BTreeSet<usize> = keep.iter().copied().collect();
                ids.retain(|row| keep.contains(row));
            }
        }
        let rows: Vec<Vec<Scalar>> = ids
            .iter()
            .map(|&row| {
                let cells = model_table.rows.get(row).map(Vec::as_slice).unwrap_or(&[]);
                (0..model_table.columns.len()).map(|column| padded_cell(model_table, cells, column).unwrap_or(Scalar::Blank)).collect()
            })
            .collect();
        TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), rows).with_lineage(table)
    }

    /// Whether `table`, or any table reachable from it over active relationships, has a filter.
    /// This lets filters propagate across several hops (`Sales -> Products -> Category`).
    fn table_has_filter(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> bool {
        if !visited.insert(table) {
            return false;
        }
        if filters.filters.keys().any(|(filtered, _)| *filtered == table) {
            return true;
        }
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let (Some(from), Some(to)) = (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table)) else {
                continue;
            };
            let next = if from == table {
                flow.one_to_many.then_some(to)
            } else if to == table {
                flow.many_to_one.then_some(from)
            } else {
                None
            };
            if let Some(next) = next
                && next != table
                && self.table_has_filter(next, filters, visited)
            {
                return true;
            }
        }
        false
    }

    pub(crate) fn eval_table(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<TableValue, EvalError> {
        match expr {
            BoundExpr::Table(table) => Ok(self.table(*table, &ctx.filters)),
            BoundExpr::Call { spec, args } => self.call_table(spec.name, args, ctx),
            BoundExpr::TableConstructor(items) => {
                let rows = items.iter().map(|item| Ok(vec![self.eval(item, ctx)?])).collect::<Result<Vec<_>, EvalError>>()?;
                Ok(TableValue::new(vec![TableColumn { name: "Value".into() }], rows))
            }
            BoundExpr::Tuple(_) => Err(EvalError::new("a row constructor is not a table")),
            _ => Err(EvalError::new("expected a table expression")),
        }
    }

    /// Evaluates `f` with `row` as the innermost row frame, always popping the frame even when
    /// `f` fails so an `IFERROR` alternative in the caller never reads the abandoned row.
    fn eval_in_row<T>(
        &self,
        table: &TableValue,
        row: &[Scalar],
        ctx: &mut Context,
        f: impl FnOnce(&mut Context) -> Result<T, EvalError>,
    ) -> Result<T, EvalError> {
        ctx.rows.push(frame_for(self, table, row));
        let result = f(ctx);
        ctx.rows.pop();
        result
    }

    fn eval_in(&self, left: &BoundExpr, right: &BoundExpr, ctx: &mut Context) -> Result<Scalar, EvalError> {
        let left = match left {
            BoundExpr::Tuple(items) => items.iter().map(|item| self.eval(item, ctx)).collect::<Result<Vec<_>, _>>()?,
            _ => vec![self.eval(left, ctx)?],
        };
        let table = self.eval_table(right, ctx)?;
        // `IN` is DAX equality, not representation equality: `2 IN {2.0}` and `"a" IN {"A"}` are
        // TRUE, which `strict_eq`'s variant comparison would miss. BLANK still matches only BLANK.
        let found = table.rows.iter().any(|row| row.len() == left.len() && row.iter().zip(&left).all(|(a, b)| in_equals(a, b)));
        Ok(Scalar::Boolean(found))
    }

    #[allow(clippy::cognitive_complexity)]
    // The dispatcher is a flat list of function names: each arm is one documented DAX function.
    fn call(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
        match name.to_ascii_uppercase().as_str() {
            "TRUE" => return Ok(Scalar::Boolean(true)),
            "FALSE" => return Ok(Scalar::Boolean(false)),
            "BLANK" => return Ok(Scalar::Blank),
            "IF" => {
                let condition = self.eval(args.first().ok_or_else(|| EvalError::new("IF needs a condition"))?, ctx)?;
                // Excel's DAX engine rejects a condition it cannot read as a logical value instead
                // of silently taking the false branch.
                let test =
                    condition.to_bool().ok_or_else(|| EvalError::new(format!("IF argument 1 must be Boolean, found {}", condition.type_name())))?;
                let branch = if test { args.get(1) } else { args.get(2) };
                return match branch {
                    Some(expr) => self.eval(expr, ctx),
                    None => Ok(Scalar::Blank),
                };
            }
            "IFERROR" => {
                return match self.eval(args.first().ok_or_else(|| EvalError::new("IFERROR needs a value"))?, ctx) {
                    Ok(value) => Ok(value),
                    Err(_) => self.eval(args.get(1).ok_or_else(|| EvalError::new("IFERROR needs an alternative"))?, ctx),
                };
            }
            "ISERROR" => {
                let arg = args.first().ok_or_else(|| EvalError::new("ISERROR needs an argument"))?;
                return Ok(Scalar::Boolean(self.eval(arg, ctx).is_err()));
            }
            "SWITCH" => {
                let value = self.eval(args.first().ok_or_else(|| EvalError::new("SWITCH needs an expression"))?, ctx)?;
                let mut index = 1;
                while index + 1 < args.len() {
                    let candidate = self.eval(&args[index], ctx)?;
                    if value.compare(&candidate) == Some(Ordering::Equal) {
                        return self.eval(&args[index + 1], ctx);
                    }
                    index += 2;
                }
                return if index < args.len() { self.eval(&args[index], ctx) } else { Ok(Scalar::Blank) };
            }
            "COALESCE" => {
                for arg in args {
                    let value = self.eval(arg, ctx)?;
                    if !value.is_blank() {
                        return Ok(value);
                    }
                }
                return Ok(Scalar::Blank);
            }
            "AND" => {
                let mut result = true;
                for arg in args {
                    result &= self.eval(arg, ctx)?.to_bool().unwrap_or(false);
                }
                return Ok(Scalar::Boolean(result));
            }
            "OR" => {
                let mut result = false;
                for arg in args {
                    result |= self.eval(arg, ctx)?.to_bool().unwrap_or(false);
                }
                return Ok(Scalar::Boolean(result));
            }
            "NOT" => {
                let value = self.eval(args.first().ok_or_else(|| EvalError::new("NOT needs an argument"))?, ctx)?;
                return Ok(Scalar::Boolean(!value.to_bool().unwrap_or(false)));
            }
            "CALCULATE" => {
                // Context transition comes first: an explicit `CALCULATE` inside a row context
                // reports that row, the way a measure reference does; the filter arguments then
                // override the transitioned filters, and the row frames are gone.
                let mut filters = self.transitioned_filters(ctx);
                filters.tuple_scope += 1;
                filters.sibling_columns.clear();
                // DAX applies the removal modifiers to the outer context before it intersects the
                // other filters, so the answer never depends on the order of the arguments.
                for arg in &args[1..] {
                    if is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, ctx, None)?;
                    }
                }
                // `KEEPFILTERS` keeps the context the call started from: snapshot its keys after
                // the removal modifiers narrow it, so a sibling filter argument in the same call
                // cannot hide the inherited keys.
                let pre_call = args[1..].iter().any(contains_keepfilters).then(|| filters.filters.clone());
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, ctx, pre_call.as_ref())?;
                    }
                }
                self.validate_tuple_filters(&filters)?;
                let mut inner = Context {
                    filters,
                    rows: Vec::new(),
                    vars: ctx.vars.clone(),
                    grouping_scope: ctx.grouping_scope.clone(),
                    measure_depth: ctx.measure_depth,
                };
                return self.eval(&args[0], &mut inner);
            }
            "CALCULATETABLE" => return Err(EvalError::new("CALCULATETABLE returns a table and cannot be used as a scalar")),
            "FILTER" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
                let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
                let mut rows = Vec::new();
                for row in &table.rows {
                    let keep = self.eval_in_row(&table, row, ctx, |ctx| {
                        self.eval(predicate, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("FILTER predicate is not Boolean")))
                    })?;
                    if keep {
                        rows.push(row.clone());
                    }
                }
                return Ok(Scalar::Blank); // table functions are handled by eval_table
            }
            "ALL" | "ALLEXCEPT" | "ALLNOBLANKROW" | "ALLSELECTED" | "REMOVEFILTERS" | "KEEPFILTERS" => {
                return Ok(Scalar::Blank);
            }
            "VALUES" | "DISTINCT" => {
                let _ = self.eval_table(args.first().ok_or_else(|| EvalError::new("VALUES needs a table"))?, ctx)?;
                return Ok(Scalar::Blank);
            }
            "SELECTEDVALUE" => {
                let value = self.eval(args.first().ok_or_else(|| EvalError::new("SELECTEDVALUE needs a column"))?, ctx);
                return match value {
                    Ok(value) if !value.is_blank() => Ok(value),
                    _ => match args.get(1) {
                        Some(alternative) => self.eval(alternative, ctx),
                        None => Ok(Scalar::Blank),
                    },
                };
            }
            "RELATED" => return self.related(args.first(), ctx),
            "RELATEDTABLE" => return Err(EvalError::new("RELATEDTABLE returns a table and cannot be used as a scalar")),
            "USERELATIONSHIP" | "CROSSFILTER" => {
                return Err(EvalError::new(format!("{name} is only valid as a CALCULATE modifier")));
            }
            "MAX" | "MIN" if args.len() == 2 => {
                // The catalog's two-scalar overload (`MAX ( 10000, [Sales Amount] )`): the
                // larger/smaller value, not an aggregation over a column.
                let left = self.eval(&args[0], ctx)?;
                let right = self.eval(&args[1], ctx)?;
                let Some(ordering) = left.compare(&right) else {
                    return Err(EvalError::new(format!("{name} cannot compare {} with {}", left.type_name(), right.type_name())));
                };
                let keep_left = if name.eq_ignore_ascii_case("MAX") { ordering != Ordering::Less } else { ordering != Ordering::Greater };
                return Ok(if keep_left { left } else { right });
            }
            "SUM" | "AVERAGE" | "COUNT" | "COUNTA" | "COUNTBLANK" | "MIN" | "MAX" | "PRODUCT" | "DISTINCTCOUNT" | "APPROXIMATEDISTINCTCOUNT" => {
                return self.aggregate(name, args, ctx);
            }
            "SUMX" | "AVERAGEX" | "COUNTX" | "COUNTAX" | "MINX" | "MAXX" | "PRODUCTX" => return self.aggregate_x(name, args, ctx),
            "COUNTROWS" => {
                let Some(arg) = args.first() else {
                    return Err(EvalError::new("COUNTROWS() without a home table is not supported"));
                };
                // A plain model table needs no materialized rows: the filtered row-id set already
                // has the count.
                if let BoundExpr::Table(table) = arg
                    && let Some(rows) = self.filtered_row_ids(*table, &ctx.filters)
                {
                    self.bump(|counters| &counters.count_rows);
                    self.note_rows(rows.len());
                    return Ok(if rows.is_empty() { Scalar::Blank } else { Scalar::Integer(rows.len() as i64) });
                }
                let table = self.eval_table(arg, ctx)?;
                return Ok(if table.rows.is_empty() { Scalar::Blank } else { Scalar::Integer(table.rows.len() as i64) });
            }
            _ => {}
        }

        if let Some(result) = self.call_categories(name, args, ctx) {
            return result;
        }
        let values = args.iter().map(|arg| self.eval(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
        scalar_function(name, &values)
    }

    /// Runs the family modules for functions the core switch does not handle.
    ///
    /// Each evaluator family ships in its own branch and registers itself by appending one entry
    /// to [`FAMILIES`]; the entries are asked in order and the first `Some` answer wins.
    fn call_categories(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
        for family in FAMILIES {
            if let Some(result) = (family.scalar)(self, name, args, ctx) {
                return Some(result);
            }
        }
        None
    }

    fn call_table(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        match name.to_ascii_uppercase().as_str() {
            "FILTER" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
                let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
                let mut rows = Vec::new();
                for row in &table.rows {
                    let keep = self.eval_in_row(&table, row, ctx, |ctx| {
                        self.eval(predicate, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("FILTER predicate is not Boolean")))
                    })?;
                    if keep {
                        rows.push(row.clone());
                    }
                }
                // Keep the source lineage and per-column mappings: CALCULATE table filters and
                // downstream iterators need to know which model table these rows came from.
                Ok(TableValue::new(table.columns, rows).with_lineage_if(table.lineage).with_column_lineage(table.column_lineage))
            }
            "CALCULATETABLE" => {
                let mut filters = self.transitioned_filters(ctx);
                filters.tuple_scope += 1;
                filters.sibling_columns.clear();
                // DAX applies the removal modifiers to the outer context before it intersects the
                // other filters, so the answer never depends on the order of the arguments.
                for arg in &args[1..] {
                    if is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, ctx, None)?;
                    }
                }
                // `KEEPFILTERS` keeps the context the call started from: snapshot its keys after
                // the removal modifiers narrow it, so a sibling filter argument in the same call
                // cannot hide the inherited keys.
                let pre_call = args[1..].iter().any(contains_keepfilters).then(|| filters.filters.clone());
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, ctx, pre_call.as_ref())?;
                    }
                }
                self.validate_tuple_filters(&filters)?;
                let mut inner = Context {
                    filters,
                    rows: Vec::new(),
                    vars: ctx.vars.clone(),
                    grouping_scope: ctx.grouping_scope.clone(),
                    measure_depth: ctx.measure_depth,
                };
                self.eval_table(&args[0], &mut inner)
            }
            "RELATEDTABLE" => {
                let argument = args.first().ok_or_else(|| EvalError::new("RELATEDTABLE needs a table"))?;
                let Some(frame) = ctx.rows.last() else {
                    return Err(EvalError::new("RELATEDTABLE needs a row context"));
                };
                if frame.model_columns.iter().all(|mapped| mapped.is_none()) {
                    return Err(EvalError::new("RELATEDTABLE needs a row context over a model table"));
                }
                // Every active row frame restricts the related rows, and the fallback table
                // expression must be evaluated under the same restrictions.
                let filters = self.all_row_filters(ctx);
                // A plain model table can go straight to the relationship index, which
                // materializes only the matching rows. Any other table expression must be
                // evaluated first; the index must not ignore its own filters.
                if let BoundExpr::Table(lineage) = argument {
                    let (frame_table, _relationship) = self.related_table_origin(*lineage, frame)?;
                    if let Some(rows) = self.related_table_via_index(*lineage, frame_table, frame, &filters) {
                        let columns = self
                            .model
                            .tables
                            .get(*lineage)
                            .map(|table| table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect())
                            .unwrap_or_default();
                        return Ok(TableValue::new(columns, rows).with_lineage(*lineage));
                    }
                }
                let mut inner = Context {
                    filters,
                    // Keep the enclosing row frames: a derived argument's predicate may read a
                    // computed alias such as ADDCOLUMNS' [Threshold].
                    rows: ctx.rows.clone(),
                    vars: ctx.vars.clone(),
                    grouping_scope: ctx.grouping_scope.clone(),
                    measure_depth: ctx.measure_depth,
                };
                let table = self.eval_table(argument, &mut inner)?;
                let Some(lineage) = table.lineage else {
                    return Err(EvalError::new("RELATEDTABLE needs a model table"));
                };
                let (frame_table, relationship) = self.related_table_origin(lineage, frame)?;
                let from = self.model.table_index(&relationship.from_table);
                let to = self.model.table_index(&relationship.to_table);
                let (key_column, row_column) = if from == Some(frame_table) && to == Some(lineage) {
                    (&relationship.from_column, &relationship.to_column)
                } else {
                    (&relationship.to_column, &relationship.from_column)
                };
                let key_col = self.model.column_index(frame_table, key_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let row_col = self.model.column_index(lineage, row_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let key = frame.get_column(frame_table, key_col).cloned().ok_or_else(|| EvalError::new("row is out of range"))?;
                // A single-table projection may reorder the model columns; the output slot of the
                // row key comes from the recorded lineage, not the physical model column number.
                let row_position = if table.column_lineage.len() == table.columns.len() {
                    table
                        .column_lineage
                        .iter()
                        .position(|mapped| *mapped == Some((lineage, row_col)))
                        .ok_or_else(|| EvalError::new("RELATEDTABLE needs the relationship key in its table argument"))?
                } else {
                    // No column map: resolve the key's output slot by name and refuse a table
                    // argument that does not project the relationship key at all.
                    let key_name = self
                        .model
                        .tables
                        .get(lineage)
                        .and_then(|model_table| model_table.columns.get(row_col))
                        .map(|column| column.name.clone())
                        .ok_or_else(|| EvalError::new("RELATEDTABLE needs the relationship key in its table argument"))?;
                    table
                        .columns
                        .iter()
                        .position(|column| column.name.eq_ignore_ascii_case(&key_name))
                        .ok_or_else(|| EvalError::new("RELATEDTABLE needs the relationship key in its table argument"))?
                };
                let rows = table.rows.iter().filter(|row| row.get(row_position).is_some_and(|value| value.strict_eq(&key))).cloned().collect();
                Ok(TableValue::new(table.columns, rows).with_lineage(lineage).with_column_lineage(table.column_lineage.clone()))
            }
            "ALL" | "ALLNOBLANKROW" => {
                // ALL removes the target's filters from the context it reads the table in; the
                // outer filters on other tables (and the relationships they propagate through)
                // stay, as DAX defines. ALLSELECTED is different by design: it keeps them.
                let arg = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a table or column")))?;
                let drop_blanks = name.eq_ignore_ascii_case("ALLNOBLANKROW");
                let mut filters = ctx.filters.clone();
                match arg {
                    BoundExpr::Column { table, column } => {
                        filters.filters.remove(&(*table, *column));
                        let source = self.table(*table, &filters);
                        let column_name = source.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default();
                        let rows =
                            source.column(*column).into_iter().map(|value| vec![value]).filter(|row| !drop_blanks || !row[0].is_blank()).collect();
                        Ok(TableValue::new(vec![TableColumn { name: column_name }], rows).distinct_rows().with_lineage(*table))
                    }
                    BoundExpr::Table(table) => {
                        filters.remove_table(*table);
                        // ALLNOBLANKROW drops the blank row a relationship adds; this model stores
                        // real rows only, so both return every row of the table.
                        Ok(self.table(*table, &filters))
                    }
                    _ => Err(EvalError::new(format!("{name} needs a table or column reference"))),
                }
            }
            "ALLSELECTED" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("ALLSELECTED needs a table"))?, ctx)?;
                Ok(table)
            }
            "ALLEXCEPT" => {
                // ALLEXCEPT keeps only the filters on the columns it names and drops every other
                // filter on the table, including the ones relationships propagated into it.
                let Some(BoundExpr::Table(table)) = args.first() else {
                    return Err(EvalError::new("ALLEXCEPT needs a table"));
                };
                let keep: BTreeSet<usize> = args[1..]
                    .iter()
                    .filter_map(|arg| match arg {
                        BoundExpr::Column { table: column_table, column } if column_table == table => Some(*column),
                        _ => None,
                    })
                    .collect();
                let mut filters = ctx.filters.clone();
                filters.filters.retain(|(filter_table, column), _| filter_table != table || keep.contains(column));
                Ok(self.table(*table, &filters))
            }
            "VALUES" | "DISTINCT" => {
                let arg = args.first().ok_or_else(|| EvalError::new("VALUES needs a table or column"))?;
                if let BoundExpr::Column { table, column } = arg {
                    if let Some(values) = self.storage_distinct_values(*table, *column, &ctx.filters) {
                        let name = self
                            .model
                            .tables
                            .get(*table)
                            .and_then(|table| table.columns.get(*column))
                            .map(|column| column.name.clone())
                            .unwrap_or_default();
                        let rows = values.into_iter().map(|value| vec![value]).collect::<Vec<_>>();
                        return Ok(TableValue::new(vec![TableColumn { name }], rows).with_lineage(*table));
                    }
                    let source = self.table(*table, &ctx.filters);
                    let name = source.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default();
                    let values: Vec<Scalar> = source.column(*column);
                    let rows = values.into_iter().map(|value| vec![value]).collect::<Vec<_>>();
                    let distinct = TableValue::new(vec![TableColumn { name }], rows).distinct_rows();
                    return Ok(distinct.with_lineage(*table));
                }
                let table = self.eval_table(arg, ctx)?;
                Ok(table.distinct_rows())
            }
            "ROW" => {
                let mut columns = Vec::new();
                let mut row = Vec::new();
                for pair in args.chunks(2) {
                    let name = match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
                        _ => return Err(EvalError::new("ROW needs string column names")),
                    };
                    let value = pair.get(1).ok_or_else(|| EvalError::new("ROW needs a value for each name"))?;
                    columns.push(TableColumn { name });
                    row.push(self.eval(value, ctx)?);
                }
                Ok(TableValue::new(columns, vec![row]))
            }
            "ADDCOLUMNS" | "SELECTCOLUMNS" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("table function needs a table"))?, ctx)?;
                // SELECTCOLUMNS projects: only the named expressions become columns, while
                // ADDCOLUMNS keeps the source columns and appends to them.
                let select = name.eq_ignore_ascii_case("SELECTCOLUMNS");
                let mut columns = if select { Vec::new() } else { table.columns.clone() };
                let mut expressions = Vec::new();
                for pair in args[1..].chunks(2) {
                    let name = match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
                        _ => return Err(EvalError::new("column name must be a string literal")),
                    };
                    let expr = pair.get(1).ok_or_else(|| EvalError::new("column needs an expression"))?;
                    columns.push(TableColumn { name });
                    expressions.push(expr);
                }
                let mut rows = Vec::new();
                for row in &table.rows {
                    let out = self.eval_in_row(&table, row, ctx, |ctx| {
                        let mut out = if select { Vec::new() } else { row.clone() };
                        for expr in &expressions {
                            out.push(self.eval(expr, ctx)?);
                        }
                        Ok(out)
                    })?;
                    rows.push(out);
                }
                // A projected table's columns are new names, so it loses the source lineage; the
                // added-columns form keeps it along with the per-column mappings, with `None`
                // for every added computed column.
                let column_lineage: Vec<Option<(usize, usize)>> = if select {
                    vec![None; columns.len()]
                } else {
                    let mut lineage = if table.column_lineage.len() == table.columns.len() {
                        table.column_lineage.clone()
                    } else if let Some(table_index) = table.lineage {
                        table
                            .columns
                            .iter()
                            .map(|column| self.model.column_index(table_index, &column.name).map(|index| (table_index, index)))
                            .collect()
                    } else {
                        vec![None; table.columns.len()]
                    };
                    lineage.resize(columns.len(), None);
                    lineage
                };
                Ok(TableValue::new(columns, rows).with_lineage_if(if select { None } else { table.lineage }).with_column_lineage(column_lineage))
            }
            "UNION" => {
                let tables = args.iter().map(|arg| self.eval_table(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
                let mut tables = tables.into_iter();
                let Some(first) = tables.next() else { return Ok(TableValue::new(Vec::new(), Vec::new())) };
                let mut rows = first.rows.clone();
                for table in tables {
                    rows.extend(table.rows);
                }
                Ok(TableValue::new(first.columns, rows))
            }
            "INTERSECT" | "EXCEPT" => {
                let left = self.eval_table(args.first().ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
                let right = self.eval_table(args.get(1).ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
                let right_keys: BTreeSet<Vec<ScalarKey>> = right.rows.iter().map(|row| row.iter().map(ScalarKey::from).collect()).collect();
                let keep = name.eq_ignore_ascii_case("INTERSECT");
                let rows = left
                    .rows
                    .into_iter()
                    .filter(|row| {
                        let key: Vec<ScalarKey> = row.iter().map(ScalarKey::from).collect();
                        right_keys.contains(&key) == keep
                    })
                    .collect();
                Ok(TableValue::new(left.columns, rows))
            }
            "CROSSJOIN" => {
                let left = self.eval_table(args.first().ok_or_else(|| EvalError::new("CROSSJOIN needs tables"))?, ctx)?;
                let right = self.eval_table(args.get(1).ok_or_else(|| EvalError::new("CROSSJOIN needs tables"))?, ctx)?;
                let mut columns = left.columns.clone();
                columns.extend(right.columns.clone());
                let mut rows = Vec::new();
                for l in &left.rows {
                    for r in &right.rows {
                        let mut row = l.clone();
                        row.extend(r.clone());
                        rows.push(row);
                    }
                }
                Ok(TableValue::new(columns, rows))
            }
            "TOPN" => {
                let n = self.eval(args.first().ok_or_else(|| EvalError::new("TOPN needs N"))?, ctx)?.to_number().unwrap_or(0.0).max(0.0) as usize;
                let table = self.eval_table(args.get(1).ok_or_else(|| EvalError::new("TOPN needs a table"))?, ctx)?;
                // `(expression, Order)` pairs; a missing Order word is DESC, as DAX documents.
                let mut pairs: Vec<(&BoundExpr, bool)> = Vec::new();
                let mut index = 2;
                while index < args.len() {
                    let expr = args.get(index).ok_or_else(|| EvalError::new("TOPN needs an order expression"))?;
                    let descending = match args.get(index + 1) {
                        Some(BoundExpr::Keyword(word)) if word.eq_ignore_ascii_case("ASC") => false,
                        Some(BoundExpr::Keyword(word)) if word.eq_ignore_ascii_case("DESC") => true,
                        None => true,
                        // The catalog also accepts 0/FALSE (descending) and 1/TRUE (ascending).
                        Some(expr) => match self.eval(expr, ctx)? {
                            Scalar::Boolean(flag) => !flag,
                            other => match other.to_number() {
                                Some(number) => number == 0.0,
                                None => return Err(EvalError::new("TOPN order must be ASC, DESC, 0 or 1")),
                            },
                        },
                    };
                    pairs.push((expr, descending));
                    index += 2;
                }
                if pairs.is_empty() {
                    return Err(EvalError::new("TOPN needs an order expression"));
                }
                let descending: Vec<bool> = pairs.iter().map(|(_, desc)| *desc).collect();
                let mut scored: Vec<(Vec<Scalar>, Vec<Scalar>)> = Vec::with_capacity(table.rows.len());
                for row in &table.rows {
                    let keys = self.eval_in_row(&table, row, ctx, |ctx| {
                        pairs.iter().map(|(expr, _)| self.eval(expr, ctx)).collect::<Result<Vec<_>, EvalError>>()
                    })?;
                    scored.push((keys, row.clone()));
                }
                scored.sort_by(|(left, _), (right, _)| compare_order_keys(left, right, &descending));
                // DAX keeps every row tied with the Nth row, not exactly N rows.
                let limit = n.min(scored.len());
                let mut rows = Vec::with_capacity(limit);
                for (position, (keys, row)) in scored.iter().enumerate() {
                    if position < limit || (limit > 0 && compare_order_keys(keys, &scored[limit - 1].0, &descending) == Ordering::Equal) {
                        rows.push(row.clone());
                    }
                }
                Ok(TableValue::new(table.columns, rows).with_lineage_if(table.lineage).with_column_lineage(table.column_lineage))
            }
            "DATATABLE" => self.eval_datatable(args, ctx),
            "TREATAS" => self.eval_treatas(args, ctx),
            _ => self.call_categories_table(name, args, ctx).unwrap_or_else(|| Err(EvalError::not_implemented(name))),
        }
    }

    /// As a table function, `TREATAS` returns the source rows whose values exist in the target
    /// columns, with the source columns renamed to the targets. Target positions in the same
    /// table are matched as one tuple against that table's rows; positions in different tables
    /// keep independent domains.
    fn eval_treatas(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        let source = self.eval_table(args.first().ok_or_else(|| EvalError::new("TREATAS needs a table"))?, ctx)?;
        let targets = &args[1..];
        if targets.is_empty() {
            return Err(EvalError::new("TREATAS needs at least one target column"));
        }
        if source.columns.len() != targets.len() {
            return Err(EvalError::new("TREATAS needs one target column per table column"));
        }
        let mut resolved: Vec<(usize, usize)> = Vec::with_capacity(targets.len());
        for target in targets {
            let Some(column) = self.resolve_column(target) else {
                return Err(EvalError::new("TREATAS needs column references"));
            };
            resolved.push(column);
        }
        let same_table = resolved.iter().all(|(table, _)| *table == resolved[0].0);
        let mut groups: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        for (index, &(table, column)) in resolved.iter().enumerate() {
            match groups.iter_mut().find(|(group_table, _)| *group_table == table) {
                Some((_, positions)) => positions.push((index, column)),
                None => groups.push((table, vec![(index, column)])),
            }
        }
        // A small source (such as an invariant one-row projection inside an iterator) is cheaper
        // to check against the target rows directly with an early exit than to allocate the full
        // distinct target domain on every evaluation. Larger sources build the domain once so
        // each membership test does not rescan the target rows.
        const DIRECT_SCAN_MAX_ROWS: usize = 16;
        let direct_scan = source.rows.len() <= DIRECT_SCAN_MAX_ROWS;
        let mut domains: Vec<Option<BTreeSet<Vec<ScalarKey>>>> = Vec::with_capacity(groups.len());
        for (table, positions) in &groups {
            let Some(model_table) = self.model.tables.get(*table) else {
                return Err(EvalError::new("TREATAS targets an unknown table"));
            };
            if direct_scan {
                domains.push(None);
                continue;
            }
            let domain: BTreeSet<Vec<ScalarKey>> = model_table
                .rows
                .iter()
                .map(|row| positions.iter().map(|(_, column)| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&Scalar::Blank)))).collect())
                .collect();
            domains.push(Some(domain));
        }
        let mut rows = Vec::new();
        for row in &source.rows {
            let keep = groups.iter().zip(&domains).all(|((table, positions), domain)| {
                let tuple: Vec<ScalarKey> =
                    positions.iter().map(|(index, _)| folded_key(&ScalarKey::from(row.get(*index).unwrap_or(&Scalar::Blank)))).collect();
                // A NaN key never joins, matching the relationship paths; without this guard the
                // direct scan and the domain lookup would both accept a NaN equal to itself.
                if tuple.iter().any(crate::value::is_nan_key) {
                    return false;
                }
                match domain {
                    Some(domain) => domain.contains(&tuple),
                    None => self.model.tables[*table].rows.iter().any(|target| {
                        positions
                            .iter()
                            .zip(&tuple)
                            .all(|((_, column), wanted)| folded_key(&ScalarKey::from(target.get(*column).unwrap_or(&Scalar::Blank))) == *wanted)
                    }),
                }
            });
            if keep {
                rows.push(row.clone());
            }
        }
        let columns = resolved
            .iter()
            .map(|(table, column)| {
                let name =
                    self.model.tables.get(*table).and_then(|model| model.columns.get(*column)).map(|column| column.name.clone()).unwrap_or_default();
                TableColumn { name }
            })
            .collect();
        let column_lineage: Vec<Option<(usize, usize)>> = resolved.iter().map(|&(table, column)| Some((table, column))).collect();
        let table = TableValue::new(columns, rows).with_column_lineage(column_lineage);
        if same_table {
            let (table_id, _) = resolved[0];
            Ok(table.with_lineage(table_id))
        } else {
            Ok(table)
        }
    }

    fn eval_datatable(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        // The final argument is a table constructor of rows; earlier pairs describe columns.
        let Some(last) = args.last() else { return Err(EvalError::new("DATATABLE needs rows")) };
        let BoundExpr::TableConstructor(rows) = last else {
            return Err(EvalError::new("DATATABLE rows must be a table constructor"));
        };
        let pairs = &args[..args.len() - 1];
        if !pairs.len().is_multiple_of(2) {
            return Err(EvalError::new("DATATABLE needs a name and type for every column"));
        }
        let mut columns = Vec::with_capacity(pairs.len() / 2);
        let mut types = Vec::with_capacity(pairs.len() / 2);
        for pair in pairs.chunks(2) {
            // A column name is a text literal, never a bare identifier; the type is either a
            // documented type keyword or a quoted type string.
            let BoundExpr::Literal(Literal::String(name)) = &pair[0] else {
                return Err(EvalError::new("DATATABLE column names must be text literals"));
            };
            let type_name = match &pair[1] {
                BoundExpr::Literal(Literal::String(ty)) | BoundExpr::Keyword(ty) => ty.to_ascii_uppercase(),
                _ => return Err(EvalError::new("DATATABLE column types must be type names")),
            };
            let Some(ty) = DatatableType::parse(&type_name) else {
                return Err(EvalError::new(format!("DATATABLE has an unknown column type {type_name}")));
            };
            columns.push(TableColumn { name: name.clone() });
            types.push(ty);
        }
        let mut out = Vec::new();
        for row in rows {
            // The documented brace form parses each row as a table constructor; the
            // parenthesized form is a tuple.
            let (BoundExpr::Tuple(values) | BoundExpr::TableConstructor(values)) = row else {
                return Err(EvalError::new("DATATABLE rows must be tuples or table constructors"));
            };
            if values.len() != columns.len() {
                return Err(EvalError::new("DATATABLE row has the wrong number of values"));
            }
            // DAX documents the data values as constants: they "cannot refer to columns,
            // tables, relationships, or anything else". A cell that names model data
            // would read the active row, so the result would depend on the row context,
            // and a cell that computes a value is not a data value either.
            for value in values {
                if !datatable_cell_is_constant(value) {
                    return Err(EvalError::new("DATATABLE data cells must be constants: only literal, blank and date or time values are allowed"));
                }
            }
            let mut row_values = Vec::with_capacity(values.len());
            for (value, ty) in values.iter().zip(&types) {
                let evaluated = self.eval(value, ctx)?;
                if evaluated.is_blank() {
                    row_values.push(evaluated);
                    continue;
                }
                let converted = match ty {
                    DatatableType::Integer => match &evaluated {
                        Scalar::Integer(number) => Some(Scalar::Integer(*number)),
                        // Integer text parses directly so values beyond 2^53 stay exact and
                        // out-of-range text is rejected instead of falling back to `f64`.
                        Scalar::String(text) => text.trim().parse::<i64>().ok().map(Scalar::Integer),
                        // Reject finite numbers outside the i64 range instead of saturating;
                        // the lower bound stays inclusive so `i64::MIN` remains representable.
                        _ => evaluated
                            .to_number()
                            .filter(|n| n.is_finite() && *n >= -9_223_372_036_854_775_808.0 && *n < 9_223_372_036_854_775_808.0)
                            .map(|n| Scalar::Integer(n as i64)),
                    },
                    DatatableType::Double => evaluated.to_number().map(Scalar::Decimal),
                    DatatableType::Currency => datatable_currency(&evaluated),
                    DatatableType::Boolean => evaluated.to_bool().map(Scalar::Boolean),
                    DatatableType::String => Some(Scalar::String(evaluated.to_text())),
                    DatatableType::DateTime => date_value(&evaluated).map(Scalar::DateTime),
                };
                row_values.push(converted.ok_or_else(|| EvalError::new(format!("DATATABLE cell is not a {}", ty.name())))?);
            }
            out.push(row_values);
        }
        Ok(TableValue::new(columns, out))
    }

    /// Runs the family modules for table functions the core switch does not handle.
    ///
    /// Each evaluator family ships in its own branch and registers itself by appending one entry
    /// to [`FAMILIES`]; the entries are asked in order and the first `Some` answer wins.
    fn call_categories_table(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
        for family in FAMILIES {
            if let Some(result) = (family.table)(self, name, args, ctx) {
                return Some(result);
            }
        }
        None
    }

    fn aggregate(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
        let arg = args.first().ok_or_else(|| EvalError::new("aggregation needs a column"))?;
        if let Some(column) = self.resolve_column(arg)
            && let Some(result) = self.storage_aggregate(name, column, &ctx.filters)
        {
            return result;
        }
        let values = self.column_values(arg, ctx)?;
        aggregate_values(name, &values)
    }

    fn aggregate_x(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
        if let Some(result) = self.storage_aggregate_x(name, args, &ctx.filters) {
            return result;
        }
        let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("iterator needs a table"))?, ctx)?;
        let expression = args.get(1).ok_or_else(|| EvalError::new("iterator needs an expression"))?;
        let mut values = Vec::with_capacity(table.rows.len());
        for row in &table.rows {
            values.push(self.eval_in_row(&table, row, ctx, |ctx| self.eval(expression, ctx))?);
        }
        aggregate_values(&name[..name.len() - 1], &values)
    }

    /// `*X` fast path: the iterator's table is a model table and its expression is a plain column
    /// of that table, so the aggregate runs over the column rather than evaluating a row frame per
    /// row. `None` keeps the iterator path for every other expression.
    fn storage_aggregate_x(&self, name: &str, args: &[BoundExpr], filters: &FilterContext) -> Option<Result<Scalar, EvalError>> {
        let BoundExpr::Table(table) = args.first()? else {
            return None;
        };
        let column = match args.get(1)? {
            BoundExpr::Column { table: expression_table, column } if expression_table == table => *column,
            BoundExpr::UnqualifiedColumn { name } => self.model.column_index(*table, name)?,
            _ => return None,
        };
        let aggregate = name.to_ascii_uppercase();
        let result = self.storage_aggregate(aggregate.strip_suffix('X')?, (*table, column), filters)?;
        self.bump(|counters| &counters.iterators);
        Some(result)
    }

    /// Column aggregate fast path. `None` means "use the row path", which also reproduces its
    /// errors (ambiguous references, a column that is not numeric).
    fn storage_aggregate(&self, name: &str, (table, column): (usize, usize), filters: &FilterContext) -> Option<Result<Scalar, EvalError>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        let kind = table_storage.column(column)?.kind();
        let rows = self.filtered_row_ids(table, filters)?;
        let aggregate = name.to_ascii_uppercase();
        let scalar = match aggregate.as_str() {
            "MIN" | "MAX" => {
                // The winning value keeps its own type, so a DateTime column answers a DateTime, an
                // integer column an Integer and a text column its alphabetical extremum (the same
                // rule as the row path). Logical columns keep the row path.
                if !matches!(kind, ColumnKind::Integer | ColumnKind::Currency | ColumnKind::Decimal | ColumnKind::DateTime | ColumnKind::String) {
                    return None;
                }
                if aggregate == "MIN" { table_storage.min(column, &rows).ok()? } else { table_storage.max(column, &rows).ok()? }
            }
            "SUM" | "AVERAGE" | "PRODUCT" => {
                // These read numbers only: booleans and text contribute nothing, so a logical or
                // promoted-to-text column keeps the row path where that rule lives.
                if !matches!(kind, ColumnKind::Integer | ColumnKind::Currency | ColumnKind::Decimal | ColumnKind::DateTime) {
                    return None;
                }
                let numbers = table_storage.numeric_values(column, &rows).ok()?;
                match aggregate.as_str() {
                    "SUM" if numbers.is_empty() => Scalar::Blank,
                    "SUM" => Scalar::Decimal(numbers.iter().sum()),
                    "PRODUCT" if numbers.is_empty() => Scalar::Blank,
                    "PRODUCT" => Scalar::Decimal(numbers.iter().product()),
                    _ if numbers.is_empty() => Scalar::Blank,
                    _ => Scalar::Decimal(numbers.iter().sum::<f64>() / numbers.len() as f64),
                }
            }
            "COUNT" | "COUNTA" => {
                // `COUNT` ignores booleans; a logical column keeps the row path so that rule is
                // applied in one place only.
                if aggregate == "COUNT" && kind == ColumnKind::Boolean {
                    return None;
                }
                let count = match table_storage.count(column, &rows).ok()? {
                    Scalar::Integer(count) => count,
                    _ => return None,
                };
                if count == 0 { Scalar::Blank } else { Scalar::Integer(count) }
            }
            "COUNTBLANK" => table_storage.count_blank(column, &rows).ok()?,
            "DISTINCTCOUNT" | "APPROXIMATEDISTINCTCOUNT" => {
                if rows.is_empty() {
                    Scalar::Blank
                } else {
                    let count = match table_storage.distinct_count(column, &rows).ok()? {
                        Scalar::Integer(count) => count,
                        _ => return None,
                    };
                    Scalar::Integer(count)
                }
            }
            _ => return None,
        };
        self.bump(|counters| &counters.aggregates);
        self.note_rows(rows.len());
        Some(Ok(scalar))
    }

    /// The `(table, column)` of a plain column reference, or `None` for every other expression.
    fn resolve_column(&self, expr: &BoundExpr) -> Option<(usize, usize)> {
        match expr {
            BoundExpr::Column { table, column } => Some((*table, *column)),
            BoundExpr::UnqualifiedColumn { name } => {
                let tables = self.model.tables_with_column(name);
                if tables.len() != 1 {
                    return None;
                }
                let table = tables[0];
                self.model.column_index(table, name).map(|column| (table, column))
            }
            _ => None,
        }
    }

    /// Values of one column over the filtered row set, read from storage.
    fn storage_column(&self, table: usize, column: usize, filters: &FilterContext) -> Option<Vec<Scalar>> {
        let storage = self.substrate()?;
        let rows = self.filtered_row_ids(table, filters)?;
        let values = rows.iter().map(|row| storage.value(table, column, *row)).collect::<Option<Vec<Scalar>>>()?;
        self.note_rows(rows.len());
        Some(values)
    }

    /// Distinct values of one column over the filtered row set, in first-occurrence row order.
    fn storage_distinct_values(&self, table: usize, column: usize, filters: &FilterContext) -> Option<Vec<Scalar>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        let rows = self.filtered_row_ids(table, filters)?;
        let values = table_storage.distinct_values(column, &rows).ok()?;
        self.bump(|counters| &counters.distinct_values);
        self.note_rows(rows.len());
        Some(values)
    }

    /// Finite numeric observations of a column over the filtered row set.
    ///
    /// The statistical aggregates (`STDEV`, `VAR`, `MEDIAN`, `PERCENTILE`, `GEOMEAN`) need the
    /// numbers, not a scalar list; this reads them from columns. `None` keeps those functions on
    /// their column path, which also reports its errors.
    #[allow(dead_code)] // the statistical family reads columns through this
    pub(crate) fn storage_numeric_values(&self, expr: &BoundExpr, ctx: &Context) -> Option<Vec<f64>> {
        let (table, column) = self.resolve_column(expr)?;
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        let rows = self.filtered_row_ids(table, &ctx.filters)?;
        let numbers: Vec<f64> = table_storage.numeric_values(column, &rows).ok()?.into_iter().filter(|number| number.is_finite()).collect();
        self.bump(|counters| &counters.aggregates);
        self.note_rows(rows.len());
        Some(numbers)
    }

    fn column_values(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<Vec<Scalar>, EvalError> {
        match expr {
            BoundExpr::Column { table, column } => {
                if let Some(values) = self.storage_column(*table, *column, &ctx.filters) {
                    return Ok(values);
                }
                let table = self.table(*table, &ctx.filters);
                Ok(table.column(*column))
            }
            BoundExpr::UnqualifiedColumn { name } => {
                let tables = self.model.tables_with_column(name);
                if tables.len() != 1 {
                    return Err(EvalError::new(format!("column `[{name}]` is ambiguous")));
                }
                let table = tables[0];
                let column = self.model.column_index(table, name).ok_or_else(|| EvalError::new("missing column"))?;
                if let Some(values) = self.storage_column(table, column, &ctx.filters) {
                    return Ok(values);
                }
                Ok(self.table(table, &ctx.filters).column(column))
            }
            _ => Err(EvalError::new("aggregation needs a column reference")),
        }
    }

    /// Records a same-table tuple constraint; per-column key sets cannot express it exactly,
    /// so it is validated against the final context after every filter argument is applied.
    fn record_tuple_filter(&self, targets: &[(usize, usize, usize)], rows: &[Vec<Scalar>], filters: &mut FilterContext) {
        if rows.len() <= 1 {
            return;
        }
        if targets.len() <= 1 {
            return;
        }
        // A Cartesian-complete projection is represented exactly by per-column sets; a proof
        // would only add a redundant constraint.
        fn cartesian_complete(tuples: &BTreeSet<Vec<ScalarKey>>, width: usize) -> bool {
            let mut sets: Vec<BTreeSet<ScalarKey>> = vec![BTreeSet::new(); width];
            for tuple in tuples {
                for (slot, key) in tuple.iter().enumerate() {
                    sets[slot].insert(key.clone());
                }
            }
            let product: usize = sets.iter().map(BTreeSet::len).fold(1usize, |acc, len| acc.saturating_mul(len));
            tuples.len() >= product
        }
        let project = |positions: &[&(usize, usize, usize)]| -> BTreeSet<Vec<ScalarKey>> {
            rows.iter()
                .map(|row| {
                    positions.iter().map(|(position, _, _)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect()
                })
                .collect()
        };
        // Per-table projections: a multi-column group on one table stays a single-table proof
        // that final validation checks against that table's rows, so a widening on that table is
        // still rejected when the other tables of a mixed projection are not reachable from it.
        let mut grouped: BTreeMap<usize, Vec<&(usize, usize, usize)>> = BTreeMap::new();
        for target in targets {
            grouped.entry(target.1).or_default().push(target);
        }
        let mixed = grouped.len() > 1;
        for (table, columns) in &grouped {
            if columns.len() <= 1 {
                continue;
            }
            let tuples = project(columns);
            if !cartesian_complete(&tuples, columns.len()) {
                filters.tuple_filters.push(TupleFilter {
                    targets: columns.iter().map(|(_, table, column)| (*table, *column)).collect(),
                    table: *table,
                    owner_tables: [*table].into_iter().collect(),
                    tuples,
                    scope: filters.tuple_scope,
                    // Inside a filter that spans several tables the per-table projection is
                    // enforced while filtering rows; the complete cross-table filter is the
                    // authority, so the projection must not reject a selection on its own.
                    enforced: mixed,
                });
            }
        }
        // A mixed-table `TREATAS` keeps its selected tuples together instead of letting the
        // per-column sets apply their Cartesian product.
        if grouped.len() > 1 {
            let columns: Vec<&(usize, usize, usize)> = targets.iter().collect();
            let tuples = project(&columns);
            if !cartesian_complete(&tuples, columns.len()) {
                filters.tuple_filters.push(TupleFilter {
                    targets: targets.iter().map(|(_, table, column)| (*table, *column)).collect(),
                    table: targets[0].1,
                    owner_tables: targets.iter().map(|(_, table, _)| *table).collect(),
                    tuples,
                    scope: filters.tuple_scope,
                    enforced: true,
                });
            }
        }
    }

    /// Checks every recorded tuple constraint against the final filter context. A row admitted
    /// by the per-column sets but absent from the projection means the filter widened.
    fn validate_tuple_filters(&self, filters: &FilterContext) -> Result<(), EvalError> {
        for tuple_filter in &filters.tuple_filters {
            // A cross-table proof and a per-table projection are enforced while filtering rows
            // (they have no single table whose rows could be checked here).
            if tuple_filter.enforced {
                // Resolve the row-enforced proof for every table now: a target reached over
                // several equally short relationship chains is rejected here, before any row
                // filter could pick one by declaration order.
                for table in 0..self.model.tables.len() {
                    self.cross_tuple_sources(tuple_filter, table, filters)?;
                }
                continue;
            }
            let Some(table) = tuple_filter.single_table() else { continue };
            let allowed: BTreeSet<Vec<ScalarKey>> = tuple_filter.tuples.iter().map(|tuple| tuple.iter().map(folded_key).collect()).collect();
            // Prefer the filtered row-id set: it applies relationship propagation without
            // materializing full rows. Fall back to the filtered table when storage declines.
            let materialized;
            let rows: Vec<&Vec<Scalar>> = match self.filtered_row_ids(table, filters) {
                Some(ids) => {
                    let Some(model_table) = self.model.tables.get(table) else { continue };
                    ids.iter().filter_map(|id| model_table.rows.get(*id)).collect()
                }
                None => {
                    materialized = self.table(table, filters);
                    materialized.rows.iter().collect()
                }
            };
            for row in rows {
                let tuple: Vec<ScalarKey> =
                    tuple_filter.targets.iter().map(|(_, column)| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&Scalar::Blank)))).collect();
                if !allowed.contains(&tuple) {
                    return Err(EvalError::new(
                        "CALCULATE table filter over multiple columns of one table needs tuple membership and is not supported",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether a model column is the date-dimension key a time-intelligence filter overrides:
    /// a typed date column, the key of a relationship, or a column holding date serials.
    fn is_date_dimension_column(&self, target_table: usize, target_column: usize) -> bool {
        let column_type = self
            .model
            .tables
            .get(target_table)
            .and_then(|model_table| model_table.columns.get(target_column))
            .and_then(|column| column.data_type.as_deref());
        let typed_date = column_type.is_some_and(|ty| ty.eq_ignore_ascii_case("date") || ty.eq_ignore_ascii_case("datetime"));
        let untyped_relationship_key = column_type.is_none()
            && self.model.relationships.iter().any(|relationship| {
                self.model.table_index(&relationship.to_table) == Some(target_table)
                    && self.model.column_index(target_table, &relationship.to_column) == Some(target_column)
            });
        let untyped_date_values = column_type.is_none()
            && self
                .model
                .tables
                .get(target_table)
                .and_then(|model_table| model_table.rows.iter().filter_map(|row| row.get(target_column)).find(|value| !value.is_blank()))
                .is_some_and(|value| {
                    matches!(value, Scalar::DateTime(_))
                        || value.to_number().is_some_and(|number| number.is_finite() && (0.0..=2_958_465.0).contains(&number))
                });
        typed_date || untyped_relationship_key || untyped_date_values
    }

    /// Whether a `CALCULATE` argument is a removal modifier (`ALL`, `REMOVEFILTERS`, `ALLEXCEPT`):
    /// those narrow the outer context first, whatever their position in the call.
    fn apply_filter(
        &self,
        expr: &BoundExpr,
        filters: &mut FilterContext,
        ctx: &mut Context,
        pre_call: Option<&ColumnKeyMap>,
    ) -> Result<(), EvalError> {
        self.apply_filter_with(expr, filters, ctx, false, pre_call)
    }

    /// `intersection` is set by `KEEPFILTERS`: a disjoint replacement may leave an empty
    /// intersection, which is a valid result rather than an unsupported tuple filter.
    /// `pre_call` is the per-column key map the CALCULATE call started from; only a
    /// `KEEPFILTERS` argument intersects with it, an ordinary argument replaces its column.
    fn apply_filter_with(
        &self,
        expr: &BoundExpr,
        filters: &mut FilterContext,
        ctx: &mut Context,
        intersection: bool,
        pre_call: Option<&ColumnKeyMap>,
    ) -> Result<(), EvalError> {
        // Only a `KEEPFILTERS` argument intersects with the pre-call context; an ordinary filter
        // argument replaces the column filter it names.
        let inherited = if intersection { pre_call } else { None };
        match expr {
            BoundExpr::Binary { op, left, right }
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge) =>
            {
                // DAX boolean filters accept every comparison operator, not just equality. The
                // column may be on either side; reverse the operator when it is on the right.
                let (table, column, value_expr, comparison) = match (&**left, &**right) {
                    (BoundExpr::Column { table, column }, value) => (*table, *column, value, *op),
                    (value, BoundExpr::Column { table, column }) => (*table, *column, value, reverse_comparison(*op)),
                    _ => return Err(EvalError::new("CALCULATE filter must compare a column")),
                };
                let value = self.eval(value_expr, ctx)?;
                // Build candidates without the target column's current filter: a CALCULATE filter
                // replaces that column's filter, so the outer `Region = "West"` must not hide the
                // rows that `Region = "East"` is meant to select.
                // Every filter argument is independent of the others: the candidates come from
                // the column's whole domain, never from the filters another argument set.
                let keys: BTreeSet<ScalarKey> = self
                    .table(table, &FilterContext::default())
                    .column(column)
                    .into_iter()
                    .filter(|candidate| {
                        binary(comparison, candidate.clone(), value.clone()).ok().and_then(|result| result.to_bool()).unwrap_or(false)
                    })
                    .map(|candidate| ScalarKey::from(&candidate))
                    .collect();
                let keys = argument_keys(filters, inherited, table, column, keys);
                filters.sibling_columns.insert((table, column));
                filters.set(table, column, keys.clone());
                filters.restrict_tuple_proofs(table, column, &keys, intersection, false)?;
                Ok(())
            }
            BoundExpr::Binary { op: BinaryOp::In, left, right } => {
                // `CALCULATE ( expr, Table[Column] IN { ... } )`: the list (or table expression)
                // is the membership set, and the filter keeps the rows whose column value is a
                // member — the same per-row truth `IN` and the other comparison operators apply,
                // so a number matches across variants and text ignores case.
                let BoundExpr::Column { table, column } = &**left else {
                    return Err(EvalError::new("CALCULATE filter must compare a column"));
                };
                let members = self.eval_table(right, ctx)?;
                if members.columns.len() != 1 {
                    return Err(EvalError::new("CALCULATE filter IN needs a single-column table"));
                }
                let keys: BTreeSet<ScalarKey> = self
                    .table(*table, &FilterContext::default())
                    .column(*column)
                    .into_iter()
                    .filter(|candidate| members.rows.iter().any(|row| row.first().is_some_and(|member| in_equals(member, candidate))))
                    .map(|candidate| ScalarKey::from(&candidate))
                    .collect();
                let keys = argument_keys(filters, inherited, *table, *column, keys);
                filters.sibling_columns.insert((*table, *column));
                filters.set(*table, *column, keys.clone());
                filters.restrict_tuple_proofs(*table, *column, &keys, intersection, false)?;
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "USERELATIONSHIP" || spec.name == "CROSSFILTER" => {
                self.apply_relationship_modifier(spec.name, args, filters)?;
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "TREATAS" => {
                // TREATAS maps its source columns onto the target columns it names; the filter
                // must land on the target, not on the table the values came from.
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("TREATAS needs a table"))?, ctx)?;
                let targets = &args[1..];
                if targets.is_empty() {
                    return Err(EvalError::new("TREATAS needs at least one target column"));
                }
                if table.columns.len() != targets.len() {
                    return Err(EvalError::new("TREATAS needs one target column per table column"));
                }
                let resolved: Vec<(usize, usize)> = targets
                    .iter()
                    .map(|column_expr| self.resolve_column(column_expr).ok_or_else(|| EvalError::new("TREATAS needs column references")))
                    .collect::<Result<_, _>>()?;
                // Plain TREATAS replaces its target columns; inherited proofs that touch them no
                // longer describe the selection. KEEPFILTERS re-adds the outer proofs on merge.
                for (target_table, target_column) in &resolved {
                    filters.remove_inherited_tuple_column(*target_table, *target_column);
                }
                // Discard source rows whose values are absent from a target, matching the
                // table-returning TREATAS path; discarded rows must not supply keys or proofs.
                let mut groups: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
                for (position, (target_table, target_column)) in resolved.iter().enumerate() {
                    match groups.iter_mut().find(|(table, _)| table == target_table) {
                        Some((_, columns)) => columns.push((position, *target_column)),
                        None => groups.push((*target_table, vec![(position, *target_column)])),
                    }
                }
                let direct_scan = table.rows.len() <= 16;
                let domains: Vec<Option<BTreeSet<Vec<ScalarKey>>>> = groups
                    .iter()
                    .map(|(target_table, columns)| {
                        if direct_scan {
                            return None;
                        }
                        self.model.tables.get(*target_table).map(|model_table| {
                            model_table
                                .rows
                                .iter()
                                .map(|target| {
                                    columns
                                        .iter()
                                        .map(|(_, column)| folded_key(&ScalarKey::from(target.get(*column).unwrap_or(&Scalar::Blank))))
                                        .collect()
                                })
                                .collect()
                        })
                    })
                    .collect();
                let kept: Vec<Vec<Scalar>> = table
                    .rows
                    .iter()
                    .filter(|row| {
                        groups.iter().zip(&domains).all(|((target_table, columns), domain)| {
                            let tuple: Vec<ScalarKey> = columns
                                .iter()
                                .map(|(position, _)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank))))
                                .collect();
                            if tuple.iter().any(crate::value::is_nan_key) {
                                return false;
                            }
                            match domain {
                                Some(domain) => domain.contains(&tuple),
                                None => {
                                    let Some(model_table) = self.model.tables.get(*target_table) else { return false };
                                    model_table.rows.iter().any(|target| {
                                        columns.iter().zip(&tuple).all(|((_, column), wanted)| {
                                            folded_key(&ScalarKey::from(target.get(*column).unwrap_or(&Scalar::Blank))) == *wanted
                                        })
                                    })
                                }
                            }
                        })
                    })
                    .cloned()
                    .collect();
                let positioned: Vec<(usize, usize, usize)> =
                    resolved.iter().enumerate().map(|(position, (table, column))| (position, *table, *column)).collect();
                self.record_tuple_filter(&positioned, &kept, filters);
                for (index, column_expr) in targets.iter().enumerate() {
                    let Some((target_table, target_column)) = self.resolve_column(column_expr) else {
                        return Err(EvalError::new("TREATAS needs column references"));
                    };
                    let position = index;
                    let keys: BTreeSet<ScalarKey> = kept.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
                    let keys = argument_keys(filters, inherited, target_table, target_column, keys);
                    filters.set(target_table, target_column, keys);
                    filters.sibling_columns.insert((target_table, target_column));
                }
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "ALL" || spec.name == "REMOVEFILTERS" => {
                if args.first().is_some_and(|arg| matches!(arg, BoundExpr::Column { .. })) {
                    // ALL(column)/REMOVEFILTERS(column) clears only the named columns' filters.
                    for arg in args {
                        if let BoundExpr::Column { table, column } = arg {
                            filters.filters.remove(&(*table, *column));
                            filters.remove_tuple_column(*table, *column);
                        }
                    }
                } else if let Some(BoundExpr::Table(table)) = args.first() {
                    filters.remove_table(*table);
                }
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "ALLEXCEPT" => {
                // ALLEXCEPT(T, T[Keep]) removes every filter on T except the ones on the columns it
                // names, which is what CALCULATE's filter argument has to do.
                let Some(BoundExpr::Table(table)) = args.first() else {
                    return Err(EvalError::new("ALLEXCEPT needs a table"));
                };
                let keep: BTreeSet<usize> = args[1..]
                    .iter()
                    .filter_map(|arg| match arg {
                        BoundExpr::Column { table: column_table, column } if column_table == table => Some(*column),
                        _ => None,
                    })
                    .collect();
                filters.filters.retain(|(filter_table, column), _| filter_table != table || keep.contains(column));
                // Project away the columns the modifier removes, keeping surviving correlations.
                let dropped: Vec<usize> = filters
                    .tuple_filters
                    .iter()
                    .filter(|tuple| tuple.touches_table(*table))
                    .flat_map(|tuple| tuple.targets.iter().filter(|(target_table, _)| target_table == table).map(|(_, column)| *column))
                    .filter(|column| !keep.contains(column))
                    .collect();
                for column in dropped {
                    filters.remove_tuple_column(*table, column);
                }
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "KEEPFILTERS" => {
                // KEEPFILTERS intersects its filter with the filters already in context instead of
                // replacing them; dropping the argument silently would ignore the filter.
                let Some(inner) = args.first() else {
                    return Err(EvalError::new("KEEPFILTERS needs a filter"));
                };
                let mut narrowed = filters.clone();
                self.apply_filter_with(inner, &mut narrowed, ctx, true, pre_call)?;
                for (key, keys) in narrowed.filters {
                    let merged = match filters.filters.get(&key) {
                        Some(existing) => fold_intersect(existing, &keys),
                        None => keys,
                    };
                    filters.set(key.0, key.1, merged);
                }
                for (key, state) in narrowed.relationships {
                    filters.relationships.insert(key, state);
                }
                filters.sibling_columns.extend(narrowed.sibling_columns);
                for tuple in narrowed.tuple_filters {
                    if !filters.tuple_filters.contains(&tuple) {
                        filters.tuple_filters.push(tuple);
                    }
                }
                Ok(())
            }
            _ => {
                // A table expression filter replaces the existing filters on its table (that is
                // what makes `CALCULATE(expr, PREVIOUSMONTH(Date[Date]))` override a Month
                // slicer); filters on other tables keep applying.
                let table = self.eval_table(expr, ctx)?;
                // A table expression may expose a subset/reordering of the model columns
                // (VALUES(Sales[Amount]), DATESMTD(...)), so map by name, not by position.
                // When an explicit mapping is present it is authoritative: a computed
                // ADDCOLUMNS column has no model column and must not become a filter just
                // because its name happens to match one.
                let mapped = table.column_lineage.len() == table.columns.len();
                if !mapped && table.lineage.is_none() {
                    return Err(EvalError::new("CALCULATE table filter has no source table"));
                }
                // Resolve every output column to its model column so the tuple guard also covers
                // unmapped projections. A mixed-table projection maps each column to its own
                // table, so the filter is applied per mapped table rather than to one lineage.
                let projected: Vec<Option<(usize, usize)>> = table
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(position, column)| {
                        if mapped {
                            table.column_lineage[position]
                        } else {
                            table.lineage.and_then(|table_index| self.model.column_index(table_index, &column.name).map(|index| (table_index, index)))
                        }
                    })
                    .collect();
                let positioned_targets: Vec<(usize, usize, usize)> =
                    projected.iter().enumerate().filter_map(|(position, mapped)| mapped.map(|(table, column)| (position, table, column))).collect();
                let mut grouped: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
                for (_, target_table, target_column) in &positioned_targets {
                    grouped.entry(*target_table).or_default().insert(*target_column);
                }
                // A time-intelligence filter emits the date-dimension key but must override every
                // filter on the date table (a Month slicer); other table filters replace only the
                // model columns they actually emit, keeping sibling restrictions.
                let time_intelligence = contains_time_intelligence(expr);
                // Keys a sibling predicate set on an emitted column: the table expression
                // replaces that filter, but the sibling must still narrow the replacement.
                let mut sibling_restrictions: ColumnKeyMap = BTreeMap::new();
                for (table_index, emitted) in &grouped {
                    let dimension_key = time_intelligence && emitted.iter().any(|column| self.is_date_dimension_column(*table_index, *column));
                    if dimension_key {
                        // A time-intelligence filter overrides the date table's inherited filters
                        // (a Month slicer), but a filter installed by a sibling argument of this
                        // call is not inherited: keep its keys so the emitted window still
                        // intersects it, whatever the argument order.
                        let siblings: ColumnKeyMap = filters
                            .filters
                            .iter()
                            .filter(|(key, _)| key.0 == *table_index && filters.sibling_columns.contains(key))
                            .map(|(key, keys)| (*key, keys.clone()))
                            .collect();
                        // A same-call proof is not inherited either: keep it so the emitted
                        // window still validates the selection its keys describe.
                        let scope = filters.tuple_scope;
                        let proofs: Vec<TupleFilter> =
                            filters.tuple_filters.iter().filter(|proof| proof.touches_table(*table_index) && proof.scope == scope).cloned().collect();
                        filters.remove_table(*table_index);
                        for (key, keys) in siblings {
                            filters.set(key.0, key.1, keys);
                        }
                        filters.tuple_filters.extend(proofs);
                        continue;
                    }
                    for column in emitted {
                        let key = (*table_index, *column);
                        if let Some(keys) = filters.filters.get(&key).filter(|_| filters.sibling_columns.contains(&key)) {
                            sibling_restrictions.insert(key, keys.clone());
                        }
                    }
                    filters.filters.retain(|(filter_table, column), _| *filter_table != *table_index || !emitted.contains(column));
                    for column in emitted {
                        filters.remove_inherited_tuple_column(*table_index, *column);
                    }
                }
                self.record_tuple_filter(&positioned_targets, &table.rows, filters);
                for (position, target_table, model_column) in &positioned_targets {
                    let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(*position)).map(ScalarKey::from).collect();
                    let keys = match sibling_restrictions.get(&(*target_table, *model_column)) {
                        Some(restriction) => fold_intersect(restriction, &keys),
                        None => keys,
                    };
                    let keys = argument_keys(filters, inherited, *target_table, *model_column, keys);
                    filters.sibling_columns.insert((*target_table, *model_column));
                    filters.set(*target_table, *model_column, keys);
                }
                Ok(())
            }
        }
    }

    /// `USERELATIONSHIP` and `CROSSFILTER` change how a relationship filters for the duration
    /// of the surrounding CALCULATE.
    fn apply_relationship_modifier(&self, name: &str, args: &[BoundExpr], filters: &mut FilterContext) -> Result<(), EvalError> {
        let column = |expr: Option<&BoundExpr>| match expr {
            Some(BoundExpr::Column { table, column }) => Ok((*table, *column)),
            _ => Err(EvalError::new(format!("{name} needs two column references"))),
        };
        let (table_a, column_a) = column(args.first())?;
        let (table_b, column_b) = column(args.get(1))?;
        if table_a == table_b {
            return Err(EvalError::new(format!("{name} needs columns from two different tables")));
        }
        let table_name = |table: usize| self.model.tables.get(table).map(|table| table.name.clone());
        let column_name =
            |table: usize, column: usize| self.model.tables.get(table).and_then(|table| table.columns.get(column)).map(|column| column.name.clone());
        let (Some(name_a), Some(name_b)) = (column_name(table_a, column_a), column_name(table_b, column_b)) else {
            return Err(EvalError::new(format!("{name} needs two column references")));
        };
        let (Some(table_a_name), Some(table_b_name)) = (table_name(table_a), table_name(table_b)) else {
            return Err(EvalError::new(format!("{name} needs two column references")));
        };
        let same = |left: &str, right: &str| left.eq_ignore_ascii_case(right);
        let found = self.model.relationships.iter().enumerate().find(|(_, candidate)| {
            let direct = same(&candidate.from_table, &table_a_name)
                && same(&candidate.from_column, &name_a)
                && same(&candidate.to_table, &table_b_name)
                && same(&candidate.to_column, &name_b);
            let reverse = same(&candidate.from_table, &table_b_name)
                && same(&candidate.from_column, &name_b)
                && same(&candidate.to_table, &table_a_name)
                && same(&candidate.to_column, &name_a);
            direct || reverse
        });
        let (index, relationship) = found.ok_or_else(|| EvalError::new(format!("{name} needs an existing relationship")))?;
        if name.eq_ignore_ascii_case("USERELATIONSHIP") {
            // Excel allows only one active relationship between two tables: activating this one
            // deactivates the others between the same pair.
            for (other_index, other) in self.model.relationships.iter().enumerate() {
                let same_pair = (same(&other.from_table, &relationship.from_table) && same(&other.to_table, &relationship.to_table))
                    || (same(&other.from_table, &relationship.to_table) && same(&other.to_table, &relationship.from_table));
                if same_pair {
                    // Activating this one enables it whatever the model marked it as; the other
                    // links between the same pair stop filtering.
                    let flow = if other_index == index { RelationshipFlow::from_flags(false, other.bidirectional) } else { RelationshipFlow::NONE };
                    filters.relationships.insert(other_index, flow);
                }
            }
            return Ok(());
        }
        let direction = match args.get(2) {
            Some(BoundExpr::Keyword(word)) | Some(BoundExpr::Literal(Literal::String(word))) => word.to_ascii_uppercase(),
            _ => return Err(EvalError::new("CROSSFILTER needs ONE, BOTH or NONE")),
        };
        let flow = match direction.as_str() {
            "ONE" | "ONEWAY" => RelationshipFlow::ONE_TO_MANY,
            "BOTH" | "TWOWAY" => RelationshipFlow::BOTH,
            "NONE" => RelationshipFlow::NONE,
            "ONEWAY_LEFTFILTERSRIGHT" | "ONEWAY_RIGHTFILTERSLEFT" => {
                // LEFT and RIGHT name the first and second column argument, so which way this is
                // depends on whether the first argument named the many or the one side.
                let first_is_one_side = same(&relationship.to_table, &table_a_name) && same(&relationship.to_column, &name_a);
                let left_filters_right = direction == "ONEWAY_LEFTFILTERSRIGHT";
                if left_filters_right == first_is_one_side { RelationshipFlow::ONE_TO_MANY } else { RelationshipFlow::MANY_TO_ONE }
            }
            _ => {
                return Err(EvalError::new(
                    "CROSSFILTER direction must be NONE, ONEWAY, BOTH, TWOWAY, ONEWAY_LEFTFILTERSRIGHT or ONEWAY_RIGHTFILTERSLEFT",
                ));
            }
        };
        if relationship.inactive && flow != RelationshipFlow::NONE {
            // `CROSSFILTER` only redirects filtering between tables that already filter; turning an
            // inactive relationship on is `USERELATIONSHIP`'s job.
            return Err(EvalError::new(format!("{name} needs an active relationship; use USERELATIONSHIP to activate it")));
        }
        filters.relationships.insert(index, flow);
        Ok(())
    }

    fn related(&self, arg: Option<&BoundExpr>, ctx: &mut Context) -> Result<Scalar, EvalError> {
        let Some(BoundExpr::Column { table, column }) = arg else {
            return Err(EvalError::new("RELATED needs a column"));
        };
        let Some(frame) = ctx.rows.last() else {
            return Err(EvalError::new("RELATED needs a row context"));
        };
        if frame.model_columns.iter().all(|mapped| mapped.is_none()) {
            return Err(EvalError::new("RELATED needs a row context over a model table"));
        }
        // A mixed-table projection has no single lineage, but each mapped column names the table
        // it came from. Exactly one origin may supply a relationship key to the requested table;
        // choosing between two would silently return one origin's value for the other's row.
        let mut candidates: Vec<(usize, &crate::model::Relationship, usize, usize)> = Vec::new();
        for frame_table in frame.mapped_tables() {
            for relationship in &self.model.relationships {
                if relationship.inactive {
                    continue;
                }
                let from = self.model.table_index(&relationship.from_table);
                let to = self.model.table_index(&relationship.to_table);
                if from != Some(frame_table) || to != Some(*table) {
                    continue;
                }
                let Some(from_col) = self.model.column_index(frame_table, &relationship.from_column) else {
                    return Err(EvalError::new("bad relationship"));
                };
                let Some(to_col) = self.model.column_index(*table, &relationship.to_column) else {
                    return Err(EvalError::new("bad relationship"));
                };
                if frame.get_column(frame_table, from_col).is_some() {
                    candidates.push((frame_table, relationship, from_col, to_col));
                    break;
                }
            }
        }
        if candidates.len() > 1 {
            return Err(EvalError::new("RELATED is ambiguous: the row context maps relationship keys from more than one table"));
        }
        let Some(&(frame_table, _relationship, from_col, to_col)) = candidates.first() else {
            return Err(EvalError::new("no active relationship for RELATED"));
        };
        if let Some(result) = self.related_via_index(*table, *column, frame_table, frame) {
            return result;
        }
        // `RELATED` is a row lookup: filters on the lookup table must not hide the related row.
        let key = frame.get_column(frame_table, from_col).cloned().ok_or_else(|| EvalError::new("row is out of range"))?;
        let Some(related) = self.model.tables.get(*table) else {
            return Err(EvalError::new("RELATED needs a model table"));
        };
        for row in &related.rows {
            if row.get(to_col).is_some_and(|value| value.strict_eq(&key)) {
                // A caller-built row may be shorter than the model table's column list; a
                // missing result cell reads as BLANK, as the materialized table path does.
                return Ok(row.get(*column).cloned().unwrap_or(Scalar::Blank));
            }
        }
        Err(EvalError::new("no active relationship for RELATED"))
    }

    /// `RELATED` through the relationship index: the frame's key selects the related row, so the
    /// related key column is never scanned. `RELATED` is a row lookup, so filters on the lookup
    /// table are not applied here. `None` keeps the row path, which also reproduces its errors
    /// (no row context, no active relationship, a key with no match).
    fn related_via_index(&self, table: usize, column: usize, frame_table: usize, frame: &RowFrame) -> Option<Result<Scalar, EvalError>> {
        let storage = self.substrate()?;
        for relationship in storage.relationships() {
            if relationship.inactive || relationship.from_table != frame_table || relationship.to_table != table {
                continue;
            }
            let key = frame.get_column(frame_table, relationship.from_column)?;
            // ScalarKey folds NaN keys together while `strict_eq` does not; keep the row path for
            // that edge so the match rule stays strict.
            if is_nan_key(key) {
                return None;
            }
            let key = ScalarKey::from(key);
            self.bump(|counters| &counters.relationship_lookups);
            for matched in relationship.rows_to(&key).iter().copied() {
                if let Some(value) = storage.value(table, column, matched) {
                    self.bump(|counters| &counters.related);
                    self.note_rows(1);
                    return Some(Ok(value));
                }
            }
        }
        None
    }

    /// The single mapped origin that supplies a relationship key to `lineage` for
    /// `RELATEDTABLE`. More than one eligible origin is ambiguous and rejected.
    fn related_table_origin(&self, lineage: usize, frame: &RowFrame) -> Result<(usize, &crate::model::Relationship), EvalError> {
        let mut candidates: Vec<(usize, &crate::model::Relationship)> = Vec::new();
        for frame_table in frame.mapped_tables() {
            for relationship in &self.model.relationships {
                if relationship.inactive {
                    continue;
                }
                let from = self.model.table_index(&relationship.from_table);
                let to = self.model.table_index(&relationship.to_table);
                // Many-to-one (`Sales` row -> `Products`) and one-to-many (`Products` row ->
                // `Sales`) both use RELATEDTABLE, so either end can be the current frame.
                let key_column = if from == Some(frame_table) && to == Some(lineage) {
                    &relationship.from_column
                } else if to == Some(frame_table) && from == Some(lineage) {
                    &relationship.to_column
                } else {
                    continue;
                };
                let Some(key_col) = self.model.column_index(frame_table, key_column) else {
                    return Err(EvalError::new("bad relationship"));
                };
                if frame.get_column(frame_table, key_col).is_some() {
                    candidates.push((frame_table, relationship));
                    break;
                }
            }
        }
        if candidates.len() > 1 {
            return Err(EvalError::new("RELATEDTABLE is ambiguous: the row context maps relationship keys from more than one table"));
        }
        let Some(&(frame_table, relationship)) = candidates.first() else {
            return Err(EvalError::new("no active relationship for RELATEDTABLE"));
        };
        Ok((frame_table, relationship))
    }

    /// `RELATEDTABLE` through the relationship index: the frame's key selects row ids in the
    /// related table, which are then intersected with its filtered rows. `None` keeps the row
    /// path, which also reproduces its errors.
    fn related_table_via_index(&self, lineage: usize, frame_table: usize, frame: &RowFrame, filters: &FilterContext) -> Option<Vec<Vec<Scalar>>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(lineage)?;
        for relationship in storage.relationships() {
            if relationship.inactive {
                continue;
            }
            // `RELATEDTABLE` reads both directions: a many-side row lists its one-side rows and a
            // one-side row lists its many-side rows.
            let forward = relationship.from_table == frame_table && relationship.to_table == lineage;
            let reverse = relationship.to_table == frame_table && relationship.from_table == lineage;
            if !forward && !reverse {
                continue;
            }
            let key_column = if forward { relationship.from_column } else { relationship.to_column };
            let key = frame.get_column(frame_table, key_column)?;
            if is_nan_key(key) {
                return None;
            }
            let key = ScalarKey::from(key);
            self.bump(|counters| &counters.relationship_lookups);
            let candidates = if forward { relationship.rows_to(&key) } else { relationship.rows_from(&key) };
            let rows = self.filtered_row_ids(lineage, filters)?;
            let columns = table_storage.columns().len();
            let matched: Vec<Vec<Scalar>> = candidates
                .iter()
                .filter(|row| rows.binary_search(row).is_ok())
                .map(|row| (0..columns).map(|column| storage.value(lineage, column, *row).unwrap_or(Scalar::Blank)).collect())
                .collect();
            self.bump(|counters| &counters.related_table);
            self.note_rows(matched.len());
            return Some(matched);
        }
        None
    }

    #[allow(dead_code)] // table families use this as they land
    fn table_index_for(&self, table: &TableValue) -> Option<usize> {
        if let Some(lineage) = table.lineage {
            return Some(lineage);
        }
        self.model.tables.iter().position(|model_table| {
            model_table.rows.len() == table.rows.len()
                && model_table.columns.len() == table.columns.len()
                && model_table.columns.iter().zip(&table.columns).all(|(a, b)| a.name.eq_ignore_ascii_case(&b.name))
        })
    }
}

pub(crate) struct Context {
    pub(crate) filters: FilterContext,
    pub(crate) rows: Vec<RowFrame>,
    pub(crate) vars: Vec<Scalar>,
    /// The `(table, column)` pairs of the group-by columns still active in this row, or `None`
    /// outside any grouping: `SUMMARIZE`/`SUMMARIZECOLUMNS` set it per group, context transition
    /// and measure calls carry it along, and a fresh entry point starts with `None`. `ISINSCOPE`
    /// and the time-intelligence totals read it.
    pub(crate) grouping_scope: Option<Vec<(usize, usize)>>,
    /// Measure-reference nesting for this evaluation, so independent evaluations do not share a
    /// depth allowance.
    pub(crate) measure_depth: usize,
}

fn literal_value(literal: &Literal) -> Scalar {
    match literal {
        Literal::Integer(value) => Scalar::Integer(*value),
        Literal::Decimal(value) => Scalar::Decimal(*value),
        Literal::DateTime(value) => Scalar::DateTime(date_serial(
            value.year as i64,
            value.month as i64,
            value.day as i64,
            value.hour as i64,
            value.minute as i64,
            value.second as i64,
        )),
        Literal::String(value) => Scalar::String(value.clone()),
        Literal::Boolean(value) => Scalar::Boolean(*value),
    }
}

/// The rows of `rows` that also appear in `keep`. Both are ascending row-id lists.
fn intersect_rows(rows: Vec<usize>, keep: &[usize]) -> Vec<usize> {
    rows.into_iter().filter(|row| keep.binary_search(row).is_ok()).collect()
}

/// Orders two `TOPN` key lists: the first differing key decides, in the direction its pair names.
fn compare_order_keys(left: &[Scalar], right: &[Scalar], descending: &[bool]) -> Ordering {
    for ((a, b), desc) in left.iter().zip(right).zip(descending) {
        // A total order: `Scalar::compare` is partial (mixed text and numbers, NaN), and mapping
        // its `None` to `Equal` would leave `sort_by` with an intransitive comparator.
        let ordering = support::total_order(a, b);
        let ordering = if *desc { ordering.reverse() } else { ordering };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// Whether a `CALCULATE`/`CALCULATETABLE` argument is a removal modifier.
fn is_removal_modifier(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, .. }
        if spec.name.eq_ignore_ascii_case("ALL")
            || spec.name.eq_ignore_ascii_case("REMOVEFILTERS")
            || spec.name.eq_ignore_ascii_case("ALLEXCEPT"))
}

/// The documented `DATATABLE` column types and their aliases.
#[derive(Clone, Copy)]
enum DatatableType {
    Boolean,
    Currency,
    DateTime,
    Double,
    Integer,
    String,
}

impl DatatableType {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "BOOLEAN" | "LOGICAL" => Some(Self::Boolean),
            "CURRENCY" | "DECIMAL" | "FIXEDDECIMAL" => Some(Self::Currency),
            "DATETIME" => Some(Self::DateTime),
            "DOUBLE" => Some(Self::Double),
            "INTEGER" | "INT64" => Some(Self::Integer),
            "STRING" | "TEXT" => Some(Self::String),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Boolean => "BOOLEAN",
            Self::Currency => "CURRENCY",
            Self::DateTime => "DATETIME",
            Self::Double => "DOUBLE",
            Self::Integer => "INTEGER",
            Self::String => "STRING",
        }
    }
}

/// Converts a nonblank cell to the fixed-point `CURRENCY` representation (scaled by 10,000),
/// keeping an exact integer input exact and rejecting values outside the `i64` range.
fn datatable_currency(value: &Scalar) -> Option<Scalar> {
    match value {
        Scalar::Integer(number) => number.checked_mul(10_000).map(Scalar::Currency),
        Scalar::Currency(scaled) => Some(Scalar::Currency(*scaled)),
        // Text converts directly into the scaled integer: routing it through `f64` would round
        // values beyond 2^53 (for example "900719925474099.0001").
        Scalar::String(text) => currency_from_text(text),
        _ => {
            let number = value.to_number()?;
            let scaled = (number * 10_000.0).round();
            if !scaled.is_finite() || scaled.abs() >= 9_223_372_036_854_775_808.0 {
                return None;
            }
            Some(Scalar::Currency(scaled as i64))
        }
    }
}

/// Parses decimal text into the four-decimal scaled integer the numeric path produces, rounding
/// halves away from zero at the fourth decimal place without an `f64` intermediate.
fn currency_from_text(text: &str) -> Option<Scalar> {
    let trimmed = text.trim();
    let (negative, magnitude_text) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let (mantissa, exponent) = match magnitude_text.find(['e', 'E']) {
        Some(position) => (magnitude_text.split_at(position).0, magnitude_text[position + 1..].parse::<i64>().ok()?),
        None => (magnitude_text, 0),
    };
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }
    if !integer.bytes().all(|byte| byte.is_ascii_digit()) || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Redundant zeros do not change the value: leading integer zeros and trailing fractional
    // zeros are dropped before the digits are read, so text like "1.000…0" stays in range.
    let integer = integer.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    // The significand is the integer digits followed by the fraction digits; its leading zeros
    // are not significant either, and dropping them keeps the digit count tied to the value.
    let significand = format!("{integer}{fraction}");
    let digits = significand.trim_start_matches('0');
    if digits.is_empty() {
        return Some(Scalar::Currency(0));
    }
    // `value * 10_000` shifts the decimal point right by four places; the exponent and the
    // fraction length move it back. The shift stays in `i128` so an extreme exponent cannot wrap.
    let shift = i128::from(exponent) + 4 - i128::try_from(fraction.len()).ok()?;
    let count = i128::try_from(digits.len()).ok()?;
    // The value is `digits * 10^shift`: `quotient_digits` is how many digits the scaled integer
    // has, and an `i64` holds at most 19.
    let quotient_digits = count + shift;
    if quotient_digits > 19 {
        return None;
    }
    let scaled: i128 = if shift >= 0 {
        let mut value: i128 = 0;
        for byte in digits.bytes() {
            value = value * 10 + i128::from(byte - b'0');
        }
        value * 10i128.pow(u32::try_from(shift).ok()?)
    } else if quotient_digits <= 0 {
        // Below one scaled unit: the first dropped digit rounds half away from zero.
        if quotient_digits == 0 && digits.as_bytes().first().is_some_and(|digit| *digit >= b'5') { 1 } else { 0 }
    } else {
        let keep = usize::try_from(quotient_digits).ok()?;
        let bytes = digits.as_bytes();
        let mut value: i128 = 0;
        for byte in &bytes[..keep] {
            value = value * 10 + i128::from(byte - b'0');
        }
        if bytes.get(keep).is_some_and(|digit| *digit >= b'5') {
            value += 1;
        }
        value
    };
    i64::try_from(if negative { -scaled } else { scaled }).ok().map(Scalar::Currency)
}

/// Whether a `DATATABLE` data cell is one of the constant forms the function accepts.
///
/// DAX documents the data values as constants: they "cannot refer to columns, tables,
/// relationships, or anything else". A cell naming model data reads the model or the row
/// context, so the table would depend on where it is evaluated. The accepted forms are a
/// literal, a blank, a date or a time built from constant arguments, a signed numeric literal,
/// or the documented `DATE(...) + TIME(...)` combination of two such date/time constants.
fn datatable_cell_is_constant(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Literal(_) => true,
        // `TRUE`, `FALSE` and a model name that shadows a keyword bind as a keyword.
        BoundExpr::Keyword(_) => true,
        BoundExpr::Call { spec, args } => {
            matches!(spec.name, "BLANK" | "DATE" | "TIME" | "DATEVALUE" | "TIMEVALUE") && args.iter().all(datatable_cell_is_constant)
        }
        // Microsoft documents `DATE(...) + TIME(...)` as a DATATABLE data value. Each operand
        // must be the documented function for its side: a date call on the left and a time call
        // on the right, with constant arguments. Ordinary arithmetic and other combinations
        // (`DATE + DATE`, `TIME + TIME`, `1 + 1`) stay computed cells.
        BoundExpr::Binary { op: BinaryOp::Add, left, right } => datatable_date_constant(left) && datatable_time_constant(right),
        // A sign on a numeric literal is still a literal, not a computed expression.
        BoundExpr::Unary { op: UnaryOp::Plus | UnaryOp::Neg, expr } => {
            matches!(expr.as_ref(), BoundExpr::Literal(Literal::Integer(_) | Literal::Decimal(_)))
        }
        BoundExpr::Unary { .. } | BoundExpr::Binary { .. } => false,
        BoundExpr::Column { .. }
        | BoundExpr::UnqualifiedColumn { .. }
        | BoundExpr::Table(_)
        | BoundExpr::Measure(_)
        | BoundExpr::Variable { .. }
        | BoundExpr::VarReturn { .. }
        | BoundExpr::TableConstructor(_)
        | BoundExpr::Tuple(_) => false,
    }
}

fn datatable_date_constant(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, args } if matches!(spec.name, "DATE" | "DATEVALUE") && args.iter().all(datatable_cell_is_constant))
}

fn datatable_time_constant(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, args } if matches!(spec.name, "TIME" | "TIMEVALUE") && args.iter().all(datatable_cell_is_constant))
}

/// Whether an expression contains a time-intelligence call, directly or through a wrapper such
/// as `FILTER(PREVIOUSMONTH(...), TRUE())`.
fn contains_time_intelligence(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Call { spec, args } => {
            let name = spec.name.to_ascii_uppercase();
            let date_window =
                ["DATES", "PREVIOUS", "NEXT", "STARTOF", "ENDOF", "SAMEPERIODLASTYEAR", "PARALLELPERIOD", "DATEADD", "FIRSTDATE", "LASTDATE"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
            // Only the table-producing position of wrappers counts (for example
            // `FILTER(PREVIOUSMONTH(Date[Date]), TRUE())`): a date call inside a FILTER predicate
            // is a scalar expression and must not turn the whole table filter into a date
            // override that drops inherited filters on other columns. `TOPN` takes its source
            // table as the second argument (after the row count).
            let table_argument = if name == "TOPN" { args.get(1) } else { args.first() };
            (spec.category == crate::functions::FunctionCategory::TimeIntelligence && date_window)
                || table_argument.is_some_and(contains_time_intelligence)
        }
        BoundExpr::VarReturn { body, .. } => contains_time_intelligence(body),
        _ => false,
    }
}

/// Whether a scalar is a NaN number. [`ScalarKey`] folds NaNs into one key while `strict_eq`
/// never matches them, so relationship lookups fall back for this value.
fn is_nan_key(value: &Scalar) -> bool {
    match value {
        Scalar::Decimal(number) | Scalar::DateTime(number) => number.is_nan(),
        _ => false,
    }
}

/// Intersects a filter's keys with an earlier sibling filter on the same column.
fn sibling_keys(filters: &FilterContext, table: usize, column: usize, keys: BTreeSet<ScalarKey>) -> BTreeSet<ScalarKey> {
    if !filters.sibling_columns.contains(&(table, column)) {
        return keys;
    }
    match filters.filters.get(&(table, column)) {
        Some(existing) => fold_intersect(existing, &keys),
        None => keys,
    }
}

/// Narrows a filter argument's keys with the sibling filter on the same column and, for a
/// `KEEPFILTERS` argument, with the keys the column held before the CALCULATE call
/// (`pre_call`): a sibling replacement made earlier in the same call must not hide those.
fn argument_keys(
    filters: &FilterContext,
    pre_call: Option<&ColumnKeyMap>,
    table: usize,
    column: usize,
    keys: BTreeSet<ScalarKey>,
) -> BTreeSet<ScalarKey> {
    let keys = sibling_keys(filters, table, column, keys);
    match pre_call.and_then(|pre_call| pre_call.get(&(table, column))) {
        Some(inherited) => fold_intersect(inherited, &keys),
        None => keys,
    }
}

/// Whether an expression contains a `KEEPFILTERS` call, directly or through a wrapper.
fn contains_keepfilters(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Call { spec, args } => spec.name == "KEEPFILTERS" || args.iter().any(contains_keepfilters),
        BoundExpr::Unary { expr, .. } => contains_keepfilters(expr),
        BoundExpr::Binary { left, right, .. } => contains_keepfilters(left) || contains_keepfilters(right),
        BoundExpr::TableConstructor(items) | BoundExpr::Tuple(items) => items.iter().any(contains_keepfilters),
        BoundExpr::VarReturn { vars, body } => vars.iter().any(|var| contains_keepfilters(&var.expr)) || contains_keepfilters(body),
        _ => false,
    }
}

fn reverse_comparison(op: BinaryOp) -> BinaryOp {
    match op {
        BinaryOp::Lt => BinaryOp::Gt,
        BinaryOp::Gt => BinaryOp::Lt,
        BinaryOp::Le => BinaryOp::Ge,
        BinaryOp::Ge => BinaryOp::Le,
        other => other,
    }
}

fn unary(op: UnaryOp, value: Scalar) -> Result<Scalar, EvalError> {
    match op {
        UnaryOp::Not => Ok(Scalar::Boolean(!value.to_bool().unwrap_or(false))),
        UnaryOp::Plus => Ok(value),
        UnaryOp::Neg => match value {
            Scalar::Blank => Ok(Scalar::Blank),
            Scalar::Integer(value) => Ok(Scalar::Integer(-value)),
            Scalar::Currency(value) => Ok(Scalar::Currency(-value)),
            other => other.to_number().map(|value| Scalar::Decimal(-value)).ok_or_else(|| EvalError::new("unary minus needs a number")),
        },
    }
}

/// Equality for `IN`: BLANK equals only BLANK, and every other pair follows [`Scalar::compare`],
/// so numbers compare by value across variants and text ignores case.
fn in_equals(left: &Scalar, right: &Scalar) -> bool {
    match (left.is_blank(), right.is_blank()) {
        (true, true) => true,
        (true, false) | (false, true) => false,
        (false, false) => left.compare(right) == Some(Ordering::Equal),
    }
}

fn binary(op: BinaryOp, left: Scalar, right: Scalar) -> Result<Scalar, EvalError> {
    match op {
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Pow => {
            // BLANK propagates: BLANK * x is BLANK, and so is BLANK + BLANK / BLANK - BLANK /
            // BLANK / BLANK. A single BLANK still coerces to 0 in the other operands.
            if op == BinaryOp::Mul && (left.is_blank() || right.is_blank()) {
                return Ok(Scalar::Blank);
            }
            if matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Div) && left.is_blank() && right.is_blank() {
                return Ok(Scalar::Blank);
            }
            let a = left.to_number().ok_or_else(|| EvalError::new("arithmetic needs numbers"))?;
            let b = right.to_number().ok_or_else(|| EvalError::new("arithmetic needs numbers"))?;
            if op == BinaryOp::Div && b == 0.0 {
                // DAX (the model engine, unlike the worksheet) yields BLANK for 0/0 and ±Infinity
                // for x/0 — including x/BLANK, which coerces to 0 — instead of an error.
                if a == 0.0 {
                    return Ok(Scalar::Blank);
                }
                return Ok(Scalar::Decimal(if a.is_sign_negative() { f64::NEG_INFINITY } else { f64::INFINITY }));
            }
            let value = match op {
                BinaryOp::Add => a + b,
                BinaryOp::Sub => a - b,
                BinaryOp::Mul => a * b,
                BinaryOp::Div => a / b,
                BinaryOp::Pow => a.powf(b),
                _ => return Err(EvalError::new("unsupported arithmetic operator")),
            };
            if value.is_nan() {
                return Ok(Scalar::Blank);
            }
            if matches!(left, Scalar::Integer(_)) && matches!(right, Scalar::Integer(_)) && !matches!(op, BinaryOp::Div | BinaryOp::Pow) {
                return Ok(Scalar::Integer(value as i64));
            }
            Ok(Scalar::Decimal(value))
        }
        BinaryOp::Concat => Ok(Scalar::String(format!("{}{}", left.to_dax_text(), right.to_dax_text()))),
        BinaryOp::Eq | BinaryOp::StrictEq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge => {
            let ordering = if op == BinaryOp::StrictEq {
                // `==` is strict about BLANK only: BLANK equals BLANK and nothing else. Every
                // other pair follows DAX comparison (numbers compare by value, text ignores case).
                match (&left, &right) {
                    (Scalar::Blank, Scalar::Blank) => Some(Ordering::Equal),
                    (Scalar::Blank, _) | (_, Scalar::Blank) => None,
                    _ => left.compare(&right),
                }
            } else {
                left.compare(&right)
            };
            let Some(ordering) = ordering else {
                // An incomparable pair (`"3"` against `3`) is not equal, so `<>` answers TRUE
                // while `=`, `==` and the ordering operators answer FALSE. Reporting FALSE for
                // both would make two contradictory comparisons agree.
                return Ok(Scalar::Boolean(op == BinaryOp::Ne));
            };
            let result = match op {
                BinaryOp::Eq | BinaryOp::StrictEq => ordering == Ordering::Equal,
                BinaryOp::Ne => ordering != Ordering::Equal,
                BinaryOp::Lt => ordering == Ordering::Less,
                BinaryOp::Gt => ordering == Ordering::Greater,
                BinaryOp::Le => ordering != Ordering::Greater,
                BinaryOp::Ge => ordering != Ordering::Less,
                _ => return Err(EvalError::new("unsupported comparison operator")),
            };
            Ok(Scalar::Boolean(result))
        }
        BinaryOp::And => Ok(Scalar::Boolean(left.to_bool().unwrap_or(false) && right.to_bool().unwrap_or(false))),
        BinaryOp::Or => Ok(Scalar::Boolean(left.to_bool().unwrap_or(false) || right.to_bool().unwrap_or(false))),
        BinaryOp::In => Err(EvalError::new("IN needs a table operand")),
    }
}

/// Locates `needle` in `haystack` from character position `start` (0-based), returning a 0-based
/// character index.
///
/// DAX positions count characters, not bytes, so a byte offset would be wrong for any non-ASCII
/// text. `SEARCH` ignores case; folding can expand one character into several (`İ`), so the match
/// maps back to the index of the character it started in.
fn find_text(haystack: &str, needle: &str, start: usize, insensitive: bool) -> Option<usize> {
    let chars: Vec<char> = haystack.chars().collect();
    if start > chars.len() {
        return None;
    }
    if !insensitive {
        let needle: Vec<char> = needle.chars().collect();
        if needle.is_empty() {
            return Some(start);
        }
        return chars[start..].windows(needle.len()).position(|window| window == needle.as_slice()).map(|position| position + start);
    }
    let folded: Vec<(usize, char)> = chars.iter().enumerate().flat_map(|(index, c)| c.to_lowercase().map(move |lower| (index, lower))).collect();
    let target: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if target.is_empty() {
        return Some(start);
    }
    let span = target.len();
    if span > folded.len() {
        return None;
    }
    (0..=folded.len() - span)
        .find(|&position| folded[position].0 >= start && folded[position..position + span].iter().map(|(_, lower)| *lower).eq(target.iter().copied()))
        .map(|position| folded[position].0)
}

/// `CEILING`/`ISO.CEILING`: the closest multiple of `significance` at or above `value`.
///
/// `ISO.CEILING` takes the magnitude of the significance and always rounds up; plain `CEILING`
/// rejects a positive value with a negative significance and rounds a negative value with a
/// negative significance away from zero (`CEILING ( -2.5, -2 )` is -4).
fn ceiling_multiple(value: f64, significance: f64, iso: bool) -> Result<Scalar, EvalError> {
    if value == 0.0 || significance == 0.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    if iso {
        let step = significance.abs();
        return Ok(Scalar::Decimal(round_to((value / step).ceil() * step, 10)));
    }
    if value > 0.0 && significance < 0.0 {
        return Err(EvalError::new("CEILING significance must have the same sign as the number"));
    }
    Ok(Scalar::Decimal(round_to((value / significance).ceil() * significance, 10)))
}

/// `FLOOR`: the closest multiple of `significance` at or below `value`, toward zero, so both
/// arguments must share a sign (`FLOOR ( 27, 5 )` is 25 and `FLOOR ( -2.7, -1 )` is -2).
fn floor_multiple(value: f64, significance: f64) -> Result<Scalar, EvalError> {
    if significance == 0.0 {
        return Err(EvalError::new("FLOOR significance must not be zero"));
    }
    if value == 0.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    if (value > 0.0) != (significance > 0.0) {
        return Err(EvalError::new("FLOOR number and significance must have the same sign"));
    }
    Ok(Scalar::Decimal(round_to((value / significance).floor() * significance, 10)))
}

fn scalar_function(name: &str, args: &[Scalar]) -> Result<Scalar, EvalError> {
    let arg = |index: usize| args.get(index).ok_or_else(|| EvalError::new(format!("{name} is missing argument {}", index + 1)));
    let number = |index: usize| arg(index)?.to_number().ok_or_else(|| EvalError::new(format!("{name} argument {} must be numeric", index + 1)));
    let text = |index: usize| Ok::<String, EvalError>(arg(index)?.to_text());
    match name.to_ascii_uppercase().as_str() {
        "ABS" => Ok(Scalar::Decimal(number(0)?.abs())),
        "ROUND" => Ok(Scalar::Decimal(round_to(number(0)?, number(1)? as i32))),
        "ROUNDUP" => Ok(Scalar::Decimal(round_direction(number(0)?, number(1)? as i32, true))),
        "INT" => Ok(Scalar::Integer(number(0)?.floor() as i64)),
        "TRUNC" => {
            let digits = if args.len() > 1 { number(1)? as i32 } else { 0 };
            Ok(Scalar::Decimal(round_direction(number(0)?, digits, false)))
        }
        "POWER" => Ok(Scalar::Decimal(number(0)?.powf(number(1)?))),
        "SQRT" => Ok(Scalar::Decimal(number(0)?.sqrt())),
        "EXP" => Ok(Scalar::Decimal(number(0)?.exp())),
        "LN" => Ok(Scalar::Decimal(number(0)?.ln())),
        "LOG10" => Ok(Scalar::Decimal(number(0)?.log10())),
        "LOG" => Ok(Scalar::Decimal(if args.len() > 1 { number(0)?.log(number(1)?) } else { number(0)?.log10() })),
        "SIGN" => Ok(Scalar::Integer(number(0)?.signum() as i64)),
        "CEILING" | "ISO.CEILING" => {
            let value = number(0)?;
            let significance = if args.len() > 1 { number(1)? } else { 1.0 };
            ceiling_multiple(value, significance, name.eq_ignore_ascii_case("ISO.CEILING"))
        }
        "FLOOR" => {
            let value = number(0)?;
            let significance = if args.len() > 1 { number(1)? } else { 1.0 };
            floor_multiple(value, significance)
        }
        "DIVIDE" => {
            let (a, b) = (number(0)?, number(1)?);
            if b == 0.0 { Ok(args.get(2).cloned().unwrap_or(Scalar::Blank)) } else { Ok(Scalar::Decimal(a / b)) }
        }
        "FIND" | "SEARCH" => {
            let needle = text(0)?;
            let haystack = text(1)?;
            let start = if args.len() > 2 { number(2)?.max(1.0) as usize - 1 } else { 0 };
            let insensitive = name.eq_ignore_ascii_case("SEARCH");
            match find_text(&haystack, &needle, start, insensitive) {
                Some(index) => Ok(Scalar::Integer((index + 1) as i64)),
                // DAX raises an error for absent text unless a `NotFoundValue` was supplied.
                None => match args.get(3) {
                    Some(not_found) => Ok(not_found.clone()),
                    None => Err(EvalError::new(format!("{name} did not find the text"))),
                },
            }
        }
        "UNICHAR" => Ok(char::from_u32(number(0)?.max(0.0) as u32).map(|c| Scalar::String(c.to_string())).unwrap_or(Scalar::Blank)),
        "GCD" => {
            let value = gcd(number(0)? as i64, number(1)? as i64);
            // Excel answers `#NUM!` when the divisor does not fit the integer type.
            let value = i64::try_from(value).map_err(|_| EvalError::new("GCD result is out of range"))?;
            Ok(Scalar::Integer(value))
        }
        "LCM" => lcm(number(0)? as i64, number(1)? as i64).map(Scalar::Integer).ok_or_else(|| EvalError::new("LCM result is out of range")),
        "PI" => Ok(Scalar::Decimal(std::f64::consts::PI)),
        "DEGREES" => Ok(Scalar::Decimal(number(0)?.to_degrees())),
        "RADIANS" => Ok(Scalar::Decimal(number(0)?.to_radians())),
        "SIN" => Ok(Scalar::Decimal(number(0)?.sin())),
        "COS" => Ok(Scalar::Decimal(number(0)?.cos())),
        "TAN" => Ok(Scalar::Decimal(number(0)?.tan())),
        "FACT" => {
            let n = number(0)?;
            if !(0.0..=170.0).contains(&n) {
                return Err(EvalError::new("FACT argument is out of range"));
            }
            Ok(Scalar::Decimal((1..=n as u64).fold(1.0, |a, b| a * b as f64)))
        }
        "LEN" => Ok(Scalar::Integer(text(0)?.chars().count() as i64)),
        "UPPER" => Ok(Scalar::String(text(0)?.to_uppercase())),
        "LOWER" => Ok(Scalar::String(text(0)?.to_lowercase())),
        "LEFT" => Ok(Scalar::String(text(0)?.chars().take(number(1)? as usize).collect())),
        "RIGHT" => {
            let value = text(0)?;
            let n = number(1)? as usize;
            Ok(Scalar::String(value.chars().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect()))
        }
        "MID" => {
            let value = text(0)?;
            let start = number(1)?.max(1.0) as usize - 1;
            let count = number(2)?.max(0.0) as usize;
            Ok(Scalar::String(value.chars().skip(start).take(count).collect()))
        }
        "CONCATENATE" => Ok(Scalar::String(format!("{}{}", text(0)?, text(1)?))),
        "EXACT" => Ok(Scalar::Boolean(text(0)? == text(1)?)),
        "REPT" => {
            let value = text(0)?;
            let count = number(1)?.max(0.0) as usize;
            if value.len().checked_mul(count).is_none_or(|len| len > 32_767) {
                return Err(EvalError::new("REPT result is too long"));
            }
            Ok(Scalar::String(value.repeat(count)))
        }
        "SUBSTITUTE" => {
            let value = text(0)?;
            let old = text(1)?;
            let new = text(2)?;
            if old.is_empty() { Ok(Scalar::String(value)) } else { Ok(Scalar::String(value.replace(&old, &new))) }
        }
        "VALUE" => Ok(Scalar::Decimal(number(0)?)),
        "ISBLANK" => Ok(Scalar::Boolean(arg(0)?.is_blank())),
        "ISNUMBER" => Ok(Scalar::Boolean(matches!(arg(0)?, Scalar::Integer(_) | Scalar::Decimal(_) | Scalar::Currency(_)))),
        "ISTEXT" => Ok(Scalar::Boolean(matches!(arg(0)?, Scalar::String(_)))),
        "ISNONTEXT" => Ok(Scalar::Boolean(!matches!(arg(0)?, Scalar::String(_)))),
        "ISLOGICAL" => Ok(Scalar::Boolean(matches!(arg(0)?, Scalar::Boolean(_)))),
        "ISERROR" => Ok(Scalar::Boolean(false)),
        "ISEVEN" => Ok(Scalar::Boolean(number(0)? as i64 % 2 == 0)),
        "ISODD" => Ok(Scalar::Boolean(number(0)? as i64 % 2 != 0)),
        "ISINTEGER" => Ok(Scalar::Boolean(matches!(arg(0)?, Scalar::Integer(_)))),
        "ISCURRENCY" => Ok(Scalar::Boolean(matches!(arg(0)?, Scalar::Currency(_)))),
        "DATE" => Ok(Scalar::DateTime(date_serial(number(0)? as i64, number(1)? as i64, number(2)? as i64, 0, 0, 0))),
        "TIME" => {
            const MAX_TIME_PART: f64 = 32_767.0;
            let (h, m, sec) = (number(0)?, number(1)?, number(2)?);
            for value in [h, m, sec] {
                if !value.is_finite() || !(0.0..=MAX_TIME_PART).contains(&value) {
                    return Err(EvalError::new("TIME argument must be between 0 and 32767"));
                }
            }
            let seconds = (h * 3600.0 + m * 60.0 + sec).rem_euclid(86_400.0);
            Ok(Scalar::DateTime(seconds / 86_400.0))
        }
        "YEAR" => Ok(Scalar::Integer(date_parts(number(0)?).0)),
        "MONTH" => Ok(Scalar::Integer(date_parts(number(0)?).1)),
        "DAY" => Ok(Scalar::Integer(date_parts(number(0)?).2)),
        "HOUR" => Ok(Scalar::Integer((number(0)?.fract() * 24.0).floor() as i64)),
        "MINUTE" => Ok(Scalar::Integer(((number(0)?.fract() * 24.0).fract() * 60.0).floor() as i64)),
        "SECOND" => Ok(Scalar::Integer((((number(0)?.fract() * 24.0).fract() * 60.0).fract() * 60.0).round() as i64)),
        "EOMONTH" => Ok(Scalar::DateTime(eomonth(number(0)?, number(1)? as i64))),
        "EDATE" => Ok(Scalar::DateTime(edate(number(0)?, number(1)? as i64))),
        "PATHLENGTH" => Ok(Scalar::Integer(text(0)?.split('|').count() as i64)),
        "PATHCONTAINS" => {
            let path = text(0)?;
            let needle = text(1)?;
            Ok(Scalar::Boolean(path.split('|').any(|part| part == needle)))
        }
        "PATHITEM" => {
            let path = text(0)?;
            let parts: Vec<&str> = path.split('|').collect();
            let index = number(1)?.max(1.0) as usize - 1;
            Ok(parts.get(index).map(|value| Scalar::String((*value).to_string())).unwrap_or(Scalar::Blank))
        }
        "BLANK" => Ok(Scalar::Blank),
        "ERROR" => Err(EvalError::new(arg(0)?.to_text())),
        _ => Err(EvalError::not_implemented(name)),
    }
}
