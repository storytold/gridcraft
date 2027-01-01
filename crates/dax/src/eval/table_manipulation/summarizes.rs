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
use super::super::support::{SubtotalGuard, frame_for, table_column_sources};
use super::*;
use crate::ast::{BinaryOp, Literal};
use crate::value::{Scalar, ScalarKey, TableColumn, TableValue, distinct_key};

/// Hard cap on the rows a grouping function materializes: group sets come from the model and the
/// cartesian product of column domains is unbounded otherwise.
const MAX_GROUP_ROWS: usize = 250_000;

/// Hard cap on the relationship path states one grouping explores: a branching relationship graph
/// can have exponentially many simple paths between two tables, and an unrelated target would
/// otherwise enumerate every one before returning an empty result.
const MAX_RELATED_PATH_STATES: usize = 4096;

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

struct SummarizeColumnsArgs<'a> {
    columns: Vec<ColumnRef>,
    dimensions: Vec<RollupDimension>,
    /// Filters with a `non_visual` marker: NONVISUAL filters restrict the grouping only.
    filters: Vec<(&'a BoundExpr, bool)>,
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
        (false, false) => ScalarKey::from(left).cmp(&ScalarKey::from(right)),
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

/// One active relationship hop while resolving a related grouping column. `source_key` indexes
/// the current row (a projection position for the first hop, a model column afterwards);
/// `target_key` indexes the target table's model row.
#[derive(Clone)]
struct RelatedHop {
    /// Index of the relationship in the model; with `target_table` it identifies the key map.
    relationship: usize,
    source_key: usize,
    target_table: usize,
    target_key: usize,
}

/// An active relationship chain from the summarized table to the column's table.
struct RelatedPath {
    hops: Vec<RelatedHop>,
    target_column: usize,
}

/// A group-by column resolved against the summarized table: where a row's value comes from.
struct ColumnAccess {
    name: String,
    /// The model column index when the table has the full model layout for this column.
    direct: Option<usize>,
    /// Active relationship chains that can reach the column's table, in model order.
    related: Vec<RelatedPath>,
    /// Index of a column with the same name carried by the input's own lineage (a projection
    /// that keeps the lineage but not the model column order) or by a derived projection that has
    /// no lineage to conflict with.
    by_name: Option<usize>,
    /// The model column the grouped value comes from, when the input carries one. A computed
    /// input column has none: its value is not the model column's.
    source: Option<(usize, usize)>,
}

/// Resolves how to read `column` for every row of `table`: the direct model index, the active
/// relationship chains that reach a related table, and the same-named fallback for projections
/// that keep the column's lineage.
fn column_access(
    ev: &Evaluator<'_>,
    table: &TableValue,
    column: &ColumnRef,
    filters: &FilterContext,
    input_sources: &[Option<(usize, usize)>],
) -> Result<ColumnAccess, EvalError> {
    // Only a table with the full model layout can be read at the model index; a projection
    // (`VALUES(Sales[Region])`, `ALL(Sales[Region])`) is read by column name instead, but only
    // when the projection keeps the column's own table lineage. A derived table has no lineage to
    // conflict with, so its projection columns stay addressable by name.
    let direct = (table.lineage == Some(column.table) && table.column_index(&column.name) == Some(column.column)).then_some(column.column);
    let related = related_paths(ev, table, column.table, column.column, filters)?;
    let by_name = table.lineage.is_none_or(|lineage| lineage == column.table).then(|| table.column_index(&column.name)).flatten();
    // The grouped value is the model column's own value only when the input reads it from that
    // column: directly, through a relationship, or by a name the input's own column carries.
    let source = if direct.is_some() || !related.is_empty() {
        Some((column.table, column.column))
    } else {
        by_name.and_then(|index| input_sources.get(index).copied().flatten())
    };
    Ok(ColumnAccess { name: column.name.clone(), direct, related, by_name, source })
}

/// The active relationship chains that can supply `target_column` of `target` from a row of
/// `table`. Relationship overrides in `filters` (`USERELATIONSHIP`/`CROSSFILTER`) take precedence
/// over the model's static `inactive` and `bidirectional` flags. Traversal follows every active
/// edge and keeps each path simple, so cycles cannot loop and a chain such as
/// `Sales -> Products -> Categories` resolves to the related grouping column.
fn related_paths(
    ev: &Evaluator<'_>,
    table: &TableValue,
    target: usize,
    target_column: usize,
    filters: &FilterContext,
) -> Result<Vec<RelatedPath>, EvalError> {
    let Some(base) = table.lineage else { return Ok(Vec::new()) };
    if base == target {
        return Ok(Vec::new());
    }
    let model = ev.model();
    let mut paths = Vec::new();
    let mut frontier: std::collections::VecDeque<(usize, BTreeSet<usize>, Vec<RelatedHop>)> =
        std::collections::VecDeque::from([(base, BTreeSet::from([base]), Vec::new())]);
    let mut explored = 0usize;
    let too_large = || EvalError::new("the model's relationship graph is too large to resolve this grouping column");
    while let Some((current, visited, path)) = frontier.pop_front() {
        explored += 1;
        if explored > MAX_RELATED_PATH_STATES || frontier.len() + paths.len() > MAX_RELATED_PATH_STATES {
            return Err(too_large());
        }
        for (index, relationship) in model.relationships.iter().enumerate() {
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| super::super::RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let Some(from) = model.table_index(&relationship.from_table) else { continue };
            let Some(to) = model.table_index(&relationship.to_table) else { continue };
            let (neighbor, source_column, target_key_column) = if from == current && flow.one_to_many {
                (to, &relationship.from_column, &relationship.to_column)
            } else if to == current && flow.many_to_one {
                (from, &relationship.to_column, &relationship.from_column)
            } else {
                continue;
            };
            if neighbor == current || visited.contains(&neighbor) {
                continue;
            }
            // The first hop reads its key from the summarized table's projection; later hops read
            // the intermediate table's model row.
            let Some(source_key) = (if current == base { table.column_index(source_column) } else { model.column_index(current, source_column) })
            else {
                continue;
            };
            let Some(target_key) = model.column_index(neighbor, target_key_column) else { continue };
            let mut hops = path.clone();
            hops.push(RelatedHop { relationship: index, source_key, target_table: neighbor, target_key });
            if neighbor == target {
                paths.push(RelatedPath { hops, target_column });
            } else {
                if frontier.len() >= MAX_RELATED_PATH_STATES {
                    return Err(too_large());
                }
                let mut next_visited = visited.clone();
                next_visited.insert(neighbor);
                frontier.push_back((neighbor, next_visited, hops));
            }
        }
    }
    Ok(paths)
}

/// The target key column of one relationship hop indexed by [`ScalarKey`]. The map is built once
/// per relationship and target table and reused for every source row and projected column.
fn related_key_map(model: &crate::model::DataModel, hop: &RelatedHop) -> RelatedKeyMap {
    let mut map: RelatedKeyMap = BTreeMap::new();
    let Some(target_table) = model.tables.get(hop.target_table) else { return map };
    for (index, target_row) in target_table.rows.iter().enumerate() {
        if let Some(value) = target_row.get(hop.target_key) {
            map.entry(ScalarKey::from(value)).or_default().push(index);
        }
    }
    map
}

/// The value of a group-by column for one row: the row itself when the column belongs to the
/// table, a related-table value when the column is on a table reachable through active
/// relationships, otherwise a same-named column of the input's own lineage.
fn group_value(
    ev: &Evaluator<'_>,
    row: &[Scalar],
    access: &ColumnAccess,
    cache: &mut BTreeMap<(usize, usize), RelatedKeyMap>,
) -> Result<Scalar, EvalError> {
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

/// Follows the resolved active relationship chains for one row, reusing the key map each hop
/// built on first use. Paths are tried in model order and each hop's bucket is re-checked with
/// `strict_eq`, matching the original row-by-row linear scan.
fn related_value(ev: &Evaluator<'_>, row: &[Scalar], paths: &[RelatedPath], cache: &mut BTreeMap<(usize, usize), RelatedKeyMap>) -> Option<Scalar> {
    let model = ev.model();
    'paths: for path in paths {
        let mut current = row;
        for hop in &path.hops {
            let Some(key) = current.get(hop.source_key) else { continue 'paths };
            let map = cache.entry((hop.relationship, hop.target_table)).or_insert_with(|| related_key_map(model, hop));
            let Some(indices) = map.get(&ScalarKey::from(key)) else { continue 'paths };
            let Some(target_table) = model.tables.get(hop.target_table) else { continue 'paths };
            let mut matched = None;
            for index in indices {
                let Some(target_row) = target_table.rows.get(*index) else { continue };
                if target_row.get(hop.target_key).is_some_and(|value| value.strict_eq(key)) {
                    matched = Some(target_row);
                    break;
                }
            }
            let Some(target_row) = matched else { continue 'paths };
            current = target_row;
        }
        return current.get(path.target_column).cloned();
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

/// Groups the rows of `table` by `columns`; each entry holds the group values and the source rows.
/// The sources say which model column each grouped value came from, so a result that keeps them
/// does not bind a computed input column to a model column.
#[allow(clippy::type_complexity)]
// Each entry pairs the group's key values with the rows that fall in it.
fn group_details(
    ev: &Evaluator<'_>,
    table: &TableValue,
    columns: &[ColumnRef],
    filters: &FilterContext,
) -> Result<(Vec<(Vec<Scalar>, Vec<Vec<Scalar>>)>, Vec<Option<(usize, usize)>>), EvalError> {
    // Resolve every column and the related-table key maps once, then read them per row instead of
    // re-resolving relationships and scanning the related table for each row.
    let input_sources = table_column_sources(ev, table);
    let accesses: Vec<ColumnAccess> =
        columns.iter().map(|column| column_access(ev, table, column, filters, &input_sources)).collect::<Result<Vec<_>, _>>()?;
    let mut related_keys: BTreeMap<(usize, usize), RelatedKeyMap> = BTreeMap::new();
    let mut groups: BTreeMap<Vec<ScalarKey>, (Vec<Scalar>, Vec<Vec<Scalar>>)> = BTreeMap::new();
    for row in &table.rows {
        let mut values = Vec::with_capacity(accesses.len());
        for access in &accesses {
            values.push(group_value(ev, row, access, &mut related_keys)?);
        }
        let key: Vec<ScalarKey> = values.iter().map(distinct_key).collect();
        groups.entry(key).or_insert_with(|| (values, Vec::new())).1.push(row.clone());
    }
    if groups.len() > MAX_GROUP_ROWS {
        return Err(EvalError::new("grouping produced too many groups"));
    }
    let mut details: Vec<(Vec<Scalar>, Vec<Vec<Scalar>>)> = groups.into_values().collect();
    details.sort_by(|left, right| compare_values(&left.0, &right.0));
    let sources = accesses.iter().map(|access| access.source).collect();
    Ok((details, sources))
}

/// The subtotal rows of a rollup: for each level boundary from the finest to the coarsest, the
/// rolled-up columns are blank and excluded from the measure filter context.
fn subtotal_rows(details: &[(Vec<Scalar>, Vec<Vec<Scalar>>)], layout: &GroupLayout) -> Vec<SummaryRow> {
    let count = layout.levels.len();
    let mut rows: Vec<SummaryRow> = Vec::new();
    let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    for depth in 1..=count {
        let rolled: BTreeSet<usize> = layout.levels[count - depth..].iter().flat_map(|(start, len)| *start..start + len).collect();
        let mut prefixes: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
        for (values, _) in details {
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
                    .filter(|(values, _)| active.iter().enumerate().all(|(index, on)| !on || values.get(index) == subtotal.get(index)))
                    .flat_map(|(_, rows)| rows.iter().cloned())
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
}

/// The filters a group's expressions evaluate under: the caller's filters, the table argument's
/// own rows, the group's column values, and the leak check that proves those filters select only
/// the group's rows. Computed once per group, so the leak check's lineage scan does not repeat for
/// every added expression.
fn group_filters(ev: &Evaluator<'_>, ctx: &Context, group: &GroupContext<'_>, operation: &str) -> Result<FilterContext, EvalError> {
    let mut filters = ctx.filters.clone();
    // The table argument's own rows bound the group: `SUMMARIZE(FILTER(...), ...)` must not see
    // rows the filter removed. Applying the group's rows as column filters keeps the lineage
    // contract the evaluator already relies on.
    if let Some(lineage) = group.source.lineage
        && !group.rows.is_empty()
    {
        let rows = TableValue::new(group.source.columns.clone(), group.rows.to_vec()).with_lineage(lineage);
        apply_table_values(ev, &rows, &mut filters);
    }
    for ((column, value), active) in group.columns.iter().zip(group.values).zip(group.active) {
        if *active {
            filters.set(column.table, column.column, [ScalarKey::from(value)]);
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
    if let Some(lineage) = group.source.lineage
        && !group.rows.is_empty()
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
                .map(|row| mapped.iter().map(|(position, _)| row.get(*position).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect())
                .collect();
            let lineage_rows = ev.table(lineage, &filters);
            let leaked = lineage_rows.rows.iter().any(|row| {
                let key: Vec<ScalarKey> = mapped.iter().map(|(_, index)| row.get(*index).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect();
                !owned.contains(&key)
            });
            if leaked {
                return Err(EvalError::new(format!(
                    "{operation} cannot evaluate the table argument: the group's column filters select rows outside the group"
                )));
            }
        }
    }
    Ok(filters)
}

fn eval_in_group(ev: &Evaluator<'_>, ctx: &Context, filters: &FilterContext, expression: &BoundExpr) -> Result<Scalar, EvalError> {
    let mut inner = Context { filters: filters.clone(), rows: Vec::new(), vars: ctx.vars.clone(), grouping_scope: ctx.grouping_scope.clone() };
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
        return Ok(table.distinct_rows());
    }
    let (details, sources) = group_details(ev, &table, &layout.columns, &ctx.filters)?;
    let mut rows: Vec<SummaryRow> =
        details.iter().map(|(values, group_rows)| (values.clone(), vec![true; layout.columns.len()], group_rows.clone())).collect();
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
    // Group-key columns keep the source model column they were read from, so an iterator over the
    // result transitions context into the model. Extension columns are computed, and rolled-up
    // rows deactivate some keys (their blank value would otherwise filter the model), so a ROLLUP
    // result stays unbound.
    let column_lineage = layout.levels.is_empty().then(|| {
        let mut sources = sources;
        sources.resize(columns.len(), None);
        sources
    });
    let mut output = Vec::with_capacity(rows.len());
    for (values, active, group_rows) in rows {
        let mut row = values.clone();
        // Detail rows have every column active; a ROLLUP row deactivates the rolled-up columns.
        let rolled_up: Vec<(usize, usize)> =
            layout.columns.iter().zip(&active).filter(|(_, active)| !**active).map(|(column, _)| (column.table, column.column)).collect();
        {
            let _guard = SubtotalGuard::push(rolled_up);
            // A plain grouping needs no extension filter context; preparing one per group would
            // evaluate the same filters for every row and change any side-effect-free guard state.
            let group = GroupContext { columns: &layout.columns, values: &values, active: &active, source: &table, rows: &group_rows };
            let filters = if parsed.expressions.is_empty() { FilterContext::default() } else { group_filters(ev, ctx, &group, "SUMMARIZE")? };
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(ev, ctx, &filters, expression)?);
            }
        }
        output.push(row);
    }
    Ok(TableValue::new(columns, output).with_column_lineage_if(column_lineage))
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
        return Ok(table.distinct_rows());
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| other.table == column.table && other.column == column.column) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    let (details, sources) = group_details(ev, &table, &columns, &ctx.filters)?;
    let mut output_columns: Vec<TableColumn> = columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for (name, _) in &parsed.expressions {
        output_columns.push(TableColumn { name: name.clone() });
    }
    let active = vec![true; columns.len()];
    let mut rows = Vec::with_capacity(details.len());
    for (values, group_rows) in &details {
        let current = TableValue::new(table.columns.clone(), group_rows.clone())
            .with_lineage_if(table.lineage)
            .with_column_lineage_if(table.column_lineage.clone());
        let mut row = values.clone();
        {
            let _guard = CurrentGroupGuard::push(current);
            let group = GroupContext { columns: &columns, values, active: &active, source: &table, rows: group_rows };
            let filters = if parsed.expressions.is_empty() { FilterContext::default() } else { group_filters(ev, ctx, &group, "GROUPBY")? };
            for (_, expression) in &parsed.expressions {
                row.push(eval_in_group(ev, ctx, &filters, expression)?);
            }
        }
        rows.push(row);
    }
    // The group-key columns keep the model source they were read from; the added expression
    // columns are computed.
    let mut column_lineage = sources;
    column_lineage.resize(output_columns.len(), None);
    Ok(TableValue::new(output_columns, rows).with_column_lineage(column_lineage))
}

fn parse_summarize_columns<'a>(ev: &Evaluator<'_>, args: &'a [BoundExpr]) -> Result<SummarizeColumnsArgs<'a>, EvalError> {
    let mut columns: Vec<ColumnRef> = Vec::new();
    let mut dimensions: Vec<RollupDimension> = Vec::new();
    let mut filters: Vec<(&BoundExpr, bool)> = Vec::new();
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
                    dimensions.push(parse_rollup_dimension(ev, inner, &mut columns, &mut filters)?);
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
    Ok(SummarizeColumnsArgs { columns, dimensions, filters, expressions })
}

fn parse_rollup_dimension<'a>(
    ev: &Evaluator<'_>,
    args: &'a [BoundExpr],
    columns: &mut Vec<ColumnRef>,
    filters: &mut Vec<(&'a BoundExpr, bool)>,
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
            // The grand-total filter before the pairs and the per-level filters between them both
            // restrict the grouping; they are applied to the whole grouping (see module notes).
            other => {
                filters.push((other, false));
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
                filters.push((next, false));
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
                        Some(existing) => existing.intersection(&values).cloned().collect(),
                        None => values,
                    };
                    filters.filters.insert(key, merged);
                }
                return Ok(());
            }
            "REMOVEFILTERS" | "ALL" => {
                if args.is_empty() {
                    filters.filters.clear();
                }
                for arg in args {
                    match arg {
                        BoundExpr::Column { table, column } => {
                            filters.filters.remove(&(*table, *column));
                        }
                        BoundExpr::Table(table) => filters.remove_table(*table),
                        _ => return Err(EvalError::new(format!("{} needs a table or column reference", spec.name))),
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
                for (index, column_expr) in args[1..].iter().enumerate() {
                    let column = resolve_column(ev, column_expr)?;
                    let position = index;
                    let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
                    filters.set(column.table, column.column, keys);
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
    for (position, column) in table.columns.iter().enumerate() {
        let target = match table.lineage {
            Some(lineage) => ev.model().column_index(lineage, &column.name).map(|index| (lineage, index)),
            None => {
                let tables = ev.model().tables_with_column(&column.name);
                if tables.len() == 1 { ev.model().column_index(tables[0], &column.name).map(|index| (tables[0], index)) } else { None }
            }
        };
        let Some((table_index, column_index)) = target else { continue };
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

/// The varying columns of one rollup selection and the distinct group values they take.
fn auto_exist_projections(columns: &[ColumnRef], rolled: &BTreeSet<usize>, table_rows: &[Vec<Scalar>]) -> (Vec<usize>, BTreeSet<Vec<ScalarKey>>) {
    let varying: Vec<usize> = (0..columns.len()).filter(|index| !rolled.contains(index)).collect();
    let mut projections: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    for row in table_rows {
        projections.insert(varying.iter().map(|&index| row.get(columns[index].column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect());
    }
    (varying, projections)
}

/// Distinct existing tuples for one rollup selection of a single table, before the row limit.
fn existing_tuple_products(
    columns: &[ColumnRef],
    rolled: &BTreeSet<usize>,
    table_rows: &[Vec<Scalar>],
) -> Result<Vec<Vec<Option<Scalar>>>, EvalError> {
    let varying: Vec<usize> = (0..columns.len()).filter(|index| !rolled.contains(index)).collect();
    let mut seen = BTreeSet::new();
    let mut products = Vec::new();
    for row in table_rows {
        let key: Vec<ScalarKey> = varying.iter().map(|&index| row.get(columns[index].column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
        if !seen.insert(key) {
            continue;
        }
        if products.len() >= MAX_GROUP_ROWS {
            return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
        }
        let mut combination = vec![None; columns.len()];
        for &index in &varying {
            combination[index] = Some(row.get(columns[index].column).cloned().unwrap_or(Scalar::Blank));
        }
        products.push(combination);
    }
    Ok(products)
}

fn rollup_selections(dimensions: &[RollupDimension]) -> Result<Vec<Vec<usize>>, EvalError> {
    let mut selections: Vec<Vec<usize>> = vec![Vec::new()];
    for dimension in dimensions {
        let depths = dimension.levels.len() + 1;
        let total = selections
            .len()
            .checked_mul(depths)
            .filter(|total| *total <= MAX_GROUP_ROWS)
            .ok_or_else(|| EvalError::new("SUMMARIZECOLUMNS has too many rollup combinations"))?;
        let mut next = Vec::with_capacity(total);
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

/// Extension-only `SUMMARIZECOLUMNS`: one unkeyed group whose extensions produce a single row.
fn extension_only_columns(
    ev: &Evaluator<'_>,
    columns: Vec<TableColumn>,
    expressions: &[(String, &BoundExpr, bool)],
    filters: &FilterContext,
    ctx: &Context,
) -> Result<TableValue, EvalError> {
    let mut inner = Context { filters: filters.clone(), rows: Vec::new(), vars: ctx.vars.clone(), grouping_scope: ctx.grouping_scope.clone() };
    let mut row = Vec::with_capacity(columns.len());
    for (_, expression, _) in expressions {
        row.push(ev.eval(expression, &mut inner)?);
    }
    let judged: Vec<&Scalar> = expressions.iter().zip(&row).filter(|((_, _, ignore), _)| !*ignore).map(|(_, value)| value).collect();
    if !judged.is_empty() && judged.iter().all(|value| value.is_blank()) {
        return Ok(TableValue::new(columns, Vec::new()));
    }
    Ok(TableValue::new(columns, vec![row]))
}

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
    if parsed.columns.is_empty() {
        return extension_only_columns(ev, columns, &parsed.expressions, &measure_filters, ctx);
    }

    // The auto-exist rule asks, for every candidate combination, whether the contributing table
    // still has a row. Scanning the table per combination is quadratic in the domain sizes, so
    // when every group column belongs to one table that table is materialized once under the
    // measure filters and the projections of its group values are looked up instead. Multi-table
    // layouts keep the per-combination scan: there a filter on one table can remove rows from
    // another over a relationship, which a per-table projection cannot model.
    // Whether an expression decides visibility only depends on the IGNORE markers, so the answer
    // is the same for every combination.
    let auto_exist_only = parsed.expressions.iter().all(|(_, _, ignore)| *ignore);
    let single_table = if auto_exist_only {
        let mut tables = parsed.columns.iter().map(|column| column.table);
        match tables.next() {
            Some(first) if tables.all(|table| table == first) => Some(first),
            _ => None,
        }
    } else {
        None
    };
    let auto_exist_rows = single_table.and_then(|table| {
        let width = ev.model().tables.get(table).map_or(0, |model_table| model_table.columns.len());
        let rows = ev.table(table, &group_filters).rows;
        // The row-scan filter treats a missing trailing cell as matching every filter, which a
        // projection key cannot express; such (ragged) models keep the per-combination check.
        rows.iter().all(|row| row.len() >= width).then_some(rows)
    });

    let mut rows: Vec<Vec<Scalar>> = Vec::new();
    for selection in rollup_selections(&parsed.dimensions)? {
        let rolled = rolled_columns(&parsed.dimensions, &selection);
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
        let auto_exist = match (auto_exist_only, &auto_exist_rows) {
            (true, Some(table_rows)) => Some(auto_exist_projections(&parsed.columns, &rolled, table_rows)),
            _ => None,
        };
        let mut products: Vec<Vec<Option<Scalar>>>;
        if auto_exist_only
            && single_table.is_some()
            && let Some(table_rows) = &auto_exist_rows
        {
            products = existing_tuple_products(&parsed.columns, &rolled, table_rows)?;
        } else {
            let mut domains: Vec<Vec<Option<Scalar>>> = Vec::with_capacity(parsed.columns.len());
            let mut combinations = 1usize;
            for (index, column) in parsed.columns.iter().enumerate() {
                if rolled.contains(&index) {
                    domains.push(vec![None]);
                } else {
                    let values = column_domain(ev, column, &group_filters);
                    combinations = combinations.saturating_mul(values.len().max(1));
                    domains.push(values.into_iter().map(Some).collect());
                }
            }
            if combinations > MAX_GROUP_ROWS {
                return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
            }
            products = vec![Vec::new()];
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
        }
        for combination in products {
            let mut filters = measure_filters.clone();
            for (column, value) in parsed.columns.iter().zip(&combination) {
                if let Some(value) = value {
                    filters.set(column.table, column.column, [ScalarKey::from(value)]);
                }
            }
            let mut inner = Context { filters, rows: Vec::new(), vars: ctx.vars.clone(), grouping_scope: ctx.grouping_scope.clone() };
            let mut expression_values = Vec::with_capacity(parsed.expressions.len());
            for (_, expression, _) in &parsed.expressions {
                expression_values.push(ev.eval(expression, &mut inner)?);
            }
            let judged: Vec<&Scalar> =
                parsed.expressions.iter().zip(&expression_values).filter(|((_, _, ignore), _)| !*ignore).map(|(_, value)| value).collect();
            if judged.is_empty() {
                // No measure decides visibility: keep only combinations that exist in the data,
                // which is the auto-exist rule for columns of one table.
                match &auto_exist {
                    Some((varying, projections)) => {
                        let key: Vec<ScalarKey> = varying
                            .iter()
                            .map(|&index| combination.get(index).and_then(|value| value.as_ref()).map(distinct_key).unwrap_or(ScalarKey::Blank))
                            .collect();
                        if !projections.contains(&key) {
                            continue;
                        }
                    }
                    None => {
                        let tables: BTreeSet<usize> = parsed.columns.iter().map(|column| column.table).collect();
                        if tables.iter().any(|table| ev.table(*table, &inner.filters).rows.is_empty()) {
                            continue;
                        }
                    }
                }
            } else if judged.iter().all(|value| value.is_blank()) {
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
    // Ordinary group-by columns keep their source model column; subtotal indicator and extension
    // columns are computed. Rolled-up rows deactivate keys, so a rollup result stays unbound.
    let column_lineage = parsed.dimensions.is_empty().then(|| {
        let mut sources: Vec<Option<(usize, usize)>> = parsed.columns.iter().map(|column| Some((column.table, column.column))).collect();
        sources.resize(columns.len(), None);
        sources
    });
    Ok(TableValue::new(columns, rows).with_column_lineage_if(column_lineage))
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
    let mut existing: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    for row in &table.rows {
        let mut key: Vec<ScalarKey> =
            positions.iter().map(|position| position.and_then(|index| row.get(index)).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
        key.extend(flag_positions.iter().map(|position| position.and_then(|index| row.get(index)).map(distinct_key).unwrap_or(ScalarKey::Blank)));
        existing.insert(key);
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
    let mut missing = Vec::new();
    for values in products {
        let mut key: Vec<ScalarKey> = values.iter().map(distinct_key).collect();
        key.extend((0..subtotal.len()).map(|_| distinct_key(&Scalar::Boolean(false))));
        if existing.contains(&key) {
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
        for (_, flag_name) in &subtotal {
            let Some(position) = table.column_index(flag_name) else { continue };
            if let Some(slot) = row.get_mut(position) {
                *slot = Scalar::Boolean(false);
            }
        }
        missing.push(row);
    }
    missing.sort_by(|left, right| compare_values(left, right));
    let mut rows = table.rows.clone();
    rows.extend(missing);
    Ok(TableValue::new(table.columns.clone(), rows).with_lineage_if(table.lineage).with_column_lineage_if(table.column_lineage.clone()))
}

fn number_arg(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, what: &str) -> Result<f64, EvalError> {
    ev.eval(expr, ctx)?.to_number().ok_or_else(|| EvalError::new(format!("{what} must be numeric")))
}

fn order_is_ascending(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Literal(Literal::Boolean(value)) => *value,
        BoundExpr::Literal(Literal::Integer(value)) => *value != 0,
        BoundExpr::Literal(Literal::Decimal(value)) => *value != 0.0,
        _ => false,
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

/// Whether every ORDERBY key compares equal under the model's comparison rules (case-insensitive
/// text, numeric coercion) before the total order's deterministic spelling fallback.
fn same_model_keys(left: &[Scalar], right: &[Scalar], keys: &[(&BoundExpr, bool)]) -> bool {
    left.iter().zip(right).zip(keys).all(|((left, right), _)| match left.compare(right) {
        Some(ordering) => ordering == Ordering::Equal,
        None => super::super::support::total_order(left, right) == Ordering::Equal,
    })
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
        return Ok(TableValue::new(table.columns.clone(), Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_lineage_if(table.column_lineage.clone()));
    }
    let mut keys: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut index = 3usize;
    while index < args.len() {
        match &args[index] {
            BoundExpr::Literal(Literal::Integer(_)) | BoundExpr::Literal(Literal::Boolean(_)) | BoundExpr::Literal(Literal::Decimal(_)) => {
                if let Some(last) = keys.last_mut() {
                    last.1 = order_is_ascending(&args[index]);
                }
            }
            BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) if word.eq_ignore_ascii_case("ASC") => {
                if let Some(last) = keys.last_mut() {
                    last.1 = true;
                }
            }
            BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) if word.eq_ignore_ascii_case("DESC") => {
                if let Some(last) = keys.last_mut() {
                    last.1 = false;
                }
            }
            other => keys.push((other, false)),
        }
        index += 1;
    }
    let mut scored: Vec<(Vec<Scalar>, Vec<Scalar>)> = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        ctx.rows.push(frame_for(ev, &table, row));
        let scores = keys.iter().map(|(expr, _)| ev.eval(expr, ctx)).collect::<Result<Vec<_>, _>>();
        ctx.rows.pop();
        scored.push((scores?, row.clone()));
    }
    scored.sort_by(|left, right| compare_scores(&left.0, &right.0, &keys));

    // TOPNSKIP returns Rows rows after Skip, in order, and includes any further rows tied at
    // the Nth boundary row's ordering keys.
    let start = skip.min(scored.len());
    let remaining = scored.len().saturating_sub(start);
    if remaining == 0 || rows == 0 {
        return Ok(TableValue::new(table.columns.clone(), Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_lineage_if(table.column_lineage.clone()));
    }
    let boundary = scored[start + rows.min(remaining) - 1].0.clone();
    let mut selected = Vec::new();
    for (scores, row) in scored.iter().skip(start) {
        if selected.len() < rows || same_model_keys(scores, &boundary, &keys) {
            selected.push(row.clone());
        } else {
            break;
        }
    }
    Ok(TableValue::new(table.columns.clone(), selected).with_lineage_if(table.lineage).with_column_lineage_if(table.column_lineage.clone()))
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
    if rows == 0 {
        return Ok(TableValue::new(columns, Vec::new()));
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
    Ok(TableValue::new(columns, output))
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
