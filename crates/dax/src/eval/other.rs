//! Other functions: bit shifts, row-context helpers, window ranking, metadata tables and the
//! engine's scatter-chart sampling function.
//!
//! References: <https://learn.microsoft.com/en-us/dax/bitlshift-function-dax>,
//! <https://dax.guide/earlier/>, <https://dax.guide/rank/>, <https://dax.guide/rownumber/>,
//! <https://learn.microsoft.com/en-us/dax/info-storagetables-function-dax> and
//! <https://dax.guide/samplecartesianpointsbycover/>.
//!
//! Row-context model: [`Context::rows`] is a stack whose last entry is the innermost row.
//! `EARLIER` counts frames of the *same lineage table* outward from the innermost one, which
//! matches the documented "number of table scans": frames pushed for other tables are not scans
//! of the column's table.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::ast::Literal;
use crate::value::{ScalarKey, folded_key};

use super::filter::single_filter_value;
use super::support::{args, eval_all, eval_table, frame_for_at, frame_for_index, table_fingerprint, total_order};
use super::*;

/// FNV-1a 64-bit offset basis and prime. `HASH` uses a fixed, version-independent algorithm so
/// the value is stable across runs and platforms (the real engine's algorithm is undocumented).
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// The largest magnitude that fits an `i64`, as `f64` (2^63).
const I64_MAX_EXCLUSIVE: f64 = 9_223_372_036_854_775_808.0;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let result = match name.to_ascii_uppercase().as_str() {
        "BITLSHIFT" => bit_shift(ev, name, exprs, ctx, true),
        "BITRSHIFT" => bit_shift(ev, name, exprs, ctx, false),
        "EARLIER" => earlier(ev, name, exprs, ctx, EarlierMode::Level),
        "EARLIEST" => earlier(ev, name, exprs, ctx, EarlierMode::Outermost),
        "EXTERNALMEASURE" => external_measure(exprs),
        "HASH" => hash(ev, name, exprs, ctx),
        "ISATLEVEL" => is_at_level(exprs),
        "KEYWORDMATCH" => keyword_match(ev, name, exprs, ctx),
        "RANK" => window(ev, name, exprs, ctx, true),
        "ROWNUMBER" => window(ev, name, exprs, ctx, false),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    let result = match name.to_ascii_uppercase().as_str() {
        "INFO.STORAGETABLES" => storage_tables(ev, name, exprs, ctx),
        "SAMPLECARTESIANPOINTSBYCOVER" => sample_cartesian(ev, name, exprs, ctx),
        _ => return None,
    };
    Some(result)
}

// ---------------------------------------------------------------------------------------------
// Bit shifts
// ---------------------------------------------------------------------------------------------

/// `BITLSHIFT`/`BITRSHIFT`. Shift counts are truncated to integers; a negative amount shifts the
/// other way. Shifting a 64-bit integer by 64 or more bits is undefined in DAX ("no error but
/// overflow/underflow"): we return 0, or -1 for an arithmetic right shift of a negative number.
fn bit_shift(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context, left: bool) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, exprs, ctx)?;
    let a = args(name, &values);
    let number = integer_operand(a.arg(0)?, name, 1)?;
    let shift = integer_operand(a.arg(1)?, name, 2)?;
    Ok(Scalar::Integer(shift_bits(number, shift, left)))
}

/// The exact `i64` behind a numeric operand: an `Integer` keeps every bit, other numbers truncate.
fn integer_operand(value: &Scalar, name: &str, position: usize) -> Result<i64, EvalError> {
    match value {
        Scalar::Integer(integer) => Ok(*integer),
        // Currency stores the scaled integer (value * 10_000): truncating through `f64` rounds
        // values beyond 2^53, so divide exactly, which also truncates toward zero for negatives.
        Scalar::Currency(raw) => Ok(*raw / 10_000),
        other => {
            let number = other.to_number().ok_or_else(|| EvalError::new(format!("{name} argument {position} must be numeric")))?;
            truncated_integer(number, name, position)
        }
    }
}

fn shift_bits(number: i64, shift: i64, left: bool) -> i64 {
    let (direction_left, magnitude) = if shift >= 0 { (left, shift.unsigned_abs()) } else { (!left, shift.unsigned_abs()) };
    if magnitude >= 64 {
        return if direction_left || number >= 0 { 0 } else { -1 };
    }
    if direction_left { ((number as u64) << magnitude) as i64 } else { number >> magnitude }
}

/// Truncates a numeric argument to an `i64`, rejecting values that cannot be represented.
fn truncated_integer(value: f64, name: &str, position: usize) -> Result<i64, EvalError> {
    if !value.is_finite() || value < -I64_MAX_EXCLUSIVE || value >= I64_MAX_EXCLUSIVE {
        return Err(EvalError::new(format!("{name} argument {position} is out of range for an integer")));
    }
    Ok(value.trunc() as i64)
}

// ---------------------------------------------------------------------------------------------
// EARLIER / EARLIEST
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum EarlierMode {
    /// EARLIER: the requested number of outer row contexts (default 1).
    Level,
    /// EARLIEST: the outermost row context of the column's table.
    Outermost,
}

fn earlier(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context, mode: EarlierMode) -> Result<Scalar, EvalError> {
    let Some(column_expr) = exprs.first() else {
        return Err(EvalError::new(format!("{name} needs a column reference")));
    };
    let (table, column) = resolve_column_reference(ev, column_expr, ctx, name)?;

    // The level argument is evaluated in the current context before the frames are borrowed.
    let level = match mode {
        EarlierMode::Outermost => None,
        EarlierMode::Level => Some(match exprs.get(1) {
            Some(expr) => {
                let value = ev.eval(expr, ctx)?;
                let number = value.to_number().ok_or_else(|| EvalError::new(format!("{name} argument 2 must be numeric")))?;
                let level = truncated_integer(number, name, 2)?;
                if level < 1 {
                    return Err(EvalError::new(format!("{name} argument 2 must be at least 1")));
                }
                level
            }
            None => 1,
        }),
    };

    // Frames of this column's table, ordered outermost to innermost. The innermost one is the
    // current row context; one step further out is level 1. A mixed-origin frame has no single
    // lineage, so its per-column model origins decide whether it carries this table.
    let frames: Vec<&RowFrame> = ctx
        .rows
        .iter()
        .filter(|frame| frame.lineage == Some(table) || frame.model_columns.iter().any(|cell| matches!(cell, Some((origin, _)) if *origin == table)))
        .collect();
    let target = match level {
        Some(level) => {
            let Ok(level) = usize::try_from(level) else {
                return Err(EvalError::new(format!("{name} argument 2 is out of range")));
            };
            if frames.len() <= level {
                return Err(no_outer_row_context(name, ev, table, column));
            }
            frames.len() - 1 - level
        }
        None => {
            if frames.len() < 2 {
                return Err(no_outer_row_context(name, ev, table, column));
            }
            0
        }
    };
    let frame = frames.get(target).ok_or_else(|| no_outer_row_context(name, ev, table, column))?;
    frame.get_in(table, column).cloned().ok_or_else(|| EvalError::new(format!("{name} cannot read the column in the outer row context")))
}

fn no_outer_row_context(name: &str, ev: &Evaluator<'_>, table: usize, column: usize) -> EvalError {
    let table_name = ev.model().tables.get(table).map(|model| model.name.as_str()).unwrap_or("<table>");
    let column_name = ev.model().tables.get(table).and_then(|model| model.columns.get(column)).map(|model| model.name.as_str()).unwrap_or("<column>");
    EvalError::new(format!("{name} requires an outer row context for {table_name}[{column_name}]"))
}

/// Resolves the column reference of `EARLIER`, `EARLIEST` and `MATCHBY`.
fn resolve_column_reference(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &Context, name: &str) -> Result<(usize, usize), EvalError> {
    match expr {
        BoundExpr::Column { table, column } => Ok((*table, *column)),
        BoundExpr::UnqualifiedColumn { name: column_name } => {
            for frame in ctx.rows.iter().rev() {
                if let Some(position) = frame.names.iter().position(|candidate| candidate.eq_ignore_ascii_case(column_name)) {
                    if let Some(origin) = frame.model_columns.get(position).copied().flatten() {
                        return Ok(origin);
                    }
                    return Err(EvalError::new(format!("{name} column `[{column_name}]` is derived and has no model identity")));
                }
            }
            let tables = ev.model().tables_with_column(column_name);
            if tables.len() == 1 {
                let table = tables[0];
                let column = ev
                    .model()
                    .column_index(table, column_name)
                    .ok_or_else(|| EvalError::new(format!("{name} cannot resolve column `[{column_name}]`")))?;
                return Ok((table, column));
            }
            Err(EvalError::new(format!("{name} could not resolve column `[{column_name}]`")))
        }
        _ => Err(EvalError::new(format!("{name} expects a column reference"))),
    }
}

fn column_reference(expr: &BoundExpr) -> Option<(usize, usize)> {
    match expr {
        BoundExpr::Column { table, column } => Some((*table, *column)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// EXTERNALMEASURE
// ---------------------------------------------------------------------------------------------

/// A remote measure cannot be resolved by the in-memory evaluator, and a BLANK would present
/// missing remote data as a genuine result (`COALESCE(EXTERNALMEASURE(...), 0)` would read 0), so
/// the call errors.
fn external_measure(_exprs: &[BoundExpr]) -> Result<Scalar, EvalError> {
    // Without a remote model connection the measure's value is unavailable; a BLANK would present
    // missing remote data as a genuine result (`COALESCE(EXTERNALMEASURE(...), 0)` would read 0).
    Err(EvalError::new("EXTERNALMEASURE needs a remote model connection, which this evaluator does not have"))
}

// ---------------------------------------------------------------------------------------------
// HASH
// ---------------------------------------------------------------------------------------------

/// `HASH` computes a FNV-1a 64-bit hash over a type-tagged encoding of every argument. The real
/// engine's algorithm is undocumented; a stable 64-bit hash is the documented contract.
fn hash(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    if exprs.is_empty() {
        return Err(EvalError::new(format!("{name} needs at least one argument")));
    }
    let values = eval_all(ev, exprs, ctx)?;
    let mut state = FNV_OFFSET;
    for value in &values {
        hash_value(&mut state, value);
        // Delimit arguments so `HASH("ab", "c")` and `HASH("a", "bc")` differ.
        fnv_byte(&mut state, 0xff);
    }
    Ok(Scalar::Integer(state as i64))
}

fn fnv_byte(state: &mut u64, byte: u8) {
    *state ^= u64::from(byte);
    *state = state.wrapping_mul(FNV_PRIME);
}

fn fnv_bytes(state: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        fnv_byte(state, *byte);
    }
}

fn fnv_u64(state: &mut u64, value: u64) {
    fnv_bytes(state, &value.to_le_bytes());
}

fn hash_value(state: &mut u64, value: &Scalar) {
    match value {
        Scalar::Blank => fnv_byte(state, 0),
        Scalar::Boolean(flag) => {
            fnv_byte(state, 1);
            fnv_byte(state, u8::from(*flag));
        }
        Scalar::Integer(number) => {
            fnv_byte(state, 2);
            fnv_u64(state, *number as u64);
        }
        Scalar::Currency(number) => {
            fnv_byte(state, 3);
            fnv_u64(state, *number as u64);
        }
        Scalar::Decimal(number) => {
            fnv_byte(state, 4);
            let bits = if *number == 0.0 { 0.0f64.to_bits() } else { number.to_bits() };
            fnv_u64(state, bits);
        }
        Scalar::DateTime(serial) => {
            fnv_byte(state, 5);
            fnv_u64(state, if *serial == 0.0 { 0.0f64.to_bits() } else { serial.to_bits() });
        }
        Scalar::String(text) => {
            fnv_byte(state, 6);
            fnv_u64(state, text.len() as u64);
            fnv_bytes(state, text.as_bytes());
        }
    }
}

// ---------------------------------------------------------------------------------------------
// ISATLEVEL
// ---------------------------------------------------------------------------------------------

/// Visual levels are not modelled by the in-memory evaluator, so it cannot say whether a column
/// is at the current grid level. The column argument is validated, and the call then reports that
/// the question cannot be answered: reporting `FALSE` would answer a question nobody asked.
fn is_at_level(exprs: &[BoundExpr]) -> Result<Scalar, EvalError> {
    let Some(expr) = exprs.first() else {
        return Err(EvalError::new("ISATLEVEL needs a column reference"));
    };
    if !matches!(expr, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. }) {
        return Err(EvalError::new("ISATLEVEL expects a column reference"));
    }
    Err(EvalError::new("ISATLEVEL needs the visual level of the report, which this evaluator does not model"))
}

// ---------------------------------------------------------------------------------------------
// KEYWORDMATCH
// ---------------------------------------------------------------------------------------------

/// `KEYWORDMATCH(MatchExpression, Text)`: the match expression is a case-insensitive pattern
/// with Excel wildcards (`*` any run, `?` one character) that must occur inside the text.
/// The function was never released ("only appeared in some Excel versions") so there is no
/// authoritative specification; a blank match expression never matches.
fn keyword_match(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, exprs, ctx)?;
    let a = args(name, &values);
    let pattern = a.text(0)?;
    let text = a.text(1)?;
    if pattern.is_empty() || text.is_empty() {
        return Ok(Scalar::Boolean(false));
    }
    Ok(Scalar::Boolean(keyword_pattern_matches(&pattern, &text)?))
}

/// Implicitly surrounds the pattern with `*` so it matches anywhere in the text.
fn keyword_pattern_matches(pattern: &str, text: &str) -> Result<bool, EvalError> {
    // A literal pattern is an ordinary folded substring search: the DP wildcard matcher would
    // otherwise scan the whole text once per pattern character and exhaust its work budget on a
    // long literal match.
    if !pattern.contains(['*', '?']) {
        let folded_text: String = text.chars().flat_map(char::to_lowercase).map(normalize_sigma).collect();
        let folded_pattern: String = pattern.chars().flat_map(char::to_lowercase).map(normalize_sigma).collect();
        return Ok(folded_text.contains(&folded_pattern));
    }
    // KEYWORDMATCH treats every character except `*` and `?` literally; `wildcard_text_position`
    // uses `~` as its escape, so double any literal tilde before wrapping the pattern. Keep the
    // original characters for the wildcard path so `?` still consumes one original character.
    let normalized_text = text.replace('ς', "σ");
    let escaped = pattern.replace('ς', "σ").replace('~', "~~");
    let wrapped = format!("*{escaped}*");
    Ok(super::wildcard_text_position(&normalized_text, &wrapped, 0)?.is_some())
}

fn normalize_sigma(character: char) -> char {
    if character == 'ς' { 'σ' } else { character }
}

// ---------------------------------------------------------------------------------------------
// RANK / ROWNUMBER
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlanksOrder {
    /// DAX DEFAULT: numeric blanks sort between zero and negative values; string blanks sort
    /// before every string.
    Default,
    First,
    Last,
}

#[derive(Clone, Copy)]
enum KeySource<'a> {
    /// An `ORDERBY` expression, evaluated in the relation's row context.
    Expr(&'a BoundExpr),
    /// A relation column used when no `ORDERBY` clause is supplied.
    Column(usize),
}

#[derive(Clone, Copy)]
struct OrderKey<'a> {
    source: KeySource<'a>,
    descending: bool,
    blanks: Option<BlanksOrder>,
}

struct WindowSpec<'a> {
    dense: bool,
    ties_seen: bool,
    relation: Option<&'a BoundExpr>,
    /// A bare name found where the relation belongs. The binder binds RANK's first argument as
    /// a keyword (the catalog marks that position as text), so `RANK(Sales, ORDERBY(...))`
    /// without a ties mode arrives as `Keyword("Sales")` instead of a table reference.
    relation_keyword: Option<String>,
    order: Vec<OrderKey<'a>>,
    blanks: BlanksOrder,
    partition: Vec<&'a BoundExpr>,
    match_by: Vec<&'a BoundExpr>,
}

struct WindowRow {
    index: usize,
    keys: Vec<Scalar>,
    partition: Vec<Scalar>,
}

/// Parses the keyword-style arguments of `RANK`/`ROWNUMBER`. `ORDERBY`, `PARTITIONBY` and
/// `MATCHBY` are recognized structurally, so they never need to be evaluated as tables.
///
/// The binder turns documented bare enum parameters (`DENSE`, `SKIP`, `DEFAULT`, `FIRST`,
/// `LAST`, ...) into [`BoundExpr::Keyword`] when the catalog marks the position as text. Quoted
/// strings are accepted too, which keeps older expressions working. `ORDERBY`'s positions are
/// all `Any`, so per-key `ASC`/`DESC`/`BLANKS` come through as plain names (see
/// [`keyword_text`]).
fn parse_window<'a>(name: &str, exprs: &'a [BoundExpr], rank: bool) -> Result<WindowSpec<'a>, EvalError> {
    let mut spec = WindowSpec {
        dense: false,
        ties_seen: false,
        relation: None,
        relation_keyword: None,
        order: Vec::new(),
        blanks: BlanksOrder::Default,
        partition: Vec::new(),
        match_by: Vec::new(),
    };
    for expr in exprs {
        if let Some(text) = keyword_text(expr) {
            let keyword = text.trim().to_ascii_uppercase();
            if rank && !spec.ties_seen && matches!(keyword.as_str(), "DENSE" | "SKIP") {
                spec.dense = keyword == "DENSE";
                spec.ties_seen = true;
            } else if matches!(keyword.as_str(), "DEFAULT" | "FIRST" | "LAST") {
                spec.blanks = match keyword.as_str() {
                    "FIRST" => BlanksOrder::First,
                    "LAST" => BlanksOrder::Last,
                    _ => BlanksOrder::Default,
                };
            } else if keyword == "NONE" {
                // Reset: `NONE` asks for no reset, which the flat axis already is.
            } else if matches!(keyword.as_str(), "LOWESTPARENT" | "HIGHESTPARENT") {
                // The reset needs a visual parent hierarchy, which the evaluator does not model.
                return Err(EvalError::new(format!("{name} cannot reset the rank to `{text}`: no visual hierarchy is available")));
            } else if spec.relation.is_none() && spec.relation_keyword.is_none() {
                // Resolved against the model's table names while evaluating (see `window`).
                spec.relation_keyword = Some(text.clone());
            } else {
                return Err(EvalError::new(format!("{name} unexpected keyword `{text}`")));
            }
            continue;
        }
        match expr {
            BoundExpr::Call { spec: call_spec, args: inner } if call_spec.name.eq_ignore_ascii_case("ORDERBY") => {
                parse_order_by(inner, &mut spec.order)?;
            }
            BoundExpr::Call { spec: call_spec, args: inner } if call_spec.name.eq_ignore_ascii_case("PARTITIONBY") => {
                spec.partition.extend(inner.iter());
            }
            BoundExpr::Call { spec: call_spec, args: inner } if call_spec.name.eq_ignore_ascii_case("MATCHBY") => {
                spec.match_by.extend(inner.iter());
            }
            _ => {
                let reset = reset_literal(expr);
                let has_relation = spec.relation.is_some() || spec.relation_keyword.is_some() || !spec.order.is_empty();
                if has_relation && reset.is_some() {
                    if reset != Some(0.0) {
                        return Err(EvalError::new(format!("{name} cannot reset the rank: no visual hierarchy is available")));
                    }
                    // A reset of zero asks for none and is accepted, including after an ORDERBY
                    // that establishes the inferred relation.
                } else if spec.relation.is_none() && spec.relation_keyword.is_none() {
                    spec.relation = Some(expr);
                } else if reset == Some(0.0) {
                    // A reset of zero asks for none and is accepted.
                } else {
                    // Any other Reset needs a visual parent hierarchy, which this evaluator
                    // does not model. Reject it instead of silently returning a rank.
                    return Err(EvalError::new(format!("{name} cannot reset the rank: no visual hierarchy is available")));
                }
            }
        }
    }
    Ok(spec)
}

/// The numeric value of a `Reset` argument, if the expression is one.
fn reset_literal(expr: &BoundExpr) -> Option<f64> {
    match expr {
        BoundExpr::Literal(Literal::Integer(value)) => Some(*value as f64),
        BoundExpr::Literal(Literal::Decimal(value)) => Some(*value),
        // Nested signs (`-(-0)`) evaluate the same as a single signed literal.
        BoundExpr::Unary { op: UnaryOp::Neg, expr } => reset_literal(expr).map(|value| -value),
        BoundExpr::Unary { op: UnaryOp::Plus, expr } => reset_literal(expr),
        _ => None,
    }
}

/// A keyword argument, written either as a bare name (bound by the catalog's `Text` parameter
/// rule) or as a quoted string.
fn keyword_text(expr: &BoundExpr) -> Option<String> {
    match expr {
        BoundExpr::Keyword(name) => Some(name.clone()),
        BoundExpr::Literal(Literal::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn parse_order_by<'a>(inner: &'a [BoundExpr], order: &mut Vec<OrderKey<'a>>) -> Result<(), EvalError> {
    for expr in inner {
        if let Some(text) = keyword_text(expr) {
            let keyword = text.trim().to_ascii_uppercase();
            match keyword.as_str() {
                "ASC" | "DESC" => {
                    let key = order.last_mut().ok_or_else(|| EvalError::new("ORDERBY needs an expression before a sort direction"))?;
                    key.descending = keyword == "DESC";
                    continue;
                }
                "DEFAULT" | "FIRST" | "LAST" => {
                    let key = order.last_mut().ok_or_else(|| EvalError::new("ORDERBY needs an expression before a blanks option"))?;
                    key.blanks = Some(match keyword.as_str() {
                        "FIRST" => BlanksOrder::First,
                        "LAST" => BlanksOrder::Last,
                        _ => BlanksOrder::Default,
                    });
                    continue;
                }
                _ => {}
            }
        }
        // A numeric or Boolean literal in a direction slot is the documented `0`/`FALSE`
        // (descending) and `1`/`TRUE` (ascending) spelling, not a constant sort key.
        if let (Some(key), Some(ascending)) = (order.last_mut(), direction_literal(expr)) {
            key.descending = !ascending;
            continue;
        }
        order.push(OrderKey { source: KeySource::Expr(expr), descending: false, blanks: None });
    }
    Ok(())
}

/// The documented direction spellings beyond `ASC`/`DESC`: `1`/`TRUE` sorts ascending and
/// `0`/`FALSE` descending. `TRUE()`/`FALSE()` are the function spellings of the same constants and
/// stay calls rather than literals after binding.
fn direction_literal(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Literal(Literal::Boolean(value)) => Some(*value),
        BoundExpr::Literal(Literal::Integer(value)) => Some(*value != 0),
        BoundExpr::Literal(Literal::Decimal(value)) => Some(*value != 0.0),
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("TRUE") => Some(true),
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("FALSE") => Some(false),
        _ => None,
    }
}

fn window(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context, rank: bool) -> Result<Scalar, EvalError> {
    let spec = parse_window(name, exprs, rank)?;

    // The relation: an explicit table expression, or the table of the first ordering key that is a
    // column (a computed key names no table).
    let table: TableValue;
    let relation_table: Option<usize>;
    if let Some(relation) = spec.relation {
        table = eval_table(ev, relation, ctx)?;
        relation_table = match table.lineage {
            Some(lineage) => Some(lineage),
            // A summarized relation (`SUMMARIZECOLUMNS`) keeps the identity of its columns even
            // when it has no table-level lineage, so resolve the table from those origins. A
            // relation spanning several model tables has no single table: its columns and current
            // row are resolved through each column's own origin.
            None => {
                let sources: BTreeSet<usize> =
                    (0..table.columns.len()).filter_map(|index| table.column_origin(index).map(|(source, _)| source)).collect();
                let mut sources = sources.into_iter();
                match (sources.next(), sources.next()) {
                    (Some(source), None) => Some(source),
                    // A relation without model lineage (a table constructor, for instance) has no
                    // model origin to match: its own columns identify the current row instead.
                    (None, _) => None,
                    (Some(_), Some(_)) => None,
                }
            }
        };
    } else if let Some(keyword) = spec.relation_keyword.as_deref() {
        let table_index =
            ev.model().table_index(keyword).ok_or_else(|| EvalError::new(format!("{name} expected a relation table, found `{keyword}`")))?;
        relation_table = Some(table_index);
        table = ev.table(table_index, &ctx.filters);
    } else {
        let mut candidate = None;
        for key in &spec.order {
            if let KeySource::Expr(expr @ (BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. })) = key.source {
                candidate = Some(resolve_column_reference(ev, expr, ctx, name)?.0);
                break;
            }
        }
        let candidate = candidate.ok_or_else(|| EvalError::new(format!("{name} needs a relation or an ORDERBY column")))?;
        if ev.model().tables.get(candidate).is_none() {
            return Err(EvalError::new(format!("{name} could not resolve the relation table")));
        }
        relation_table = Some(candidate);
        // The inferred relation is the selection the enclosing iterator or grouping started from:
        // inside a measure `ctx.filters` pins the current row, and inside SUMMARIZECOLUMNS it holds
        // the group's own value, so ranking over it would answer 1 everywhere.
        let selection = ctx.window_filters.as_deref().unwrap_or(&ctx.filters);
        // The saved window selection skipped the check of a correlated filter table because it is
        // wider than the context the filter was evaluated in; the inferred relation reads the
        // selection's rows, so the filter must now hold every combination they admit.
        if let Some(saved) = ctx.window_filters.as_deref() {
            ev.validate_window_selection(saved)?;
        }
        table = default_relation(ev, candidate, &spec.order, &spec.partition, selection, ctx);
    }

    let mut order = spec.order;
    if order.is_empty() {
        order = default_order_keys(ev, &table, &spec.partition);
    }
    // Evaluate the supplied keys and partition values once in each relation row's context. The
    // frame carries the relation's per-column model origins (including a relation spanning several
    // model tables) and the table's fingerprint, so a qualified ORDERBY and a nested visual lookup
    // trust the position. `ROWNUMBER`'s disambiguation reuses these values instead of evaluating
    // the expression keys a second time.
    let fingerprint = table_fingerprint(&table.rows);
    let partition_order: Vec<OrderKey<'_>> =
        spec.partition.iter().map(|expr| OrderKey { source: KeySource::Expr(expr), descending: false, blanks: None }).collect();
    let mut evaluated: Vec<(Vec<Scalar>, Vec<Scalar>)> = Vec::with_capacity(table.rows.len());
    for (position, row) in table.rows.iter().enumerate() {
        ctx.rows.push(frame_for_at(ev, &table, row, position, fingerprint));
        let keys = evaluate_keys(ev, &order, ctx);
        let partition = evaluate_keys(ev, &partition_order, ctx);
        ctx.rows.pop();
        evaluated.push((keys?, partition?));
    }
    let base_key_count = order.len();
    // `ROWNUMBER` without `MATCHBY` appends the least distinguishing relation columns when the
    // supplied keys leave rows tied, so tied rows receive the documented order instead of the
    // relation's incidental row order. `RANK` keeps its ties and `MATCHBY` already identifies the row.
    if !rank && spec.match_by.is_empty() {
        let base_keys: Vec<&[Scalar]> = evaluated.iter().map(|(keys, _)| keys.as_slice()).collect();
        disambiguate_rownumber_order(ev, &table, &mut order, &spec.partition, &base_keys, ctx);
    }
    // Distinguishing columns are direct relation columns evaluated from the row itself.
    let appended: Vec<usize> = order[base_key_count..]
        .iter()
        .filter_map(|key| match key.source {
            KeySource::Column(position) => Some(position),
            _ => None,
        })
        .collect();
    let mut rows: Vec<WindowRow> = Vec::with_capacity(table.rows.len());
    for (index, ((mut keys, partition), row)) in evaluated.into_iter().zip(table.rows.iter()).enumerate() {
        for &position in &appended {
            keys.push(row.get(position).cloned().unwrap_or(Scalar::Blank));
        }
        rows.push(WindowRow { index, keys, partition });
    }

    let current = match current_row_index(ev, &table, relation_table, &spec.match_by, &spec.partition, ctx)? {
        // "If a match cannot be found then the rank is blank" (RANK docs). ROWNUMBER's unmatched
        // row is documented as BLANK too: the current row is simply not part of the relation.
        CurrentRow::Missing => return Ok(Scalar::Blank),
        // A RANK tie is a set of rows with equal keys, so every one of them answers the same rank.
        // ROWNUMBER numbers rows individually, so an identity that still matches several relation
        // rows must not silently take the first one's number.
        CurrentRow::Ambiguous(_candidates) if !rank => {
            return Err(EvalError::new(format!("{name} cannot identify the current row: more than one relation row matches")));
        }
        CurrentRow::Ambiguous(candidates) => {
            // A RANK tie is a set of rows with equal keys, so every one of them answers the same
            // rank. Candidates that differ in their partition or their order keys are not a tie:
            // the rank would depend on which one was picked.
            let first = &rows[candidates[0]];
            let tied = candidates.iter().all(|index| {
                let candidate = &rows[*index];
                compare_partition(&first.partition, &candidate.partition) == Ordering::Equal
                    && compare_keys(&order, spec.blanks, &first.keys, &candidate.keys) == Ordering::Equal
            });
            if !tied {
                return Err(EvalError::new(format!("{name} cannot identify the current row: more than one relation row matches")));
            }
            candidates[0]
        }
        CurrentRow::Unique(index) => index,
    };

    // Partition first, then the ordering keys; stable so equal rows keep the relation's order.
    rows.sort_by(|left, right| {
        compare_partition(&left.partition, &right.partition).then_with(|| compare_keys(&order, spec.blanks, &left.keys, &right.keys))
    });

    let mut partition_start = 0usize;
    let mut dense_rank = 0i64;
    let mut skip_rank = 0i64;
    let mut previous_keys: Option<&[Scalar]> = None;
    let mut previous_partition: Option<&[Scalar]> = None;
    for (position, row) in rows.iter().enumerate() {
        let new_partition = previous_partition.is_none_or(|partition| compare_partition(partition, &row.partition) != Ordering::Equal);
        if new_partition {
            partition_start = position;
            dense_rank = 0;
            skip_rank = 0;
            previous_keys = None;
            previous_partition = Some(&row.partition);
        }
        let same_group = !new_partition && previous_keys.is_some_and(|keys| compare_keys(&order, spec.blanks, keys, &row.keys) == Ordering::Equal);
        if !same_group {
            dense_rank += 1;
            skip_rank = (position - partition_start) as i64 + 1;
        }
        if row.index == current {
            let value = if rank { if spec.dense { dense_rank } else { skip_rank } } else { (position - partition_start) as i64 + 1 };
            return Ok(Scalar::Integer(value));
        }
        previous_keys = Some(&row.keys);
    }
    Err(EvalError::new(format!("{name} could not locate the current row in the relation")))
}

/// The default relation for `RANK`/`ROWNUMBER` without a `Relation` argument: `ALLSELECTED` of
/// the `ORDERBY` and `PARTITIONBY` columns, so only those columns, with duplicate rows removed
/// (learn.microsoft.com/dax/rank-function-dax). A key that is not a column of the relation table
/// cannot be projected, and without an `ORDERBY` the default order needs the model columns, so
/// those layouts keep the complete table.
fn is_constant_expr(expr: &BoundExpr) -> bool {
    match expr {
        BoundExpr::Literal(_) => true,
        BoundExpr::Unary { expr, .. } => is_constant_expr(expr),
        BoundExpr::Binary { left, right, .. } => is_constant_expr(left) && is_constant_expr(right),
        // A pure scalar call whose arguments are all row-independent is row-independent too.
        // Volatile calls, iterators, table-returning functions and the report-context readers can
        // differ per row or per call even with constant arguments, so they stay out.
        BoundExpr::Call { spec, args } => {
            if spec.flags.volatile || spec.flags.iterator || spec.return_type == crate::functions::ReturnType::Table {
                return false;
            }
            if matches!(
                spec.name.to_ascii_uppercase().as_str(),
                "SELECTEDMEASURE" | "SELECTEDMEASUREFORMATSTRING" | "SELECTEDMEASURENAME" | "ISSELECTEDMEASURE" | "CURRENTGROUP"
            ) {
                return false;
            }
            args.iter().all(is_constant_expr)
        }
        _ => false,
    }
}

fn default_relation<'a>(
    ev: &Evaluator<'_>,
    relation_table: usize,
    order: &[OrderKey<'a>],
    partition: &[&'a BoundExpr],
    filters: &FilterContext,
    ctx: &Context,
) -> TableValue {
    let resolve_column = |expr: &BoundExpr| -> Option<(usize, usize)> { resolve_column_reference(ev, expr, ctx, "window").ok() };
    let mut projected: Vec<usize> = Vec::new();
    for key in order {
        let column = match key.source {
            KeySource::Expr(expr) => match resolve_column(expr) {
                Some((table, column)) if table == relation_table => column,
                None if is_constant_expr(expr) => continue,
                _ => return ev.table(relation_table, filters),
            },
            KeySource::Column(column) => column,
        };
        if !projected.contains(&column) {
            projected.push(column);
        }
    }
    for expr in partition {
        match resolve_column(expr) {
            Some((table, column)) if table == relation_table => {
                if !projected.contains(&column) {
                    projected.push(column);
                }
            }
            None if is_constant_expr(expr) => {}
            _ => return ev.table(relation_table, filters),
        }
    }
    if projected.is_empty() {
        return ev.table(relation_table, filters);
    }

    let source = ev.table(relation_table, filters);
    let mut columns = Vec::with_capacity(projected.len());
    let mut positions = Vec::with_capacity(projected.len());
    for column in projected {
        let Some(name) = ev.model().tables.get(relation_table).and_then(|table| table.columns.get(column)).map(|column| column.name.clone()) else {
            return source;
        };
        // The relation may narrow the table through a filter, so the model column is looked up by
        // name in the materialized rows, the same way the current-row lookup translates it.
        let Some(position) = source.column_index(&name) else { return source };
        columns.push(TableColumn { name });
        positions.push(position);
    }
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for row in &source.rows {
        let values: Vec<Scalar> = positions.iter().map(|position| row.get(*position).cloned().unwrap_or(Scalar::Blank)).collect();
        let key: Vec<ScalarKey> = values.iter().map(|value| folded_key(&ScalarKey::from(value))).collect();
        if seen.insert(key) {
            rows.push(values);
        }
    }
    TableValue::new(columns, rows).with_lineage(relation_table)
}

/// When `ORDERBY` is omitted, the relation is ordered by every relation column that is not part
/// of the partition (dax.guide documents this default for the `Relation` argument). The key
/// addresses the relation's column position, so derived columns are ordered too.
fn default_order_keys<'a>(ev: &Evaluator<'_>, table: &TableValue, partition: &[&'a BoundExpr]) -> Vec<OrderKey<'a>> {
    let mut excluded = BTreeSet::new();
    for expr in partition {
        match expr {
            BoundExpr::UnqualifiedColumn { name } => {
                if let Some(position) = table.column_index(name) {
                    excluded.insert(position);
                }
            }
            _ => {
                if let Some((table_index, model_column)) = column_reference(expr)
                    && let Some(position) = relation_model_position(ev, table, table_index, model_column)
                {
                    excluded.insert(position);
                }
            }
        }
    }
    (0..table.columns.len())
        .filter(|position| !excluded.contains(position))
        .map(|position| OrderKey { source: KeySource::Column(position), descending: false, blanks: None })
        .collect()
}

/// `ROWNUMBER` without `MATCHBY`: appends the least number of relation columns that make every
/// row's `ORDERBY` (with `PARTITIONBY`) key unique, mirroring the documented extension the
/// `INDEX`/`OFFSET`/`WINDOW` clause applies. Tied rows then number by the extended key instead of
/// the relation's incidental order. An expression key already identifies its row, and rows no
/// relation column can distinguish are left for the relation order (the documented tie error is a
/// separate rule). `base_keys` holds the already-evaluated supplied keys per relation row, so an
/// expression key's work is charged only once.
fn disambiguate_rownumber_order<'a>(
    ev: &Evaluator<'_>,
    table: &TableValue,
    order: &mut Vec<OrderKey<'a>>,
    partition: &[&BoundExpr],
    base_keys: &[&[Scalar]],
    ctx: &Context,
) {
    let mut positions: Vec<usize> = Vec::new();
    let mut expression_indices: Vec<usize> = Vec::new();
    for (index, key) in order.iter().enumerate() {
        match key.source {
            KeySource::Column(position) => positions.push(position),
            KeySource::Expr(BoundExpr::Column { table: table_index, column }) => {
                let Some(position) = relation_model_position(ev, table, *table_index, *column) else { return };
                positions.push(position);
            }
            KeySource::Expr(_) => expression_indices.push(index),
        }
    }
    let expression_values: Vec<Vec<Scalar>> = (0..table.rows.len())
        .map(|row_index| {
            base_keys.get(row_index).map(|keys| expression_indices.iter().filter_map(|&index| keys.get(index).cloned()).collect()).unwrap_or_default()
        })
        .collect();
    let compare_row_keys = |left: &[Scalar], right: &[Scalar]| -> Ordering {
        for (left, right) in left.iter().zip(right) {
            let ordering = compare_values(left, right, false, BlanksOrder::Default);
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    };
    let unique = |positions: &[usize]| {
        let mut keys: Vec<Vec<Scalar>> = table
            .rows
            .iter()
            .enumerate()
            .map(|(row_index, row)| {
                let mut key = expression_values.get(row_index).cloned().unwrap_or_default();
                key.extend(positions.iter().map(|position| row.get(*position).cloned().unwrap_or(Scalar::Blank)));
                key
            })
            .collect();
        keys.sort_by(|left, right| compare_row_keys(left, right));
        keys.windows(2).all(|pair| compare_row_keys(&pair[0], &pair[1]) != Ordering::Equal)
    };
    if unique(&positions) {
        return;
    }
    let mut columns: Vec<(usize, usize)> = Vec::new();
    for expr in partition {
        let Ok((partition_table, column)) = resolve_column_reference(ev, expr, ctx, "PARTITIONBY") else { return };
        if columns.contains(&(partition_table, column)) {
            continue;
        }
        let Some(position) = relation_model_position(ev, table, partition_table, column) else { return };
        columns.push((partition_table, column));
        positions.push(position);
    }
    if unique(&positions) {
        return;
    }
    // The candidates that can still be appended, in schema order: relation columns the ordering
    // and partition do not already use. Origin-free columns qualify too.
    let mut candidates: Vec<usize> = Vec::new();
    for position in 0..table.columns.len() {
        if positions.contains(&position) {
            continue;
        }
        let origin = table.column_origin(position).or_else(|| {
            if table.origins.iter().any(Option::is_some) {
                return None;
            }
            let lineage = table.lineage?;
            let name = &table.columns.get(position)?.name;
            ev.model().column_index(lineage, name).map(|model_column| (lineage, model_column))
        });
        if let Some(origin) = origin
            && (columns.contains(&origin)
                || candidates.iter().any(|candidate| relation_model_position(ev, table, origin.0, origin.1) == Some(*candidate)))
        {
            continue;
        }
        candidates.push(position);
    }
    // A single distinguishing column beats a longer prefix: try each one before combining.
    for &position in &candidates {
        let mut probe = positions.clone();
        probe.push(position);
        if unique(&probe) {
            order.push(OrderKey { source: KeySource::Column(position), descending: false, blanks: None });
            return;
        }
    }
    // No single column suffices: start from every candidate and drop each column the ordering does
    // not need, so the extension is irredundant.
    let mut chosen = candidates;
    let mut probe = positions.clone();
    probe.extend(chosen.iter().copied());
    if !unique(&probe) {
        return;
    }
    let mut index = 0usize;
    while index < chosen.len() {
        let mut without = positions.clone();
        without.extend(chosen.iter().enumerate().filter(|(other, _)| *other != index).map(|(_, position)| *position));
        if unique(&without) {
            chosen.remove(index);
        } else {
            index += 1;
        }
    }
    for position in chosen {
        order.push(OrderKey { source: KeySource::Column(position), descending: false, blanks: None });
    }
}

fn evaluate_keys(ev: &Evaluator<'_>, keys: &[OrderKey<'_>], ctx: &mut Context) -> Result<Vec<Scalar>, EvalError> {
    let mut values = Vec::with_capacity(keys.len());
    for key in keys {
        let value = match key.source {
            KeySource::Expr(expr) => ev.eval(expr, ctx)?,
            KeySource::Column(position) => ctx
                .rows
                .last()
                .and_then(|frame| frame.values.get(position))
                .cloned()
                .ok_or_else(|| EvalError::new("window ordering column is not in the current row"))?,
        };
        values.push(value);
    }
    Ok(values)
}

/// The relation row the current row context identifies.
enum CurrentRow {
    /// No key resolves to a relation row.
    Missing,
    /// Exactly one relation row matches.
    Unique(usize),
    /// Several relation rows match.
    Ambiguous(Vec<usize>),
}

/// The model `(table, column)` origins the relation's output columns carry: each column's recorded
/// origin, or the model column of the same name on the relation's lineage table. A relation that
/// mixes model tables (a `SUMMARIZECOLUMNS` across tables) lists one origin per column.
fn relation_origin_columns(ev: &Evaluator<'_>, table: &TableValue) -> Vec<(usize, usize)> {
    let mut columns = Vec::new();
    for position in 0..table.columns.len() {
        let origin = table.column_origin(position).or_else(|| {
            if table.origins.iter().any(Option::is_some) {
                return None;
            }
            let lineage = table.lineage?;
            let name = &table.columns.get(position)?.name;
            ev.model().column_index(lineage, name).map(|model_column| (lineage, model_column))
        });
        if let Some(origin) = origin
            && !columns.contains(&origin)
        {
            columns.push(origin);
        }
    }
    columns
}

/// Identifies the current row by the innermost frame of the relation's table(s) (or by a
/// single-value filter context when there is no row context).
fn current_row_index(
    ev: &Evaluator<'_>,
    table: &TableValue,
    relation_table: Option<usize>,
    match_by: &[&BoundExpr],
    partition: &[&BoundExpr],
    ctx: &Context,
) -> Result<CurrentRow, EvalError> {
    let origins = relation_origin_columns(ev, table);
    // A relation with no model origin (a table constructor, for instance) carries no model column
    // to identify the current row with: its own columns match the current row context by name.
    if origins.is_empty() {
        return relation_local_row(ev, table, ctx, match_by, partition);
    }
    let sources: BTreeSet<usize> = origins.iter().map(|&(source, _)| source).collect();
    // A mixed-origin frame has no single lineage; select it by its per-column table origins.
    let relation_frame = ctx.rows.iter().rev().find(|frame| {
        relation_table.is_some_and(|relation_table| {
            frame.lineage == Some(relation_table)
                || frame.model_columns.iter().any(|cell| matches!(cell, Some((origin, _)) if *origin == relation_table))
        }) || origins.iter().any(|&(source, column)| frame.model_columns.contains(&Some((source, column))))
    });
    // A column's identity comes from the innermost frame that carries it; a relation column no
    // row frame holds falls back to its singleton filter (the row context and the filter context
    // may each pin part of the relation's identity).
    let identity_value = |source: usize, column: usize| -> Option<Scalar> {
        ctx.rows.iter().rev().find_map(|frame| frame.get_in(source, column).cloned()).or_else(|| single_filter_value(ctx, source, column))
    };
    // Every identity column, `MATCHBY` and `PARTITIONBY` alike, keeps BLANK apart from zero; text
    // still matches case-insensitively under the model collation.
    let mut wanted: Vec<((usize, usize), Scalar)> = Vec::new();
    if match_by.is_empty() {
        for &(source, column) in &origins {
            if let Some(value) = identity_value(source, column) {
                wanted.push(((source, column), value));
            }
        }
    } else if relation_frame.is_some() {
        // Resolve each MATCHBY/PARTITIONBY column from the innermost frame that contains it, so
        // an inner mixed frame holding a different column of the relation hides no outer value.
        let mut missing_match = false;
        for expr in match_by {
            let (match_table, column) = resolve_column_reference(ev, expr, ctx, "MATCHBY")?;
            if !sources.contains(&match_table) {
                return Err(EvalError::new("MATCHBY column must belong to the relation table"));
            }
            let value = identity_value(match_table, column).ok_or_else(|| EvalError::new("MATCHBY column is not part of the current row"))?;
            if relation_model_position(ev, table, match_table, column).is_none() {
                missing_match = true;
            }
            wanted.push(((match_table, column), value));
        }
        for expr in partition {
            if is_constant_expr(expr) {
                continue;
            }
            let (partition_table, column) = resolve_column_reference(ev, expr, ctx, "PARTITIONBY")?;
            if !sources.contains(&partition_table) {
                return Err(EvalError::new("PARTITIONBY column must belong to the relation table"));
            }
            if wanted.iter().any(|((source, existing), _)| (*source, *existing) == (partition_table, column)) {
                continue;
            }
            let Some(value) = identity_value(partition_table, column) else {
                return Err(EvalError::new("PARTITIONBY column is not part of the current row"));
            };
            // A partition column the relation does not carry is ignored, as before.
            if relation_model_position(ev, table, partition_table, column).is_none() {
                continue;
            }
            wanted.push(((partition_table, column), value));
        }
        if missing_match {
            // The default relation omits MATCHBY columns, so an absent match column cannot be
            // compared against its rows: identify the current row by the relation's own columns.
            wanted.clear();
            for &(source, column) in &origins {
                if let Some(value) = identity_value(source, column) {
                    wanted.push(((source, column), value));
                }
            }
        }
    } else {
        // Without a row frame the identity comes from the MATCHBY and PARTITIONBY columns the
        // outer filters pin; other singleton filters must not join it.
        let mut missing_match = false;
        for expr in match_by {
            let (match_table, column) = resolve_column_reference(ev, expr, ctx, "MATCHBY")?;
            if !sources.contains(&match_table) {
                return Err(EvalError::new("MATCHBY column must belong to the relation table"));
            }
            let Some(value) = identity_value(match_table, column) else {
                return Ok(CurrentRow::Missing);
            };
            if relation_model_position(ev, table, match_table, column).is_none() {
                missing_match = true;
            }
            wanted.push(((match_table, column), value));
        }
        for expr in partition {
            if is_constant_expr(expr) {
                continue;
            }
            let (partition_table, column) = resolve_column_reference(ev, expr, ctx, "PARTITIONBY")?;
            if !sources.contains(&partition_table) {
                return Err(EvalError::new("PARTITIONBY column must belong to the relation table"));
            }
            if wanted.iter().any(|((existing_source, existing_column), _)| (*existing_source, *existing_column) == (partition_table, column)) {
                continue;
            }
            let Some(value) = identity_value(partition_table, column) else {
                return Ok(CurrentRow::Missing);
            };
            if relation_model_position(ev, table, partition_table, column).is_none() {
                continue;
            }
            wanted.push(((partition_table, column), value));
        }
        if missing_match {
            wanted.clear();
            for &(source, column) in &origins {
                if let Some(value) = identity_value(source, column) {
                    wanted.push(((source, column), value));
                }
            }
        }
    }
    if wanted.is_empty() {
        return Ok(CurrentRow::Missing);
    }
    // `wanted` holds model `(table, column)` identities. A summarized relation records each
    // output column's model origin, so translate through those origins: a derived column sharing a
    // model column's name is not that column. A plain model table (lineage, no per-column origins)
    // still translates by name.
    let wanted: Vec<(usize, Scalar)> = wanted
        .into_iter()
        .filter_map(|((source, column), value)| relation_model_position(ev, table, source, column).map(|position| (position, value)))
        .collect();
    if wanted.is_empty() {
        return Ok(CurrentRow::Missing);
    }
    let mut matches = table
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| wanted.iter().all(|(column, value)| row.get(*column).is_some_and(|candidate| identity_match(candidate, value))))
        .map(|(index, _)| index);
    let Some(first) = matches.next() else { return Ok(CurrentRow::Missing) };
    let mut candidates: Vec<usize> = std::iter::once(first).chain(matches).collect();
    // A derived relation column tells apart the rows the model columns leave equal:
    // `CROSSJOIN(T, {2, 1})` keeps T's model identity and adds a derived `Value` column that
    // still distinguishes the relation's rows. The constraint applies only where the model
    // identity is ambiguous: a row the model columns already identify keeps its identity, and
    // `MATCHBY` names the identity itself. The frame's value must come from a computed cell of
    // the same name: a model column that happens to share the name describes another column.
    if candidates.len() > 1
        && match_by.is_empty()
        && let Some(frame) = relation_frame
    {
        for (position, column) in table.columns.iter().enumerate() {
            if !relation_column_is_derived(ev, table, position) {
                continue;
            }
            let Some(value) = frame_derived_value(frame, &column.name) else { continue };
            let matching: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&index| table.rows.get(index).and_then(|row| row.get(position)).is_some_and(|candidate| identity_match(candidate, &value)))
                .collect();
            if !matching.is_empty() {
                candidates = matching;
            }
        }
    }
    Ok(if candidates.len() > 1 { CurrentRow::Ambiguous(candidates) } else { CurrentRow::Unique(candidates[0]) })
}

/// Whether the relation column at `position` is derived: it carries no recorded origin, and the
/// relation's lineage table holds no model column of the same name. A plain model table has
/// lineage but no recorded origins, so its model columns are not derived.
fn relation_column_is_derived(ev: &Evaluator<'_>, table: &TableValue, position: usize) -> bool {
    if table.column_origin(position).is_some() {
        return false;
    }
    let Some(column) = table.columns.get(position) else { return false };
    if table.origins.iter().any(Option::is_some) {
        // The relation records the origin of its other columns: this one is computed.
        return true;
    }
    let Some(lineage) = table.lineage else { return true };
    ev.model().column_index(lineage, &column.name).is_none()
}

/// The value of the frame's computed cell named `name`: a model-backed cell that happens to share
/// the name describes another column, so it does not answer.
fn frame_derived_value(frame: &RowFrame, name: &str) -> Option<Scalar> {
    frame
        .names
        .iter()
        .enumerate()
        .rev()
        .find(|(index, column)| column.eq_ignore_ascii_case(name) && frame.model_columns.get(*index).is_some_and(Option::is_none))
        .and_then(|(index, _)| frame.values.get(index).cloned())
}

/// The relation row a relation without model lineage identifies: the current row context's values
/// for the relation's own columns, matched by name against the relation's rows. With `MATCHBY`
/// only the columns it names (and the `PARTITIONBY` columns the relation carries) take part; the
/// all-column fallback applies only when `MATCHBY` is absent or names a column the relation omits.
fn relation_local_row(
    ev: &Evaluator<'_>,
    table: &TableValue,
    ctx: &Context,
    match_by: &[&BoundExpr],
    partition: &[&BoundExpr],
) -> Result<CurrentRow, EvalError> {
    let value_by_name = |name: &str| -> Option<Scalar> { ctx.rows.iter().rev().find_map(|frame| frame.get_name(name)) };
    let all_columns = || -> Vec<(usize, Scalar)> {
        table.columns.iter().enumerate().filter_map(|(position, column)| value_by_name(&column.name).map(|value| (position, value))).collect()
    };
    let wanted: Vec<(usize, Scalar)> = if match_by.is_empty() {
        all_columns()
    } else {
        let column_name = |expr: &BoundExpr| -> Option<String> {
            match expr {
                BoundExpr::UnqualifiedColumn { name } => Some(name.clone()),
                BoundExpr::Column { table, column } => ev.model().tables.get(*table)?.columns.get(*column).map(|column| column.name.clone()),
                _ => None,
            }
        };
        let mut missing = false;
        let mut wanted: Vec<(usize, Scalar)> = Vec::new();
        for expr in match_by {
            // An origin-free relation carries no model table, so a qualified column cannot name
            // one of its rows: match by name only for an unqualified column.
            if matches!(expr, BoundExpr::Column { .. }) {
                return Err(EvalError::new("MATCHBY column must belong to the relation table"));
            }
            match column_name(expr).and_then(|name| table.column_index(&name)) {
                Some(position) => {
                    if let Some(value) = value_by_name(&table.columns[position].name) {
                        wanted.push((position, value));
                    }
                }
                None => missing = true,
            }
        }
        // A partition column the relation does not carry is ignored, as in the model-lineage path.
        for expr in partition {
            if is_constant_expr(expr) {
                continue;
            }
            let Some(position) = column_name(expr).and_then(|name| table.column_index(&name)) else { continue };
            if wanted.iter().any(|(existing, _)| *existing == position) {
                continue;
            }
            if let Some(value) = value_by_name(&table.columns[position].name) {
                wanted.push((position, value));
            }
        }
        if missing {
            // The default relation omits MATCHBY columns, so an absent match column cannot be
            // compared against its rows: identify the current row by the relation's own columns.
            all_columns()
        } else {
            wanted
        }
    };
    if wanted.is_empty() {
        return Ok(CurrentRow::Missing);
    }
    let mut matches = table
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| wanted.iter().all(|(position, value)| row.get(*position).is_some_and(|candidate| identity_match(candidate, value))))
        .map(|(index, _)| index);
    let Some(first) = matches.next() else { return Ok(CurrentRow::Missing) };
    let candidates: Vec<usize> = std::iter::once(first).chain(matches).collect();
    Ok(if candidates.len() > 1 { CurrentRow::Ambiguous(candidates) } else { CurrentRow::Unique(first) })
}

/// The relation position of a model column, or `None` when the relation does not carry it.
fn relation_model_position(ev: &Evaluator<'_>, table: &TableValue, relation_table: usize, column: usize) -> Option<usize> {
    if let Some(position) = (0..table.columns.len()).find(|&position| table.column_origin(position) == Some((relation_table, column))) {
        return Some(position);
    }
    if table.origins.iter().any(Option::is_some) || table.lineage != Some(relation_table) {
        return None;
    }
    let name = ev.model().tables.get(relation_table)?.columns.get(column)?.name.as_str();
    table.column_index(name)
}

/// Identity of a `MATCHBY`/`PARTITIONBY` value: the same exact folded key `compare_partition`
/// sorts by, so BLANK is its own value, text matches case-insensitively, and two integers beyond
/// `f64`'s exact range stay distinct (a current-row lookup cannot land in another partition).
fn identity_match(left: &Scalar, right: &Scalar) -> bool {
    folded_key(&ScalarKey::from(left)) == folded_key(&ScalarKey::from(right))
}

fn compare_values(left: &Scalar, right: &Scalar, descending: bool, blanks: BlanksOrder) -> Ordering {
    match (left.is_blank(), right.is_blank()) {
        (true, true) => Ordering::Equal,
        (true, false) => match blanks {
            BlanksOrder::First => Ordering::Less,
            BlanksOrder::Last => Ordering::Greater,
            BlanksOrder::Default => {
                // `total_order` treats BLANK as zero, so it would tie with a zero key. The
                // documented order puts a numeric BLANK strictly below zero, and
                // `compare_window_values` in `eval/filter.rs` breaks the tie the same way, so
                // RANK/ROWNUMBER and the INDEX/OFFSET/WINDOW ordering agree.
                let ordering = match total_order(left, right) {
                    Ordering::Equal => Ordering::Less,
                    other => other,
                };
                if descending { ordering.reverse() } else { ordering }
            }
        },
        (false, true) => match blanks {
            BlanksOrder::First => Ordering::Greater,
            BlanksOrder::Last => Ordering::Less,
            BlanksOrder::Default => {
                let ordering = match total_order(left, right) {
                    Ordering::Equal => Ordering::Greater,
                    other => other,
                };
                if descending { ordering.reverse() } else { ordering }
            }
        },
        (false, false) => {
            let ordering = match (left, right) {
                // Text ordering follows the model collation without a case-sensitive spellout
                // tiebreak, so `East` and `east` are ties rather than separate ranks.
                (Scalar::String(a), Scalar::String(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
                _ => total_order(left, right),
            };
            if descending { ordering.reverse() } else { ordering }
        }
    }
}

fn compare_keys(keys: &[OrderKey<'_>], default_blanks: BlanksOrder, left: &[Scalar], right: &[Scalar]) -> Ordering {
    for (index, key) in keys.iter().enumerate() {
        let (Some(a), Some(b)) = (left.get(index), right.get(index)) else {
            continue;
        };
        let ordering = compare_values(a, b, key.descending, key.blanks.unwrap_or(default_blanks));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn compare_partition(left: &[Scalar], right: &[Scalar]) -> Ordering {
    for (a, b) in left.iter().zip(right.iter()) {
        // Partition values follow the model collation like grouping and VALUES: fold text so
        // "East" and "east" compare equal, and compare the exact keys so integers beyond `f64`'s
        // exact range stay distinct partitions. The key order also orders the partitions
        // consistently, which the boundary detection below relies on.
        let ordering = folded_key(&ScalarKey::from(a)).cmp(&folded_key(&ScalarKey::from(b)));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

// ---------------------------------------------------------------------------------------------
// INFO.STORAGETABLES
// ---------------------------------------------------------------------------------------------

/// `INFO.STORAGETABLES` (the `DISCOVER_STORAGE_TABLES` view) needs the storage statistics of the
/// model, which the in-memory evaluator does not have: the call errors instead of returning an
/// empty table that would read as a model without storage tables.
fn storage_tables(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    // The restriction arguments are still checked, so a malformed call reports its own error.
    if !exprs.len().is_multiple_of(2) {
        return Err(EvalError::new(format!("{name} restrictions must be name/value pairs")));
    }
    for pair in exprs.chunks(2) {
        let restriction = ev.eval(&pair[0], ctx)?;
        if !matches!(restriction, Scalar::String(_) | Scalar::Blank) {
            return Err(EvalError::new(format!("{name} restriction names must be text")));
        }
        ev.eval(&pair[1], ctx)?;
    }
    // The storage statistics of a model are not available here, and an empty table would read as
    // a model without storage tables: the call says so instead.
    Err(EvalError::new("INFO.STORAGETABLES needs the storage statistics of the model, which this evaluator does not provide"))
}

// ---------------------------------------------------------------------------------------------
// SAMPLECARTESIANPOINTSBYCOVER
// ---------------------------------------------------------------------------------------------

/// Scatter-chart sampling: plot each row at `(XAxis, YAxis)`, optionally sized by `Radius`, and
/// remove points that land on a grid cell already covered by a kept point. The grid has about
/// `sqrt(Size)` cells per axis, so at most `Size` points survive; the work is the row count times
/// the cells each point's radius covers, which is why the span is clamped to the grid edges.
fn sample_cartesian(ev: &Evaluator<'_>, name: &str, exprs: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if exprs.len() < 4 {
        return Err(EvalError::new(format!("{name} needs Size, Table, XAxis and YAxis")));
    }
    let size = positive_size(ev, name, &exprs[0], ctx)?;
    let table = eval_table(ev, &exprs[1], ctx)?;
    let max_min_ratio = match exprs.get(5) {
        Some(expr) => Some(positive_number(ev, name, expr, 6, ctx)?),
        None => None,
    };
    let max_blank_ratio = match exprs.get(6) {
        Some(expr) => Some(positive_number(ev, name, expr, 7, ctx)?),
        None => None,
    };

    let mut points: Vec<(usize, f64, f64, Option<f64>)> = Vec::new();
    for (index, row) in table.rows.iter().enumerate() {
        ctx.rows.push(frame_for_index(ev, &table, row, index));
        let x = ev.eval(&exprs[2], ctx);
        let y = ev.eval(&exprs[3], ctx);
        let radius = match exprs.get(4) {
            Some(expr) => ev.eval(expr, ctx).map(|value| value.to_number().filter(|number| number.is_finite() && *number > 0.0)),
            None => Ok(None),
        };
        ctx.rows.pop();
        let (Some(x), Some(y), radius) = (coordinate(&x?), coordinate(&y?), radius?) else {
            continue;
        };
        points.push((index, x, y, radius));
    }
    if points.is_empty() {
        return Ok(TableValue::new(table.columns, Vec::new()).with_lineage_if(table.lineage).with_column_origins(table.origins));
    }

    let x_min = points.iter().map(|point| point.1).fold(f64::INFINITY, f64::min);
    let x_max = points.iter().map(|point| point.1).fold(f64::NEG_INFINITY, f64::max);
    let y_min = points.iter().map(|point| point.2).fold(f64::INFINITY, f64::min);
    let y_max = points.iter().map(|point| point.2).fold(f64::NEG_INFINITY, f64::max);
    let cells = (size as f64).sqrt().ceil().clamp(1.0, 1024.0) as usize;
    let max_radius = points.iter().filter_map(|point| point.3).fold(0.0, f64::max);
    let min_radius = max_min_ratio.filter(|_| max_radius > 0.0).map(|ratio| max_radius / ratio).unwrap_or(0.0);
    let blank_radius = max_blank_ratio.filter(|_| max_radius > 0.0).map(|ratio| max_radius / ratio).unwrap_or(0.0);
    let (width, height) = (x_max - x_min, y_max - y_min);
    // A coordinate extent that overflows to infinity still has finite endpoints: measure the
    // cell span in scaled units so a radius covers the same number of cells as the equivalent
    // non-overflowing axis instead of being ignored by an infinite extent.
    let (span_width, span_height, radius_scale) = if width.is_finite() && height.is_finite() {
        (width, height, 1.0)
    } else {
        let scale = x_min.abs().max(x_max.abs()).max(y_min.abs()).max(y_max.abs());
        if scale.is_finite() && scale > 0.0 { (x_max / scale - x_min / scale, y_max / scale - y_min / scale, scale) } else { (width, height, 1.0) }
    };

    // One bitset per grid row bounds both overlap queries and coverage insertion: a full-grid
    // radius takes `cells * words` word checks, not one membership test per covered cell.
    let words = cells.div_ceil(64);
    let mut occupied: Vec<Vec<u64>> = vec![vec![0u64; words]; cells];
    let mut overlap_work = 0usize;
    // Every point earns an allowance on top of the fixed budget, so a large input of cheap
    // queries never exhausts it; repeated wide-radius queries still do.
    let work_budget = MAX_OVERLAP_WORK.saturating_add(points.len().saturating_mul(OVERLAP_WORK_PER_POINT));
    let mut kept: Vec<Vec<Scalar>> = Vec::new();
    let mut kept_indices: Vec<usize> = Vec::new();
    for (index, x, y, radius) in &points {
        if kept.len() >= size {
            break;
        }
        let radius = radius.map(|value| value.max(min_radius)).unwrap_or(blank_radius);
        let span = cell_span(radius / radius_scale, span_width, span_height, cells).max(usize::from(radius > 0.0));
        let cell_x = grid_cell(*x, x_min, x_max, cells);
        let cell_y = grid_cell(*y, y_min, y_max, cells);
        let x_start = cell_x.saturating_sub(span);
        let x_end = cell_x.saturating_add(span).min(cells - 1);
        let y_start = cell_y.saturating_sub(span);
        let y_end = cell_y.saturating_add(span).min(cells - 1);
        let first_word = x_start / 64;
        let last_word = x_end / 64;
        let mut overlapped = false;
        'rows: for row in &occupied[y_start..=y_end] {
            for (word, bits) in row.iter().enumerate().take(last_word + 1).skip(first_word) {
                overlap_work += 1;
                if overlap_work > work_budget {
                    return Err(EvalError::new(format!("{name} overlap search exceeded its work budget")));
                }
                if *bits & bit_mask(x_start, x_end, word) != 0 {
                    overlapped = true;
                    break 'rows;
                }
            }
        }
        if overlapped {
            continue;
        }
        for row in &mut occupied[y_start..=y_end] {
            for (word, bits) in row.iter_mut().enumerate().take(last_word + 1).skip(first_word) {
                *bits |= bit_mask(x_start, x_end, word);
            }
        }
        if let Some(source) = table.rows.get(*index) {
            kept.push(source.clone());
            kept_indices.push(*index);
        }
    }
    // The sampler changes the rows, not the columns, so the input's column origins stay with the
    // result and a later filter can still map an output column back to its model column.
    let provenance: Vec<Vec<(usize, usize)>> = kept_indices.iter().map(|&index| table.row_removals(index)).collect();
    // Kept rows keep their source-axis identity too, so a later visual call resolves the aligned
    // computed column of the sampled row instead of the caller's row.
    let positioned = table.row_positions.as_ref().zip(table.row_position_axis).and_then(|(positions, axis)| {
        kept_indices.iter().map(|&index| positions.get(index).copied()).collect::<Option<Vec<_>>>().map(|projected| (projected, axis))
    });
    // Kept rows keep their unavailable computed-cell markers too: sampling must not turn a
    // placeholder into an available BLANK.
    let unavailable = crate::value::project_row_unavailable(&table.row_unavailable, &kept_indices, Some);
    let mut sampled = TableValue::new(table.columns, kept)
        .with_lineage_if(table.lineage)
        .with_column_origins(table.origins)
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_row_cleared_filters(provenance);
    if !unavailable.is_empty() {
        sampled = sampled.with_row_unavailable(unavailable);
    }
    if let Some((positions, (fingerprint, rows))) = positioned {
        sampled = sampled.with_row_positions(positions, fingerprint, rows);
    }
    Ok(sampled)
}

fn coordinate(value: &Scalar) -> Option<f64> {
    // A BLANK coordinate is missing, not the origin: plotting it at 0 would let a blank row take
    // the origin cell and displace a real point.
    if value.is_blank() {
        return None;
    }
    value.to_number().filter(|number| number.is_finite())
}

fn positive_size(ev: &Evaluator<'_>, name: &str, expr: &BoundExpr, ctx: &mut Context) -> Result<usize, EvalError> {
    let value = ev.eval(expr, ctx)?;
    let number = value.to_number().ok_or_else(|| EvalError::new(format!("{name} Size must be numeric")))?;
    if !number.is_finite() || number < 1.0 {
        return Err(EvalError::new(format!("{name} Size must be a positive number")));
    }
    // Values above this cannot produce a useful sample and would only invite huge loops.
    Ok(number.trunc().min(1_000_000.0) as usize)
}

fn positive_number(ev: &Evaluator<'_>, name: &str, expr: &BoundExpr, position: usize, ctx: &mut Context) -> Result<f64, EvalError> {
    let value = ev.eval(expr, ctx)?;
    let number = value.to_number().ok_or_else(|| EvalError::new(format!("{name} argument {position} must be numeric")))?;
    if !number.is_finite() || number <= 0.0 {
        return Err(EvalError::new(format!("{name} argument {position} must be a positive number")));
    }
    Ok(number)
}

fn grid_cell(value: f64, min: f64, max: f64, cells: usize) -> usize {
    if !value.is_finite() || !max.is_finite() || !min.is_finite() || max <= min {
        return 0;
    }
    let span = max - min;
    // Opposite finite extremes overflow the subtraction: normalize with scaled endpoints so they
    // still occupy separate cells instead of both falling back to cell zero.
    let ratio = if span.is_finite() {
        (value - min) / span
    } else {
        let scale = max.abs().max(min.abs());
        if scale.is_finite() && scale > 0.0 { ((value / scale) - (min / scale)) / ((max / scale) - (min / scale)) } else { 0.0 }
    };
    let ratio = ratio.clamp(0.0, 1.0);
    let cell = (ratio * cells as f64).floor();
    if !cell.is_finite() {
        return 0;
    }
    (cell as usize).min(cells.saturating_sub(1))
}

/// Number of neighbouring cells a point's radius covers: the radius divided by the cell size,
/// rounded up. The span itself is not capped; the caller clamps the range to the grid edges.
const MAX_OVERLAP_WORK: usize = 2_000_000;

/// Word checks each point adds to the overlap budget: zero- and small-radius points never use up
/// the fixed part, however many rows the input has.
const OVERLAP_WORK_PER_POINT: usize = 64;

/// The bit mask of inclusive columns `start..=end` inside `word`, for a row bitset.
fn bit_mask(start: usize, end: usize, word: usize) -> u64 {
    let base = word * 64;
    let low = start.saturating_sub(base);
    let high = (end - base).min(63);
    let width = high + 1 - low;
    if width >= 64 {
        u64::MAX
    } else if width == 0 {
        0
    } else {
        ((1u64 << width) - 1) << low
    }
}

fn cell_span(radius: f64, width: f64, height: f64, cells: usize) -> usize {
    let extent = width.max(height);
    if radius.is_nan() || radius <= 0.0 || !extent.is_finite() || extent <= 0.0 || cells == 0 {
        return 0;
    }
    // A positive infinite radius (including one produced by an overflowed ratio) covers the
    // whole grid instead of collapsing to zero coverage.
    if !radius.is_finite() {
        return cells;
    }
    // Compute `radius / (extent / cells)` as `(radius / extent) * cells` so a subnormal extent
    // does not underflow its cell size to zero before the radius is divided by it.
    let ratio = radius / extent;
    if !ratio.is_finite() {
        return cells;
    }
    let span = (ratio * cells as f64).ceil().max(1.0);
    if span.is_finite() { (span as usize).min(cells) } else { cells }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_blanks_order_puts_blank_strictly_below_zero() {
        // `total_order` treats BLANK as zero; RANK/ROWNUMBER must still separate the two, the way
        // `compare_window_values` does for INDEX/OFFSET/WINDOW.
        assert_eq!(compare_values(&Scalar::Blank, &Scalar::Decimal(0.0), false, BlanksOrder::Default), Ordering::Less);
        assert_eq!(compare_values(&Scalar::Decimal(0.0), &Scalar::Blank, false, BlanksOrder::Default), Ordering::Greater);
        assert_eq!(compare_values(&Scalar::Blank, &Scalar::Integer(0), true, BlanksOrder::Default), Ordering::Greater);
    }
}
