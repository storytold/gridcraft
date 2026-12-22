//! Table manipulation: grouping, summarization and rollups.
//!
//! `SUMMARIZE`, `SUMMARIZECOLUMNS` and `GROUPBY` share the grouping machinery here: the group-by
//! columns define the group keys and every added expression is evaluated in a filter context that
//! only keeps the current group's column values. `ROLLUP`/`ROLLUPGROUP` and
//! `ROLLUPADDISSUBTOTAL` add subtotal rows on top of those groups, `ROLLUPISSUBTOTAL` pairs the
//! subtotal indicators with their columns for `ADDMISSINGITEMS`, `CURRENTGROUP` reads the group
//! pushed by `GROUPBY`, and `IGNORE`/`NONVISUAL` are annotations that pass their argument through.
//! `TOPNPERLEVEL` and `TOPNSKIP` are the row selectors in this family.
//!
//! Row order is not guaranteed by DAX. This implementation sorts detail rows by their group
//! values and places each subtotal after the rows it summarizes (blanks sort last), so results
//! are deterministic.
#![allow(unused_imports)]

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::super::FilterContext;
use super::super::support::{SubtotalGuard, frame_for};
use super::*;
use crate::ast::{BinaryOp, Literal};
use crate::value::{Scalar, ScalarKey, TableColumn, TableValue, distinct_key, fold_intersect, folded_key, relationship_key_of};

/// Hard cap on the rows a grouping function materializes: group sets come from the model and the
/// cartesian product of column domains is unbounded otherwise.
const MAX_GROUP_ROWS: usize = 250_000;

/// Hard cap on the expression evaluations `SUMMARIZECOLUMNS` performs across all of its rollup
/// selections. Each selection's row and combination counts stay under [`MAX_GROUP_ROWS`], but
/// their sum is what the wall clock sees: sixteen two-value `ROLLUP` dimensions with an
/// expression that answers `BLANK()` would run 3^16 ≈ 43 million evaluations that produce no
/// rows at all.
const MAX_EXPRESSION_EVALS: usize = 1_000_000;

thread_local! {
    /// Group rows pushed by `GROUPBY` while its added expressions are evaluated. `CURRENTGROUP()`
    /// is only valid there; evaluation is single-threaded, so a thread-local stack is enough. The
    /// guard pops on drop, so errors cannot leave a stale group behind.
    static CURRENT_GROUPS: RefCell<Vec<TableValue>> = const { RefCell::new(Vec::new()) };
}

struct CurrentGroupGuard;

impl CurrentGroupGuard {
    fn push(table: TableValue) -> Self {
        CURRENT_GROUPS.with(|groups| groups.borrow_mut().push(table));
        CurrentGroupGuard
    }
}

impl Drop for CurrentGroupGuard {
    fn drop(&mut self) {
        CURRENT_GROUPS.with(|groups| {
            groups.borrow_mut().pop();
        });
    }
}

/// A resolved `Table[Column]` reference used by the grouping functions.
#[derive(Clone, Debug, PartialEq)]
struct ColumnRef {
    table: usize,
    column: usize,
    name: String,
}

/// One group-by argument, before it is expanded into output columns.
#[derive(Clone, Debug)]
enum GroupArg {
    Column(ColumnRef),
    /// `ROLLUP(...)`: one entry per level; a `ROLLUPGROUP` collapses its columns into one level.
    Rollup(Vec<Vec<ColumnRef>>),
    /// `ROLLUPGROUP(...)` used directly: a plain column group without subtotals.
    Group(Vec<ColumnRef>),
}

/// The expanded output columns of a `SUMMARIZE`/`GROUPBY` call plus its rollup levels.
struct GroupLayout {
    columns: Vec<ColumnRef>,
    /// Rollup levels as `(start, len)` ranges into `columns`, from the coarsest to the finest.
    levels: Vec<(usize, usize)>,
}

struct SummarizeArgs<'a> {
    group: Vec<GroupArg>,
    expressions: Vec<(String, &'a BoundExpr)>,
}

/// A `SUMMARIZECOLUMNS` rollup: its levels and the subtotal indicator column of each level.
struct RollupDimension {
    /// Column indices (into the global group column list) per level.
    levels: Vec<Vec<usize>>,
    /// Subtotal indicator name per level, in argument order.
    flags: Vec<(usize, String)>,
}

/// Where inside a `ROLLUPADDISSUBTOTAL` a filter was written: before the column pairs it is the
/// grand-total filter, after a pair it belongs to that pair's rollup level.
#[derive(Clone, Copy, Debug)]
enum RollupLevel {
    GrandTotal,
    /// The filter sits after the pair for `level` of `dimension`.
    Level {
        dimension: usize,
        level: usize,
    },
}

/// A filter written inside `ROLLUPADDISSUBTOTAL`: it applies only to the rollup selections at its
/// level, never to the detail rows.
struct RollupFilter<'a> {
    expr: &'a BoundExpr,
    level: RollupLevel,
}

struct SummarizeColumnsArgs<'a> {
    columns: Vec<ColumnRef>,
    dimensions: Vec<RollupDimension>,
    /// Filters with a `non_visual` marker: NONVISUAL filters restrict the grouping only.
    filters: Vec<(&'a BoundExpr, bool)>,
    /// Filters written inside `ROLLUPADDISSUBTOTAL`, tagged with their level.
    rollup_filters: Vec<RollupFilter<'a>>,
    /// Added expression columns with an `IGNORE` marker.
    expressions: Vec<(String, &'a BoundExpr, bool)>,
}

#[derive(Default)]
struct LevelDef {
    visible: Vec<String>,
    order: Vec<String>,
}

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let result = match upper.as_str() {
        // IGNORE and NONVISUAL are annotations: outside their host function they are the identity.
        "IGNORE" | "NONVISUAL" => match args.first() {
            Some(arg) => ev.eval(arg, ctx),
            None => Err(EvalError::new(format!("{upper} needs an expression"))),
        },
        "SUMMARIZE" | "SUMMARIZECOLUMNS" | "GROUPBY" | "ADDMISSINGITEMS" | "TOPNPERLEVEL" | "TOPNSKIP" | "CURRENTGROUP" => {
            Err(EvalError::new(format!("{upper} returns a table and cannot be used as a scalar")))
        }
        "ROLLUP" | "ROLLUPGROUP" | "ROLLUPADDISSUBTOTAL" | "ROLLUPISSUBTOTAL" => Err(EvalError::new(companion_error(&upper))),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let result = match upper.as_str() {
        "SUMMARIZE" => summarize(ev, args, ctx),
        "SUMMARIZECOLUMNS" => summarize_columns(ev, args, ctx),
        "GROUPBY" => group_by(ev, args, ctx),
        "ADDMISSINGITEMS" => add_missing_items(ev, args, ctx),
        "TOPNPERLEVEL" => top_n_per_level(ev, args, ctx),
        "TOPNSKIP" => top_n_skip(ev, args, ctx),
        "CURRENTGROUP" => current_group(),
        "IGNORE" | "NONVISUAL" => match args.first() {
            Some(arg) => ev.eval_table(arg, ctx),
            None => Err(EvalError::new(format!("{upper} needs a table"))),
        },
        "ROLLUP" | "ROLLUPGROUP" | "ROLLUPADDISSUBTOTAL" | "ROLLUPISSUBTOTAL" => Err(EvalError::new(companion_error(&upper))),
        _ => return None,
    };
    Some(result)
}

fn companion_error(name: &str) -> String {
    match name {
        "ROLLUP" => "ROLLUP is only valid as a SUMMARIZE group-by argument".to_string(),
        "ROLLUPGROUP" => "ROLLUPGROUP is only valid inside ROLLUP or ROLLUPADDISSUBTOTAL".to_string(),
        "ROLLUPADDISSUBTOTAL" => "ROLLUPADDISSUBTOTAL is only valid inside SUMMARIZECOLUMNS".to_string(),
        _ => "ROLLUPISSUBTOTAL is only valid inside ADDMISSINGITEMS".to_string(),
    }
}

fn current_group() -> Result<TableValue, EvalError> {
    CURRENT_GROUPS.with(|groups| groups.borrow().last().cloned()).ok_or_else(|| EvalError::new("CURRENTGROUP() is only valid inside GROUPBY"))
}

fn resolve_column(ev: &Evaluator<'_>, expr: &BoundExpr) -> Result<ColumnRef, EvalError> {
    match expr {
        BoundExpr::Column { table, column } => {
            let name = ev
                .model()
                .tables
                .get(*table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| column.name.clone())
                .ok_or_else(|| EvalError::new("column reference is out of range"))?;
            Ok(ColumnRef { table: *table, column: *column, name })
        }
        BoundExpr::UnqualifiedColumn { name } => {
            let tables = ev.model().tables_with_column(name);
            if tables.len() != 1 {
                return Err(EvalError::new(format!("column [{name}] is ambiguous or unknown")));
            }
            let table = tables[0];
            let column = ev.model().column_index(table, name).ok_or_else(|| EvalError::new(format!("column [{name}] is unknown")))?;
            Ok(ColumnRef { table, column, name: name.clone() })
        }
        _ => Err(EvalError::new("a group-by argument must be a column reference")),
    }
}

/// The display name of a reference, including columns that only exist in the produced table
/// (the subtotal indicators used by `ROLLUPISSUBTOTAL`).
fn reference_name(ev: &Evaluator<'_>, expr: &BoundExpr) -> Option<String> {
    match expr {
        BoundExpr::Column { table, column } => ev.model().tables.get(*table)?.columns.get(*column).map(|column| column.name.clone()),
        BoundExpr::UnqualifiedColumn { name } => Some(name.clone()),
        BoundExpr::Measure(index) => ev.model().measures.get(*index).map(|measure| measure.name.clone()),
        _ => None,
    }
}

fn compare_scalar(left: &Scalar, right: &Scalar) -> Ordering {
    match (left.is_blank(), right.is_blank()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => distinct_key(left).cmp(&distinct_key(right)),
    }
}

fn compare_values(left: &[Scalar], right: &[Scalar]) -> Ordering {
    for (left, right) in left.iter().zip(right) {
        let ordering = compare_scalar(left, right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

/// A related table's key column indexed by [`ScalarKey`]. Each bucket keeps the row positions in
/// table order, so a lookup can still apply `strict_eq` and take the first matching row.
type RelatedKeyMap = BTreeMap<ScalarKey, Vec<usize>>;

/// One active relationship that can carry a projected column from the summarized table to the
/// related table, with its key column indices resolved once up front.
struct RelatedLink {
    /// Index of the relationship in the model; it identifies its key map in the cache.
    relationship: usize,
    /// Index of the base key column in the summarized table.
    base_key: usize,
    target_table: usize,
    target_key: usize,
    target_column: usize,
}

/// A group-by column resolved against the summarized table: where a row's value comes from.
struct ColumnAccess {
    name: String,
    /// The model column index when the table has the full model layout for this column.
    direct: Option<usize>,
    /// Active relationships that can reach the column's table, in model order.
    related: Vec<RelatedLink>,
    /// Index of a column of the table with the same name, tried last.
    by_name: Option<usize>,
}

/// Resolves how to read `column` for every row of `table`: the direct model index, the active
/// relationships that reach a related table, and the same-named fallback.
fn column_access(ev: &Evaluator<'_>, table: &TableValue, column: &ColumnRef) -> ColumnAccess {
    // Only a table with the full model layout can be read at the model index; a projection
    // (`VALUES(Sales[Region])`, `ALL(Sales[Region])`) is read by column name instead.
    let direct = (table.lineage == Some(column.table) && table.column_index(&column.name) == Some(column.column)).then_some(column.column);
    ColumnAccess {
        name: column.name.clone(),
        direct,
        related: related_links(ev, table, column.table, column.column),
        by_name: table.column_index(&column.name),
    }
}

/// The active relationships that can supply `target_column` of `target` from a row of `table`.
fn related_links(ev: &Evaluator<'_>, table: &TableValue, target: usize, target_column: usize) -> Vec<RelatedLink> {
    let Some(base) = table.lineage else { return Vec::new() };
    let model = ev.model();
    let mut links = Vec::new();
    for (index, relationship) in model.relationships.iter().enumerate() {
        if relationship.inactive {
            continue;
        }
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let (base_key, target_key) = if from == base && to == target {
            (&relationship.from_column, &relationship.to_column)
        } else if relationship.bidirectional && from == target && to == base {
            (&relationship.to_column, &relationship.from_column)
        } else {
            continue;
        };
        // The table may be a projection that keeps the lineage but not the model layout, so the
        // key is read by name; a projection without the key skips the relationship.
        let Some(base_column) = table.column_index(base_key) else { continue };
        let Some(target_key_column) = model.column_index(target, target_key) else { continue };
        links.push(RelatedLink { relationship: index, base_key: base_column, target_table: target, target_key: target_key_column, target_column });
    }
    links
}

/// The target key column of a relationship indexed by [`ScalarKey`] under the relationship key
/// rule ([`relationship_key_of`]): `Integer(1)`, `Currency(1.0)` and `Decimal(1.0)` share a
/// bucket, the same values [`Scalar::strict_eq`] joins. The map is built once per relationship
/// and reused for every source row and every projected column of the same table.
fn related_key_map(model: &crate::model::DataModel, link: &RelatedLink) -> RelatedKeyMap {
    let mut map: RelatedKeyMap = BTreeMap::new();
    let Some(target_table) = model.tables.get(link.target_table) else { return map };
    for (index, target_row) in target_table.rows.iter().enumerate() {
        if let Some(value) = target_row.get(link.target_key) {
            map.entry(relationship_key_of(&ScalarKey::from(value))).or_default().push(index);
        }
    }
    map
}

/// The value of a group-by column for one row: the row itself when the column belongs to the
/// table, a related-table value when the column is on a table reachable through a relationship,
/// otherwise a column with the same name (SUMMARIZE accepts columns of the summarized table and
/// of its related tables; derived tables keep their columns by name).
fn group_value(ev: &Evaluator<'_>, row: &[Scalar], access: &ColumnAccess, cache: &mut BTreeMap<usize, RelatedKeyMap>) -> Result<Scalar, EvalError> {
    if let Some(index) = access.direct {
        return row.get(index).cloned().ok_or_else(|| EvalError::new("row is out of range"));
    }
    if let Some(value) = related_value(ev, row, &access.related, cache) {
        return Ok(value);
    }
    if let Some(index) = access.by_name {
        return row.get(index).cloned().ok_or_else(|| EvalError::new("row is out of range"));
    }
    Err(EvalError::new(format!("column [{}] is not available in this table", access.name)))
}

/// Follows the resolved active relationships for one row, reusing the key map each relationship
/// built on first use. The relationships are tried in model order, the probe key follows the same
/// relationship rule as the map, and the bucket is re-checked with `strict_eq`, matching the
/// original row-by-row linear scan.
fn related_value(ev: &Evaluator<'_>, row: &[Scalar], links: &[RelatedLink], cache: &mut BTreeMap<usize, RelatedKeyMap>) -> Option<Scalar> {
    let model = ev.model();
    for link in links {
        let Some(key) = row.get(link.base_key) else { continue };
        let map = cache.entry(link.relationship).or_insert_with(|| related_key_map(model, link));
        let Some(indices) = map.get(&relationship_key_of(&ScalarKey::from(key))) else { continue };
        let Some(target_table) = model.tables.get(link.target_table) else { continue };
        for index in indices {
            let Some(target_row) = target_table.rows.get(*index) else { continue };
            if target_row.get(link.target_key).is_some_and(|value| value.strict_eq(key)) {
                return target_row.get(link.target_column).cloned();
            }
        }
    }
    None
}

fn parse_summarize_args<'a>(ev: &Evaluator<'_>, args: &'a [BoundExpr], function: &str) -> Result<SummarizeArgs<'a>, EvalError> {
    if args.is_empty() {
        return Err(EvalError::new(format!("{function} needs a table")));
    }
    let mut group = Vec::new();
    let mut expressions: Vec<(String, &BoundExpr)> = Vec::new();
    let mut index = 1usize;
    while index < args.len() {
        if let BoundExpr::Literal(Literal::String(name)) = &args[index] {
            let Some(expression) = args.get(index + 1) else {
                return Err(EvalError::new(format!("{function} needs an expression for column `{name}`")));
            };
            expressions.push((name.clone(), expression));
            index += 2;
            continue;
        }
        if !expressions.is_empty() {
            return Err(EvalError::new(format!("{function} group-by columns must come before the name/expression pairs")));
        }
        group.push(parse_group_arg(ev, &args[index], function)?);
        index += 1;
    }
    Ok(SummarizeArgs { group, expressions })
}

fn parse_group_arg(ev: &Evaluator<'_>, expr: &BoundExpr, function: &str) -> Result<GroupArg, EvalError> {
    if let BoundExpr::Call { spec, args } = expr {
        match spec.name {
            "ROLLUP" => {
                if function != "SUMMARIZE" {
                    return Err(EvalError::new("ROLLUP is only valid inside SUMMARIZE"));
                }
                if args.is_empty() {
                    return Err(EvalError::new("ROLLUP needs at least one column"));
                }
                let mut levels = Vec::with_capacity(args.len());
                for arg in args {
                    levels.push(rollup_level(ev, arg)?);
                }
                return Ok(GroupArg::Rollup(levels));
            }
            "ROLLUPGROUP" => return Ok(GroupArg::Group(rollup_level(ev, expr)?)),
            "ROLLUPADDISSUBTOTAL" | "ROLLUPISSUBTOTAL" => return Err(EvalError::new(companion_error(spec.name))),
            _ => {}
        }
    }
    Ok(GroupArg::Column(resolve_column(ev, expr)?))
}

/// The columns of one rollup level: a single column, or every column of a `ROLLUPGROUP`.
fn rollup_level(ev: &Evaluator<'_>, expr: &BoundExpr) -> Result<Vec<ColumnRef>, EvalError> {
    if let BoundExpr::Call { spec, args } = expr
        && spec.name == "ROLLUPGROUP"
    {
        if args.is_empty() {
            return Err(EvalError::new("ROLLUPGROUP needs at least one column"));
        }
        return args.iter().map(|arg| resolve_column(ev, arg)).collect();
    }
    Ok(vec![resolve_column(ev, expr)?])
}

fn group_layout(group: &[GroupArg]) -> Result<GroupLayout, EvalError> {
    let mut columns: Vec<ColumnRef> = Vec::new();
    let mut levels: Vec<(usize, usize)> = Vec::new();
    for arg in group {
        match arg {
            GroupArg::Column(column) => columns.push(column.clone()),
            GroupArg::Group(group) => columns.extend(group.iter().cloned()),
            GroupArg::Rollup(rollup_levels) => {
                if !levels.is_empty() {
                    return Err(EvalError::new("SUMMARIZE accepts a single ROLLUP argument"));
                }
                for level in rollup_levels {
                    let start = columns.len();
                    columns.extend(level.iter().cloned());
                    levels.push((start, level.len()));
                }
            }
        }
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| other.table == column.table && other.column == column.column) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    Ok(GroupLayout { columns, levels })
}

struct GroupDetail {
    values: Vec<Scalar>,
    rows: Vec<Vec<Scalar>>,
    /// The model row each group row came from, when the source table records origins.
    origins: Option<Vec<usize>>,
}

/// Groups the rows of `table` by `columns`; each entry holds the group values and the source rows.
fn group_details(ev: &Evaluator<'_>, table: &TableValue, columns: &[ColumnRef]) -> Result<Vec<GroupDetail>, EvalError> {
    // Resolve every column and the related-table key maps once, then read them per row instead of
    // re-resolving relationships and scanning the related table for each row.
    let accesses: Vec<ColumnAccess> = columns.iter().map(|column| column_access(ev, table, column)).collect();
    let mut related_keys: BTreeMap<usize, RelatedKeyMap> = BTreeMap::new();
    let mut groups: BTreeMap<Vec<ScalarKey>, GroupDetail> = BTreeMap::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        let mut values = Vec::with_capacity(accesses.len());
        for access in &accesses {
            values.push(group_value(ev, row, access, &mut related_keys)?);
        }
        let key: Vec<ScalarKey> = values.iter().map(distinct_key).collect();
        let group =
            groups.entry(key).or_insert_with(|| GroupDetail { values, rows: Vec::new(), origins: table.row_origins.as_ref().map(|_| Vec::new()) });
        group.rows.push(row.clone());
        if let (Some(origins), Some(origin)) = (&mut group.origins, table.model_index(row_index)) {
            origins.push(origin);
        }
    }
    if groups.len() > MAX_GROUP_ROWS {
        return Err(EvalError::new("grouping produced too many groups"));
    }
    let mut details: Vec<GroupDetail> = groups.into_values().collect();
    details.sort_by(|left, right| compare_values(&left.values, &right.values));
    Ok(details)
}

/// The subtotal rows of a rollup: for each level boundary from the finest to the coarsest, the
/// rolled-up columns are blank and excluded from the measure filter context.
fn subtotal_rows(details: &[GroupDetail], layout: &GroupLayout) -> Vec<SummaryRow> {
    let count = layout.levels.len();
    let mut rows: Vec<SummaryRow> = Vec::new();
    let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    for depth in 1..=count {
        let rolled: BTreeSet<usize> = layout.levels[count - depth..].iter().flat_map(|(start, len)| *start..start + len).collect();
        let mut prefixes: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
        for detail in details {
            let values = &detail.values;
            let prefix: Vec<ScalarKey> =
                values.iter().enumerate().filter(|(index, _)| !rolled.contains(index)).map(|(_, value)| distinct_key(value)).collect();
            if !prefixes.insert(prefix) {
                continue;
            }
            let mut subtotal = values.clone();
            let mut active = vec![true; layout.columns.len()];
            for index in &rolled {
                if let Some(value) = subtotal.get_mut(*index) {
                    *value = Scalar::Blank;
                }
                if let Some(slot) = active.get_mut(*index) {
                    *slot = false;
                }
            }
            let key = (subtotal.iter().map(distinct_key).collect::<Vec<_>>(), active.clone());
            if seen.insert(key) {
                // A subtotal covers the union of its groups' source rows.
                let covered: Vec<Vec<Scalar>> = details
                    .iter()
                    .filter(|detail| {
                        active.iter().enumerate().all(|(index, on)| {
                            !on || detail
                                .values
                                .get(index)
                                .zip(subtotal.get(index))
                                .is_some_and(|(left, right)| folded_key(&ScalarKey::from(left)) == folded_key(&ScalarKey::from(right)))
                        })
                    })
                    .flat_map(|detail| detail.rows.iter().cloned())
                    .collect();
                rows.push((subtotal, active, covered));
            }
        }
    }
    rows
}

/// One summarised row: its group values, which columns stay active, and the table-argument rows
/// the group covers (a rollup subtotal covers the union of its groups).
type SummaryRow = (Vec<Scalar>, Vec<bool>, Vec<Vec<Scalar>>);

struct GroupContext<'a> {
    columns: &'a [ColumnRef],
    values: &'a [Scalar],
    active: &'a [bool],
    source: &'a TableValue,
    rows: &'a [Vec<Scalar>],
    /// `GROUPBY` evaluates its added expressions against the rows the [`CurrentGroupGuard`] owns:
    /// DAX applies no implicit `CALCULATE` there, so no group filters are pushed and the exact
    /// group rows are reachable only through `CURRENTGROUP()`.
    current_group: bool,
}

fn eval_in_group(ev: &Evaluator<'_>, ctx: &Context, expression: &BoundExpr, group: &GroupContext<'_>, operation: &str) -> Result<Scalar, EvalError> {
    let mut filters = ctx.filters.clone();
    // The table argument's own rows bound the group: `SUMMARIZE(FILTER(...), ...)` must not see
    // rows the filter removed. Applying the group's rows as column filters keeps the lineage
    // contract the evaluator already relies on. A `GROUPBY` extension skips them: its rows are
    // the guard's, and implicit filters would break `SUMX(CURRENTGROUP(), ...)` over a
    // cross-column-filtered table argument.
    if !group.current_group {
        if let Some(lineage) = group.source.lineage {
            let rows = TableValue::new(group.source.columns.clone(), group.rows.to_vec()).with_lineage(lineage);
            apply_table_values(ev, &rows, &mut filters);
        }
        for ((column, value), active) in group.columns.iter().zip(group.values).zip(group.active) {
            if *active {
                filters.set(column.table, column.column, [ScalarKey::from(value)]);
            }
        }
    }
    // One value set per column describes the group exactly only when the table argument's rows
    // are the ones those sets select. A cross-column predicate (`FILTER(Sales, Sales[Amount] >
    // Sales[Cost])`) cannot be expressed that way: each column's set independently admits rows
    // the predicate removed, so the group would aggregate rows it does not own. Comparing the
    // lineage rows under the final filters against the group's own rows catches that leak instead
    // of returning a silent wrong answer. The comparison is by identity, not by count: forms that
    // deduplicate while keeping the lineage (`VALUES`, `DISTINCT`, column-form `ALL`) legitimately
    // own fewer rows than the lineage has, so only a lineage row that projects to a column
    // combination the group does not own is a leak.
    if !group.current_group
        && let Some(lineage) = group.source.lineage
    {
        // The table argument may be a projection that reorders or drops columns, so its columns
        // are matched to model columns by name. A column the model does not know cannot
        // participate in the comparison.
        let mapped: Vec<(usize, usize)> = group
            .source
            .columns
            .iter()
            .enumerate()
            .filter_map(|(position, column)| ev.model().column_index(lineage, &column.name).map(|index| (position, index)))
            .collect();
        if !mapped.is_empty() {
            let owned: BTreeSet<Vec<ScalarKey>> = group
                .rows
                .iter()
                .map(|row| mapped.iter().map(|(position, _)| row.get(*position).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect())
                .collect();
            let lineage_rows = ev.table(lineage, &filters);
            let leaked = lineage_rows.rows.iter().any(|row| {
                let key: Vec<ScalarKey> = mapped.iter().map(|(_, index)| row.get(*index).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
                !owned.contains(&key)
            });
            if leaked {
                return Err(EvalError::new(format!(
                    "{operation} cannot evaluate the table argument: the group's column filters select rows outside the group"
                )));
            }
        }
    }
    // The grouping scope is the current group, not the caller's: `ISINSCOPE(Sales[Region])` must
    // read TRUE on a Region detail row and FALSE on its grand total. A group with no active
    // columns (a fully rolled-up row) has no scope.
    let scope: Vec<(usize, usize)> =
        group.columns.iter().zip(group.active).filter(|(_, active)| **active).map(|(column, _)| (column.table, column.column)).collect();
    let mut inner = Context {
        filters,
        rows: Vec::new(),
        vars: ctx.vars.clone(),
        grouping_scope: (!scope.is_empty()).then_some(scope),
        hidden_apply: ctx.hidden_apply.clone(),
        calculate_depth: ctx.calculate_depth,
    };
    ev.eval(expression, &mut inner)
}

fn summarize(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let Some(first) = args.first() else {
        return Err(EvalError::new("SUMMARIZE needs a table"));
    };
    let table = ev.eval_table(first, ctx)?;
    let parsed = parse_summarize_args(ev, args, "SUMMARIZE")?;
    let layout = group_layout(&parsed.group)?;
    if layout.columns.is_empty() {
        if parsed.expressions.is_empty() {
            return Ok(table.distinct_rows());
        }
        let group_rows = table.rows.clone();
        let mut row = Vec::with_capacity(parsed.expressions.len());
        {
            let _guard = SubtotalGuard::push(Vec::new());
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(
                    ev,
                    ctx,
                    expression,
                    &GroupContext { columns: &[], values: &[], active: &[], source: &table, rows: &group_rows, current_group: false },
                    "SUMMARIZE",
                )?);
            }
        }
        let columns: Vec<TableColumn> = parsed.expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }).collect();
        return Ok(TableValue::new(columns, vec![row]));
    }
    let details = group_details(ev, &table, &layout.columns)?;
    let mut rows: Vec<SummaryRow> =
        details.iter().map(|detail| (detail.values.clone(), vec![true; layout.columns.len()], detail.rows.clone())).collect();
    if !layout.levels.is_empty() {
        rows.extend(subtotal_rows(&details, &layout));
    }
    rows.sort_by(|left, right| compare_values(&left.0, &right.0));
    let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    rows.retain(|(values, active, _)| seen.insert((values.iter().map(distinct_key).collect(), active.clone())));

    let mut columns: Vec<TableColumn> = layout.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for (name, _) in &parsed.expressions {
        columns.push(TableColumn { name: name.clone() });
    }
    let mut output = Vec::with_capacity(rows.len());
    for (values, active, group_rows) in rows {
        let mut row = values.clone();
        // Detail rows have every column active; a ROLLUP row deactivates the rolled-up columns.
        let rolled_up: Vec<(usize, usize)> =
            layout.columns.iter().zip(&active).filter(|(_, active)| !**active).map(|(column, _)| (column.table, column.column)).collect();
        {
            let _guard = SubtotalGuard::push(rolled_up);
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(
                    ev,
                    ctx,
                    expression,
                    &GroupContext {
                        columns: &layout.columns,
                        values: &values,
                        active: &active,
                        source: &table,
                        rows: &group_rows,
                        current_group: false,
                    },
                    "SUMMARIZE",
                )?);
            }
        }
        output.push(row);
    }
    Ok(TableValue::new(columns, output))
}

fn group_by(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let Some(first) = args.first() else {
        return Err(EvalError::new("GROUPBY needs a table"));
    };
    let table = ev.eval_table(first, ctx)?;
    let parsed = parse_summarize_args(ev, args, "GROUPBY")?;
    let mut columns = Vec::new();
    for arg in &parsed.group {
        match arg {
            GroupArg::Column(column) => columns.push(column.clone()),
            GroupArg::Group(group) => columns.extend(group.iter().cloned()),
            GroupArg::Rollup(_) => return Err(EvalError::new("GROUPBY does not support ROLLUP; use SUMMARIZE")),
        }
    }
    if columns.is_empty() {
        if parsed.expressions.is_empty() {
            return Ok(table.distinct_rows());
        }
        let group_rows = table.rows.clone();
        let current = TableValue::new(table.columns.clone(), group_rows.clone())
            .with_lineage_if(table.lineage)
            .with_column_identities_if(table.column_identities.clone())
            .with_row_origins_if(table.row_origins.clone());
        let mut row = Vec::with_capacity(parsed.expressions.len());
        {
            let _guard = CurrentGroupGuard::push(current);
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(
                    ev,
                    ctx,
                    expression,
                    &GroupContext { columns: &[], values: &[], active: &[], source: &table, rows: &group_rows, current_group: true },
                    "GROUPBY",
                )?);
            }
        }
        let columns: Vec<TableColumn> = parsed.expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }).collect();
        return Ok(TableValue::new(columns, vec![row]));
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| other.table == column.table && other.column == column.column) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    let details = group_details(ev, &table, &columns)?;
    let mut output_columns: Vec<TableColumn> = columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for (name, _) in &parsed.expressions {
        output_columns.push(TableColumn { name: name.clone() });
    }
    let active = vec![true; columns.len()];
    let mut rows = Vec::with_capacity(details.len());
    for detail in &details {
        let values = &detail.values;
        let group_rows = &detail.rows;
        let current = TableValue::new(table.columns.clone(), group_rows.clone())
            .with_lineage_if(table.lineage)
            .with_column_identities_if(table.column_identities.clone())
            .with_row_origins_if(detail.origins.clone());
        let mut row = values.clone();
        {
            let _guard = CurrentGroupGuard::push(current);
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(
                    ev,
                    ctx,
                    expression,
                    &GroupContext { columns: &columns, values, active: &active, source: &table, rows: group_rows, current_group: true },
                    "GROUPBY",
                )?);
            }
        }
        rows.push(row);
    }
    Ok(TableValue::new(output_columns, rows))
}

fn parse_summarize_columns<'a>(ev: &Evaluator<'_>, args: &'a [BoundExpr]) -> Result<SummarizeColumnsArgs<'a>, EvalError> {
    let mut columns: Vec<ColumnRef> = Vec::new();
    let mut dimensions: Vec<RollupDimension> = Vec::new();
    let mut filters: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut rollup_filters: Vec<RollupFilter<'_>> = Vec::new();
    let mut expressions: Vec<(String, &BoundExpr, bool)> = Vec::new();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if let BoundExpr::Literal(Literal::String(name)) = arg {
            let Some(expression) = args.get(index + 1) else {
                return Err(EvalError::new(format!("SUMMARIZECOLUMNS needs an expression for column `{name}`")));
            };
            match expression {
                BoundExpr::Call { spec, args: inner } if spec.name == "IGNORE" => {
                    let inner = inner.first().ok_or_else(|| EvalError::new("IGNORE needs an expression"))?;
                    expressions.push((name.clone(), inner, true));
                }
                other => expressions.push((name.clone(), other, false)),
            }
            index += 2;
            continue;
        }
        if let BoundExpr::Call { spec, args: inner } = arg {
            match spec.name {
                "ROLLUPADDISSUBTOTAL" => {
                    let dimension = dimensions.len();
                    dimensions.push(parse_rollup_dimension(ev, inner, dimension, &mut columns, &mut rollup_filters)?);
                    index += 1;
                    continue;
                }
                "ROLLUPGROUP" => {
                    if inner.is_empty() {
                        return Err(EvalError::new("ROLLUPGROUP needs at least one column"));
                    }
                    for column in inner {
                        columns.push(resolve_column(ev, column)?);
                    }
                    index += 1;
                    continue;
                }
                "NONVISUAL" => {
                    let inner = inner.first().ok_or_else(|| EvalError::new("NONVISUAL needs a filter"))?;
                    filters.push((inner, true));
                    index += 1;
                    continue;
                }
                "KEEPFILTERS" => {
                    if inner.is_empty() {
                        return Err(EvalError::new("KEEPFILTERS needs a filter"));
                    }
                    // Keep the wrapper: `apply_filter_arg` intersects a KEEPFILTERS filter with
                    // the filters already in context instead of replacing them.
                    filters.push((arg, false));
                    index += 1;
                    continue;
                }
                "ROLLUP" | "ROLLUPISSUBTOTAL" => return Err(EvalError::new(companion_error(spec.name))),
                _ => {}
            }
        }
        match arg {
            BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => columns.push(resolve_column(ev, arg)?),
            other => filters.push((other, false)),
        }
        index += 1;
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| other.table == column.table && other.column == column.column) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    Ok(SummarizeColumnsArgs { columns, dimensions, filters, rollup_filters, expressions })
}

fn parse_rollup_dimension<'a>(
    ev: &Evaluator<'_>,
    args: &'a [BoundExpr],
    dimension_index: usize,
    columns: &mut Vec<ColumnRef>,
    rollup_filters: &mut Vec<RollupFilter<'a>>,
) -> Result<RollupDimension, EvalError> {
    let mut dimension = RollupDimension { levels: Vec::new(), flags: Vec::new() };
    let mut index = 0usize;
    while index < args.len() {
        let members = match &args[index] {
            BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => vec![resolve_column(ev, &args[index])?],
            BoundExpr::Call { spec, args: inner } if spec.name == "ROLLUPGROUP" => {
                if inner.is_empty() {
                    return Err(EvalError::new("ROLLUPGROUP needs at least one column"));
                }
                inner.iter().map(|column| resolve_column(ev, column)).collect::<Result<Vec<_>, _>>()?
            }
            // A filter before the first pair is the grand-total filter; one after a pair belongs
            // to that pair's rollup level. Both restrict only the selections at their level
            // (see `summarize_columns`), so the detail rows stay whole.
            other => {
                let level = if dimension.levels.is_empty() {
                    RollupLevel::GrandTotal
                } else {
                    RollupLevel::Level { dimension: dimension_index, level: dimension.levels.len() - 1 }
                };
                rollup_filters.push(RollupFilter { expr: other, level });
                index += 1;
                continue;
            }
        };
        index += 1;
        let name = match args.get(index) {
            Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
            _ => return Err(EvalError::new("ROLLUPADDISSUBTOTAL needs a column name after each group-by column")),
        };
        index += 1;
        let level = dimension.levels.len();
        let mut positions = Vec::with_capacity(members.len());
        for member in members {
            positions.push(columns.len());
            columns.push(member);
        }
        dimension.levels.push(positions);
        dimension.flags.push((level, name));
        if let Some(next) = args.get(index) {
            let is_filter = match next {
                BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => false,
                BoundExpr::Literal(Literal::String(_)) => false,
                BoundExpr::Call { spec, .. } if spec.name == "ROLLUPGROUP" => false,
                _ => true,
            };
            if is_filter {
                rollup_filters.push(RollupFilter { expr: next, level: RollupLevel::Level { dimension: dimension_index, level } });
                index += 1;
            }
        }
    }
    if dimension.levels.is_empty() {
        return Err(EvalError::new("ROLLUPADDISSUBTOTAL needs at least one group-by column"));
    }
    Ok(dimension)
}

fn apply_filter_arg(ev: &Evaluator<'_>, expr: &BoundExpr, filters: &mut FilterContext, ctx: &mut Context) -> Result<(), EvalError> {
    if let BoundExpr::Call { spec, args } = expr {
        match spec.name {
            "NONVISUAL" => {
                let inner = args.first().ok_or_else(|| EvalError::new(format!("{} needs a table filter", spec.name)))?;
                return apply_filter_arg(ev, inner, filters, ctx);
            }
            "KEEPFILTERS" => {
                // KEEPFILTERS intersects its inner filter with the filters already in context.
                let inner = args.first().ok_or_else(|| EvalError::new("KEEPFILTERS needs a table filter"))?;
                let mut applied = filters.clone();
                apply_filter_arg(ev, inner, &mut applied, ctx)?;
                for (key, values) in applied.filters {
                    let merged = match filters.filters.get(&key) {
                        // The folded intersection is the one `CALCULATE` uses: values that
                        // compare equal under the filter rule (`"East"`/`"east"`, `Integer(2)`/
                        // `Decimal(2.0)`) must not produce an empty intersection.
                        Some(existing) => fold_intersect(existing, &values),
                        None => values,
                    };
                    filters.filters.insert(key, merged);
                }
                for (table, restrictions) in applied.tuples {
                    let existing = filters.tuples.entry(table).or_default();
                    for restriction in restrictions {
                        if !existing.iter().any(|current| current.columns == restriction.columns && current.rows == restriction.rows) {
                            existing.push(restriction);
                        }
                    }
                }
                return Ok(());
            }
            "TREATAS" => {
                let table = ev.eval_table(args.first().ok_or_else(|| EvalError::new("TREATAS needs a table"))?, ctx)?;
                // One target column per source column; more targets would silently reuse the last.
                if table.columns.len() != args.len().saturating_sub(1) {
                    return Err(EvalError::new("TREATAS needs one target column per table column"));
                }
                let mut targets = Vec::with_capacity(table.columns.len());
                for (index, column_expr) in args[1..].iter().enumerate() {
                    let column = resolve_column(ev, column_expr)?;
                    targets.push((index, column));
                }
                for (position, column) in &targets {
                    let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(*position)).map(ScalarKey::from).collect();
                    filters.set(column.table, column.column, keys);
                }
                if targets.len() > 1 && targets.iter().all(|(_, column)| column.table == targets[0].1.table) {
                    let target_table = targets[0].1.table;
                    let columns: Vec<usize> = targets.iter().map(|(_, column)| column.column).collect();
                    let rows: BTreeSet<Vec<ScalarKey>> = table
                        .rows
                        .iter()
                        .map(|row| {
                            targets
                                .iter()
                                .map(|(position, _)| row.get(*position).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                                .collect()
                        })
                        .collect();
                    filters.tuples.entry(target_table).or_default().push(super::super::RowFilter { columns, rows });
                }
                return Ok(());
            }
            "REMOVEFILTERS" => {
                if args.is_empty() {
                    filters.clear();
                } else if args.first().is_some_and(|arg| matches!(arg, BoundExpr::Column { .. })) {
                    for arg in args {
                        if let BoundExpr::Column { table, column } = arg {
                            filters.remove_column(*table, *column)?;
                        }
                    }
                } else if let Some(BoundExpr::Table(table)) = args.first() {
                    filters.remove_table(*table);
                }
                return Ok(());
            }
            _ => {}
        }
    }
    if let BoundExpr::Binary { op: BinaryOp::Eq, left, right } = expr
        && let BoundExpr::Column { table, column } = **left
    {
        let value = ev.eval(right, ctx)?;
        // A column predicate follows DAX `=` semantics (numeric across types, text ignoring
        // case), so every stored value that compares equal is a candidate key; one key would miss
        // a Decimal column holding `10.0` for `= 10` and an `"East"` value for `= "east"`.
        let keys = ev
            .table(table, &FilterContext::default())
            .column(column)
            .into_iter()
            .filter(|candidate| candidate.compare(&value) == Some(Ordering::Equal))
            .map(|candidate| ScalarKey::from(&candidate));
        filters.set(table, column, keys);
        return Ok(());
    }
    let table = ev.eval_table(expr, ctx)?;
    apply_table_values(ev, &table, filters);
    Ok(())
}

/// Turns a table filter into column filters. When the table keeps its lineage, its columns are
/// model columns of that table; otherwise a column is matched by name against the model.
fn apply_table_values(ev: &Evaluator<'_>, table: &TableValue, filters: &mut FilterContext) {
    let mut mapped = Vec::with_capacity(table.columns.len());
    for (position, column) in table.columns.iter().enumerate() {
        let target = if table.column_identities.is_some() {
            column_model_identity(ev, table, position)
        } else {
            match table.lineage {
                Some(lineage) => ev.model().column_index(lineage, &column.name).map(|index| (lineage, index)),
                None => {
                    let tables = ev.model().tables_with_column(&column.name);
                    if tables.len() == 1 { ev.model().column_index(tables[0], &column.name).map(|index| (tables[0], index)) } else { None }
                }
            }
        };
        if let Some((table_index, column_index)) = target {
            mapped.push((position, table_index, column_index));
        }
    }
    let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for &(position, table_index, column_index) in &mapped {
        by_table.entry(table_index).or_default().push((position, column_index));
    }
    for (table_index, columns) in by_table {
        if columns.len() < 2 {
            continue;
        }
        let model_columns: Vec<usize> = columns.iter().map(|(_, column_index)| *column_index).collect();
        let rows: BTreeSet<Vec<ScalarKey>> = table
            .rows
            .iter()
            .map(|row| {
                columns
                    .iter()
                    .map(|(position, _)| row.get(*position).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                    .collect()
            })
            .collect();
        filters.tuples.entry(table_index).or_default().push(super::super::RowFilter { columns: model_columns, rows });
    }
    for (position, table_index, column_index) in mapped {
        let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
        filters.set(table_index, column_index, keys);
    }
}

fn column_domain(ev: &Evaluator<'_>, column: &ColumnRef, filters: &FilterContext) -> Vec<Scalar> {
    let table = ev.table(column.table, filters);
    let mut seen = BTreeSet::new();
    let mut values: Vec<Scalar> = Vec::new();
    for value in table.column(column.column) {
        if seen.insert(distinct_key(&value)) {
            values.push(value);
        }
    }
    values.sort_by(compare_scalar);
    values
}

fn rollup_selections(dimensions: &[RollupDimension]) -> Result<Vec<Vec<usize>>, EvalError> {
    let mut selections: Vec<Vec<usize>> = vec![Vec::new()];
    for dimension in dimensions {
        let depths = dimension.levels.len() + 1;
        // Check the product before allocating it: sixteen one-level dimensions followed by a
        // 32-level one would fill over two million entries before the old post-allocation check
        // reported the size error, and an overflow must not wrap into a small reservation.
        let next_len = selections.len().checked_mul(depths).ok_or_else(|| EvalError::new("SUMMARIZECOLUMNS has too many rollup combinations"))?;
        if next_len > MAX_GROUP_ROWS {
            return Err(EvalError::new("SUMMARIZECOLUMNS has too many rollup combinations"));
        }
        let mut next = Vec::with_capacity(next_len);
        for selection in &selections {
            for depth in 0..depths {
                let mut extended = selection.clone();
                extended.push(depth);
                next.push(extended);
            }
        }
        selections = next;
    }
    Ok(selections)
}

fn rolled_columns(dimensions: &[RollupDimension], selection: &[usize]) -> BTreeSet<usize> {
    let mut rolled = BTreeSet::new();
    for (dimension, depth) in dimensions.iter().zip(selection) {
        let keep = dimension.levels.len().saturating_sub(*depth);
        for level in &dimension.levels[keep..] {
            rolled.extend(level.iter().copied());
        }
    }
    rolled
}

/// Applies the `ROLLUPADDISSUBTOTAL` filters that apply at the selection's rollup level: the
/// grand-total filter restricts the grand total, a per-level filter the subtotals that level's
/// flag marks. Detail rows (and shallower subtotals) keep the unfiltered grouping, so a leading
/// `TREATAS` does not remove them. The extended filter set is built once per selection, not per
/// combination.
fn apply_rollup_filters(
    ev: &Evaluator<'_>,
    rollup_filters: &[RollupFilter<'_>],
    dimensions: &[RollupDimension],
    selection: &[usize],
    filters: (&mut FilterContext, &mut FilterContext),
    ctx: &mut Context,
) -> Result<(), EvalError> {
    let rolled = rolled_columns(dimensions, selection);
    // Ordinary group-by columns are present even in the grand total, so a full rollup is every
    // column of the rollup dimensions, not every column of the grouping (CodeRabbit, #3422).
    let rollup_column_count: usize = dimensions.iter().map(|dimension| dimension.levels.iter().map(Vec::len).sum::<usize>()).sum();
    let (group_filters, measure_filters) = filters;
    for filter in rollup_filters {
        let applies = match filter.level {
            RollupLevel::GrandTotal => rolled.len() == rollup_column_count,
            RollupLevel::Level { dimension, level } => dimensions
                .get(dimension)
                .and_then(|rollup| selection.get(dimension).map(|depth| rollup.levels.len().saturating_sub(*depth) == level + 1))
                .unwrap_or(false),
        };
        if !applies {
            continue;
        }
        apply_filter_arg(ev, filter.expr, group_filters, ctx)?;
        apply_filter_arg(ev, filter.expr, measure_filters, ctx)?;
    }
    Ok(())
}

/// The cartesian product of the selection's per-column domains, in domain order. An empty domain
/// (a column whose table has no rows) yields no combinations at all.
fn combination_products(domains: &[Vec<Option<Scalar>>]) -> Vec<Vec<Option<Scalar>>> {
    let mut products: Vec<Vec<Option<Scalar>>> = vec![Vec::new()];
    for domain in domains {
        if domain.is_empty() {
            products.clear();
            break;
        }
        let mut next = Vec::with_capacity(products.len() * domain.len());
        for prefix in &products {
            for value in domain {
                let mut values = prefix.clone();
                values.push(value.clone());
                next.push(values);
            }
        }
        products = next;
    }
    products
}

#[allow(clippy::cognitive_complexity)] // One flat pipeline: describe, filter, auto-exist, evaluate, emit.
fn summarize_columns(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let parsed = parse_summarize_columns(ev, args)?;
    if parsed.columns.is_empty() && parsed.expressions.is_empty() {
        return Err(EvalError::new("SUMMARIZECOLUMNS needs at least one group-by column"));
    }
    let mut group_filters = ev.transitioned_filters(ctx);
    let mut measure_filters = group_filters.clone();
    for (expr, non_visual) in &parsed.filters {
        apply_filter_arg(ev, expr, &mut group_filters, ctx)?;
        if !*non_visual {
            apply_filter_arg(ev, expr, &mut measure_filters, ctx)?;
        }
    }
    let mut columns: Vec<TableColumn> = parsed.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for dimension in &parsed.dimensions {
        for (_, name) in &dimension.flags {
            columns.push(TableColumn { name: name.clone() });
        }
    }
    for (name, _, _) in &parsed.expressions {
        columns.push(TableColumn { name: name.clone() });
    }

    // The auto-exist rule applies per table: each contributing table keeps only its own grouped
    // columns. Precompute each table's grouped projections once under the measure filters so a
    // combination is an O(1) lookup instead of a full-column scan per combination.
    let single_table = {
        let mut tables = parsed.columns.iter().map(|column| column.table);
        match tables.next() {
            Some(first) if tables.all(|table| table == first) => Some(first),
            _ => None,
        }
    };
    let mut columns_by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, column) in parsed.columns.iter().enumerate() {
        columns_by_table.entry(column.table).or_default().push(index);
    }
    let auto_exist_rows = if parsed.rollup_filters.is_empty() {
        single_table.and_then(|table| {
            let width = ev.model().tables.get(table).map_or(0, |model_table| model_table.columns.len());
            let rows = ev.table(table, &measure_filters).rows;
            // The row-scan filter treats a missing trailing cell as matching every filter, which a
            // projection key cannot express; such (ragged) models keep the per-combination check.
            rows.iter().all(|row| row.len() >= width).then_some(rows)
        })
    } else {
        None
    };
    type AutoExistProjections = BTreeMap<usize, (Vec<usize>, BTreeSet<Vec<ScalarKey>>)>;

    let mut rows: Vec<Vec<Scalar>> = Vec::new();
    // Expression evaluations counted across every selection: the budget is cumulative, so
    // selections that pass their own caps one by one cannot sum into unbounded work.
    let mut evals = 0usize;
    for selection in rollup_selections(&parsed.dimensions)? {
        let rolled = rolled_columns(&parsed.dimensions, &selection);
        let mut selection_group_filters = group_filters.clone();
        let mut selection_measure_filters = measure_filters.clone();
        apply_rollup_filters(
            ev,
            &parsed.rollup_filters,
            &parsed.dimensions,
            &selection,
            (&mut selection_group_filters, &mut selection_measure_filters),
            ctx,
        )?;
        let multi_table_projections: Option<AutoExistProjections> = if single_table.is_none() {
            let mut projections = BTreeMap::new();
            let mut complete = true;
            for (table, indices) in &columns_by_table {
                let width = ev.model().tables.get(*table).map_or(0, |model_table| model_table.columns.len());
                let rows = ev.table(*table, &selection_measure_filters).rows;
                if rows.iter().any(|row| row.len() < width) {
                    complete = false;
                    break;
                }
                let active: Vec<usize> = indices.iter().copied().filter(|index| !rolled.contains(index)).collect();
                let keys = if active.is_empty() {
                    if rows.is_empty() { BTreeSet::new() } else { BTreeSet::from([Vec::new()]) }
                } else {
                    rows.iter()
                        .map(|row| {
                            active.iter().map(|&index| row.get(parsed.columns[index].column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect()
                        })
                        .collect()
                };
                projections.insert(*table, (active, keys));
            }
            complete.then_some(projections)
        } else {
            None
        };
        let mut domains: Vec<Vec<Option<Scalar>>> = Vec::with_capacity(parsed.columns.len());
        let mut combinations = 1usize;
        for (index, column) in parsed.columns.iter().enumerate() {
            if rolled.contains(&index) {
                domains.push(vec![None]);
            } else {
                let values = column_domain(ev, column, &selection_group_filters);
                combinations = combinations.saturating_mul(values.len().max(1));
                domains.push(values.into_iter().map(Some).collect());
            }
        }
        let mut flags = Vec::new();
        for (dimension, depth) in parsed.dimensions.iter().zip(&selection) {
            let keep = dimension.levels.len().saturating_sub(*depth);
            for (level, _) in &dimension.flags {
                flags.push(Scalar::Boolean(*level >= keep));
            }
        }
        // For a single-table layout this selection's existing group values are hashed once; the
        // per-combination check below then only looks a key up. The empty projection is the grand
        // total, which exists whenever the table has a row under the measure filters.
        let auto_exist = match &auto_exist_rows {
            Some(table_rows) => {
                let varying: Vec<usize> = (0..parsed.columns.len()).filter(|index| !rolled.contains(index)).collect();
                let mut projections: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
                for row in table_rows {
                    projections.insert(
                        varying.iter().map(|&index| row.get(parsed.columns[index].column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect(),
                    );
                }
                Some((varying, projections))
            }
            None => None,
        };
        let products = if let Some((varying, projections)) = &auto_exist {
            let mut domain_lookup: Vec<BTreeMap<ScalarKey, Scalar>> = Vec::with_capacity(domains.len());
            for domain in &domains {
                let mut lookup = BTreeMap::new();
                for value in domain.iter().flatten() {
                    lookup.entry(distinct_key(value)).or_insert_with(|| value.clone());
                }
                domain_lookup.push(lookup);
            }
            let mut products = Vec::new();
            for key in projections {
                if key.len() != varying.len() {
                    continue;
                }
                let mut combination = vec![None; parsed.columns.len()];
                let mut valid = true;
                for (&index, key_value) in varying.iter().zip(key) {
                    match domain_lookup[index].get(key_value) {
                        Some(value) => combination[index] = Some(value.clone()),
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid {
                    if products.len() >= MAX_GROUP_ROWS {
                        return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
                    }
                    products.push(combination);
                }
            }
            products
        } else {
            if combinations > MAX_GROUP_ROWS {
                return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
            }
            combination_products(&domains)
        };
        for combination in products {
            let mut filters = selection_measure_filters.clone();
            for (column, value) in parsed.columns.iter().zip(&combination) {
                if let Some(value) = value {
                    filters.set(column.table, column.column, [ScalarKey::from(value)]);
                }
            }
            // The grouping scope is this combination's active columns: rolled columns are not
            // part of the row's grouping, so `ISINSCOPE` reads FALSE on them and on the grand
            // total, TRUE on detail rows of the grouped columns.
            let scope: Vec<(usize, usize)> = parsed
                .columns
                .iter()
                .zip(&combination)
                .filter(|(_, value)| value.is_some())
                .map(|(column, _)| (column.table, column.column))
                .collect();
            let mut inner = Context {
                filters,
                rows: Vec::new(),
                vars: ctx.vars.clone(),
                grouping_scope: (!scope.is_empty()).then_some(scope),
                hidden_apply: ctx.hidden_apply.clone(),
                calculate_depth: ctx.calculate_depth,
            };
            let mut expression_values = Vec::with_capacity(parsed.expressions.len());
            for (_, expression, _) in &parsed.expressions {
                if evals >= MAX_EXPRESSION_EVALS {
                    return Err(EvalError::new("SUMMARIZECOLUMNS exceeded its expression evaluation budget"));
                }
                evals += 1;
                expression_values.push(ev.eval(expression, &mut inner)?);
            }
            let judged: Vec<&Scalar> =
                parsed.expressions.iter().zip(&expression_values).filter(|((_, _, ignore), _)| !*ignore).map(|(_, value)| value).collect();
            if auto_exist.is_none() {
                let exists = if let Some(projections) = &multi_table_projections {
                    projections.values().all(|(indices, keys)| {
                        let key: Vec<ScalarKey> =
                            indices.iter().map(|&index| combination[index].as_ref().map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
                        keys.contains(&key)
                    })
                } else {
                    columns_by_table.iter().all(|(table, indices)| {
                        let mut own = selection_measure_filters.clone();
                        for &index in indices {
                            if let Some(value) = &combination[index] {
                                own.set(*table, parsed.columns[index].column, [ScalarKey::from(value)]);
                            }
                        }
                        !ev.table(*table, &own).rows.is_empty()
                    })
                };
                if !exists {
                    continue;
                }
            }
            if !judged.is_empty() && judged.iter().all(|value| value.is_blank()) {
                continue;
            }
            let mut row = Vec::with_capacity(columns.len());
            for value in &combination {
                row.push(value.clone().unwrap_or(Scalar::Blank));
            }
            row.extend(flags.iter().cloned());
            row.extend(expression_values);
            if rows.len() >= MAX_GROUP_ROWS {
                return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
            }
            rows.push(row);
        }
    }
    rows.sort_by(|left, right| compare_values(left, right));
    let mut seen: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    rows.retain(|row| seen.insert(row.iter().map(distinct_key).collect()));
    Ok(TableValue::new(columns, rows))
}

#[allow(clippy::cognitive_complexity)]
// ADDMISSINGITEMS merges explicit rows, companion columns and the invisible-total filter, so the
// shape it builds reads best in one place.
fn add_missing_items(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.is_empty() {
        return Err(EvalError::new("ADDMISSINGITEMS needs a table"));
    }
    // The table argument is the first argument that is neither a column nor a companion marker.
    let mut table_index = None;
    for (index, arg) in args.iter().enumerate() {
        let column = matches!(arg, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. });
        let companion = matches!(arg, BoundExpr::Call { spec, .. } if matches!(spec.name, "ROLLUPGROUP" | "ROLLUPISSUBTOTAL"));
        if !column && !companion {
            table_index = Some(index);
            break;
        }
    }
    let Some(table_index) = table_index else {
        return Err(EvalError::new("ADDMISSINGITEMS needs a table argument"));
    };
    let table = ev.eval_table(&args[table_index], ctx)?;
    let mut show_all: Vec<ColumnRef> = Vec::new();
    for arg in &args[..table_index] {
        match arg {
            BoundExpr::Call { spec, args: inner } if spec.name == "ROLLUPGROUP" => {
                for column in inner {
                    show_all.push(resolve_column(ev, column)?);
                }
            }
            other => show_all.push(resolve_column(ev, other)?),
        }
    }
    let mut subtotal: Vec<(ColumnRef, String)> = Vec::new();
    let mut filter_exprs: Vec<&BoundExpr> = Vec::new();
    for arg in &args[table_index + 1..] {
        match arg {
            BoundExpr::Call { spec, args: inner } if spec.name == "ROLLUPISSUBTOTAL" => {
                let mut index = 0usize;
                while index < inner.len() {
                    let column = match &inner[index] {
                        BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => resolve_column(ev, &inner[index])?,
                        other => {
                            filter_exprs.push(other);
                            index += 1;
                            continue;
                        }
                    };
                    index += 1;
                    let Some(name) = inner.get(index).and_then(|arg| reference_name(ev, arg)) else {
                        return Err(EvalError::new("ROLLUPISSUBTOTAL needs an IsSubtotal column name after each group-by column"));
                    };
                    index += 1;
                    subtotal.push((column, name));
                    if let Some(next) = inner.get(index) {
                        let is_filter =
                            !matches!(next, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } | BoundExpr::Literal(Literal::String(_)));
                        if is_filter {
                            filter_exprs.push(next);
                            index += 1;
                        }
                    }
                }
            }
            BoundExpr::Call { spec, .. } if spec.name == "ROLLUPGROUP" => {}
            BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => {}
            other => filter_exprs.push(other),
        }
    }
    if show_all.is_empty() {
        return Ok(table);
    }
    let mut domain_filters = ctx.filters.clone();
    for expr in &filter_exprs {
        apply_filter_arg(ev, expr, &mut domain_filters, ctx)?;
    }
    let mut domains: Vec<Vec<Scalar>> = Vec::with_capacity(show_all.len());
    let mut combinations = 1usize;
    for column in &show_all {
        let values = column_domain(ev, column, &domain_filters);
        combinations = combinations.saturating_mul(values.len().max(1));
        domains.push(values);
    }
    if combinations > MAX_GROUP_ROWS {
        return Err(EvalError::new("ADDMISSINGITEMS has too many missing items"));
    }
    let positions: Vec<Option<usize>> = show_all.iter().map(|column| table.column_index(&column.name)).collect();
    let flag_positions: Vec<Option<usize>> = subtotal.iter().map(|(_, flag_name)| table.column_index(flag_name)).collect();
    // A row is identified by its values *and* its row kind: the grand total shares the blank
    // Region of the blank detail row it summarizes, so the flags must join the key or
    // `ADDMISSINGITEMS` would treat the total as the missing detail and never restore it.
    let mut existing: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    for row in &table.rows {
        let values: Vec<ScalarKey> =
            positions.iter().map(|position| position.and_then(|index| row.get(index)).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
        let flags: Vec<bool> = flag_positions
            .iter()
            .map(|position| position.and_then(|index| row.get(index)).is_some_and(|value| matches!(value, Scalar::Boolean(true))))
            .collect();
        existing.insert((values, flags));
    }
    let mut products: Vec<Vec<Scalar>> = vec![Vec::new()];
    for domain in &domains {
        if domain.is_empty() {
            products.clear();
            break;
        }
        let mut next = Vec::with_capacity(products.len() * domain.len());
        for prefix in &products {
            for value in domain {
                let mut values = prefix.clone();
                values.push(value.clone());
                next.push(values);
            }
        }
        products = next;
    }
    // Every generated row is a detail row for the columns `ADDMISSINGITEMS` shows: even a
    // blank-valued item is a real (blank) member, not a subtotal, so its flag is FALSE. A flag
    // for a column outside `show_all` does not vary per item and stays a subtotal.
    let flags: Vec<bool> = subtotal
        .iter()
        .map(|(column, _)| show_all.iter().position(|candidate| candidate.table == column.table && candidate.column == column.column).is_none())
        .collect();
    let mut missing = Vec::new();
    for values in products {
        let key: Vec<ScalarKey> = values.iter().map(distinct_key).collect();
        if existing.contains(&(key, flags.clone())) {
            continue;
        }
        let mut row = vec![Scalar::Blank; table.columns.len()];
        for (position, value) in positions.iter().zip(&values) {
            if let Some(position) = position
                && let Some(slot) = row.get_mut(*position)
            {
                *slot = value.clone();
            }
        }
        for ((_, flag_name), flag) in subtotal.iter().zip(&flags) {
            let Some(position) = table.column_index(flag_name) else { continue };
            if let Some(slot) = row.get_mut(position) {
                *slot = Scalar::Boolean(*flag);
            }
        }
        missing.push(row);
    }
    missing.sort_by(|left, right| compare_values(left, right));
    let mut rows = table.rows.clone();
    rows.extend(missing);
    Ok(TableValue::new(table.columns.clone(), rows).with_lineage_if(table.lineage).with_column_identities_if(table.column_identities.clone()))
}

fn number_arg(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, what: &str) -> Result<f64, EvalError> {
    ev.eval(expr, ctx)?.to_number().ok_or_else(|| EvalError::new(format!("{what} must be numeric")))
}

fn order_direction(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Literal(Literal::Boolean(value)) => Some(*value),
        BoundExpr::Literal(Literal::Integer(value)) => Some(*value != 0),
        BoundExpr::Literal(Literal::Decimal(value)) => Some(*value != 0.0),
        BoundExpr::Keyword(word) => {
            if word.eq_ignore_ascii_case("ASC") || word.eq_ignore_ascii_case("TRUE") {
                Some(true)
            } else if word.eq_ignore_ascii_case("DESC") || word.eq_ignore_ascii_case("FALSE") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn compare_scores(left: &[Scalar], right: &[Scalar], keys: &[(&BoundExpr, bool)]) -> Ordering {
    for ((left, right), (_, ascending)) in left.iter().zip(right).zip(keys) {
        // `Scalar::compare` returns `None` for incomparable values (mixed text and numbers, NaN);
        // a key with those must still produce a stable order, so fall back to a total order.
        let ordering = super::super::support::total_order(left, right);
        // `Order` defaults to descending: reverse the natural ordering unless ascending is set.
        let ordering = if *ascending { ordering } else { ordering.reverse() };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn top_n_skip(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 3 {
        return Err(EvalError::new("TOPNSKIP needs Rows, Skip and a table"));
    }
    let rows = number_arg(ev, &args[0], ctx, "TOPNSKIP Rows")?;
    let skip = number_arg(ev, &args[1], ctx, "TOPNSKIP Skip")?;
    let table = ev.eval_table(&args[2], ctx)?;
    let rows = if rows <= 0.0 { 0 } else { rows as usize };
    let skip = if skip <= 0.0 { 0 } else { skip as usize };
    if skip > 0 && table.lineage.is_none() {
        return Err(EvalError::new("TOPNSKIP with a non-zero skip needs a table with data lineage"));
    }
    if rows == 0 {
        return Ok(TableValue::new(table.columns.clone(), Vec::new()).with_lineage_if(table.lineage));
    }
    let mut keys: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut index = 3usize;
    let mut expect_direction = false;
    while index < args.len() {
        if expect_direction
            && let Some(ascending) = order_direction(&args[index])
            && let Some(last) = keys.last_mut()
        {
            last.1 = ascending;
            expect_direction = false;
            index += 1;
            continue;
        }
        keys.push((&args[index], false));
        expect_direction = true;
        index += 1;
    }
    let mut scored: Vec<(Vec<Scalar>, Vec<Scalar>, Option<usize>)> = Vec::with_capacity(table.rows.len());
    for (row_index, row) in table.rows.iter().enumerate() {
        ctx.rows.push(frame_for(ev, &table, row, row_index));
        let scores = keys.iter().map(|(expr, _)| ev.eval(expr, ctx)).collect::<Result<Vec<_>, _>>();
        ctx.rows.pop();
        scored.push((scores?, row.clone(), table.model_index(row_index)));
    }
    scored.sort_by(|left, right| compare_scores(&left.0, &right.0, &keys));

    // TOPNSKIP takes Rows rows after Skip, in order, and extends the result through every row
    // tied with the last requested boundary. Equal fully-duplicate rows therefore stay together.
    // Each selected row keeps its model origin, so a visual calculation over the reordered result
    // still names its own occurrence among duplicate rows.
    let mut selected = Vec::with_capacity(rows.min(scored.len()));
    let mut origins = Vec::with_capacity(selected.capacity());
    let mut boundary: Option<Vec<Scalar>> = None;
    for (scores, row, origin) in scored.into_iter().skip(skip) {
        let within = selected.len() < rows;
        let tied = !within && boundary.as_ref().is_some_and(|boundary| compare_scores(boundary, &scores, &keys) == Ordering::Equal);
        if !within && !tied {
            break;
        }
        if within && selected.len() + 1 == rows {
            boundary = Some(scores);
        }
        selected.push(row);
        if let Some(origin) = origin {
            origins.push(origin);
        }
    }
    Ok(TableValue::new(table.columns.clone(), selected)
        .with_lineage_if(table.lineage)
        .with_column_identities_if(table.column_identities.clone())
        .with_row_origins(origins))
}

fn top_n_per_level(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() != 6 {
        return Err(EvalError::new("TOPNPERLEVEL needs Rows, Table, LevelsDefinition, NodesExpanded, LevelsBoundaries and a restart column name"));
    }
    let rows = number_arg(ev, &args[0], ctx, "TOPNPERLEVEL Rows")?;
    let table = ev.eval_table(&args[1], ctx)?;
    let levels_table = ev.eval_table(&args[2], ctx)?;
    let nodes_table = ev.eval_table(&args[3], ctx)?;
    let boundaries_table = ev.eval_table(&args[4], ctx)?;
    let restart_name = ev.eval(&args[5], ctx)?.to_text();
    if restart_name.is_empty() {
        return Err(EvalError::new("TOPNPERLEVEL needs a restart indicator column name"));
    }
    if table.column_index(&restart_name).is_some() {
        return Err(EvalError::new(format!("TOPNPERLEVEL cannot add `{restart_name}`: the column already exists")));
    }
    let rows = if rows <= 0.0 { 0 } else { rows as usize };
    let mut columns = table.columns.clone();
    columns.push(TableColumn { name: restart_name });
    let mut identities = table.column_identities.clone();
    if let Some(identities) = identities.as_mut() {
        identities.push(None);
    }
    if rows == 0 {
        let empty = TableValue::new(columns, Vec::new());
        return Ok(empty.with_column_identities_if(identities));
    }

    // LevelsDefinition rows are positional: LevelNumber, TotalColumnName, ColumnName, FlagOrder.
    let mut levels: BTreeMap<i64, LevelDef> = BTreeMap::new();
    for row in &levels_table.rows {
        let Some(level) = row.first().and_then(Scalar::to_number) else {
            return Err(EvalError::new("LevelsDefinition needs a level number in its first column"));
        };
        let Some(column_name) = row.get(2).map(Scalar::to_text) else {
            return Err(EvalError::new("LevelsDefinition needs a column name in its third column"));
        };
        let visible = row.get(3).and_then(Scalar::to_number).is_some_and(|flag| flag != 0.0);
        let definition = levels.entry(level as i64).or_default();
        if visible {
            definition.visible.push(column_name);
        } else {
            definition.order.push(column_name);
        }
    }
    if levels.is_empty() {
        return Err(EvalError::new("TOPNPERLEVEL needs at least one level definition"));
    }

    // NodesExpanded rows: Unknown, LevelNumber, ColumnName, ItemSelected.
    let mut selected: BTreeMap<(i64, String), Vec<Scalar>> = BTreeMap::new();
    for row in &nodes_table.rows {
        let Some(level) = row.get(1).and_then(Scalar::to_number) else { continue };
        let Some(column) = row.get(2).map(Scalar::to_text) else { continue };
        let Some(item) = row.get(3) else { continue };
        selected.entry((level as i64, column.to_ascii_lowercase())).or_default().push(item.clone());
    }

    // LevelsBoundaries rows: Unknown, LevelNumber, ColumnName, BoundaryItemValue, BoundaryType.
    // BoundaryType 2 is the first displayed item, 1 the last displayed item.
    let mut boundaries: BTreeMap<(i64, String), (Option<Scalar>, Option<Scalar>)> = BTreeMap::new();
    for row in &boundaries_table.rows {
        let Some(level) = row.get(1).and_then(Scalar::to_number) else { continue };
        let Some(column) = row.get(2).map(Scalar::to_text) else { continue };
        let Some(value) = row.get(3).cloned() else { continue };
        let Some(kind) = row.get(4).and_then(Scalar::to_number) else { continue };
        let entry = boundaries.entry((level as i64, column.to_ascii_lowercase())).or_default();
        if kind == 1.0 {
            entry.1 = Some(value);
        } else if kind == 2.0 {
            entry.0 = Some(value);
        }
    }

    let mut output: Vec<Vec<Scalar>> = Vec::new();
    for (level_number, definition) in &levels {
        let mut criteria: Vec<(usize, Vec<Scalar>)> = Vec::new();
        for ((level, column), values) in &selected {
            if level != level_number {
                continue;
            }
            if let Some(position) = table.column_index(column) {
                criteria.push((position, values.clone()));
            }
        }
        if criteria.is_empty() {
            continue;
        }
        let limits: Vec<(usize, Option<Scalar>, Option<Scalar>)> = boundaries
            .iter()
            .filter(|((level, _), _)| level == level_number)
            .filter_map(|((_, column), (first, last))| table.column_index(column).map(|position| (position, first.clone(), last.clone())))
            .collect();
        let mut order_positions: Vec<usize> = definition.order.iter().filter_map(|name| table.column_index(name)).collect();
        if order_positions.is_empty() {
            order_positions = definition.visible.iter().filter_map(|name| table.column_index(name)).collect();
        }
        let matches = |row: &[Scalar]| {
            criteria
                .iter()
                .all(|(position, values)| row.get(*position).is_some_and(|value| values.iter().any(|candidate| candidate.strict_eq(value))))
        };
        let mut candidates: Vec<(Vec<Scalar>, Vec<Scalar>)> = Vec::new();
        let mut matching: Vec<(Vec<Scalar>, Vec<Scalar>)> = Vec::new();
        for row in &table.rows {
            if !matches(row) {
                continue;
            }
            let key: Vec<Scalar> = order_positions.iter().filter_map(|position| row.get(*position).cloned()).collect();
            matching.push((key.clone(), row.clone()));
            let inside = limits.iter().all(|(position, first, last)| within_boundaries(row.get(*position), first, last));
            if inside {
                candidates.push((key, row.clone()));
            }
        }
        candidates.sort_by(|left, right| compare_values(&left.0, &right.0));
        matching.sort_by(|left, right| compare_values(&left.0, &right.0));
        let window: Vec<Vec<Scalar>> = candidates.iter().take(rows).map(|(_, row)| row.clone()).collect();
        let start_truncated = window.first().and_then(|first| matching.iter().position(|(_, row)| row == first)).is_some_and(|position| position > 0);
        let end_truncated =
            window.last().and_then(|last| matching.iter().rposition(|(_, row)| row == last)).is_some_and(|position| position + 1 < matching.len());
        for (index, row) in window.iter().enumerate() {
            let mut output_row = row.clone();
            let indicator = if index == 0 && start_truncated {
                Scalar::Integer(1)
            } else if index + 1 == window.len() && end_truncated {
                Scalar::Integer(2)
            } else {
                Scalar::Blank
            };
            output_row.push(indicator);
            output.push(output_row);
        }
        if output.len() >= MAX_GROUP_ROWS {
            return Err(EvalError::new("TOPNPERLEVEL produced too many rows"));
        }
    }
    Ok(TableValue::new(columns, output).with_column_identities_if(identities))
}

fn within_boundaries(value: Option<&Scalar>, first: &Option<Scalar>, last: &Option<Scalar>) -> bool {
    let Some(value) = value else { return false };
    if let Some(first) = first
        && value.compare(first).is_none_or(|ordering| ordering == Ordering::Less)
    {
        return false;
    }
    if let Some(last) = last
        && value.compare(last).is_none_or(|ordering| ordering == Ordering::Greater)
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DataModel, ModelColumn, ModelTable};
    use crate::{Binder, parse_expression};

    const ROWS: usize = 12_000;
    const REGIONS: usize = 50;
    // `ROWS / REGIONS` products, so every row is a distinct (Region, Product) pair.
    const PRODUCTS: usize = ROWS / REGIONS;

    /// `SUMMARIZECOLUMNS` without a measure keeps only combinations that exist in the data. That
    /// check must not rescan the source table per candidate combination: the fixture has
    /// `REGIONS * PRODUCTS` combinations, so a per-combination scan would serve tens of millions
    /// of rows from storage.
    #[test]
    fn summarize_columns_auto_exist_scans_the_group_table_once() {
        let mut rows = Vec::with_capacity(ROWS);
        for row in 0..ROWS {
            // Every (Region, Product) pair occurs exactly once.
            let region = row % REGIONS;
            let product = (row / REGIONS) % PRODUCTS;
            rows.push(vec![
                Scalar::String(format!("Region {region:02}")),
                Scalar::String(format!("Product {product:03}")),
                Scalar::Integer(row as i64),
            ]);
        }
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZECOLUMNS(Sales[Region], Sales[Product])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), ROWS, "one row per existing region/product pair");

        // One scan per group column to build the domains plus one for the auto-exist projections;
        // the per-combination implementation would serve REGIONS * PRODUCTS * ROWS rows instead.
        let stats = evaluator.storage_stats();
        assert!(stats.rows_from_storage < 6 * ROWS as u64, "auto-exist must not rescan the table per combination: {stats:?} for {ROWS} source rows");
    }
}

#[cfg(test)]
mod rollup_selection_tests {
    use super::*;

    #[test]
    fn oversized_products_are_rejected_before_allocation() {
        // Sixteen one-level dimensions: 2^16 selections fit. A 32-level next dimension would
        // multiply them into 2,162,688 entries; the size error must come from the pre-allocation
        // check instead of filling that Vec first.
        let mut dimensions: Vec<RollupDimension> =
            (0..16).map(|index| RollupDimension { levels: vec![vec![index]], flags: vec![(0, format!("Flag{index}"))] }).collect();
        assert!(rollup_selections(&dimensions).is_ok(), "2^16 selections are within the cap");
        dimensions.push(RollupDimension {
            levels: (0..32).map(|level| vec![level]).collect(),
            flags: (0..32).map(|level| (level, format!("F{level}"))).collect(),
        });
        let error = rollup_selections(&dimensions).expect_err("the product exceeds the cap");
        assert!(error.message.contains("too many rollup combinations"), "{error:?}");
    }
}
