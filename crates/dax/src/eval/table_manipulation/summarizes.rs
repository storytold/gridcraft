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

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use super::super::FilterContext;
use super::super::support::{SubtotalGuard, frame_for_at, table_fingerprint};
use super::*;
use crate::ast::{BinaryOp, Literal};
use crate::value::{Scalar, ScalarKey, TableColumn, TableValue, distinct_key, folded_key, relationship_key};

/// Hard cap on the rows a grouping function materializes: group sets come from the model and the
/// cartesian product of column domains is unbounded otherwise.
const MAX_GROUP_ROWS: usize = 250_000;

/// Hard cap on the scalar payload a grouping function retains. A row count alone does not bound
/// the bytes copied into the output: a thousand groups carrying a megabyte string each would clone
/// a gigabyte.
const MAX_SUMMARIZE_BYTES: usize = 64 * 1024 * 1024;

/// Charges one retained summary row against the aggregate payload budget.
fn charge_summarize_bytes(retained: &mut usize, row: &[Scalar], name: &str) -> Result<(), EvalError> {
    let bytes = row.iter().fold(0usize, |total, value| total.saturating_add(crate::eval::scalar_bytes(value)));
    if retained.saturating_add(bytes) > MAX_SUMMARIZE_BYTES {
        return Err(EvalError::new(format!("{name} result is too large to materialize")));
    }
    *retained = retained.saturating_add(bytes);
    Ok(())
}

/// Approximate bytes of one folded group key, charged alongside the representative group values.
fn key_bytes(key: &[ScalarKey]) -> usize {
    key.iter().fold(0usize, |total, value| {
        total.saturating_add(match value {
            ScalarKey::String(text) => text.len() + 24,
            _ => 32,
        })
    })
}

/// Charges a table returned through an early (table-only or aggregate-only) path against the same
/// retained-payload budget the row loops use.
fn check_table_payload(table: &TableValue, name: &str) -> Result<(), EvalError> {
    let mut retained = 0usize;
    for row in &table.rows {
        charge_summarize_bytes(&mut retained, row, name)?;
    }
    Ok(())
}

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
    /// The column's position in the evaluated input table when it is a derived column with no
    /// model column behind it; `None` for model columns.
    derived: Option<usize>,
}

/// Whether two resolved group columns name the same grouping: model columns by identity, derived
/// columns by name (they have no model identity, and one shadowing the other is a duplicate).
fn same_group_column(left: &ColumnRef, right: &ColumnRef) -> bool {
    match (left.derived, right.derived) {
        (None, None) => left.table == right.table && left.column == right.column,
        _ => left.name.eq_ignore_ascii_case(&right.name),
    }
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
    /// Whether each column came from `ROLLUP`/`ROLLUPGROUP` and therefore has no model lineage.
    rollup_derived: Vec<bool>,
}

struct SummarizeArgs<'a> {
    group: Vec<GroupArg>,
    expressions: Vec<(String, &'a BoundExpr)>,
}

/// A `SUMMARIZECOLUMNS` rollup: its levels and the subtotal indicator column of each level.
struct RollupDimension<'a> {
    /// Column indices (into the global group column list) per level.
    levels: Vec<Vec<usize>>,
    /// Subtotal indicator name per level, in argument order.
    flags: Vec<(usize, String)>,
    /// The leading `grandtotalFilter` of the documented syntax: it restricts only the selection
    /// where every level of this dimension is rolled up.
    grandtotal: Vec<&'a BoundExpr>,
    /// `groupLevelFilter`s, each with the index of the level it follows: they restrict only the
    /// selection that retains exactly that level and rolls up everything below it, never the
    /// grand total.
    filters: Vec<(usize, &'a BoundExpr)>,
}

struct SummarizeColumnsArgs<'a> {
    columns: Vec<ColumnRef>,
    dimensions: Vec<RollupDimension<'a>>,
    /// Filters with a `non_visual` marker: NONVISUAL filters restrict the grouping only.
    filters: Vec<(&'a BoundExpr, bool)>,
    /// Added expression columns with an `IGNORE` marker.
    expressions: Vec<(String, &'a BoundExpr, bool)>,
}

/// A correlated cross-table filter's combinations, kept to bound a summary's crossed group
/// domain: the per-table projections alone admit combinations the filter never listed.
#[derive(Clone)]
struct CrossTableDomain {
    /// The filter table's columns per model table: `(filter table position, model column)`.
    groups: BTreeMap<usize, Vec<(usize, usize)>>,
    /// Every listed row folded over `groups` in table/column order.
    listed: BTreeSet<Vec<ScalarKey>>,
}

impl CrossTableDomain {
    /// The domain a table filter imposes when its per-table projection is correlated.
    fn new(table: &TableValue, groups: BTreeMap<usize, Vec<(usize, usize)>>) -> Option<Self> {
        if groups.len() < 2 || crate::eval::table_filter_projection_is_lossless(table, &groups) {
            return None;
        }
        let listed = table
            .rows
            .iter()
            .map(|row| {
                groups.values().flatten().map(|(position, _)| folded_key(&ScalarKey::from(row.get(*position).unwrap_or(&Scalar::Blank)))).collect()
            })
            .collect();
        Some(Self { groups, listed })
    }

    /// The projection of this domain onto the selection's active group columns that the filter
    /// table names. `Ok(None)` when fewer than two of the domain's tables have an active group
    /// column (the per-table projections already bound that domain). When two or more do and one
    /// of them groups by no column the filter table names, the crossed candidates cannot be
    /// checked against the listed combinations, so the filter is refused instead of widened.
    fn compile(&self, columns: &[ColumnRef], rolled: &BTreeSet<usize>) -> Result<Option<CrossTableProjection>, EvalError> {
        let mut flat_positions = Vec::new();
        let mut column_indices = Vec::new();
        let mut active_tables = 0usize;
        let mut unnamed_active = false;
        let mut offset = 0usize;
        for (table, entries) in &self.groups {
            let mut matched = Vec::new();
            for (index, column) in columns.iter().enumerate() {
                if rolled.contains(&index) || column.table != *table {
                    continue;
                }
                if let Some(entry_index) = entries.iter().position(|(_, model_column)| *model_column == column.column) {
                    matched.push((index, offset + entry_index));
                }
            }
            if !matched.is_empty() {
                active_tables += 1;
                for (index, position) in matched {
                    column_indices.push(index);
                    flat_positions.push(position);
                }
            } else if columns.iter().enumerate().any(|(index, column)| !rolled.contains(&index) && column.table == *table) {
                // The table is grouped by columns the filter table does not name.
                active_tables += 1;
                unnamed_active = true;
            }
            offset += entries.len();
        }
        if active_tables < 2 {
            return Ok(None);
        }
        if unnamed_active {
            return Err(crate::eval::correlated_filter_error());
        }
        let allowed = self.listed.iter().map(|row| flat_positions.iter().map(|position| row[*position].clone()).collect()).collect();
        Ok(Some(CrossTableProjection { column_indices, allowed }))
    }
}

/// One cross-table domain projected onto a selection's active group columns.
struct CrossTableProjection {
    column_indices: Vec<usize>,
    allowed: BTreeSet<Vec<ScalarKey>>,
}

impl CrossTableProjection {
    /// Whether the candidate's projection onto the crossing tables' group columns is listed.
    fn admits(&self, combination: &[Option<Scalar>]) -> bool {
        let key: Vec<ScalarKey> = self
            .column_indices
            .iter()
            .map(|index| {
                combination.get(*index).and_then(Option::as_ref).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank)
            })
            .collect();
        self.allowed.contains(&key)
    }
}

/// The cross-table domain a filter argument contributes, if it spans two tables with a correlated
/// projection. `KEEPFILTERS` keeps its inner filter's domain; removal modifiers contribute none.
fn cross_table_domain_of_filter(ev: &Evaluator<'_>, evaluated: &EvaluatedFilter) -> Option<CrossTableDomain> {
    match evaluated {
        EvaluatedFilter::KeepFilters(inner) => cross_table_domain_of_filter(ev, inner),
        EvaluatedFilter::Treatas { table, targets } => {
            let mut groups: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
            for (position, (table_index, column_index)) in targets.iter().enumerate() {
                groups.entry(*table_index).or_default().push((position, *column_index));
            }
            CrossTableDomain::new(table, groups)
        }
        EvaluatedFilter::Table(table) => CrossTableDomain::new(table, table_value_groups(ev, table, true)),
        _ => None,
    }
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
        // `ISSUBTOTAL` reads the rolled-up columns this module publishes, so it ships with
        // `SUMMARIZE` rather than with the other information functions.
        "ISSUBTOTAL" => is_subtotal(ev, args),
        _ => return None,
    };
    Some(result)
}

/// `ISSUBTOTAL ( <column> )`: TRUE on a subtotal row of the enclosing `SUMMARIZE`/`ROLLUP*` call,
/// FALSE on a detail row, and an error outside one — the subtotal context lives beside the
/// evaluator's other row state and only `SUMMARIZE` pushes it.
fn is_subtotal(ev: &Evaluator<'_>, args: &[BoundExpr]) -> Result<Scalar, EvalError> {
    let column = args.first().ok_or_else(|| EvalError::new("ISSUBTOTAL needs a column"))?;
    let column = ev.resolve_column(column).ok_or_else(|| EvalError::new("ISSUBTOTAL needs a column of a table"))?;
    match subtotal_columns() {
        Some(rolled_up) => Ok(Scalar::Boolean(rolled_up.contains(&column))),
        None => Err(EvalError::new("ISSUBTOTAL requires a SUMMARIZE row context")),
    }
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
            Ok(ColumnRef { table: *table, column: *column, name, derived: None })
        }
        BoundExpr::UnqualifiedColumn { name } => {
            let tables = ev.model().tables_with_column(name);
            if tables.len() != 1 {
                return Err(EvalError::new(format!("column [{name}] is ambiguous or unknown")));
            }
            let table = tables[0];
            let column = ev.model().column_index(table, name).ok_or_else(|| EvalError::new(format!("column [{name}] is unknown")))?;
            Ok(ColumnRef { table, column, name: name.clone(), derived: None })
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
        (false, false) => super::super::support::total_order(left, right),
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

/// The related-table key maps indexed by `(target_table, target_key)`. The map is built once per
/// target key column and reused for every source row and every projected column.
type RelatedKeyCache = BTreeMap<(usize, usize), RelatedKeyMap>;

/// One hop of a relationship chain from a key column of the current table to the target table's
/// key column.
#[derive(Clone)]
struct RelatedHop {
    /// Index of the relationship this hop follows.
    relationship: usize,
    /// Key column index in the current table's row: a position in the summarized row for the
    /// first hop, a model column index of the previous hop's target row afterwards.
    from_key: usize,
    target_table: usize,
    target_key: usize,
    /// True when the hop follows the relationship from the one side to the many side.
    reverse: bool,
}

/// A path of active relationships from the summarized table to the table holding the group
/// column.
struct RelatedLink {
    hops: Vec<RelatedHop>,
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
fn column_access(ev: &Evaluator<'_>, table: &TableValue, column: &ColumnRef, filters: &FilterContext) -> ColumnAccess {
    if let Some(position) = column.derived {
        // A derived column of the input table has no model column and no relationships.
        return ColumnAccess { name: column.name.clone(), direct: None, related: Vec::new(), by_name: Some(position) };
    }
    // Only a table with the full model layout can be read at the model index; a projection
    // (`VALUES(Sales[Region])`, `ALL(Sales[Region])`) is read by column name instead. A qualified
    // column of an unrelated table must not borrow a same-named column of this table: a projection
    // of the column's own table resolves by name, and a lineage-less intermediate table
    // (`SUMMARIZECOLUMNS`/`SUMMARIZE` output) resolves a qualified column through the model
    // identity its columns carry, never through a same-named column of another table.
    let direct = (table.lineage == Some(column.table) && table.column_index(&column.name) == Some(column.column)).then_some(column.column);
    let by_name = if table.lineage == Some(column.table) {
        table.column_index(&column.name)
    } else {
        (0..table.columns.len()).find(|&index| table.column_origin(index) == Some((column.table, column.column)))
    };
    // A locally resolved column never needs a relationship search (which would also explore the
    // graph for a same-table target and can be expensive on dense models).
    let related = if direct.is_some() || by_name.is_some() { Vec::new() } else { related_links(ev, table, column.table, column.column, filters) };
    ColumnAccess { name: column.name.clone(), direct, related, by_name }
}

/// The active relationships that can supply `target_column` of `target` from a row of `table`,
/// using the effective calculation relationship context (`USERELATIONSHIP`/`CROSSFILTER`) for
/// both activation and direction instead of only the model's static flags.
fn related_links(ev: &Evaluator<'_>, table: &TableValue, target: usize, target_column: usize, filters: &FilterContext) -> Vec<RelatedLink> {
    let Some(base) = table.lineage else { return Vec::new() };
    if base == target {
        return Vec::new();
    }
    let model = ev.model();
    let mut links = Vec::new();
    // Direct relationships first, preserving model order and every eligible candidate.
    for (index, relationship) in model.relationships.iter().enumerate() {
        let Some((next, from_key_name, to_key_name, reverse)) = directed_hop(model, relationship, index, base, filters) else { continue };
        if next != target {
            continue;
        }
        let Some(from_key) = table.column_index(from_key_name) else { continue };
        let Some(to_key) = model.column_index(target, to_key_name) else { continue };
        links.push(RelatedLink {
            hops: vec![RelatedHop { relationship: index, from_key, target_table: target, target_key: to_key, reverse }],
            target_column,
        });
    }
    // Multi-hop chains use one breadth-first walk over the table graph, so each table is reached
    // once. Every shortest-path edge into a reached table is kept, so alternative chains that
    // converge before the target remain available.
    let mut depth: Vec<Option<usize>> = vec![None; model.tables.len()];
    let mut parents: Vec<Vec<(usize, RelatedHop)>> = vec![Vec::new(); model.tables.len()];
    let mut target_parents: Vec<(usize, RelatedHop)> = Vec::new();
    let mut queue: VecDeque<usize> = VecDeque::new();
    if let Some(entry) = depth.get_mut(base) {
        *entry = Some(0);
    }
    for (index, relationship) in model.relationships.iter().enumerate() {
        let Some((next, from_key_name, to_key_name, reverse)) = directed_hop(model, relationship, index, base, filters) else { continue };
        let Some(to_key) = model.column_index(next, to_key_name) else { continue };
        let Some(from_key) = table.column_index(from_key_name) else { continue };
        let hop = RelatedHop { relationship: index, from_key, target_table: next, target_key: to_key, reverse };
        // Direct links to the target were already added by the direct pass above.
        if next == target {
            continue;
        }
        match depth.get(next).copied().flatten() {
            None => {
                if let Some(entry) = depth.get_mut(next) {
                    *entry = Some(1);
                }
                parents[next].push((base, hop));
                queue.push_back(next);
            }
            Some(1) => {
                if !parents[next].iter().any(|(parent, existing)| *parent == base && existing.relationship == index && existing.reverse == reverse) {
                    parents[next].push((base, hop));
                }
            }
            Some(_) => {}
        }
    }
    while let Some(current) = queue.pop_front() {
        let Some(current_depth) = depth.get(current).copied().flatten() else { continue };
        for (index, relationship) in model.relationships.iter().enumerate() {
            let Some((next, from_key_name, to_key_name, reverse)) = directed_hop(model, relationship, index, current, filters) else { continue };
            let Some(to_key) = model.column_index(next, to_key_name) else { continue };
            let Some(from_key) = model.column_index(current, from_key_name) else { continue };
            let hop = RelatedHop { relationship: index, from_key, target_table: next, target_key: to_key, reverse };
            if next == target {
                target_parents.push((current, hop));
                continue;
            }
            match depth.get(next).copied().flatten() {
                None => {
                    if let Some(entry) = depth.get_mut(next) {
                        *entry = Some(current_depth + 1);
                    }
                    parents[next].push((current, hop));
                    queue.push_back(next);
                }
                Some(existing) if existing == current_depth + 1 => {
                    if !parents[next]
                        .iter()
                        .any(|(parent, existing_hop)| *parent == current && existing_hop.relationship == index && existing_hop.reverse == reverse)
                    {
                        parents[next].push((current, hop));
                    }
                }
                Some(_) => {}
            }
        }
    }
    for (current, final_hop) in target_parents {
        if links.len() >= MAX_RELATED_CHAINS {
            break;
        }
        let mut chains: Vec<Vec<RelatedHop>> = Vec::new();
        collect_related_chains(&parents, base, current, &[final_hop], &mut chains);
        for hops in chains {
            if links.len() >= MAX_RELATED_CHAINS {
                break;
            }
            links.push(RelatedLink { hops, target_column });
        }
    }
    links
}

/// The most chains kept for one related column, so a dense graph of converging paths stays
/// bounded while alternative routes before the target remain available.
const MAX_RELATED_CHAINS: usize = 64;

/// Enumerates every shortest-path chain from `base` to `node`, appending `suffix` (the hops already
/// chosen, outermost last) so the collected chains run base-to-target.
fn collect_related_chains(parents: &[Vec<(usize, RelatedHop)>], base: usize, node: usize, suffix: &[RelatedHop], out: &mut Vec<Vec<RelatedHop>>) {
    if out.len() >= MAX_RELATED_CHAINS {
        return;
    }
    if node == base {
        out.push(suffix.iter().rev().cloned().collect());
        return;
    }
    for (previous, hop) in &parents[node] {
        let mut next = suffix.to_vec();
        next.push(hop.clone());
        collect_related_chains(parents, base, *previous, &next, out);
        if out.len() >= MAX_RELATED_CHAINS {
            return;
        }
    }
}

/// One eligible directed relationship hop from `current`: `(next table, from key name, to key name,
/// reverse)`.
fn directed_hop<'a>(
    model: &crate::model::DataModel,
    relationship: &'a crate::model::Relationship,
    index: usize,
    current: usize,
    filters: &FilterContext,
) -> Option<(usize, &'a str, &'a str, bool)> {
    let override_flow = filters.relationships.get(&index).copied();
    let pair_key = match (model.table_index(&relationship.from_table), model.table_index(&relationship.to_table)) {
        (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
        _ => None,
    };
    let selected = pair_key.and_then(|pair| filters.lookup_selection.get(&pair).copied());
    // `CROSSFILTER(..., NONE)` stops filter propagation, not row lookup: an active model
    // relationship still provides the lookup link. An inactive relationship needs a
    // `USERELATIONSHIP` selection; when one relationship of the pair is selected, the others
    // give way to it even after a nested `CROSSFILTER(..., NONE)` stops its filtering.
    let eligible = match selected {
        Some(chosen) => index == chosen,
        None => !relationship.inactive,
    };
    if !eligible {
        return None;
    }
    let from = model.table_index(&relationship.from_table)?;
    let to = model.table_index(&relationship.to_table)?;
    let reverse_allowed = relationship.bidirectional || override_flow.is_some_and(|flow| flow.many_to_one);
    if from == current && to != current {
        Some((to, &relationship.from_column, &relationship.to_column, false))
    } else if to == current && from != current && reverse_allowed {
        Some((from, &relationship.to_column, &relationship.from_column, true))
    } else {
        None
    }
}

/// The target key column of one hop indexed by [`ScalarKey`]. The map is built once per target
/// key column and reused for every source row and every projected column of the same table.
fn related_key_map(model: &crate::model::DataModel, hop: &RelatedHop) -> RelatedKeyMap {
    let mut map: RelatedKeyMap = BTreeMap::new();
    let Some(target_table) = model.tables.get(hop.target_table) else { return map };
    for (index, target_row) in target_table.rows.iter().enumerate() {
        if let Some(value) = target_row.get(hop.target_key) {
            // The map uses the relationship's equality, so an integer fact key and a decimal
            // dimension key meet in one bucket; `strict_eq` still re-checks the exact pair.
            map.entry(relationship_key(value)).or_default().push(index);
        }
    }
    map
}

/// The value of a group-by column for one row: the row itself when the column belongs to the
/// table, a related-table value when the column is on a table reachable through a relationship,
/// otherwise a column with the same name (SUMMARIZE accepts columns of the summarized table and
/// of its related tables; derived tables keep their columns by name).
fn group_value(ev: &Evaluator<'_>, row: &[Scalar], access: &ColumnAccess, cache: &mut RelatedKeyCache) -> Result<Scalar, EvalError> {
    if let Some(index) = access.direct {
        return row.get(index).cloned().ok_or_else(|| EvalError::new("row is out of range"));
    }
    if !access.related.is_empty() {
        // A fact row no relationship matches (blank or orphan foreign key) belongs to the related
        // table's blank member, as the pivot path already reports; never fall back to a same-named
        // base column, which would group the row under its own key.
        return Ok(related_value(ev, row, &access.related, cache)?.unwrap_or(Scalar::Blank));
    }
    if let Some(index) = access.by_name {
        return row.get(index).cloned().ok_or_else(|| EvalError::new("row is out of range"));
    }
    Err(EvalError::new(format!("column [{}] is not available in this table", access.name)))
}

/// Relationship equality: numbers compare by value and text under the model collation, the same
/// rule [`relationship_key`] buckets by.
fn values_equal_for_relationship(left: &Scalar, right: &Scalar) -> bool {
    left.strict_eq(right) || left.compare(right) == Some(Ordering::Equal)
}

/// Follows the resolved active relationships for one row, reusing the key map each relationship
/// built on first use. The relationships are tried in model order and the map's bucket is
/// re-checked with `strict_eq`, matching the original row-by-row linear scan.
fn related_value(ev: &Evaluator<'_>, row: &[Scalar], links: &[RelatedLink], cache: &mut RelatedKeyCache) -> Result<Option<Scalar>, EvalError> {
    let model = ev.model();
    for link in links {
        let Some(first_hop) = link.hops.first() else { continue };
        let Some(mut key) = row.get(first_hop.from_key).cloned() else { continue };
        let mut resolved: Option<&Vec<Scalar>> = None;
        let mut matched = true;
        for (position, hop) in link.hops.iter().enumerate() {
            let map = cache.entry((hop.target_table, hop.target_key)).or_insert_with(|| related_key_map(model, hop));
            let Some(indices) = map.get(&relationship_key(&key)) else {
                matched = false;
                break;
            };
            let Some(target_table) = model.tables.get(hop.target_table) else {
                matched = false;
                break;
            };
            let mut matching = indices
                .iter()
                .filter_map(|index| target_table.rows.get(*index))
                .filter(|target_row| target_row.get(hop.target_key).is_some_and(|value| values_equal_for_relationship(value, &key)));
            let Some(first) = matching.next() else {
                matched = false;
                break;
            };
            if hop.reverse && matching.next().is_some() {
                // The group-by column is on the many side: several rows answer this one, so
                // picking the first would group the row under an arbitrary value.
                return Err(EvalError::new("a group-by column on the many side of a bidirectional relationship matches several rows"));
            }
            if position + 1 == link.hops.len() {
                resolved = Some(first);
            } else {
                let Some(next_hop) = link.hops.get(position + 1) else {
                    matched = false;
                    break;
                };
                let Some(value) = first.get(next_hop.from_key) else {
                    matched = false;
                    break;
                };
                key = value.clone();
            }
        }
        if matched && let Some(target_row) = resolved {
            return Ok(target_row.get(link.target_column).cloned());
        }
    }
    Ok(None)
}

fn parse_summarize_args<'a>(
    ev: &Evaluator<'_>,
    args: &'a [BoundExpr],
    function: &str,
    input: Option<&TableValue>,
) -> Result<SummarizeArgs<'a>, EvalError> {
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
        group.push(parse_group_arg(ev, &args[index], function, input)?);
        index += 1;
    }
    Ok(SummarizeArgs { group, expressions })
}

/// Resolves a group-by column. An unqualified name checks the evaluated input table first, so a
/// derived column can be grouped and a model column of the same name cannot silently shadow it;
/// the model scope applies only when the input table does not provide the name.
fn resolve_group_column(ev: &Evaluator<'_>, expr: &BoundExpr, input: Option<&TableValue>) -> Result<ColumnRef, EvalError> {
    if let (BoundExpr::Column { table, column }, Some(input)) = (expr, input)
        && input.origins.iter().any(Option::is_some)
    {
        // Prefer the exact model column origin when it exists; the derived-slot fallback is for a
        // derived restart column that has no model-backed namesake in this input.
        if let Some(position) = (0..input.columns.len()).find(|&position| input.column_origin(position) == Some((*table, *column))) {
            let name = ev
                .model()
                .tables
                .get(*table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| column.name.clone())
                .unwrap_or_else(|| input.columns[position].name.clone());
            return Ok(ColumnRef { table: *table, column: *column, name, derived: None });
        }
        if let Some(name) = ev.model().tables.get(*table).and_then(|table| table.columns.get(*column)).map(|column| column.name.clone())
            && let Some(position) = (0..input.columns.len())
                .find(|&position| input.columns[position].name.eq_ignore_ascii_case(&name) && input.column_origin(position).is_none())
        {
            return Ok(ColumnRef { table: usize::MAX, column: position, name, derived: Some(position) });
        }
    }
    if let (BoundExpr::UnqualifiedColumn { name }, Some(input)) = (expr, input)
        && let Some(position) = input.column_index(name)
    {
        // A recorded origin keeps the model column even without table-wide lineage; a materialized
        // model table uses its lineage, and only a genuinely derived column reads its input position.
        if let Some((table, column)) = input.column_origin(position) {
            return Ok(ColumnRef { table, column, name: name.clone(), derived: None });
        }
        // A table that records per-column origins uses `None` to mark a derived column; do not
        // let the retained lineage assign a model column by name to such a column.
        if input.origins.iter().any(Option::is_some) {
            return Ok(ColumnRef { table: usize::MAX, column: position, name: name.clone(), derived: Some(position) });
        }
        if let Some(lineage) = input.lineage
            && let Some(model_column) = ev.model().column_index(lineage, name)
        {
            return Ok(ColumnRef { table: lineage, column: model_column, name: name.clone(), derived: None });
        }
        return Ok(ColumnRef { table: usize::MAX, column: position, name: name.clone(), derived: Some(position) });
    }
    resolve_column(ev, expr)
}

fn parse_group_arg(ev: &Evaluator<'_>, expr: &BoundExpr, function: &str, input: Option<&TableValue>) -> Result<GroupArg, EvalError> {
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
                    levels.push(rollup_level(ev, arg, input)?);
                }
                return Ok(GroupArg::Rollup(levels));
            }
            "ROLLUPGROUP" => return Ok(GroupArg::Group(rollup_level(ev, expr, input)?)),
            "ROLLUPADDISSUBTOTAL" | "ROLLUPISSUBTOTAL" => return Err(EvalError::new(companion_error(spec.name))),
            _ => {}
        }
    }
    Ok(GroupArg::Column(resolve_group_column(ev, expr, input)?))
}

/// The columns of one rollup level: a single column, or every column of a `ROLLUPGROUP`.
fn rollup_level(ev: &Evaluator<'_>, expr: &BoundExpr, input: Option<&TableValue>) -> Result<Vec<ColumnRef>, EvalError> {
    if let BoundExpr::Call { spec, args } = expr
        && spec.name == "ROLLUPGROUP"
    {
        if args.is_empty() {
            return Err(EvalError::new("ROLLUPGROUP needs at least one column"));
        }
        return args.iter().map(|arg| resolve_group_column(ev, arg, input)).collect();
    }
    Ok(vec![resolve_group_column(ev, expr, input)?])
}

fn group_layout(group: &[GroupArg]) -> Result<GroupLayout, EvalError> {
    let mut columns: Vec<ColumnRef> = Vec::new();
    let mut levels: Vec<(usize, usize)> = Vec::new();
    let mut rollup_derived: Vec<bool> = Vec::new();
    for arg in group {
        match arg {
            GroupArg::Column(column) => {
                columns.push(column.clone());
                rollup_derived.push(false);
            }
            GroupArg::Group(group) => {
                for column in group {
                    columns.push(column.clone());
                    rollup_derived.push(true);
                }
            }
            GroupArg::Rollup(rollup_levels) => {
                if !levels.is_empty() {
                    return Err(EvalError::new("SUMMARIZE accepts a single ROLLUP argument"));
                }
                for level in rollup_levels {
                    let start = columns.len();
                    columns.extend(level.iter().cloned());
                    rollup_derived.extend(std::iter::repeat_n(true, level.len()));
                    levels.push((start, level.len()));
                }
            }
        }
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| same_group_column(other, column)) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    Ok(GroupLayout { columns, levels, rollup_derived })
}

/// The key of a group, subtotal prefix or domain candidate: text folds to the model's
/// case-insensitive collation, the rule `VALUES`, `DISTINCTCOUNT` and the filter sets already
/// follow. Without it a column holding `"East"` and `"east"` groups twice, and each group's
/// filters then select both spellings.
fn group_key(values: &[Scalar]) -> Vec<ScalarKey> {
    values.iter().map(|value| folded_key(&ScalarKey::from(value))).collect()
}

/// One group: its key values and the indices of the source rows that fall in it.
///
/// The rows stay in the source table and the group only keeps their indices, so a wide source row
/// is not copied into every group and every subtotal that covers it.
type GroupDetail = (Vec<Scalar>, Vec<usize>);

/// Groups the rows of `table` by `columns`; each entry holds the group values and the source row
/// indices.
fn group_details(
    ev: &Evaluator<'_>,
    table: &TableValue,
    columns: &[ColumnRef],
    filters: &FilterContext,
    name: &str,
) -> Result<Vec<GroupDetail>, EvalError> {
    // Resolve every column and the related-table key maps once, then read them per row instead of
    // re-resolving relationships and scanning the related table for each row.
    let accesses: Vec<ColumnAccess> = columns.iter().map(|column| column_access(ev, table, column, filters)).collect();
    let mut related_keys: RelatedKeyCache = BTreeMap::new();
    let mut groups: BTreeMap<Vec<ScalarKey>, GroupDetail> = BTreeMap::new();
    let mut retained_values = 0usize;
    let mut retained_keys = 0usize;
    for (row_index, row) in table.rows.iter().enumerate() {
        let unavailable = table.unavailable_in_row(row_index);
        let mut values = Vec::with_capacity(accesses.len());
        for access in &accesses {
            // A locally resolved group cell the source axis could not supply must not become a
            // group key: the placeholder would silently read as an ordinary BLANK.
            if let Some(position) = access.direct.or(access.by_name)
                && unavailable.contains(&position)
            {
                return Err(EvalError::new(format!(
                    "visual calculation cannot supply computed column `[{}]` for the selected axis row",
                    access.name
                )));
            }
            values.push(group_value(ev, row, access, &mut related_keys)?);
        }
        let key: Vec<ScalarKey> = group_key(&values);
        if let Some((_, group_rows)) = groups.get_mut(&key) {
            group_rows.push(row_index);
            continue;
        }
        // Charge the group before retaining it: the representative values and the folded key each
        // clone wide payloads (`Product[Payload]`), so a large group count alone would retain
        // gigabytes before the output-row loop applies its budget. The representative values are
        // held to the output budget, and the folded keys get their own twice-budget allowance:
        // case folding can expand text (U+0130 is two bytes and folds to three), so a grouping
        // whose output fits must not be refused for its keys.
        if groups.len() >= MAX_GROUP_ROWS {
            return Err(EvalError::new("grouping produced too many groups"));
        }
        let values_bytes = values.iter().fold(0usize, |total, value| total.saturating_add(crate::eval::scalar_bytes(value)));
        if retained_values.saturating_add(values_bytes) > MAX_SUMMARIZE_BYTES {
            return Err(EvalError::new(format!("{name} result is too large to materialize")));
        }
        retained_values = retained_values.saturating_add(values_bytes);
        let key_payload = key_bytes(&key);
        if retained_keys.saturating_add(key_payload) > MAX_SUMMARIZE_BYTES.saturating_mul(2) {
            return Err(EvalError::new(format!("{name} result is too large to materialize")));
        }
        retained_keys = retained_keys.saturating_add(key_payload);
        groups.insert(key, (values, vec![row_index]));
    }
    let mut details: Vec<GroupDetail> = groups.into_values().collect();
    details.sort_by(|left, right| compare_values(&left.0, &right.0));
    Ok(details)
}

/// The subtotal rows of a rollup: for each level boundary from the finest to the coarsest, the
/// rolled-up columns are blank and excluded from the measure filter context.
fn subtotal_rows(details: &[GroupDetail], layout: &GroupLayout, name: &str) -> Result<Vec<SummaryRow>, EvalError> {
    let count = layout.levels.len();
    let mut rows: Vec<SummaryRow> = Vec::new();
    let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    let mut retained_values = 0usize;
    let mut retained_keys = 0usize;
    for depth in 1..=count {
        let mut depth_bucket_keys = 0usize;
        let rolled: BTreeSet<usize> = layout.levels[count - depth..].iter().flat_map(|(start, len)| *start..start + len).collect();
        let mut active = vec![true; layout.columns.len()];
        for index in &rolled {
            if let Some(slot) = active.get_mut(*index) {
                *slot = false;
            }
        }
        // One pass over the details per depth: every group contributes its source rows to the
        // bucket of its own subtotal prefix, so no subtotal rescans the whole detail list.
        let mut buckets: BTreeMap<Vec<ScalarKey>, usize> = BTreeMap::new();
        let mut collected: Vec<GroupDetail> = Vec::new();
        for (values, group_rows) in details {
            let prefix: Vec<ScalarKey> = values
                .iter()
                .enumerate()
                .map(|(index, value)| if rolled.contains(&index) { folded_key(&ScalarKey::Blank) } else { folded_key(&ScalarKey::from(value)) })
                .collect();
            if let Some(position) = buckets.get(&prefix).copied() {
                if let Some((_, covered)) = collected.get_mut(position) {
                    covered.extend(group_rows.iter().cloned());
                }
                continue;
            }
            let subtotal_bytes = values.iter().enumerate().fold(0usize, |total, (index, value)| {
                total.saturating_add(if rolled.contains(&index) { 32 } else { crate::eval::scalar_bytes(value) })
            });
            if retained_values.saturating_add(subtotal_bytes) > MAX_SUMMARIZE_BYTES {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            retained_values = retained_values.saturating_add(subtotal_bytes);
            let key_payload = key_bytes(&prefix);
            if retained_keys.saturating_add(key_payload) > MAX_SUMMARIZE_BYTES.saturating_mul(2) {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            retained_keys = retained_keys.saturating_add(key_payload);
            depth_bucket_keys = depth_bucket_keys.saturating_add(key_payload);
            let mut subtotal = values.clone();
            for index in &rolled {
                if let Some(value) = subtotal.get_mut(*index) {
                    *value = Scalar::Blank;
                }
            }
            buckets.insert(prefix, collected.len());
            collected.push((subtotal, group_rows.clone()));
        }
        for (subtotal, covered) in collected {
            let key = (group_key(&subtotal), active.clone());
            if seen.contains(&key) {
                continue;
            }
            let key_payload = key_bytes(&key.0);
            if retained_keys.saturating_add(key_payload) > MAX_SUMMARIZE_BYTES.saturating_mul(2) {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            retained_keys = retained_keys.saturating_add(key_payload);
            if seen.insert(key) {
                if details.len().saturating_add(rows.len()) >= MAX_GROUP_ROWS {
                    return Err(EvalError::new("grouping produced too many rows"));
                }
                rows.push((subtotal, active.clone(), covered));
            }
        }
        // The bucket map is dropped at the end of this depth; only the keys retained in `seen`
        // continue to occupy the budget.
        retained_keys = retained_keys.saturating_sub(depth_bucket_keys);
    }
    Ok(rows)
}

/// One summarised row: its group values, which columns stay active, and the table-argument rows
/// the group covers (a rollup subtotal covers the union of its groups).
type SummaryRow = (Vec<Scalar>, Vec<bool>, Vec<usize>);

struct GroupContext<'a> {
    columns: &'a [ColumnRef],
    values: &'a [Scalar],
    active: &'a [bool],
    source: &'a TableValue,
    rows: &'a [usize],
    /// The table argument is the whole lineage table as the outer filters show it, so the group's
    /// rows are exactly the ones its per-column value sets select.
    source_is_visible_table: bool,
}

#[cfg(test)]
thread_local! {
    /// Groups prepared in this thread. `prepare_group` is group-scoped work, so a row with several
    /// expressions must prepare once: the counter lets a test pin that.
    static PREPARED_GROUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Lineage tables materialised for the group leak check in this thread. The table depends only
    /// on the evaluation's own filters, so it must be built once per evaluation — not once per
    /// group, and not once per group × expression, which is what the per-row path used to do.
    static LINEAGE_MATERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Builds the filter context of one group: the table argument's own rows, then one value set per
/// active group-by column, then the leak check that a cross-column predicate cannot express.
/// The result depends only on the group, so callers compute it once and evaluate every
/// expression of that row against it. The second value is the row's grouping scope: the
/// active group-by columns, which is what `ISINSCOPE` reports for that row.
///
/// `base` carries the lineage table the leak check materialises. It is built on the first group
/// that needs it and reused by every later group of the same evaluation, so the group only pays
/// for the rows it narrows.
fn prepare_group(
    ev: &Evaluator<'_>,
    ctx: &Context,
    group: &GroupContext<'_>,
    operation: &str,
    base: &mut Option<LineageBase>,
) -> Result<(FilterContext, Vec<(usize, usize)>), EvalError> {
    let mut filters = ctx.filters.clone();
    #[cfg(test)]
    PREPARED_GROUPS.with(|count| count.set(count.get() + 1));
    // The value sets this group installs on top of the evaluation's own filters. They are the
    // group-dependent part of the leak check: the evaluation's filters are already applied to
    // `base`, so only these narrow it.
    let mut group_sets: Vec<(usize, usize, BTreeSet<ScalarKey>)> = Vec::new();
    // The table argument's own rows bound the group: `SUMMARIZE(FILTER(...), ...)` must not see
    // rows the filter removed. Applying the group's rows as column filters keeps the lineage
    // contract the evaluator already relies on.
    let has_origins = group.source.columns.iter().enumerate().any(|(position, _)| group.source.column_origin(position).is_some());
    // The group's column value sets, applied on top of the outer filters, select exactly the
    // group's rows when the table argument is the whole visible table and every active group
    // column is one of its own columns. The row filter would then be redundant, and it is costly:
    // a row filter makes every aggregate leave the storage path and rescan the table once per
    // group. A column of a related table does not qualify: its value set reaches the source only
    // through a relationship (which `CROSSFILTER(..., NONE)` switches off, and which an orphan
    // BLANK never matches), so such a group keeps the source rows as its filter.
    let value_sets_select_the_group = group.source_is_visible_table
        && group
            .source
            .lineage
            .is_some_and(|lineage| group.columns.iter().zip(group.active).all(|(column, active)| !*active || column.table == lineage));
    let rows_filter_installed = (group.source.lineage.is_some() || has_origins) && !group.rows.is_empty() && !value_sets_select_the_group;
    if rows_filter_installed {
        let covered: Vec<Vec<Scalar>> = group.rows.iter().filter_map(|index| group.source.rows.get(*index).cloned()).collect();
        let rows = TableValue::new(group.source.columns.clone(), covered)
            .with_lineage_if(group.source.lineage)
            .with_column_origins(group.source.origins.clone());
        filters.mark_inherited();
        let inherited = filters.clone();
        // The table argument was validated once for the whole call; a group's rows are a subset
        // of it and must not repeat the model-wide correlation scan.
        group_sets.extend(apply_table_values(ev, &rows, &mut filters, Some(&inherited), false, false, false)?);
    }
    for ((column, value), active) in group.columns.iter().zip(group.values).zip(group.active) {
        if !*active {
            continue;
        }
        // A group column of a related table can be BLANK for two different reasons: the related
        // table has a blank member, or the fact row's key matches nothing (an orphan). Filtering
        // the related column to BLANK would drop the orphan rows, so that group is left to the
        // table argument's own rows, which already select exactly the fact rows it covers.
        // The column is the source table's own when it belongs to the source's lineage; a name
        // match is not enough, because a star schema often names a fact column after a dimension
        // column (`Sales[Product]` and `Products[Product]`).
        let on_source = match group.source.lineage {
            Some(lineage) => column.table == lineage,
            None => group.source.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)),
        };
        let keys: BTreeSet<ScalarKey> = std::iter::once(folded_key(&ScalarKey::from(value))).collect();
        // A related column's value propagates through every relationship chain to the source
        // table. A blank related group must install its BLANK restriction for extension
        // expressions while the source rows (including orphans) stay governed by the group's row
        // filter; multiple eligible chains also need propagation blocked to keep the group exact.
        if !on_source && rows_filter_installed {
            let chains = related_links(ev, group.source, column.table, column.column, &filters);
            if value.is_blank() || chains.len() > 1 {
                for link in &chains {
                    for hop in &link.hops {
                        if hop.reverse {
                            filters.relationships.entry(hop.relationship).or_insert(RelationshipFlow::ONE_TO_MANY);
                        } else if !filters.relationships.contains_key(&hop.relationship)
                            && let Some(relationship) = ev.model().relationships.get(hop.relationship)
                        {
                            // Block only the one-to-many flow into the source rows; leave the
                            // many-to-one direction at its model default.
                            let default = RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional);
                            filters.relationships.insert(hop.relationship, RelationshipFlow { one_to_many: false, ..default });
                        }
                    }
                }
            }
        }
        filters.set(column.table, column.column, keys.clone());
        group_sets.push((column.table, column.column, keys));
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
                .filter_map(|index| group.source.rows.get(*index))
                .map(|row| group_key(&mapped.iter().map(|(position, _)| row.get(*position).cloned().unwrap_or(Scalar::Blank)).collect::<Vec<_>>()))
                .collect();
            // The evaluation's own filters are already applied to the base table, so the group
            // narrows its rows in memory. A set on another table reaches the lineage through a
            // relationship, which only the evaluator can resolve: that group materialises the
            // table with its own filters (the only genuinely group-dependent rebuild). A set that
            // replaces an outer filter with values it does not already admit must rebuild too:
            // `filters.set` replaces that filter, while narrowing would AND the group value with
            // the outer one baked into the base rows and compare an empty set, hiding the leak
            // this check exists to catch. A set the outer filter already admits narrows exactly,
            // so the common `CALCULATE(SUMMARIZE(...), Sales[Region] = "East")` case still
            // rebuilds nothing.
            let replaces_outer = group_sets.iter().filter(|(table, _, _)| *table == lineage).any(|(table, column, keys)| {
                // The group's keys are folded and the outer filter keeps the spelling of the
                // source row, so the two are compared under the model collation.
                ctx.filters
                    .filters
                    .get(&(*table, *column))
                    .is_some_and(|outer| !keys.iter().all(|key| outer.iter().any(|candidate| folded_key(candidate) == folded_key(key))))
            });
            // Tuple filters this group installed on the lineage table narrow in memory as well;
            // one on another table has to go through the evaluator.
            let mut group_tuples: Option<&Vec<crate::eval::TupleGroup>> = None;
            let mut tuple_elsewhere = false;
            for (table, groups) in &filters.tuples {
                if ctx.filters.tuples.get(table) == Some(groups) {
                    continue;
                }
                if *table == lineage {
                    group_tuples = Some(groups);
                } else {
                    tuple_elsewhere = true;
                }
            }
            // Sets on another table are applied to the lineage through relationships, but the
            // installed source-row tuple already bounds the group; `matching` ignores non-lineage
            // sets, so the leak check stays on the indexed lineage rows instead of rescanning.
            let narrowed = !replaces_outer && !tuple_elsewhere;
            let lineage_rows = if narrowed {
                base.get_or_insert_with(|| LineageBase::new(ev, lineage, &ctx.filters)).matching(&group_sets, group_tuples)
            } else {
                #[cfg(test)]
                LINEAGE_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
                ev.table(lineage, &filters).rows
            };
            let leaked = lineage_rows.iter().any(|row| {
                let key = group_key(&mapped.iter().map(|(_, index)| row.get(*index).cloned().unwrap_or(Scalar::Blank)).collect::<Vec<_>>());
                !owned.contains(&key)
            });
            if leaked {
                return Err(EvalError::new(format!(
                    "{operation} cannot evaluate the table argument: the group's column filters select rows outside the group"
                )));
            }
        }
    }
    // `ISINSCOPE` reports the group-by columns the row actually groups on, so a rolled-up column
    // leaves the scope with its `active` flag.
    let scope: Vec<(usize, usize)> =
        group.columns.iter().zip(group.active).filter(|(_, active)| **active).map(|(column, _)| (column.table, column.column)).collect();
    Ok((filters, scope))
}

/// Evaluates one expression of a summarised row against the filters and grouping scope
/// `prepare_group` built once for that row.
fn eval_in_group(
    ev: &Evaluator<'_>,
    ctx: &Context,
    expression: &BoundExpr,
    group_filters: &FilterContext,
    grouping_scope: &[(usize, usize)],
    window_filters: Option<Rc<FilterContext>>,
) -> Result<Scalar, EvalError> {
    // The outer iterator's row frames stay visible for column lookup without becoming filter
    // transitions: a group extension reading `U[V]` resolves the current outer row, while a
    // measure inside it must not inherit that row's transitioned filter.
    let rows: Vec<RowFrame> = ctx
        .rows
        .iter()
        .cloned()
        .map(|mut frame| {
            frame.transition = false;
            frame
        })
        .collect();
    let mut inner = Context {
        filters: group_filters.clone(),
        rows,
        vars: ctx.vars.clone(),
        grouping_scope: Some(grouping_scope.to_vec()),
        window_filters,
        depth: ctx.depth,
    };
    ev.eval(expression, &mut inner)
}

fn summarize(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let Some(first) = args.first() else {
        return Err(EvalError::new("SUMMARIZE needs a table"));
    };
    let (table, selection_base) = ev.eval_table_with_selection(first, ctx)?;
    let parsed = parse_summarize_args(ev, args, "SUMMARIZE", None)?;
    let layout = group_layout(&parsed.group)?;
    if layout.columns.is_empty() {
        if parsed.expressions.is_empty() {
            let result = table.distinct_rows();
            check_table_payload(&result, "SUMMARIZE")?;
            return Ok(result);
        }
        // Without a group-by column the whole table is one group, and the name/expression pairs
        // still have to be evaluated: returning the source rows would drop them silently. Only
        // model-derived columns filter the group, never a derived column that happens to share a
        // model column's name.
        let mut group_filters = ctx.filters.clone();
        group_filters.mark_inherited();
        let inherited = group_filters.clone();
        apply_table_values(ev, &table, &mut group_filters, Some(&inherited), false, true, false)?;
        let window_filters = Some(Rc::new(group_filters.clone()));
        let mut row = Vec::with_capacity(parsed.expressions.len());
        for (_, expression) in &parsed.expressions {
            row.push(eval_in_group(ev, ctx, expression, &group_filters, &[], window_filters.clone())?);
        }
        let columns = parsed.expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }).collect();
        let origins = parsed.expressions.iter().map(|_| None).collect();
        let result = TableValue::new(columns, vec![row]).with_column_origins(origins).with_cleared_filters(table.cleared_filters.iter().copied());
        check_table_payload(&result, "SUMMARIZE")?;
        return Ok(result);
    }
    // The table argument's own rows are installed as filters for every group, which projects its
    // multi-table columns per table. Validate that projection once for the whole call: every
    // group's rows are a subset of the argument's, so validating per group would rerun the
    // model-wide correlation scan for each group.
    if !parsed.expressions.is_empty() {
        let mut validation_filters = ctx.filters.clone();
        validation_filters.mark_inherited();
        let inherited = validation_filters.clone();
        apply_table_values(ev, &table, &mut validation_filters, Some(&inherited), false, true, false)?;
    }
    let details = group_details(ev, &table, &layout.columns, &ctx.filters, "SUMMARIZE")?;
    let mut rows: Vec<SummaryRow> =
        details.iter().map(|(values, group_rows)| (values.clone(), vec![true; layout.columns.len()], group_rows.clone())).collect();
    if !layout.levels.is_empty() {
        rows.extend(subtotal_rows(&details, &layout, "SUMMARIZE")?);
    }
    rows.sort_by(|left, right| compare_values(&left.0, &right.0));
    let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<bool>)> = BTreeSet::new();
    rows.retain(|(values, active, _)| seen.insert((group_key(values), active.clone())));

    let mut columns: Vec<TableColumn> = layout.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for (name, _) in &parsed.expressions {
        columns.push(TableColumn { name: name.clone() });
    }
    let mut retained_bytes = 0usize;
    let mut output = Vec::with_capacity(rows.len());
    // The selection an inferred `ALLSELECTED` window relation restores: the evaluated table
    // argument's rows, not the current group's row filters. No extension evaluates it, so skip
    // building the snapshot when there are no expression columns.
    let window_filters = if parsed.expressions.is_empty() { None } else { Some(Rc::new(window_selection_filters(ev, &table, &selection_base)?)) };
    // One lineage table for the whole evaluation: every group's leak check narrows these rows
    // instead of rebuilding the table (`prepare_group` builds it on the first group that needs it).
    let mut lineage_base: Option<LineageBase> = None;
    let source_is_visible_table = is_whole_visible_table(ev, &table, &ctx.filters);
    for (values, active, group_rows) in rows {
        let mut row = values.clone();
        // Detail rows have every column active; a ROLLUP row deactivates the rolled-up columns.
        let rolled_up: Vec<(usize, usize)> =
            layout.columns.iter().zip(&active).filter(|(_, active)| !**active).map(|(column, _)| (column.table, column.column)).collect();
        {
            let _guard = SubtotalGuard::push(rolled_up);
            if !parsed.expressions.is_empty() {
                let group = GroupContext {
                    columns: &layout.columns,
                    values: &values,
                    active: &active,
                    source: &table,
                    rows: &group_rows,
                    source_is_visible_table,
                };
                let (group_filters, grouping_scope) = prepare_group(ev, ctx, &group, "SUMMARIZE", &mut lineage_base)?;
                for (_, expression) in &parsed.expressions {
                    row.push(eval_in_group(ev, ctx, expression, &group_filters, &grouping_scope, window_filters.clone())?);
                }
            }
        }
        charge_summarize_bytes(&mut retained_bytes, &row, "SUMMARIZE")?;
        output.push(row);
    }
    let origins: Vec<Option<(usize, usize)>> = layout
        .columns
        .iter()
        .zip(&layout.rollup_derived)
        .map(|(column, derived)| if *derived { None } else { Some((column.table, column.column)) })
        .chain(parsed.expressions.iter().map(|_| None))
        .collect();
    Ok(TableValue::new(columns, output).with_column_origins(origins).with_cleared_filters(table.cleared_filters.iter().copied()))
}

fn group_by(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let mut retained_bytes = 0usize;
    let Some(first) = args.first() else {
        return Err(EvalError::new("GROUPBY needs a table"));
    };
    let table = ev.eval_table(first, ctx)?;
    let parsed = parse_summarize_args(ev, args, "GROUPBY", Some(&table))?;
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
            let result = table.distinct_rows();
            check_table_payload(&result, "GROUPBY")?;
            return Ok(result);
        }
        // Without a group-by column the whole table is one group; `GROUPBY`'s extensions iterate
        // `CURRENTGROUP()`, which is the whole table here.
        let current = TableValue::new(table.columns.clone(), table.rows.clone())
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins.clone())
            .with_cleared_filters(table.cleared_filters.iter().copied())
            .with_projected_row_cleared_filters(&table, &(0..table.rows.len()).collect::<Vec<_>>())
            .with_projected_row_unavailable(&table, &(0..table.rows.len()).collect::<Vec<_>>());
        let _guard = CurrentGroupGuard::push(current);
        // `GROUPBY` does not perform an implicit `CALCULATE` for its extension columns, including
        // in the no-group form: the outer filter context is what they see, and only
        // `CURRENTGROUP()` narrows to the selected rows.
        let group_filters = ctx.filters.clone();
        let mut row = Vec::with_capacity(parsed.expressions.len());
        for (_, expression) in &parsed.expressions {
            row.push(eval_in_group(ev, ctx, expression, &group_filters, &[], None)?);
        }
        charge_summarize_bytes(&mut retained_bytes, &row, "GROUPBY")?;
        let output_columns = parsed.expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }).collect();
        let origins = parsed.expressions.iter().map(|_| None).collect();
        return Ok(TableValue::new(output_columns, vec![row])
            .with_column_origins(origins)
            .with_cleared_filters(table.cleared_filters.iter().copied()));
    }
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].iter().any(|other| same_group_column(other, column)) {
            return Err(EvalError::new(format!("column [{}] is specified more than once", column.name)));
        }
    }
    let details = group_details(ev, &table, &columns, &ctx.filters, "GROUPBY")?;
    let mut output_columns: Vec<TableColumn> = columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for (name, _) in &parsed.expressions {
        output_columns.push(TableColumn { name: name.clone() });
    }
    let mut rows = Vec::with_capacity(details.len());
    for (values, group_rows) in &details {
        let current = TableValue::new(table.columns.clone(), group_rows.iter().filter_map(|index| table.rows.get(*index).cloned()).collect())
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins.clone())
            .with_cleared_filters(table.cleared_filters.iter().copied())
            .with_projected_row_cleared_filters(&table, group_rows)
            .with_projected_row_unavailable(&table, group_rows);
        let mut row = values.clone();
        {
            let _guard = CurrentGroupGuard::push(current);
            // `GROUPBY` does not perform an implicit `CALCULATE` for its extension columns: they
            // iterate `CURRENTGROUP()`, so the outer filter context is what they see. Only the
            // grouping scope travels with the row.
            if !parsed.expressions.is_empty() {
                let grouping_scope: Vec<(usize, usize)> =
                    columns.iter().filter(|column| column.derived.is_none()).map(|column| (column.table, column.column)).collect();
                let group_filters = ctx.filters.clone();
                for (_, expression) in &parsed.expressions {
                    row.push(eval_in_group(ev, ctx, expression, &group_filters, &grouping_scope, None)?);
                }
            }
        }
        charge_summarize_bytes(&mut retained_bytes, &row, "GROUPBY")?;
        rows.push(row);
    }
    let origins: Vec<Option<(usize, usize)>> = columns
        .iter()
        .map(|column| column.derived.map_or(Some((column.table, column.column)), |_| None))
        .chain(parsed.expressions.iter().map(|_| None))
        .collect();
    Ok(TableValue::new(output_columns, rows).with_column_origins(origins).with_cleared_filters(table.cleared_filters.iter().copied()))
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
) -> Result<RollupDimension<'a>, EvalError> {
    let mut dimension = RollupDimension { levels: Vec::new(), flags: Vec::new(), grandtotal: Vec::new(), filters: Vec::new() };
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
            // The documented syntax opens with an optional `grandtotalFilter`; one written between
            // levels is handled below, where it is attached to the level it subtotals.
            other => {
                if dimension.levels.is_empty() {
                    dimension.grandtotal.push(other);
                } else {
                    filters.push((other, false));
                }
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
                // A `groupLevelFilter` restricts the rows where its level is the deepest retained
                // one: in `ROLLUPADDISSUBTOTAL(T[Category], "C", catFilter, T[Sub], "S", subFilter)`
                // the category filter restricts the category subtotals and the subcategory filter
                // the detail rows, and neither restricts the grand total.
                dimension.filters.push((level, next));
                index += 1;
            }
        }
    }
    if dimension.levels.is_empty() {
        return Err(EvalError::new("ROLLUPADDISSUBTOTAL needs at least one group-by column"));
    }
    Ok(dimension)
}

/// Evaluates one level-scoped rollup filter and installs it. A `NONVISUAL` filter restricts the
/// group domain only, so it never narrows the measure context of the rows it keeps; an ordinary
/// visual filter applies to both. The correlation is validated later, once every level filter of
/// the selection is installed, so the argument order cannot decide whether the selection succeeds.
fn evaluate_level_filter(
    ev: &Evaluator<'_>,
    expr: &BoundExpr,
    domains: &mut Vec<CrossTableDomain>,
    ctx: &mut Context,
) -> Result<(EvaluatedFilter, bool), EvalError> {
    let evaluated = evaluate_filter_arg(ev, expr, ctx)?;
    if let Some(domain) = cross_table_domain_of_filter(ev, &evaluated) {
        domains.push(domain);
    }
    let visual = !matches!(expr, BoundExpr::Call { spec, .. } if spec.name == "NONVISUAL");
    Ok((evaluated, visual))
}

/// Whether a filter argument removes filters rather than adding them.
fn is_removal_filter(evaluated: &EvaluatedFilter) -> bool {
    matches!(evaluated, EvaluatedFilter::RemoveAll | EvaluatedFilter::RemoveTable(_) | EvaluatedFilter::RemoveColumns(_))
}

/// Evaluates the trailing filter arguments of `ADDMISSINGITEMS` once and installs them: the
/// removal modifiers first, then the other filters. A removal that follows a restoration filter
/// must not preserve the restriction the restoration created.
fn install_trailing_filters(
    ev: &Evaluator<'_>,
    filters: &[&BoundExpr],
    ctx: &mut Context,
    domain_filters: &mut FilterContext,
    inherited: &FilterContext,
) -> Result<Vec<EvaluatedFilter>, EvalError> {
    let mut applied: Vec<EvaluatedFilter> = Vec::with_capacity(filters.len());
    for expr in filters {
        applied.push(evaluate_filter_arg(ev, expr, ctx)?);
    }
    for removals_first in [true, false] {
        for evaluated in &applied {
            if is_removal_filter(evaluated) != removals_first {
                continue;
            }
            apply_evaluated_filter(ev, evaluated, domain_filters, inherited, false, false)?;
        }
    }
    Ok(applied)
}

/// One filter argument whose expressions have been evaluated once. The same value can then be
/// installed into several filter contexts without re-evaluating a volatile expression.
enum EvaluatedFilter {
    KeepFilters(Box<EvaluatedFilter>),
    Treatas { table: TableValue, targets: Vec<(usize, usize)> },
    ColumnEquals { table: usize, column: usize, keys: BTreeSet<ScalarKey> },
    Table(TableValue),
    RemoveAll,
    RemoveTable(usize),
    RemoveColumns(Vec<(usize, usize)>),
}

/// Validates the correlation of an already installed filter argument against the completed
/// sibling context. A correlated filter is refused only when the finished context still shows a
/// widening row, so the order of the filter arguments cannot decide whether the call succeeds.
fn validate_evaluated_filter(
    ev: &Evaluator<'_>,
    evaluated: &EvaluatedFilter,
    filters: &FilterContext,
    retain_inherited: bool,
) -> Result<(), EvalError> {
    match evaluated {
        EvaluatedFilter::KeepFilters(inner) => validate_evaluated_filter(ev, inner, filters, true),
        EvaluatedFilter::Treatas { table, targets } => {
            let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
            for (position, (target_table, target_column)) in targets.iter().enumerate() {
                by_table.entry(*target_table).or_default().push((position, *target_column));
            }
            let relationships = BTreeMap::new();
            crate::eval::reject_correlated_table_filter(
                ev,
                &crate::eval::CorrelationCheck { filters, relationships: &relationships, retain_inherited },
                table,
                &by_table,
            )
        }
        EvaluatedFilter::Table(table) => {
            let by_table = table_value_groups(ev, table, true);
            let relationships = BTreeMap::new();
            crate::eval::reject_correlated_table_filter(
                ev,
                &crate::eval::CorrelationCheck { filters, relationships: &relationships, retain_inherited },
                table,
                &by_table,
            )
        }
        _ => Ok(()),
    }
}

/// Evaluates a filter argument once: every table, key set or predicate is computed here, so the
/// caller can apply the result to the group and measure contexts (and rollup contexts) without
/// evaluating a volatile argument twice.
fn evaluate_filter_arg(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context) -> Result<EvaluatedFilter, EvalError> {
    if let BoundExpr::Call { spec, args } = expr {
        match spec.name {
            "NONVISUAL" => {
                let inner = args.first().ok_or_else(|| EvalError::new(format!("{} needs a table filter", spec.name)))?;
                return evaluate_filter_arg(ev, inner, ctx);
            }
            "KEEPFILTERS" => {
                let inner = args.first().ok_or_else(|| EvalError::new("KEEPFILTERS needs a table filter"))?;
                return Ok(EvaluatedFilter::KeepFilters(Box::new(evaluate_filter_arg(ev, inner, ctx)?)));
            }
            "REMOVEFILTERS" => {
                if args.is_empty() {
                    return Ok(EvaluatedFilter::RemoveAll);
                }
                if let Some(BoundExpr::Table(table)) = args.first()
                    && args.len() == 1
                {
                    return Ok(EvaluatedFilter::RemoveTable(*table));
                }
                let columns =
                    args.iter().map(|arg| resolve_column(ev, arg).map(|column| (column.table, column.column))).collect::<Result<Vec<_>, _>>()?;
                return Ok(EvaluatedFilter::RemoveColumns(columns));
            }
            "TREATAS" => {
                let table = ev.eval_table(args.first().ok_or_else(|| EvalError::new("TREATAS needs a table"))?, ctx)?;
                // One target column per source column; more targets would silently reuse the last.
                if table.columns.len() != args.len().saturating_sub(1) {
                    return Err(EvalError::new("TREATAS needs one target column per table column"));
                }
                let targets: Vec<(usize, usize)> =
                    args[1..].iter().map(|expr| resolve_column(ev, expr).map(|column| (column.table, column.column))).collect::<Result<_, _>>()?;
                return Ok(EvaluatedFilter::Treatas { table, targets });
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
            .map(|candidate| ScalarKey::from(&candidate))
            .collect();
        return Ok(EvaluatedFilter::ColumnEquals { table, column, keys });
    }
    let table = ev.eval_table(expr, ctx)?;
    // A filter table whose columns name no model column installs nothing, so the level would
    // answer over the unfiltered domain: say so, as the CALCULATE path does.
    if !filter_table_names_a_model_column(ev, &table) {
        return Err(EvalError::new("SUMMARIZECOLUMNS table filter has no source table"));
    }
    Ok(EvaluatedFilter::Table(table))
}

/// Installs an already-evaluated filter argument into `filters`.
fn apply_evaluated_filter(
    ev: &Evaluator<'_>,
    evaluated: &EvaluatedFilter,
    filters: &mut FilterContext,
    inherited: &FilterContext,
    retain_inherited: bool,
    validate: bool,
) -> Result<(), EvalError> {
    match evaluated {
        EvaluatedFilter::KeepFilters(inner) => {
            // KEEPFILTERS intersects its inner filter with the filters already in context. The
            // tuple representation is part of the filter too: dropping it would let the
            // KEEPFILTERS argument widen the rows instead of narrowing them. Only the groups the
            // inner argument added are merged; re-appending the inherited ones would multiply
            // them with every filter argument.
            let mut applied = filters.clone();
            apply_evaluated_filter(ev, inner, &mut applied, inherited, true, validate)?;
            filters.intersect_scalar_filters(&applied);
            filters.merge_new_tuples(&applied.tuples);
        }
        EvaluatedFilter::Treatas { table, targets } => {
            // Targets on one table describe row pairs, not independent value sets: installing
            // `{1,2}` on A and B would admit `(A=1,B=2)` when the source only held `(1,1)` and
            // `(2,2)`.
            let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
            for (position, (target_table, target_column)) in targets.iter().enumerate() {
                by_table.entry(*target_table).or_default().push((position, *target_column));
            }
            // Targets on different tables drop the tuples that tie the columns together, so each
            // table's columns become independent filters: exact only when the table holds every
            // combination of its per-table projections.
            if validate {
                let relationships = BTreeMap::new();
                crate::eval::reject_correlated_table_filter(
                    ev,
                    &crate::eval::CorrelationCheck { filters, relationships: &relationships, retain_inherited },
                    table,
                    &by_table,
                )?;
            }
            for (target_table, entries) in by_table {
                if entries.len() == 1 {
                    let (position, column) = entries[0];
                    let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
                    filters.set_argument(inherited, target_table, column, keys);
                } else {
                    let columns: Vec<usize> = entries.iter().map(|(_, column)| *column).collect();
                    // The tuple filter replaces the inherited filter on its own columns, but a
                    // sibling argument's restriction on them stays: the arguments of a call are
                    // ANDed, so `Grid[A] = 1` and a `TREATAS` on `Grid[A]` leave no row,
                    // whichever order they come in.
                    filters.replace_columns(inherited, target_table, &columns);
                    let rows = table.rows.iter().map(|row| entries.iter().filter_map(|(position, _)| row.get(*position)).map(distinct_key).collect());
                    filters.push_tuples(target_table, columns, rows)?;
                }
            }
        }
        EvaluatedFilter::ColumnEquals { table, column, keys } => {
            filters.set_argument(inherited, *table, *column, keys.iter().cloned());
        }
        EvaluatedFilter::Table(table) => {
            apply_table_values(ev, table, filters, Some(inherited), true, validate, retain_inherited)?;
        }
        EvaluatedFilter::RemoveAll => filters.clear_inherited(),
        EvaluatedFilter::RemoveTable(table) => filters.remove_inherited_table(*table),
        EvaluatedFilter::RemoveColumns(columns) => filters.remove_inherited_columns(columns),
    }
    Ok(())
}

/// Whether any column of a filter table names a model column, the question
/// [`apply_table_values`] answers column by column.
fn filter_table_names_a_model_column(ev: &Evaluator<'_>, table: &TableValue) -> bool {
    table.columns.iter().enumerate().any(|(position, column)| {
        table.column_origin(position).is_some()
            || table.lineage.and_then(|lineage| ev.model().column_index(lineage, &column.name)).is_some()
            || ev.model().tables_with_column(&column.name).len() == 1
    })
}

/// The model columns of `table` grouped per model table: `(table-row position, model column)`.
fn table_value_groups(ev: &Evaluator<'_>, table: &TableValue, allow_name_fallback: bool) -> BTreeMap<usize, Vec<(usize, usize)>> {
    let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for (position, column) in table.columns.iter().enumerate() {
        // The recorded origin names the model column exactly. The name lookup cannot: two tables
        // may carry a column of that name, and the restriction would then land on the wrong one.
        let recorded = table.origins.iter().any(Option::is_some);
        let target = table.column_origin(position).or_else(|| {
            if recorded {
                return None;
            }
            match table.lineage {
                Some(lineage) => ev.model().column_index(lineage, &column.name).map(|index| (lineage, index)),
                None if allow_name_fallback => {
                    let tables = ev.model().tables_with_column(&column.name);
                    if tables.len() == 1 { ev.model().column_index(tables[0], &column.name).map(|index| (tables[0], index)) } else { None }
                }
                None => None,
            }
        });
        let Some((table_index, column_index)) = target else { continue };
        by_table.entry(table_index).or_default().push((position, column_index));
    }
    by_table
}

/// Turns a table filter into column filters. When the table keeps its lineage, its columns are
/// model columns of that table; otherwise a column is matched by name against the model.
///
/// `inherited` present installs the filter as a `SUMMARIZECOLUMNS` filter argument: it replaces
/// the filter the evaluation inherited on those columns while intersecting with sibling filter
/// arguments, the same contract as `TREATAS` and scalar predicates. `None` keeps the replacing
/// installation of a group's own rows. `allow_name_fallback` controls whether a table with no
/// recorded origin or lineage may resolve a header by a unique model column name; `SUMMARIZE`
/// passes `false` so a derived `ROW("Region", ...)` never filters `Sales[Region]`.
///
/// Returns the value sets it installed, folded exactly as [`FilterContext::set`] stores them, so a
/// caller that has already materialised the filtered table can narrow its rows with them in memory
/// instead of rebuilding the table.
fn apply_table_values(
    ev: &Evaluator<'_>,
    table: &TableValue,
    filters: &mut FilterContext,
    inherited: Option<&FilterContext>,
    allow_name_fallback: bool,
    validate_correlation: bool,
    retain_inherited: bool,
) -> Result<Vec<(usize, usize, BTreeSet<ScalarKey>)>, EvalError> {
    // A table with several columns on one table is a set of *rows*, so its columns stay together as
    // a tuple filter; the per-column form below would admit value combinations the table never
    // held (`(A=1,B=1)` and `(A=2,B=2)` must not admit `(A=1,B=2)`).
    let by_table = table_value_groups(ev, table, allow_name_fallback);
    // Columns from several tables stay correlated only when the table holds every combination of
    // its per-table projections; a diagonal filter table would otherwise widen into independent
    // per-table filters. Reject it instead of installing the widened filter. An internal caller
    // that installs a table's own rows is checked too: the rows of a correlated table cannot be
    // projected per table either.
    if validate_correlation {
        let relationships = BTreeMap::new();
        crate::eval::reject_correlated_table_filter(
            ev,
            &crate::eval::CorrelationCheck { filters, relationships: &relationships, retain_inherited },
            table,
            &by_table,
        )?;
    }
    let mut applied = Vec::new();
    for (table_index, columns) in by_table {
        if columns.len() > 1 {
            let row_columns: Vec<usize> = columns.iter().map(|(_, column)| *column).collect();
            if let Some(inherited) = inherited {
                filters.replace_columns(inherited, table_index, &row_columns);
            }
            let rows = table.rows.iter().map(|row| columns.iter().filter_map(|(position, _)| row.get(*position)).map(distinct_key).collect());
            filters.push_tuples(table_index, row_columns, rows)?;
        } else if let Some((position, column_index)) = columns.first() {
            let keys: BTreeSet<ScalarKey> =
                table.rows.iter().filter_map(|row| row.get(*position)).map(|value| folded_key(&ScalarKey::from(value))).collect();
            match inherited {
                Some(inherited) => filters.set_argument(inherited, table_index, *column_index, keys.clone()),
                None => filters.set(table_index, *column_index, keys.clone()),
            }
            applied.push((table_index, *column_index, keys));
        }
    }
    Ok(applied)
}

/// Whether `table` is a whole model table with exactly the rows `filters` leave visible: every
/// model column in order, and the same rows as the evaluator's own scan of the table.
fn is_whole_visible_table(ev: &Evaluator<'_>, table: &TableValue, filters: &FilterContext) -> bool {
    let Some(lineage) = table.lineage else { return false };
    let Some(model_table) = ev.model().tables.get(lineage) else { return false };
    let full = model_table.columns.len() == table.columns.len()
        && model_table.columns.iter().zip(&table.columns).all(|(model, column)| model.name.eq_ignore_ascii_case(&column.name));
    full && {
        let visible = ev.table(lineage, filters);
        visible.rows.len() == table.rows.len() && visible.rows == table.rows
    }
}

/// The selection an inferred `ALLSELECTED` window relation restores for a `SUMMARIZE` table
/// argument: the evaluated table argument's rows, without the current group's row filters. When
/// the table is a full model table whose rows are exactly the ones the outer filters already
/// select, the outer context itself is returned; equal row counts alone do not establish that.
/// Otherwise the table's columns replace the inherited restrictions on those columns (recorded
/// origins let a lineage-less projection contribute its own columns) and unrelated filters stay.
fn window_selection_filters(ev: &Evaluator<'_>, table: &TableValue, base: &FilterContext) -> Result<FilterContext, EvalError> {
    if let Some(lineage) = table.lineage
        && let Some(model_table) = ev.model().tables.get(lineage)
    {
        let full = model_table.columns.len() == table.columns.len()
            && model_table.columns.iter().zip(&table.columns).all(|(model, column)| model.name.eq_ignore_ascii_case(&column.name));
        if full {
            let same = if base.filters.is_empty() && base.tuples.is_empty() && base.relationships.is_empty() {
                table.rows.len() == model_table.rows.len() && table.rows == model_table.rows
            } else {
                let visible = ev.table(lineage, base);
                visible.rows.len() == table.rows.len() && visible.rows == table.rows
            };
            if same {
                return Ok(base.clone());
            }
        }
    }
    let mut selection = base.clone();
    selection.mark_inherited();
    let inherited = selection.clone();
    apply_table_values(ev, table, &mut selection, Some(&inherited), false, false, false)?;
    Ok(selection)
}

/// The lineage rows of the table argument under the evaluation's own filters, materialised once
/// per `SUMMARIZE` evaluation.
///
/// The group leak check needs the lineage rows the group's filters select. Those filters are the
/// evaluation's own plus the group's value sets, so the table is built once and the group only
/// narrows its rows in memory. Rebuilding it inside the group loop cost `groups × lineage rows`
/// (and `groups × expressions × rows` before `prepare_group` hoisted the per-group work).
struct LineageBase {
    lineage: usize,
    rows: TableValue,
    /// Row indexes per column value, built the first time a group searches that column. Without
    /// it every group rescans the whole lineage, which is quadratic for a
    /// `SUMMARIZE(Sales, Sales[OrderId], "Total", SUM(Sales[Amount]))` over 100,000 orders.
    index: RefCell<BTreeMap<usize, BTreeMap<ScalarKey, Vec<usize>>>>,
}

impl LineageBase {
    fn new(ev: &Evaluator<'_>, lineage: usize, filters: &FilterContext) -> Self {
        #[cfg(test)]
        LINEAGE_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
        Self { lineage, rows: ev.table(lineage, filters), index: RefCell::new(BTreeMap::new()) }
    }

    /// The base rows matching every group value set: a column with several keys is an OR and
    /// different columns are ANDed, exactly as a [`FilterContext`] reads them. Only a matching row
    /// is cloned, so a group pays for its own rows rather than for the whole lineage.
    fn matching(&self, sets: &[(usize, usize, BTreeSet<ScalarKey>)], tuple: Option<&Vec<crate::eval::TupleGroup>>) -> Vec<Vec<Scalar>> {
        // Probe the union of every bucket of one complete predicate (all keys of a set, or every
        // tuple value of one tuple column) and check the remaining predicates on those rows only.
        // Compare predicate sizes before copying any bucket, so a small predicate is not forced to
        // copy a huge sibling predicate's rows first.
        enum Probe<'a> {
            Keys(usize, &'a BTreeSet<ScalarKey>),
            Tuple(usize, BTreeSet<ScalarKey>),
        }
        let mut best: Option<(usize, Probe)> = None;
        for (_, column, keys) in sets.iter().filter(|(table, _, _)| *table == self.lineage) {
            let index = self.column_index(*column);
            let size: usize = keys.iter().map(|key| index.get(key).map_or(0, Vec::len)).sum();
            if best.as_ref().is_none_or(|(known, _)| size < *known) {
                best = Some((size, Probe::Keys(*column, keys)));
            }
        }
        if let Some(groups) = tuple {
            for group in groups {
                for (offset, &column) in group.columns.iter().enumerate() {
                    let allowed: BTreeSet<ScalarKey> = group.rows.iter().filter_map(|row| row.get(offset).cloned()).collect();
                    let index = self.column_index(column);
                    let size: usize = allowed.iter().map(|key| index.get(key).map_or(0, Vec::len)).sum();
                    if best.as_ref().is_none_or(|(known, _)| size < *known) {
                        best = Some((size, Probe::Tuple(column, allowed)));
                    }
                }
            }
        }
        let candidates: Vec<usize> = match best {
            None => (0..self.rows.rows.len()).collect(),
            Some((_, Probe::Keys(column, keys))) => {
                let index = self.column_index(column);
                let mut rows = Vec::new();
                for key in keys {
                    if let Some(bucket) = index.get(key) {
                        rows.extend_from_slice(bucket);
                    }
                }
                rows
            }
            Some((_, Probe::Tuple(column, allowed))) => {
                let index = self.column_index(column);
                let mut rows = Vec::new();
                for key in &allowed {
                    if let Some(bucket) = index.get(key) {
                        rows.extend_from_slice(bucket);
                    }
                }
                rows
            }
        };
        candidates
            .into_iter()
            .filter_map(|index| self.rows.rows.get(index))
            .filter(|row| {
                sets.iter().all(|(table, column, keys)| {
                    *table != self.lineage
                        || keys.contains(&row.get(*column).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                }) && tuple.is_none_or(|groups| {
                    groups.iter().all(|group| {
                        let Some(key) = group.columns.iter().map(|column| row.get(*column).map(distinct_key)).collect::<Option<Vec<_>>>() else {
                            return false;
                        };
                        group.rows.contains(&key)
                    })
                })
            })
            .cloned()
            .collect()
    }

    /// The rows of one column grouped by their folded key, built once per column.
    fn column_index(&self, column: usize) -> std::cell::Ref<'_, BTreeMap<ScalarKey, Vec<usize>>> {
        if !self.index.borrow().contains_key(&column) {
            let mut index: BTreeMap<ScalarKey, Vec<usize>> = BTreeMap::new();
            for (row_index, row) in self.rows.rows.iter().enumerate() {
                let key = row.get(column).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank);
                index.entry(key).or_default().push(row_index);
            }
            self.index.borrow_mut().insert(column, index);
        }
        std::cell::Ref::map(self.index.borrow(), |index| &index[&column])
    }
}

/// Whether a table has a virtual all-BLANK row because an active relationship's many side has a
/// visible key that matches no physical row of this dimension table, directly or through a chain
/// of many-side tables that themselves carry a virtual all-BLANK row. Computed as the least fixed
/// point over all tables, so converging paths are evaluated once and cycles converge.
fn table_has_virtual_blank(ev: &Evaluator<'_>, table: usize, filters: &FilterContext) -> bool {
    let model = ev.model();
    let tables = model.tables.len();
    let mut blank = vec![false; tables];
    // Only tables that can reach `table` as a one side contribute to its virtual BLANK member:
    // walk the many-to-one edges backwards so unrelated tables are never materialized.
    let mut ancestors: BTreeSet<usize> = BTreeSet::new();
    ancestors.insert(table);
    let mut stack = vec![table];
    while let Some(current) = stack.pop() {
        for (index, relationship) in model.relationships.iter().enumerate() {
            let flow = filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| crate::eval::RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            if flow == crate::eval::RelationshipFlow::NONE {
                continue;
            }
            let Some(to) = model.table_index(&relationship.to_table) else { continue };
            if to != current {
                continue;
            }
            let Some(from) = model.table_index(&relationship.from_table) else { continue };
            if ancestors.insert(from) {
                stack.push(from);
            }
        }
    }
    // (many side, one side, whether the one side has a physical BLANK key)
    let mut edges: Vec<(usize, usize, bool)> = Vec::new();
    for (index, relationship) in model.relationships.iter().enumerate() {
        let flow = filters
            .relationships
            .get(&index)
            .copied()
            .unwrap_or_else(|| crate::eval::RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
        if flow == crate::eval::RelationshipFlow::NONE {
            continue;
        }
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        if !ancestors.contains(&to) {
            continue;
        }
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(target) = model.tables.get(to) else { continue };
        let target_keys: BTreeSet<ScalarKey> =
            target.rows.iter().filter_map(|row| row.get(to_column)).map(relationship_key).filter(|key| !crate::value::is_nan_key(key)).collect();
        let blank_key = target_keys.contains(&ScalarKey::Blank);
        if !blank[to]
            && ev.table(from, filters).rows.iter().any(|row| {
                row.get(from_column).is_some_and(|value| {
                    let key = relationship_key(value);
                    !crate::value::is_nan_key(&key) && !target_keys.contains(&key)
                })
            })
        {
            blank[to] = true;
        }
        edges.push((from, to, blank_key));
    }
    // A virtual all-BLANK row inherited from further down the chain has a BLANK foreign key; it
    // reaches the one side only when no physical row there carries that BLANK key.
    loop {
        let mut changed = false;
        for &(from, to, blank_key) in &edges {
            if blank[from] && !blank_key && !blank[to] {
                blank[to] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    blank.get(table).copied().unwrap_or(false)
}

fn column_domain(ev: &Evaluator<'_>, column: &ColumnRef, filters: &FilterContext) -> Vec<Scalar> {
    let table = ev.table(column.table, filters);
    let mut seen = BTreeSet::new();
    let mut values: Vec<Scalar> = Vec::new();
    for value in table.column(column.column) {
        if seen.insert(folded_key(&ScalarKey::from(&value))) {
            values.push(value);
        }
    }
    if table_has_virtual_blank(ev, column.table, filters) && seen.insert(folded_key(&ScalarKey::Blank)) {
        values.push(Scalar::Blank);
    }
    values.sort_by(compare_scalar);
    values
}

fn rollup_selections(dimensions: &[RollupDimension]) -> Result<Vec<Vec<usize>>, EvalError> {
    let mut selections: Vec<Vec<usize>> = vec![Vec::new()];
    for dimension in dimensions {
        let depths = dimension.levels.len() + 1;
        // Check the product before reserving it: 17 one-level dimensions already hold 131,072
        // selections, and a further 64-level dimension would reserve millions of rows first.
        let product = selections.len().saturating_mul(depths);
        if product > MAX_GROUP_ROWS {
            return Err(EvalError::new("SUMMARIZECOLUMNS has too many rollup combinations"));
        }
        let mut next = Vec::with_capacity(product);
        for selection in &selections {
            for depth in 0..depths {
                let mut extended = selection.clone();
                extended.push(depth);
                next.push(extended);
            }
        }
        if next.len() > MAX_GROUP_ROWS {
            return Err(EvalError::new("SUMMARIZECOLUMNS has too many rollup combinations"));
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

/// The existing value tuples of some group columns: the column indices (into the global group
/// column list) and the folded tuples the table actually holds for them.
type TupleProjection = (Vec<usize>, BTreeSet<Vec<ScalarKey>>);

/// One candidate group: the value of each group column, `None` for a rolled-up column.
type Candidate = Vec<Option<Scalar>>;

/// The output columns of `SUMMARIZECOLUMNS`: group columns, subtotal flags, then expressions.
fn summarize_output_columns(parsed: &SummarizeColumnsArgs<'_>) -> Vec<TableColumn> {
    let mut columns: Vec<TableColumn> = parsed.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect();
    for dimension in &parsed.dimensions {
        for (_, name) in &dimension.flags {
            columns.push(TableColumn { name: name.clone() });
        }
    }
    for (name, _, _) in &parsed.expressions {
        columns.push(TableColumn { name: name.clone() });
    }
    columns
}

/// The table every group column belongs to, when there is exactly one.
fn single_group_table(parsed: &SummarizeColumnsArgs<'_>) -> Option<usize> {
    let mut group_tables = parsed.columns.iter().map(|column| column.table);
    match group_tables.next() {
        Some(first) if group_tables.all(|table| table == first) => Some(first),
        _ => None,
    }
}

/// The measure and group filters of one rollup selection.
///
/// The filters attached to a level restrict that selection: the domain of the columns it
/// retains and the rows its measures see. A `grandtotalFilter` restricts only the selection that
/// rolls the whole dimension up; a `groupLevelFilter` only the selection that retains exactly the
/// level it follows. Returns `(selection_filters, level_filters)`.
fn selection_level_filters(
    ev: &Evaluator<'_>,
    parsed: &SummarizeColumnsArgs<'_>,
    selection: &[usize],
    base: (&FilterContext, &FilterContext),
    inherited: &FilterContext,
    domains: &mut Vec<CrossTableDomain>,
    ctx: &mut Context,
) -> Result<(FilterContext, FilterContext), EvalError> {
    let mut selection_filters = base.0.clone();
    let mut level_filters = base.1.clone();
    // Every level filter of this selection is evaluated once, and the removal modifiers are
    // installed before the other filters: a removal that follows a restoration filter must not
    // preserve the restriction the restoration created.
    let mut pending: Vec<(EvaluatedFilter, bool)> = Vec::new();
    for (dimension, depth) in parsed.dimensions.iter().zip(selection) {
        for expr in &dimension.grandtotal {
            if *depth == dimension.levels.len() {
                pending.push(evaluate_level_filter(ev, expr, domains, ctx)?);
            }
        }
        for (level, expr) in &dimension.filters {
            // `depth` counts rolled-up levels from the end and `level` counts levels from the
            // start: a filter after level L applies exactly to the selection that retains L
            // as its deepest level, and never to the grand total.
            if *depth + *level + 1 == dimension.levels.len() {
                pending.push(evaluate_level_filter(ev, expr, domains, ctx)?);
            }
        }
    }
    for removals_first in [true, false] {
        for (evaluated, visual) in &pending {
            if is_removal_filter(evaluated) != removals_first {
                continue;
            }
            apply_evaluated_filter(ev, evaluated, &mut level_filters, inherited, false, false)?;
            if *visual {
                apply_evaluated_filter(ev, evaluated, &mut selection_filters, inherited, false, false)?;
            }
        }
    }
    let applied = pending;
    // Validate the correlated level filters against the completed selection contexts.
    for (evaluated, visual) in &applied {
        validate_evaluated_filter(ev, evaluated, &level_filters, false)?;
        if *visual {
            validate_evaluated_filter(ev, evaluated, &selection_filters, false)?;
        }
    }
    Ok((selection_filters, level_filters))
}

/// The value domain of each group column under `filters` (a single `None` for a rolled-up column)
/// and the product of the domain sizes.
fn group_domains(
    ev: &Evaluator<'_>,
    parsed: &SummarizeColumnsArgs<'_>,
    rolled: &BTreeSet<usize>,
    filters: &FilterContext,
) -> (Vec<Vec<Option<Scalar>>>, usize) {
    let mut domains: Vec<Vec<Option<Scalar>>> = Vec::with_capacity(parsed.columns.len());
    let mut combinations = 1usize;
    for (index, column) in parsed.columns.iter().enumerate() {
        if rolled.contains(&index) {
            domains.push(vec![None]);
        } else {
            let values = column_domain(ev, column, filters);
            combinations = combinations.saturating_mul(values.len().max(1));
            domains.push(values.into_iter().map(Some).collect());
        }
    }
    (domains, combinations)
}

/// The subtotal indicator values of one rollup selection.
fn selection_flags(parsed: &SummarizeColumnsArgs<'_>, selection: &[usize]) -> Vec<Scalar> {
    let mut flags = Vec::new();
    for (dimension, depth) in parsed.dimensions.iter().zip(selection) {
        let keep = dimension.levels.len().saturating_sub(*depth);
        for (level, _) in &dimension.flags {
            flags.push(Scalar::Boolean(*level >= keep));
        }
    }
    flags
}

/// For a single-table layout this selection's existing group values, hashed once; the
/// per-combination check then only looks a key up. The empty projection is the grand total, which
/// exists whenever the table has a row under this selection's filters. The projection must be read
/// under the same filters as the group domain: a selection's level filters can remove the row that
/// holds a combination together even when its values still appear separately in the unfiltered
/// table.
fn single_table_projection(
    ev: &Evaluator<'_>,
    parsed: &SummarizeColumnsArgs<'_>,
    rolled: &BTreeSet<usize>,
    table: usize,
    level_filters: &FilterContext,
) -> Option<TupleProjection> {
    let width = ev.model().tables.get(table).map_or(0, |model_table| model_table.columns.len());
    let table_rows = ev.table(table, level_filters).rows;
    // The row-scan filter treats a missing trailing cell as matching every filter, which a
    // projection key cannot express; such (ragged) models keep the per-combination check.
    if !table_rows.iter().all(|row| row.len() >= width) {
        return None;
    }
    let varying: Vec<usize> = (0..parsed.columns.len()).filter(|index| !rolled.contains(index)).collect();
    let mut projections: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    if varying.is_empty() {
        // The selection keeps no group column: it is the grand total, which is one candidate even
        // when a level filter selects no row. The nonblank test of the expressions decides
        // whether the row is emitted.
        projections.insert(Vec::new());
    }
    for row in &table_rows {
        // The domains keep the first spelling of a text value, and `FilterContext::set` folds
        // filter keys to the model collation, so the projections must fold too: otherwise a
        // candidate built from the kept spelling misses a projection stored under another
        // spelling.
        projections.insert(
            varying
                .iter()
                .map(|&index| row.get(parsed.columns[index].column).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                .collect(),
        );
    }
    if !varying.is_empty() && table_has_virtual_blank(ev, table, level_filters) {
        projections.insert(vec![folded_key(&ScalarKey::Blank); varying.len()]);
    }
    Some((varying, projections))
}

/// A multi-table layout has one projection per table: the tuples its group columns actually hold.
/// The group domain is the cross of those projections, so a candidate that crosses values no table
/// holds together is not a group. A constant extension must not be allowed to keep such a
/// combination.
fn per_table_projections(
    ev: &Evaluator<'_>,
    parsed: &SummarizeColumnsArgs<'_>,
    rolled: &BTreeSet<usize>,
    level_filters: &FilterContext,
) -> Vec<TupleProjection> {
    let mut by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, column) in parsed.columns.iter().enumerate() {
        if !rolled.contains(&index) {
            by_table.entry(column.table).or_default().push(index);
        }
    }
    let mut per_table = Vec::new();
    for (table, indices) in by_table {
        let mut tuples: BTreeSet<Vec<ScalarKey>> = ev
            .table(table, level_filters)
            .rows
            .iter()
            .filter_map(|row| {
                indices
                    .iter()
                    .map(|index| row.get(parsed.columns[*index].column).map(|value| folded_key(&ScalarKey::from(value))))
                    .collect::<Option<Vec<_>>>()
            })
            .collect();
        if table_has_virtual_blank(ev, table, level_filters) {
            tuples.insert(vec![folded_key(&ScalarKey::Blank); indices.len()]);
        }
        per_table.push((indices, tuples));
    }
    per_table
}

/// The first spelling each column's domain retained for every folded value.
fn domain_representatives(domains: &[Vec<Option<Scalar>>]) -> Vec<BTreeMap<ScalarKey, Scalar>> {
    domains.iter().map(|domain| domain.iter().flatten().map(|value| (folded_key(&ScalarKey::from(value)), value.clone())).collect()).collect()
}

/// Same-table candidates: each projection is one existing tuple, so it is the candidate row. The
/// projection key folds text to the model collation, while the output row keeps the spelling the
/// column's domain retained as the representative of that folded value.
fn projection_products(width: usize, projection: &TupleProjection, domains: &[Vec<Option<Scalar>>]) -> Result<Vec<Candidate>, EvalError> {
    let (varying, projections) = projection;
    let representatives = domain_representatives(domains);
    let mut products = Vec::with_capacity(projections.len());
    let mut retained = 0usize;
    for key in projections {
        let mut values = vec![None; width];
        let mut resolved = true;
        for (slot, &index) in varying.iter().enumerate() {
            let Some(value) = key.get(slot).and_then(|component| representatives[index].get(component)) else {
                // Every projection value comes from the same table and filters as the domain, so
                // a miss means the row cannot be emitted.
                resolved = false;
                break;
            };
            values[index] = Some(value.clone());
        }
        if resolved {
            retained = retained.saturating_add(candidate_bytes(&values));
            if retained > MAX_SUMMARIZE_BYTES {
                return Err(EvalError::new("SUMMARIZECOLUMNS result is too large to materialize"));
            }
            products.push(values);
        }
    }
    Ok(products)
}

/// The payload one candidate row carries. A wide value repeated across the candidates of a
/// disconnected layout is charged before the next candidate is built, so the expansion cannot
/// retain far more than the output budget allows.
fn candidate_bytes(row: &[Option<Scalar>]) -> usize {
    row.iter().flatten().fold(0usize, |total, value| total.saturating_add(crate::eval::scalar_bytes(value)))
}

/// The staged candidates of every table: each candidate lists the `(column index, value)` pairs
/// of one table's projection.
type TableCandidates = Vec<Vec<Vec<(usize, Scalar)>>>;

/// The candidates of each table, built directly from its existing projection tuples, never from
/// the cross product of its individual column domains: a sparse same-table projection can pass
/// the tuple cap while its column-domain cross product is far larger, and that staging allocation
/// must not happen before pruning.
fn table_tuple_candidates(per_table: &[TupleProjection], domains: &[Vec<Option<Scalar>>]) -> Result<(TableCandidates, usize), EvalError> {
    let representatives = domain_representatives(domains);
    let mut table_candidates: TableCandidates = Vec::new();
    // The staged candidates stay alive while the product is built, so their payload is charged as
    // it is staged: a wide value repeated across many candidates cannot be allocated before the
    // budget refuses the request.
    let mut retained = 0usize;
    for (indices, tuples) in per_table {
        let mut candidates = Vec::with_capacity(tuples.len());
        for tuple in tuples {
            let mut values = Vec::with_capacity(indices.len());
            let mut resolved = true;
            for (slot, &index) in indices.iter().enumerate() {
                let Some(value) = tuple.get(slot).and_then(|component| representatives[index].get(component)) else {
                    resolved = false;
                    break;
                };
                values.push((index, value.clone()));
            }
            if resolved {
                retained = retained.saturating_add(values.iter().map(|(_, value)| crate::eval::scalar_bytes(value)).sum::<usize>());
                if retained > MAX_SUMMARIZE_BYTES {
                    return Err(EvalError::new("SUMMARIZECOLUMNS result is too large to materialize"));
                }
                candidates.push(values);
            }
        }
        table_candidates.push(candidates);
    }
    Ok((table_candidates, retained))
}

/// A crossing projection projected onto the columns already assigned: candidates must match one
/// of these prefixes, so a partial stage can prune before all its tables are crossed.
struct PrefixCheck {
    columns: Vec<usize>,
    prefixes: BTreeSet<Vec<ScalarKey>>,
}

/// A driver projection that constrains this stage's newly assigned columns: alternatives are
/// indexed by those columns and only the allowed prefixes are looked up, avoiding a Cartesian scan.
struct StageDriver {
    prior_columns: Vec<usize>,
    new_columns: Vec<usize>,
    allowed: BTreeMap<Vec<ScalarKey>, BTreeSet<Vec<ScalarKey>>>,
}

fn combination_prefix_key(combination: &[Option<Scalar>], columns: &[usize]) -> Vec<ScalarKey> {
    columns
        .iter()
        .map(|&column| combination.get(column).and_then(Option::as_ref).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
        .collect()
}

/// Advances one candidate stage, applying every crossing projection's assigned prefix and using
/// the first projection constraining the new columns as an index driver.
fn advance_products(
    products: Vec<Candidate>,
    alternatives: &[Vec<(usize, Option<Scalar>)>],
    new_columns: &[usize],
    crossing: &[CrossTableProjection],
    assigned_before: &[bool],
    staged: usize,
) -> Result<Vec<Candidate>, EvalError> {
    if products.is_empty() || alternatives.is_empty() {
        return Ok(Vec::new());
    }
    let mut assigned_after = assigned_before.to_vec();
    for &column in new_columns {
        assigned_after[column] = true;
    }
    let mut checks: Vec<PrefixCheck> = Vec::new();
    let mut driver: Option<StageDriver> = None;
    for projection in crossing {
        let assigned_columns: Vec<usize> = projection.column_indices.iter().copied().filter(|&column| assigned_after[column]).collect();
        if assigned_columns.is_empty() {
            continue;
        }
        let prefixes: BTreeSet<Vec<ScalarKey>> = projection
            .allowed
            .iter()
            .map(|tuple| {
                projection
                    .column_indices
                    .iter()
                    .enumerate()
                    .filter(|(_, column)| assigned_after[**column])
                    .map(|(slot, _)| tuple[slot].clone())
                    .collect()
            })
            .collect();
        checks.push(PrefixCheck { columns: assigned_columns, prefixes });
        if driver.is_none() {
            let mut prior_slots = Vec::new();
            let mut new_slots = Vec::new();
            for (slot, &column) in projection.column_indices.iter().enumerate() {
                if assigned_before[column] {
                    prior_slots.push(slot);
                } else if assigned_after[column] {
                    new_slots.push(slot);
                }
            }
            if !new_slots.is_empty() {
                let prior_columns: Vec<usize> = prior_slots.iter().map(|&slot| projection.column_indices[slot]).collect();
                let driver_columns: Vec<usize> = new_slots.iter().map(|&slot| projection.column_indices[slot]).collect();
                let mut allowed: BTreeMap<Vec<ScalarKey>, BTreeSet<Vec<ScalarKey>>> = BTreeMap::new();
                for tuple in &projection.allowed {
                    let prior_key: Vec<ScalarKey> = prior_slots.iter().map(|&slot| tuple[slot].clone()).collect();
                    let new_key: Vec<ScalarKey> = new_slots.iter().map(|&slot| tuple[slot].clone()).collect();
                    allowed.entry(prior_key).or_default().insert(new_key);
                }
                driver = Some(StageDriver { prior_columns, new_columns: driver_columns, allowed });
            }
        }
    }
    let raw_size = products.len().saturating_mul(alternatives.len());
    if checks.is_empty() && raw_size > MAX_GROUP_ROWS {
        return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
    }
    let mut next = Vec::with_capacity(raw_size.min(MAX_GROUP_ROWS + 1));
    let mut stage = 0usize;
    if let Some(driver) = &driver {
        let mut alternative_index: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
        for (alt_index, alternative) in alternatives.iter().enumerate() {
            let key: Vec<ScalarKey> = driver
                .new_columns
                .iter()
                .map(|column| {
                    alternative
                        .iter()
                        .find(|(index, _)| index == column)
                        .map(|(_, value)| value.as_ref().map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                        .unwrap_or(ScalarKey::Blank)
                })
                .collect();
            alternative_index.entry(key).or_default().push(alt_index);
        }
        for prefix in &products {
            let prior_key = combination_prefix_key(prefix, &driver.prior_columns);
            let Some(new_keys) = driver.allowed.get(&prior_key) else { continue };
            for new_key in new_keys {
                let Some(indices) = alternative_index.get(new_key) else { continue };
                for &alt_index in indices {
                    let mut combination = prefix.clone();
                    for (column, value) in &alternatives[alt_index] {
                        combination[*column] = value.clone();
                    }
                    if !checks.iter().all(|check| check.prefixes.contains(&combination_prefix_key(&combination, &check.columns))) {
                        continue;
                    }
                    stage = stage.saturating_add(candidate_bytes(&combination));
                    if staged.saturating_add(stage) > MAX_SUMMARIZE_BYTES {
                        return Err(EvalError::new("SUMMARIZECOLUMNS result is too large to materialize"));
                    }
                    next.push(combination);
                }
            }
        }
    } else {
        for prefix in &products {
            for alternative in alternatives {
                let mut combination = prefix.clone();
                for (column, value) in alternative {
                    combination[*column] = value.clone();
                }
                if !checks.iter().all(|check| check.prefixes.contains(&combination_prefix_key(&combination, &check.columns))) {
                    continue;
                }
                stage = stage.saturating_add(candidate_bytes(&combination));
                if staged.saturating_add(stage) > MAX_SUMMARIZE_BYTES {
                    return Err(EvalError::new("SUMMARIZECOLUMNS result is too large to materialize"));
                }
                next.push(combination);
            }
        }
    }
    if next.len() > MAX_GROUP_ROWS {
        return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
    }
    Ok(next)
}

/// Crosses the per-table candidates in `order`, returning the admitted combinations.
fn stage_per_table_products(
    width: usize,
    per_table: &[TupleProjection],
    table_candidates: &TableCandidates,
    crossing: &[CrossTableProjection],
    staged: usize,
    order: &[usize],
) -> Result<Vec<Candidate>, EvalError> {
    let mut assigned = vec![false; width];
    let mut products: Vec<Candidate> = vec![vec![None; width]];
    for &projection_index in order {
        let candidates = &table_candidates[projection_index];
        if candidates.is_empty() || products.is_empty() {
            return Ok(Vec::new());
        }
        let new_columns = &per_table[projection_index].0;
        let alternatives: Vec<Vec<(usize, Option<Scalar>)>> =
            candidates.iter().map(|candidate| candidate.iter().map(|(index, value)| (*index, Some(value.clone()))).collect()).collect();
        products = advance_products(products, &alternatives, new_columns, crossing, &assigned, staged)?;
        if products.is_empty() {
            return Ok(Vec::new());
        }
        for &column in new_columns {
            assigned[column] = true;
        }
    }
    Ok(products)
}

/// Orders the per-table projections so each table is crossed next to one whose columns it shares a
/// correlation projection with; tables with no correlation connection keep model order. The crossed
/// set is unchanged, only intermediate prefixes shrink.
fn correlated_staging_order(per_table: &[TupleProjection], crossing: &[CrossTableProjection]) -> Vec<usize> {
    let mut remaining: Vec<usize> = (0..per_table.len()).collect();
    let mut order: Vec<usize> = Vec::with_capacity(per_table.len());
    while !remaining.is_empty() {
        let connected = remaining.iter().position(|&candidate| {
            order.iter().any(|&chosen| {
                crossing.iter().any(|projection| {
                    per_table[chosen].0.iter().any(|column| projection.column_indices.contains(column))
                        && per_table[candidate].0.iter().any(|column| projection.column_indices.contains(column))
                })
            })
        });
        let pick = connected.unwrap_or(0);
        order.push(remaining.remove(pick));
    }
    order
}

/// Crosses the per-table candidates, then the domains of the group columns no table covers.
/// Correlated projections prune each stage by the assigned prefix of their allowed tuples and
/// index the newly assigned columns, so the cap counts only admitted candidates.
fn per_table_products(
    width: usize,
    per_table: &[TupleProjection],
    domains: &[Vec<Option<Scalar>>],
    crossing: &[CrossTableProjection],
) -> Result<Vec<Candidate>, EvalError> {
    let mut pending: Vec<usize> = (0..width).filter(|index| !per_table.iter().any(|(indices, _)| indices.contains(index))).collect();
    pending.sort_unstable();
    let (table_candidates, staged) = table_tuple_candidates(per_table, domains)?;
    // Stage correlated tables next to the tables they share a correlation with: a diagonal filter
    // can only prune a prefix once all its columns are assigned, so model order (A x B before the
    // shared C) would materialize the full prefix product before C reduces it. Fall back to model
    // order when the connection-first order exceeds an intermediate cap, so a query that succeeds
    // in model order is never refused because of the reordering.
    let optimized = correlated_staging_order(per_table, crossing);
    let model_order: Vec<usize> = (0..per_table.len()).collect();
    let mut products = if optimized == model_order {
        stage_per_table_products(width, per_table, &table_candidates, crossing, staged, &optimized)?
    } else {
        match stage_per_table_products(width, per_table, &table_candidates, crossing, staged, &optimized) {
            Ok(products) => products,
            Err(_) => stage_per_table_products(width, per_table, &table_candidates, crossing, staged, &model_order)?,
        }
    };
    let mut assigned = vec![false; width];
    for (indices, _) in per_table {
        for &column in indices {
            assigned[column] = true;
        }
    }
    for index in pending {
        let domain = &domains[index];
        if domain.is_empty() || products.is_empty() {
            return Ok(Vec::new());
        }
        let alternatives: Vec<Vec<(usize, Option<Scalar>)>> = domain.iter().map(|value| vec![(index, value.clone())]).collect();
        products = advance_products(products, &alternatives, &[index], crossing, &assigned, staged)?;
        if products.is_empty() {
            return Ok(Vec::new());
        }
        assigned[index] = true;
    }
    Ok(products)
}

/// What one rollup selection shares between its candidate rows.
struct SelectionScope<'a> {
    parsed: &'a SummarizeColumnsArgs<'a>,
    rolled: &'a BTreeSet<usize>,
    level_filters: &'a FilterContext,
    selection_filters: &'a FilterContext,
    /// The snapshot an inferred `ALLSELECTED` window relation restores: this selection's visible
    /// values. Shared by every candidate and only taken when expressions exist.
    window_filters: Option<Rc<FilterContext>>,
    per_table: &'a [TupleProjection],
    /// Whether each candidate still needs a scan for the existence of its group.
    scan_existence: bool,
    /// Whether every expression carries an `IGNORE` marker.
    auto_exist_only: bool,
    flags: &'a [Scalar],
}

/// Whether a candidate is a group the data holds.
///
/// The projection of every table is checked before the expressions: a combination that crosses
/// per-table values the data never held together is not a group. The existence check runs before
/// the expressions so an expression over a group the data does not hold cannot abort the query
/// (the group is rejected, its expression never runs). Same-table candidates already exist, so
/// only the layouts that could not project scan here.
fn candidate_exists(ev: &Evaluator<'_>, scope: &SelectionScope<'_>, combination: &[Option<Scalar>]) -> bool {
    let crosses_tables = scope.per_table.iter().any(|(indices, tuples)| {
        let tuple: Vec<ScalarKey> = indices
            .iter()
            .map(|index| {
                combination.get(*index).and_then(Option::as_ref).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank)
            })
            .collect();
        !tuples.contains(&tuple)
    });
    if crosses_tables {
        return false;
    }
    if !scope.scan_existence {
        return true;
    }
    let tables: BTreeSet<usize> = scope.parsed.columns.iter().map(|column| column.table).collect();
    // Existence is a grouping question, so the check reads the level filters (a `NONVISUAL` level
    // filter restricts the domain, not the measures).
    let mut existence = scope.level_filters.clone();
    for (column, value) in scope.parsed.columns.iter().zip(combination) {
        if let Some(value) = value {
            existence.set(column.table, column.column, [ScalarKey::from(value)]);
        }
    }
    tables.iter().all(|table| !ev.table(*table, &existence).rows.is_empty())
}

/// The output row of one candidate group, or `None` when its expressions are all blank.
fn candidate_row(
    ev: &Evaluator<'_>,
    scope: &SelectionScope<'_>,
    combination: &[Option<Scalar>],
    ctx: &Context,
) -> Result<Option<Vec<Scalar>>, EvalError> {
    let parsed = scope.parsed;
    let mut filters = scope.selection_filters.clone();
    for (column, value) in parsed.columns.iter().zip(combination) {
        if let Some(value) = value {
            filters.set(column.table, column.column, [ScalarKey::from(value)]);
        }
    }
    // `SUMMARIZECOLUMNS` groups on its group-by columns for every expression of the row, except
    // the columns this selection rolled up: `ISINSCOPE` must report a grand total even though the
    // rollup mask, not a BLANK value, is what removed the column.
    let grouping_scope: Vec<(usize, usize)> = parsed
        .columns
        .iter()
        .enumerate()
        .filter(|(index, _)| !scope.rolled.contains(index))
        .map(|(_, column)| (column.table, column.column))
        .collect();
    let mut inner = Context {
        filters,
        rows: Vec::new(),
        vars: ctx.vars.clone(),
        grouping_scope: Some(grouping_scope),
        window_filters: scope.window_filters.clone(),
        depth: ctx.depth,
    };
    let mut expression_values = Vec::with_capacity(parsed.expressions.len());
    for (_, expression, _) in &parsed.expressions {
        expression_values.push(ev.eval(expression, &mut inner)?);
    }
    if !scope.auto_exist_only {
        let mut judged = parsed.expressions.iter().zip(&expression_values).filter(|((_, _, ignore), _)| !*ignore).map(|(_, value)| value);
        if judged.all(|value| value.is_blank()) {
            return Ok(None);
        }
    }
    let mut row = Vec::with_capacity(combination.len() + scope.flags.len() + expression_values.len());
    for value in combination {
        row.push(value.clone().unwrap_or(Scalar::Blank));
    }
    row.extend(scope.flags.iter().cloned());
    row.extend(expression_values);
    Ok(Some(row))
}

fn summarize_columns(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let parsed = parse_summarize_columns(ev, args)?;
    if parsed.columns.is_empty() && parsed.expressions.is_empty() {
        return Err(EvalError::new("SUMMARIZECOLUMNS needs at least one group-by column or expression"));
    }
    let mut group_filters = ev.transitioned_filters(ctx);
    let mut inherited = group_filters.clone();
    inherited.mark_inherited();
    group_filters.mark_inherited();
    let mut measure_filters = group_filters.clone();
    measure_filters.mark_inherited();
    let mut evaluated_filters = Vec::with_capacity(parsed.filters.len());
    for (expr, non_visual) in &parsed.filters {
        evaluated_filters.push((evaluate_filter_arg(ev, expr, ctx)?, *non_visual));
    }
    // Removal modifiers apply before the other filter arguments whichever order they appear in
    // (the CALCULATE contract), so a KEEPFILTERS intersection before a later REMOVEFILTERS cannot
    // leave an empty sibling filter behind. Each expression is still evaluated exactly once.
    let is_removal = is_removal_filter;
    // A correlated table filter cannot stay a per-table projection here: the summary's crossed
    // group candidates must be restricted to the combinations the filter table lists. A selection
    // that groups two of its tables by a column the filter table does not name cannot be
    // restricted that way and is refused.
    let cross_domains: Vec<CrossTableDomain> =
        evaluated_filters.iter().filter_map(|(evaluated, _)| cross_table_domain_of_filter(ev, evaluated)).collect();
    for removals_first in [true, false] {
        for (evaluated, non_visual) in &evaluated_filters {
            if is_removal(evaluated) != removals_first {
                continue;
            }
            apply_evaluated_filter(ev, evaluated, &mut group_filters, &inherited, false, false)?;
            if !*non_visual {
                apply_evaluated_filter(ev, evaluated, &mut measure_filters, &inherited, false, false)?;
            }
        }
    }
    let columns = summarize_output_columns(&parsed);

    // The auto-exist rule asks, for every candidate combination, whether the contributing table
    // still has a row. Scanning the table per combination is quadratic in the domain sizes, so
    // when every group column belongs to one table that table is materialized once under the
    // measure filters and the projections of its group values are looked up instead. Multi-table
    // layouts keep the per-combination scan: there a filter on one table can remove rows from
    // another over a relationship, which a per-table projection cannot model.
    // Same-table auto-exist applies to the group columns before any extension is evaluated; the
    // IGNORE markers only decide whether the nonblank test of the extensions runs afterwards.
    let auto_exist_only = parsed.expressions.iter().all(|(_, _, ignore)| *ignore);
    let single_table = single_group_table(&parsed);

    let mut rows: Vec<Vec<Scalar>> = Vec::new();
    let mut retained_bytes = 0usize;
    for selection in rollup_selections(&parsed.dimensions)? {
        let rolled = rolled_columns(&parsed.dimensions, &selection);
        let mut selection_domains = cross_domains.clone();
        let (selection_filters, level_filters) =
            selection_level_filters(ev, &parsed, &selection, (&measure_filters, &group_filters), &inherited, &mut selection_domains, ctx)?;
        // Each correlated sibling filter is validated against the completed selection contexts,
        // after the selection's level filters are installed, whichever order the arguments come
        // in. Selections without level filters keep the base contexts and are still validated.
        for (evaluated, non_visual) in &evaluated_filters {
            validate_evaluated_filter(ev, evaluated, &level_filters, false)?;
            if !*non_visual {
                validate_evaluated_filter(ev, evaluated, &selection_filters, false)?;
            }
        }
        let mut crossing: Vec<CrossTableProjection> = Vec::new();
        for domain in &selection_domains {
            crossing.extend(domain.compile(&parsed.columns, &rolled)?);
        }
        let (domains, combinations) = group_domains(ev, &parsed, &rolled, &level_filters);
        let flags = selection_flags(&parsed, &selection);
        let auto_exist = single_table.and_then(|table| single_table_projection(ev, &parsed, &rolled, table, &level_filters));
        let per_table =
            if auto_exist.is_none() && single_table.is_none() { per_table_projections(ev, &parsed, &rolled, &level_filters) } else { Vec::new() };
        // An empty projection admits no group tuple at all, so skip it before multiplying counts:
        // `.max(1)` would turn it into a non-zero product and could reject the layout as too large.
        if auto_exist.as_ref().is_some_and(|(_, projections)| projections.is_empty()) {
            continue;
        }
        if per_table.iter().any(|(_, tuples)| tuples.is_empty()) {
            continue;
        }
        // The cap counts distinct tuples after same-table auto-exist: for a multi-table layout
        // that is the cross product of the per-table projections, not the raw domain product.
        let candidate_count = if let Some((_, projections)) = &auto_exist {
            projections.len()
        } else if per_table.is_empty() {
            combinations
        } else {
            per_table.iter().fold(1usize, |count, (_, tuples)| count.saturating_mul(tuples.len().max(1)))
        };
        // When a correlated filter prunes combinations, the cap is enforced on the admitted
        // candidates while the products are built instead of on the raw cross product.
        if crossing.is_empty() && candidate_count > MAX_GROUP_ROWS {
            return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
        }
        let products = match &auto_exist {
            Some(projection) => projection_products(parsed.columns.len(), projection, &domains)?,
            None => per_table_products(parsed.columns.len(), &per_table, &domains, &crossing)?,
        };
        // A single-table layout always checks existence, whether or not an extension decides
        // visibility.
        let scope = SelectionScope {
            parsed: &parsed,
            rolled: &rolled,
            level_filters: &level_filters,
            selection_filters: &selection_filters,
            window_filters: (!parsed.expressions.is_empty()).then(|| Rc::new(selection_filters.clone())),
            per_table: &per_table,
            scan_existence: auto_exist.is_none() && single_table.is_some(),
            auto_exist_only,
            flags: &flags,
        };
        for combination in products {
            if !crossing.iter().all(|projection| projection.admits(&combination)) {
                continue;
            }
            if !candidate_exists(ev, &scope, &combination) {
                continue;
            }
            let Some(row) = candidate_row(ev, &scope, &combination, ctx)? else {
                continue;
            };
            if rows.len() >= MAX_GROUP_ROWS {
                return Err(EvalError::new("SUMMARIZECOLUMNS produced too many rows"));
            }
            charge_summarize_bytes(&mut retained_bytes, &row, "SUMMARIZECOLUMNS")?;
            rows.push(row);
        }
    }
    rows.sort_by(|left, right| compare_values(left, right));
    let mut seen: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    rows.retain(|row| seen.insert(row.iter().map(ScalarKey::from).collect()));
    // The grouping columns keep their model identity; the subtotal flags and expressions do not.
    let mut origins: Vec<Option<(usize, usize)>> = parsed.columns.iter().map(|column| Some((column.table, column.column))).collect();
    origins.resize(columns.len(), None);
    Ok(TableValue::new(columns, rows).with_column_origins(origins))
}

/// The index of the table argument of `ADDMISSINGITEMS`: the first argument that is neither a
/// column nor a companion marker.
fn missing_items_table_index(args: &[BoundExpr]) -> Option<usize> {
    args.iter().position(|arg| {
        let column = matches!(arg, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. });
        let companion = matches!(arg, BoundExpr::Call { spec, .. } if matches!(spec.name, "ROLLUPGROUP" | "ROLLUPISSUBTOTAL"));
        !column && !companion
    })
}

/// What follows the table argument of `ADDMISSINGITEMS`.
struct MissingItemsTrailing<'a> {
    /// Each `ROLLUPISSUBTOTAL` group-by column with its `IsSubtotal` column name.
    subtotal: Vec<(ColumnRef, String)>,
    /// Whether the entry at the same position starts one subtotal level: a `ROLLUPGROUP`'s
    /// grouped columns share one level and one flag, so only its first column is a level head.
    subtotal_heads: Vec<bool>,
    subtotal_groups: Vec<Vec<usize>>,
    grand_filters: Vec<(Option<usize>, &'a BoundExpr)>,
    /// A group-level filter attached after a subtotal pair, with that pair's index.
    group_filters: Vec<(usize, &'a BoundExpr)>,
    always_filters: Vec<&'a BoundExpr>,
    trailing_columns: Vec<ColumnRef>,
}

/// Reads one `ROLLUPISSUBTOTAL` marker: group-by columns each followed by their `IsSubtotal` name
/// and an optional filter, plus filters standing on their own.
fn parse_rollup_is_subtotal<'a>(ev: &Evaluator<'_>, inner: &'a [BoundExpr], parsed: &mut MissingItemsTrailing<'a>) -> Result<(), EvalError> {
    let group_start = parsed.subtotal.len();
    let group_index = parsed.subtotal_groups.len();
    let mut seen_column = false;
    let mut leading_filters = Vec::new();
    let mut index = 0usize;
    while index < inner.len() {
        let members: Vec<ColumnRef> = match &inner[index] {
            BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => vec![resolve_column(ev, &inner[index])?],
            // `ROLLUPGROUP` names one subtotal level: its grouped columns share one flag name, and
            // no partial subtotal is introduced between them.
            BoundExpr::Call { spec, args: grouped } if spec.name == "ROLLUPGROUP" => {
                if grouped.is_empty() {
                    return Err(EvalError::new("ROLLUPGROUP needs at least one column"));
                }
                grouped.iter().map(|column| resolve_column(ev, column)).collect::<Result<Vec<_>, _>>()?
            }
            other => {
                if !seen_column {
                    leading_filters.push(other);
                } else {
                    parsed.group_filters.push((parsed.subtotal.len() - 1, other));
                }
                index += 1;
                continue;
            }
        };
        seen_column = true;
        index += 1;
        let Some(name) = inner.get(index).and_then(|arg| reference_name(ev, arg)) else {
            return Err(EvalError::new("ROLLUPISSUBTOTAL needs an IsSubtotal column name after each group-by column"));
        };
        index += 1;
        for (member, column) in members.into_iter().enumerate() {
            parsed.subtotal.push((column, name.clone()));
            parsed.subtotal_heads.push(member == 0);
        }
        if let Some(next) = inner.get(index) {
            let is_filter = !matches!(next, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } | BoundExpr::Literal(Literal::String(_)))
                && !matches!(next, BoundExpr::Call { spec, .. } if spec.name == "ROLLUPGROUP");
            if is_filter {
                parsed.group_filters.push((parsed.subtotal.len() - 1, next));
                index += 1;
            }
        }
    }
    if parsed.subtotal.len() > group_start {
        for filter in leading_filters {
            parsed.grand_filters.push((Some(group_index), filter));
        }
        parsed.subtotal_groups.push((group_start..parsed.subtotal.len()).collect());
    } else {
        for filter in leading_filters {
            parsed.grand_filters.push((None, filter));
        }
    }
    Ok(())
}

fn parse_missing_items_trailing<'a>(ev: &Evaluator<'_>, args: &'a [BoundExpr]) -> Result<MissingItemsTrailing<'a>, EvalError> {
    let mut parsed = MissingItemsTrailing {
        subtotal: Vec::new(),
        subtotal_heads: Vec::new(),
        subtotal_groups: Vec::new(),
        grand_filters: Vec::new(),
        group_filters: Vec::new(),
        always_filters: Vec::new(),
        trailing_columns: Vec::new(),
    };
    for arg in args {
        match arg {
            BoundExpr::Call { spec, args: inner } if spec.name == "ROLLUPISSUBTOTAL" => parse_rollup_is_subtotal(ev, inner, &mut parsed)?,
            BoundExpr::Call { spec, .. } if spec.name == "ROLLUPGROUP" => {}
            BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. } => parsed.trailing_columns.push(resolve_column(ev, arg)?),
            other => parsed.always_filters.push(other),
        }
    }
    Ok(parsed)
}

/// With only a table argument, the summary itself says which columns group it: the ones that
/// carry a model origin. An extension such as `Amount` has none and is not a grouping column, so
/// it does not take part in restoring the missing members.
fn grouping_columns_from_origins(table: &TableValue) -> Vec<ColumnRef> {
    let mut show_all = Vec::new();
    for (position, origin) in table.origins.iter().enumerate() {
        let Some((origin_table, origin_column)) = origin else { continue };
        let name = table.columns.get(position).map(|column| column.name.clone()).unwrap_or_default();
        // The origin names the exact model column; use it rather than a name lookup that could
        // land on another table's column of the same name.
        show_all.push(ColumnRef { table: *origin_table, column: *origin_column, name, derived: Some(position) });
    }
    show_all
}

/// The output position of each restored column. A name lookup cannot tell two disconnected
/// tables' same-named columns apart, so the output position recorded for an inferred column is
/// kept.
fn missing_item_positions(table: &TableValue, show_all: &[ColumnRef]) -> Vec<Option<usize>> {
    show_all
        .iter()
        .map(|column| {
            column
                .derived
                .or_else(|| {
                    // An explicit reference names its model column: resolve its output position
                    // through the recorded origin, so two same-named columns do not collapse.
                    (0..table.origins.len()).find(|position| table.origins.get(*position).copied().flatten() == Some((column.table, column.column)))
                })
                .or_else(|| table.column_index(&column.name))
        })
        .collect()
}

/// The cross product of per-table (or single-column) value projections, one combination at a
/// time; empty when any projection is. Each group names the output slots its tuple fills, so a
/// multi-column table keeps only combinations its own rows hold.
///
/// The product is never materialized: a wide value is cloned for one combination only, so the
/// restoration budget can refuse the request before the product is retained.
fn cross_domains<'a>(groups: &'a [(Vec<usize>, Vec<Vec<Scalar>>)], width: usize) -> impl Iterator<Item = Vec<Scalar>> + 'a {
    let mut counters = vec![0usize; groups.len()];
    let mut done = groups.iter().any(|(_, values)| values.is_empty());
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut values = vec![Scalar::Blank; width];
        for ((indices, tuples), &index) in groups.iter().zip(&counters) {
            for (slot, value) in indices.iter().zip(&tuples[index]) {
                if let Some(cell) = values.get_mut(*slot) {
                    *cell = value.clone();
                }
            }
        }
        // Advance the odometer over the projections; a projection that runs out restarts and
        // carries into the previous one, and a carry past the first projection ends the product.
        let mut position = groups.len();
        loop {
            if position == 0 {
                done = true;
                break;
            }
            position -= 1;
            counters[position] += 1;
            if counters[position] < groups[position].1.len() {
                break;
            }
            counters[position] = 0;
        }
        Some(values)
    })
}

/// The restoration projections of one `ADDMISSINGITEMS` level: rolled columns contribute a
/// single blank, model columns keep only the tuples their table actually holds, and derived
/// columns contribute their own domain. Same-table auto-exist therefore survives restoration
/// while disconnected tables still cross their values.
fn restore_projections(
    ev: &Evaluator<'_>,
    show_all: &[ColumnRef],
    rolled_columns: &[&ColumnRef],
    domain_filters: &FilterContext,
) -> Vec<(Vec<usize>, Vec<Vec<Scalar>>)> {
    let mut projections: Vec<(Vec<usize>, Vec<Vec<Scalar>>)> = Vec::new();
    let mut assigned: Vec<bool> = vec![false; show_all.len()];
    let mut by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, column) in show_all.iter().enumerate() {
        let is_rolled = rolled_columns.iter().any(|candidate| candidate.table == column.table && candidate.column == column.column);
        if is_rolled {
            projections.push((vec![index], vec![vec![Scalar::Blank]]));
            assigned[index] = true;
        } else if column.table != usize::MAX
            && ev.model().tables.get(column.table).and_then(|model_table| model_table.columns.get(column.column)).is_some()
        {
            by_table.entry(column.table).or_default().push(index);
            assigned[index] = true;
        }
    }
    for (table_index, indices) in by_table {
        let mut seen: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
        let mut tuples: Vec<Vec<Scalar>> = Vec::new();
        for row in ev.table(table_index, domain_filters).rows {
            let tuple: Vec<Scalar> = indices.iter().map(|index| row.get(show_all[*index].column).cloned().unwrap_or(Scalar::Blank)).collect();
            if seen.insert(group_key(&tuple)) {
                tuples.push(tuple);
            }
        }
        if table_has_virtual_blank(ev, table_index, domain_filters) {
            let tuple = vec![Scalar::Blank; indices.len()];
            if seen.insert(group_key(&tuple)) {
                tuples.push(tuple);
            }
        }
        projections.push((indices, tuples));
    }
    for (index, column) in show_all.iter().enumerate() {
        if assigned[index] {
            continue;
        }
        let values = column_domain(ev, column, domain_filters).into_iter().map(|value| vec![value]).collect();
        projections.push((vec![index], values));
    }
    projections
}

fn add_missing_items(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.is_empty() {
        return Err(EvalError::new("ADDMISSINGITEMS needs a table"));
    }
    let Some(table_index) = missing_items_table_index(args) else {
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
    let MissingItemsTrailing { subtotal, subtotal_heads, subtotal_groups, grand_filters, group_filters, always_filters, trailing_columns } =
        parse_missing_items_trailing(ev, &args[table_index + 1..])?;
    if show_all.is_empty() && !trailing_columns.is_empty() {
        // "If not specified, all columns are returned": the group-by columns named after the table
        // are the summary's grouping columns, so they drive the restore.
        show_all.extend(trailing_columns.into_iter().filter(|column| table.column_index(&column.name).is_some()));
    }
    if show_all.is_empty() {
        show_all = grouping_columns_from_origins(&table);
    }
    if show_all.is_empty() {
        return Ok(table);
    }
    let positions = missing_item_positions(&table, &show_all);
    // Only a level head carries a flag column: a `ROLLUPGROUP`'s grouped columns share one level and
    // one flag, so its followers roll with the head and never on their own.
    let flag_positions: Vec<(usize, usize)> = subtotal
        .iter()
        .enumerate()
        .filter_map(|(entry, (_, name))| {
            if !subtotal_heads.get(entry).copied().unwrap_or(true) {
                return None;
            }
            table.column_index(name).map(|position| (entry, position))
        })
        .collect();
    let mut existing: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    for row in &table.rows {
        let mut key = Vec::with_capacity(positions.len() + flag_positions.len());
        for position in &positions {
            key.push(position.and_then(|index| row.get(index)).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank));
        }
        for (_, position) in &flag_positions {
            key.push(row.get(*position).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank));
        }
        existing.insert(key);
    }
    let subtotal_count = subtotal.len();
    let mut has_flag = vec![false; subtotal_count];
    for (entry, _) in &flag_positions {
        has_flag[*entry] = true;
    }
    // The restored rows join the retained ones, so both are charged against the same budget: the
    // retained rows are charged once, and a restored row is charged before it is inserted.
    let mut retained = table.rows.iter().fold(0usize, |total, row| total.saturating_add(crate::eval::row_bytes(row)));
    if retained > MAX_SUMMARIZE_BYTES {
        return Err(EvalError::new("ADDMISSINGITEMS result is too large to materialize"));
    }
    let groups: Vec<Vec<usize>> =
        if subtotal_groups.is_empty() { if subtotal_count == 0 { Vec::new() } else { vec![(0..subtotal_count).collect()] } } else { subtotal_groups };
    let levels = rollup_level_states(subtotal_count, &groups, &has_flag)?;
    let mut missing = Vec::new();
    for flags in levels {
        let rolled = flags.iter().filter(|flag| **flag).count();
        let mut filters: Vec<&BoundExpr> = always_filters.clone();
        for (entry, expr) in &group_filters {
            if subtotal_count == 0 || !flags[*entry] {
                filters.push(expr);
            }
        }
        for (group, filter) in &grand_filters {
            let applies = match group {
                Some(index) => groups.get(*index).is_some_and(|entries| entries.iter().all(|entry| flags[*entry])),
                None => subtotal_count > 0 && rolled == subtotal_count,
            };
            if applies {
                filters.push(*filter);
            }
        }
        let mut domain_filters = ctx.filters.clone();
        let mut inherited = domain_filters.clone();
        inherited.mark_inherited();
        domain_filters.mark_inherited();
        let applied_filters = install_trailing_filters(ev, &filters, ctx, &mut domain_filters, &inherited)?;
        for evaluated in &applied_filters {
            validate_evaluated_filter(ev, evaluated, &domain_filters, false)?;
        }
        let rolled_columns: Vec<&ColumnRef> = subtotal.iter().zip(&flags).filter(|(_, flag)| **flag).map(|((column, _), _)| column).collect();
        let projections = restore_projections(ev, &show_all, &rolled_columns, &domain_filters);
        let combinations = projections.iter().try_fold(1usize, |count, (_, values)| count.checked_mul(values.len().max(1))).unwrap_or(usize::MAX);
        if combinations > MAX_GROUP_ROWS || missing.len().saturating_add(combinations) > MAX_GROUP_ROWS {
            return Err(EvalError::new("ADDMISSINGITEMS has too many missing items"));
        }
        // The product is walked one combination at a time and each restored row is charged below
        // before it is kept, so the retained payload stays bounded without estimating it up front.
        for values in cross_domains(&projections, show_all.len()) {
            let mut key: Vec<ScalarKey> = group_key(&values);
            for (entry, _) in &flag_positions {
                key.push(folded_key(&ScalarKey::from(&Scalar::Boolean(flags[*entry]))));
            }
            if existing.contains(&key) {
                continue;
            }
            existing.insert(key);
            let mut row = vec![Scalar::Blank; table.columns.len()];
            for (position, value) in positions.iter().zip(&values) {
                if let Some(position) = position
                    && let Some(slot) = row.get_mut(*position)
                {
                    *slot = value.clone();
                }
            }
            for (entry, position) in &flag_positions {
                if let Some(slot) = row.get_mut(*position) {
                    *slot = Scalar::Boolean(flags[*entry]);
                }
            }
            for column in &rolled_columns {
                if let Some(position) =
                    (0..table.columns.len()).find(|position| table.column_origin(*position) == Some((column.table, column.column)))
                    && let Some(slot) = row.get_mut(position)
                {
                    *slot = Scalar::Blank;
                }
            }
            // The restored row joins the retained ones, so its payload is charged before it is
            // inserted: a wide row that would push the result past the budget is refused instead
            // of being retained first.
            retained = retained.saturating_add(crate::eval::row_bytes(&row));
            if retained > MAX_SUMMARIZE_BYTES {
                return Err(EvalError::new("ADDMISSINGITEMS result is too large to materialize"));
            }
            missing.push(row);
        }
    }
    missing.sort_by(|left, right| compare_values(left, right));
    let original_rows = table.rows.len();
    let restored = missing.len();
    let mut rows = table.rows.clone();
    rows.extend(missing);
    let mut result = TableValue::new(table.columns.clone(), rows)
        .with_lineage_if(table.lineage)
        .with_column_origins(table.origins.clone())
        .with_cleared_filters(table.cleared_filters.iter().copied());
    // The restored rows are new: their BLANK cells are available. The retained rows keep the
    // unavailable computed-cell markers of the rows they came from.
    if !table.row_unavailable.is_empty() {
        let mut unavailable: Vec<Vec<usize>> = (0..original_rows).map(|index| table.unavailable_in_row(index).to_vec()).collect();
        unavailable.extend((0..restored).map(|_| Vec::new()));
        result = result.with_row_unavailable(unavailable);
    }
    if table.row_cleared_filters.is_none() {
        return Ok(result);
    }
    let mut provenance: Vec<Vec<(usize, usize)>> = (0..original_rows).map(|index| table.row_removals(index)).collect();
    provenance.extend((original_rows..result.rows.len()).map(|_| table.cleared_filters.clone()));
    Ok(result.with_effective_row_cleared_filters(provenance))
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

fn top_n_skip_direction(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Literal(Literal::Boolean(_)) | BoundExpr::Literal(Literal::Integer(_)) | BoundExpr::Literal(Literal::Decimal(_)) => {
            Some(order_is_ascending(expr))
        }
        // The binder turns a bare `ASC`/`DESC` into a keyword. A quoted string stays a sort key.
        BoundExpr::Keyword(word) if word.eq_ignore_ascii_case("ASC") || word.eq_ignore_ascii_case("DESC") => Some(word.eq_ignore_ascii_case("ASC")),
        // A zero-argument `TRUE()`/`FALSE()` call is the function spelling of the same flag.
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("TRUE") => Some(true),
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("FALSE") => Some(false),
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

/// How a `TOPNSKIP` call counts equal order keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TieMode {
    /// The skip counts rows.
    Rows,
    /// The skip counts distinct order-key values, so a whole tied group is skipped.
    Dense,
    /// The returned rows include every row tied with the last one.
    Equal,
}

/// The tie mode a trailing text argument names, if any. `Dense` and `Equal` are the modes that
/// change the result; `Skip`, `Ignore` and `IgnoreNulls` all count rows. Without a tie argument
/// the call counts rows too, so a page holds exactly Rows rows; only an explicit `Equal` expands
/// the rows tied at the N-th row.
fn tie_mode(arg: &BoundExpr) -> Option<TieMode> {
    let text = match arg {
        BoundExpr::Literal(Literal::String(text)) => text.as_str(),
        BoundExpr::Keyword(word) => word.as_str(),
        _ => return None,
    };
    let text = text.trim();
    if text.eq_ignore_ascii_case("Dense") {
        Some(TieMode::Dense)
    } else if text.eq_ignore_ascii_case("Equal") {
        Some(TieMode::Equal)
    } else if text.eq_ignore_ascii_case("Skip") || text.eq_ignore_ascii_case("Ignore") || text.eq_ignore_ascii_case("IgnoreNulls") {
        Some(TieMode::Rows)
    } else {
        None
    }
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
    if rows == 0 {
        return Ok(TableValue::new(table.columns.clone(), Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins.clone())
            .with_cleared_filters(table.cleared_filters.iter().copied()));
    }
    let mut keys: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut ties = TieMode::Rows;
    let mut index = 3usize;
    while index < args.len() {
        // The tie mode is a separate argument, not another sort key: a trailing text argument
        // naming one must not become a constant key that decides the order.
        if index + 1 == args.len()
            && let Some(mode) = tie_mode(&args[index])
        {
            ties = mode;
            break;
        }
        // Each order expression is paired with an optional direction that follows it. A literal
        // in the expression slot (after a direction was consumed) is a sort key, not a direction.
        let expression = &args[index];
        keys.push((expression, false));
        index += 1;
        if let Some(direction) = args.get(index).and_then(top_n_skip_direction) {
            if let Some(last) = keys.last_mut() {
                last.1 = direction;
            }
            index += 1;
        }
    }
    let fingerprint = table_fingerprint(&table.rows);
    let mut scored: Vec<(usize, Vec<Scalar>, Vec<Scalar>)> = Vec::with_capacity(table.rows.len());
    for (position, row) in table.rows.iter().enumerate() {
        ctx.rows.push(frame_for_at(ev, &table, row, position, fingerprint));
        let scores = keys.iter().map(|(expr, _)| ev.eval(expr, ctx)).collect::<Result<Vec<_>, _>>();
        ctx.rows.pop();
        scored.push((position, scores?, row.clone()));
    }
    scored.sort_by(|left, right| compare_scores(&left.1, &right.1, &keys));

    // TOPNSKIP skips Skip rows and then takes exactly Rows rows by default (`Rows`). `Dense`
    // counts distinct order-key values; an explicit `Equal` also keeps every row tied at the
    // N-th row.
    let selected: Vec<(usize, Vec<Scalar>)> = match ties {
        TieMode::Rows => scored.into_iter().skip(skip).take(rows).map(|(position, _, row)| (position, row)).collect(),
        TieMode::Dense => {
            let mut selected = Vec::new();
            let mut taken = 0;
            let mut skipped_ranks = 0;
            let mut group: Option<Vec<Scalar>> = None;
            let mut skipping = false;
            for (position, scores, row) in scored {
                // Ties follow the sort's own order: `total_order` treats `Integer(10)` and
                // `Decimal(10.0)` as one key, which the derived equality does not.
                if !group.as_ref().is_some_and(|previous| compare_scores(previous, &scores, &keys) == Ordering::Equal) {
                    group = Some(scores);
                    skipping = skipped_ranks < skip;
                    if skipping {
                        skipped_ranks += 1;
                    }
                }
                if skipping {
                    continue;
                }
                if taken < rows {
                    selected.push((position, row));
                    taken += 1;
                }
            }
            selected
        }
        TieMode::Equal => {
            let mut selected: Vec<(usize, Vec<Scalar>)> = Vec::new();
            let mut last: Option<Vec<Scalar>> = None;
            for (position, scores, row) in scored.into_iter().skip(skip) {
                if selected.len() < rows {
                    last = Some(scores);
                    selected.push((position, row));
                } else if last.as_ref().is_some_and(|previous| compare_scores(previous, &scores, &keys) == Ordering::Equal) {
                    selected.push((position, row));
                } else {
                    break;
                }
            }
            selected
        }
    };
    let indices: Vec<usize> = selected.iter().map(|(position, _)| *position).collect();
    let rows: Vec<Vec<Scalar>> = selected.into_iter().map(|(_, row)| row).collect();
    // The sampler of rows does not change the columns, so the input's column origins stay with
    // the result and a later `GROUPBY` can still map an output column back to its model column;
    // a RANGE input's source-axis positions are projected through the selected rows.
    Ok(TableValue::new(table.columns.clone(), rows)
        .with_lineage_if(table.lineage)
        .with_column_origins(table.origins.clone())
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_projected_row_positions(&table, &indices)
        .with_projected_row_cleared_filters(&table, &indices)
        .with_projected_row_unavailable(&table, &indices))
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
    let mut origins: Vec<Option<(usize, usize)>> = (0..table.columns.len()).map(|position| summarize_origin(ev, &table, position)).collect();
    origins.push(None);
    if rows == 0 {
        return Ok(TableValue::new(columns, Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_origins(origins)
            .with_cleared_filters(table.cleared_filters.iter().copied()));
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
    let mut output_indices: Vec<usize> = Vec::new();
    let mut retained_bytes = 0usize;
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
            criteria.iter().all(|(position, values)| {
                row.get(*position).is_some_and(|value| {
                    let value_key = relationship_key(value);
                    !crate::value::is_nan_key(&value_key)
                        && values.iter().any(|candidate| {
                            let candidate_key = relationship_key(candidate);
                            !crate::value::is_nan_key(&candidate_key) && candidate_key == value_key
                        })
                })
            })
        };
        // The candidates and the window hold row indices only, so no row payload is copied until
        // the row is charged and kept.
        let mut candidates: Vec<(Vec<Scalar>, usize)> = Vec::new();
        let mut matching: Vec<(Vec<Scalar>, usize)> = Vec::new();
        for (row_index, row) in table.rows.iter().enumerate() {
            if !matches(row) {
                continue;
            }
            let key: Vec<Scalar> = order_positions.iter().filter_map(|position| row.get(*position).cloned()).collect();
            matching.push((key.clone(), row_index));
            let inside = limits.iter().all(|(position, first, last)| within_boundaries(row.get(*position), first, last));
            if inside {
                candidates.push((key, row_index));
            }
        }
        candidates.sort_by(|left, right| compare_values(&left.0, &right.0));
        matching.sort_by(|left, right| compare_values(&left.0, &right.0));
        let window: Vec<usize> = candidates.iter().take(rows).map(|(_, row_index)| *row_index).collect();
        let start_truncated =
            window.first().and_then(|row_index| matching.iter().position(|(_, index)| index == row_index)).is_some_and(|position| position > 0);
        let end_truncated = window
            .last()
            .and_then(|row_index| matching.iter().rposition(|(_, index)| index == row_index))
            .is_some_and(|position| position + 1 < matching.len());
        for (index, row_index) in window.iter().enumerate() {
            let indicator = if index == 0 && start_truncated {
                Scalar::Integer(1)
            } else if index + 1 == window.len() && end_truncated {
                Scalar::Integer(2)
            } else {
                Scalar::Blank
            };
            let Some(source_row) = table.rows.get(*row_index) else { continue };
            // Charge the retained row, including its indicator cell, before it is cloned.
            let bytes = crate::eval::row_bytes(source_row).saturating_add(crate::eval::scalar_bytes(&indicator));
            if retained_bytes.saturating_add(bytes) > MAX_SUMMARIZE_BYTES {
                return Err(EvalError::new("TOPNPERLEVEL result is too large to materialize"));
            }
            retained_bytes = retained_bytes.saturating_add(bytes);
            output_indices.push(*row_index);
            let mut output_row = source_row.clone();
            output_row.push(indicator);
            output.push(output_row);
        }
        if output.len() > MAX_GROUP_ROWS {
            return Err(EvalError::new("TOPNPERLEVEL produced too many rows"));
        }
    }
    Ok(TableValue::new(columns, output)
        .with_lineage_if(table.lineage)
        .with_column_origins(origins)
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_projected_row_positions(&table, &output_indices)
        .with_projected_row_cleared_filters(&table, &output_indices)
        .with_projected_row_unavailable(&table, &output_indices))
}

/// The model origin of one output column, resolved from its recorded origin or table lineage.
fn summarize_origin(ev: &Evaluator<'_>, table: &TableValue, position: usize) -> Option<(usize, usize)> {
    table.column_origin(position).or_else(|| {
        if table.origins.iter().any(Option::is_some) {
            return None;
        }
        let lineage = table.lineage?;
        let column = table.columns.get(position)?;
        ev.model().column_index(lineage, &column.name).map(|model_column| (lineage, model_column))
    })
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

/// Subtotal flag combinations for restoration: each independent `ROLLUPISSUBTOTAL` group rolls
/// its own hierarchy while other groups keep their visible levels.
fn rollup_level_states(subtotal_count: usize, subtotal_groups: &[Vec<usize>], has_flag: &[bool]) -> Result<Vec<Vec<bool>>, EvalError> {
    if subtotal_count == 0 {
        return Ok(vec![Vec::new()]);
    }
    let groups: Vec<Vec<usize>> = if subtotal_groups.is_empty() { vec![(0..subtotal_count).collect()] } else { subtotal_groups.to_vec() };
    let mut states: Vec<Vec<bool>> = vec![vec![false; subtotal_count]];
    for group in &groups {
        // Each surviving state is the unrolled state plus one state per present flag column cut;
        // count those survivors before reserving so missing flag columns do not trip the cap.
        let cuts: Vec<usize> = (0..group.len()).filter(|position| has_flag.get(group[*position]).copied().unwrap_or(false)).collect();
        if states.len().saturating_mul(cuts.len() + 1) > MAX_GROUP_ROWS {
            return Err(EvalError::new("ADDMISSINGITEMS has too many rollup combinations"));
        }
        let mut next = Vec::with_capacity(states.len().saturating_mul(cuts.len() + 1));
        for state in &states {
            next.push(state.clone());
            for cut in &cuts {
                let mut flags = state.clone();
                for (position, entry) in group.iter().enumerate() {
                    flags[*entry] = position >= *cut;
                }
                next.push(flags);
            }
        }
        states = next;
    }
    Ok(states)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Relationship;
    use crate::model::{DataModel, ModelColumn, ModelTable};
    use crate::{Binder, parse_expression};

    #[test]
    fn grouping_rejects_an_unavailable_computed_cell() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let table = TableValue::new(
            vec![TableColumn { name: "K".into() }, TableColumn { name: "X".into() }],
            vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Blank]],
        )
        .with_column_origins(vec![Some((0, 0)), None])
        .with_row_unavailable(vec![Vec::new(), vec![1]]);
        let columns = vec![ColumnRef { table: 0, column: 1, name: "X".into(), derived: Some(1) }];
        let error = group_details(&evaluator, &table, &columns, &FilterContext::default(), "GROUPBY")
            .expect_err("the unavailable computed cell must not become a group key");
        assert!(error.to_string().contains("[X]"), "{error}");
    }

    const ROWS: usize = 12_000;
    const REGIONS: usize = 50;
    // `ROWS / REGIONS` products, so every row is a distinct (Region, Product) pair.
    const PRODUCTS: usize = ROWS / REGIONS;

    /// `SUMMARIZECOLUMNS` without a measure keeps only combinations that exist in the data. That
    /// check must not rescan the source table per candidate combination: the fixture has
    /// `REGIONS * PRODUCTS` combinations, so a per-combination scan would serve tens of millions
    /// of rows from storage.
    /// The grouping scope a summarised row carries is its active group-by columns: `ISINSCOPE`
    /// reports those and nothing else, so a rolled-up column leaves the scope.
    #[test]
    fn summarised_rows_scope_only_their_active_group_by_columns() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::String("Widget".into()), Scalar::Integer(10)],
                    vec![Scalar::String("West".into()), Scalar::String("Gadget".into()), Scalar::Integer(20)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let ctx =
            Context { filters: FilterContext::default(), rows: Vec::new(), vars: Vec::new(), grouping_scope: None, window_filters: None, depth: 0 };
        let columns = vec![
            ColumnRef { table: 0, column: 0, name: "Region".into(), derived: None },
            ColumnRef { table: 0, column: 1, name: "Product".into(), derived: None },
        ];
        let values = vec![Scalar::String("East".into()), Scalar::String("Widget".into())];
        // A ROLLUP row keeps Region and rolls Product up.
        let active = vec![true, false];
        let source = evaluator.table(0, &FilterContext::default());
        let rows: Vec<usize> = (0..source.rows.len()).collect();
        let group =
            GroupContext { columns: &columns, values: &values, active: &active, source: &source, rows: &rows, source_is_visible_table: false };
        let (_, scope) = prepare_group(&evaluator, &ctx, &group, "SUMMARIZE", &mut None).expect("prepare");
        assert_eq!(scope, vec![(0, 0)], "only the active group-by column is in scope");
    }

    /// A summarised row with two expressions prepares its group once, not once per expression.
    #[test]
    fn summarize_prepares_each_group_once() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::Integer(10)],
                    vec![Scalar::String("East".into()), Scalar::Integer(20)],
                    vec![Scalar::String("West".into()), Scalar::Integer(30)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Sales[Region], \"A\", SUM(Sales[Amount]), \"B\", COUNTROWS(Sales))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        PREPARED_GROUPS.with(|count| count.set(0));
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), 2, "one row per region");
        let prepared = PREPARED_GROUPS.with(|count| count.get());
        assert_eq!(prepared, 2, "one preparation per group, not per expression (4 would be per expression)");
    }

    /// The group leak check reads the lineage table once per evaluation, not once per group: the
    /// table depends only on the evaluation's own filters, so each group narrows those rows in
    /// memory. Rebuilding it per group cost `groups × lineage rows`, and per group × expression
    /// before `prepare_group` hoisted the per-group work.
    #[test]
    fn summarize_materializes_the_lineage_once_for_every_group() {
        let regions = ["East", "West", "North", "South", "Centre"];
        let mut rows = Vec::new();
        for region in regions {
            for amount in 1..=4 {
                rows.push(vec![Scalar::String(region.into()), Scalar::Integer(amount)]);
            }
        }
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Sales[Region], \"A\", SUM(Sales[Amount]), \"B\", COUNTROWS(Sales))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        LINEAGE_MATERIALIZATIONS.with(|count| count.set(0));
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), regions.len(), "one row per region");
        let materialized = LINEAGE_MATERIALIZATIONS.with(|count| count.get());
        assert_eq!(
            materialized,
            1,
            "one lineage table per evaluation, not per group ({}) or per group x expression ({})",
            regions.len(),
            regions.len() * 2
        );
    }

    /// A group value set that the evaluation's own filters already admit is not a replacement:
    /// `filters.set` would store the same set, so the group keeps narrowing the one lineage table
    /// instead of rebuilding it. Only a set that drops values the outer filter admits rebuilds.
    #[test]
    fn summarize_narrows_when_the_group_set_stays_inside_the_outer_filter() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::Integer(10)],
                    vec![Scalar::String("East".into()), Scalar::Integer(20)],
                    vec![Scalar::String("West".into()), Scalar::Integer(30)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("CALCULATETABLE(SUMMARIZE(Sales, Sales[Region], \"A\", SUM(Sales[Amount])), Sales[Region] = \"East\")").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        LINEAGE_MATERIALIZATIONS.with(|count| count.set(0));
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), 1, "the outer filter leaves one group");
        assert_eq!(
            LINEAGE_MATERIALIZATIONS.with(|count| count.get()),
            1,
            "the group set the outer filter already admits still narrows one lineage table"
        );
    }

    /// A cross-column table argument keeps its rows together as tuples, so the group aggregates
    /// exactly the rows the predicate admits instead of the combinations its column sets admit.
    #[test]
    fn summarize_keeps_a_cross_column_table_argument() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Cost".into(), data_type: Some("Int64".into()) },
                ],
                // `(6, 7)` fails `Amount > Cost`, but its two values each appear in a row that
                // passes, so the per-column sets of the group admit it.
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::Integer(6), Scalar::Integer(5)],
                    vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(7)],
                    vec![Scalar::String("East".into()), Scalar::Integer(6), Scalar::Integer(7)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("SUMMARIZE(FILTER(Sales, Sales[Amount] > Sales[Cost]), Sales[Region], \"A\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("the cross-column filter evaluates");
        // (6, 5) and (10, 7) pass `Amount > Cost`; the leaked (6, 7) would make it 22.
        assert_eq!(table.rows, vec![vec![Scalar::String("East".into()), Scalar::Decimal(16.0)]]);
    }

    /// A group column of a related table is group-dependent through a relationship, so that group
    /// still asks the evaluator to filter the lineage; the rows it summarizes stay correct.
    #[test]
    fn summarize_groups_a_related_table_column() {
        let model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![
                        ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::String("A".into()), Scalar::Integer(10)],
                        vec![Scalar::String("A".into()), Scalar::Integer(20)],
                        vec![Scalar::String("B".into()), Scalar::Integer(30)],
                    ],
                },
                ModelTable {
                    name: "Products".into(),
                    columns: vec![
                        ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::String("A".into()), Scalar::String("Food".into())],
                        vec![Scalar::String("B".into()), Scalar::String("Drink".into())],
                    ],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Product".into(),
                to_table: "Products".into(),
                to_column: "Product".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Products[Category], \"Total\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        let rows: Vec<(Scalar, Scalar)> = table.rows.iter().map(|row| (row[0].clone(), row[1].clone())).collect();
        assert_eq!(rows, vec![(Scalar::String("Drink".into()), Scalar::Decimal(30.0)), (Scalar::String("Food".into()), Scalar::Decimal(30.0))]);
    }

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

    /// A multi-key value set is one OR predicate: probing only its first key dropped the rows
    /// matching the other keys.
    #[test]
    fn matching_probes_every_alternative_of_a_multi_key_set() {
        let rows = TableValue::new(
            vec![TableColumn { name: "K".into() }],
            vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
        );
        let base = LineageBase { lineage: 0, rows, index: RefCell::new(BTreeMap::new()) };
        let keys: BTreeSet<ScalarKey> = [folded_key(&ScalarKey::Integer(1)), folded_key(&ScalarKey::Integer(2))].into_iter().collect();
        let sets = vec![(0_usize, 0_usize, keys)];
        let matched = base.matching(&sets, None);
        assert_eq!(matched, vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]]);
    }

    #[test]
    fn matching_selects_the_smallest_predicate_and_keeps_its_alternatives() {
        let rows = TableValue::new(
            vec![TableColumn { name: "A".into() }, TableColumn { name: "B".into() }],
            vec![
                vec![Scalar::Integer(1), Scalar::Integer(1)],
                vec![Scalar::Integer(2), Scalar::Integer(2)],
                vec![Scalar::Integer(3), Scalar::Integer(3)],
            ],
        );
        let base = LineageBase { lineage: 0, rows, index: RefCell::new(BTreeMap::new()) };
        let wide: BTreeSet<ScalarKey> = [1, 2, 3].into_iter().map(|value| folded_key(&ScalarKey::Integer(value))).collect();
        let sets = vec![(0_usize, 0_usize, wide)];
        let tuple = vec![crate::eval::TupleGroup {
            columns: vec![1],
            rows: std::sync::Arc::new(vec![vec![folded_key(&ScalarKey::Integer(2))], vec![folded_key(&ScalarKey::Integer(3))]].into_iter().collect()),
            inherited: true,
        }];
        let matched = base.matching(&sets, Some(&tuple));
        assert_eq!(matched, vec![vec![Scalar::Integer(2), Scalar::Integer(2)], vec![Scalar::Integer(3), Scalar::Integer(3)]]);
    }

    #[test]
    fn rollup_levels_never_roll_an_entry_without_a_subtotal_flag_column() {
        let states = rollup_level_states(1, &[vec![0]], &[false]).expect("levels");
        assert_eq!(states, vec![vec![false]]);
    }

    #[test]
    fn rolling_an_outer_level_blanks_an_inner_level_without_a_flag_column() {
        let states = rollup_level_states(2, &[vec![0, 1]], &[true, false]).expect("levels");
        assert_eq!(states, vec![vec![false, false], vec![true, true]]);
    }

    #[test]
    fn a_missing_inner_flag_never_rolls_on_its_own() {
        let states = rollup_level_states(2, &[vec![0, 1]], &[false, true]).expect("levels");
        assert_eq!(states, vec![vec![false, false], vec![false, true]]);
    }

    /// A `SUMMARIZE` whose table argument spans several tables validates the argument once, not
    /// once per group: per-group validation reran the model-wide correlation scan for every group.
    #[test]
    fn summarize_validates_a_multi_table_argument_once() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from_table: &str, from_column: &str, to_table: &str, to_column: &str| Relationship {
            from_table: from_table.into(),
            from_column: from_column.into(),
            to_table: to_table.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut rows = Vec::new();
        for z in 0..3i64 {
            for key in 1..=2i64 {
                rows.push(vec![Scalar::Integer(key), Scalar::Integer(key), Scalar::Integer(z)]);
            }
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![int("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "C".into(), columns: vec![int("Z")], rows: (0..3i64).map(|z| vec![Scalar::Integer(z)]).collect() },
                ModelTable { name: "Fact".into(), columns: vec![int("AK"), int("BJ"), int("CZ")], rows },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J"), relationship("Fact", "CZ", "C", "Z")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(r#"SUMMARIZE(SUMMARIZE(Fact, A[K], B[J], C[Z]), C[Z], "N", 1)"#).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        crate::eval::reset_correlated_filter_checks();
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), 3, "one row per C value");
        assert_eq!(crate::eval::correlated_filter_checks(), 1, "the multi-table argument is validated once, not per group");
    }
}
