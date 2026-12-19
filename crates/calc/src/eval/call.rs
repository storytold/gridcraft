use super::array::{Acc, Agg, broadcast_len, zip2, zip3};
use super::format::same_kind;
use super::special::{ev_shape, resized_sum_range, resizes_sum_range};
use super::{Area, Arg, Array, CellError, Ev, Evaluator, Expr, FnCtx, Lambda, MAX_CELLS, Pipe, Value, compare, err};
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
            let mut context = FnCtx { ev: self, criteria: None, lambda: None };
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
        let (pairs, rem) = args[1..].as_chunks::<2>();
        let default = rem.first();
        let value = self.arg_val(args, 0).unwrap_or_default();
        if matches!(value, Value::Array(_)) {
            return self.switch_lifted(value, None, pairs, default);
        }
        if let Value::Error(error) = value {
            return err(error);
        }
        for (i, [candidate_expr, result_expr]) in pairs.iter().enumerate() {
            let candidate = self.value(candidate_expr);
            if matches!(candidate, Value::Array(_)) {
                return self.switch_lifted(value, Some(candidate), &pairs[i..], default);
            }
            if switch_matches(&value, &candidate) {
                return self.eval(result_expr);
            }
        }
        match default {
            Some(default_expr) => self.eval(default_expr),
            None => err(CellError::NA),
        }
    }

    /// `SWITCH` once its expression or a reached match value is an array: streams each
    /// match/result pair directly into the output array so 2D branch arrays are dropped as soon as
    /// they are applied, rather than retaining every branch in memory at once.
    fn switch_lifted(&mut self, value: Value, mut first_candidate: Option<Value>, pairs: &[[Expr; 2]], default: Option<&Expr>) -> Ev {
        if !self.spend(value_work_units(&value)) {
            return err(CellError::Calc);
        }
        let Some(mut grid) = SwitchGrid::new(&value) else { return err(CellError::Num) };
        for [candidate_expr, result_expr] in pairs {
            let candidate = match first_candidate.take() {
                Some(candidate) => candidate,
                None => self.value(candidate_expr),
            };
            if !self.spend(value_work_units(&candidate)) {
                return err(CellError::Calc);
            }
            let result = self.value(result_expr);
            if !self.spend(value_work_units(&result)) {
                return err(CellError::Calc);
            }
            let (cr, cc) = value_dims(&candidate);
            let (rr, rc) = value_dims(&result);
            let new_shape = (grid.rows.max(cr).max(rr), grid.cols.max(cc).max(rc));
            if let Err(error) = self.grow_switch_grid(&mut grid, new_shape, &value) {
                return err(error);
            }
            grid.apply_pair(&value, &candidate, &result);
            if !grid.retain_pair(candidate, result) {
                return err(CellError::Calc);
            }
        }
        let default_val = match default {
            Some(expr) => {
                let val = self.value(expr);
                if !self.spend(value_work_units(&val)) {
                    return err(CellError::Calc);
                }
                let (dr, dc) = value_dims(&val);
                let new_shape = (grid.rows.max(dr), grid.cols.max(dc));
                if let Err(error) = self.grow_switch_grid(&mut grid, new_shape, &value) {
                    return err(error);
                }
                Some(val)
            }
            None => None,
        };
        if !self.spend(grid.out.len() as u64) {
            return err(CellError::Calc);
        }
        Ev::V(Value::from(grid.finish(default_val.as_ref())))
    }

    fn grow_switch_grid(&mut self, grid: &mut SwitchGrid, (new_rows, new_cols): (usize, usize), value: &Value) -> Result<(), CellError> {
        let Some(new_n) = broadcast_len(new_rows, new_cols) else { return Err(CellError::Num) };
        if !self.spend(new_n as u64) {
            return Err(CellError::Calc);
        }
        if (new_rows, new_cols) == (grid.rows, grid.cols) {
            return Ok(());
        }
        if !self.spend(new_n as u64) {
            return Err(CellError::Calc);
        }
        grid.expand(new_rows, new_cols, new_n, value, |units| self.spend(units))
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
        let lambda_at = match name {
            "GROUPBY" => Some(2),
            "PIVOTBY" => Some(3),
            _ => None,
        };
        for (i, a) in args.iter().enumerate() {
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
            let from_ref = matches!(ev, Ev::R(_));
            let value = match ev {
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
            };
            // Only an argument left out (`f(a,,b)`) is omitted; one that computes a blank is given.
            let blank_value = !from_ref && value == Value::Empty && lambda_at != Some(i) && !matches!(a, Expr::Missing);
            evaluated.push(Arg { value, from_ref, blank_value });
        }
        // The function may go through every value it is given (a SUM inside each call of a
        // LAMBDA over a large array): the values count against the cell's work.
        let values = evaluated.iter().fold(0u64, |n, a| n.saturating_add(if let Value::Array(x) = &a.value { x.data.len() as u64 } else { 1 }));
        if !self.spend(values) {
            return err(CellError::Calc);
        }
        let database = criteria.is_some();
        let mut ctx = FnCtx { ev: self, criteria, lambda };
        let v = gridcraft_functions::call(spec, &evaluated, &mut ctx);
        // A computed criterion that ran out of work counted as not met: the result leaves
        // records out.
        if database && self.exhausted {
            return err(CellError::Calc);
        }
        Ev::V(v)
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
            match gridcraft_functions::call(count, &args, &mut FnCtx { ev: self, criteria: None, lambda: None }) {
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

fn switch_matches(value: &Value, candidate: &Value) -> bool {
    !candidate.is_error() && compare(value, candidate) == std::cmp::Ordering::Equal && same_kind(value, candidate)
}

fn value_dims(value: &Value) -> (usize, usize) {
    if let Value::Array(array) = value { (array.rows, array.cols) } else { (1, 1) }
}

fn value_work_units(value: &Value) -> u64 {
    if let Value::Array(array) = value { array.data.len() as u64 } else { 1 }
}

fn broadcast_get(value: &Value, r: usize, col: usize) -> Value {
    if let Value::Array(array) = value { array.get_broadcast(r, col) } else { value.clone() }
}

/// Compact summary of an already-applied `SWITCH` argument, kept only in case a later branch
/// grows an axis that was already > 1. 2D arrays (`rows > 1 && cols > 1`) are guaranteed `#N/A`
/// on every newly exposed cell, so their elements are dropped immediately.
enum RetainedSwitchVal {
    Scalar(Value),
    Line(Value),
    OutOfBounds,
}

impl RetainedSwitchVal {
    fn from_value(value: Value, retained_line_cells: &mut u64) -> Self {
        match &value {
            Value::Array(array) if array.rows > 1 && array.cols > 1 => Self::OutOfBounds,
            Value::Array(array) => {
                *retained_line_cells = retained_line_cells.saturating_add(array.data.len() as u64);
                Self::Line(value)
            }
            _ => Self::Scalar(value),
        }
    }

    fn get_new(&self, r: usize, col: usize) -> Value {
        match self {
            Self::Scalar(value) => value.clone(),
            Self::Line(value) => broadcast_get(value, r, col),
            Self::OutOfBounds => Value::Error(CellError::NA),
        }
    }
}

struct SwitchGrid {
    rows: usize,
    cols: usize,
    out: Vec<Option<Value>>,
    prior: Vec<(RetainedSwitchVal, RetainedSwitchVal)>,
    retained_line_cells: u64,
}

impl SwitchGrid {
    fn new(value: &Value) -> Option<Self> {
        let (rows, cols) = value_dims(value);
        let n = broadcast_len(rows, cols)?;
        let mut out = Vec::with_capacity(n);
        for r in 0..rows {
            for c in 0..cols {
                let cell = broadcast_get(value, r, c);
                out.push(if let Value::Error(error) = cell { Some(Value::Error(error)) } else { None });
            }
        }
        Some(Self { rows, cols, out, prior: Vec::new(), retained_line_cells: 0 })
    }

    fn expand(&mut self, new_rows: usize, new_cols: usize, new_n: usize, value: &Value, mut spend: impl FnMut(u64) -> bool) -> Result<(), CellError> {
        let old_rows = self.rows;
        let old_cols = self.cols;
        let mut expanded = Vec::with_capacity(new_n);
        for r in 0..new_rows {
            for c in 0..new_cols {
                let src_r = if old_rows == 1 {
                    Some(0)
                } else if r < old_rows {
                    Some(r)
                } else {
                    None
                };
                let src_c = if old_cols == 1 {
                    Some(0)
                } else if c < old_cols {
                    Some(c)
                } else {
                    None
                };
                let cell = match (src_r, src_c) {
                    (Some(sr), Some(sc)) => self.out.get(sr * old_cols + sc).cloned().flatten(),
                    _ => {
                        let cell_value = broadcast_get(value, r, c);
                        if let Value::Error(error) = cell_value {
                            Some(Value::Error(error))
                        } else {
                            let mut matched = None;
                            for (pc, pr) in &self.prior {
                                if !spend(1) {
                                    return Err(CellError::Calc);
                                }
                                if switch_matches(&cell_value, &pc.get_new(r, c)) {
                                    matched = Some(pr.get_new(r, c));
                                    break;
                                }
                            }
                            matched
                        }
                    }
                };
                expanded.push(cell);
            }
        }
        self.out = expanded;
        self.rows = new_rows;
        self.cols = new_cols;
        Ok(())
    }

    fn apply_pair(&mut self, value: &Value, candidate: &Value, result: &Value) {
        let cols = self.cols;
        for (idx, slot) in self.out.iter_mut().enumerate() {
            if slot.is_none() {
                let r = idx / cols;
                let c = idx % cols;
                if switch_matches(&broadcast_get(value, r, c), &broadcast_get(candidate, r, c)) {
                    *slot = Some(broadcast_get(result, r, c));
                }
            }
        }
    }

    fn retain_pair(&mut self, candidate: Value, result: Value) -> bool {
        let retained_c = RetainedSwitchVal::from_value(candidate, &mut self.retained_line_cells);
        let retained_r = RetainedSwitchVal::from_value(result, &mut self.retained_line_cells);
        if self.retained_line_cells > MAX_CELLS {
            return false;
        }
        self.prior.push((retained_c, retained_r));
        true
    }

    fn finish(self, default_val: Option<&Value>) -> Array {
        let cols = self.cols;
        let data = self
            .out
            .into_iter()
            .enumerate()
            .map(|(idx, slot)| slot.unwrap_or_else(|| default_val.map_or(Value::Error(CellError::NA), |d| broadcast_get(d, idx / cols, idx % cols))))
            .collect();
        Array { rows: self.rows, cols: self.cols, data }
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
