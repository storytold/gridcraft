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
mod filter;
// financial
mod information;
mod logical;
mod math_trig;
mod model_info;
mod other;
mod parent_child;
mod statistical;
mod table_manipulation;
// text
mod time_intelligence;
mod visual;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::ast::{BinaryOp, Literal, UnaryOp};
use crate::binder::{BindError, Binder, BoundExpr};
use crate::model::DataModel;
use crate::storage::{ColumnKind, ModelStorage, NumericObservation, StorageError, TableStorage};
use crate::value::{EvalError, Scalar, ScalarKey, TableColumn, TableValue, distinct_key, fold_intersect, folded_key, relationship_key};

use support::*;

/// Maximum fresh-scratch retries a pivot render spends when a shared PATH budget refusal masks
/// or fails a cell; bounds rebuild work across all cells of one render.
pub(crate) const MAX_RENDER_SCRATCH_RETRIES: usize = 4;
/// Memo tag for the per-measure intrinsic PATH scratch states reused across render cells.
const RENDER_INTRINSIC_SCRATCH_TAG: &str = "render_intrinsic_scratch";
/// Aggregate ID budget for saved per-measure intrinsic scratch states. A single oversized first
/// map may occupy it alone, matching the scratch/retained-cache exception.
const MAX_PARKED_SCRATCH_ENTRIES: usize = 2_000_000;
#[derive(Clone)]
struct ParkedScratchState {
    state: parent_child::ParentScratchState,
    touches: Vec<parent_child::ParentKey>,
}
type IntrinsicScratchStates = Arc<std::sync::Mutex<BTreeMap<String, ParkedScratchState>>>;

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
    Family { name: "filter", scalar: filter::call, table: filter::call_table },
    // financial
    Family { name: "information", scalar: information::call, table: information::call_table },
    Family { name: "logical", scalar: logical::call, table: logical::call_table },
    Family { name: "math_trig", scalar: math_trig::call, table: math_trig::call_table },
    Family { name: "model_info", scalar: model_info::call, table: model_info::call_table },
    Family { name: "other", scalar: other::call, table: other::call_table },
    Family { name: "parent_child", scalar: parent_child::call, table: parent_child::call_table },
    Family { name: "statistical", scalar: statistical::call, table: statistical::call_table },
    Family { name: "table_manipulation", scalar: table_manipulation::call, table: table_manipulation::call_table },
    // text
    Family { name: "time_intelligence", scalar: time_intelligence::call, table: time_intelligence::call_table },
    Family { name: "visual", scalar: visual::call, table: visual::call_table },
];

/// Whether the core evaluator answers `name` itself, whatever family the catalog groups it in.
/// A family that is not linked yet cannot answer for those functions, so the coverage gate keeps
/// checking them: removing the core's own arm would otherwise go unnoticed.
pub fn core_dispatches(name: &str) -> bool {
    match scalar_function(name, &[]) {
        // A name the core does not know reports itself as not implemented; every other answer
        // (a value or a specific error) comes from the core's own dispatch.
        Err(error) => !error.message.contains("not implemented"),
        Ok(_) => true,
    }
}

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
    pub(crate) fn from_flags(inactive: bool, bidirectional: bool) -> Self {
        if inactive {
            Self::NONE
        } else if bidirectional {
            Self::BOTH
        } else {
            Self::ONE_TO_MANY
        }
    }
}

/// A set of column-value filters on one table, kept as whole rows: each entry lists the model
/// columns and the values a row must have on them.
pub type RowTuples = BTreeSet<Vec<ScalarKey>>;

/// The ceiling on the memory a `CROSSJOIN` fold step may materialize: the copied cells plus the
/// row headers, checked before the step's rows are allocated. It is the only limit on a product,
/// so a wide product of small tables still works (a million-row product of integers is far below
/// it) while a few large cells repeated across many rows cannot clone tens of gigabytes.
const MAX_CROSSJOIN_BYTES: usize = 256 * 1024 * 1024;

/// Memory of the vector that holds one product row, counted per row in the byte budget so that
/// rows with no cells cannot slip past it.
const CROSSJOIN_ROW_OVERHEAD: usize = std::mem::size_of::<Vec<Scalar>>();

/// Approximate memory footprint of one scalar copied into a product row.
pub(crate) fn scalar_bytes(value: &Scalar) -> usize {
    match value {
        Scalar::String(text) => text.len() + 24,
        _ => 32,
    }
}

pub(crate) fn row_bytes(row: &[Scalar]) -> usize {
    row.iter().map(scalar_bytes).sum()
}

/// Whether projecting a filter `table`'s columns onto their model tables loses a cross-table
/// correlation.
///
/// `groups` maps each model table to its `(table row position, model column)` pairs. Installing
/// each table's columns as an independent filter admits every combination of the per-table
/// projections, so that projection is exact only when the table's distinct folded rows are the
/// full product of its per-table projections: a single combination or an uncorrelated grid stays
/// valid, while a diagonal or otherwise constrained cross-table table would silently widen and is
/// rejected. One table (or none) keeps its own row tuples and is always lossless here.
pub(crate) fn table_filter_projection_is_lossless(table: &TableValue, groups: &BTreeMap<usize, Vec<(usize, usize)>>) -> bool {
    if groups.len() < 2 {
        return true;
    }
    let subset: Vec<usize> = groups.keys().copied().collect();
    table_filter_projection_is_lossless_over(table, groups, &subset)
}

/// Whether the distinct folded `rows`, taken over every position in `groups`, are exactly the
/// full product of their projections onto each group of positions. Installing each group as an
/// independent filter admits every combination of the projections, so it is exact only then: a
/// single combination or an uncorrelated grid qualifies, a diagonal does not.
pub(crate) fn rows_are_product_of_projections(rows: &[&[Scalar]], groups: &[Vec<usize>]) -> bool {
    let cells = |row: &[Scalar], positions: &[usize]| -> Vec<ScalarKey> {
        positions.iter().map(|position| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect()
    };
    let distinct: BTreeSet<Vec<ScalarKey>> = rows.iter().map(|row| groups.iter().flat_map(|positions| cells(row, positions)).collect()).collect();
    if distinct.len() <= 1 {
        return true;
    }
    let product = groups
        .iter()
        .map(|positions| rows.iter().map(|row| cells(row, positions)).collect::<BTreeSet<Vec<ScalarKey>>>().len())
        .try_fold(1usize, usize::checked_mul);
    product == Some(distinct.len())
}

/// Whether the rows of `table` hold every combination of the values the tables in `subset` take.
///
/// The projection of a multi-table filter table is lossless when the table holds every
/// combination of its per-table values: the projection then admits exactly the combinations the
/// table lists. `subset` names the tables whose values are compared; a summary that crosses the
/// grouping domains of two of them loses the pairing even when the whole table is lossless.
fn table_filter_projection_is_lossless_over(table: &TableValue, groups: &BTreeMap<usize, Vec<(usize, usize)>>, subset: &[usize]) -> bool {
    if subset.len() < 2 {
        return true;
    }
    let cells = |row: &[Scalar], entries: &[(usize, usize)]| -> Vec<ScalarKey> {
        entries.iter().map(|(position, _)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect()
    };
    let distinct: BTreeSet<Vec<ScalarKey>> =
        table.rows.iter().map(|row| subset.iter().flat_map(|filtered| cells(row, &groups[filtered])).collect()).collect();
    if distinct.len() <= 1 {
        return true;
    }
    let product = subset
        .iter()
        .map(|filtered| table.rows.iter().map(|row| cells(row, &groups[filtered])).collect::<BTreeSet<Vec<ScalarKey>>>().len())
        .try_fold(1usize, usize::checked_mul);
    product == Some(distinct.len())
}

/// The context a correlated filter table is checked in.
pub(crate) struct CorrelationCheck<'a> {
    /// The filter context the table was evaluated in. Only the rows that context leaves visible
    /// can show the widening, so the check looks at those.
    pub filters: &'a FilterContext,
    /// The relationship overrides the call installs beside the filter. A sibling `USERELATIONSHIP`
    /// decides which link a consumer reaches a filtered table through.
    pub relationships: &'a BTreeMap<usize, RelationshipFlow>,
    /// `KEEPFILTERS` intersects with the inherited context instead of replacing its columns, so
    /// the inherited restrictions must stay in the visibility scope.
    pub retain_inherited: bool,
}

/// A filter table's columns on several tables cannot be projected table by table when the rows
/// correlate them: installing each table's value sets independently would admit combinations the
/// filter never held (for example the two diagonal pairs of `FILTER(CROSSJOIN(A, B), A = B)`).
/// The evaluator does not carry a cross-table tuple constraint yet, so such a filter is rejected
/// rather than silently widened.
///
/// The rejection is precise. The filter is accepted when the projection is lossless (the table
/// holds every combination of its per-table values) and when every table the filter restricts
/// resolves the values of the filtered tables that restrict it, so no row it can see carries an
/// unlisted combination. The context the projections are installed into replaces the filters it
/// inherited on the columns it names, so those are cleared before the row check.
pub(crate) fn reject_correlated_table_filter(
    ev: &Evaluator<'_>,
    check: &CorrelationCheck<'_>,
    table: &TableValue,
    groups: &BTreeMap<usize, Vec<(usize, usize)>>,
) -> Result<(), EvalError> {
    if groups.len() < 2 {
        return Ok(());
    }
    if table_filter_projection_is_lossless(table, groups) {
        return Ok(());
    }
    // The projection is only exact when no row the calling context can see carries an unlisted
    // combination: a table that reaches two filtered tables holds combinations the filter table
    // may not list.
    if !correlated_filter_widens(ev, check, table, groups)? {
        return Ok(());
    }
    Err(correlated_filter_error())
}

/// The error a correlated cross-table filter raises.
pub(crate) fn correlated_filter_error() -> EvalError {
    EvalError::new(
        "a CALCULATE filter table that draws columns from several tables must hold every combination of its per-table values; a correlated cross-table filter cannot be applied",
    )
}

/// One relationship link the calling context makes effective.
#[derive(Clone, Copy)]
struct EffectiveLink {
    /// The table holding the foreign key.
    from: usize,
    /// The table holding the key.
    to: usize,
    /// The foreign key column of `from`.
    from_column: usize,
    /// The key column of `to`.
    to_column: usize,
    /// The flow the context leaves on this link.
    flow: RelationshipFlow,
}

/// The relationship links the calling context makes effective: the model's own flags, overridden
/// by the relationships the context installs and by the ones the same call installs beside the
/// filter.
fn effective_links(ev: &Evaluator<'_>, check: &CorrelationCheck<'_>) -> Vec<EffectiveLink> {
    let mut links = Vec::with_capacity(ev.model.relationships.len());
    for (index, relationship) in ev.model.relationships.iter().enumerate() {
        let flow = check
            .relationships
            .get(&index)
            .or(check.filters.relationships.get(&index))
            .copied()
            .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
        let (Some(from), Some(to)) = (ev.model.table_index(&relationship.from_table), ev.model.table_index(&relationship.to_table)) else { continue };
        let (Some(from_column), Some(to_column)) =
            (ev.model.column_index(from, &relationship.from_column), ev.model.column_index(to, &relationship.to_column))
        else {
            continue;
        };
        links.push(EffectiveLink { from, to, from_column, to_column, flow });
    }
    links
}

/// One link that resolves a filtered table's value from a candidate table's row, with the key
/// column on each side.
#[derive(Clone, Copy)]
struct ResolutionLink {
    /// The relationship key column on the candidate row.
    candidate_column: usize,
    /// The relationship key column on the filtered table's rows.
    filtered_column: usize,
    /// Whether the candidate is the key side: a key then reaches every row of the filtered
    /// (many-side) table instead of one.
    to_many: bool,
}

/// The one effective link from `candidate` to `filtered`.
///
/// A forward link resolves the filtered table through the candidate's foreign key; a
/// bidirectional link also resolves the filtered (many-side) table through the candidate
/// (one-side) key. Two active links in the same direction leave the value ambiguous, so the link
/// is reported as absent.
fn resolving_link(links: &[EffectiveLink], candidate: usize, filtered: usize) -> Option<ResolutionLink> {
    let mut found = None;
    for link in links {
        let columns = if link.from == candidate && link.to == filtered && link.flow.one_to_many {
            Some((link.from_column, link.to_column, false))
        } else if link.to == candidate && link.from == filtered && link.flow.many_to_one {
            Some((link.to_column, link.from_column, true))
        } else {
            None
        };
        let Some((candidate_column, filtered_column, to_many)) = columns else { continue };
        if found.is_some() {
            return None;
        }
        found = Some(ResolutionLink { candidate_column, filtered_column, to_many });
    }
    found
}

/// Whether the filter on `from` reaches `to` without passing through `skip`.
fn reaches_without(links: &[EffectiveLink], from: usize, to: usize, skip: usize) -> bool {
    let mut seen = BTreeSet::new();
    let mut queue = vec![from];
    seen.insert(from);
    while let Some(current) = queue.pop() {
        if current == to {
            return true;
        }
        if current == skip {
            continue;
        }
        for link in links.iter().filter(|link| link.to == current && link.flow.one_to_many) {
            if link.from == skip {
                continue;
            }
            if seen.insert(link.from) {
                queue.push(link.from);
            }
        }
        for link in links.iter().filter(|link| link.from == current && link.flow.many_to_one) {
            if link.to == skip {
                continue;
            }
            if seen.insert(link.to) {
                queue.push(link.to);
            }
        }
    }
    false
}

#[cfg(test)]
thread_local! {
    /// Model-wide correlation scans computed in this thread. A test pins that the scan is
    /// memoized and not repeated per group.
    static CORRELATED_FILTER_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_correlated_filter_checks() {
    CORRELATED_FILTER_CHECKS.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn correlated_filter_checks() -> usize {
    CORRELATED_FILTER_CHECKS.with(|count| count.get())
}

/// Whether projecting `table`'s columns per table would widen the rows of a model table.
///
/// A table the filter restricts through two filtered tables sees the *combination* of their
/// values, so the per-table projection widens it when one of its rows carries a combination the
/// filter table does not list. The rows the per-table projections already exclude do not count,
/// and a table that cannot resolve the values of the filtered tables that restrict it proves
/// nothing, so the widening stays unproven.
///
/// The model-wide scan runs once per evaluation: its answer is cached for the filter table
/// contents and the effective link set, so an iterator that applies the same filter table to many
/// contexts does not rescan the fact table for each row.
fn correlated_filter_widens(
    ev: &Evaluator<'_>,
    check: &CorrelationCheck<'_>,
    table: &TableValue,
    groups: &BTreeMap<usize, Vec<(usize, usize)>>,
) -> Result<bool, EvalError> {
    let filtered_tables: Vec<usize> = groups.keys().copied().collect();
    // The combinations the filter table holds, in the order of the filtered tables and their
    // columns.
    let listed: BTreeSet<Vec<ScalarKey>> = table
        .rows
        .iter()
        .map(|row| {
            filtered_tables
                .iter()
                .flat_map(|filtered| groups[filtered].iter())
                .map(|(position, _)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank))))
                .collect()
        })
        .collect();
    // The value sets each filtered column is restricted to.
    let mut allowed: BTreeMap<usize, Vec<BTreeSet<ScalarKey>>> = BTreeMap::new();
    for (filtered, entries) in groups {
        allowed.insert(
            *filtered,
            entries
                .iter()
                .map(|(position, _)| {
                    table.rows.iter().map(|row| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect()
                })
                .collect(),
        );
    }
    // The filter replaces the filters the context inherited on the columns it names, so the rows
    // those filters hid come back once the projections are installed. A `KEEPFILTERS`
    // intersection keeps those inherited restrictions.
    let mut scope = check.filters.clone();
    if !check.retain_inherited {
        let replaced: Vec<(usize, usize)> =
            groups.iter().flat_map(|(filtered, entries)| entries.iter().map(|(_, column)| (*filtered, *column))).collect();
        scope.remove_inherited_columns(&replaced);
    }
    let links = effective_links(ev, check);
    // The tables whose rows each filtered table restricts: the filter on the key side reaches the
    // foreign key side, and the restriction travels on.
    let mut reach: Vec<BTreeSet<usize>> = Vec::with_capacity(filtered_tables.len());
    for filtered in &filtered_tables {
        let mut seen = BTreeSet::new();
        let mut queue = vec![*filtered];
        seen.insert(*filtered);
        while let Some(current) = queue.pop() {
            for link in links.iter().filter(|link| link.to == current && link.flow.one_to_many) {
                if seen.insert(link.from) {
                    queue.push(link.from);
                }
            }
            // The other propagation direction reaches the key side of a link whose filter runs
            // many-to-one: a filter on the foreign-key side restricts the key side too, so the
            // tables it restricts are reached as well.
            for link in links.iter().filter(|link| link.from == current && link.flow.many_to_one) {
                if seen.insert(link.to) {
                    queue.push(link.to);
                }
            }
        }
        reach.push(seen);
    }
    // The tables whose rows the filter restricts through two or more filtered tables observe the
    // pairing of their values.
    let restricted: Vec<(usize, Vec<usize>)> = (0..ev.model.tables.len())
        .map(|candidate| {
            let restricted: Vec<usize> =
                filtered_tables.iter().zip(&reach).filter(|(_, reach)| reach.contains(&candidate)).map(|(filtered, _)| *filtered).collect();
            (candidate, restricted)
        })
        .filter(|(_, restricted)| restricted.len() >= 2)
        .collect();
    // A consumer that resolves every filtered table restricting it carries the pairing in its own
    // rows. The other consumers inherit the restriction from it, so a consumer that resolves none
    // of them proves nothing and the widening stays unproven.
    let verify = |scope: RowScope<'_>| -> Result<bool, EvalError> {
        let mut verified: Vec<usize> = Vec::new();
        for (candidate, restricted) in &restricted {
            if !restricted.iter().all(|filtered| resolves_value(&links, *candidate, *filtered)) {
                continue;
            }
            let inputs = WideningInputs { candidate: *candidate, restricted, links: &links, groups, listed: &listed, allowed: &allowed };
            if consumer_widens(ev, scope, &inputs)? {
                return Ok(true);
            }
            verified.push(*candidate);
        }
        for (candidate, restricted) in &restricted {
            if restricted.iter().all(|filtered| resolves_value(&links, *candidate, *filtered)) {
                continue;
            }
            let inherited = verified.iter().any(|verified| {
                restricted
                    .iter()
                    .filter(|filtered| !resolves_value(&links, *candidate, **filtered))
                    .all(|filtered| !reaches_without(&links, *filtered, *candidate, *verified))
            });
            if !inherited {
                return Ok(true);
            }
        }
        Ok(false)
    };
    // A row the per-table projections admit only matters when the calling context leaves it
    // visible; a combination no model row carries cannot be admitted at all. The model-wide
    // answer depends only on the model and the filter table, so it is cached for the length of
    // one evaluation.
    let cache = ev.memoized::<Arc<std::sync::Mutex<BTreeMap<(u64, u64), bool>>>, _>(
        "correlated_filter_model_wide",
        || Arc::new(std::sync::Mutex::new(BTreeMap::new())),
        |cache| cache.clone(),
    );
    let key = (support::table_fingerprint(&table.rows), groups_and_links_fingerprint(groups, &links));
    let cached = cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&key).copied();
    let model_wide = match cached {
        Some(verdict) => verdict,
        None => {
            #[cfg(test)]
            CORRELATED_FILTER_CHECKS.with(|count| count.set(count.get() + 1));
            let verdict = verify(RowScope::ModelWide)?;
            cache.lock().unwrap_or_else(|poison| poison.into_inner()).insert(key, verdict);
            verdict
        }
    };
    if !model_wide {
        return Ok(false);
    }
    verify(RowScope::Visible(&scope))
}

/// A fingerprint of the filtered tables, their columns, and the effective links, so a cached
/// widening verdict is only reused for the same question.
fn groups_and_links_fingerprint(groups: &BTreeMap<usize, Vec<(usize, usize)>>, links: &[EffectiveLink]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut mix = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(PRIME);
    };
    for (table, entries) in groups {
        mix(*table as u64);
        mix(entries.len() as u64);
        for (position, column) in entries {
            mix(*position as u64);
            mix(*column as u64);
        }
    }
    mix(0xff);
    for link in links {
        mix(link.from as u64);
        mix(link.to as u64);
        mix(link.from_column as u64);
        mix(link.to_column as u64);
        mix((link.flow.one_to_many as u64) | ((link.flow.many_to_one as u64) << 1));
    }
    hash
}

/// Which rows of a consumer a widening check looks at.
#[derive(Clone, Copy)]
enum RowScope<'a> {
    /// Every row of the model table.
    ModelWide,
    /// The rows the filter context leaves visible.
    Visible(&'a FilterContext),
}

/// The inputs a consumer widening check reads.
struct WideningInputs<'a> {
    /// The model table whose rows are scanned.
    candidate: usize,
    /// The filtered tables the candidate reaches.
    restricted: &'a [usize],
    /// The effective relationship links of the calling context.
    links: &'a [EffectiveLink],
    /// The filter table's columns per filtered table.
    groups: &'a BTreeMap<usize, Vec<(usize, usize)>>,
    /// The combinations the filter table lists.
    listed: &'a BTreeSet<Vec<ScalarKey>>,
    /// The value sets each filtered column is restricted to.
    allowed: &'a BTreeMap<usize, Vec<BTreeSet<ScalarKey>>>,
}

/// Every tuple a key resolves to in one filtered table, keyed by the link column.
type RelatedTuples = BTreeMap<(usize, usize), BTreeMap<ScalarKey, BTreeSet<Vec<ScalarKey>>>>;

/// Upper bound on combination checks for one consumer row; an unlisted combination stops early.
const MAX_CORRELATION_COMBINATIONS: usize = 1_000_000;

/// Whether a consumer row carries a combination the filter table does not list.
fn consumer_widens(ev: &Evaluator<'_>, scope: RowScope<'_>, inputs: &WideningInputs<'_>) -> Result<bool, EvalError> {
    let (candidate, restricted, links, groups, listed, allowed) =
        (inputs.candidate, inputs.restricted, inputs.links, inputs.groups, inputs.listed, inputs.allowed);
    // The combinations the filter lists, restricted to the tables this consumer resolves.
    let projection = listed_projection(listed, restricted, groups);
    let mut offsets: BTreeMap<usize, usize> = BTreeMap::new();
    let mut offset = 0usize;
    for (filtered, entries) in groups {
        offsets.insert(*filtered, offset);
        offset += entries.len();
    }
    let allowed_tuples: BTreeMap<usize, BTreeSet<Vec<ScalarKey>>> = groups
        .iter()
        .map(|(filtered, entries)| {
            let start = offsets[filtered];
            (*filtered, listed.iter().map(|combination| combination[start..start + entries.len()].to_vec()).collect())
        })
        .collect();
    // The related rows of every filtered table, keyed by the key column the link joins on. A
    // reverse (one-side to many-side) key can match several rows with different projections, so
    // every tuple is kept, never only the first row. The visible scan reads only the many-side
    // rows the calling context leaves visible: a hidden row pairs with nothing the measure sees.
    let mut related: RelatedTuples = BTreeMap::new();
    for filtered in restricted {
        let Some(link) = resolving_link(links, candidate, *filtered) else { continue };
        let map = related.entry((*filtered, link.filtered_column)).or_default();
        if !map.is_empty() {
            continue;
        }
        let visible_rows = match scope {
            RowScope::Visible(filters) if link.to_many => Some(ev.table(*filtered, filters)),
            _ => None,
        };
        let rows: &[Vec<Scalar>] = match &visible_rows {
            Some(table) => &table.rows,
            None => &ev.model.tables[*filtered].rows,
        };
        for row in rows {
            let key = crate::value::relationship_key(row.get(link.filtered_column).unwrap_or(&Scalar::Blank));
            let tuple: Vec<ScalarKey> =
                groups[filtered].iter().map(|(_, column)| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&Scalar::Blank)))).collect();
            map.entry(key).or_default().insert(tuple);
        }
    }
    // The rows this scan walks: visible rows come from the storage fast path when it can answer,
    // and the model rows otherwise; the model-wide scan reads the model rows directly.
    let visible_ids = match scope {
        RowScope::Visible(filters) => ev.filtered_row_ids(candidate, filters),
        RowScope::ModelWide => None,
    };
    if let Some(ids) = &visible_ids {
        ev.note_rows(ids.len());
    }
    let materialized = match (scope, &visible_ids) {
        (RowScope::Visible(filters), None) => Some(ev.table(candidate, filters)),
        _ => None,
    };
    let storage = if visible_ids.is_some() { ev.substrate() } else { None };
    let row_count = match (scope, &visible_ids, &materialized) {
        (RowScope::ModelWide, _, _) => ev.model.tables.get(candidate).map_or(0, |table| table.rows.len()),
        (_, Some(ids), _) => ids.len(),
        (_, _, Some(table)) => table.rows.len(),
        _ => 0,
    };
    for position in 0..row_count {
        let read = |column: usize| -> Option<Scalar> {
            match (scope, &visible_ids, &materialized, storage) {
                (RowScope::ModelWide, _, _, _) => {
                    ev.model.tables.get(candidate).and_then(|table| table.rows.get(position)).and_then(|row| row.get(column)).cloned()
                }
                (_, Some(ids), _, Some(storage)) => storage.value(candidate, column, ids[position]),
                (_, _, Some(table), _) => table.rows.get(position).and_then(|row| row.get(column)).cloned(),
                _ => None,
            }
        };
        let mut lists: Vec<Vec<Vec<ScalarKey>>> = Vec::with_capacity(restricted.len());
        let mut survives = true;
        for filtered in restricted {
            let mut tuples: Vec<Vec<ScalarKey>> = if *filtered == candidate {
                // The consumer is the filtered table itself: its own row holds the value.
                vec![groups[filtered].iter().map(|(_, column)| folded_key(&ScalarKey::from(&read(*column).unwrap_or(Scalar::Blank)))).collect()]
            } else {
                let Some(link) = resolving_link(links, candidate, *filtered) else {
                    survives = false;
                    break;
                };
                let key = crate::value::relationship_key(&read(link.candidate_column).unwrap_or(Scalar::Blank));
                match related.get(&(*filtered, link.filtered_column)).and_then(|map| map.get(&key)) {
                    Some(values) => values.iter().cloned().collect(),
                    // An unmatched key reaches the filtered table's virtual all-BLANK member.
                    None => vec![vec![folded_key(&ScalarKey::Blank); groups[filtered].len()]],
                }
            };
            if let Some(table_tuples) = allowed_tuples.get(filtered) {
                tuples.retain(|tuple| table_tuples.contains(tuple));
            }
            tuples.retain(|tuple| {
                tuple.len() == groups[filtered].len()
                    && tuple.iter().enumerate().all(|(index, value)| allowed[filtered].get(index).is_some_and(|set| set.contains(value)))
            });
            if tuples.is_empty() {
                survives = false;
                break;
            }
            lists.push(tuples);
        }
        if !survives {
            continue;
        }
        let product = lists.iter().fold(1usize, |total, tuples| total.saturating_mul(tuples.len()));
        if product == 0 {
            continue;
        }
        if product > projection.len() {
            return Ok(true);
        }
        // Traverse the combination product lazily and stop at the first unlisted combination.
        let mut indices = vec![0usize; lists.len()];
        let mut checked = 0usize;
        'combinations: loop {
            if checked >= MAX_CORRELATION_COMBINATIONS {
                return Err(EvalError::new("correlated filter validation exceeded its combination budget"));
            }
            checked += 1;
            let mut combination = Vec::new();
            for (index, tuples) in lists.iter().enumerate() {
                combination.extend(tuples[indices[index]].iter().cloned());
            }
            if !projection.contains(&combination) {
                return Ok(true);
            }
            let mut position = lists.len();
            loop {
                if position == 0 {
                    break 'combinations;
                }
                position -= 1;
                indices[position] += 1;
                if indices[position] < lists[position].len() {
                    break;
                }
                indices[position] = 0;
            }
        }
    }
    Ok(false)
}

/// Whether a consumer resolves the value of a filtered table: through a link, or as the filtered
/// table itself.
fn resolves_value(links: &[EffectiveLink], candidate: usize, filtered: usize) -> bool {
    candidate == filtered || resolving_link(links, candidate, filtered).is_some()
}

/// The listed combinations, restricted to the tables a consumer resolves.
///
/// The offset of each filtered table's columns inside a listed combination.
fn listed_projection(
    listed: &BTreeSet<Vec<ScalarKey>>,
    restricted: &[usize],
    groups: &BTreeMap<usize, Vec<(usize, usize)>>,
) -> BTreeSet<Vec<ScalarKey>> {
    let mut offsets: BTreeMap<usize, usize> = BTreeMap::new();
    let mut offset = 0;
    for (filtered, entries) in groups {
        offsets.insert(*filtered, offset);
        offset += entries.len();
    }
    listed
        .iter()
        .map(|combination| {
            restricted
                .iter()
                .flat_map(|filtered| {
                    let start = offsets[filtered];
                    combination[start..start + groups[filtered].len()].iter().cloned()
                })
                .collect()
        })
        .collect()
}
/// Projects a multi-column filter onto the columns an `ALLEXCEPT` keeps: the restriction on the
/// kept columns survives, and a group that constrains none of them goes away.
fn project_onto(group: &TupleGroup, keep: &BTreeSet<usize>) -> Option<TupleGroup> {
    let positions: Vec<usize> = group.columns.iter().enumerate().filter(|(_, column)| keep.contains(column)).map(|(index, _)| index).collect();
    if positions.is_empty() {
        return None;
    }
    let columns: Vec<usize> = positions.iter().map(|index| group.columns[*index]).collect();
    let rows: RowTuples = group.rows.iter().map(|values| positions.iter().map(|index| values[*index].clone()).collect()).collect();
    Some(TupleGroup { columns, rows: Arc::new(rows), inherited: group.inherited })
}

/// One multi-column filter on a table: the columns it restricts and the value tuples that keep
/// them together. `inherited` records whether this group came from the caller's filter context;
/// equality intentionally ignores it so equal-valued sibling groups are still distinct filters.
#[derive(Clone, Debug, Eq)]
pub struct TupleGroup {
    /// The model columns the tuple values follow, in order.
    pub columns: Vec<usize>,
    /// The accepted value tuples. They sit behind a shared pointer: a context clone (every
    /// context transition and window snapshot makes one) shares the set instead of copying every
    /// tuple, and a projection that leaves a group alone never touches it.
    pub rows: Arc<RowTuples>,
    /// True when this group was present before the current call's filter arguments.
    inherited: bool,
}

impl PartialEq for TupleGroup {
    fn eq(&self, other: &Self) -> bool {
        self.columns == other.columns && self.rows == other.rows
    }
}

/// A correlated cross-table filter that was accepted in a narrower context and must be
/// revalidated if a nested removal widens that context.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActiveCorrelation {
    table: Arc<TableValue>,
    groups: BTreeMap<usize, Vec<(usize, usize)>>,
    retain_inherited: bool,
}

/// A set of column-value filters. A column with several keys is an OR; different columns are
/// ANDed.
#[derive(Clone, Debug, Default)]
pub struct FilterContext {
    pub filters: BTreeMap<(usize, usize), BTreeSet<ScalarKey>>,
    /// Multi-column filters: a row of `table` must match one listed `(columns, values)` tuple. A
    /// filter table with several columns is a set of *rows*, not independent per-column sets, so
    /// `(A=1,B=1)` and `(A=2,B=2)` must not admit `(A=1,B=2)`.
    pub tuples: BTreeMap<usize, Vec<TupleGroup>>,
    /// Relationship behaviour set by `USERELATIONSHIP`/`CROSSFILTER` inside CALCULATE:
    /// relationship index -> [`RelationshipFlow`].
    pub relationships: BTreeMap<usize, RelationshipFlow>,
    /// The relationship selected for row lookup by `USERELATIONSHIP`, keyed by the unordered
    /// table pair (`min`, `max`). `CROSSFILTER` changes propagation only and leaves this in
    /// place, so `CROSSFILTER(..., NONE)` on the selected link keeps it as the lookup link.
    pub(crate) lookup_selection: BTreeMap<(usize, usize), usize>,
    /// Scalar columns whose filter was installed by a sibling argument of the current filter
    /// call. Per-call provenance cannot be inferred from value equality: a sibling may install
    /// the same set as the outer context, and a later sibling must still intersect with it.
    sibling_columns: BTreeSet<(usize, usize)>,
    /// Membership filters: a key column narrowed to a caller's group membership, tied to the
    /// label columns whose filters produced it. The evaluator applies the stored filter normally,
    /// while direct-filter inspection ignores the derived part and removing or replacing an
    /// origin restores the explicit filter that was on the key column before.
    membership: BTreeMap<(usize, usize), Membership>,
    /// Local membership restrictions: they narrow a table's own rows without propagating across
    /// relationships to related tables (a pivot BLANK leaf keeps keyed dimension rows out of its
    /// dimension without removing the source facts). Kept apart from `filters`, so relationship
    /// propagation and direct-filter inspection never see them.
    local_filters: BTreeMap<(usize, usize), BTreeSet<ScalarKey>>,
    /// Correlated table filters carried by this context, revalidated after a removal modifier.
    active_correlations: Vec<ActiveCorrelation>,
    /// Correlated table filters whose check was deferred because the context is a saved window
    /// selection: the selection is wider than the context the filter table was evaluated in, so
    /// the check runs when a window relation reads the selection.
    deferred_correlations: Vec<ActiveCorrelation>,
}

impl PartialEq for FilterContext {
    fn eq(&self, other: &Self) -> bool {
        self.filters == other.filters
            && self.tuples == other.tuples
            && self.relationships == other.relationships
            && self.lookup_selection == other.lookup_selection
            && self.sibling_columns == other.sibling_columns
            && self.membership == other.membership
            && self.local_filters == other.local_filters
    }
}

/// One column's saved membership and scalar filter inside a [`ColumnFilterSnapshot`].
type ColumnFilterEntry = ((usize, usize), Option<Membership>, Option<BTreeSet<ScalarKey>>, Option<BTreeSet<ScalarKey>>);

/// The filter state one `set` on a target column can touch, saved so a candidate evaluation can
/// restore it without cloning unrelated filters.
pub(crate) struct ColumnFilterSnapshot {
    target: (usize, usize),
    entries: Vec<ColumnFilterEntry>,
    sibling: bool,
}

/// One originating label column's derived key set and the provenance of that derivation.
#[derive(Clone, Debug, PartialEq)]
struct MembershipOrigin {
    /// The label column whose filter produced the restriction.
    column: (usize, usize),
    /// The key set on the restricted column derived from the origin's filter.
    keys: BTreeSet<ScalarKey>,
    /// The (folded) label the cell holds: a context transition keeps the restriction when it
    /// stays on that label or comes from the current filtered selection (`VALUES(label)`), and
    /// drops it for any other label reached from a filter-clearing table (`ALL(label)`,
    /// `ALL(table)`).
    label: ScalarKey,
    /// The model relationships whose filtering path carries the origin's label filter to the
    /// restricted column. The derived restriction is installed as a source-table filter, so it is
    /// only valid while every one of those paths filters one-to-many: disabling one
    /// (`CROSSFILTER(..., NONE)`, or a `USERELATIONSHIP` that turns the pair's other link off)
    /// stops the derivation from restricting anything. A restriction derived from the
    /// label column's own table has no propagation step and depends on no relationship.
    relationships: BTreeSet<usize>,
    /// Whether the derivation still holds. A relationship whose path no longer filters
    /// one-to-many invalidates the origin, but the origin keeps its provenance: a nested
    /// calculation that turns the path on again restores the restriction.
    active: bool,
    /// Whether the restriction is local to the restricted table (see `local_filters`) instead of
    /// propagating to related tables.
    local: bool,
}

/// One membership restriction on a key column and the label filters it was derived from.
#[derive(Clone, Debug, PartialEq)]
struct Membership {
    origins: Vec<MembershipOrigin>,
    /// The explicit filter on the key column before any derived restriction was applied.
    explicit: Option<BTreeSet<ScalarKey>>,
}

impl Membership {
    /// The stored propagating filter: the explicit filter intersected with every active
    /// non-local origin's key set. `None` when nothing restricts the column any more.
    fn merged_propagating(&self) -> Option<BTreeSet<ScalarKey>> {
        let mut merged = self.explicit.clone();
        for origin in self.origins.iter().filter(|origin| origin.active && !origin.local) {
            merged = Some(match merged {
                Some(current) => fold_intersect(&current, &origin.keys),
                None => origin.keys.clone(),
            });
        }
        merged
    }

    /// The stored local filter: the explicit filter intersected with every active local origin's
    /// key set. `None` when no local origin restricts the column.
    fn merged_local(&self) -> Option<BTreeSet<ScalarKey>> {
        let mut merged: Option<BTreeSet<ScalarKey>> = None;
        for origin in self.origins.iter().filter(|origin| origin.active && origin.local) {
            merged = Some(match merged {
                Some(current) => fold_intersect(&current, &origin.keys),
                None => origin.keys.clone(),
            });
        }
        match (merged, &self.explicit) {
            (Some(local), Some(explicit)) => Some(fold_intersect(&local, explicit)),
            (Some(local), None) => Some(local),
            (None, _) => None,
        }
    }
}

impl FilterContext {
    /// Retires removed or replaced columns from accepted correlations, dropping any correlation
    /// that no longer spans two filtered tables.
    pub(crate) fn retire_correlations(&mut self, replaced: &BTreeSet<(usize, usize)>) {
        let mut kept_correlations = Vec::new();
        for mut correlation in std::mem::take(&mut self.active_correlations) {
            let groups: BTreeMap<usize, Vec<(usize, usize)>> = correlation
                .groups
                .iter()
                .filter_map(|(table, entries)| {
                    let kept: Vec<(usize, usize)> = entries
                        .iter()
                        .filter(|(_, column)| self.column_is_filtered(*table, *column) && !replaced.contains(&(*table, *column)))
                        .copied()
                        .collect();
                    (!kept.is_empty()).then_some((*table, kept))
                })
                .collect();
            correlation.groups = groups;
            if correlation.groups.len() >= 2 {
                kept_correlations.push(correlation);
            }
        }
        self.active_correlations = kept_correlations;
    }

    pub(crate) fn correlation_count(&self) -> usize {
        self.active_correlations.len()
    }

    /// Retires removed or replaced columns from the deferred correlation checks of a saved window
    /// selection, dropping any correlation that no longer spans two filtered tables.
    pub(crate) fn retire_deferred_correlations(&mut self, replaced: &BTreeSet<(usize, usize)>) {
        let deferred = std::mem::take(&mut self.deferred_correlations);
        let mut kept_deferred = Vec::new();
        for mut correlation in deferred {
            let groups: BTreeMap<usize, Vec<(usize, usize)>> = correlation
                .groups
                .iter()
                .filter_map(|(table, entries)| {
                    let kept: Vec<(usize, usize)> = entries
                        .iter()
                        .filter(|(_, column)| self.column_is_filtered(*table, *column) && !replaced.contains(&(*table, *column)))
                        .copied()
                        .collect();
                    (!kept.is_empty()).then_some((*table, kept))
                })
                .collect();
            correlation.groups = groups;
            if correlation.groups.len() >= 2 {
                kept_deferred.push(correlation);
            }
        }
        self.deferred_correlations = kept_deferred;
    }

    /// Whether the context still restricts `(table, column)`: a scalar filter, or a column of one
    /// of the table's tuple groups.
    fn column_is_filtered(&self, table: usize, column: usize) -> bool {
        self.filters.contains_key(&(table, column))
            || self.tuples.get(&table).is_some_and(|groups| groups.iter().any(|group| group.columns.contains(&column)))
    }

    pub fn clear(&mut self) {
        self.filters.clear();
        self.tuples.clear();
        self.sibling_columns.clear();
        self.membership.clear();
        self.local_filters.clear();
        self.active_correlations.clear();
        self.deferred_correlations.clear();
    }

    /// Installs a membership restriction on `(table, column)` derived from `origin`'s filter. The
    /// stored filter is the explicit filter that was on the column intersected with every origin's
    /// key set; direct-filter readers see only the explicit part, and removing or replacing an
    /// origin drops its key set (restoring the explicit filter once no origin remains).
    pub(crate) fn set_membership(
        &mut self,
        table: usize,
        column: usize,
        origin: (usize, usize),
        keys: &BTreeSet<ScalarKey>,
        label: &ScalarKey,
        relationships: &BTreeSet<usize>,
    ) {
        self.set_membership_with_locality((table, column), origin, keys, label, relationships, false);
    }

    /// Installs a membership restriction that narrows `(table, column)`'s own rows without
    /// propagating across relationships to related tables. Tied to `origin`'s label filter like
    /// the propagating membership, so removing or replacing the label releases it.
    pub(crate) fn set_local_membership(
        &mut self,
        table: usize,
        column: usize,
        origin: (usize, usize),
        keys: &BTreeSet<ScalarKey>,
        label: &ScalarKey,
    ) {
        self.set_membership_with_locality((table, column), origin, keys, label, &BTreeSet::new(), true);
    }

    fn set_membership_with_locality(
        &mut self,
        key: (usize, usize),
        origin: (usize, usize),
        keys: &BTreeSet<ScalarKey>,
        label: &ScalarKey,
        relationships: &BTreeSet<usize>,
        local: bool,
    ) {
        let label = folded_key(label);
        let entry = self.membership.entry(key).or_insert_with(|| Membership { origins: Vec::new(), explicit: self.filters.get(&key).cloned() });
        match entry.origins.iter_mut().find(|existing| existing.column == origin && existing.local == local) {
            Some(existing) => {
                existing.keys = keys.clone();
                existing.label = label;
                existing.relationships = relationships.clone();
            }
            None => entry.origins.push(MembershipOrigin {
                column: origin,
                keys: keys.clone(),
                label,
                relationships: relationships.clone(),
                active: true,
                local,
            }),
        }
        self.sync_membership(key);
        self.sibling_columns.remove(&key);
    }

    /// Recomputes a membership column's stored filters: the propagating restriction goes to
    /// `filters`, the local restriction to `local_filters`.
    fn sync_membership(&mut self, key: (usize, usize)) {
        let (propagating, local) = match self.membership.get(&key) {
            Some(entry) => (entry.merged_propagating(), entry.merged_local()),
            None => (None, None),
        };
        match propagating {
            Some(merged) => {
                self.filters.insert(key, merged);
            }
            None => {
                self.filters.remove(&key);
            }
        }
        match local {
            Some(merged) => {
                self.local_filters.insert(key, merged);
            }
            None => {
                self.local_filters.remove(&key);
            }
        }
    }

    /// Drops the origins `matches` selects and recomputes each affected key column's stored
    /// filter, restoring the explicit filter (or removing the filter) when no origin remains.
    fn drop_membership_origins(&mut self, mut matches: impl FnMut((usize, usize), &MembershipOrigin) -> bool) {
        let keys: Vec<(usize, usize)> = self.membership.keys().copied().collect();
        for key in keys {
            let Some(entry) = self.membership.get_mut(&key) else { continue };
            let before = entry.origins.len();
            entry.origins.retain(|origin| !matches(key, origin));
            if entry.origins.len() == before {
                continue;
            }
            if entry.origins.is_empty() {
                if let Some(entry) = self.membership.remove(&key) {
                    match entry.explicit {
                        // An explicit empty filter is a real exclusion: only an absent explicit
                        // filter lets the key column become unfiltered again.
                        Some(explicit) => {
                            self.filters.insert(key, explicit);
                        }
                        None => {
                            self.filters.remove(&key);
                        }
                    }
                }
                self.local_filters.remove(&key);
            } else {
                self.sync_membership(key);
            }
        }
    }

    /// Recomputes which derived memberships still hold after a relationship modifier changed the
    /// filtering paths. An origin whose dependency relationship no longer filters one-to-many
    /// stops restricting anything, but keeps its provenance: a nested calculation that turns the
    /// path on again (a `CROSSFILTER(..., ONE)` inside a `CROSSFILTER(..., NONE)`) restores the
    /// restriction, while a standalone `NONE` leaves the column unrestricted by it.
    pub(crate) fn refresh_relationship_memberships(&mut self, relationships: &[crate::model::Relationship]) {
        if self.membership.is_empty() {
            return;
        }
        let overrides = self.relationships.clone();
        let mut changed: Vec<(usize, usize)> = Vec::new();
        for (key, entry) in &mut self.membership {
            for origin in &mut entry.origins {
                let active = origin.relationships.iter().all(|index| {
                    let Some(relationship) = relationships.get(*index) else { return false };
                    let flow = overrides
                        .get(index)
                        .copied()
                        .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
                    flow.one_to_many
                });
                if origin.active != active {
                    origin.active = active;
                    changed.push(*key);
                }
            }
        }
        changed.sort_unstable();
        changed.dedup();
        for key in changed {
            self.sync_membership(key);
        }
    }

    /// Drops any membership entry stored on `key` without restoring its explicit filter; used when
    /// the caller replaced or removed the key column's own filter.
    fn drop_membership_key(&mut self, key: (usize, usize)) {
        self.membership.remove(&key);
        self.local_filters.remove(&key);
    }

    /// The filter a direct-filter function (`FILTERS`, `HASONEFILTER`, `ISFILTERED`) reports for a
    /// column: a membership restriction's derived part is hidden and only its explicit part shows.
    pub(crate) fn visible_filter(&self, table: usize, column: usize) -> Option<&BTreeSet<ScalarKey>> {
        let key = (table, column);
        match self.membership.get(&key) {
            Some(membership) => membership.explicit.as_ref(),
            None => self.filters.get(&key),
        }
    }

    /// The tables with a directly visible filter, used by `ISCROSSFILTERED`: a table filtered only
    /// by a membership restriction does not count as directly filtered.
    pub(crate) fn visible_filter_tables(&self) -> BTreeSet<usize> {
        self.filters
            .keys()
            .filter(|key| match self.membership.get(key) {
                Some(membership) => membership.explicit.is_some(),
                None => true,
            })
            .map(|(table, _)| *table)
            .collect()
    }

    /// Marks every group and scalar entry in this context as inherited by a nested call, so later
    /// filter arguments can override their own columns without touching sibling filters installed
    /// in that call.
    pub(crate) fn mark_inherited(&mut self) {
        for groups in self.tuples.values_mut() {
            for group in groups {
                group.inherited = true;
            }
        }
        self.sibling_columns.clear();
    }

    /// Sets a column filter. The keys keep their own variant and spelling; `matches` compares the
    /// represented values through [`folded_key`] (case-insensitive text, numeric value across
    /// variants) instead of the stored representation.
    /// Captures the target column's filter and the membership entries a [`Self::set`] on it would
    /// change, including the membership stored on the column itself.
    pub(crate) fn snapshot_column_set(&self, table: usize, column: usize) -> ColumnFilterSnapshot {
        let target = (table, column);
        let mut keys: BTreeSet<(usize, usize)> = BTreeSet::new();
        keys.insert(target);
        for (key, entry) in &self.membership {
            if entry.origins.iter().any(|origin| origin.column == target) {
                keys.insert(*key);
            }
        }
        let entries = keys
            .into_iter()
            .map(|key| (key, self.membership.get(&key).cloned(), self.filters.get(&key).cloned(), self.local_filters.get(&key).cloned()))
            .collect();
        ColumnFilterSnapshot { target, entries, sibling: self.sibling_columns.contains(&target) }
    }

    /// Restores the entries captured by [`Self::snapshot_column_set`] after a candidate evaluation.
    pub(crate) fn restore_column_snapshot(&mut self, snapshot: ColumnFilterSnapshot) {
        for (key, membership, filter, local) in snapshot.entries {
            match membership {
                Some(entry) => {
                    self.membership.insert(key, entry);
                }
                None => {
                    self.membership.remove(&key);
                }
            }
            match filter {
                Some(values) => {
                    self.filters.insert(key, values);
                }
                None => {
                    self.filters.remove(&key);
                }
            }
            match local {
                Some(values) => {
                    self.local_filters.insert(key, values);
                }
                None => {
                    self.local_filters.remove(&key);
                }
            }
        }
        if snapshot.sibling {
            self.sibling_columns.insert(snapshot.target);
        } else {
            self.sibling_columns.remove(&snapshot.target);
        }
    }

    pub fn set(&mut self, table: usize, column: usize, values: impl IntoIterator<Item = ScalarKey>) {
        let target = (table, column);
        self.drop_membership_origins(|_, origin| origin.column == target);
        self.drop_membership_key(target);
        self.filters.insert(target, values.into_iter().collect());
        self.sibling_columns.remove(&target);
    }

    /// Replaces a column's filter without dropping its sibling provenance: a filter argument that
    /// already restricted this column in the same call stays a sibling restriction, so a plain
    /// correlation check does not treat it as inherited and remove it.
    pub(crate) fn set_sibling_filter(&mut self, table: usize, column: usize, values: impl IntoIterator<Item = ScalarKey>) {
        let target = (table, column);
        let sibling = self.sibling_columns.contains(&target);
        self.set(table, column, values);
        if sibling {
            self.sibling_columns.insert(target);
        }
    }

    pub fn remove_table(&mut self, table: usize) {
        let dropped: Vec<(usize, usize)> = self.membership.keys().copied().filter(|(key_table, _)| *key_table == table).collect();
        for key in dropped {
            self.membership.remove(&key);
        }
        self.drop_membership_origins(|_, origin| origin.column.0 == table);
        self.filters.retain(|(t, _), _| *t != table);
        self.local_filters.retain(|(t, _), _| *t != table);
        self.tuples.remove(&table);
        self.sibling_columns.retain(|(t, _)| *t != table);
    }

    /// Removes inherited filters on one column: its derived membership, its scalar filter when no
    /// sibling scalar argument pins it, and only the inherited tuple groups' restriction on it.
    /// Tuple groups installed by sibling arguments (`TREATAS`, multi-column predicate arguments)
    /// keep their rows and columns.
    fn remove_inherited_column(&mut self, table: usize, column: usize) {
        let target = (table, column);
        self.drop_membership_key(target);
        self.drop_membership_origins(|_, origin| origin.column == target);
        if !self.sibling_columns.contains(&target) {
            self.filters.remove(&target);
            self.sibling_columns.remove(&target);
        }
        self.drop_column_from_tuples(table, column, true);
    }

    /// Removes inherited filters on `columns`, leaving filters a sibling argument installed in
    /// the same call untouched, for `REMOVEFILTERS` filter arguments of `SUMMARIZECOLUMNS`.
    pub(crate) fn remove_inherited_columns(&mut self, columns: &[(usize, usize)]) {
        for &(table, column) in columns {
            self.remove_inherited_column(table, column);
        }
    }

    /// Removes inherited filters on every column of `table`, leaving sibling arguments untouched.
    pub(crate) fn remove_inherited_table(&mut self, table: usize) {
        let mut targets: BTreeSet<(usize, usize)> = BTreeSet::new();
        for key in self.filters.keys().chain(self.membership.keys()) {
            if key.0 == table {
                targets.insert(*key);
            }
        }
        for (table_index, groups) in &self.tuples {
            if *table_index == table {
                for group in groups {
                    for column in &group.columns {
                        targets.insert((*table_index, *column));
                    }
                }
            }
        }
        for (filter_table, column) in targets {
            self.remove_inherited_column(filter_table, column);
        }
    }

    /// Removes every inherited filter in this context, leaving sibling arguments untouched.
    pub(crate) fn clear_inherited(&mut self) {
        let mut targets: BTreeSet<(usize, usize)> = BTreeSet::new();
        targets.extend(self.filters.keys().copied());
        targets.extend(self.membership.keys().copied());
        for (table, groups) in &self.tuples {
            for group in groups {
                for column in &group.columns {
                    targets.insert((*table, *column));
                }
            }
        }
        for (table, column) in targets {
            self.remove_inherited_column(table, column);
        }
    }

    /// Clears the filter on one column, including that column's part in every multi-column filter
    /// of the table: `ALL(column)`/`REMOVEFILTERS(column)` remove the column's filters, and a
    /// tuple group that still restricted it would keep the column filtered.
    pub(crate) fn remove_column(&mut self, table: usize, column: usize) {
        let target = (table, column);
        self.drop_membership_key(target);
        self.drop_membership_origins(|_, origin| origin.column == target);
        self.filters.remove(&target);
        self.sibling_columns.remove(&target);
        self.drop_column_from_tuples(table, column, false);
    }

    /// Installs a context transition's single-value filters. Each cell sets its column and
    /// overrides that column inside every multi-column filter of its table: a context transition
    /// replaces the filters on the row's columns, so a tuple group that still constrained one of
    /// them would keep rejecting the transitioned row. Each table's tuple groups are projected
    /// once for all of the row's columns, not once per column. `cleared` names the columns
    /// whose filter the row's source table removed (`ALL`/`ALLEXCEPT`): a transition from such a
    /// table drops the membership derived from the cleared column, because that column's filter is
    /// what produced the membership. A row from the current filtered selection (`VALUES`, an
    /// ordinary table) keeps membership when its value is admitted by the origin column's current
    /// filter, so a BLANK leaf under a slicer keeps its source-key restriction for the slicer
    /// member it iterates. A transition that moves a key column but not the label columns its
    /// restriction came from (`ALL(Item[ItemKey])`) keeps the restriction and takes the row's key
    /// as the explicit choice; a whole-row transition replaces it.
    pub(crate) fn override_row(&mut self, cells: impl IntoIterator<Item = (usize, usize, ScalarKey)>, cleared: &BTreeSet<(usize, usize)>) {
        let cells: Vec<(usize, usize, ScalarKey)> = cells.into_iter().collect();
        let transitioned: BTreeMap<(usize, usize), ScalarKey> =
            cells.iter().map(|(table, column, key)| ((*table, *column), folded_key(key))).collect();
        // A whole-row transition (`ALL(table)`) moves the key column together with every label
        // column its restriction came from: the row's own identity replaces the derived key
        // restriction. A transition that moves only the key column (`ALL(Item[ItemKey])`) keeps
        // the label filter, so it keeps the restriction too and takes the row's key as the
        // explicit choice below.
        let replaced: Vec<(usize, usize)> = self
            .membership
            .iter()
            .filter(|(position, entry)| {
                transitioned.contains_key(position) && entry.origins.iter().all(|origin| transitioned.contains_key(&origin.column))
            })
            .map(|(position, _)| *position)
            .collect();
        for position in replaced {
            self.drop_membership_key(position);
        }
        let mut moved: BTreeSet<(usize, usize)> = BTreeSet::new();
        for entry in self.membership.values() {
            for origin in &entry.origins {
                let Some(value) = transitioned.get(&origin.column) else { continue };
                let admitted = self.filters.get(&origin.column).is_some_and(|allowed| allowed.iter().any(|key| folded_key(key) == *value));
                // A transition from a table that cleared the origin column's filter (`ALL(label)`,
                // `ALL(table)`) drops the membership that column produced, so the transition
                // evaluates the whole label domain instead of the cell's own label. A transition
                // from the current selection (`VALUES`, an ordinary table) keeps the membership
                // for the cell's own label and for every label the origin's filter admits.
                let keep = !cleared.contains(&origin.column) && (*value == origin.label || admitted);
                if !keep {
                    moved.insert(origin.column);
                }
            }
        }
        if !moved.is_empty() {
            self.drop_membership_origins(|_, origin| moved.contains(&origin.column));
        }
        let mut by_table: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (table, column, key) in &cells {
            self.filters.insert((*table, *column), BTreeSet::from([key.clone()]));
            self.sibling_columns.remove(&(*table, *column));
            by_table.entry(*table).or_default().insert(*column);
        }
        for (table, columns) in by_table {
            self.drop_columns_from_tuples(table, &columns, false);
        }
        // A transitioned key column whose label origins stay in place takes the row's key as its
        // explicit choice, and the stored filter is the choice intersected with the derived part.
        for (table, column, key) in cells {
            let position = (table, column);
            if let Some(entry) = self.membership.get_mut(&position) {
                entry.explicit = Some(BTreeSet::from([key]));
                self.sync_membership(position);
            }
        }
    }

    /// Projects `column` out of the table's tuple groups, keeping the restriction on every other
    /// column of a group; a group left without columns disappears instead of rejecting every row.
    /// `only_inherited` leaves the groups this call's own arguments installed alone.
    fn drop_column_from_tuples(&mut self, table: usize, column: usize, only_inherited: bool) {
        self.drop_columns_from_tuples(table, &BTreeSet::from([column]), only_inherited);
    }

    /// [`Self::drop_column_from_tuples`] for several columns of one table in a single pass: each
    /// group is projected once onto the columns outside `columns`, and a group that does not
    /// constrain any of them is left as it is (its tuple set stays shared).
    fn drop_columns_from_tuples(&mut self, table: usize, columns: &BTreeSet<usize>, only_inherited: bool) {
        let Some(groups) = self.tuples.get_mut(&table) else { return };
        groups.retain_mut(|group| {
            if (only_inherited && !group.inherited) || !group.columns.iter().any(|column| columns.contains(column)) {
                return true;
            }
            let keep: BTreeSet<usize> = group.columns.iter().copied().filter(|candidate| !columns.contains(candidate)).collect();
            match project_onto(group, &keep) {
                Some(projected) if !projected.columns.is_empty() => {
                    *group = projected;
                    true
                }
                _ => false,
            }
        });
        if groups.is_empty() {
            self.tuples.remove(&table);
        }
    }

    /// Adds one multi-column filter table for `table`: its rows stay together, and several filter
    /// tables on the same table are ANDed rather than replacing each other.
    ///
    /// A row that carries fewer values than the filter has columns is incomplete: it cannot name
    /// a row of the target table, and matching its prefix would admit rows the filter never
    /// described. Such a row is rejected.
    pub(crate) fn push_tuples(&mut self, table: usize, columns: Vec<usize>, rows: impl Iterator<Item = Vec<ScalarKey>>) -> Result<(), EvalError> {
        let mut values = Vec::new();
        for row in rows {
            if row.len() != columns.len() {
                return Err(EvalError::new("a multi-column filter row needs one value per column"));
            }
            // Normalize caller-supplied keys to the same decimal/lowercase form the model rows use.
            values.push(row.into_iter().map(|key| crate::value::folded_key(&key)).collect());
        }
        let group = TupleGroup { columns, rows: Arc::new(values.into_iter().collect()), inherited: false };
        // The filter applies in full: `CALCULATE` applies its removal modifiers before its filter
        // arguments, so a group pushed here is never an inherited filter an `ALLEXCEPT` of the same
        // call should have projected.
        self.tuples.entry(table).or_default().push(group);
        Ok(())
    }

    /// Installs a single-column filter from a `CALCULATE` filter argument. The argument replaces
    /// the filter it inherited from the outer context, but a filter a sibling argument installed is
    /// intersected with it, because the filter arguments are ANDed with each other.
    ///
    /// The keys keep their own variant, so a direct read of the column answers the value the
    /// source row holds. The intersection folds both sides, so the match follows the model
    /// collation without changing the spelling.
    pub(crate) fn set_argument(&mut self, inherited: &FilterContext, table: usize, column: usize, values: impl IntoIterator<Item = ScalarKey>) {
        let values: BTreeSet<ScalarKey> = values.into_iter().collect();
        let target = (table, column);
        self.drop_membership_key(target);
        self.drop_membership_origins(|_, origin| origin.column == target);
        // The arguments of a call are ANDed. The entry is a sibling argument's filter when this
        // call installed it (tracked per call, not by comparing values, because a sibling may
        // install the same set as the outer context); otherwise it is inherited and replaced.
        let _ = inherited;
        let key = (table, column);
        let merged = match self.filters.get(&key) {
            Some(existing) if self.sibling_columns.contains(&key) => fold_intersect(existing, &values),
            _ => values,
        };
        self.filters.insert(key, merged);
        self.sibling_columns.insert(key);
        // A single-column argument also overrides that column inside inherited tuple groups.
        self.drop_column_from_tuples(table, column, true);
    }

    /// Keeps only the filters on the columns `keep` names and drops every other filter on
    /// `table`. A multi-column filter is projected onto the columns it shares with `keep`, so a
    /// restriction that still constrains a kept column survives: dropping the whole predicate
    /// would widen the result past what `ALLEXCEPT` asks for.
    pub(crate) fn keep_columns(&mut self, table: usize, keep: &BTreeSet<usize>) {
        let dropped: Vec<(usize, usize)> =
            self.membership.keys().copied().filter(|(key_table, column)| *key_table == table && !keep.contains(column)).collect();
        for key in dropped {
            self.membership.remove(&key);
        }
        self.drop_membership_origins(|_, origin| origin.column.0 == table && !keep.contains(&origin.column.1));
        self.filters.retain(|(filter_table, column), _| *filter_table != table || keep.contains(column));
        self.local_filters.retain(|(filter_table, column), _| *filter_table != table || keep.contains(column));
        self.sibling_columns.retain(|(filter_table, column)| *filter_table != table || keep.contains(column));
        let Some(groups) = self.tuples.get_mut(&table) else { return };
        groups.retain_mut(|group| match project_onto(group, keep) {
            Some(projected) => {
                *group = projected;
                true
            }
            // The group constrains no kept column, so it goes away with the others.
            None => false,
        });
        if groups.is_empty() {
            self.tuples.remove(&table);
        }
    }

    /// Replaces the filters a `CALCULATE` table filter overrides, limited to the columns that
    /// filter supplies. Only the filters inherited from the outer context give way, and only on
    /// those columns: a filter on a column the argument omits keeps applying, and a tuple group a
    /// sibling argument installed survives, so the row scan intersects the two filters instead of
    /// letting the later one delete the earlier one.
    pub(crate) fn replace_columns(&mut self, inherited: &FilterContext, table: usize, columns: &[usize]) {
        let _ = inherited;
        let supplied: BTreeSet<(usize, usize)> = columns.iter().map(|column| (table, *column)).collect();
        for key in &supplied {
            self.drop_membership_key(*key);
        }
        self.drop_membership_origins(|_, origin| supplied.contains(&origin.column));
        for column in columns {
            // Only an inherited entry gives way: a filter a sibling argument installed stays, so
            // the row scan intersects the two instead of the later argument deleting the earlier.
            let key = (table, *column);
            if !self.sibling_columns.contains(&key) {
                self.filters.remove(&key);
            }
        }
        let Some(groups) = self.tuples.get_mut(&table) else { return };
        let supplied: BTreeSet<usize> = columns.iter().copied().collect();
        // A supplied column overrides its column in every inherited group, including groups that
        // also constrain columns this filter omits. Project them out and keep the remaining
        // restrictions; groups installed by siblings are never rewritten.
        groups.retain_mut(|group| {
            if !group.inherited {
                return true;
            }
            let keep: BTreeSet<usize> = group.columns.iter().copied().filter(|candidate| !supplied.contains(candidate)).collect();
            match project_onto(group, &keep) {
                Some(projected) => {
                    *group = projected;
                    true
                }
                None => false,
            }
        });
        if groups.is_empty() {
            self.tuples.remove(&table);
        }
    }

    /// Intersects the scalar filters of a `KEEPFILTERS` result into this context. Columns this
    /// call already installed keep their sibling provenance, and columns the inner argument
    /// installed become siblings of this call, so a later filter argument intersects them.
    pub(crate) fn intersect_scalar_filters(&mut self, narrowed: &FilterContext) {
        let mut siblings = self.sibling_columns.clone();
        for (key, keys) in &narrowed.filters {
            if let Some(entry) = self.membership.get_mut(key) {
                // Merge only the narrowed context's explicit component: an untouched inherited
                // membership filter must not be promoted into the explicit choice.
                let narrowed_explicit = match narrowed.membership.get(key) {
                    Some(existing) => existing.explicit.clone(),
                    None => narrowed.filters.get(key).cloned(),
                };
                if let Some(explicit) = narrowed_explicit {
                    entry.explicit = Some(match &entry.explicit {
                        Some(existing) => fold_intersect(existing, &explicit),
                        None => explicit,
                    });
                }
                self.sync_membership(*key);
                if narrowed.sibling_columns.contains(key) {
                    siblings.insert(*key);
                }
                continue;
            }
            let merged = match self.filters.get(key) {
                Some(existing) => fold_intersect(existing, keys),
                None => keys.clone(),
            };
            self.filters.insert(*key, merged);
            if narrowed.sibling_columns.contains(key) {
                siblings.insert(*key);
            }
        }
        self.sibling_columns = siblings;
    }

    /// Intersects `values` into the filter on `key`, keeping `values`' spellings. A key column
    /// that carries a membership takes the restriction into its explicit part, so removing the
    /// label filter the derived part came from does not lose it.
    pub(crate) fn intersect_column(&mut self, key: (usize, usize), values: BTreeSet<ScalarKey>) {
        if let Some(entry) = self.membership.get_mut(&key) {
            entry.explicit = Some(match &entry.explicit {
                Some(existing) => fold_intersect(&values, existing),
                None => values,
            });
            self.sync_membership(key);
            return;
        }
        let merged = match self.filters.get(&key) {
            Some(existing) => fold_intersect(&values, existing),
            None => values,
        };
        self.filters.insert(key, merged);
    }

    /// Narrows a membership-backed column's explicit filter choice to `key` (intersecting with any
    /// explicit choice already present) and recomputes the stored filter with the membership
    /// origins kept separate. Returns false when the column has no membership entry.
    pub(crate) fn narrow_membership_column(&mut self, table: usize, column: usize, key: &ScalarKey) -> bool {
        let target = (table, column);
        let folded = folded_key(key);
        let Some(entry) = self.membership.get_mut(&target) else { return false };
        entry.explicit = Some(match &entry.explicit {
            Some(existing) if existing.iter().any(|allowed| folded_key(allowed) == folded) => BTreeSet::from([key.clone()]),
            Some(_) => BTreeSet::new(),
            None => BTreeSet::from([key.clone()]),
        });
        self.sync_membership(target);
        true
    }

    /// Adds the tuple groups `narrowed` gained that this context did not hold already. Intersecting
    /// a filter must not re-append the groups it inherited: identical groups are idempotent, and
    /// re-appending them multiplies with every filter argument while never narrowing the result.
    pub(crate) fn merge_new_tuples(&mut self, narrowed: &BTreeMap<usize, Vec<TupleGroup>>) {
        for (table, groups) in narrowed {
            for group in groups {
                // A projection of an inherited group is not a filter the inner argument installed:
                // the original group still applies it, so merging the projection would only
                // multiply the groups with every `KEEPFILTERS` argument. Only a group the inner
                // argument installed is merged; an equal existing group takes the sibling
                // provenance so a later sibling filter does not rewrite it as inherited.
                if group.inherited {
                    continue;
                }
                let existing = self.tuples.get_mut(table).and_then(|groups| groups.iter_mut().find(|known| *known == group));
                match existing {
                    Some(known) => known.inherited = false,
                    None => self.tuples.entry(*table).or_default().push(group.clone()),
                }
            }
        }
    }

    /// Whether `row` matches every multi-column filter of its table. A table without tuple
    /// filters admits every row the per-column filters already keep.
    fn matches_tuples(&self, table: usize, row: &[Scalar]) -> bool {
        let Some(groups) = self.tuples.get(&table) else { return true };
        groups.iter().all(|group| {
            // The group's rows are a set, so the membership is a lookup and not a scan: a group
            // with many tuples would otherwise cost a scan per candidate row.
            let Some(tuple) = group.columns.iter().map(|column| row.get(*column).map(distinct_key)).collect::<Option<Vec<_>>>() else {
                return false;
            };
            group.rows.contains(&tuple)
        })
    }

    fn matches(&self, table: usize, column: usize, value: &Scalar) -> bool {
        Self::keys_match(self.filters.get(&(table, column)), value)
    }

    /// Whether `value` passes the local (non-propagating) restriction on `(table, column)`.
    fn matches_local(&self, table: usize, column: usize, value: &Scalar) -> bool {
        Self::keys_match(self.local_filters.get(&(table, column)), value)
    }

    fn keys_match(values: Option<&BTreeSet<ScalarKey>>, value: &Scalar) -> bool {
        match values {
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

type RelationshipModifier = (Vec<(usize, RelationshipFlow)>, Option<((usize, usize), usize)>);

/// One filtered model table: its rows and whether its virtual all-BLANK row passes the filters.
struct FilteredRows {
    rows: Vec<usize>,
    blank_passes: bool,
}

/// One evaluated `CALCULATE` filter argument. Evaluation happens once; the resulting
/// restrictions and relationship overrides then apply to both the effective context and the
/// saved window selection.
enum FilterOp {
    Scalar {
        table: usize,
        column: usize,
        keys: BTreeSet<ScalarKey>,
    },
    Tuples {
        table: usize,
        columns: Vec<usize>,
        rows: Vec<Vec<ScalarKey>>,
    },
    ClearAll,
    RemoveColumns(Vec<(usize, usize)>),
    RemoveTable(usize),
    KeepColumns {
        table: usize,
        keep: BTreeSet<usize>,
    },
    AllCrossFiltered {
        table: usize,
    },
    Relationships {
        overrides: Vec<(usize, RelationshipFlow)>,
        selected: Option<((usize, usize), usize)>,
    },
    KeepFilters(Vec<FilterOp>),
    /// The projection of a multi-table filter table that holds fewer rows than the product of its
    /// per-table values: refused when it would widen a fact table's rows in the context the
    /// operation is applied to. It is applied after the sibling restrictions of the call.
    CorrelationCheck {
        table: TableValue,
        groups: BTreeMap<usize, Vec<(usize, usize)>>,
        retain_inherited: bool,
    },
}

/// Marks every correlation check nested in a `KEEPFILTERS` operation as an intersection check.
fn mark_intersection_checks(ops: &mut [FilterOp]) {
    for op in ops {
        match op {
            FilterOp::CorrelationCheck { retain_inherited, .. } => *retain_inherited = true,
            FilterOp::KeepFilters(inner) => mark_intersection_checks(inner),
            _ => {}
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
    /// The `(table, column)` pair each model-backed cell came from, or `None` for a computed
    /// column. A frame mixing origins from several tables keeps every cell's own table so
    /// qualified reads and context transition still resolve it.
    pub(crate) model_columns: Vec<Option<(usize, usize)>>,
    /// The row's index in the table the iterator walked, when it knows: visual calculations use
    /// it to tell duplicate axis rows apart by identity instead of by value.
    pub(crate) position: Option<usize>,
    /// The row count of the table the frame was read from: a position only identifies an axis row
    /// when that table held as many rows as the axis (a derived table's index means nothing).
    pub(crate) table_rows: Option<usize>,
    /// A fingerprint of the table the frame was read from: a position identifies an axis row
    /// only when the table it came from is the axis itself, and a reordered table (a `TOPN` over
    /// the axis) holds the same rows in another order.
    pub(crate) table_fingerprint: Option<u64>,
    /// The original model row index plus source-axis fingerprint and row count when the iterated
    /// table carries a RANGE row-position map.
    pub(crate) source_axis: Option<(usize, u64, usize)>,
    /// The model columns whose filter the iterated table removed (`ALL`/`ALLEXCEPT`), so a
    /// context transition from its rows treats them as an explicit filter removal rather than
    /// the current filtered selection.
    pub(crate) cleared_filters: Vec<(usize, usize)>,
    /// The table this row was iterated from, when the iterator holds the whole table: visual
    /// navigation uses its derived columns to evaluate another axis row in the same schema.
    pub(crate) iterated_table: Option<Rc<TableValue>>,
    /// The computed columns a visual selected-row frame cannot supply: unqualified lookup must
    /// not fall through to an outer iterator's value for them.
    pub(crate) unavailable_columns: Vec<String>,
    /// Whether this frame takes part in the context transition (CALCULATE and measure calls). A
    /// frame copied into a grouped extension for column lookup only is not transitioned.
    pub(crate) transition: bool,
}

impl RowFrame {
    fn get(&self, column: usize) -> Option<&Scalar> {
        self.model_columns
            .iter()
            .position(|candidate| matches!(candidate, Some((_, model_column)) if *model_column == column))
            .and_then(|index| self.values.get(index))
    }

    fn get_in(&self, table: usize, column: usize) -> Option<&Scalar> {
        self.model_columns.iter().position(|candidate| *candidate == Some((table, column))).and_then(|index| self.values.get(index))
    }

    fn get_name(&self, name: &str) -> Option<Scalar> {
        if self.unavailable_columns.iter().any(|column| column.eq_ignore_ascii_case(name)) {
            return None;
        }
        self.names.iter().rposition(|candidate| candidate.eq_ignore_ascii_case(name)).and_then(|index| self.values.get(index)).cloned()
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
    memo: std::sync::Mutex<BTreeMap<&'static str, Box<dyn std::any::Any + Send>>>,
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
        Ok(Evaluator { model, measures, storage, storage_error, counters: StorageCounters::default(), memo: std::sync::Mutex::new(BTreeMap::new()) })
    }

    /// Runs `with` against the value memoized under `tag`, building it with `build` on first use.
    ///
    /// A family that needs an expensive statistic once per evaluation (a corpus, an index) stores
    /// it here. `T` is cloned out of the slot, so `with` cannot deadlock on the lock; a slot
    /// written for another tag is kept in its own slot, so caches do not evict one another.
    #[allow(dead_code)]
    pub(crate) fn memoized<T: 'static + Send + Clone, R>(&self, tag: &'static str, build: impl FnOnce() -> T, with: impl FnOnce(&T) -> R) -> R {
        let cached = {
            let slot = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
            slot.get(tag).and_then(|value| value.downcast_ref::<T>().cloned())
        };
        let value = match cached {
            Some(value) => value,
            None => {
                let built = build();
                let mut slot = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
                slot.insert(tag, Box::new(built.clone()));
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
        visual::reset_budget();
        self.evaluate_with(expr, FilterContext::default())
    }

    /// The current thread's evaluation scratch cache for `PATH`, registered while holding the memo
    /// lock so a concurrent reset cannot detach the map before this call enters it.
    pub(crate) fn parent_scratch_for_thread(&self) -> parent_child::ParentScratch {
        let mut memo = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
        let map = match memo.get(parent_child::PARENT_SCRATCH_TAG).and_then(|slot| slot.downcast_ref::<parent_child::ParentScratchMap>()) {
            Some(map) => Arc::clone(map),
            None => {
                let map: parent_child::ParentScratchMap = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
                memo.insert(parent_child::PARENT_SCRATCH_TAG, Box::new(Arc::clone(&map)));
                map
            }
        };
        let mut guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
        Arc::clone(
            guard.entry(std::thread::current().id()).or_insert_with(|| Arc::new(std::sync::Mutex::new(parent_child::ParentScratchCache::default()))),
        )
    }

    /// Drops the evaluation-scoped PATH cache on entry and exit of a public evaluation, so a
    /// hierarchy map never outlives the calculation that built it.
    pub(crate) fn reset_parent_scratch(&self) {
        let mut memo = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
        let key = std::thread::current().id();
        let mut empty = false;
        if let Some(slot) = memo.get(parent_child::PARENT_SCRATCH_TAG)
            && let Some(map) = slot.downcast_ref::<parent_child::ParentScratchMap>()
        {
            let mut guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
            guard.remove(&key);
            empty = guard.is_empty();
        }
        if empty {
            memo.remove(parent_child::PARENT_SCRATCH_TAG);
        }
    }

    pub fn evaluate_with(&self, expr: &BoundExpr, filters: FilterContext) -> Result<Scalar, EvalError> {
        visual::reset_budget();
        self.reset_parent_scratch();
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope: None, window_filters: None, depth: 0 };
        let result = self.eval(expr, &mut ctx);
        self.reset_parent_scratch();
        result
    }

    pub fn evaluate_table(&self, expr: &BoundExpr) -> Result<TableValue, EvalError> {
        visual::reset_budget();
        self.reset_parent_scratch();
        let mut ctx =
            Context { filters: FilterContext::default(), rows: Vec::new(), vars: Vec::new(), grouping_scope: None, window_filters: None, depth: 0 };
        let result = self.eval_table(expr, &mut ctx);
        self.reset_parent_scratch();
        result
    }

    pub fn evaluate_measure(&self, name: &str, filters: FilterContext) -> Result<Scalar, EvalError> {
        self.reset_parent_scratch();
        let result = self.evaluate_measure_in_scope(name, filters, None);
        self.reset_parent_scratch();
        result
    }

    /// Evaluates one measure for a render cell. When a shared PATH scratch refusal occurs
    /// (including one masked by `IFERROR`), the cell is retried once on fresh scratch; `retries`
    /// and `limit` bound the total number of resets across one render. A refusal that already
    /// happens on fresh scratch is intrinsic to the formula: its handled value (for example an
    /// `IFERROR` fallback) is preserved, and the scratch state that produced it is retained per
    /// measure so later cells reuse its cached maps and remembered refusals instead of rebuilding.
    pub(crate) fn evaluate_measure_with_scratch_retry(
        &self,
        name: &str,
        filters: FilterContext,
        scope: Option<Vec<(usize, usize)>>,
        retries: &mut usize,
        limit: usize,
    ) -> Result<Scalar, EvalError> {
        let states = self.intrinsic_scratch_states()?;
        let saved = {
            let mut map = states.lock().unwrap_or_else(|poison| poison.into_inner());
            map.remove(name)
        };
        let original_saved = saved.clone();
        let saved_touches = saved.as_ref().map(|saved| saved.touches.clone()).unwrap_or_default();
        let saved_degraded = saved.as_ref().is_some_and(|saved| saved.state.has_dropped_work());
        let had_saved = saved.is_some();
        let mut previous_active = None;
        let mut previous_owner = None;
        let mut switched_out: Option<(String, parent_child::ParentScratchState)> = None;
        if let Some(saved) = saved {
            let scratch = self.parent_scratch_for_thread();
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            previous_owner = guard.active_measure().map(str::to_string);
            previous_active = Some(guard.take_state());
            guard.put_state(saved.state);
            guard.set_active_measure(Some(name.to_string()));
            guard.arm_reconstruction(limit.saturating_sub(*retries));
        } else {
            let scratch = self.parent_scratch_for_thread();
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            if guard.active_measure() != Some(name) {
                let active_owner = guard.active_measure().map(str::to_string);
                let previous = guard.take_state();
                if let Some(owner) = active_owner {
                    switched_out = Some((owner, previous));
                }
                guard.set_active_measure(Some(name.to_string()));
            }
        }
        if let Some((owner, previous)) = switched_out {
            // A different measure's active scratch state is parked under that measure so later
            // cells for it reuse their maps; the current measure starts from fresh scratch.
            self.park_intrinsic_state(&states, &owner, previous, Vec::new());
        }
        // Classifications held after any attempt, kept past a scratch reset or a restore.
        let mut classified = BTreeMap::new();
        let (result, established_intrinsic, recovered_fresh, parking_touches) = 'eval: {
            for attempt in 0..2 {
                self.begin_parent_scratch_attempt();
                let before = self.parent_scratch_attempt_snapshot();
                let outcome = self.evaluate_measure_in_scope(name, filters.clone(), scope.clone());
                let after = self.parent_scratch_attempt_snapshot();
                classified.extend(after.cycles);
                let rebuilt_maps = after.builds.saturating_sub(before.builds) as usize;
                let reconstructions = after.reconstructions.saturating_sub(before.reconstructions) as usize;
                if had_saved && saved_degraded && reconstructions > 0 {
                    *retries = retries.saturating_add(reconstructions).min(limit);
                }
                if after.hits <= before.hits {
                    let recovered = attempt > 0 && outcome.is_ok();
                    let retain = recovered || (had_saved && rebuilt_maps > 0 && outcome.is_ok());
                    let touches = if retain { after.touches } else { Vec::new() };
                    break 'eval (outcome, false, retain, touches);
                }
                // A saved intrinsic refusal belongs to the evaluation order that produced it:
                // the cell must request the same distinct hierarchy order, serve every cached
                // entry, and refuse the same keys before it is reused.
                let same_working_set = !before.refused.is_empty()
                    && before.entries.is_subset(&after.entry_hits)
                    && after.refused == before.refused
                    && after.touches == saved_touches;
                if attempt == 0 && had_saved && same_working_set && outcome.is_ok() {
                    break 'eval (outcome, true, false, after.touches);
                }
                if before.clean {
                    // Fresh scratch reproduces the refusal, so it is intrinsic to this formula.
                    let established = outcome.is_ok();
                    let touches = if established { after.touches } else { Vec::new() };
                    break 'eval (outcome, established, false, touches);
                }
                if *retries >= limit {
                    break 'eval (outcome, false, false, Vec::new());
                }
                *retries += 1;
                self.reset_parent_scratch();
            }
            (Err(EvalError::new("PATH hierarchies exceeded the evaluation memory budget")), false, false, Vec::new())
        };
        let retain_new_state = established_intrinsic || recovered_fresh;
        if had_saved {
            let scratch = self.parent_scratch_for_thread();
            let current = {
                let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
                guard.take_state()
            };
            if retain_new_state {
                self.park_intrinsic_state(&states, name, current, parking_touches);
            } else if let Some(mut original) = original_saved {
                let mut map = states.lock().unwrap_or_else(|poison| poison.into_inner());
                // A restored classification is kept only when the state still fits the parking
                // limit next to the other parked states; otherwise the original state is
                // reinserted unchanged and no other measure's maps are released for it.
                let others: usize = map.values().map(|parked| parked.state.weight()).sum();
                let restored_weight = original.state.weight_with_restored(&classified);
                let fits = restored_weight <= MAX_PARKED_SCRATCH_ENTRIES && others.saturating_add(restored_weight) <= MAX_PARKED_SCRATCH_ENTRIES;
                if fits {
                    original.state.restore_classifications(&classified);
                } else if restored_weight > MAX_PARKED_SCRATCH_ENTRIES {
                    // The state plus its classification exceeds the parking limit even with
                    // nothing else parked: keep those hierarchies walk-only so a later cell
                    // answers them with the bounded per-row walk instead of spending the shared
                    // reconstruction allowance reclassifying them again.
                    original.state.walk_only_reclassified(&classified);
                }
                map.insert(name.to_string(), original);
            }
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            guard.put_state(previous_active.unwrap_or_default());
            guard.set_active_measure(previous_owner);
        } else if retain_new_state {
            let scratch = self.parent_scratch_for_thread();
            let current = {
                let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
                let current = guard.take_state();
                guard.set_active_measure(None);
                current
            };
            self.park_intrinsic_state(&states, name, current, parking_touches);
        } else {
            // A retry path resets the thread's scratch cache, which also drops its owner; claim
            // the state left for this measure so its next cell reuses it instead of discarding it.
            let scratch = self.parent_scratch_for_thread();
            let mut guard = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
            if guard.active_measure().is_none() {
                guard.set_active_measure(Some(name.to_string()));
            }
        }
        result
    }

    /// Parks one intrinsic measure state within the render-wide aggregate hierarchy budget. When
    /// the new state would exceed the budget, older states release only their successful maps
    /// (keeping zero-weight validation outcomes and remembered refusals), so refusal work is not
    /// repeated and the newest/recovered state is always retained.
    fn park_intrinsic_state(
        &self,
        states: &IntrinsicScratchStates,
        name: &str,
        mut state: parent_child::ParentScratchState,
        touches: Vec<parent_child::ParentKey>,
    ) {
        let weight = state.weight();
        let mut map = states.lock().unwrap_or_else(|poison| poison.into_inner());
        let total: usize = map.values().map(|parked| parked.state.weight()).sum();
        let exceeds = weight > MAX_PARKED_SCRATCH_ENTRIES || total.saturating_add(weight) > MAX_PARKED_SCRATCH_ENTRIES;
        if exceeds {
            for parked in map.values_mut() {
                parked.state.drop_maps();
            }
            if state.weight() > MAX_PARKED_SCRATCH_ENTRIES {
                state.clear_cycles();
                if state.weight() > MAX_PARKED_SCRATCH_ENTRIES {
                    if state.map_count() > 1 {
                        state.drop_maps();
                    } else {
                        // The maps alone fill the parking limit, so no classification can be
                        // kept beside them: later cells answer those hierarchies with the
                        // bounded per-row walk instead of spending the shared reconstruction
                        // allowance reclassifying work that parking drops again.
                        state.walk_only_dropped_cycles();
                    }
                }
            }
        }
        map.insert(name.to_string(), ParkedScratchState { state, touches });
    }

    fn intrinsic_scratch_states(&self) -> Result<IntrinsicScratchStates, EvalError> {
        self.memoized(
            RENDER_INTRINSIC_SCRATCH_TAG,
            || Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            |states| Ok::<_, EvalError>(Arc::clone(states)),
        )
    }

    /// Clears the cached-entry hit record for the next render attempt.
    fn begin_parent_scratch_attempt(&self) {
        let memo = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(slot) = memo.get(parent_child::PARENT_SCRATCH_TAG) else { return };
        let Some(map) = slot.downcast_ref::<parent_child::ParentScratchMap>() else { return };
        let guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(scratch) = guard.get(&std::thread::current().id()) else { return };
        let mut scratch = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        scratch.begin_attempt();
    }

    /// This thread's PATH refusal count, clean flag, cached entries, refused keys, and hits.
    fn parent_scratch_attempt_snapshot(&self) -> parent_child::ParentScratchSnapshot {
        let empty = || parent_child::ParentScratchSnapshot {
            hits: 0,
            clean: true,
            refused: BTreeSet::new(),
            entries: BTreeSet::new(),
            entry_hits: BTreeSet::new(),
            touches: Vec::new(),
            builds: 0,
            reconstructions: 0,
            cycles: BTreeMap::new(),
        };
        let memo = self.memo.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(slot) = memo.get(parent_child::PARENT_SCRATCH_TAG) else { return empty() };
        let Some(map) = slot.downcast_ref::<parent_child::ParentScratchMap>() else { return empty() };
        let guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(scratch) = guard.get(&std::thread::current().id()) else { return empty() };
        let scratch = scratch.lock().unwrap_or_else(|poison| poison.into_inner());
        scratch.attempt_snapshot()
    }

    /// Evaluates a measure with an explicit grouping scope. A caller that renders a shaped table (a
    /// pivot's active row and column levels) passes them so `ISINSCOPE` reports the right level;
    /// `None` leaves the measure outside any grouping.
    pub(crate) fn evaluate_measure_in_scope(
        &self,
        name: &str,
        filters: FilterContext,
        grouping_scope: Option<Vec<(usize, usize)>>,
    ) -> Result<Scalar, EvalError> {
        visual::reset_budget();
        // The scratch cache is intentionally kept across calls on an owned `Evaluator` (a PivotTable
        // render evaluates every measure cell through this entry point): a hierarchy larger than
        // the retained cache is built once per render instead of once per cell, and dropped with
        // the evaluator when the render finishes.
        let index = self.model.measure_index(name).ok_or_else(|| EvalError::new(format!("unknown measure `{name}`")))?;
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope, window_filters: None, depth: 0 };
        self.eval_measure(index, &mut ctx)
    }

    /// Total expression depth on the current measure-reference path. The parser bounds a single
    /// expression, but a measure can reference another from inside a deeply nested expression.
    pub(crate) fn eval(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<Scalar, EvalError> {
        if ctx.depth >= MAX_EVAL_DEPTH {
            return Err(EvalError::new(format!("evaluation is nested too deeply (limit {MAX_EVAL_DEPTH})")));
        }
        ctx.depth += 1;
        let result = self.eval_inner(expr, ctx);
        ctx.depth -= 1;
        result
    }

    fn eval_inner(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<Scalar, EvalError> {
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
                // The initializers and the body are one fallible operation: a failing initializer
                // must not leave its earlier bindings in `ctx.vars`, or a fallback that pushes a
                // variable at the same slot would read the stale value.
                let result = (|| {
                    for var in vars {
                        let value = self.eval(&var.expr, ctx)?;
                        ctx.vars.push(value);
                    }
                    self.eval(body, ctx)
                })();
                ctx.vars.truncate(saved);
                result
            }
        }
    }

    /// DAX context transition: the current row context becomes an equivalent filter context.
    ///
    /// `CALCULATE`/`CALCULATETABLE` and measure references both start from this context: the
    /// innermost row frame's model columns become single-value filters and the caller then
    /// evaluates with the row frames cleared. Computed columns (`ADDCOLUMNS`/`SELECTCOLUMNS`)
    /// carry no model column, so they contribute no filter.
    pub(crate) fn transitioned_filters(&self, ctx: &Context) -> FilterContext {
        self.transitioned_filters_with_replacements(ctx).0
    }

    /// The context after transitioning every active row frame, plus the columns that transition
    /// replaced or cleared so inherited correlations touching them can be retired.
    pub(crate) fn transitioned_filters_with_replacements(&self, ctx: &Context) -> (FilterContext, BTreeSet<(usize, usize)>) {
        let mut filters = ctx.filters.clone();
        let mut replaced = BTreeSet::new();
        // Every active row frame transitions, outermost first: a nested iterator's inner frame
        // overrides the outer frame on the columns they share, while the outer frame's restriction
        // on the other columns stays in force. A lookup-only frame copied into a grouped extension
        // keeps the outer row visible to column lookup but never becomes a filter transition.
        for frame in ctx.rows.iter().filter(|frame| frame.transition) {
            // The transition replaces the filters on the row's columns, including their part in a
            // multi-column filter: an inherited tuple group would otherwise keep rejecting rows
            // the transition now describes. Each cell carries its own table, so a row-frame built
            // from several tables still transitions correctly, and the whole row is installed in
            // one pass so a wide row does not rebuild a tuple group once per column.
            let cells = frame.model_columns.iter().enumerate().filter_map(|(index, cell)| {
                let ((table, column), value) = (cell.as_ref()?, frame.values.get(index)?);
                self.model.tables.get(*table).is_some().then(|| (*table, *column, ScalarKey::from(value)))
            });
            let cleared: BTreeSet<(usize, usize)> = frame.cleared_filters.iter().copied().collect();
            replaced.extend(cleared.iter().copied());
            for (index, cell) in frame.model_columns.iter().enumerate() {
                if let Some((table, column)) = cell
                    && frame.values.get(index).is_some()
                {
                    replaced.insert((*table, *column));
                }
            }
            filters.override_row(cells, &cleared);
        }
        (filters, replaced)
    }

    /// Checks the correlated table filters a saved window selection carries: the selection is
    /// wider than the context the filter table was evaluated in, so the check was skipped when
    /// it was saved and now runs where a window relation reads the selection's rows. A filter
    /// table whose projection widens them cannot be applied, the same refusal the effective
    /// context gives.
    pub(crate) fn validate_window_selection(&self, selection: &FilterContext) -> Result<(), EvalError> {
        for correlation in &selection.deferred_correlations {
            if correlation.groups.len() < 2 {
                continue;
            }
            let check =
                CorrelationCheck { filters: selection, relationships: &selection.relationships, retain_inherited: correlation.retain_inherited };
            reject_correlated_table_filter(self, &check, correlation.table.as_ref(), &correlation.groups)?;
        }
        Ok(())
    }

    /// Re-checks the first `limit` accepted correlations against the final context.
    pub(crate) fn revalidate_correlations(&self, filters: &FilterContext, limit: usize) -> Result<(), EvalError> {
        let limit = limit.min(filters.active_correlations.len());
        for correlation in &filters.active_correlations[..limit] {
            if correlation.groups.len() < 2 {
                continue;
            }
            let check = CorrelationCheck { filters, relationships: &filters.relationships, retain_inherited: correlation.retain_inherited };
            reject_correlated_table_filter(self, &check, correlation.table.as_ref(), &correlation.groups)?;
        }
        Ok(())
    }

    pub(crate) fn eval_measure(&self, index: usize, ctx: &mut Context) -> Result<Scalar, EvalError> {
        let expr = self.measures.get(index).ok_or_else(|| EvalError::new(format!("measure index {index} is out of range")))?;
        let (mut filters, replaced) = self.transitioned_filters_with_replacements(ctx);
        filters.retire_correlations(&replaced);
        self.revalidate_correlations(&filters, filters.correlation_count())?;
        // `ALLSELECTED` of an inferred window relation restores the selection the active iterator
        // started from, not the row's transitioned filters. The pre-transition filters are that
        // selection; a grouped evaluation records its own outer selection explicitly.
        let window_filters = ctx.window_filters.clone().or_else(|| ctx.has_transition_frame().then(|| Rc::new(ctx.filters.clone())));
        // A measure keeps the grouping scope it is called from.
        let mut inner =
            Context { filters, rows: Vec::new(), vars: Vec::new(), grouping_scope: ctx.grouping_scope.clone(), window_filters, depth: ctx.depth };
        self.eval(expr, &mut inner)
    }

    /// The values `FILTERS` reports for a directly filtered column: `None` when neither a scalar
    /// filter nor a tuple group names the column; otherwise the distinct values of the source
    /// column among the rows admitted by every tuple group and the scalar filter, in source
    /// spelling. Sibling tuple groups are intersected at the row level before the column is
    /// projected, so only rows satisfying all of them decide the column's values.
    pub(crate) fn direct_filter_values(&self, table: usize, column: usize, filters: &FilterContext) -> Option<Vec<Scalar>> {
        let direct = filters.visible_filter(table, column);
        let tuples = filters.tuples.get(&table).is_some_and(|groups| groups.iter().any(|group| group.columns.contains(&column)));
        if direct.is_none() && !tuples {
            return None;
        }
        // Fold the scalar filter's allowed keys once, so a row's value is a set lookup instead of
        // a scan over every filter key.
        let allowed: Option<BTreeSet<ScalarKey>> = direct.map(|keys| keys.iter().map(folded_key).collect());
        let mut seen = BTreeSet::new();
        let mut values = Vec::new();
        let mut keep = |value: &Scalar| {
            let folded = folded_key(&ScalarKey::from(value));
            if allowed.as_ref().is_some_and(|allowed| !allowed.contains(&folded)) {
                return;
            }
            if seen.insert(folded) {
                values.push(value.clone());
            }
        };
        if tuples {
            // Only a tuple group needs whole rows; stream the matching rows through the filter and
            // deduplication so a tall column of repeated text is never cloned before dedup.
            let source = self.table(table, &FilterContext::default());
            for row in &source.rows {
                if filters.matches_tuples(table, row)
                    && let Some(value) = row.get(column)
                {
                    keep(value);
                }
            }
            // The virtual all-BLANK row of a dimension's active relationship is a member of every
            // column even though no physical row carries it.
            if self.has_virtual_blank_member(table, filters)
                && let Some(model_table) = self.model.tables.get(table)
                && filters.matches_tuples(table, &vec![Scalar::Blank; model_table.columns.len()])
            {
                keep(&Scalar::Blank);
            }
        } else {
            let Some(model_table) = self.model.tables.get(table).filter(|model_table| column < model_table.columns.len()) else {
                return Some(Vec::new());
            };
            // A plain column filter reads just that column of the model rows (a missing cell is
            // BLANK, as in `table`), so the call never copies every column of a large table.
            for row in &model_table.rows {
                keep(row.get(column).unwrap_or(&Scalar::Blank));
            }
            // The virtual all-BLANK member of a dimension with an active relationship is a value
            // of the column: a direct `{BLANK}` filter selects it even when no physical row has it.
            if self.has_virtual_blank_member(table, filters) {
                keep(&Scalar::Blank);
            }
        }
        Some(values)
    }

    /// Whether exactly one value is filtered directly on the column, the answer of `HASONEFILTER`.
    ///
    /// It agrees with `direct_filter_values(..).len() == 1` but a plain column filter never
    /// reads the table's rows per call: the folded keys of the column are built once per
    /// evaluator and the filter's own keys are looked up in that set, so the cost follows the
    /// filter's size and not the table's.
    pub(crate) fn has_one_direct_filter(&self, table: usize, column: usize, filters: &FilterContext) -> bool {
        let tuples = filters.tuples.get(&table).is_some_and(|groups| groups.iter().any(|group| group.columns.contains(&column)));
        if tuples {
            return self.direct_filter_values(table, column, filters).is_some_and(|values| values.len() == 1);
        }
        let Some(keys) = filters.visible_filter(table, column) else { return false };
        let present = self.column_key_set(table, column, filters);
        let mut matched: BTreeSet<ScalarKey> = BTreeSet::new();
        for key in keys {
            let folded = folded_key(key);
            if present.contains(&folded) {
                matched.insert(folded);
                if matched.len() > 1 {
                    return false;
                }
            }
        }
        matched.len() == 1
    }

    /// The flow in effect for one relationship under `filters`' relationship modifiers.
    fn effective_relationship_flow(&self, filters: &FilterContext, index: usize, relationship: &crate::model::Relationship) -> RelationshipFlow {
        filters.relationships.get(&index).copied().unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional))
    }

    /// Whether the virtual BLANK membership of `table` survives `filters`: every direct filter on
    /// the table must admit BLANK, and the evaluator's propagated membership must select it
    /// (selected orphan keys and virtual parent members count).
    pub(crate) fn virtual_blank_row_survives(&self, table: usize, column: usize, filters: &FilterContext) -> bool {
        let Some(model_table) = self.model.tables.get(table) else { return false };
        for candidate in 0..model_table.columns.len() {
            if !filters.matches(table, candidate, &Scalar::Blank) {
                return false;
            }
        }
        if !filters.matches_tuples(table, &vec![Scalar::Blank; model_table.columns.len()]) {
            return false;
        }
        let blank_key = |rows: &[Vec<Scalar>], other_column: usize| {
            rows.iter().any(|row| row.get(other_column).map(|value| folded_key(&ScalarKey::from(value)) == ScalarKey::Blank).unwrap_or(false))
        };
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            let flow = self.effective_relationship_flow(filters, index, relationship);
            let (other, other_column, one_side_column) = if self.model.table_index(&relationship.from_table) == Some(table) {
                if !flow.one_to_many {
                    continue;
                }
                let Some(other) = self.model.table_index(&relationship.to_table) else { continue };
                let Some(other_column) = self.model.column_index(other, &relationship.to_column) else { continue };
                (other, other_column, None)
            } else if self.model.table_index(&relationship.to_table) == Some(table) {
                if !flow.many_to_one {
                    continue;
                }
                let Some(other) = self.model.table_index(&relationship.from_table) else { continue };
                let Some(other_column) = self.model.column_index(other, &relationship.from_column) else { continue };
                let Some(one_side_column) = self.model.column_index(table, &relationship.to_column) else { continue };
                (other, other_column, Some(one_side_column))
            } else {
                continue;
            };
            let mut probe = BTreeSet::new();
            if !self.table_has_filter(other, filters, &mut probe) {
                continue;
            }
            let other_rows = self.table(other, filters).rows;
            let orphan_key = one_side_column.is_some_and(|one_side_column| {
                let domain: BTreeSet<ScalarKey> = model_table
                    .rows
                    .iter()
                    .map(|row| row.get(one_side_column).map(crate::value::relationship_key).unwrap_or(ScalarKey::Blank))
                    .collect();
                other_rows
                    .iter()
                    .any(|row| row.get(other_column).map(|value| !domain.contains(&crate::value::relationship_key(value))).unwrap_or(false))
            });
            if !blank_key(&other_rows, other_column) && !self.selects_virtual_blank_member(table, column, filters) && !orphan_key {
                return false;
            }
        }
        true
    }

    /// Whether `table` has a virtual all-BLANK member for unmatched keys of an effective
    /// one-to-many relationship whose one side is this table (the member `TREATAS` and
    /// relationship propagation admit). Relationship modifiers can activate an inactive
    /// relationship or turn propagation off.
    pub(crate) fn has_virtual_blank_member(&self, table: usize, filters: &FilterContext) -> bool {
        self.model.relationships.iter().enumerate().any(|(index, relationship)| {
            self.effective_relationship_flow(filters, index, relationship).one_to_many
                && self.model.table_index(&relationship.to_table) == Some(table)
        })
    }

    /// Whether the filter context selects the table's virtual all-BLANK member for `column`: a
    /// direct filter on the column itself or on the one-side key column of an active relationship
    /// into the table admits BLANK, and that relationship really has unmatched fact rows. An
    /// unfiltered enumeration or a blank-admitting filter on an unrelated column does not select it.
    fn selects_virtual_blank_member(&self, table: usize, column: usize, filters: &FilterContext) -> bool {
        let blank_filter = |candidate: usize| {
            filters.filters.get(&(table, candidate)).is_some_and(|keys| keys.iter().any(|key| folded_key(key) == ScalarKey::Blank))
        };
        let key_selected = self.model.relationships.iter().enumerate().any(|(index, relationship)| {
            self.effective_relationship_flow(filters, index, relationship).one_to_many
                && self.model.table_index(&relationship.to_table) == Some(table)
                && self.model.column_index(table, &relationship.to_column).is_some_and(blank_filter)
        });
        let tuple_selected = self.model.tables.get(table).is_some_and(|model_table| {
            filters.tuples.contains_key(&table) && filters.matches_tuples(table, &vec![Scalar::Blank; model_table.columns.len()])
        });
        (blank_filter(column) || key_selected || tuple_selected) && self.has_unmatched_relationship_rows(table, filters)
    }

    /// Whether an active relationship into `table` (or a downstream relationship feeding it) has a
    /// fact row whose key matches no dimension row (a BLANK key or an absent key): only then does
    /// the virtual all-BLANK member actually group unmatched fact rows, directly or inherited
    /// through the downstream virtual BLANK members.
    fn has_unmatched_relationship_rows(&self, table: usize, filters: &FilterContext) -> bool {
        use std::sync::Arc;
        if !filters.relationships.is_empty() {
            // Modifiers can activate or disable relationships for this cell, so an unkeyed cache
            // would return another cell's answer.
            let mut visited = BTreeSet::new();
            return self.has_unmatched_relationship_chain(table, filters, &mut visited);
        }
        type Cache = Arc<std::sync::Mutex<BTreeMap<usize, bool>>>;
        let cache: Cache = self.memoized("unmatched_virtual_blank", || Arc::new(std::sync::Mutex::new(BTreeMap::new())), Arc::clone);
        if let Some(exists) = cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&table).copied() {
            return exists;
        }
        let mut visited = BTreeSet::new();
        let exists = self.has_unmatched_relationship_chain(table, filters, &mut visited);
        cache.lock().unwrap_or_else(|poison| poison.into_inner()).insert(table, exists);
        exists
    }

    /// [`Self::has_unmatched_relationship_rows`] walking downstream (many-side) relationships;
    /// `visited` stops bidirectional or cyclic relationship chains from recursing forever.
    fn has_unmatched_relationship_chain(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> bool {
        if !visited.insert(table) {
            return false;
        }
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            if !self.effective_relationship_flow(filters, index, relationship).one_to_many
                || self.model.table_index(&relationship.to_table) != Some(table)
            {
                continue;
            }
            let Some(from) = self.model.table_index(&relationship.from_table) else { continue };
            let (Some(from_column), Some(to_column)) =
                (self.model.column_index(from, &relationship.from_column), self.model.column_index(table, &relationship.to_column))
            else {
                continue;
            };
            let Some(dimension) = self.model.tables.get(table) else { continue };
            let domain: BTreeSet<ScalarKey> = dimension
                .rows
                .iter()
                .filter_map(|row| row.get(to_column))
                .map(crate::value::relationship_key)
                .filter(|key| !crate::value::is_nan_key(key))
                .collect();
            if let Some(fact) = self.model.tables.get(from) {
                let direct = fact.rows.iter().any(|row| match row.get(from_column) {
                    None => true,
                    Some(value) => {
                        let key = crate::value::relationship_key(value);
                        key == ScalarKey::Blank || (!crate::value::is_nan_key(&key) && !domain.contains(&key))
                    }
                });
                if direct {
                    return true;
                }
            }
            if self.has_unmatched_relationship_chain(from, filters, visited) {
                return true;
            }
        }
        false
    }

    /// The visible distinct values of a column for `VALUES`, `SELECTEDVALUE` and `HASONEVALUE`,
    /// including the dimension's selected virtual BLANK member when `include_virtual_blank` is
    /// set (`DISTINCT` excludes relationship-generated blanks).
    pub(crate) fn visible_column_values(&self, table: usize, column: usize, filters: &FilterContext, include_virtual_blank: bool) -> Vec<Scalar> {
        if let Some(values) = self.storage_distinct_values(table, column, filters, include_virtual_blank) {
            return values;
        }
        let (source, blank_passes) = self.table_with_blank(table, filters, &mut BTreeSet::new(), true);
        let mut values = source.column(column);
        if include_virtual_blank && blank_passes && self.selects_virtual_blank_member(table, column, filters) && !values.iter().any(Scalar::is_blank)
        {
            values.push(Scalar::Blank);
        }
        let mut seen = BTreeSet::new();
        values.retain(|value| seen.insert(crate::value::distinct_key(value)));
        values
    }

    /// The folded keys of every cell of one model column (a missing cell is BLANK), plus the
    /// virtual all-BLANK member when the table is a dimension with an active relationship, built
    /// once per evaluator.
    fn column_key_set(&self, table: usize, column: usize, filters: &FilterContext) -> std::sync::Arc<BTreeSet<ScalarKey>> {
        use std::sync::Arc;
        type KeySets = Arc<std::sync::Mutex<BTreeMap<(usize, usize, bool), Arc<BTreeSet<ScalarKey>>>>>;
        let cache: KeySets = self.memoized("column_key_sets", || Arc::new(std::sync::Mutex::new(BTreeMap::new())), Arc::clone);
        // The physical domain does not depend on relationship flow, so it stays cached even when
        // the cell carries CROSSFILTER/USERELATIONSHIP overrides; only virtual-BLANK membership
        // varies, and each of its two answers is cached separately.
        let with_virtual_blank = self.has_virtual_blank_member(table, filters);
        if let Some(set) = cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&(table, column, with_virtual_blank)).cloned() {
            return set;
        }
        let physical = cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&(table, column, false)).cloned();
        let physical = match physical {
            Some(set) => set,
            None => {
                let set: BTreeSet<ScalarKey> = match self.model.tables.get(table).filter(|model_table| column < model_table.columns.len()) {
                    Some(model_table) => {
                        model_table.rows.iter().map(|row| folded_key(&ScalarKey::from(&row.get(column).cloned().unwrap_or(Scalar::Blank)))).collect()
                    }
                    None => BTreeSet::new(),
                };
                let set = Arc::new(set);
                cache.lock().unwrap_or_else(|poison| poison.into_inner()).insert((table, column, false), Arc::clone(&set));
                set
            }
        };
        // A dimension with an effective relationship has the virtual all-BLANK member on every
        // column: `{BLANK}` on it selects a real value even when no physical row carries it.
        let set = if with_virtual_blank && !physical.contains(&ScalarKey::Blank) {
            let mut with_blank = (*physical).clone();
            with_blank.insert(ScalarKey::Blank);
            Arc::new(with_blank)
        } else {
            physical
        };
        cache.lock().unwrap_or_else(|poison| poison.into_inner()).insert((table, column, with_virtual_blank), Arc::clone(&set));
        set
    }

    pub(crate) fn column_value(&self, table: usize, column: usize, ctx: &mut Context) -> Result<Scalar, EvalError> {
        // Resolve from the innermost frame outward: a newer mixed-origin frame must win over an
        // older single-lineage frame, so each frame's lineage and recorded origins are checked
        // together instead of searching all frames for a lineage first.
        for frame in ctx.rows.iter().rev() {
            if let Some(value) = frame.get_in(table, column).cloned() {
                return Ok(value);
            }
            if frame.lineage == Some(table)
                && let Some(value) = frame.get(column).cloned()
            {
                return Ok(value);
            }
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
            if frame.unavailable_columns.iter().any(|column| column.eq_ignore_ascii_case(name)) {
                return Err(EvalError::new(format!("visual calculation cannot supply computed column `[{name}]` for the selected axis row")));
            }
            if let Some(table) = frame.lineage
                && let Some(column) = self.model.column_index(table, name)
                && let Some(value) = frame.get(column)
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
        self.filtered_rows_inner(table, filters, visited, true).map(|filtered| filtered.rows)
    }

    /// One storage-filtered table: its row ids and whether its virtual all-BLANK row passes the
    /// filters. Returning both together avoids a second walk of the same downstream chain.
    /// `apply_local` is false when the table's rows only feed relationship propagation: a local
    /// restriction narrows the table's own rows and must not reach related tables.
    fn filtered_rows_inner(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>, apply_local: bool) -> Option<FilteredRows> {
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        if !visited.insert(table) {
            return Some(FilteredRows { rows: Vec::new(), blank_passes: false });
        }
        let filtered = self.collect_filtered_rows(storage, table_storage, table, filters, visited, apply_local);
        visited.remove(&table);
        filtered
    }

    /// Applies direct filters and relationship propagation to `table`. Split out of
    /// [`Self::filtered_rows_inner`] so the `visited` bookkeeping happens on every exit.
    fn collect_filtered_rows(
        &self,
        storage: &ModelStorage,
        table_storage: &TableStorage,
        table: usize,
        filters: &FilterContext,
        visited: &mut BTreeSet<usize>,
        apply_local: bool,
    ) -> Option<FilteredRows> {
        // Tuple filters are not expressible as per-column scans, so the row path applies them.
        if filters.tuples.contains_key(&table) {
            return None;
        }
        let column_count = self.model.tables.get(table).map_or(0, |model_table| model_table.columns.len());
        let mut rows: Option<Vec<usize>> = None;
        let mut blank_passes = true;
        for ((filter_table, column), keys) in &filters.filters {
            if *filter_table != table {
                continue;
            }
            // The scan path ignores a filter on a column the table does not have; storage cannot
            // express that, so hand the call back.
            if *column >= column_count {
                return None;
            }
            if !filters.matches(table, *column, &Scalar::Blank) {
                blank_passes = false;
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
        if apply_local {
            for ((filter_table, column), keys) in &filters.local_filters {
                if *filter_table != table {
                    continue;
                }
                if *column >= column_count {
                    return None;
                }
                if !filters.matches_local(table, *column, &Scalar::Blank) {
                    blank_passes = false;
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
            let other_filtered = self.filtered_rows_inner(other, filters, visited, false)?;
            self.bump(|counters| &counters.relationship_lookups);
            // Relationship identity: numbers compare by value across variants and text folds, the
            // same key the join itself uses, so an `Integer(2)` fact key finds a `Decimal(2.0)`
            // member and an exact large integer stays distinct.
            let keys: BTreeSet<ScalarKey> = other_filtered
                .rows
                .iter()
                .filter_map(|row| storage.value(other, other_column, *row))
                .map(|value| relationship_key(&value))
                .filter(|key| !crate::value::is_nan_key(key))
                .collect();
            // The BLANK member is the virtual member of the unmatched fact rows, but only while the
            // filter flows from the one side to the many side; reverse propagation keeps members by
            // selected membership. It is selected when a filtered physical BLANK-key row survives
            // or when the virtual all-BLANK related row passes the filters; reverse propagation
            // keeps the virtual row only while its own key is selected.
            let many_side = relationship.from_table == table;
            let blank_member = many_side && (keys.contains(&ScalarKey::Blank) || other_filtered.blank_passes);
            if many_side {
                if !blank_member {
                    blank_passes = false;
                }
            } else {
                let domain: BTreeSet<ScalarKey> = (0..storage.table(table).map_or(0, TableStorage::row_count))
                    .filter_map(|row| storage.value(table, self_column, row))
                    .map(|value| relationship_key(&value))
                    .filter(|key| !crate::value::is_nan_key(key))
                    .collect();
                let orphan_selected = keys.iter().any(|key| !domain.contains(key));
                if !keys.contains(&ScalarKey::Blank) && !orphan_selected {
                    blank_passes = false;
                }
            }
            // Every key the related table holds tells an orphan from a filtered-out member.
            let related_keys: BTreeSet<ScalarKey> = if blank_member {
                (0..storage.table(other).map_or(0, TableStorage::row_count))
                    .filter_map(|row| storage.value(other, other_column, row))
                    .map(|value| relationship_key(&value))
                    .filter(|key| !crate::value::is_nan_key(key))
                    .collect()
            } else {
                BTreeSet::new()
            };
            let mut retained = Vec::with_capacity(rows.len());
            for row in rows {
                let Some(value) = storage.value(table, self_column, row) else { continue };
                let key = relationship_key(&value);
                // A NaN serial has no ordering and never joins, so it is never a matching key.
                if crate::value::is_nan_key(&key) {
                    continue;
                }
                let kept = if many_side {
                    if blank_member {
                        key == ScalarKey::Blank || !related_keys.contains(&key) || keys.contains(&key)
                    } else {
                        // Without the BLANK member, a BLANK foreign key has no one-side row to join.
                        key != ScalarKey::Blank && keys.contains(&key)
                    }
                } else {
                    keys.contains(&key)
                };
                if kept {
                    retained.push(row);
                }
            }
            rows = retained;
        }
        Some(FilteredRows { rows, blank_passes })
    }

    pub(crate) fn table(&self, table: usize, filters: &FilterContext) -> TableValue {
        self.table_with_blank(table, filters, &mut BTreeSet::new(), true).0
    }

    fn table_with_blank(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>, apply_local: bool) -> (TableValue, bool) {
        let Some(model_table) = self.model.tables.get(table) else {
            return (TableValue::new(Vec::new(), Vec::new()), false);
        };
        // Row ids keep the filtered set in storage hands; rows are only materialized here because
        // this method's contract is a row slice.
        if let Some(storage) = self.substrate()
            && let Some(filtered) = self.filtered_rows_inner(table, filters, visited, apply_local)
        {
            let rows: Vec<Vec<Scalar>> = filtered
                .rows
                .iter()
                .map(|row| (0..model_table.columns.len()).map(|column| storage.value(table, column, *row).unwrap_or(Scalar::Blank)).collect())
                .collect();
            self.note_rows(filtered.rows.len());
            return (
                TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), rows)
                    .with_lineage(table),
                filtered.blank_passes,
            );
        }
        // A relationship chain can lead back to a table already being filtered (bidirectional
        // pairs, or a cycle of single-direction relationships). Stop at the cycle: the direct
        // filters on the other table still apply to it, but re-entering here adds nothing.
        if !visited.insert(table) {
            return (
                TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), Vec::new())
                    .with_lineage(table),
                false,
            );
        }
        let columns = model_table.columns.len();
        let mut blank_passes = true;
        for (filtered, column) in filters.filters.keys() {
            if *filtered == table && *column < columns && !filters.matches(table, *column, &Scalar::Blank) {
                blank_passes = false;
                break;
            }
        }
        if apply_local && blank_passes {
            for (filtered, column) in filters.local_filters.keys() {
                if *filtered == table && *column < columns && !filters.matches_local(table, *column, &Scalar::Blank) {
                    blank_passes = false;
                    break;
                }
            }
        }
        if blank_passes {
            let blank_row = vec![Scalar::Blank; columns];
            blank_passes = filters.matches_tuples(table, &blank_row);
        }
        let mut rows: Vec<Vec<Scalar>> = model_table
            .rows
            .iter()
            // A caller-built row can be shorter than the declared columns. Pad it first, so the
            // filter and every later column read see the missing cells as BLANK — the storage
            // path and the integrity check already treat them that way.
            .map(|row| {
                let mut padded = row.clone();
                if padded.len() < model_table.columns.len() {
                    padded.resize(model_table.columns.len(), Scalar::Blank);
                }
                padded
            })
            .filter(|row| {
                model_table.columns.iter().enumerate().all(|(column, _)| {
                    row.get(column)
                        .is_none_or(|value| filters.matches(table, column, value) && (!apply_local || filters.matches_local(table, column, value)))
                }) && filters.matches_tuples(table, row)
            })
            .collect();

        // Propagate filters across active relationships: a filtered related table restricts this
        // table to rows whose key appears in the related table. Only tables that are actually
        // filtered can restrict this one, and a table already on the current propagation path is
        // skipped.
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
            // Recurse when the related table is filtered directly or through a further
            // relationship; the visited set keeps cycles bounded. Seed the reachability probe
            // with the current path so a bidirectional link cannot treat this table's own filter
            // as a filter on the related table (that would drop orphan keys).
            let mut probe = visited.clone();
            if visited.contains(&other) || !self.table_has_filter(other, filters, &mut probe) {
                continue;
            }
            let (Some(self_col), Some(other_col)) = (self.model.column_index(table, self_column), self.model.column_index(other, other_column))
            else {
                continue;
            };
            let (other_rows, other_blank) = self.table_with_blank(other, filters, visited, false);
            // Relationship identity, the same key the join itself uses.
            let keys: BTreeSet<ScalarKey> = other_rows
                .rows
                .iter()
                .filter_map(|row| row.get(other_col))
                .map(relationship_key)
                .filter(|key| !crate::value::is_nan_key(key))
                .collect();
            // The related BLANK member is the virtual member of the unmatched fact rows only while
            // the filter flows from the one side to the many side; reverse propagation keeps the
            // members the filter selected. It is selected when a filtered physical BLANK-key row
            // survives or when the virtual all-BLANK related row passes the filters; reverse
            // propagation keeps the virtual row only while its own key is selected.
            let many_side = from == table;
            let blank_member = many_side && (keys.contains(&ScalarKey::Blank) || other_blank);
            if many_side {
                if !blank_member {
                    blank_passes = false;
                }
            } else {
                let domain: BTreeSet<ScalarKey> = model_table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(self_col))
                    .map(relationship_key)
                    .filter(|key| !crate::value::is_nan_key(key))
                    .collect();
                let orphan_selected = keys.iter().any(|key| !domain.contains(key));
                if !keys.contains(&ScalarKey::Blank) && !orphan_selected {
                    blank_passes = false;
                }
            }
            let related_keys: BTreeSet<ScalarKey> = if blank_member {
                self.model
                    .tables
                    .get(other)
                    .map(|table| {
                        table
                            .rows
                            .iter()
                            .filter_map(|row| row.get(other_col))
                            .map(relationship_key)
                            .filter(|key| !crate::value::is_nan_key(key))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };
            rows.retain(|row| {
                let Some(value) = row.get(self_col) else { return false };
                let key = relationship_key(value);
                // A NaN serial has no ordering and never joins, so it is never a matching key.
                if crate::value::is_nan_key(&key) {
                    return false;
                }
                if many_side {
                    if blank_member {
                        key == ScalarKey::Blank || !related_keys.contains(&key) || keys.contains(&key)
                    } else {
                        // A BLANK foreign key never joins, so it is never in the related key set.
                        key != ScalarKey::Blank && keys.contains(&key)
                    }
                } else {
                    keys.contains(&key)
                }
            });
        }

        visited.remove(&table);
        (
            TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), rows).with_lineage(table),
            blank_passes,
        )
    }

    /// Whether `table`, or any table reachable from it over active relationships, has a filter.
    /// This lets filters propagate across several hops (`Sales -> Products -> Category`).
    fn table_has_filter(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> bool {
        if !visited.insert(table) {
            return false;
        }
        if filters.filters.keys().any(|(filtered, _)| *filtered == table) || filters.tuples.contains_key(&table) {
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

    /// Evaluates a table expression and returns the filter context that produced its result when
    /// the expression is a `CALCULATETABLE` (whose filter modifiers may remove unrelated filters).
    pub(crate) fn eval_table_with_selection(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<(TableValue, FilterContext), EvalError> {
        if let BoundExpr::Call { spec, args } = expr
            && spec.name.eq_ignore_ascii_case("CALCULATETABLE")
        {
            // A `CALCULATETABLE` chain recurses through this branch without passing `eval_table`,
            // so count each wrapper in the shared depth budget too.
            if ctx.depth >= MAX_EVAL_DEPTH {
                return Err(EvalError::new(format!("evaluation is nested too deeply (limit {MAX_EVAL_DEPTH})")));
            }
            ctx.depth += 1;
            let result = self.eval_calculatetable(args, ctx);
            ctx.depth -= 1;
            return result;
        }
        // The selection is the outer window snapshot when one exists, not the context-transitioned
        // filters the table was evaluated under: an inferred window relation must keep the caller's
        // selection, with only an explicit `CALCULATETABLE`'s modifiers applied to it.
        let selection = ctx.window_filters.as_deref().cloned().unwrap_or_else(|| ctx.filters.clone());
        Ok((self.eval_table(expr, ctx)?, selection))
    }

    fn eval_calculatetable(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<(TableValue, FilterContext), EvalError> {
        let selection = ctx.window_filters.as_deref().cloned().or_else(|| ctx.has_transition_frame().then(|| ctx.filters.clone()));
        let (removal_ops, filter_ops) = self.calculate_filter_ops(&args[1..], ctx)?;
        let (transitioned, transitioned_replaced) = self.transitioned_filters_with_replacements(ctx);
        let filters = self.apply_calculate_ops(&removal_ops, &filter_ops, transitioned, true, transitioned_replaced)?;
        let window_filters = match selection {
            Some(selection) => Some(Rc::new(self.apply_calculate_ops(&removal_ops, &filter_ops, selection, false, BTreeSet::new())?)),
            None => None,
        };
        let mut inner = Context {
            filters: filters.clone(),
            rows: Vec::new(),
            vars: ctx.vars.clone(),
            grouping_scope: ctx.grouping_scope.clone(),
            window_filters,
            depth: ctx.depth,
        };
        let (table, produced) = self.eval_table_with_selection(&args[0], &mut inner)?;
        Ok((table, produced))
    }

    pub(crate) fn eval_table(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<TableValue, EvalError> {
        // Table expressions recurse through the same stack as scalar ones — a `FILTER` predicate
        // can reference a measure that itself iterates — so they share the depth budget.
        if ctx.depth >= MAX_EVAL_DEPTH {
            return Err(EvalError::new(format!("evaluation is nested too deeply (limit {MAX_EVAL_DEPTH})")));
        }
        ctx.depth += 1;
        let result = self.eval_table_inner(expr, ctx);
        ctx.depth -= 1;
        result
    }

    fn eval_table_inner(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<TableValue, EvalError> {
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
                let selection = ctx.window_filters.as_deref().cloned().or_else(|| ctx.has_transition_frame().then(|| ctx.filters.clone()));
                let (removal_ops, filter_ops) = self.calculate_filter_ops(&args[1..], ctx)?;
                let (transitioned, transitioned_replaced) = self.transitioned_filters_with_replacements(ctx);
                let filters = self.apply_calculate_ops(&removal_ops, &filter_ops, transitioned, true, transitioned_replaced)?;
                // Explicit filters apply to the inferred window relation as well as to the
                // effective context; the row's transitioned filters are not part of the selection.
                let window_filters = match selection {
                    Some(selection) => Some(Rc::new(self.apply_calculate_ops(&removal_ops, &filter_ops, selection, false, BTreeSet::new())?)),
                    None => None,
                };
                let mut inner = Context {
                    filters,
                    rows: Vec::new(),
                    vars: ctx.vars.clone(),
                    grouping_scope: ctx.grouping_scope.clone(),
                    window_filters,
                    depth: ctx.depth,
                };
                return self.eval(&args[0], &mut inner);
            }
            "CALCULATETABLE" => return Err(EvalError::new("CALCULATETABLE returns a table and cannot be used as a scalar")),
            "FILTER" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
                let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
                let mut rows = Vec::new();
                for (position, row) in table.rows.iter().enumerate() {
                    ctx.rows.push(frame_for_index(self, &table, row, position));
                    let keep =
                        self.eval(predicate, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("FILTER predicate is not Boolean")));
                    ctx.rows.pop();
                    if keep? {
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
                // `SELECTEDVALUE(column, alternate)` is `IF(HASONEVALUE(column), VALUES(column),
                // alternate)`: the answer is the single value visible in the filter context, not
                // the scalar a direct filter or row frame happens to expose.
                let argument = args.first().ok_or_else(|| EvalError::new("SELECTEDVALUE needs a column"))?;
                // An unqualified name carried by any active frame is that frame's column (a
                // derived name shadows a unique model namesake); search innermost-first so an
                // inner frame without the name does not hide an outer derived value.
                let mut frame_model_column = None;
                if let BoundExpr::UnqualifiedColumn { name } = argument {
                    for frame in ctx.rows.iter().rev() {
                        if frame.unavailable_columns.iter().any(|candidate| candidate.eq_ignore_ascii_case(name)) {
                            return Err(EvalError::new(format!(
                                "visual calculation cannot supply computed column `[{name}]` for the selected axis row"
                            )));
                        }
                        let Some(position) = frame.names.iter().rposition(|candidate| candidate.eq_ignore_ascii_case(name)) else {
                            continue;
                        };
                        if let Some(origin) = frame.model_columns.get(position).copied().flatten() {
                            frame_model_column = Some(origin);
                        } else if let Some(value) = frame.values.get(position) {
                            if !value.is_blank() {
                                return Ok(value.clone());
                            }
                            return match args.get(1) {
                                Some(alternative) => self.eval(alternative, ctx),
                                None => Ok(Scalar::Blank),
                            };
                        }
                        break;
                    }
                }
                // The binder defers an unqualified column to the row context, but the frame still
                // names the model column it is: the visible values of that column decide the
                // answer, not the frame's own scalar.
                let resolved = frame_model_column.or_else(|| self.resolve_column(argument)).or_else(|| {
                    let BoundExpr::UnqualifiedColumn { name } = argument else { return None };
                    let frame = ctx.rows.last()?;
                    let table = frame.lineage?;
                    let column = self.model.column_index(table, name)?;
                    Some((table, column))
                });
                if let Some((table, column)) = resolved {
                    let values = self.visible_column_values(table, column, &ctx.filters, true);
                    let distinct: BTreeSet<ScalarKey> = values.iter().map(distinct_key).collect();
                    if distinct.len() == 1 {
                        return Ok(values.into_iter().next().unwrap_or(Scalar::Blank));
                    }
                    return match args.get(1) {
                        Some(alternative) => self.eval(alternative, ctx),
                        None => Ok(Scalar::Blank),
                    };
                }
                let value = self.eval(argument, ctx);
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

    /// Effective model origins of a table's columns: its recorded origins, or for a lineage table
    /// with no recorded origins, its model columns matched by name. An appended column in a table
    /// that records origins has `None` and stays derived.
    fn resolved_origins(&self, table: &TableValue) -> Vec<Option<(usize, usize)>> {
        let recorded = table.origins.iter().any(Option::is_some);
        (0..table.columns.len())
            .map(|position| {
                table.column_origin(position).or_else(|| {
                    if recorded {
                        return None;
                    }
                    let lineage = table.lineage?;
                    let column = table.columns.get(position)?;
                    self.model.column_index(lineage, &column.name).map(|index| (lineage, index))
                })
            })
            .collect()
    }

    /// `UNION`: keeps only column origins every operand agrees on, and carries each input row's
    /// effective filter-removal provenance into the result.
    fn union_tables(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        let tables = args.iter().map(|arg| self.eval_table(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
        let Some(first) = tables.first() else { return Ok(TableValue::new(Vec::new(), Vec::new())) };
        let columns = first.columns.clone();
        let resolved: Vec<Vec<Option<(usize, usize)>>> = tables.iter().map(|table| self.resolved_origins(table)).collect();
        let origins: Vec<Option<(usize, usize)>> = (0..columns.len())
            .map(|position| {
                let origin = resolved.first().and_then(|origins| origins.get(position).copied().flatten());
                (origin.is_some() && resolved.iter().all(|origins| origins.get(position).copied().flatten() == origin)).then_some(origin).flatten()
            })
            .collect();
        let lineage =
            first.lineage.filter(|lineage| origins.iter().any(Option::is_some) && tables.iter().all(|table| table.lineage == Some(*lineage)));
        let any_unavailable = tables.iter().any(|table| !table.row_unavailable.is_empty());
        // Operands that share one source axis keep their positions, so a later visual calculation
        // still tells duplicate axis rows apart.
        let shared_axis = tables.iter().find_map(|table| table.row_position_axis);
        let shared_positions = shared_axis.is_some_and(|(_, rows)| rows > 0)
            && tables.iter().all(|table| table.row_positions.is_some() && table.row_position_axis == shared_axis);
        let mut rows = Vec::new();
        let mut row_unavailable = Vec::new();
        let mut row_cleared = Vec::new();
        let mut union_cleared = Vec::new();
        let mut union_positions: Vec<usize> = Vec::new();
        for table in &tables {
            for (position, row) in table.rows.iter().enumerate() {
                rows.push(row.clone());
                if any_unavailable {
                    row_unavailable.push(table.unavailable_in_row(position).to_vec());
                }
                if shared_positions
                    && let Some(positions) = table.row_positions.as_ref()
                    && let Some(source) = positions.get(position)
                {
                    union_positions.push(*source);
                }
                let cleared = table
                    .row_cleared_filters
                    .as_ref()
                    .and_then(|lists| lists.get(position))
                    .cloned()
                    .unwrap_or_else(|| table.cleared_filters.clone());
                for pair in &cleared {
                    if !union_cleared.contains(pair) {
                        union_cleared.push(*pair);
                    }
                }
                row_cleared.push(cleared);
            }
        }
        let same_for_all = row_cleared.first().is_none_or(|first| row_cleared.iter().all(|cleared| cleared == first));
        let (cleared, per_row) =
            if same_for_all { (row_cleared.first().cloned().unwrap_or_default(), None) } else { (union_cleared, Some(row_cleared)) };
        let mut result = TableValue::new(columns, rows).with_lineage_if(lineage).with_column_origins(origins).with_cleared_filters(cleared);
        if let Some(cleared) = per_row {
            result = result.with_row_cleared_filters(cleared);
        }
        if any_unavailable {
            result = result.with_row_unavailable(row_unavailable);
        }
        if shared_positions && let Some((fingerprint, axis_rows)) = shared_axis {
            result = result.with_row_positions(union_positions, fingerprint, axis_rows);
        }
        Ok(result)
    }

    /// `INTERSECT`/`EXCEPT`: retains left rows whose key is present (or absent), preserving the
    /// left table's schema identity and projecting per-row removal provenance.
    fn set_operation_table(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        let left = self.eval_table(args.first().ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
        let right = self.eval_table(args.get(1).ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
        if left.columns.len() != right.columns.len() {
            return Err(EvalError::new(format!("{name} needs two tables with the same number of columns")));
        }
        let row_key = |row: &[Scalar]| -> Vec<ScalarKey> {
            row.iter()
                .map(|value| match ScalarKey::from(value) {
                    ScalarKey::String(text) => ScalarKey::String(text.to_lowercase()),
                    key => key,
                })
                .collect()
        };
        let right_keys: BTreeSet<Vec<ScalarKey>> = right.rows.iter().map(|row| row_key(row)).collect();
        let keep = name.eq_ignore_ascii_case("INTERSECT");
        let lineage = left.lineage;
        let origins = left.origins.clone();
        let cleared = left.cleared_filters.clone();
        let row_cleared = left.row_cleared_filters.clone();
        let row_positions = left.row_positions.clone();
        let row_position_axis = left.row_position_axis;
        let row_unavailable = left.row_unavailable.clone();
        let columns = left.columns;
        let mut rows = Vec::new();
        let mut selected_positions = Vec::new();
        for (position, row) in left.rows.into_iter().enumerate() {
            let key = row_key(&row);
            if right_keys.contains(&key) == keep {
                rows.push(row);
                selected_positions.push(position);
            }
        }
        let mut result = TableValue::new(columns, rows).with_lineage_if(lineage).with_column_origins(origins).with_cleared_filters(cleared);
        if let Some(cleared) = row_cleared.as_ref() {
            result = result
                .with_row_cleared_filters(selected_positions.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect());
        }
        if let (Some(positions), Some((axis_fingerprint, axis_rows))) = (row_positions, row_position_axis) {
            let projected = selected_positions.iter().filter_map(|&position| positions.get(position).copied()).collect();
            result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
        }
        if !row_unavailable.is_empty() {
            result = result.with_row_unavailable(
                selected_positions.iter().map(|&position| row_unavailable.get(position).cloned().unwrap_or_default()).collect(),
            );
        }
        Ok(result)
    }

    /// `CROSSJOIN`: evaluates every operand once so a later empty operand yields an empty product,
    /// validates model-column identity across the combined schema, and folds the rows under the
    /// byte budget (there is no separate row ceiling).
    fn crossjoin(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        if args.is_empty() {
            return Ok(TableValue::new(Vec::new(), Vec::new()));
        }
        let evaluated = args.iter().map(|arg| self.eval_table(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
        let mut columns: Vec<TableColumn> = Vec::new();
        let mut result_origins: Vec<Option<(usize, usize)>> = Vec::new();
        let mut cleared: Vec<(usize, usize)> = Vec::new();
        for table in &evaluated {
            for pair in &table.cleared_filters {
                if !cleared.contains(pair) {
                    cleared.push(*pair);
                }
            }
        }
        for table in &evaluated {
            let right_origins = self.resolved_origins(table);
            // Only the same model column appearing twice is ambiguous; distinct model columns may
            // share a bare name (Sales[ProductKey] and Product[ProductKey]). Anonymous columns are
            // still ambiguous when they share a name.
            for (right_position, column) in table.columns.iter().enumerate() {
                let right_origin = right_origins.get(right_position).copied().flatten();
                for (left_position, existing) in columns.iter().enumerate() {
                    let left_origin = result_origins.get(left_position).copied().flatten();
                    let duplicate = match (left_origin, right_origin) {
                        (Some(left_origin), Some(right_origin)) => left_origin == right_origin,
                        (None, None) => existing.name.eq_ignore_ascii_case(&column.name),
                        _ => false,
                    };
                    if duplicate {
                        return Err(EvalError::new(format!("CROSSJOIN cannot join two inputs with the column `{}`", column.name)));
                    }
                }
            }
            columns.extend(table.columns.iter().cloned());
            result_origins.extend(right_origins);
        }
        if evaluated.iter().any(|table| table.rows.is_empty()) {
            return Ok(TableValue::new(columns, Vec::new()).with_column_origins(result_origins).with_cleared_filters(cleared));
        }
        let per_row_cleared = evaluated.iter().any(|table| table.row_cleared_filters.is_some());
        let mut tables = evaluated.into_iter();
        let Some(first) = tables.next() else {
            return Ok(TableValue::new(columns, Vec::new()).with_column_origins(result_origins));
        };
        let mut left_rows = first.rows;
        let left_cleared = first.cleared_filters;
        let mut left_row_cleared = first.row_cleared_filters;
        let mut left_row_unavailable = first.row_unavailable;
        let mut left_width = first.columns.len();
        // The Cartesian product folds over every input, not only the first two: each step keeps
        // the previous argument order and multiplies the current rows.
        for right in tables {
            // The byte budget is checked before rows are allocated: a million rows carrying large
            // cells would otherwise clone tens of gigabytes of text. It also counts each product
            // row's header, so the budget alone bounds the step whatever the cell sizes.
            let left_bytes: usize = left_rows.iter().map(|row| row_bytes(row)).sum();
            let right_bytes: usize = right.rows.iter().map(|row| row_bytes(row)).sum();
            let product_rows = left_rows.len().saturating_mul(right.rows.len());
            let bytes = left_rows
                .len()
                .saturating_mul(right_bytes)
                .saturating_add(right.rows.len().saturating_mul(left_bytes))
                .saturating_add(product_rows.saturating_mul(CROSSJOIN_ROW_OVERHEAD));
            if bytes > MAX_CROSSJOIN_BYTES {
                return Err(EvalError::new("CROSSJOIN result is too large to materialize"));
            }
            let mut rows = Vec::with_capacity(product_rows);
            let mut next_row_cleared = per_row_cleared.then(|| Vec::with_capacity(product_rows));
            let mut next_row_unavailable =
                (!left_row_unavailable.is_empty() || !right.row_unavailable.is_empty()).then(|| Vec::with_capacity(product_rows));
            for (left_index, left_row) in left_rows.iter().enumerate() {
                let left_provenance =
                    left_row_cleared.as_ref().and_then(|lists| lists.get(left_index)).cloned().unwrap_or_else(|| left_cleared.clone());
                for (right_index, right_row) in right.rows.iter().enumerate() {
                    let mut row = left_row.clone();
                    row.extend(right_row.clone());
                    rows.push(row);
                    if let Some(out) = &mut next_row_unavailable {
                        let mut combined = left_row_unavailable.get(left_index).cloned().unwrap_or_default();
                        if !right.row_unavailable.is_empty() {
                            combined.extend(right.unavailable_in_row(right_index).iter().map(|column| column + left_width));
                        }
                        out.push(combined);
                    }
                    if let Some(out) = &mut next_row_cleared {
                        let mut combined = left_provenance.clone();
                        let right_provenance = right
                            .row_cleared_filters
                            .as_ref()
                            .and_then(|lists| lists.get(right_index))
                            .cloned()
                            .unwrap_or_else(|| right.cleared_filters.clone());
                        for pair in right_provenance {
                            if !combined.contains(&pair) {
                                combined.push(pair);
                            }
                        }
                        out.push(combined);
                    }
                }
            }
            left_rows = rows;
            left_row_cleared = next_row_cleared;
            if let Some(unavailable) = next_row_unavailable {
                left_row_unavailable = unavailable;
            }
            left_width += right.columns.len();
        }
        let result = TableValue::new(columns, left_rows).with_column_origins(result_origins).with_cleared_filters(cleared);
        let result = if let Some(cleared) = left_row_cleared { result.with_row_cleared_filters(cleared) } else { result };
        Ok(if left_row_unavailable.iter().any(|row| !row.is_empty()) { result.with_row_unavailable(left_row_unavailable) } else { result })
    }

    /// Evaluates `FILTER(table, predicate)`, preserving the source lineage, column origins, and
    /// row-position axis of the input table.
    fn call_filter_table(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
        let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
        let fingerprint = support::table_fingerprint(&table.rows);
        let metadata = table.row_positions.clone().zip(table.row_position_axis);
        let mut rows = Vec::new();
        let mut selected = Vec::new();
        for (position, row) in table.rows.iter().enumerate() {
            ctx.rows.push(frame_for_at(self, &table, row, position, fingerprint));
            let keep = self.eval(predicate, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("FILTER predicate is not Boolean")));
            ctx.rows.pop();
            if keep? {
                rows.push(row.clone());
                selected.push(position);
            }
        }
        let row_unavailable = if table.row_unavailable.is_empty() {
            None
        } else {
            Some(selected.iter().map(|&position| table.unavailable_in_row(position).to_vec()).collect::<Vec<_>>())
        };
        // Keep the source lineage and its column origins: CALCULATE table filters and
        // downstream iterators need to map each output column back to its model column.
        let mut result = TableValue::new(table.columns, rows)
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins)
            .with_cleared_filters(table.cleared_filters.iter().copied());
        if let Some(cleared) = table.row_cleared_filters.as_ref() {
            result = result
                .with_row_cleared_filters(selected.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect::<Vec<_>>());
        }
        if let Some((positions, (axis_fingerprint, axis_rows))) = metadata {
            let projected = selected.iter().filter_map(|position| positions.get(*position).copied()).collect();
            result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
        }
        if let Some(row_unavailable) = row_unavailable {
            result = result.with_row_unavailable(row_unavailable);
        }
        Ok(result)
    }

    // The table dispatcher is a flat switch over the catalog families; each branch delegates its
    // semantics to a helper rather than nesting further decisions here.
    fn call_table(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        match name.to_ascii_uppercase().as_str() {
            "FILTER" => self.call_filter_table(args, ctx),
            "CALCULATETABLE" => Ok(self.eval_calculatetable(args, ctx)?.0),
            "RELATEDTABLE" => {
                let argument = args.first().ok_or_else(|| EvalError::new("RELATEDTABLE needs a table"))?;
                // A plain model table over a row context needs no materialized source table: the
                // index gives the matching row ids directly.
                if let BoundExpr::Table(lineage) = argument
                    && let Some(frame) = ctx.rows.last()
                    && let Some(frame_table) = frame.lineage
                    && let Some(rows) = self.related_table_via_index(*lineage, frame_table, frame, &ctx.filters)
                {
                    let columns = self
                        .model
                        .tables
                        .get(*lineage)
                        .map(|table| table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect())
                        .unwrap_or_default();
                    return Ok(TableValue::new(columns, rows).with_lineage(*lineage));
                }
                // `RELATEDTABLE` is the no-modifier form of `CALCULATETABLE`: without a row frame
                // it returns the table in the current filter context instead of demanding a frame.
                if ctx.rows.last().is_none() {
                    return self.eval_table(argument, ctx);
                }
                let table = self.eval_table(argument, ctx)?;
                let Some(frame) = ctx.rows.last() else {
                    return Err(EvalError::new("RELATEDTABLE needs a row context"));
                };
                let Some(frame_table) = frame.lineage else {
                    return Err(EvalError::new("RELATEDTABLE needs a row context over a model table"));
                };
                let Some(lineage) = table.lineage else {
                    return Err(EvalError::new("RELATEDTABLE needs a model table"));
                };
                for (index, relationship) in self.model.relationships.iter().enumerate() {
                    // Lookups follow the selected relationship for the table pair even when a
                    // nested `CROSSFILTER` stopped its filtering; without a selection the
                    // model-active links apply.
                    if !self.lookup_relationship_allowed(&ctx.filters, frame_table, lineage, index) {
                        continue;
                    }
                    let from = self.model.table_index(&relationship.from_table);
                    let to = self.model.table_index(&relationship.to_table);
                    // Many-to-one (`Sales` row -> `Products`) and one-to-many (`Products` row ->
                    // `Sales`) both use RELATEDTABLE, so either end can be the current frame.
                    let (key_column, row_column) = if from == Some(frame_table) && to == Some(lineage) {
                        (&relationship.from_column, &relationship.to_column)
                    } else if to == Some(frame_table) && from == Some(lineage) {
                        (&relationship.to_column, &relationship.from_column)
                    } else {
                        continue;
                    };
                    let key_col = self.model.column_index(frame_table, key_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                    let row_col = self.model.column_index(lineage, row_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                    let key = frame.get(key_col).cloned().ok_or_else(|| EvalError::new("row is out of range"))?;
                    // The row scan uses the same relationship identity as the index: text folds to
                    // the model collation and numeric variants share a key, so a model without a
                    // faithful storage substrate answers the same rows.
                    let lookup = relationship_key(&key);
                    // A NaN key has no ordering and never joins, so it is never a matching key.
                    let rows = table
                        .rows
                        .iter()
                        .filter(|row| {
                            row.get(row_col).is_some_and(|value| {
                                let key = relationship_key(value);
                                !crate::value::is_nan_key(&key) && key == lookup
                            })
                        })
                        .cloned()
                        .collect();
                    return Ok(TableValue::new(table.columns, rows).with_lineage(lineage));
                }
                Err(EvalError::new("no active relationship for RELATEDTABLE"))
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
                        filters.remove_column(*table, *column);
                        let source = self.table(*table, &filters);
                        let column_name = source.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default();
                        let rows =
                            source.column(*column).into_iter().map(|value| vec![value]).filter(|row| !drop_blanks || !row[0].is_blank()).collect();
                        Ok(TableValue::new(vec![TableColumn { name: column_name }], rows)
                            .distinct_rows()
                            .with_lineage(*table)
                            .with_cleared_filters([(*table, *column)]))
                    }
                    BoundExpr::Table(table) => {
                        filters.remove_table(*table);
                        // ALLNOBLANKROW drops the blank row a relationship adds; this model stores
                        // real rows only, so both return every row of the table.
                        let cleared: Vec<(usize, usize)> = (0..self.model.tables.get(*table).map_or(0, |model_table| model_table.columns.len()))
                            .map(|column| (*table, column))
                            .collect();
                        Ok(self.table(*table, &filters).with_cleared_filters(cleared))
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
                filters.keep_columns(*table, &keep);
                let cleared: Vec<(usize, usize)> = (0..self.model.tables.get(*table).map_or(0, |model_table| model_table.columns.len()))
                    .filter(|column| !keep.contains(column))
                    .map(|column| (*table, column))
                    .collect();
                Ok(self.table(*table, &filters).with_cleared_filters(cleared))
            }
            "VALUES" | "DISTINCT" => {
                let arg = args.first().ok_or_else(|| EvalError::new("VALUES needs a table or column"))?;
                let include_virtual_blank = name.eq_ignore_ascii_case("VALUES");
                if let BoundExpr::Column { table, column } = arg {
                    if let Some(values) = self.storage_distinct_values(*table, *column, &ctx.filters, include_virtual_blank) {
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
                    let (source, blank_passes) = self.table_with_blank(*table, &ctx.filters, &mut BTreeSet::new(), true);
                    let name = source.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default();
                    let mut values: Vec<Scalar> = source.column(*column);
                    if include_virtual_blank
                        && blank_passes
                        && self.selects_virtual_blank_member(*table, *column, &ctx.filters)
                        && !values.iter().any(Scalar::is_blank)
                    {
                        values.push(Scalar::Blank);
                    }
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
                let table = Rc::new(self.eval_table(args.first().ok_or_else(|| EvalError::new("table function needs a table"))?, ctx)?);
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
                // The table's fingerprint is computed once, so the frame can say which table its
                // position belongs to.
                let fingerprint = support::table_fingerprint(&table.rows);
                for (position, row) in table.rows.iter().enumerate() {
                    let mut frame = frame_for_at(self, &table, row, position, fingerprint);
                    frame.iterated_table = Some(Rc::clone(&table));
                    ctx.rows.push(frame);
                    let mut out = if select { Vec::new() } else { row.clone() };
                    let mut failure = None;
                    for expr in &expressions {
                        match self.eval(expr, ctx) {
                            Ok(value) => out.push(value),
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                    // The frame belongs to this row even when a projection fails: pop it before
                    // propagating, or an enclosing IFERROR would read the leaked inner row.
                    ctx.rows.pop();
                    if let Some(error) = failure {
                        return Err(error);
                    }
                    rows.push(out);
                }
                // A projected table's columns are new names, so SELECTCOLUMNS loses the source
                // lineage; ADDCOLUMNS keeps it and the source column identities. Resolve the
                // source model columns once so a later name fallback cannot claim an appended
                // derived column.
                let origins = if select {
                    vec![None; columns.len()]
                } else {
                    let mut base = self.resolved_origins(table.as_ref());
                    base.resize(columns.len(), None);
                    base
                };
                let mut result =
                    TableValue::new(columns, rows).with_lineage_if(if select { None } else { table.lineage }).with_column_origins(origins);
                if !select {
                    result.cleared_filters = table.cleared_filters.clone();
                    result.row_cleared_filters = table.row_cleared_filters.clone();
                    result.row_unavailable = table.row_unavailable.clone();
                }
                if let Some(positions) = table.row_positions.clone() {
                    result.row_positions = Some(positions);
                    result.row_position_axis = table.row_position_axis;
                }
                // A row-preserving extension of a model table keeps the model axis: each output
                // row holds the same model row at the same position, so a later visual calculation
                // can still tell duplicate axis rows apart.
                if !select && result.row_positions.is_none() && table.lineage.is_some() && matches!(args.first(), Some(BoundExpr::Table(_))) {
                    let count = table.rows.len();
                    result.row_positions = Some((0..count).collect());
                    result.row_position_axis = Some((fingerprint, count));
                }
                Ok(result)
            }
            "UNION" => self.union_tables(args, ctx),
            "INTERSECT" | "EXCEPT" => self.set_operation_table(name, args, ctx),
            "CROSSJOIN" => self.crossjoin(args, ctx),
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
                let fingerprint = support::table_fingerprint(&table.rows);
                let metadata = table.row_positions.clone().zip(table.row_position_axis);
                let mut scored: Vec<(usize, Vec<Scalar>, Vec<Scalar>)> = Vec::with_capacity(table.rows.len());
                for (position, row) in table.rows.iter().enumerate() {
                    ctx.rows.push(frame_for_at(self, &table, row, position, fingerprint));
                    let mut keys = Vec::with_capacity(pairs.len());
                    let mut failure = None;
                    for (expr, _) in &pairs {
                        match self.eval(expr, ctx) {
                            Ok(value) => keys.push(value),
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                    // Pop the sort-key frame before propagating a failure, as `aggregate_x` does:
                    // an enclosing IFERROR must see the outer row, not the TOPN candidate.
                    ctx.rows.pop();
                    if let Some(error) = failure {
                        return Err(error);
                    }
                    scored.push((position, keys, row.clone()));
                }
                scored.sort_by(|(_, left, _), (_, right, _)| compare_order_keys(left, right, &descending));
                // DAX keeps every row tied with the Nth row, not exactly N rows.
                let limit = n.min(scored.len());
                let mut rows = Vec::with_capacity(limit);
                let mut selected = Vec::with_capacity(limit);
                for (position, (original, keys, row)) in scored.iter().enumerate() {
                    if position < limit || (limit > 0 && compare_order_keys(keys, &scored[limit - 1].1, &descending) == Ordering::Equal) {
                        rows.push(row.clone());
                        selected.push(*original);
                    }
                }
                let source_unavailable = table.row_unavailable.clone();
                let mut result = TableValue::new(table.columns, rows)
                    .with_lineage_if(table.lineage)
                    .with_column_origins(table.origins)
                    .with_cleared_filters(table.cleared_filters.iter().copied());
                if let Some(cleared) = table.row_cleared_filters.as_ref() {
                    result = result
                        .with_row_cleared_filters(selected.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect());
                }
                if let Some((positions, (axis_fingerprint, axis_rows))) = metadata {
                    let projected = selected.iter().filter_map(|position| positions.get(*position).copied()).collect();
                    result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
                }
                carry_row_unavailable(&mut result, &source_unavailable, &selected);
                Ok(result)
            }
            "DATATABLE" => {
                // The final argument is a table constructor of rows; earlier pairs describe columns.
                let Some(last) = args.last() else { return Err(EvalError::new("DATATABLE needs rows")) };
                let BoundExpr::TableConstructor(rows) = last else {
                    return Err(EvalError::new("DATATABLE rows must be a table constructor"));
                };
                let mut columns = Vec::new();
                for pair in args[..args.len() - 1].chunks(2) {
                    if let Some(BoundExpr::Literal(Literal::String(name))) = pair.first() {
                        columns.push(TableColumn { name: name.clone() });
                    }
                }
                let mut out = Vec::new();
                for row in rows {
                    let BoundExpr::Tuple(values) = row else { continue };
                    out.push(values.iter().map(|value| self.eval(value, ctx)).collect::<Result<Vec<_>, _>>()?);
                }
                Ok(TableValue::new(columns, out))
            }
            "TREATAS" => self.treatas_table(args, ctx),
            _ => self.call_categories_table(name, args, ctx).unwrap_or_else(|| Err(EvalError::not_implemented(name))),
        }
    }

    /// Table-valued `TREATAS`: map the source columns onto their targets, keep the values the
    /// target columns actually hold, and record the target lineage.
    fn treatas_table(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("TREATAS needs a table"))?, ctx)?;
        let targets: Vec<(usize, usize)> = args[1..]
            .iter()
            .map(|arg| self.resolve_column(arg).ok_or_else(|| EvalError::new("TREATAS needs column references")))
            .collect::<Result<_, _>>()?;
        if targets.len() != table.columns.len() {
            return Err(EvalError::new("TREATAS needs one target column per table column"));
        }
        // The returned table carries the target lineage and drops values the target columns never
        // hold: such a value filters nothing, so it is not part of the table-valued result either.
        let mut columns = Vec::with_capacity(targets.len());
        let mut origins = Vec::with_capacity(targets.len());
        for &(target_table, target_column) in &targets {
            let name = self
                .model
                .tables
                .get(target_table)
                .and_then(|model_table| model_table.columns.get(target_column))
                .map(|column| column.name.clone())
                .unwrap_or_default();
            columns.push(TableColumn { name });
            origins.push(Some((target_table, target_column)));
        }
        let mut by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (position, &(target_table, _)) in targets.iter().enumerate() {
            by_table.entry(target_table).or_default().push(position);
        }
        let mut allowed: BTreeMap<usize, BTreeSet<Vec<ScalarKey>>> = BTreeMap::new();
        for (target_table, positions) in &by_table {
            // The target membership is the whole column of the model, not the part of it the
            // current filter context selects: `TREATAS` names the values the target column holds,
            // so a value the outer filter hides is still a member of the target.
            let source = self.table(*target_table, &FilterContext::default());
            // `positions` index the TREATAS arguments, so they are source columns; the target
            // table's rows must be read at the target column each argument resolved to.
            let mut keys: BTreeSet<Vec<ScalarKey>> = source
                .rows
                .iter()
                .map(|row| positions.iter().filter_map(|position| row.get(targets[*position].1)).map(distinct_key).collect())
                .collect();
            // A dimension table with an active many-to-one relationship has a virtual all-BLANK
            // member for unmatched fact keys; TREATAS must admit that member while still rejecting
            // ordinary keys absent from the physical target domain.
            if self.has_virtual_blank_member(*target_table, &ctx.filters) {
                keys.insert(vec![distinct_key(&Scalar::Blank); positions.len()]);
            }
            allowed.insert(*target_table, keys);
        }
        // A source row that carries fewer values than the table has columns is incomplete: it
        // cannot name a row of the target table, and matching its prefix would admit rows the
        // filter never described.
        if table.rows.iter().any(|row| row.len() != table.columns.len()) {
            return Err(EvalError::new("TREATAS needs one value per column"));
        }
        let rows = table
            .rows
            .into_iter()
            .filter(|row| {
                // Each target table filters its own columns. A value absent from one target must
                // not delete a restriction that another target can still apply.
                by_table.iter().any(|(target_table, positions)| {
                    let tuple: Vec<ScalarKey> = positions.iter().filter_map(|position| row.get(*position)).map(distinct_key).collect();
                    allowed.get(target_table).is_some_and(|keys| keys.contains(&tuple))
                })
            })
            .collect();
        let lineage = if by_table.len() == 1 { targets.first().map(|(table, _)| *table) } else { None };
        Ok(TableValue::new(columns, rows).with_lineage_if(lineage).with_column_origins(origins))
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
        // The table's fingerprint is computed once, so every iterator frame carries the identity
        // of the table it walked (a visual lookup trusts the position only for that table).
        let fingerprint = support::table_fingerprint(&table.rows);
        let mut values = Vec::with_capacity(table.rows.len());
        for (position, row) in table.rows.iter().enumerate() {
            ctx.rows.push(frame_for_at(self, &table, row, position, fingerprint));
            let value = self.eval(expression, ctx);
            ctx.rows.pop();
            values.push(value?);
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
                let observations = table_storage.numeric_observations(column, &rows).ok()?;
                match aggregate.as_str() {
                    "SUM" if observations.is_empty() => Scalar::Blank,
                    "SUM" => Scalar::Decimal(observations.iter().map(|observation| observation.to_number()).sum()),
                    "PRODUCT" if observations.is_empty() => Scalar::Blank,
                    "PRODUCT" => Scalar::Decimal(observations.iter().map(|observation| observation.to_number()).product()),
                    // `AVERAGE` keeps the exact integer and currency payloads and divides once, like
                    // the row path; widening each observation to `f64` first would merge adjacent
                    // whole numbers above 2^53.
                    _ => {
                        let mut total = AverageTotal::default();
                        for observation in observations {
                            total.add_observation(observation);
                        }
                        total.mean()
                    }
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
    fn storage_distinct_values(&self, table: usize, column: usize, filters: &FilterContext, include_virtual_blank: bool) -> Option<Vec<Scalar>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        let filtered = self.filtered_rows_inner(table, filters, &mut BTreeSet::new(), true);
        let Some(filtered) = filtered else {
            self.bump(|counters| &counters.row_scan_fallbacks);
            return None;
        };
        let mut values = table_storage.distinct_values(column, &filtered.rows).ok()?;
        // A dimension's selected virtual all-BLANK member is a value of every column, exactly as
        // the direct filter reports it; iterators over the column must see it.
        if include_virtual_blank
            && filtered.blank_passes
            && self.selects_virtual_blank_member(table, column, filters)
            && !values.iter().any(Scalar::is_blank)
        {
            values.push(Scalar::Blank);
        }
        self.bump(|counters| &counters.distinct_values);
        self.note_rows(filtered.rows.len());
        Some(values)
    }

    /// Exact numeric observations of a column over the filtered row set.
    ///
    /// The statistical aggregates (`STDEV`, `VAR`, `MEDIAN`, `PERCENTILE`, `GEOMEAN`) need the
    /// observations, not a scalar list; this reads them from columns with integer and currency
    /// payloads kept exact, so the variance family can difference adjacent values above 2^53.
    /// `None` keeps those functions on their column path, which also reports its errors.
    #[allow(dead_code)] // the statistical family reads columns through this
    pub(crate) fn storage_numeric_observations(&self, expr: &BoundExpr, ctx: &Context) -> Option<Vec<NumericObservation>> {
        let (table, column) = self.resolve_column(expr)?;
        let storage = self.substrate()?;
        let table_storage = storage.table(table)?;
        let rows = self.filtered_row_ids(table, &ctx.filters)?;
        let observations = table_storage.numeric_observations(column, &rows).ok()?;
        self.bump(|counters| &counters.aggregates);
        self.note_rows(rows.len());
        Some(observations)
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

    /// Evaluates the filter arguments of a `CALCULATE`/`CALCULATETABLE` call once: the removal
    /// modifiers first, then the remaining arguments. The evaluated operations apply to both the
    /// effective context and the saved window selection without re-evaluating any predicate.
    fn calculate_filter_ops(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<(Vec<FilterOp>, Vec<FilterOp>), EvalError> {
        // DAX applies the removal modifiers to the outer context before it intersects the other
        // filters, so the answer never depends on the order of the arguments.
        let mut removal_ops = Vec::new();
        let mut filter_ops = Vec::new();
        for arg in args {
            if is_removal_modifier(arg) {
                removal_ops.extend(self.evaluate_filter_ops(arg, ctx)?);
            }
        }
        for arg in args {
            if !is_removal_modifier(arg) {
                // A table filter on a date dimension's key clears the inherited filters of the
                // whole table. That clearing is a removal: it must not touch the filters a
                // sibling argument of this call installs.
                let (removals, filters): (Vec<FilterOp>, Vec<FilterOp>) =
                    self.evaluate_filter_ops(arg, ctx)?.into_iter().partition(|op| matches!(op, FilterOp::RemoveTable(_)));
                removal_ops.extend(removals);
                filter_ops.extend(filters);
            }
        }
        Ok((removal_ops, filter_ops))
    }

    /// Applies evaluated filter operations to one context: removal modifiers first, then the
    /// remaining arguments with inherited and sibling semantics.
    ///
    /// `validate` runs the correlation checks of the table filters. The effective context is
    /// validated; the saved window selection is not: it is wider than the context the filter
    /// table was evaluated in (it lacks the row or group transition), serves only the inferred
    /// window relation and `ALLSELECTED`, and never decides which rows an aggregate sums, so
    /// scanning its rows would refuse filters whose effective projection is exact.
    fn apply_calculate_ops(
        &self,
        removal_ops: &[FilterOp],
        filter_ops: &[FilterOp],
        mut filters: FilterContext,
        validate: bool,
        transitioned_replaced: BTreeSet<(usize, usize)>,
    ) -> Result<FilterContext, EvalError> {
        let empty = FilterContext::default();
        // Relationship overrides are not filters: install them before the removal modifiers so
        // `ALLCROSSFILTERED` walks the links the same call activates or deactivates.
        for op in filter_ops {
            if matches!(op, FilterOp::Relationships { .. }) {
                self.apply_filter_op(op, &mut filters, &empty, validate)?;
            }
        }
        for op in removal_ops {
            self.apply_filter_op(op, &mut filters, &empty, validate)?;
        }
        // The part of each inherited correlation that is still in force: the columns the context
        // still filters once the removals ran, minus the columns a sibling argument of this call
        // replaces with a fresh filter. Retire the removed/replaced columns permanently, so a
        // later independent filter cannot reactivate an old correlation.
        let mut replaced: BTreeSet<(usize, usize)> = transitioned_replaced;
        for op in filter_ops {
            match op {
                FilterOp::Scalar { table, column, .. } => {
                    replaced.insert((*table, *column));
                }
                FilterOp::Tuples { table, columns, .. } => replaced.extend(columns.iter().map(|column| (*table, *column))),
                _ => {}
            }
        }
        if validate {
            filters.retire_correlations(&replaced);
        } else {
            filters.retire_deferred_correlations(&replaced);
        }
        let inherited_correlations = if validate { filters.active_correlations.len() } else { 0 };
        let mut inherited = filters.clone();
        inherited.mark_inherited();
        filters.mark_inherited();
        // The remaining column and table filters stay after the removals: a removal modifier
        // never clears a sibling filter argument the same call installed. Correlation checks run
        // after every sibling restriction, so argument order cannot hide a widening row — a check
        // nested in KEEPFILTERS included.
        for op in filter_ops {
            if !matches!(op, FilterOp::Relationships { .. } | FilterOp::CorrelationCheck { .. }) {
                self.apply_filter_op(op, &mut filters, &inherited, validate)?;
            }
        }
        self.apply_correlation_checks(filter_ops, &mut filters, &inherited, validate)?;
        // Re-check what was inherited from the context: a single remaining table is an exact
        // per-table filter, so only a correlation that still spans two tables is checked.
        self.revalidate_correlations(&filters, inherited_correlations)?;
        Ok(filters)
    }

    /// The second pass over a call's filter operations: runs the correlation checks, including
    /// those nested in `KEEPFILTERS`, once every sibling restriction is installed. Every caller
    /// that applies operations one by one (`apply_calculate_ops`, the time-intelligence totals)
    /// must skip `CorrelationCheck` in its first pass and finish with this one.
    fn apply_correlation_checks(
        &self,
        ops: &[FilterOp],
        filters: &mut FilterContext,
        inherited: &FilterContext,
        validate: bool,
    ) -> Result<(), EvalError> {
        for op in ops {
            match op {
                FilterOp::CorrelationCheck { .. } => self.apply_filter_op(op, filters, inherited, validate)?,
                FilterOp::KeepFilters(inner) => self.apply_deferred_checks(inner, filters, inherited, validate)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Applies the correlation checks nested inside a `KEEPFILTERS` argument once every sibling
    /// restriction of the call is installed, so a sibling that removes the widening rows is seen
    /// whichever order the arguments come in.
    fn apply_deferred_checks(
        &self,
        ops: &[FilterOp],
        filters: &mut FilterContext,
        inherited: &FilterContext,
        validate: bool,
    ) -> Result<(), EvalError> {
        for op in ops {
            match op {
                FilterOp::CorrelationCheck { .. } => self.apply_filter_op(op, filters, inherited, validate)?,
                FilterOp::KeepFilters(inner) => self.apply_deferred_checks(inner, filters, inherited, validate)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Evaluates one `CALCULATE` filter argument into operations that do not depend on the
    /// target context, so the caller can apply them to both the effective context and the saved
    /// window selection. `inherited` semantics (replace vs intersect) are applied later.
    fn evaluate_filter_ops(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<Vec<FilterOp>, EvalError> {
        match expr {
            BoundExpr::Binary { op, left, right }
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge) =>
            {
                // DAX boolean filters accept every comparison operator, not just equality. The
                // column may be on either side; reverse the operator when it is on the right.
                let (table, column, value_expr, comparison) = if let Some((table, column)) = self.resolve_column(left) {
                    (table, column, &**right, *op)
                } else if let Some((table, column)) = self.resolve_column(right) {
                    (table, column, &**left, reverse_comparison(*op))
                } else {
                    return Err(EvalError::new("CALCULATE filter must compare a column"));
                };
                let value = self.eval(value_expr, ctx)?;
                // Build candidates without the target column's current filter: a CALCULATE filter
                // replaces that column's filter, so the outer `Region = "West"` must not hide the
                // rows that `Region = "East"` is meant to select.
                // Every filter argument is independent of the others: the candidates come from
                // the column's whole domain, never from the filters another argument set.
                let mut keys: BTreeSet<ScalarKey> = self
                    .table(table, &FilterContext::default())
                    .column(column)
                    .into_iter()
                    .filter(|candidate| {
                        binary(comparison, candidate.clone(), value.clone()).ok().and_then(|result| result.to_bool()).unwrap_or(false)
                    })
                    .map(|candidate| ScalarKey::from(&candidate))
                    .collect();
                if self.has_virtual_blank_member(table, &ctx.filters)
                    && binary(comparison, Scalar::Blank, value.clone()).ok().and_then(|result| result.to_bool()).unwrap_or(false)
                {
                    keys.insert(ScalarKey::Blank);
                }
                Ok(vec![FilterOp::Scalar { table, column, keys }])
            }
            BoundExpr::Binary { op: BinaryOp::In, left, right } => {
                // `CALCULATE ( expr, Table[Column] IN { ... } )`: the list (or table expression)
                // is the membership set, and the filter keeps the rows whose column value is a
                // member — the same per-row truth `IN` and the other comparison operators apply,
                // so a number matches across variants and text ignores case.
                let Some((table, column)) = self.resolve_column(left) else {
                    return Err(EvalError::new("CALCULATE filter must compare a column"));
                };
                let members = self.eval_table(right, ctx)?;
                if members.columns.len() != 1 {
                    return Err(EvalError::new("CALCULATE filter IN needs a single-column table"));
                }
                let mut keys: BTreeSet<ScalarKey> = self
                    .table(table, &FilterContext::default())
                    .column(column)
                    .into_iter()
                    .filter(|candidate| members.rows.iter().any(|row| row.first().is_some_and(|member| in_equals(member, candidate))))
                    .map(|candidate| ScalarKey::from(&candidate))
                    .collect();
                if self.has_virtual_blank_member(table, &ctx.filters)
                    && members.rows.iter().any(|row| row.first().is_some_and(|member| in_equals(member, &Scalar::Blank)))
                {
                    keys.insert(ScalarKey::Blank);
                }
                Ok(vec![FilterOp::Scalar { table, column, keys }])
            }
            BoundExpr::Call { spec, args } if spec.name == "USERELATIONSHIP" || spec.name == "CROSSFILTER" => {
                let (overrides, selected) = self.resolve_relationship_modifier(spec.name, args)?;
                Ok(vec![FilterOp::Relationships { overrides, selected }])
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
                // Targets on one table are one tuple filter: two target columns describe row
                // pairs, not two independent value sets (which would admit a cross-pair).
                let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
                for (index, column_expr) in targets.iter().enumerate() {
                    let Some((target_table, target_column)) = self.resolve_column(column_expr) else {
                        return Err(EvalError::new("TREATAS needs column references"));
                    };
                    by_table.entry(target_table).or_default().push((index, target_column));
                }
                // Whether the per-table projection widens the fact rows depends on the context the
                // filter lands in, so a lossy projection is checked when the operation is applied.
                let check = (!table_filter_projection_is_lossless(&table, &by_table)).then(|| by_table.clone());
                let mut ops = Vec::new();
                for (target_table, targets) in by_table {
                    // Filtering a date dimension's relationship key clears the other inherited
                    // filters of that date table (direct TREATAS matches a wrapped one).
                    if targets.iter().any(|(_, column)| self.is_dimension_key(target_table, *column)) {
                        ops.push(FilterOp::RemoveTable(target_table));
                    }
                    if targets.len() > 1 {
                        let columns: Vec<usize> = targets.iter().map(|(_, column)| *column).collect();
                        let rows: Vec<Vec<ScalarKey>> = table
                            .rows
                            .iter()
                            .map(|row| targets.iter().filter_map(|(position, _)| row.get(*position)).map(distinct_key).collect())
                            .collect();
                        ops.push(FilterOp::Tuples { table: target_table, columns, rows });
                    } else if let Some((position, target_column)) = targets.first() {
                        let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(*position)).map(ScalarKey::from).collect();
                        ops.push(FilterOp::Scalar { table: target_table, column: *target_column, keys });
                    }
                }
                if let Some(groups) = check {
                    ops.insert(0, FilterOp::CorrelationCheck { table, groups, retain_inherited: false });
                }
                Ok(ops)
            }
            BoundExpr::Call { spec, args } if spec.name == "ALL" || spec.name == "REMOVEFILTERS" => {
                if args.is_empty() {
                    // `REMOVEFILTERS()` with no arguments clears every column and tuple filter.
                    // Relationship overrides are not filters and stay in place.
                    return Ok(vec![FilterOp::ClearAll]);
                }
                if args.first().is_some_and(|arg| self.resolve_column(arg).is_some()) {
                    // ALL(column)/REMOVEFILTERS(column) clears only the named columns' filters,
                    // including the column's part in a multi-column filter of that table.
                    let columns = args.iter().filter_map(|arg| self.resolve_column(arg));
                    return Ok(vec![FilterOp::RemoveColumns(columns.collect())]);
                }
                if let Some(BoundExpr::Table(table)) = args.first() {
                    return Ok(vec![FilterOp::RemoveTable(*table)]);
                }
                Ok(Vec::new())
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
                Ok(vec![FilterOp::KeepColumns { table: *table, keep }])
            }
            BoundExpr::Call { spec, args } if spec.name == "KEEPFILTERS" => {
                // KEEPFILTERS intersects its filter with the filters already in context instead of
                // replacing them; dropping the argument silently would ignore the filter.
                let Some(inner) = args.first() else {
                    return Err(EvalError::new("KEEPFILTERS needs a filter"));
                };
                let mut inner_ops = self.evaluate_filter_ops(inner, ctx)?;
                // KEEPFILTERS narrows instead of replacing, so the date-table replacement of a
                // table filter does not apply inside it.
                if !is_removal_modifier(inner) {
                    inner_ops.retain(|op| !matches!(op, FilterOp::RemoveTable(_)));
                }
                mark_intersection_checks(&mut inner_ops);
                Ok(vec![FilterOp::KeepFilters(inner_ops)])
            }
            BoundExpr::Call { spec, args } if spec.name == "ALLCROSSFILTERED" => {
                let Some(BoundExpr::Table(table)) = args.first() else {
                    return Err(EvalError::new("ALLCROSSFILTERED needs a table reference"));
                };
                Ok(vec![FilterOp::AllCrossFiltered { table: *table }])
            }
            _ => {
                // A table expression filter replaces the filters it inherited on the columns it
                // returns, and filters on other tables and filters a sibling argument installed
                // keep applying; the row scan intersects the sibling groups with this one. When
                // a returned column is the key of a relationship's one side (a date dimension's
                // `Date`), the filter replaces every inherited filter of that table, which is what
                // makes `CALCULATE(expr, PREVIOUSMONTH(Date[Date]))` override a Month slicer.
                let date_filter = Self::is_time_intelligence_filter(expr);
                let table = self.eval_table(expr, ctx)?;
                // A table filter can carry a separate origin for each column (TREATAS across
                // unrelated tables, FILTER over such a table). Group by those origins: a single
                // table-wide lineage is only the fallback for plain model projections, never for
                // a table that recorded origins (where `None` marks an appended derived column).
                let recorded = table.origins.iter().any(Option::is_some);
                let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
                for (position, column) in table.columns.iter().enumerate() {
                    if let Some((model_table, model_column)) = table.column_origin(position) {
                        by_table.entry(model_table).or_default().push((position, model_column));
                    } else if !recorded
                        && let Some(table_index) = table.lineage
                        && let Some(model_column) = self.model.column_index(table_index, &column.name)
                    {
                        by_table.entry(table_index).or_default().push((position, model_column));
                    }
                }
                if by_table.is_empty() {
                    return Err(EvalError::new("CALCULATE table filter has no source table"));
                }
                // The check runs when the operation is applied, in the context that remains once
                // the removal modifiers and the columns this filter replaces are cleared.
                let check = (!table_filter_projection_is_lossless(&table, &by_table)).then(|| by_table.clone());
                let mut ops = Vec::new();
                for (table_index, entries) in by_table {
                    let columns: Vec<usize> = entries.iter().map(|(_, column)| *column).collect();
                    if (date_filter && columns.iter().any(|column| self.is_relationship_key(table_index, *column)))
                        || columns.iter().any(|column| self.is_dimension_key(table_index, *column))
                    {
                        ops.push(FilterOp::RemoveTable(table_index));
                    }
                    if columns.len() > 1 {
                        // A multi-column filter table is a set of rows, so its columns stay together:
                        // `(A=1, B=1)` and `(A=2, B=2)` must not admit `(A=1, B=2)`.
                        let rows: Vec<Vec<ScalarKey>> = table
                            .rows
                            .iter()
                            .map(|row| entries.iter().filter_map(|(position, _)| row.get(*position)).map(distinct_key).collect())
                            .collect();
                        ops.push(FilterOp::Tuples { table: table_index, columns, rows });
                    } else if let Some((position, model_column)) = entries.first() {
                        // `set_argument` replaces the filter this column inherited but keeps a
                        // sibling argument's filter, and leaves every other column alone.
                        let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(*position)).map(ScalarKey::from).collect();
                        ops.push(FilterOp::Scalar { table: table_index, column: *model_column, keys });
                    }
                }
                if let Some(groups) = check {
                    ops.insert(0, FilterOp::CorrelationCheck { table, groups, retain_inherited: false });
                }
                Ok(ops)
            }
        }
    }

    /// Whether `column` of `table` is the key on the one side of a model relationship.
    fn is_relationship_key(&self, table: usize, column: usize) -> bool {
        self.model.relationships.iter().any(|relationship| {
            self.model.table_index(&relationship.to_table) == Some(table) && self.model.column_index(table, &relationship.to_column) == Some(column)
        })
    }

    /// Whether `column` of `table` is a date column and the key on the one side of a model
    /// relationship (`Date[Date]`): a table filter on it clears the date table's other filters.
    fn is_dimension_key(&self, table: usize, column: usize) -> bool {
        let Some(model_table) = self.model.tables.get(table) else { return false };
        let is_date = match model_table.columns.get(column).map(|declared| declared.data_type.as_deref()) {
            Some(Some(kind)) => time_intelligence::is_date_type(kind.trim()),
            Some(None) => model_table
                .rows
                .iter()
                .filter_map(|row| row.get(column))
                .find(|value| !value.is_blank())
                .is_some_and(|value| matches!(value, Scalar::DateTime(_))),
            None => false,
        };
        is_date && self.is_relationship_key(table, column)
    }

    /// Whether a filter expression supplies a date table: a time-intelligence range function, or a
    /// row-preserving wrapper (`FILTER`/`CALCULATETABLE`) over one. Only the wrapped table argument
    /// is followed; a time-intelligence call inside a predicate or a nested `CALCULATE` does not
    /// make that filter table a date window.
    fn is_time_intelligence_filter(expr: &BoundExpr) -> bool {
        match expr {
            BoundExpr::Call { spec, .. } if spec.category == crate::functions::FunctionCategory::TimeIntelligence => true,
            BoundExpr::Call { spec, args } if spec.name.eq_ignore_ascii_case("FILTER") || spec.name.eq_ignore_ascii_case("CALCULATETABLE") => {
                args.first().is_some_and(Self::is_time_intelligence_filter)
            }
            _ => false,
        }
    }

    /// Applies one evaluated filter operation to `filters` with the given sibling semantics.
    fn apply_filter_op(&self, op: &FilterOp, filters: &mut FilterContext, inherited: &FilterContext, validate: bool) -> Result<(), EvalError> {
        match op {
            FilterOp::Scalar { table, column, keys } => {
                filters.set_argument(inherited, *table, *column, keys.iter().cloned());
                Ok(())
            }
            FilterOp::Tuples { table, columns, rows } => {
                filters.replace_columns(inherited, *table, columns);
                filters.push_tuples(*table, columns.clone(), rows.iter().cloned())
            }
            FilterOp::ClearAll => {
                // `REMOVEFILTERS()` with no arguments clears every column and tuple filter.
                // Relationship overrides are not filters and stay in place.
                filters.clear();
                Ok(())
            }
            FilterOp::RemoveColumns(columns) => {
                for (table, column) in columns {
                    filters.remove_column(*table, *column);
                }
                Ok(())
            }
            FilterOp::RemoveTable(table) => {
                filters.remove_table(*table);
                Ok(())
            }
            FilterOp::KeepColumns { table, keep } => {
                filters.keep_columns(*table, keep);
                Ok(())
            }
            FilterOp::AllCrossFiltered { table } => {
                // `ALLCROSSFILTERED` removes the filters on its table and on every table that
                // cross-filters it. The active relationships are the propagation paths, so every
                // table reachable from it in either direction stops restricting it.
                let mut reachable = BTreeSet::from([*table]);
                loop {
                    let mut grew = false;
                    for (index, relationship) in self.model.relationships.iter().enumerate() {
                        let (Some(from), Some(to)) =
                            (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table))
                        else {
                            continue;
                        };
                        // The modifier in effect decides the flow: an outer `USERELATIONSHIP`
                        // can activate an inactive model relationship, and a `CROSSFILTER` can
                        // redirect an active one. Only an inactive relationship without an
                        // override has no flow at all.
                        let override_flow = filters.relationships.get(&index).copied();
                        if relationship.inactive && override_flow.is_none() {
                            continue;
                        }
                        let flow = override_flow.unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
                        // Mirror `table_inner`: a filter on `to` restricts `from` when the flow is
                        // one-to-many, and a filter on `from` restricts `to` when it is
                        // many-to-one.
                        if reachable.contains(&from) && flow.one_to_many {
                            grew |= reachable.insert(to);
                        }
                        if reachable.contains(&to) && flow.many_to_one {
                            grew |= reachable.insert(from);
                        }
                    }
                    if !grew {
                        break;
                    }
                }
                for table in reachable {
                    filters.remove_table(table);
                }
                Ok(())
            }
            FilterOp::Relationships { overrides, selected } => {
                for (index, flow) in overrides {
                    filters.relationships.insert(*index, *flow);
                }
                // A pivot's derived source-key membership was installed because the path from the
                // label's dimension to the source table filters one-to-many; a modifier that turns
                // one of those relationships off (`CROSSFILTER(..., NONE)`, `USERELATIONSHIP`
                // switching the pair) invalidates it, restoring the explicit filter so the cell
                // answers the unrestricted rows instead of the stale derived key set. The
                // provenance stays, so a nested calculation that turns the path on again restores
                // the restriction.
                filters.refresh_relationship_memberships(&self.model.relationships);
                if let Some((pair, index)) = selected {
                    filters.lookup_selection.insert(*pair, *index);
                }
                Ok(())
            }
            // A saved window selection is wider than the context the filter table was evaluated
            // in (a row or group transition can make a valid filter look widening), so the check
            // cannot run here: the correlation is remembered and checked when a window relation
            // reads the selection.
            FilterOp::CorrelationCheck { table, groups, retain_inherited } if !validate => {
                filters.deferred_correlations.push(ActiveCorrelation {
                    table: Arc::new(table.clone()),
                    groups: groups.clone(),
                    retain_inherited: *retain_inherited,
                });
                Ok(())
            }
            FilterOp::CorrelationCheck { table, groups, retain_inherited } => {
                let scope: &FilterContext = filters;
                let check = CorrelationCheck { filters: scope, relationships: &scope.relationships, retain_inherited: *retain_inherited };
                reject_correlated_table_filter(self, &check, table, groups)?;
                filters.active_correlations.push(ActiveCorrelation {
                    table: Arc::new(table.clone()),
                    groups: groups.clone(),
                    retain_inherited: *retain_inherited,
                });
                Ok(())
            }
            FilterOp::KeepFilters(inner_ops) => {
                let mut narrowed = filters.clone();
                for inner in inner_ops {
                    if !matches!(inner, FilterOp::CorrelationCheck { .. }) {
                        self.apply_filter_op(inner, &mut narrowed, inherited, validate)?;
                    }
                }
                filters.intersect_scalar_filters(&narrowed);
                for (key, state) in &narrowed.relationships {
                    filters.relationships.insert(*key, *state);
                }
                filters.refresh_relationship_memberships(&self.model.relationships);
                for (pair, chosen) in &narrowed.lookup_selection {
                    filters.lookup_selection.insert(*pair, *chosen);
                }
                // Only the groups the inner argument added intersect the context: re-appending the
                // inherited groups would multiply them with every filter argument.
                filters.merge_new_tuples(&narrowed.tuples);
                // The inner correlation checks run with the call's other checks, after every
                // sibling restriction: the register phase below keeps the inherited restrictions
                // the KEEPFILTERS argument narrows in the scope.
                Ok(())
            }
        }
    }

    /// `USERELATIONSHIP` and `CROSSFILTER` change how a relationship filters for the duration
    /// of the surrounding CALCULATE. Returns the flow overrides and, for `USERELATIONSHIP`, the
    /// lookup relationship selected for the table pair.
    fn resolve_relationship_modifier(&self, name: &str, args: &[BoundExpr]) -> Result<RelationshipModifier, EvalError> {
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
            let mut overrides = Vec::new();
            for (other_index, other) in self.model.relationships.iter().enumerate() {
                let same_pair = (same(&other.from_table, &relationship.from_table) && same(&other.to_table, &relationship.to_table))
                    || (same(&other.from_table, &relationship.to_table) && same(&other.to_table, &relationship.from_table));
                if same_pair {
                    // Activating this one enables it whatever the model marked it as; the other
                    // links between the same pair stop filtering.
                    let flow = if other_index == index { RelationshipFlow::from_flags(false, other.bidirectional) } else { RelationshipFlow::NONE };
                    overrides.push((other_index, flow));
                }
            }
            let selected = match (self.model.table_index(&relationship.from_table), self.model.table_index(&relationship.to_table)) {
                (Some(a), Some(b)) => Some(((a.min(b), a.max(b)), index)),
                _ => None,
            };
            return Ok((overrides, selected));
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
        Ok((vec![(index, flow)], None))
    }

    /// Whether relationship `index` may be used for a row lookup between `frame_table` and
    /// `target` under `filters`: an explicit `USERELATIONSHIP` selection for the unordered table
    /// pair wins (even when a nested `CROSSFILTER(..., NONE)` turned its flow off); without a
    /// selection only the model-active links qualify.
    fn lookup_relationship_allowed(&self, filters: &FilterContext, frame_table: usize, target: usize, index: usize) -> bool {
        let pair = (frame_table.min(target), frame_table.max(target));
        match filters.lookup_selection.get(&pair) {
            Some(&selected) => index == selected,
            None => self.model.relationships.get(index).is_some_and(|relationship| !relationship.inactive),
        }
    }

    fn related(&self, arg: Option<&BoundExpr>, ctx: &mut Context) -> Result<Scalar, EvalError> {
        let Some(BoundExpr::Column { table, column }) = arg else {
            return Err(EvalError::new("RELATED needs a column"));
        };
        let Some(frame) = ctx.rows.last() else {
            return Err(EvalError::new("RELATED needs a row context"));
        };
        let Some(frame_table) = frame.lineage else {
            return Err(EvalError::new("RELATED needs a row context over a model table"));
        };
        if let Some(result) = self.related_via_index(*table, *column, frame_table, frame, &ctx.filters) {
            return result;
        }
        let mut any_link = false;
        let visible = self.filtered_row_ids(*table, &ctx.filters);
        let mut fallback: Option<Scalar> = None;
        for (index, relationship) in self.model.relationships.iter().enumerate() {
            if !self.lookup_relationship_allowed(&ctx.filters, frame_table, *table, index) {
                continue;
            }
            let from = self.model.table_index(&relationship.from_table);
            let to = self.model.table_index(&relationship.to_table);
            if from == Some(frame_table) && to == Some(*table) {
                any_link = true;
                let from_col = self.model.column_index(frame_table, &relationship.from_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let to_col = self.model.column_index(*table, &relationship.to_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let key = frame.get(from_col).cloned().ok_or_else(|| EvalError::new("row is out of range"))?;
                // The comparison folds text and numeric variants exactly like the relationship
                // index, so both paths agree.
                let lookup = relationship_key(&key);
                let related = self.model.tables.get(*table).ok_or_else(|| EvalError::new("table is out of range"))?;
                for (row_index, row) in related.rows.iter().enumerate() {
                    let Some(value) = row.get(to_col) else { continue };
                    let key = relationship_key(value);
                    // A NaN key has no ordering and never joins, so it is never a matching key.
                    if crate::value::is_nan_key(&key) || key != lookup {
                        continue;
                    }
                    // The matched row can be shorter than the table's column list: the cell the
                    // column names is then blank, as the padded row reports.
                    let cell = row.get(*column).cloned().unwrap_or(Scalar::Blank);
                    // Prefer a visible row like the relationship-index path; the first matching
                    // row stays as the fallback when a dimension filter hides every link's row.
                    if visible.as_ref().is_none_or(|rows| rows.binary_search(&row_index).is_ok()) {
                        return Ok(cell);
                    }
                    if fallback.is_none() {
                        fallback = Some(cell);
                    }
                    break;
                }
                // Continue to the next eligible link instead of returning BLANK on the first miss.
            }
        }
        if any_link {
            return Ok(fallback.unwrap_or(Scalar::Blank));
        }
        Err(EvalError::new("no active relationship for RELATED"))
    }

    /// `RELATED` through the relationship index: the frame's key selects related row ids, so the
    /// related key column is never scanned. `None` keeps the row path, which also reproduces its
    /// errors (no row context, no active relationship, a key with no match).
    fn related_via_index(
        &self,
        table: usize,
        column: usize,
        frame_table: usize,
        frame: &RowFrame,
        filters: &FilterContext,
    ) -> Option<Result<Scalar, EvalError>> {
        let storage = self.substrate()?;
        for (index, relationship) in storage.relationships().iter().enumerate() {
            if relationship.from_table != frame_table
                || relationship.to_table != table
                || !self.lookup_relationship_allowed(filters, frame_table, table, index)
            {
                continue;
            }
            let key = frame.get(relationship.from_column)?;
            // ScalarKey folds NaN keys together while `strict_eq` does not; keep the row path for
            // that edge so the match rule stays strict.
            if is_nan_key(key) {
                return None;
            }
            let key = relationship_key(key);
            self.bump(|counters| &counters.relationship_lookups);
            let rows = self.filtered_row_ids(table, filters)?;
            let found = relationship.rows_to_normalized(&key).iter().copied().find(|row| rows.binary_search(row).is_ok());
            // A matching relationship whose key is absent from the filtered rows falls through to
            // the next candidate relationship, like the key-column scan does.
            if let Some(matched) = found
                && let Some(value) = storage.value(table, column, matched)
            {
                self.bump(|counters| &counters.related);
                self.note_rows(1);
                return Some(Ok(value));
            }
        }
        None
    }

    /// `RELATEDTABLE` through the relationship index: the frame's key selects row ids in the
    /// related table, which are then intersected with its filtered rows. `None` keeps the row
    /// path, which also reproduces its errors.
    fn related_table_via_index(&self, lineage: usize, frame_table: usize, frame: &RowFrame, filters: &FilterContext) -> Option<Vec<Vec<Scalar>>> {
        let storage = self.substrate()?;
        let table_storage = storage.table(lineage)?;
        for (index, relationship) in storage.relationships().iter().enumerate() {
            if !self.lookup_relationship_allowed(filters, frame_table, lineage, index) {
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
            let key = frame.get(key_column)?;
            if is_nan_key(key) {
                return None;
            }
            let key = relationship_key(key);
            self.bump(|counters| &counters.relationship_lookups);
            let candidates = if forward { relationship.rows_to_normalized(&key) } else { relationship.rows_from_normalized(&key) };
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

/// A whole evaluation may nest expression nodes and measure references. The parser's depth limit
/// applies to one expression only, so this bound keeps a chain of bounded measures from exhausting
/// the thread stack.
///
/// Every counted level also puts `eval`/`eval_inner`/`eval_measure` frames on the stack, and a
/// measure reference clones its filter context on the way down. The bound therefore has to leave a
/// wide margin under the smallest stack a caller may run on: at this limit the recursion stays well
/// inside a 1 MiB thread stack (the crate's own tests assert that), while the parser still allows
/// a 256-deep single expression on top of a measure chain.
const MAX_EVAL_DEPTH: usize = 512;

pub(crate) struct Context {
    pub(crate) filters: FilterContext,
    pub(crate) rows: Vec<RowFrame>,
    pub(crate) vars: Vec<Scalar>,
    /// The `(table, column)` pairs of the group-by columns still active in this row, or `None`
    /// outside any grouping: `SUMMARIZE`/`SUMMARIZECOLUMNS` set it per group, context transition
    /// and measure calls carry it along, and a fresh entry point starts with `None`. `ISINSCOPE`
    /// and the time-intelligence totals read it.
    pub(crate) grouping_scope: Option<Vec<(usize, usize)>>,
    /// The outer selection an inferred `ALLSELECTED` window relation reads: the filters the
    /// current iterator or grouping started from, before the current row's transition or the
    /// group's own row filters. `None` means the filter context itself is the selection.
    pub(crate) window_filters: Option<Rc<FilterContext>>,
    /// Expression recursion depth on the current path, including nested measure references.
    pub(crate) depth: usize,
}

impl Context {
    /// Whether any active row frame is a context-transition frame (a lookup-only frame copied into
    /// a grouped extension is not).
    pub(crate) fn has_transition_frame(&self) -> bool {
        self.rows.iter().any(|frame| frame.transition)
    }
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

/// Copies `source_unavailable` onto the selected rows of a result table, leaving the metadata
/// empty when the source carried none.
fn carry_row_unavailable(result: &mut TableValue, source_unavailable: &[Vec<usize>], selected: &[usize]) {
    if source_unavailable.is_empty() {
        return;
    }
    result.row_unavailable = selected.iter().map(|&position| source_unavailable.get(position).cloned().unwrap_or_default()).collect();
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
            || spec.name.eq_ignore_ascii_case("ALLEXCEPT")
            || spec.name.eq_ignore_ascii_case("ALLCROSSFILTERED"))
}

/// Whether a scalar is a NaN number. [`ScalarKey`] folds NaNs into one key while `strict_eq`
/// never matches them, so relationship lookups fall back for this value.
fn is_nan_key(value: &Scalar) -> bool {
    match value {
        Scalar::Decimal(number) | Scalar::DateTime(number) => number.is_nan(),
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

/// Exact `Integer` addition, subtraction and multiplication when the result fits, so values above
/// 2^53 are not rounded through `f64` first. Returns `None` for other operators, other operand
/// types, or an overflow that must take the decimal path.
fn exact_integer_arithmetic(op: BinaryOp, left: &Scalar, right: &Scalar) -> Option<Scalar> {
    let (Scalar::Integer(a), Scalar::Integer(b)) = (left, right) else {
        return None;
    };
    let value = match op {
        BinaryOp::Add => a.checked_add(*b),
        BinaryOp::Sub => a.checked_sub(*b),
        BinaryOp::Mul => a.checked_mul(*b),
        _ => None,
    }?;
    Some(Scalar::Integer(value))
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
            // Whole-number addition, subtraction and multiplication stay exact: the `f64` route
            // rounds above 2^53 before the result is cast back. A checked overflow falls through
            // to the decimal path instead of returning a saturated or rounded integer.
            if let Some(value) = exact_integer_arithmetic(op, &left, &right) {
                return Ok(value);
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

/// Cap the work of one wildcard lookup. A repeat-heavy near miss must not turn a bounded search
/// into a quadratic retry storm; searches that finish inside the budget keep their exact result.
const MAX_WILDCARD_WORK: usize = 2_000_000;

/// A wildcard pattern token: `*` any run, `?` one original character, or one folded literal unit.
#[derive(Clone, Copy)]
enum WildUnit {
    Star,
    AnyChar,
    Literal(char),
}

fn wildcard_text_position(text: &str, pattern: &str, start: usize) -> Result<Option<usize>, EvalError> {
    let haystack: Vec<char> = text.chars().collect();
    if start > haystack.len() {
        return Ok(None);
    }
    let mut units = Vec::new();
    let pattern: Vec<char> = pattern.chars().collect();
    let mut p = 0usize;
    while p < pattern.len() {
        match pattern[p] {
            '*' => {
                units.push(WildUnit::Star);
                p += 1;
            }
            '?' => {
                units.push(WildUnit::AnyChar);
                p += 1;
            }
            '~' if p + 1 < pattern.len() && matches!(pattern[p + 1], '*' | '?' | '~') => {
                units.extend(pattern[p + 1].to_lowercase().map(WildUnit::Literal));
                p += 2;
            }
            literal => {
                // Folding can expand one character (`İ` -> `i` plus a combining dot); SEARCH's
                // literal path compares those expanded units too.
                units.extend(literal.to_lowercase().map(WildUnit::Literal));
                p += 1;
            }
        }
    }
    // Folded text units carry the index of the original character they came from, so a wildcard
    // match still reports a character position rather than a byte or fold-unit offset.
    let folded: Vec<(usize, char)> = haystack.iter().enumerate().flat_map(|(index, c)| c.to_lowercase().map(move |lower| (index, lower))).collect();
    let width = folded.len();
    let group_end: Vec<usize> = (0..width)
        .map(|index| {
            let origin = folded[index].0;
            let mut end = index + 1;
            while end < width && folded[end].0 == origin {
                end += 1;
            }
            end
        })
        .collect();
    let lower = (0..width).find(|&index| folded[index].0 >= start).unwrap_or(width);
    let mut best: Vec<Option<usize>> = (0..=width)
        .map(|index| {
            let origin = if index == width { haystack.len() } else { folded[index].0 };
            (origin >= start).then_some(origin)
        })
        .collect();
    let mut next = vec![None; width + 1];
    let mut work = 0usize;
    for unit in units {
        next[lower..].fill(None);
        match unit {
            WildUnit::Star => {
                let mut earliest = None;
                for index in lower..=width {
                    if let Some(from) = best[index] {
                        earliest = Some(earliest.map_or(from, |known: usize| known.min(from)));
                    }
                    next[index] = earliest;
                    work += 1;
                }
            }
            WildUnit::AnyChar => {
                for index in lower..width {
                    // `?` matches an original character, never the second folded unit of one:
                    // `İ` folds to `i` plus a combining dot, and neither half is a character on
                    // its own.
                    if index > 0 && folded[index - 1].0 == folded[index].0 {
                        continue;
                    }
                    next[group_end[index]] = best[index];
                    work += 1;
                }
            }
            WildUnit::Literal(literal) => {
                for index in lower..width {
                    if folded[index].1 == literal {
                        next[index + 1] = best[index];
                    }
                    work += 1;
                }
            }
        }
        if work > MAX_WILDCARD_WORK {
            return Err(EvalError::new("SEARCH wildcard match exceeded its work budget"));
        }
        std::mem::swap(&mut best, &mut next);
    }
    Ok(best.into_iter().flatten().min())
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
            // `SEARCH` interprets `?`/`*` wildcards and `~` escapes; `FIND` stays literal.
            let position = if insensitive && needle.chars().any(|c| matches!(c, '*' | '?' | '~')) {
                wildcard_text_position(&haystack, &needle, start)?
            } else {
                find_text(&haystack, &needle, start, insensitive)
            };
            match position {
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
            // Path items follow the model text collation, the same identity `PATH` builds with.
            let needle = needle.to_lowercase();
            Ok(Scalar::Boolean(path.split('|').any(|part| part.to_lowercase() == needle)))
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

#[cfg(test)]
mod memo_tests {
    use super::*;

    #[test]
    fn memo_slots_are_keyed_by_tag() {
        let model = DataModel { tables: Vec::new(), relationships: Vec::new(), measures: Vec::new() };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let make = || std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::<usize, usize>::new()));
        let first = evaluator.memoized("parent_child_path", make, std::sync::Arc::clone);
        let _ = evaluator.memoized("textsimilarity", make, std::sync::Arc::clone);
        let again = evaluator.memoized("parent_child_path", make, std::sync::Arc::clone);
        assert!(std::sync::Arc::ptr_eq(&first, &again), "a second tag must not evict the first cache");
    }

    fn two_column_filter() -> FilterContext {
        let mut filters = FilterContext::default();
        let rows = (0..100).map(|index| vec![ScalarKey::Integer(index), ScalarKey::Integer(index % 3)]);
        filters.push_tuples(0, vec![0, 1], rows).expect("a well-formed tuple filter");
        filters
    }

    #[test]
    fn column_domains_stay_cached_under_relationship_overrides() {
        use crate::model::{ModelColumn, ModelTable, Relationship};
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "Dim".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "K".into(),
                to_table: "Dim".into(),
                to_column: "K".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let dim = model.table_index("Dim").expect("Dim");
        let mut filters = FilterContext::default();
        filters.relationships.insert(0, RelationshipFlow::NONE);
        let first = evaluator.column_key_set(dim, 0, &filters);
        let second = evaluator.column_key_set(dim, 0, &filters);
        assert!(std::sync::Arc::ptr_eq(&first, &second), "the physical domain is reused under relationship overrides");
        assert!(!first.contains(&ScalarKey::Blank), "CROSSFILTER NONE removes the virtual BLANK member");
        let plain = evaluator.column_key_set(dim, 0, &FilterContext::default());
        assert!(plain.contains(&ScalarKey::Blank), "an active relationship adds the virtual BLANK member");
    }

    #[test]
    fn cloning_a_context_shares_its_tuple_rows() {
        let filters = two_column_filter();
        let copy = filters.clone();
        assert!(std::sync::Arc::ptr_eq(&filters.tuples[&0][0].rows, &copy.tuples[&0][0].rows));
    }

    #[test]
    fn a_row_transition_leaves_an_unrelated_tuple_group_shared() {
        let filters = two_column_filter();
        let mut transitioned = filters.clone();
        // The row covers columns the group does not constrain: nothing is rebuilt.
        transitioned.override_row([(0, 5, ScalarKey::Integer(1)), (0, 6, ScalarKey::Integer(2))], &BTreeSet::new());
        assert!(std::sync::Arc::ptr_eq(&filters.tuples[&0][0].rows, &transitioned.tuples[&0][0].rows));
        // A row that covers every column of the group removes it.
        transitioned.override_row([(0, 0, ScalarKey::Integer(1)), (0, 1, ScalarKey::Integer(1))], &BTreeSet::new());
        assert!(!transitioned.tuples.contains_key(&0));
        assert_eq!(transitioned.filters[&(0, 0)], BTreeSet::from([ScalarKey::Integer(1)]));
    }

    #[test]
    fn a_row_transition_projects_a_partly_covered_group_once() {
        let mut filters = two_column_filter();
        filters.override_row([(0, 0, ScalarKey::Integer(4))], &BTreeSet::new());
        // Only column 1 still constrains rows: the three residues remain.
        let group = &filters.tuples[&0][0];
        assert_eq!(group.columns, vec![1]);
        assert_eq!(group.rows.len(), 3);
    }

    #[test]
    fn virtual_blank_member_checks_tuple_filters() {
        use crate::model::{Measure, ModelColumn, ModelTable, Relationship};

        let column = |name: &str, kind: &str| ModelColumn { name: name.into(), data_type: Some(kind.into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![column("ProductKey", "Int64"), column("Amount", "Int64")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(10)],
                        vec![Scalar::Integer(99), Scalar::Integer(20)],
                        vec![Scalar::Blank, Scalar::Integer(40)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![column("ProductKey", "Int64"), column("Name", "String")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("Widget".into())], vec![Scalar::Blank, Scalar::String("Unknown".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![Measure {
                name: "Total".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = crate::parse_expression("[Total]").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");

        let mut blank_tuple = FilterContext::default();
        blank_tuple.push_tuples(1, vec![0, 1], [vec![ScalarKey::Blank, ScalarKey::Blank]].into_iter()).expect("tuple");
        assert_eq!(
            evaluator.evaluate_with(&bound, blank_tuple).expect("blank tuple"),
            Scalar::Decimal(60.0),
            "the virtual all-BLANK Product row passes a BLANK tuple and keeps the unmatched amounts"
        );

        let mut widget_tuple = FilterContext::default();
        widget_tuple.push_tuples(1, vec![0, 1], [vec![ScalarKey::Integer(1), ScalarKey::String("Widget".into())]].into_iter()).expect("tuple");
        assert_eq!(
            evaluator.evaluate_with(&bound, widget_tuple).expect("concrete tuple"),
            Scalar::Decimal(10.0),
            "a concrete tuple rejects the virtual BLANK row"
        );
    }
}
