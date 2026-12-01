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
// aggregation
// date_time
// filter
mod financial;
// information
// logical
// math_trig
// model_info
// other
// parent_child
// statistical
// table_manipulation
mod text;
// time_intelligence
// visual

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::ast::{BinaryOp, Literal, UnaryOp};
use crate::binder::{BindError, Binder, BoundExpr};
use crate::functions::ReturnType;
use crate::model::DataModel;
use crate::storage::{ColumnKind, ModelStorage, StorageError, TableStorage};
use crate::value::{EvalError, Scalar, ScalarKey, TableColumn, TableValue, distinct_key, folded_key};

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
    // aggregation
    // date_time
    // filter
    Family { name: "financial", scalar: financial::call, table: financial::call_table },
    // information
    // logical
    // math_trig
    // model_info
    // other
    // parent_child
    // statistical
    // table_manipulation
    Family { name: "text", scalar: text::call, table: text::call_table },
    // time_intelligence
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

/// A set of column-value filters. A column with several keys is an OR; different columns are
/// ANDed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterContext {
    pub filters: BTreeMap<(usize, usize), BTreeSet<ScalarKey>>,
    /// Relationship behaviour set by `USERELATIONSHIP`/`CROSSFILTER` inside CALCULATE:
    /// relationship index -> [`RelationshipFlow`].
    pub relationships: BTreeMap<usize, RelationshipFlow>,
    /// Whole-row restrictions: a table's rows must project onto one of the constraints' tuples.
    /// They keep a multi-column filter's row combinations together, which independent per-column
    /// key sets cannot express.
    pub row_filters: BTreeMap<usize, Vec<RowConstraint>>,
}

/// A whole-row filter over `columns` of `table`: the row's projection must be one of `tuples`.
///
/// `tuples` hold folded [`ScalarKey`]s (text lowercased, the model collation) and the projected
/// row is folded the same way before it is compared.
#[derive(Clone, Debug, PartialEq)]
pub struct RowConstraint {
    pub table: usize,
    pub columns: Vec<usize>,
    pub tuples: BTreeSet<Vec<ScalarKey>>,
}

impl RowConstraint {
    /// Whether `row` projects onto one of the constraint's tuples.
    pub fn matches(&self, row: &[Scalar]) -> bool {
        let blank = Scalar::Blank;
        let projection: Vec<ScalarKey> = self.columns.iter().map(|column| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&blank)))).collect();
        self.tuples.contains(&projection)
    }
}

impl FilterContext {
    pub fn clear(&mut self) {
        self.filters.clear();
        self.row_filters.clear();
    }

    pub fn set(&mut self, table: usize, column: usize, values: impl IntoIterator<Item = ScalarKey>) {
        self.filters.insert((table, column), values.into_iter().map(|key| folded_key(&key)).collect());
    }

    pub fn remove_table(&mut self, table: usize) {
        self.filters.retain(|(t, _), _| *t != table);
        self.row_filters.remove(&table);
    }

    fn matches(&self, table: usize, column: usize, value: &Scalar) -> bool {
        match self.filters.get(&(table, column)) {
            // Filter keys and values fold text the same way, so `VALUES`/`DISTINCTCOUNT` and the
            // filters they feed agree on `"A"` and `"a"`.
            Some(values) => values.contains(&distinct_key(value)),
            None => true,
        }
    }
}

/// Per-call `CALCULATE` filter state: the columns the call has filtered, and the row constraints
/// it installed (which must survive a sibling table filter's replacement).
#[derive(Default)]
struct CallFilters {
    narrowed: BTreeSet<(usize, usize)>,
    rows: BTreeMap<usize, Vec<RowConstraint>>,
    /// Inherited column keys on the columns a `KEEPFILTERS` argument protects.
    inherited: BTreeMap<(usize, usize), BTreeSet<ScalarKey>>,
    /// Inherited row constraints that name a protected column.
    inherited_rows: BTreeMap<usize, Vec<RowConstraint>>,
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
    pub(crate) model_columns: Vec<Option<usize>>,
}

impl RowFrame {
    fn get(&self, column: usize) -> Option<&Scalar> {
        self.model_columns.iter().position(|candidate| *candidate == Some(column)).and_then(|index| self.values.get(index))
    }

    fn get_name(&self, name: &str) -> Option<Scalar> {
        self.names.iter().position(|candidate| crate::model::identifier_eq(candidate, name)).and_then(|index| self.values.get(index)).cloned()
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
        Ok(Evaluator { model, measures, storage, storage_error, counters: StorageCounters::default() })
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
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), measure_depth: 0 };
        self.eval(expr, &mut ctx)
    }

    pub fn evaluate_table(&self, expr: &BoundExpr) -> Result<TableValue, EvalError> {
        let mut ctx = Context { filters: FilterContext::default(), rows: Vec::new(), vars: Vec::new(), measure_depth: 0 };
        self.eval_table(expr, &mut ctx)
    }

    pub fn evaluate_measure(&self, name: &str, filters: FilterContext) -> Result<Scalar, EvalError> {
        let index = self.model.measure_index(name).ok_or_else(|| EvalError::new(format!("unknown measure `{name}`")))?;
        let mut ctx = Context { filters, rows: Vec::new(), vars: Vec::new(), measure_depth: 0 };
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
            BoundExpr::Variable { index, .. } => match ctx.vars.get(*index) {
                Some(VarValue::Scalar(value)) => Ok(value.clone()),
                Some(VarValue::Table(_)) => Err(EvalError::new("a table variable cannot be used as a scalar")),
                None => Err(EvalError::new(format!("variable index {index} is out of scope"))),
            },
            BoundExpr::Keyword(name) => Ok(Scalar::String(name.clone())),
            BoundExpr::VarReturn { vars, body } => {
                let saved = ctx.vars.len();
                for var in vars {
                    let value = match self.eval_var_initializer(&var.expr, ctx) {
                        Ok(value) => value,
                        Err(error) => {
                            // A failed initializer must not leave earlier variables behind: an
                            // `IFERROR` fallback declares its own VAR at the same index.
                            ctx.vars.truncate(saved);
                            return Err(error);
                        }
                    };
                    ctx.vars.push(value);
                }
                let result = self.eval(body, ctx);
                ctx.vars.truncate(saved);
                result
            }
        }
    }

    /// Evaluates a `VAR` initializer as a table when it is one, otherwise as a scalar.
    fn eval_var_initializer(&self, expr: &BoundExpr, ctx: &mut Context) -> Result<VarValue, EvalError> {
        if self.initializer_is_table(expr, ctx) {
            return self.eval_table(expr, ctx).map(VarValue::Table);
        }
        self.eval(expr, ctx).map(VarValue::Scalar)
    }

    /// Whether a `VAR` initializer produces a table, resolving aliases to the active bindings.
    fn initializer_is_table(&self, expr: &BoundExpr, ctx: &Context) -> bool {
        self.initializer_is_table_with(expr, ctx, &[])
    }

    /// [`Self::initializer_is_table`] with the kinds of `pending` local declarations known.
    ///
    /// `pending[i]` is the kind of the variable at index `ctx.vars.len() + i`, which is how a
    /// nested `VAR..RETURN` resolves an alias to a local declaration before it is installed.
    fn initializer_is_table_with(&self, expr: &BoundExpr, ctx: &Context, pending: &[bool]) -> bool {
        match expr {
            BoundExpr::Variable { index, .. } => {
                let base = ctx.vars.len();
                if *index >= base {
                    pending.get(*index - base).copied().unwrap_or(false)
                } else {
                    matches!(ctx.vars.get(*index), Some(VarValue::Table(_)))
                }
            }
            BoundExpr::VarReturn { vars, body } => {
                let mut kinds: Vec<bool> = Vec::with_capacity(vars.len());
                for var in vars {
                    let mut scope = pending.to_vec();
                    scope.extend_from_slice(&kinds);
                    kinds.push(self.initializer_is_table_with(&var.expr, ctx, &scope));
                }
                let mut scope = pending.to_vec();
                scope.extend_from_slice(&kinds);
                self.initializer_is_table_with(body, ctx, &scope)
            }
            other => is_table_expression(other),
        }
    }

    /// DAX context transition: the current row context becomes an equivalent filter context.
    ///
    /// `CALCULATE`/`CALCULATETABLE` and measure references both start from this context: the
    /// innermost row frame's model columns become single-value filters and the caller then
    /// evaluates with the row frames cleared. Computed columns (`ADDCOLUMNS`/`SELECTCOLUMNS`)
    /// carry no model column, so they contribute no filter.
    pub(crate) fn transitioned_filters(&self, ctx: &Context) -> FilterContext {
        let mut filters = ctx.filters.clone();
        // Every row frame in scope contributes, not only the innermost one: nested iterators over
        // two dimensions restrict the measure by both current rows.
        let mut transitioned: BTreeSet<(usize, usize)> = BTreeSet::new();
        for frame in &ctx.rows {
            let Some(table) = frame.lineage else { continue };
            if self.model.tables.get(table).is_none() {
                continue;
            }
            for (index, column) in frame.model_columns.iter().enumerate() {
                let (Some(column), Some(value)) = (column, frame.values.get(index)) else { continue };
                let key = folded_key(&ScalarKey::from(value));
                if transitioned.insert((table, *column)) {
                    // The row value replaces the outer filter for this column, including its
                    // coordinate in a whole-row constraint, as a CALCULATE predicate does.
                    forget_row_column(&mut filters, table, *column);
                    filters.set(table, *column, [ScalarKey::from(value)]);
                } else {
                    // Two frames on the same column intersect, as two filter arguments do.
                    let keeps = filters.filters.get(&(table, *column)).is_some_and(|keys| keys.contains(&key));
                    filters.filters.insert((table, *column), if keeps { BTreeSet::from([key]) } else { BTreeSet::new() });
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
        let filters = self.transitioned_filters(ctx);
        let mut inner = Context { filters, rows: Vec::new(), vars: Vec::new(), measure_depth: depth + 1 };
        self.eval(expr, &mut inner)
    }

    pub(crate) fn column_value(&self, table: usize, column: usize, ctx: &mut Context) -> Result<Scalar, EvalError> {
        // A projection frame may carry the table's lineage but omit the requested column
        // (`VALUES(Sales[Region])` inside `SUMX(Sales, …)`): keep looking outward for the
        // innermost frame that supplies both, and prefer it over a filter.
        for frame in ctx.rows.iter().rev() {
            if frame.lineage == Some(table)
                && let Some(value) = frame.get(column)
            {
                return Ok(value.clone());
            }
        }
        if let Some(values) = ctx.filters.filters.get(&(table, column))
            && values.len() == 1
        {
            return values.iter().next().map(scalar_from_key).ok_or_else(|| EvalError::new("empty filter"));
        }
        Err(EvalError::new("a column reference needs a row or a single-value filter context"))
    }

    pub(crate) fn unqualified_column(&self, name: &str, ctx: &mut Context) -> Result<Scalar, EvalError> {
        for frame in ctx.rows.iter().rev() {
            if let Some(value) = frame.get_name(name) {
                return Ok(value);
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
        if let Some(constraints) = filters.row_filters.get(&table) {
            for constraint in constraints {
                rows.retain(|row| {
                    let blank = Scalar::Blank;
                    let projection: Vec<ScalarKey> = constraint
                        .columns
                        .iter()
                        .map(|column| folded_key(&ScalarKey::from(table_storage.value(*column, *row).as_ref().unwrap_or(&blank))))
                        .collect();
                    constraint.tuples.contains(&projection)
                });
            }
        }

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
            let keys: BTreeSet<ScalarKey> = other_rows
                .iter()
                .filter_map(|row| storage.value(other, other_column, *row))
                .filter_map(|value| crate::value::join_key(&value))
                .collect();
            let mut retained = Vec::with_capacity(rows.len());
            for row in rows {
                let Some(value) = storage.value(table, self_column, row) else { continue };
                let Some(key) = crate::value::join_key(&value) else { continue };
                // A BLANK foreign key never joins a one-side row, whatever the related table
                // holds: it is an orphan, exactly as `column_field_value` reads it.
                if key == ScalarKey::Blank {
                    continue;
                }
                if keys.contains(&key) {
                    retained.push(row);
                }
            }
            rows = retained;
        }
        Some(rows)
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
        // A relationship chain can lead back to a table already being filtered (bidirectional
        // pairs, or a cycle of single-direction relationships). Stop at the cycle: the direct
        // filters on the other table still apply to it, but re-entering here adds nothing.
        if !visited.insert(table) {
            return TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), Vec::new())
                .with_lineage(table);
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
                model_table.columns.iter().enumerate().all(|(column, _)| row.get(column).is_none_or(|value| filters.matches(table, column, value)))
                    && filters.row_filters.get(&table).is_none_or(|constraints| constraints.iter().all(|constraint| constraint.matches(row)))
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
            let keys: BTreeSet<ScalarKey> = self
                .table_inner(other, filters, visited)
                .rows
                .iter()
                .filter_map(|row| row.get(other_col))
                .filter_map(crate::value::join_key)
                .collect();
            rows.retain(|row| {
                let Some(value) = row.get(self_col) else { return false };
                let Some(key) = crate::value::join_key(value) else { return false };
                // A BLANK foreign key never joins, so it is never in the related key set.
                key != ScalarKey::Blank && keys.contains(&key)
            });
        }

        visited.remove(&table);
        TableValue::new(model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect(), rows).with_lineage(table)
    }

    /// Whether `table`, or any table reachable from it over active relationships, has a filter.
    /// This lets filters propagate across several hops (`Sales -> Products -> Category`).
    fn table_has_filter(&self, table: usize, filters: &FilterContext, visited: &mut BTreeSet<usize>) -> bool {
        if !visited.insert(table) {
            return false;
        }
        if filters.filters.keys().any(|(filtered, _)| *filtered == table)
            || filters.row_filters.get(&table).is_some_and(|constraints| !constraints.is_empty())
        {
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
                // A table constructor holds either scalars (`{ 1, 2 }`, one column) or row tuples
                // (`{ (1, 2), (3, 4) }`); every row must have the same width.
                let mut width: Option<usize> = None;
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let row = match item {
                        BoundExpr::Tuple(values) => values.iter().map(|value| self.eval(value, ctx)).collect::<Result<Vec<_>, _>>()?,
                        other => vec![self.eval(other, ctx)?],
                    };
                    match width {
                        Some(width) if row.len() != width => {
                            return Err(EvalError::new("a table constructor row has the wrong number of values"));
                        }
                        _ => width = Some(row.len()),
                    }
                    rows.push(row);
                }
                let columns = match width {
                    Some(1) | None => vec![TableColumn { name: "Value".into() }],
                    Some(width) => (1..=width).map(|index| TableColumn { name: format!("Value{index}") }).collect(),
                };
                Ok(TableValue::new(columns, rows))
            }
            BoundExpr::Variable { index, .. } => match ctx.vars.get(*index) {
                Some(VarValue::Table(table)) => Ok(table.clone()),
                Some(VarValue::Scalar(_)) => Err(EvalError::new("a scalar variable cannot be used as a table")),
                None => Err(EvalError::new(format!("variable index {index} is out of scope"))),
            },
            BoundExpr::VarReturn { vars, body } => {
                let saved = ctx.vars.len();
                for var in vars {
                    let value = match self.eval_var_initializer(&var.expr, ctx) {
                        Ok(value) => value,
                        Err(error) => {
                            ctx.vars.truncate(saved);
                            return Err(error);
                        }
                    };
                    ctx.vars.push(value);
                }
                let result = self.eval_table(body, ctx);
                ctx.vars.truncate(saved);
                result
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
                let mut filters = self.transitioned_filters(ctx);
                // Every column a KEEPFILTERS argument in this call names: an ordinary predicate on
                // one of them intersects with the inherited filter instead of replacing it, which
                // makes the result independent of the argument order.
                let mut keep: BTreeSet<(usize, usize)> = BTreeSet::new();
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.collect_keep_columns(arg, &mut keep, ctx);
                    }
                }
                let mut call = CallFilters::default();
                // DAX applies the removal modifiers to the outer context before it intersects the
                // other filters, so the answer never depends on the order of the arguments.
                for arg in &args[1..] {
                    if is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, &keep, &mut call, ctx)?;
                    }
                }
                // The state a KEEPFILTERS argument protects: a table filter later in the call
                // replaces inherited filters except these columns and constraints.
                call.inherited = filters.filters.iter().filter(|(key, _)| keep.contains(key)).map(|(key, keys)| (*key, keys.clone())).collect();
                call.inherited_rows = filters
                    .row_filters
                    .iter()
                    .filter(|(table, constraints)| {
                        constraints.iter().any(|constraint| constraint.columns.iter().any(|column| keep.contains(&(**table, *column))))
                    })
                    .map(|(table, constraints)| (*table, constraints.clone()))
                    .collect();
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, &keep, &mut call, ctx)?;
                    }
                }
                let mut inner = Context { filters, rows: Vec::new(), vars: ctx.vars.clone(), measure_depth: ctx.measure_depth };
                return self.eval(&args[0], &mut inner);
            }
            "CALCULATETABLE" => return Err(EvalError::new("CALCULATETABLE returns a table and cannot be used as a scalar")),
            "FILTER" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
                let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
                let mut rows = Vec::new();
                for row in &table.rows {
                    ctx.rows.push(frame_for(self, &table, row));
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
            "SELECTEDVALUE" => return self.selected_value(args, ctx),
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

    #[allow(clippy::cognitive_complexity)] // a flat dispatcher: each arm is one table function
    fn call_table(&self, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
        match name.to_ascii_uppercase().as_str() {
            "FILTER" => {
                let table = self.eval_table(args.first().ok_or_else(|| EvalError::new("FILTER needs a table"))?, ctx)?;
                let predicate = args.get(1).ok_or_else(|| EvalError::new("FILTER needs a predicate"))?;
                let mut rows = Vec::new();
                for row in &table.rows {
                    ctx.rows.push(frame_for(self, &table, row));
                    let keep =
                        self.eval(predicate, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("FILTER predicate is not Boolean")));
                    ctx.rows.pop();
                    if keep? {
                        rows.push(row.clone());
                    }
                }
                // Keep the source lineage: CALCULATE table filters and downstream iterators need
                // to know which model table these rows came from.
                Ok(TableValue::new(table.columns, rows).with_lineage_if(table.lineage))
            }
            "CALCULATETABLE" => {
                let mut filters = self.transitioned_filters(ctx);
                // Every column a KEEPFILTERS argument in this call names: an ordinary predicate on
                // one of them intersects with the inherited filter instead of replacing it, which
                // makes the result independent of the argument order.
                let mut keep: BTreeSet<(usize, usize)> = BTreeSet::new();
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.collect_keep_columns(arg, &mut keep, ctx);
                    }
                }
                let mut call = CallFilters::default();
                // DAX applies the removal modifiers to the outer context before it intersects the
                // other filters, so the answer never depends on the order of the arguments.
                for arg in &args[1..] {
                    if is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, &keep, &mut call, ctx)?;
                    }
                }
                // The state a KEEPFILTERS argument protects: a table filter later in the call
                // replaces inherited filters except these columns and constraints.
                call.inherited = filters.filters.iter().filter(|(key, _)| keep.contains(key)).map(|(key, keys)| (*key, keys.clone())).collect();
                call.inherited_rows = filters
                    .row_filters
                    .iter()
                    .filter(|(table, constraints)| {
                        constraints.iter().any(|constraint| constraint.columns.iter().any(|column| keep.contains(&(**table, *column))))
                    })
                    .map(|(table, constraints)| (*table, constraints.clone()))
                    .collect();
                for arg in &args[1..] {
                    if !is_removal_modifier(arg) {
                        self.apply_filter(arg, &mut filters, &keep, &mut call, ctx)?;
                    }
                }
                let mut inner = Context { filters, rows: Vec::new(), vars: ctx.vars.clone(), measure_depth: ctx.measure_depth };
                self.eval_table(&args[0], &mut inner)
            }
            "RELATEDTABLE" => {
                let argument = args.first().ok_or_else(|| EvalError::new("RELATEDTABLE needs a table"))?;
                // `RELATEDTABLE ( t )` is `CALCULATETABLE ( t )`: every active row frame joins the
                // filter context, not only the innermost one.
                let transitioned = self.transitioned_filters(ctx);
                // A plain model table over a row context needs no materialized source table: the
                // index gives the matching row ids directly.
                if let BoundExpr::Table(lineage) = argument
                    && let Some(frame) = ctx.rows.last()
                    && let Some(frame_table) = frame.lineage
                    && let Some(rows) = self.related_table_via_index(*lineage, frame_table, frame, &transitioned)
                {
                    let columns = self
                        .model
                        .tables
                        .get(*lineage)
                        .map(|table| table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect())
                        .unwrap_or_default();
                    return Ok(TableValue::new(columns, rows).with_lineage(*lineage));
                }
                let table = match argument {
                    BoundExpr::Table(lineage) => self.table(*lineage, &transitioned),
                    _ => {
                        let mut inner =
                            Context { filters: transitioned.clone(), rows: Vec::new(), vars: ctx.vars.clone(), measure_depth: ctx.measure_depth };
                        self.eval_table(argument, &mut inner)?
                    }
                };
                let Some(frame) = ctx.rows.last() else {
                    // With no row context `RELATEDTABLE ( t )` is the table in the current
                    // context, exactly like `CALCULATETABLE ( t )`.
                    return Ok(table);
                };
                let Some(frame_table) = frame.lineage else {
                    return Err(EvalError::new("RELATEDTABLE needs a row context over a model table"));
                };
                let Some(lineage) = table.lineage else {
                    return Err(EvalError::new("RELATEDTABLE needs a model table"));
                };
                for relationship in &self.model.relationships {
                    if relationship.inactive {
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
                    let rows = table.rows.iter().filter(|row| row.get(row_col).is_some_and(|value| value.strict_eq(&key))).cloned().collect();
                    return Ok(TableValue::new(table.columns, rows).with_lineage(lineage));
                }
                Err(EvalError::new("no active relationship for RELATEDTABLE"))
            }
            "ALL" | "ALLNOBLANKROW" => {
                // ALL removes the target's filters from the context it reads the table in; the
                // outer filters on other tables (and the relationships they propagate through)
                // stay, as DAX defines. ALLSELECTED is different by design: it keeps them.
                let drop_blanks = name.eq_ignore_ascii_case("ALLNOBLANKROW");
                let mut filters = ctx.filters.clone();
                // `ALL` takes either one table or several columns of one table, never a mix;
                // their distinct combinations are projected together.
                let mut columns: Vec<(usize, usize)> = Vec::new();
                for arg in args {
                    match arg {
                        BoundExpr::Column { table, column } => columns.push((*table, *column)),
                        BoundExpr::Table(_) if args.len() == 1 => {}
                        BoundExpr::Table(_) => return Err(mixed_all_error(name)),
                        _ => return Err(EvalError::new(format!("{name} needs a table or column reference"))),
                    }
                }
                if !columns.is_empty() && columns.iter().any(|(table, _)| *table != columns[0].0) {
                    return Err(mixed_all_error(name));
                }
                if !columns.is_empty() && columns.iter().all(|(table, _)| *table == columns[0].0) {
                    let table = columns[0].0;
                    for (table, column) in &columns {
                        filters.filters.remove(&(*table, *column));
                        forget_row_column(&mut filters, *table, *column);
                    }
                    let source = self.table(table, &filters);
                    let names: Vec<TableColumn> = columns
                        .iter()
                        .map(|(_, column)| TableColumn { name: source.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default() })
                        .collect();
                    let rows: Vec<Vec<Scalar>> = source
                        .rows
                        .iter()
                        .map(|row| columns.iter().map(|(_, column)| row.get(*column).cloned().unwrap_or(Scalar::Blank)).collect())
                        .filter(|row: &Vec<Scalar>| !drop_blanks || row.iter().all(|value| !value.is_blank()))
                        .collect();
                    return Ok(TableValue::new(names, rows).distinct_rows().with_lineage(table));
                }
                let arg = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a table or column")))?;
                match arg {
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
                // `VALUES ( <Table> )` keeps duplicate rows; only `DISTINCT` deduplicates.
                if name.eq_ignore_ascii_case("DISTINCT") {
                    return Ok(table.distinct_rows());
                }
                Ok(table)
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
                // ADDCOLUMNS keeps the source mapping and gives every appended value no model
                // column: a computed `"Amount"` is not `Sales[Amount]` for context transition.
                let mut column_map = if select || table.lineage.is_none() {
                    None
                } else {
                    Some(table.column_lineage.clone().filter(|mapping| mapping.len() == table.columns.len()).unwrap_or_else(|| {
                        table.columns.iter().map(|column| table.lineage.and_then(|lineage| self.model.column_index(lineage, &column.name))).collect()
                    }))
                };
                let mut expressions = Vec::new();
                for pair in args[1..].chunks(2) {
                    let name = match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
                        _ => return Err(EvalError::new("column name must be a string literal")),
                    };
                    let expr = pair.get(1).ok_or_else(|| EvalError::new("column needs an expression"))?;
                    columns.push(TableColumn { name });
                    if let Some(mapping) = &mut column_map {
                        mapping.push(None);
                    }
                    expressions.push(expr);
                }
                let mut rows = Vec::new();
                for row in &table.rows {
                    ctx.rows.push(frame_for(self, &table, row));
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
                    // Propagate only after the inner frame is gone, so an `IFERROR` handler does
                    // not read this computed row as the enclosing iterator's row.
                    ctx.rows.pop();
                    if let Some(error) = failure {
                        return Err(error);
                    }
                    rows.push(out);
                }
                // A projected table's columns are new names, so it loses the source lineage; the
                // added-columns form keeps it and the per-column model mapping.
                let result = TableValue::new(columns, rows).with_lineage_if(if select { None } else { table.lineage });
                Ok(match column_map {
                    Some(mapping) => result.with_column_lineage(mapping),
                    None => result,
                })
            }
            "UNION" => {
                let tables = args.iter().map(|arg| self.eval_table(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
                let mut tables = tables.into_iter();
                let Some(first) = tables.next() else { return Ok(TableValue::new(Vec::new(), Vec::new())) };
                let mut rows = first.rows.clone();
                let lineage = first.lineage;
                let mut mapping = self.table_model_columns(&first, lineage.unwrap_or(0));
                let mut same_columns = true;
                for table in tables {
                    if table.columns.len() != first.columns.len() {
                        return Err(EvalError::new("UNION requires tables with the same number of columns"));
                    }
                    if table.lineage != lineage
                        || !table.columns.iter().zip(&first.columns).all(|(left, right)| left.name.eq_ignore_ascii_case(&right.name))
                    {
                        same_columns = false;
                    } else {
                        let other = self.table_model_columns(&table, lineage.unwrap_or(0));
                        for (left, right) in mapping.iter_mut().zip(other) {
                            if *left != right {
                                *left = None;
                            }
                        }
                    }
                    rows.extend(table.rows);
                }
                // Only keep lineage when every input identifies the same base column at that
                // position; a mix of computed values leaves the position without lineage.
                let lineage = if same_columns && lineage.is_some() { lineage } else { None };
                let result = TableValue::new(first.columns, rows).with_lineage_if(lineage);
                Ok(if lineage.is_some() { result.with_column_lineage(mapping) } else { result })
            }
            "INTERSECT" | "EXCEPT" => {
                let left = self.eval_table(args.first().ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
                let right = self.eval_table(args.get(1).ok_or_else(|| EvalError::new("needs two tables"))?, ctx)?;
                let right_keys: BTreeSet<Vec<ScalarKey>> = right.rows.iter().map(|row| row.iter().map(ScalarKey::from).collect()).collect();
                let keep = name.eq_ignore_ascii_case("INTERSECT");
                let lineage = left.lineage;
                let rows: Vec<Vec<Scalar>> = left
                    .rows
                    .into_iter()
                    .filter(|row| {
                        let key: Vec<ScalarKey> = row.iter().map(ScalarKey::from).collect();
                        right_keys.contains(&key) == keep
                    })
                    .collect();
                Ok(TableValue::new(left.columns, rows).with_lineage_if(lineage))
            }
            "CROSSJOIN" => {
                let tables = args.iter().map(|arg| self.eval_table(arg, ctx)).collect::<Result<Vec<_>, _>>()?;
                let Some(first) = tables.first() else {
                    return Err(EvalError::new("CROSSJOIN needs tables"));
                };
                // Fold the Cartesian product over every operand: the catalog accepts more than two.
                let mut columns = Vec::new();
                let mut seen: BTreeSet<String> = BTreeSet::new();
                for table in &tables {
                    for column in &table.columns {
                        if !seen.insert(column.name.to_lowercase()) {
                            return Err(EvalError::new(format!("CROSSJOIN operands share the column `{}`", column.name)));
                        }
                    }
                    columns.extend(table.columns.clone());
                }
                if tables.iter().any(|table| table.rows.is_empty()) {
                    return Ok(TableValue::new(columns, Vec::new()));
                }
                let expected_rows = tables.iter().fold(1usize, |total, table| total.saturating_mul(table.rows.len()));
                if expected_rows.saturating_mul(columns.len()) > MAX_TABLE_CELLS {
                    return Err(EvalError::new(format!(
                        "CROSSJOIN result would have {expected_rows} rows x {} columns, over the {MAX_TABLE_CELLS}-cell limit",
                        columns.len()
                    )));
                }
                let mut rows: Vec<Vec<Scalar>> = vec![Vec::new()];
                for table in &tables {
                    let mut joined = Vec::with_capacity(rows.len().saturating_mul(table.rows.len()));
                    for row in &rows {
                        for next in &table.rows {
                            let mut combined = row.clone();
                            combined.extend(next.clone());
                            joined.push(combined);
                        }
                    }
                    rows = joined;
                }
                let _ = first;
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
                    ctx.rows.push(frame_for(self, &table, row));
                    let mut keys = Vec::with_capacity(pairs.len());
                    let mut failure = None;
                    for (expr, _) in &pairs {
                        match self.eval(expr, ctx) {
                            Ok(key) => keys.push(key),
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                    // The frame must be gone before the error propagates: an `IFERROR` handler
                    // continues in this context and would otherwise read this row.
                    ctx.rows.pop();
                    if let Some(error) = failure {
                        return Err(error);
                    }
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
                Ok(TableValue::new(table.columns, rows).with_lineage_if(table.lineage))
            }
            "DATATABLE" => {
                // The final argument is a table constructor of rows; earlier pairs describe columns.
                let Some(last) = args.last() else { return Err(EvalError::new("DATATABLE needs rows")) };
                let BoundExpr::TableConstructor(rows) = last else {
                    return Err(EvalError::new("DATATABLE rows must be a table constructor"));
                };
                let mut columns = Vec::new();
                let mut types: Vec<String> = Vec::new();
                for pair in args[..args.len() - 1].chunks(2) {
                    if let Some(BoundExpr::Literal(Literal::String(name))) = pair.first() {
                        columns.push(TableColumn { name: name.clone() });
                        let declared = match pair.get(1) {
                            Some(BoundExpr::Keyword(kind)) => kind.clone(),
                            Some(BoundExpr::Literal(Literal::String(kind))) => kind.clone(),
                            _ => String::new(),
                        };
                        types.push(declared);
                    }
                }
                let mut out = Vec::new();
                for row in rows {
                    // The documented brace form `{ { "Small", 1 }, … }` parses each row as a
                    // table constructor; the parenthesized form is a tuple.
                    let (BoundExpr::Tuple(values) | BoundExpr::TableConstructor(values)) = row else { continue };
                    if values.len() != columns.len() {
                        return Err(EvalError::new("DATATABLE row width does not match the column count"));
                    }
                    let mut cells = values.iter().map(|value| self.eval(value, ctx)).collect::<Result<Vec<_>, _>>()?;
                    for (cell, declared) in cells.iter_mut().zip(&types) {
                        *cell = datatable_value(cell.clone(), declared)?;
                    }
                    out.push(cells);
                }
                Ok(TableValue::new(columns, out))
            }
            "TREATAS" => {
                // As a table function, TREATAS returns the source rows whose values exist in the
                // target columns, with the source columns renamed to the targets.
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
                let mut rows = Vec::new();
                if same_table {
                    let (table, _) = resolved[0];
                    let positions: Vec<usize> = resolved.iter().map(|(_, column)| *column).collect();
                    let Some(model_table) = self.model.tables.get(table) else {
                        return Err(EvalError::new("TREATAS targets an unknown table"));
                    };
                    let domain: BTreeSet<Vec<ScalarKey>> = model_table
                        .rows
                        .iter()
                        .map(|row| positions.iter().map(|column| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&Scalar::Blank)))).collect())
                        .collect();
                    for row in &source.rows {
                        let tuple: Vec<ScalarKey> =
                            (0..targets.len()).map(|index| folded_key(&ScalarKey::from(row.get(index).unwrap_or(&Scalar::Blank)))).collect();
                        if domain.contains(&tuple) {
                            rows.push(row.clone());
                        }
                    }
                    let columns = positions
                        .iter()
                        .map(|column| TableColumn { name: model_table.columns.get(*column).map(|column| column.name.clone()).unwrap_or_default() })
                        .collect();
                    return Ok(TableValue::new(columns, rows).with_lineage(table));
                }
                // Targets in different tables cannot be paired; each column keeps its own domain.
                let mut domains: Vec<BTreeSet<ScalarKey>> = Vec::with_capacity(resolved.len());
                for (table, column) in &resolved {
                    let Some(model_table) = self.model.tables.get(*table) else {
                        return Err(EvalError::new("TREATAS targets an unknown table"));
                    };
                    domains
                        .push(model_table.rows.iter().map(|row| folded_key(&ScalarKey::from(row.get(*column).unwrap_or(&Scalar::Blank)))).collect());
                }
                for row in &source.rows {
                    let keep = (0..targets.len())
                        .all(|index| domains[index].contains(&folded_key(&ScalarKey::from(row.get(index).unwrap_or(&Scalar::Blank)))));
                    if keep {
                        rows.push(row.clone());
                    }
                }
                let columns = resolved
                    .iter()
                    .map(|(table, column)| {
                        let name = self
                            .model
                            .tables
                            .get(*table)
                            .and_then(|model| model.columns.get(*column))
                            .map(|column| column.name.clone())
                            .unwrap_or_default();
                        TableColumn { name }
                    })
                    .collect();
                Ok(TableValue::new(columns, rows))
            }
            _ => self.call_categories_table(name, args, ctx).unwrap_or_else(|| Err(EvalError::not_implemented(name))),
        }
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
            ctx.rows.push(frame_for(self, &table, row));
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
                // The winning value keeps its own type, so a DateTime column answers a DateTime
                // and an integer column an Integer. Only numbers compete: text and logicals are
                // not observations, and a promoted column keeps the row path where that rule
                // lives.
                if !matches!(kind, ColumnKind::Integer | ColumnKind::Currency | ColumnKind::Decimal | ColumnKind::DateTime) {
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

    /// The model column of each output column: an explicit mapping wins, otherwise names are
    /// matched against the table's model columns (the legacy fallback).
    fn table_model_columns(&self, table: &TableValue, table_index: usize) -> Vec<Option<usize>> {
        match &table.column_lineage {
            Some(mapping) if mapping.len() == table.columns.len() => mapping.clone(),
            _ => table.columns.iter().map(|column| self.model.column_index(table_index, &column.name)).collect(),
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

    /// `SELECTEDVALUE ( column [, alternative] )`: the single distinct value the column has in the
    /// current filter context, or the alternative when the context leaves none or several.
    ///
    /// A scalar column lookup only answers inside a row context or with a single-key filter, so
    /// the visible values are read through the same column path the aggregates use.
    fn selected_value(&self, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
        let column = args.first().ok_or_else(|| EvalError::new("SELECTEDVALUE needs a column"))?;
        let fallback = |evaluator: &Self, ctx: &mut Context| match args.get(1) {
            Some(alternative) => evaluator.eval(alternative, ctx),
            None => Ok(Scalar::Blank),
        };
        let values = match self.resolve_column(column) {
            Some((table, column)) => match self.storage_distinct_values(table, column, &ctx.filters) {
                Some(values) => values,
                None => self.table(table, &ctx.filters).column(column),
            },
            // A column reference is the documented form; any other expression keeps the scalar
            // path so a single row value still answers.
            None => match self.eval(column, ctx) {
                Ok(value) if !value.is_blank() => return Ok(value),
                _ => return fallback(self, ctx),
            },
        };
        // The distinctness rule is the model collation's (`"A"`/`"a"` are one value), so a column
        // that holds one value in any spelling is selected.
        let distinct: BTreeSet<ScalarKey> = values.iter().map(distinct_key).collect();
        match (distinct.len(), values.first()) {
            (1, Some(value)) => Ok(value.clone()),
            _ => fallback(self, ctx),
        }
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

    /// Collects the columns any `KEEPFILTERS` argument of this `CALCULATE` call names.
    ///
    /// Those columns intersect with the inherited filter instead of replacing it, so the answer
    /// does not depend on the order of the filter arguments.
    fn collect_keep_columns(&self, expr: &BoundExpr, keep: &mut BTreeSet<(usize, usize)>, ctx: &Context) {
        // Only a KEEPFILTERS argument marks columns; an ordinary predicate replaces the inherited
        // filter on its column as before.
        if let BoundExpr::Call { spec, args } = expr
            && spec.name == "KEEPFILTERS"
            && let Some(inner) = args.first()
        {
            self.collect_keep_columns_inner(inner, keep, ctx);
        }
    }

    /// The columns one `KEEPFILTERS` argument constrains.
    fn collect_keep_columns_inner(&self, expr: &BoundExpr, keep: &mut BTreeSet<(usize, usize)>, ctx: &Context) {
        match expr {
            BoundExpr::Call { spec, args } if spec.name == "KEEPFILTERS" => {
                if let Some(inner) = args.first() {
                    self.collect_keep_columns_inner(inner, keep, ctx);
                }
            }
            BoundExpr::Binary {
                op: BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge | BinaryOp::In,
                left,
                right,
            } => {
                if let Some(column) = self.resolve_column(left) {
                    keep.insert(column);
                }
                if let Some(column) = self.resolve_column(right) {
                    keep.insert(column);
                }
            }
            BoundExpr::Call { spec, args } if spec.name == "TREATAS" => {
                for target in &args[1..] {
                    if let Some(column) = self.resolve_column(target) {
                        keep.insert(column);
                    }
                }
            }
            BoundExpr::Variable { index, .. } => {
                // A table variable defined earlier in the CALL's scope emits its columns; resolve
                // them now so argument order cannot drop an inherited tuple coordinate.
                if let Some(crate::eval::VarValue::Table(table)) = ctx.vars.get(*index)
                    && let Some(lineage) = table.lineage
                    && !table.columns.is_empty()
                {
                    // Use the explicit per-column mapping: a computed column named like a model
                    // column must not protect that model column.
                    for model_column in self.table_model_columns(table, lineage).into_iter().flatten() {
                        keep.insert((lineage, model_column));
                    }
                }
            }
            BoundExpr::Table(table) => {
                if let Some(model_table) = self.model.tables.get(*table) {
                    for column in 0..model_table.columns.len() {
                        keep.insert((*table, column));
                    }
                }
            }
            other => {
                // A wrapped table filter (`VALUES(col)`, `FILTER(ALL(T), …)`) protects every column
                // it emits, so its own restrictions survive an earlier sibling replacement.
                if let Some((table, columns)) = self.emitted_columns(other) {
                    for column in columns {
                        keep.insert((table, column));
                    }
                }
            }
        }
    }

    /// The model columns a bound table expression emits, when they are statically known.
    fn emitted_columns(&self, expr: &BoundExpr) -> Option<(usize, Vec<usize>)> {
        match expr {
            BoundExpr::Table(table) => {
                let model_table = self.model.tables.get(*table)?;
                Some((*table, (0..model_table.columns.len()).collect()))
            }
            BoundExpr::Call { spec, args } if spec.name == "VALUES" || spec.name == "DISTINCT" => match args.first() {
                Some(BoundExpr::Column { table, column }) => Some((*table, vec![*column])),
                Some(inner) => self.emitted_columns(inner),
                None => None,
            },
            BoundExpr::Call { spec, args } if spec.name == "FILTER" => self.emitted_columns(args.first()?),
            // INTERSECT/EXCEPT keep the first operand's columns and lineage; a KEEPFILTERS around
            // one protects those columns from an earlier sibling replacement.
            BoundExpr::Call { spec, args } if spec.name == "INTERSECT" || spec.name == "EXCEPT" => self.emitted_columns(args.first()?),
            BoundExpr::Call { spec, args } if spec.name == "ALL" || spec.name == "REMOVEFILTERS" || spec.name == "ALLEXCEPT" => {
                if args.first().is_some_and(|arg| self.resolve_column(arg).is_some()) {
                    // `ALL(T[A], T[B])` emits both columns; a KEEPFILTERS around it protects each.
                    let mut table = None;
                    let mut columns = Vec::new();
                    for arg in args {
                        let (arg_table, column) = self.resolve_column(arg)?;
                        if table.is_some_and(|table| table != arg_table) {
                            return None;
                        }
                        table = Some(arg_table);
                        columns.push(column);
                    }
                    table.map(|table| (table, columns))
                } else {
                    self.emitted_columns(args.first()?)
                }
            }
            BoundExpr::Call { spec, args } if spec.name == "TREATAS" => {
                let mut table = None;
                let mut columns = Vec::new();
                for target in &args[1..] {
                    let (target_table, target_column) = self.resolve_column(target)?;
                    if table.is_some_and(|table| table != target_table) {
                        return None;
                    }
                    table = Some(target_table);
                    columns.push(target_column);
                }
                table.map(|table| (table, columns))
            }
            _ => None,
        }
    }

    /// Whether a `CALCULATE` argument is a removal modifier (`ALL`, `REMOVEFILTERS`, `ALLEXCEPT`):
    /// those narrow the outer context first, whatever their position in the call.
    ///
    /// `call.narrowed` records the columns this call has already filtered, so a second predicate on
    /// the same column intersects with the first instead of replacing it. `keep` holds the columns
    /// any `KEEPFILTERS` argument names: a predicate on one of those intersects even when it runs
    /// first, so the result does not depend on the argument order.
    fn apply_filter(
        &self,
        expr: &BoundExpr,
        filters: &mut FilterContext,
        keep: &BTreeSet<(usize, usize)>,
        call: &mut CallFilters,
        ctx: &mut Context,
    ) -> Result<(), EvalError> {
        match expr {
            BoundExpr::Binary { op, left, right }
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge) =>
            {
                // DAX boolean filters accept every comparison operator, not just equality. The
                // column may be on either side; reverse the operator when it is on the right.
                let (table, column, value_expr, comparison) = match (&**left, &**right) {
                    // A value expression that itself references a column (`Sales[A] > Sales[B]`)
                    // has to be evaluated per row; the direct path has no row context yet.
                    (BoundExpr::Column { table, column }, value) if self.predicate_table(value).is_none() => (*table, *column, value, *op),
                    (value, BoundExpr::Column { table, column }) if self.predicate_table(value).is_none() => {
                        (*table, *column, value, reverse_comparison(*op))
                    }
                    _ => return self.apply_predicate_filter(expr, filters, keep, call, ctx),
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
                apply_column_filter(filters, keep, call, table, column, keys);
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
                apply_column_filter(filters, keep, call, *table, *column, keys);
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
                let mut resolved: Vec<(usize, usize)> = Vec::with_capacity(targets.len());
                for (index, column_expr) in targets.iter().enumerate() {
                    let Some((target_table, target_column)) = self.resolve_column(column_expr) else {
                        return Err(EvalError::new("TREATAS needs column references"));
                    };
                    resolved.push((target_table, target_column));
                    let position = index;
                    let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
                    apply_column_filter(filters, keep, call, target_table, target_column, keys);
                }
                // The source rows are tuples: mapping two columns with independent key sets would
                // admit combinations the source table does not contain.
                // Targets may name different tables. A row constraint reads one table's columns,
                // so each table's part of the mapping becomes its own constraint; pairing across
                // tables cannot be expressed as a single table's row restriction.
                let mut by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                for (position, (target_table, _)) in resolved.iter().enumerate() {
                    by_table.entry(*target_table).or_default().push(position);
                }
                for (target_table, positions) in by_table {
                    let mut tuples: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
                    for row in &table.rows {
                        tuples.insert(
                            positions.iter().map(|position| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect(),
                        );
                    }
                    let columns = resolved.iter().filter(|(table, _)| *table == target_table).map(|(_, column)| *column).collect();
                    let constraint = RowConstraint { table: target_table, columns, tuples };
                    filters.row_filters.entry(target_table).or_default().push(constraint.clone());
                    call.rows.entry(target_table).or_default().push(constraint);
                }
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "ALL" || spec.name == "REMOVEFILTERS" => {
                if let Some(first) = args.first() {
                    match first {
                        BoundExpr::Table(_) if args.len() > 1 => return Err(mixed_all_error(spec.name)),
                        BoundExpr::Column { .. } => {
                            let mut table = None;
                            for arg in args {
                                let Some((arg_table, _)) = self.resolve_column(arg) else { return Err(mixed_all_error(spec.name)) };
                                if table.is_some_and(|table| table != arg_table) {
                                    return Err(mixed_all_error(spec.name));
                                }
                                table = Some(arg_table);
                            }
                        }
                        BoundExpr::Table(_) => {}
                        _ => return Err(EvalError::new(format!("{} needs a table or column reference", spec.name))),
                    }
                }
                if (spec.name == "REMOVEFILTERS" || spec.name == "ALL") && args.is_empty() {
                    // `REMOVEFILTERS ()` removes every filter in context, including the whole-row
                    // constraints a TREATAS or table filter installed.
                    filters.filters.clear();
                    filters.row_filters.clear();
                } else if args.first().is_some_and(|arg| matches!(arg, BoundExpr::Column { .. })) {
                    // ALL(column)/REMOVEFILTERS(column) clears only the named columns' filters.
                    for arg in args {
                        if let BoundExpr::Column { table, column } = arg {
                            filters.filters.remove(&(*table, *column));
                            forget_row_column(filters, *table, *column);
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
                project_row_constraints(filters, *table, &keep);
                Ok(())
            }
            BoundExpr::Call { spec, args } if spec.name == "KEEPFILTERS" => {
                // KEEPFILTERS intersects its filter with the filters already in context instead of
                // replacing them; dropping the argument silently would ignore the filter.
                let Some(inner) = args.first() else {
                    return Err(EvalError::new("KEEPFILTERS needs a filter"));
                };
                let mut narrowed = filters.clone();
                let mut inner_call = CallFilters {
                    narrowed: call.narrowed.clone(),
                    rows: call.rows.clone(),
                    inherited: call.inherited.clone(),
                    inherited_rows: call.inherited_rows.clone(),
                };
                self.apply_filter(inner, &mut narrowed, keep, &mut inner_call, ctx)?;
                for (key, keys) in narrowed.filters {
                    let merged = match filters.filters.get(&key) {
                        Some(existing) => existing.intersection(&keys).cloned().collect(),
                        None => keys,
                    };
                    filters.set(key.0, key.1, merged);
                }
                for (key, state) in narrowed.relationships {
                    filters.relationships.insert(key, state);
                }
                // A wrapped table filter keeps its row combinations; the inherited constraints
                // stay in place because KEEPFILTERS adds to the current context.
                for (table, constraints) in narrowed.row_filters {
                    let existing = filters.row_filters.entry(table).or_default();
                    for constraint in constraints {
                        if !existing.contains(&constraint) {
                            existing.push(constraint);
                        }
                    }
                }
                // The columns KEEPFILTERS constrained, and the constraints it installed, count as
                // this call's filters for later siblings.
                call.narrowed.extend(inner_call.narrowed);
                for (table, constraints) in inner_call.rows {
                    let existing = call.rows.entry(table).or_default();
                    for constraint in constraints {
                        if !existing.contains(&constraint) {
                            existing.push(constraint);
                        }
                    }
                }
                Ok(())
            }
            BoundExpr::Binary { .. } => self.apply_predicate_filter(expr, filters, keep, call, ctx),
            _ => {
                // A table expression filter replaces the existing filters on its table (that is
                // what makes `CALCULATE(expr, PREVIOUSMONTH(Date[Date]))` override a Month
                // slicer); filters on other tables keep applying.
                let table = self.eval_table(expr, ctx)?;
                self.install_table_filter(table, filters, keep, call)
            }
        }
    }

    /// Evaluates a Boolean predicate over the referenced table's rows and installs the matching
    /// rows as a table filter.
    fn apply_predicate_filter(
        &self,
        expr: &BoundExpr,
        filters: &mut FilterContext,
        keep: &BTreeSet<(usize, usize)>,
        call: &mut CallFilters,
        ctx: &mut Context,
    ) -> Result<(), EvalError> {
        let Some(table) = self.predicate_table(expr) else {
            return Err(EvalError::new("CALCULATE filter must reference one table"));
        };
        let Some(model_table) = self.model.tables.get(table) else {
            return Err(EvalError::new("CALCULATE filter references an unknown table"));
        };
        let source = self.table(table, &FilterContext::default());
        let mut rows = Vec::new();
        for row in &model_table.rows {
            ctx.rows.push(frame_for(self, &source, row));
            let keep_row = self.eval(expr, ctx).and_then(|value| value.to_bool().ok_or_else(|| EvalError::new("CALCULATE filter must be Boolean")));
            ctx.rows.pop();
            if keep_row? {
                rows.push(row.clone());
            }
        }
        let columns: Vec<TableColumn> = model_table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
        let filtered = TableValue::new(columns, rows).with_lineage(table);
        self.install_table_filter(filtered, filters, keep, call)
    }

    /// Installs a table expression's rows as the `CALCULATE` filter for its lineage table.
    fn install_table_filter(
        &self,
        table: TableValue,
        filters: &mut FilterContext,
        keep: &BTreeSet<(usize, usize)>,
        call: &mut CallFilters,
    ) -> Result<(), EvalError> {
        let Some(table_index) = table.lineage else {
            return Err(EvalError::new("CALCULATE table filter has no source table"));
        };
        // Columns this call already constrained keep their predicate: the table filter
        // narrows the table, and every CALCULATE filter is an AND.
        let sibling: Vec<((usize, usize), BTreeSet<ScalarKey>)> = call
            .narrowed
            .iter()
            .filter(|(filter_table, _)| *filter_table == table_index)
            .filter_map(|key| filters.filters.get(key).map(|keys| (*key, keys.clone())))
            .collect();
        // A row constraint another argument of this call installed is a sibling filter:
        // the table expression replaces the inherited state, not its siblings.
        let sibling_rows = call.rows.get(&table_index).cloned().unwrap_or_default();
        filters.remove_table(table_index);
        if !sibling_rows.is_empty() {
            filters.row_filters.insert(table_index, sibling_rows);
        }
        // KEEPFILTERS protects these inherited filters from the table replacement.
        let protected_rows = call.inherited_rows.get(&table_index).cloned().unwrap_or_default();
        // Columns this table filter replaces count as narrowed before projection, whatever order
        // the CALCULATE arguments appear in.
        let model_columns = self.table_model_columns(&table, table_index);
        let mut replaced = call.narrowed.clone();
        replaced.extend(model_columns.iter().flatten().map(|model_column| (table_index, *model_column)));
        let protected_rows: Vec<RowConstraint> =
            protected_rows.iter().filter_map(|constraint| project_constraint(constraint, keep, &replaced)).collect();
        if !protected_rows.is_empty() {
            filters.row_filters.entry(table_index).or_default().extend(protected_rows);
        }
        let protected_keys: Vec<((usize, usize), BTreeSet<ScalarKey>)> =
            call.inherited.iter().filter(|((table, _), _)| *table == table_index).map(|(key, keys)| (*key, keys.clone())).collect();
        let mut emitted: BTreeSet<usize> = BTreeSet::new();
        let mut emitted_pairs: Vec<(usize, usize)> = Vec::new();
        for (position, _column) in table.columns.iter().enumerate() {
            // A table expression may expose a subset/reordering of the model columns
            // (VALUES(Sales[Amount]), DATESMTD(...)), so use its resolved mapping; a computed
            // column explicitly marked without a model column installs no filter.
            let Some(model_column) = model_columns.get(position).copied().flatten() else { continue };
            emitted.insert(model_column);
            emitted_pairs.push((model_column, position));
            let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
            let keys: BTreeSet<ScalarKey> = keys.into_iter().map(|key| folded_key(&key)).collect();
            let keys = match sibling.iter().find(|(key, _)| *key == (table_index, model_column)) {
                Some((_, existing)) => existing.intersection(&keys).cloned().collect(),
                None => keys,
            };
            filters.set(table_index, model_column, keys);
            call.narrowed.insert((table_index, model_column));
        }
        // The table expression may project only some of the table's columns
        // (`VALUES(Sales[Amount])`); a sibling predicate on a column it does not emit is
        // still an AND term and must survive the table replacement.
        for ((filter_table, filter_column), keys) in &sibling {
            if *filter_table == table_index && !emitted.contains(filter_column) {
                filters.set(*filter_table, *filter_column, keys.clone());
            }
        }
        for ((filter_table, filter_column), keys) in protected_keys {
            let merged = match filters.filters.get(&(filter_table, filter_column)) {
                Some(current) => current.intersection(&keys).cloned().collect(),
                None => keys,
            };
            filters.set(filter_table, filter_column, merged);
        }
        // Keep the selected rows as tuples: the per-column key sets above admit every
        // combination of the projected values, which is not what the table filter chose.
        if !emitted_pairs.is_empty() {
            let mut tuples: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
            for row in &table.rows {
                let tuple =
                    emitted_pairs.iter().map(|(_, position)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect();
                tuples.insert(tuple);
            }
            let constraint = RowConstraint { table: table_index, columns: emitted_pairs.iter().map(|(column, _)| *column).collect(), tuples };
            filters.row_filters.entry(table_index).or_default().push(constraint.clone());
            call.rows.entry(table_index).or_default().push(constraint);
        }
        Ok(())
    }

    /// The single model table a Boolean filter expression references, when it references one.
    fn predicate_table(&self, expr: &BoundExpr) -> Option<usize> {
        fn walk(evaluator: &Evaluator<'_>, expr: &BoundExpr, table: &mut Option<usize>) -> bool {
            if let Some((candidate, _)) = evaluator.resolve_column(expr) {
                return match *table {
                    Some(existing) if existing != candidate => false,
                    _ => {
                        *table = Some(candidate);
                        true
                    }
                };
            }
            match expr {
                BoundExpr::Binary { left, right, .. } => walk(evaluator, left, table) && walk(evaluator, right, table),
                BoundExpr::Unary { expr, .. } => walk(evaluator, expr, table),
                BoundExpr::Call { args, .. } => args.iter().all(|arg| walk(evaluator, arg, table)),
                _ => true,
            }
        }
        let mut table = None;
        walk(self, expr, &mut table).then_some(table).flatten()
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
        let same = crate::model::identifier_eq;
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
        let Some(frame_table) = frame.lineage else {
            return Err(EvalError::new("RELATED needs a row context over a model table"));
        };
        if let Some(result) = self.related_via_index(*table, *column, frame_table, frame) {
            return result;
        }
        for relationship in &self.model.relationships {
            if relationship.inactive {
                continue;
            }
            let from = self.model.table_index(&relationship.from_table);
            let to = self.model.table_index(&relationship.to_table);
            if from == Some(frame_table) && to == Some(*table) {
                let from_col = self.model.column_index(frame_table, &relationship.from_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let to_col = self.model.column_index(*table, &relationship.to_column).ok_or_else(|| EvalError::new("bad relationship"))?;
                let key = frame.get(from_col).cloned().ok_or_else(|| EvalError::new("row is out of range"))?;
                // The related lookup ignores the target table's filters.
                let Some(related) = self.model.tables.get(*table) else { continue };
                for row in &related.rows {
                    if row.get(to_col).is_some_and(|value| value.strict_eq(&key)) {
                        return row.get(*column).cloned().ok_or_else(|| EvalError::new("column is out of range"));
                    }
                }
            }
        }
        Err(EvalError::new("no active relationship for RELATED"))
    }

    /// `RELATED` through the relationship index: the frame's key selects related row ids, so the
    /// related key column is never scanned. `None` keeps the row path, which also reproduces its
    /// errors (no row context, no active relationship, a key with no match).
    fn related_via_index(&self, table: usize, column: usize, frame_table: usize, frame: &RowFrame) -> Option<Result<Scalar, EvalError>> {
        let storage = self.substrate()?;
        for relationship in storage.relationships() {
            if relationship.inactive || relationship.from_table != frame_table || relationship.to_table != table {
                continue;
            }
            let key = frame.get(relationship.from_column)?;
            // ScalarKey folds NaN keys together while `strict_eq` does not; keep the row path for
            // that edge so the match rule stays strict.
            if is_nan_key(key) {
                return None;
            }
            let key = ScalarKey::from(key);
            self.bump(|counters| &counters.relationship_lookups);
            // `RELATED` reads the related row by key regardless of the filters on the target
            // table: those filters restrict the context, not the lookup.
            let found = relationship.rows_to(&key).first().copied();
            if let Some(matched) = found
                && let Some(value) = storage.value(table, column, matched)
            {
                self.bump(|counters| &counters.related);
                self.note_rows(1);
                return Some(Ok(value));
            }
            // The index is keyed by the exact scalar variant; a cross-variant match must be left
            // to the row scan, which keeps model order across every active relationship.
            return None;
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
            // USERELATIONSHIP/CROSSFILTER override the model's base flags: a relationship the
            // call marked NONE must not answer, and one it activated answers despite its flag.
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            if flow == RelationshipFlow::NONE {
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
            if matched.is_empty() {
                // The index is keyed by the normalized scalar variant; a key that `strict_eq`
                // treats as a match (an `Integer` frame key against a `Decimal` column) lands in
                // another variant and would otherwise return an empty table instead of letting
                // the row scan answer.
                continue;
            }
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
                && model_table.columns.iter().zip(&table.columns).all(|(a, b)| crate::model::identifier_eq(&a.name, &b.name))
        })
    }
}

/// Upper bound on cells one materialized table may hold, guarding table-building functions from
/// allocations that would abort the process before an error can be returned.
const MAX_TABLE_CELLS: usize = 10_000_000;

pub(crate) struct Context {
    pub(crate) filters: FilterContext,
    pub(crate) rows: Vec<RowFrame>,
    pub(crate) vars: Vec<VarValue>,
    /// Measure-reference nesting for this evaluation, so independent evaluations do not share a
    /// depth allowance.
    pub(crate) measure_depth: usize,
}

/// A `VAR` binding: DAX variables can hold a scalar or a table.
#[derive(Clone)]
pub(crate) enum VarValue {
    Scalar(Scalar),
    Table(TableValue),
}

/// Whether a bound expression produces a table, so a `VAR` initializer is stored as one.
fn is_table_expression(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Table(_) | BoundExpr::TableConstructor(_) | BoundExpr::Tuple(_) => true,
        BoundExpr::Call { spec, .. } => spec.return_type == ReturnType::Table,
        BoundExpr::VarReturn { body, .. } => is_table_expression(body),
        _ => false,
    }
}

/// Converts one `DATATABLE` cell to its declared column type (`INTEGER`, `STRING`, …).
fn datatable_value(value: Scalar, declared: &str) -> Result<Scalar, EvalError> {
    let kind = declared.to_ascii_uppercase();
    match kind.as_str() {
        "" => Ok(value),
        "BOOLEAN" | "LOGICAL" => value.to_bool().map(Scalar::Boolean).ok_or_else(|| EvalError::new("DATATABLE value is not Boolean")),
        "INTEGER" | "INT64" => match value {
            // An already-integer value is kept exactly; routing it through `f64` would lose units
            // above 2^53.
            Scalar::Integer(number) => Ok(Scalar::Integer(number)),
            value => value
                .to_number()
                .filter(|number| number.is_finite())
                .map(|number| Scalar::Integer(number.trunc() as i64))
                .ok_or_else(|| EvalError::new("DATATABLE value is not an Integer")),
        },
        "CURRENCY" => value
            .to_number()
            .filter(|number| number.is_finite())
            .map(|number| Scalar::Currency((number * 10_000.0).round() as i64))
            .ok_or_else(|| EvalError::new("DATATABLE value is not a Currency")),
        "DECIMAL" | "DOUBLE" => value
            .to_number()
            .filter(|number| number.is_finite())
            .map(Scalar::Decimal)
            .ok_or_else(|| EvalError::new("DATATABLE value is not a number")),
        "DATETIME" => support::date_value(&value)
            .filter(|number| number.is_finite())
            .map(Scalar::DateTime)
            .ok_or_else(|| EvalError::new("DATATABLE value is not a DateTime")),
        "STRING" | "TEXT" => Ok(Scalar::String(value.to_text())),
        _ => Err(EvalError::new(format!("DATATABLE has an unknown column type `{declared}`"))),
    }
}

/// Hour/minute/second of a serial, decoded from one rounded second-of-day value so the three
/// components agree exactly (`DATE(2024,1,1) + 1/24` is 01:00:00, not 00:59:60).
fn clock_components(serial: f64) -> (i64, i64, i64) {
    let total = (serial.fract() * 86_400.0).round() as i64;
    let wrapped = total.rem_euclid(86_400);
    (wrapped / 3_600, (wrapped % 3_600) / 60, wrapped % 60)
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

fn scalar_from_key(key: &ScalarKey) -> Scalar {
    key.to_scalar()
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

/// Applies one `CALCULATE` predicate's column keys, intersecting with an earlier predicate on the
/// same column *in the same call* instead of letting the later one replace it.
fn apply_column_filter(
    filters: &mut FilterContext,
    keep: &BTreeSet<(usize, usize)>,
    call: &mut CallFilters,
    table: usize,
    column: usize,
    keys: BTreeSet<ScalarKey>,
) {
    let keys: BTreeSet<ScalarKey> = keys.into_iter().map(|key| folded_key(&key)).collect();
    // A column a KEEPFILTERS argument names, or one this call already filtered, intersects with
    // what is in context; every other predicate replaces the inherited filter on its column.
    let intersects = keep.contains(&(table, column)) || call.narrowed.contains(&(table, column));
    if !intersects {
        // A whole-row constraint that still names the replaced column would keep the inherited
        // value in force.
        forget_row_column(filters, table, column);
    }
    let merged = if intersects {
        match filters.filters.get(&(table, column)) {
            Some(existing) => existing.intersection(&keys).cloned().collect(),
            None => keys,
        }
    } else {
        keys
    };
    filters.set(table, column, merged);
    call.narrowed.insert((table, column));
}

fn mixed_all_error(name: &str) -> EvalError {
    EvalError::new(format!("{name} accepts one table or columns from one table, not a mix of a table and columns"))
}

/// Whether a `CALCULATE`/`CALCULATETABLE` argument is a removal modifier.
/// Projects a protected inherited constraint onto the coordinates a sibling did not replace.
///
/// A coordinate a `KEEPFILTERS` argument protects stays even when a sibling replaced it (the
/// restore is what keeps the pairing); a coordinate a sibling replaced and nothing protects stays
/// replaced, so restoring it cannot make the result order-dependent.
fn project_constraint(constraint: &RowConstraint, keep: &BTreeSet<(usize, usize)>, narrowed: &BTreeSet<(usize, usize)>) -> Option<RowConstraint> {
    if constraint.tuples.iter().any(|tuple| tuple.len() != constraint.columns.len()) {
        return None;
    }
    let positions: Vec<usize> = constraint
        .columns
        .iter()
        .enumerate()
        .filter(|(_, column)| keep.contains(&(constraint.table, **column)) || !narrowed.contains(&(constraint.table, **column)))
        .map(|(position, _)| position)
        .collect();
    if positions.is_empty() {
        return None;
    }
    Some(RowConstraint {
        table: constraint.table,
        columns: positions.iter().map(|position| constraint.columns[*position]).collect(),
        tuples: constraint.tuples.iter().map(|tuple| positions.iter().map(|position| tuple[*position].clone()).collect()).collect(),
    })
}

/// Keeps only the coordinates `keep` names in each whole-row constraint of `table`.
fn project_row_constraints(filters: &mut FilterContext, table: usize, keep: &BTreeSet<usize>) {
    let Some(constraints) = filters.row_filters.remove(&table) else { return };
    let mut kept = Vec::with_capacity(constraints.len());
    for constraint in constraints {
        if constraint.tuples.iter().any(|tuple| tuple.len() != constraint.columns.len()) {
            continue;
        }
        let positions: Vec<usize> =
            constraint.columns.iter().enumerate().filter(|(_, column)| keep.contains(column)).map(|(position, _)| position).collect();
        if positions.is_empty() {
            continue;
        }
        kept.push(RowConstraint {
            table,
            columns: positions.iter().map(|position| constraint.columns[*position]).collect(),
            tuples: constraint.tuples.iter().map(|tuple| positions.iter().map(|position| tuple[*position].clone()).collect()).collect(),
        });
    }
    if !kept.is_empty() {
        filters.row_filters.insert(table, kept);
    }
}

/// Drops `column` from the inherited row constraints of `table`, keeping their other coordinates.
///
/// A predicate that replaces a column's filter must not leave a whole-row constraint naming that
/// column: the old value would keep restricting the rows the predicate selected.
fn forget_row_column(filters: &mut FilterContext, table: usize, column: usize) {
    let Some(constraints) = filters.row_filters.remove(&table) else { return };
    let mut kept = Vec::with_capacity(constraints.len());
    for constraint in constraints {
        if constraint.tuples.iter().any(|tuple| tuple.len() != constraint.columns.len()) {
            continue;
        }
        let Some(position) = constraint.columns.iter().position(|candidate| *candidate == column) else {
            kept.push(constraint);
            continue;
        };
        if constraint.columns.len() == 1 {
            continue;
        }
        let mut columns = constraint.columns.clone();
        columns.remove(position);
        let tuples = constraint
            .tuples
            .iter()
            .map(|tuple| {
                let mut tuple = tuple.clone();
                tuple.remove(position);
                tuple
            })
            .collect();
        kept.push(RowConstraint { table, columns, tuples });
    }
    if !kept.is_empty() {
        filters.row_filters.insert(table, kept);
    }
}

fn is_removal_modifier(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, .. }
        if spec.name.eq_ignore_ascii_case("ALL")
            || spec.name.eq_ignore_ascii_case("REMOVEFILTERS")
            || spec.name.eq_ignore_ascii_case("ALLEXCEPT"))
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
            Scalar::Integer(value) => value.checked_neg().map(Scalar::Integer).ok_or_else(|| EvalError::new("unary minus overflows an integer")),
            Scalar::Currency(value) => {
                value.checked_neg().map(Scalar::Currency).ok_or_else(|| EvalError::new("unary minus overflows a currency amount"))
            }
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
            // Two Integer operands stay exact for the operators that can stay inside the integer
            // range: the f64 route loses a unit above 2^53 (`9007199254740992 + 1`). Overflow
            // falls through to the existing numeric path.
            if let (Scalar::Integer(a), Scalar::Integer(b)) = (&left, &right)
                && matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
            {
                let exact = match op {
                    BinaryOp::Add => a.checked_add(*b),
                    BinaryOp::Sub => a.checked_sub(*b),
                    BinaryOp::Mul => a.checked_mul(*b),
                    _ => None,
                };
                return match exact {
                    Some(value) => Ok(Scalar::Integer(value)),
                    // The f64 fallback would saturate the cast and return a wrong integer.
                    None => Err(EvalError::new("integer arithmetic overflowed")),
                };
            }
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

/// One token of a `SEARCH` pattern: `?` matches one character, `*` any run, and `~` escapes the
/// character after it so `~?` and `~*` are literals.
enum SearchToken {
    Any,
    Star,
    Literal(char),
}

fn search_tokens(pattern: &str) -> Vec<SearchToken> {
    let mut tokens = Vec::new();
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '~' => tokens.push(SearchToken::Literal(chars.next().unwrap_or('~'))),
            '?' => tokens.push(SearchToken::Any),
            '*' => tokens.push(SearchToken::Star),
            literal => tokens.push(SearchToken::Literal(literal)),
        }
    }
    tokens
}

/// Case-insensitive character equality, which is how `SEARCH` compares text.
fn search_char_eq(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}

/// `SEARCH` with wildcards: the first character index at or after `start` where `pattern` matches.
///
/// Candidate starts are narrowed by the pattern's first literal instead of running the whole
/// wildcard match from every offset: `SEARCH("*z", <all a's>)` visits each character once and
/// finds no `z`, rather than rescanning the suffix 32,767 times.
fn search_wildcard(haystack: &str, pattern: &str, start: usize) -> Option<usize> {
    let chars: Vec<char> = haystack.chars().collect();
    if start > chars.len() {
        return None;
    }
    let tokens = search_tokens(pattern);
    // A leading `*` absorbs any gap, so the match starts at `start` whenever the rest of the
    // pattern occurs at or after it.
    let mut first = 0;
    while matches!(tokens.get(first), Some(SearchToken::Star)) {
        first += 1;
    }
    if first > 0 {
        let rest = &tokens[first..];
        if rest.is_empty() {
            return Some(start);
        }
        return wildcard_occurs(&chars, rest, start).then_some(start);
    }
    // Without a leading `*` the first token must match at the candidate start; a literal narrows
    // the candidates to its own positions.
    match tokens.first() {
        Some(SearchToken::Literal(expected)) => {
            let expected = *expected;
            (start..chars.len()).filter(|&offset| search_char_eq(chars[offset], expected)).find(|&offset| wildcard_prefix(&chars[offset..], &tokens))
        }
        _ => (start..chars.len()).find(|&offset| wildcard_prefix(&chars[offset..], &tokens)),
    }
}

/// Whether `tokens` match somewhere at or after `start`, used after a leading `*`.
fn wildcard_occurs(chars: &[char], tokens: &[SearchToken], start: usize) -> bool {
    match tokens.first() {
        Some(SearchToken::Literal(expected)) => {
            let expected = *expected;
            (start..chars.len()).filter(|&offset| search_char_eq(chars[offset], expected)).any(|offset| wildcard_prefix(&chars[offset..], tokens))
        }
        _ => (start..chars.len()).any(|offset| wildcard_prefix(&chars[offset..], tokens)),
    }
}

/// Whether `tokens` match a prefix of `text`, allowing the pattern to end before the text does.
fn wildcard_prefix(text: &[char], tokens: &[SearchToken]) -> bool {
    let (mut position, mut token) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut resume = 0usize;
    while position < text.len() {
        // The pattern may end before the text does: a substring match, not a whole-suffix match.
        if token >= tokens.len() {
            return true;
        }
        match tokens.get(token) {
            Some(SearchToken::Star) => {
                star = Some(token);
                resume = position;
                token += 1;
            }
            Some(SearchToken::Any) => {
                position += 1;
                token += 1;
            }
            Some(SearchToken::Literal(expected)) if search_char_eq(text[position], *expected) => {
                position += 1;
                token += 1;
            }
            _ => match star {
                // Retry the last `*` with one more character consumed, keeping the same start.
                Some(star_token) => {
                    resume += 1;
                    position = resume;
                    token = star_token + 1;
                }
                None => return false,
            },
        }
    }
    tokens[token..].iter().all(|remaining| matches!(remaining, SearchToken::Star))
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
            // `SEARCH` interprets the documented wildcards; `FIND` matches literally.
            let found = if insensitive && (needle.contains('?') || needle.contains('*') || needle.contains('~')) {
                search_wildcard(&haystack, &needle, start)
            } else {
                find_text(&haystack, &needle, start, insensitive)
            };
            match found {
                Some(index) => Ok(Scalar::Integer((index + 1) as i64)),
                // DAX raises an error for absent text unless a `NotFoundValue` was supplied.
                None => match args.get(3) {
                    Some(not_found) => Ok(not_found.clone()),
                    None => Err(EvalError::new(format!("{name} did not find the text"))),
                },
            }
        }
        "UNICHAR" => {
            let code = number(0)? as i64;
            if !(1..=0x10FFFF).contains(&code) {
                return Err(EvalError::new("UNICHAR argument must be a positive Unicode code point"));
            }
            let ch = char::from_u32(code as u32).ok_or_else(|| EvalError::new("UNICHAR argument must not be a surrogate"))?;
            Ok(Scalar::String(ch.to_string()))
        }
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
        // The count is optional and defaults to 1 character.
        "LEFT" => {
            let count = if args.len() > 1 { number(1)? as usize } else { 1 };
            Ok(Scalar::String(text(0)?.chars().take(count).collect()))
        }
        "RIGHT" => {
            let value = text(0)?;
            let n = if args.len() > 1 { number(1)? as usize } else { 1 };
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
            // The documented limit counts characters, not UTF-8 bytes.
            if value.chars().count().checked_mul(count).is_none_or(|len| len > 32_767) {
                return Err(EvalError::new("REPT result is too long"));
            }
            Ok(Scalar::String(value.repeat(count)))
        }
        "SUBSTITUTE" => {
            let value = text(0)?;
            let old = text(1)?;
            let new = text(2)?;
            if old.is_empty() {
                return Ok(Scalar::String(value));
            }
            let Some(instance) = args.get(3) else {
                return Ok(Scalar::String(value.replace(&old, &new)));
            };
            let instance = instance.to_number().ok_or_else(|| EvalError::new("SUBSTITUTE InstanceNumber must be numeric"))?;
            if !instance.is_finite() || instance < 1.0 {
                return Err(EvalError::new("SUBSTITUTE InstanceNumber must be at least 1"));
            }
            // Replace only the requested occurrence; an instance past the last match leaves the
            // text unchanged, as DAX documents.
            let instance = instance as usize;
            let mut seen = 0usize;
            let mut out = String::with_capacity(value.len());
            let mut rest = value.as_str();
            while let Some(position) = rest.find(&old) {
                seen += 1;
                out.push_str(&rest[..position]);
                if seen == instance {
                    out.push_str(&new);
                    out.push_str(&rest[position + old.len()..]);
                    return Ok(Scalar::String(out));
                }
                out.push_str(&old);
                rest = &rest[position + old.len()..];
            }
            Ok(Scalar::String(value))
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
        "DATE" => {
            let year = number(0)?;
            if !year.is_finite() {
                return Err(EvalError::new("DATE year must be finite"));
            }
            let year = year.trunc() as i64;
            // DAX documents two-digit shortcuts: 0-49 add 2000, 50-99 add 1900.
            let year = match year {
                0..=49 => year + 2000,
                50..=99 => year + 1900,
                _ => year,
            };
            if !(0..=9999).contains(&year) {
                return Err(EvalError::new("DATE year must be between 0 and 9999"));
            }
            Ok(Scalar::DateTime(date_serial(year, number(1)? as i64, number(2)? as i64, 0, 0, 0)))
        }
        "YEAR" => Ok(Scalar::Integer(date_parts(number(0)?).0)),
        "MONTH" => Ok(Scalar::Integer(date_parts(number(0)?).1)),
        "DAY" => Ok(Scalar::Integer(date_parts(number(0)?).2)),
        "HOUR" | "MINUTE" | "SECOND" => {
            let (hour, minute, second) = clock_components(number(0)?);
            let value = match name {
                "HOUR" => hour,
                "MINUTE" => minute,
                _ => second,
            };
            Ok(Scalar::Integer(value))
        }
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
