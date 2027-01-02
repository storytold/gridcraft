use super::array::{Acc, Agg, zip2, zip3};
use super::format::same_kind;
use super::special::{ev_shape, resized_sum_range, resizes_sum_range};
use super::{Area, Arg, Array, CellError, Ev, Evaluator, Expr, FnCtx, Lambda, MAX_CELLS, Pipe, RangeRef, Value, compare, err};
use std::sync::Arc;

/// What a call of a function can evaluate to, by [`Evaluator::call`]'s dispatch (see
/// [`call_gives`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallGives {
    /// A value or a LAMBDA, never a reference.
    Value,
    /// A reference, on some arguments.
    MayBeReference,
    /// Not a function: the call of a name (a LAMBDA in a defined name or a LET variable), which
    /// gives what that LAMBDA gives.
    ByName,
}

/// Whether a call of `name` (as the parser stores it: upper case, with one leading `_xlfn.`,
/// `_xlws.` or `_xlfn._xlws.` dropped, so `_xlws._xlfn.DSUM` is stored as `_XLFN.DSUM`) can evaluate
/// to a reference. The source is [`Evaluator::call`] and what it dispatches to, so a change there
/// changes this: IF, IFS, IFERROR, IFNA, CHOOSE and SWITCH give what the branch they pick gives;
/// OFFSET, INDIRECT, INDEX, XLOOKUP and TRIMRANGE make references; LET gives what its result gives,
/// and LAMBDA's body gives whatever it gives where the LAMBDA is called. The other functions it
/// handles itself give values, and so does every function in the registry
/// (`gridcraft_functions::call` returns a `Value`). A function the evaluator handles itself and
/// this list doesn't name counts as one that may. Every name [`Evaluator::call`] dispatches on is
/// listed here, which a test checks against its source.
pub fn call_gives(name: &str) -> CallGives {
    match name {
        "IF" | "IFS" | "IFERROR" | "IFNA" | "CHOOSE" | "SWITCH" | "OFFSET" | "INDIRECT" | "INDEX" | "XLOOKUP" | "TRIMRANGE" | "LET" | "LAMBDA" => {
            CallGives::MayBeReference
        }
        "ROW" | "COLUMN" | "ROWS" | "COLUMNS" | "AREAS" | "ISREF" | "ISFORMULA" | "FORMULATEXT" | "SHEET" | "SHEETS" | "CELL" | "GETPIVOTDATA"
        | "SUBTOTAL" | "AGGREGATE" | "TEXT" | "ISOMITTED" | "MAP" | "REDUCE" | "SCAN" | "BYROW" | "BYCOL" | "MAKEARRAY" | "GROUPBY" | "PIVOTBY"
        | "NOW" | "TODAY" | "RAND" | "RANDBETWEEN" | "RANDARRAY" => CallGives::Value,
        _ if super::special::is_special(name) => CallGives::MayBeReference,
        _ if gridcraft_functions::lookup(name).is_some() => CallGives::Value,
        _ => CallGives::ByName,
    }
}

/// Whether argument `i` of a criteria aggregate can be read lazily by the function (only at cells
/// that pass earlier criteria): the target range of `SUMIF`/`AVERAGEIF` (when given) and `*IFS`,
/// plus the second and later criteria ranges of `*IFS` and `COUNTIFS`.
fn is_lazy_criteria_arg(name: &str, argc: usize, i: usize) -> bool {
    match name {
        "SUMIF" | "AVERAGEIF" => argc == 3 && i == 2,
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => i == 0 || (i >= 3 && i % 2 == 1),
        "COUNTIFS" => i >= 2 && i.is_multiple_of(2),
        _ => false,
    }
}

/// Whether argument `i` of a criteria aggregate that has lazy ranges is an eager criteria range or
/// criterion reference retained so spill-epoch retries and empty-mask spill resolution can refresh
/// it.
fn is_refreshable_criteria_arg(name: &str, argc: usize, i: usize) -> bool {
    match name {
        "SUMIF" | "AVERAGEIF" => argc == 3 && (i == 0 || i == 1),
        "COUNTIFS" => argc >= 4 && (i == 0 || i % 2 == 1),
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => i == 1 || (i >= 2 && i.is_multiple_of(2)),
        _ => false,
    }
}

/// Whether `expr` is a literal constant whose value cannot change after a spill.
fn is_literal_expr(expr: &Expr) -> bool {
    matches!(expr, Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Missing)
}

/// Records an eager criteria range or criterion argument so spill-epoch retries and blank-spill
/// resolution can refresh it.
fn record_refreshable_criteria_arg<'a>(
    i: usize,
    expr: &'a Expr,
    ev: &Ev,
    refresh_ranges: &mut Vec<Option<Area>>,
    refresh_exprs: &mut Vec<Option<&'a Expr>>,
) {
    let single_area = match ev {
        Ev::R(areas) => match areas.as_slice() {
            [area] => Some(*area),
            _ => None,
        },
        _ => None,
    };
    if let Some(area) = single_area {
        if refresh_ranges.len() <= i {
            refresh_ranges.resize(i + 1, None);
        }
        if let Some(slot) = refresh_ranges.get_mut(i) {
            *slot = Some(area);
        }
    }
    if !(is_literal_expr(expr) || (matches!(expr, Expr::Ref(_)) && single_area.is_some())) {
        if refresh_exprs.len() <= i {
            refresh_exprs.resize(i + 1, None);
        }
        if let Some(slot) = refresh_exprs.get_mut(i) {
            *slot = Some(expr);
        }
    }
}

impl<'h> Evaluator<'h> {
    /// `IF` with an array condition: element-wise.
    pub(super) fn if_elementwise(&mut self, arr: &Array, args: &[Expr]) -> Ev {
        let t = self.arg_val(args, 1).unwrap_or(Value::Bool(true));
        let f = if args.len() > 2 { self.arg_val(args, 2).unwrap_or(Value::Bool(false)) } else { Value::Bool(false) };
        Ev::V(zip3(arr, &t, &f, |c, t, f| match c.to_bool() {
            Ok(true) => t.clone(),
            Ok(false) => f.clone(),
            Err(e) => Value::Error(e),
        }))
    }

    pub(super) fn call(&mut self, name: &str, args: &[Expr]) -> Ev {
        match name {
            "IF" => self.if_call(args),
            "IFS" => {
                if args.len() < 2 || !args.len().is_multiple_of(2) {
                    return err(CellError::Value);
                }
                for pair in args.chunks(2) {
                    let [c, v] = pair else { break };
                    let cv = self.value(c);
                    match cv.scalar().to_bool() {
                        Ok(true) => return self.eval(v),
                        Ok(false) => {}
                        Err(e) => return err(e),
                    }
                }
                err(CellError::NA)
            }
            "IFERROR" | "IFNA" => self.if_error_call(name, args),
            "CHOOSE" => self.choose_call(args),
            "SWITCH" => self.switch_call(args),
            "ROW" | "COLUMN" => self.row_column_call(name, args),
            "ROWS" | "COLUMNS" => {
                if args.len() != 1 {
                    return err(CellError::Value);
                }
                let is_rows = name == "ROWS";
                match self.eval(&args[0]) {
                    Ev::R(a) => match a.as_slice() {
                        [a] => Ev::V(Value::number(if is_rows { a.range.height() } else { a.range.width() } as f64)),
                        _ => err(CellError::Ref),
                    },
                    Ev::V(Value::Array(arr)) => Ev::V(Value::number(if is_rows { arr.rows } else { arr.cols } as f64)),
                    Ev::V(Value::Error(e)) => err(e),
                    Ev::V(_) => Ev::V(Value::Number(1.0)),
                    Ev::L(_) => err(CellError::Value),
                }
            }
            "AREAS" => match args.first().map(|a| self.eval(a)) {
                Some(Ev::R(a)) => Ev::V(Value::number(a.len() as f64)),
                Some(Ev::V(Value::Error(e))) => err(e),
                _ => err(CellError::Value),
            },
            "ISREF" => Ev::V(Value::Bool(matches!(args.first().map(|a| self.eval(a)), Some(Ev::R(_))))),
            "ISFORMULA" | "FORMULATEXT" => {
                let Some(Ev::R(a)) = args.first().map(|a| self.eval(a)) else { return err(CellError::NA) };
                let Some(a) = a.first() else { return err(CellError::NA) };
                let wb = self.host.workbook();
                let f = wb.sheet(a.sheet).and_then(|s| s.cell(a.range.start)).and_then(|c| c.formula.clone());
                // A formula formatted Hidden on a protected sheet stays hidden from FORMULATEXT too.
                let hidden = wb.sheet(a.sheet).is_some_and(|s| s.is_protected() && wb.styles.get(s.style_id(a.range.start)).protection.hidden);
                if name == "ISFORMULA" {
                    Ev::V(Value::Bool(f.is_some()))
                } else {
                    match f {
                        Some(f) if !hidden => Ev::V(Value::text(format!("={}", f.text))),
                        _ => err(CellError::NA),
                    }
                }
            }
            "SHEET" | "SHEETS" => self.sheet_call(name, args),
            "OFFSET" => self.offset(args),
            "INDIRECT" => self.indirect(args),
            "INDEX" => self.index(args),
            "XLOOKUP" => self.xlookup(args),
            "CELL" => self.cell_info(args),
            "TRIMRANGE" => self.trimrange(args),
            "GETPIVOTDATA" => self.getpivotdata(args),
            "SUBTOTAL" | "AGGREGATE" => self.subtotal(name, args),
            "TEXT" => {
                if args.len() != 2 {
                    return err(CellError::Value);
                }
                let v = self.arg_val(args, 0).unwrap_or_default();
                let f = self.arg_val(args, 1).unwrap_or_default();
                let sys = self.host.workbook().date_system;
                let one = |v: &Value, f: &Value| -> Value {
                    if let Value::Error(e) = v {
                        return Value::Error(*e);
                    }
                    let code = match f.to_text() {
                        Ok(c) => c,
                        Err(e) => return Value::Error(e),
                    };
                    match gridcraft_numfmt::text_function(v, &code, sys) {
                        Ok(s) => Value::text(s),
                        Err(e) => Value::Error(e),
                    }
                };
                Ev::V(zip2(&v, &f, one))
            }
            "LET" => self.let_(args),
            "LAMBDA" => {
                if args.is_empty() {
                    return err(CellError::Value);
                }
                let mut params = Vec::new();
                for p in &args[..args.len() - 1] {
                    match p {
                        Expr::Name(n) => params.push(n.trim_start_matches('[').trim_end_matches(']').to_string()),
                        _ => return err(CellError::Value),
                    }
                }
                let Some(body) = args.last() else { return err(CellError::Value) };
                Ev::L(Arc::new(Lambda { params, body: body.clone(), env: self.env.clone() }))
            }
            "ISOMITTED" => {
                let r = matches!(args.first(), Some(Expr::Name(n)) if matches!(self.binding(n), Some(Ev::V(Value::Empty))));
                Ev::V(Value::Bool(r))
            }
            "MAP" | "REDUCE" | "SCAN" | "BYROW" | "BYCOL" | "MAKEARRAY" => self.higher_order(name, args),
            "GROUPBY" | "PIVOTBY" => {
                // The aggregation may be a function given by name (`SUM`): pass it as its name.
                let i = if name == "GROUPBY" { 2 } else { 3 };
                match args.get(i).and_then(|a| self.function_by_name(a)) {
                    Some(f) => {
                        let mut args = args.to_vec();
                        if let Some(a) = args.get_mut(i) {
                            *a = Expr::Text(f.into());
                        }
                        self.builtin(name, &args)
                    }
                    None => self.builtin(name, args),
                }
            }
            "NOW" | "TODAY" | "RAND" | "RANDBETWEEN" | "RANDARRAY" => {
                self.host.note_volatile();
                self.builtin(name, args)
            }
            _ => self.builtin(name, args),
        }
    }

    fn if_call(&mut self, args: &[Expr]) -> Ev {
        if args.is_empty() || args.len() > 3 {
            return err(CellError::Value);
        }
        let condition = self.arg_val(args, 0).unwrap_or_default();
        if let Value::Array(array) = &condition {
            let when_true = self.arg_val(args, 1).unwrap_or(Value::Bool(true));
            let when_false = if args.len() > 2 { self.arg_val(args, 2).unwrap_or(Value::Bool(false)) } else { Value::Bool(false) };
            return Ev::V(zip3(array, &when_true, &when_false, |condition, when_true, when_false| match condition.to_bool() {
                Ok(true) => when_true.clone(),
                Ok(false) => when_false.clone(),
                Err(error) => Value::Error(error),
            }));
        }
        match condition.to_bool() {
            Ok(true) => match args.get(1) {
                Some(Expr::Missing) => Ev::V(Value::Number(0.0)),
                Some(expression) => self.eval(expression),
                None => Ev::V(Value::Bool(true)),
            },
            Ok(false) => match args.get(2) {
                Some(Expr::Missing) => Ev::V(Value::Number(0.0)),
                Some(expression) => self.eval(expression),
                None => Ev::V(Value::Bool(false)),
            },
            Err(error) => err(error),
        }
    }

    fn if_error_call(&mut self, name: &str, args: &[Expr]) -> Ev {
        if args.len() != 2 {
            return err(CellError::Value);
        }
        let value = self.arg_ev(args, 0).unwrap_or(Ev::V(Value::Empty));
        let na_only = name == "IFNA";
        let catches = |error: CellError| !na_only || error == CellError::NA;
        match &value {
            Ev::V(Value::Error(error)) if catches(*error) => self.eval(&args[1]),
            Ev::V(Value::Array(array)) if array.data.iter().any(|item| item.as_error().is_some_and(catches)) => {
                let alternate = self.arg_val(args, 1).unwrap_or_default();
                let data =
                    array.data.iter().map(|item| if item.as_error().is_some_and(catches) { alternate.scalar() } else { item.clone() }).collect();
                Ev::V(Array::new(array.rows, array.cols, data).map(Value::from).unwrap_or(Value::Error(CellError::Value)))
            }
            Ev::R(_) => self.if_error_reference(value.clone(), args, catches),
            _ => value,
        }
    }

    fn if_error_reference(&mut self, value: Ev, args: &[Expr], catches: impl Fn(CellError) -> bool + Copy) -> Ev {
        match self.deref(value.clone()) {
            Value::Error(error) if catches(error) => self.eval(&args[1]),
            Value::Array(ref array) if array.data.iter().any(|item| item.as_error().is_some_and(catches)) => {
                let alternate = self.arg_val(args, 1).unwrap_or_default();
                let data =
                    array.data.iter().map(|item| if item.as_error().is_some_and(catches) { alternate.scalar() } else { item.clone() }).collect();
                Ev::V(Array::new(array.rows, array.cols, data).map(Value::from).unwrap_or(Value::Error(CellError::Value)))
            }
            _ => value,
        }
    }

    fn choose_call(&mut self, args: &[Expr]) -> Ev {
        if args.len() < 2 {
            return err(CellError::Value);
        }
        let index = self.value(&args[0]);
        if let Value::Array(_) = index {
            let Some(spec) = gridcraft_functions::lookup("CHOOSE") else { return err(CellError::Name) };
            let mut evaluated = vec![Arg::val(index)];
            for argument in &args[1..] {
                evaluated.push(Arg::val(self.value(argument)));
            }
            let mut context =
                FnCtx { ev: self, criteria: None, lambda: None, lazy_ranges: Vec::new(), refresh_ranges: Vec::new(), refresh_exprs: Vec::new() };
            return gridcraft_functions::call(spec, &evaluated, &mut context).pipe(Ev::V);
        }
        let index = match index.to_number() {
            Ok(number) => number.trunc() as i64,
            Err(error) => return err(error),
        };
        if index < 1 || index as usize >= args.len() {
            return err(CellError::Value);
        }
        self.eval(&args[index as usize])
    }

    fn switch_call(&mut self, args: &[Expr]) -> Ev {
        if args.len() < 3 {
            return err(CellError::Value);
        }
        let value = self.arg_val(args, 0).unwrap_or_default().scalar();
        if let Value::Error(error) = value {
            return err(error);
        }
        let choices = &args[1..];
        for pair in choices.as_chunks::<2>().0 {
            let (candidate, result) = (&pair[0], &pair[1]);
            let candidate = self.value(candidate).scalar();
            if !candidate.is_error() && compare(&value, &candidate) == std::cmp::Ordering::Equal && same_kind(&value, &candidate) {
                return self.eval(result);
            }
        }
        if let Some(default) = choices.get(choices.len().saturating_sub(1)).filter(|_| choices.len() % 2 == 1) {
            self.eval(default)
        } else {
            err(CellError::NA)
        }
    }

    fn row_column_call(&mut self, name: &str, args: &[Expr]) -> Ev {
        let is_row = name == "ROW";
        if args.is_empty() || matches!(args.first(), Some(Expr::Missing)) {
            return Ev::V(Value::number(if is_row { self.at.row + 1 } else { self.at.col + 1 } as f64));
        }
        let areas = match self.eval(&args[0]) {
            Ev::R(areas) => areas,
            Ev::V(Value::Error(error)) => return err(error),
            _ => return err(CellError::Value),
        };
        let Some(area) = areas.first() else { return err(CellError::Ref) };
        let range = self.trim_lines(area);
        if is_row {
            let values: Vec<Value> = (range.start.row..=range.end.row).map(|row| Value::number(row as f64 + 1.0)).collect();
            if values.len() == 1 { Ev::V(values.into_iter().next().unwrap_or_default()) } else { Ev::V(Array::column(values).into()) }
        } else {
            let values: Vec<Value> = (range.start.col..=range.end.col).map(|col| Value::number(col as f64 + 1.0)).collect();
            if values.len() == 1 { Ev::V(values.into_iter().next().unwrap_or_default()) } else { Ev::V(Array::row(values).into()) }
        }
    }

    fn sheet_call(&mut self, name: &str, args: &[Expr]) -> Ev {
        let is_sheet = name == "SHEET";
        if args.is_empty() {
            let count = if is_sheet { self.sheet + 1 } else { self.host.workbook().sheets.len() };
            return Ev::V(Value::number(count as f64));
        }
        match self.eval(&args[0]) {
            Ev::R(areas) if is_sheet => areas.first().map_or(err(CellError::Ref), |area| Ev::V(Value::number(area.sheet as f64 + 1.0))),
            Ev::R(areas) => {
                let mut sheets: Vec<usize> = areas.iter().map(|area| area.sheet).collect();
                sheets.dedup();
                Ev::V(Value::number(sheets.len() as f64))
            }
            Ev::V(Value::Text(name)) if is_sheet => {
                self.host.workbook().sheet_index(&name).map_or(err(CellError::NA), |index| Ev::V(Value::number(index as f64 + 1.0)))
            }
            _ => err(CellError::NA),
        }
    }

    pub(super) fn builtin(&mut self, name: &str, args: &[Expr]) -> Ev {
        let Some(spec) = gridcraft_functions::lookup(name) else {
            // A defined name holding a LAMBDA, or a LET-bound lambda. `Walk::collect` in
            // `eval/special.rs` follows such a call as a name lookup by the same rule.
            let missing = if self.track_unavailable { CellError::UnavailableFunction } else { CellError::Name };
            return match self.name_or_error(name, missing) {
                Ev::L(l) => self.apply_lambda(&l, args),
                Ev::V(Value::Error(x)) => err(x),
                _ => err(CellError::Name),
            };
        };
        if args.len() < spec.min_args || args.len() > spec.max_args {
            return err(CellError::Value);
        }
        if let Some(kind) = Agg::of(spec.name) {
            return self.aggregate(kind, args);
        }
        let mut evaluated = Vec::with_capacity(args.len());
        // SUMIF/AVERAGEIF: the size of the criteria range (argument 1), which the sum range takes.
        let mut criteria_shape = None;
        // Database functions: the criteria range (argument 2), whose formulas are computed criteria.
        let mut criteria = None;
        // GROUPBY/PIVOTBY: the LAMBDA given as their function.
        let mut lambda = None;
        // Criteria aggregates: single-area range arguments read lazily so unmatched cells are skipped.
        let mut lazy_ranges: Vec<Option<(usize, RangeRef)>> = Vec::new();
        // Single-area eager first criteria range or criterion references retained so spill-epoch retries can refresh them.
        let mut refresh_ranges: Vec<Option<Area>> = Vec::new();
        // Non-literal, non-bare-ref eager criteria expressions retained so spill-epoch retries can re-evaluate them.
        let mut refresh_exprs: Vec<Option<&Expr>> = Vec::new();
        // `spill_epoch` observed right after each argument finished evaluating so earlier snapshots
        // are refreshed if a later argument triggered a spill.
        let mut arg_epochs: Vec<u64> = Vec::with_capacity(args.len());
        let lambda_at = match name {
            "GROUPBY" => Some(2),
            "PIVOTBY" => Some(3),
            _ => None,
        };
        for (i, a) in args.iter().enumerate() {
            let before_epoch = self.host.spill_epoch();
            let mut ev = self.eval(a);
            if lambda_at == Some(i)
                && let Ev::L(l) = &ev
            {
                lambda = Some(l.clone());
                ev = Ev::V(Value::Empty);
            }
            if spec.category == gridcraft_functions::Category::Database
                && i == 2
                && let Ev::R(areas) = &ev
                && let [area] = areas.as_slice()
            {
                criteria = Some(*area);
            }
            if resizes_sum_range(name, args.len()) {
                if i == 0 {
                    criteria_shape = ev_shape(&ev);
                } else if i == 2
                    && let (Some((h, w)), Ev::R(areas)) = (criteria_shape, &ev)
                    && let [area] = areas.as_slice()
                {
                    ev = Ev::R(vec![Area { sheet: area.sheet, range: resized_sum_range(area.range, h, w) }]);
                }
            }
            if is_lazy_criteria_arg(spec.name, args.len(), i)
                && let Ev::R(areas) = &ev
                && let [area] = areas.as_slice()
            {
                let Some(arg) = self.defer_lazy_criteria_arg(i, area, &mut lazy_ranges) else {
                    return err(CellError::Calc);
                };
                evaluated.push(arg);
                arg_epochs.push(self.host.spill_epoch());
                continue;
            }
            if is_refreshable_criteria_arg(spec.name, args.len(), i) {
                record_refreshable_criteria_arg(i, a, &ev, &mut refresh_ranges, &mut refresh_exprs);
            }
            let from_ref = matches!(ev, Ev::R(_));
            let single_cell_ref =
                matches!(a, Expr::Ref(_)) && matches!(&ev, Ev::R(areas) if matches!(areas.as_slice(), [area] if area.range.is_single()));
            let value = self.deref_builtin_arg(ev);
            // Only an argument left out (`f(a,,b)`) is omitted; one that computes a blank is given.
            let blank_value = !from_ref && value == Value::Empty && lambda_at != Some(i) && !matches!(a, Expr::Missing);
            evaluated.push(Arg { value, from_ref, blank_value });
            // Multi-cell ranges and compound expressions may have read an earlier cell before a
            // later cell/subexpression spilled, so record `before_epoch` for them; a bare
            // single-cell ref's result is already final at `after_epoch`.
            arg_epochs.push(if single_cell_ref { self.host.spill_epoch() } else { before_epoch });
        }
        // The function may go through every value it is given (a SUM inside each call of a
        // LAMBDA over a large array): the values count against the cell's work.
        let values = evaluated.iter().enumerate().fold(0u64, |n, (i, a)| {
            let count = if let Some((_, range)) = lazy_ranges.get(i).and_then(|r| *r) {
                u64::from(range.height()) * u64::from(range.width())
            } else if let Value::Array(x) = &a.value {
                x.data.len() as u64
            } else {
                1
            };
            n.saturating_add(count)
        });
        if !self.spend(values) {
            return err(CellError::Calc);
        }
        if !lazy_ranges.is_empty() && self.host.is_suspended() {
            return err(CellError::Calc);
        }
        let database = criteria.is_some();
        let has_lazy = !lazy_ranges.is_empty();
        if has_lazy && !self.refresh_stale_criteria_args(&mut evaluated, &mut arg_epochs, &mut refresh_ranges, &refresh_exprs) {
            return err(CellError::Calc);
        }
        let mut ctx = FnCtx { ev: self, criteria, lambda, lazy_ranges, refresh_ranges, refresh_exprs };
        let v = gridcraft_functions::call(spec, &evaluated, &mut ctx);
        // A computed criterion or lazy criteria-aggregate probe that ran out of work must stop
        // with `#CALC!` instead of returning a partial result.
        if (database || has_lazy) && self.exhausted {
            return err(CellError::Calc);
        }
        Ev::V(v)
    }

    /// Refreshes eager criteria arguments whose snapshot was taken before a later argument (or an
    /// earlier part of the same range/expression) triggered a spill, looping until `spill_epoch`
    /// settles. Returns `false` if the work budget was exhausted or the host suspended.
    fn refresh_stale_criteria_args(
        &mut self,
        evaluated: &mut [Arg],
        arg_epochs: &mut [u64],
        refresh_ranges: &mut Vec<Option<Area>>,
        refresh_exprs: &[Option<&Expr>],
    ) -> bool {
        if self.host.is_suspended() || self.exhausted {
            return false;
        }
        let mut cur_epoch = self.host.spill_epoch();
        while arg_epochs.iter().enumerate().any(|(i, &ep)| {
            ep < cur_epoch && (refresh_exprs.get(i).is_some_and(Option::is_some) || refresh_ranges.get(i).is_some_and(Option::is_some))
        }) {
            if !self.spend(1) {
                return false;
            }
            for i in 0..evaluated.len() {
                if arg_epochs.get(i).copied().unwrap_or(cur_epoch) >= cur_epoch {
                    continue;
                }
                let before = self.host.spill_epoch();
                if let Some(Some(expr)) = refresh_exprs.get(i) {
                    let ev = self.eval(expr);
                    let single_area = match &ev {
                        Ev::R(areas) => match areas.as_slice() {
                            [area] => Some(*area),
                            _ => None,
                        },
                        _ => None,
                    };
                    if single_area.is_some() && refresh_ranges.len() <= i {
                        refresh_ranges.resize(i + 1, None);
                    }
                    if let Some(slot) = refresh_ranges.get_mut(i) {
                        *slot = single_area;
                    }
                    let from_ref = matches!(ev, Ev::R(_));
                    let val = self.deref_builtin_arg(ev);
                    if self.exhausted || self.host.is_suspended() {
                        return false;
                    }
                    if let Some(slot) = evaluated.get_mut(i) {
                        slot.from_ref = from_ref;
                        slot.value = val;
                        slot.blank_value = !from_ref && slot.value == Value::Empty && !matches!(expr, Expr::Missing);
                    }
                    if let Some(ep) = arg_epochs.get_mut(i) {
                        *ep = before;
                    }
                } else if let Some(Some(area)) = refresh_ranges.get(i) {
                    let val = self.area_value(area);
                    if self.exhausted || self.host.is_suspended() {
                        return false;
                    }
                    if let Some(slot) = evaluated.get_mut(i) {
                        slot.value = val;
                    }
                    if let Some(ep) = arg_epochs.get_mut(i) {
                        *ep = if area.range.is_single() { self.host.spill_epoch() } else { before };
                    }
                }
            }
            cur_epoch = self.host.spill_epoch();
        }
        true
    }

    /// Defers a single-area criteria-aggregate range argument so unmatched cells are not read.
    /// Returns `None` if spending the range's cell count exhausts the work budget.
    fn defer_lazy_criteria_arg(&mut self, i: usize, area: &Area, lazy_ranges: &mut Vec<Option<(usize, RangeRef)>>) -> Option<Arg> {
        let range = if area.range.is_single() { area.range } else { self.read_range(area) };
        let cells = u64::from(range.height()) * u64::from(range.width());
        if !area.range.is_single() && cells > MAX_CELLS {
            return Some(Arg { value: Value::Error(CellError::Num), from_ref: true, blank_value: false });
        }
        if !area.range.is_single() && !self.spend(cells) {
            return None;
        }
        if lazy_ranges.len() <= i {
            lazy_ranges.resize(i + 1, None);
        }
        if let Some(slot) = lazy_ranges.get_mut(i) {
            *slot = Some((area.sheet, range));
        }
        Some(Arg { value: Value::Empty, from_ref: true, blank_value: false })
    }

    /// Dereferences an evaluated builtin argument, flattening multi-area references into a row.
    pub(super) fn deref_builtin_arg(&mut self, ev: Ev) -> Value {
        match ev {
            Ev::R(areas) if areas.len() > 1 => {
                // Multi-area references (unions): flatten into one row for aggregates.
                let mut vals = Vec::new();
                for ar in &areas {
                    match self.area_value(ar) {
                        Value::Array(a) => vals.extend(a.data.iter().cloned()),
                        v => vals.push(v),
                    }
                }
                Value::from(Array::row(vals))
            }
            ev => self.deref(ev),
        }
    }

    /// Performs aggregation operations without copying its ranges: blocks are folded over the stored
    /// cells, so no array is built and there is no `MAX_CELLS` limit. Arguments are evaluated and read one
    /// after another, as the array path does, so volatile formulas (like `RAND`) see the same order.
    /// Only `SUM`, `COUNT` and `AVG` are supported currently.
    fn aggregate(&mut self, kind: Agg, args: &[Expr]) -> Ev {
        let mut acc = Acc::default();
        let mut first_error = None;
        for a in args {
            let ev = self.eval(a);
            let steps = match ev {
                Ev::R(areas) => areas.iter().map(|area| self.aggregate_area(kind, area, &mut acc)).collect(),
                ev => {
                    let value = self.deref(ev);
                    vec![self.aggregate_value(kind, value, false, &mut acc)]
                }
            };
            if first_error.is_none() {
                first_error = steps.into_iter().find_map(Result::err);
            }
        }
        first_error.unwrap_or_else(|| Ev::V(acc.finish(kind)))
    }

    /// Adds one area to `acc`; `Err` is the result the function ends with.
    fn aggregate_area(&mut self, kind: Agg, a: &Area, acc: &mut Acc) -> Result<(), Ev> {
        if !a.range.is_single() {
            // COUNT never reads the sum, so it may reuse every block's remembered count.
            // SUM and AVERAGE must walk so SUM can snap only its last addition (the remembered
            // block sum does not keep that last add).
            if kind == Agg::Count
                && let Some((_sum, count)) = self.host.range_sum(a.sheet, a.range)
            {
                acc.add_range_sum(0.0, count);
                return Ok(());
            }
            // Folded without building an array, but still walked: the part inside the used
            // range counts against the cell's work.
            let r = self.read_range(a);
            if !self.spend(u64::from(r.height()) * u64::from(r.width())) {
                return Err(err(CellError::Calc));
            }
            let mut error = None;
            let walked = self.host.visit_range(a.sheet, a.range, &mut |v| match acc.add_cell(kind, v) {
                Ok(()) => true,
                Err(e) => {
                    error = Some(e);
                    false
                }
            });
            if walked {
                return error.map_or(Ok(()), |e| Err(err(e)));
            }
        }
        let value = self.area_value(a);
        self.aggregate_value(kind, value, true, acc)
    }

    /// Adds one argument's value with `SUM`'s numbers and a call to `COUNT`, so coercion and error
    /// rules stay in one place (`AVERAGE` of an argument is its `SUM` over its `COUNT`). The numbers
    /// are added one by one so `SUM` can snap only its last addition.
    fn aggregate_value(&mut self, kind: Agg, value: Value, from_ref: bool, acc: &mut Acc) -> Result<(), Ev> {
        if !from_ref && !self.spend_on(&value) {
            return Err(err(CellError::Calc));
        }
        let Some(count) = gridcraft_functions::lookup("COUNT") else {
            return Err(err(CellError::Name));
        };
        let args = [Arg { value, from_ref, blank_value: false }];
        if kind != Agg::Count {
            match gridcraft_functions::numbers(&args) {
                Ok(ns) => ns.into_iter().for_each(|n| acc.add(n)),
                Err(e) => return Err(err(e)),
            }
        }
        if kind != Agg::Sum {
            match gridcraft_functions::call(
                count,
                &args,
                &mut FnCtx { ev: self, criteria: None, lambda: None, lazy_ranges: Vec::new(), refresh_ranges: Vec::new(), refresh_exprs: Vec::new() },
            ) {
                Value::Number(n) => acc.count = acc.count.saturating_add(n as u64),
                other => return Err(Ev::V(other)),
            }
        }
        Ok(())
    }

    /// A worksheet function given by name where a function is expected (`BYROW(A1:C3,SUM)`,
    /// `GROUPBY(A2:A9,B2:B9,SUM)`): its name, unless a LET/LAMBDA variable or a defined name has
    /// that name.
    pub(super) fn function_by_name(&self, e: &Expr) -> Option<String> {
        let Expr::Name(n) = e else { return None };
        if self.binding(n).is_some() || self.host.workbook().name(n, self.sheet).is_some() {
            return None;
        }
        let u = n.to_ascii_uppercase();
        gridcraft_functions::lookup(&u).map(|_| u)
    }
}

#[cfg(test)]
mod tests {
    use super::{CallGives, call_gives};

    /// The quoted upper-case words (function names) in `text`.
    fn quoted_names(text: &str) -> Vec<&str> {
        text.split('"')
            .skip(1)
            .step_by(2)
            .filter(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '.' || c == '_'))
            .collect()
    }

    /// The text of `source` from `start` to the first `end` after it.
    fn between<'s>(source: &'s str, start: &str, end: &str) -> &'s str {
        let from = source.find(start).unwrap_or_else(|| panic!("`{start}` not found")) + start.len();
        let to = source[from..].find(end).unwrap_or_else(|| panic!("`{end}` not found after `{start}`"));
        &source[from..from + to]
    }

    #[test]
    fn call_gives_names_every_function_the_evaluator_dispatches_on() {
        // `call_gives` is read where a name's definition is judged by its tree: a function the
        // evaluator handles itself that `call_gives` doesn't list falls to a default, which must
        // not be what a new arm gives. So every name `Evaluator::call` matches is in one of
        // `call_gives`'s explicit lists, read from the source of both, and every special function
        // is a function to `call_gives`.
        let source = include_str!("call.rs");
        let dispatch = between(source, "pub(super) fn call(&mut self, name: &str, args: &[Expr]) -> Ev {", "\n        }\n");
        let arms: Vec<&str> = dispatch
            .lines()
            .filter(|line| line.starts_with("            \"") || line.starts_with("            | \""))
            .flat_map(|line| quoted_names(line.split("=>").next().unwrap_or(line)))
            .collect();
        for expected in ["IF", "INDIRECT", "XLOOKUP", "GROUPBY", "RANDARRAY"] {
            assert!(arms.contains(&expected), "the scan of the dispatch finds {expected}: {arms:?}");
        }
        let listed = quoted_names(between(source, "pub fn call_gives(name: &str) -> CallGives {", "_ if super::special::is_special"));
        for name in &arms {
            assert!(listed.contains(name), "{name} is dispatched by `Evaluator::call` but not listed in `call_gives`");
        }
        let special = include_str!("special.rs");
        let is_special = quoted_names(between(special, "pub(super) fn is_special(n: &str) -> bool {", "\n}\n"));
        assert!(is_special.contains(&"LAMBDA"), "the scan of `is_special` finds LAMBDA: {is_special:?}");
        for name in is_special.iter().chain(crate::SPECIAL_FUNCTIONS) {
            assert_ne!(call_gives(name), CallGives::ByName, "{name}");
        }
    }
}
