//! Saved scalar cells whose formulas need an unavailable workbook or function.

use std::collections::HashSet;
use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_formula::{Expr, same_name, workbook_reference_ordinals};
use gridcraft_model::{Cell, DefinedName, Formula, Workbook};

use super::Key;
use crate::is_known_function;

/// Why calculation is using a cell's saved scalar result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedFormulaReason {
    ExternalWorkbook,
    UnknownFunction,
}

#[derive(Clone, Debug)]
pub(super) struct SavedFormula {
    formula: Arc<Formula>,
    value: Value,
    pub(super) unparsed_external: bool,
}

impl SavedFormula {
    pub(super) fn capture(wb: &Workbook, sheet: usize, at: CellRef, cell: &Cell) -> Option<Self> {
        let formula = cell.formula.as_ref()?;
        if formula.array.is_some()
            || wb.sheet(sheet)?.spill_ranges.contains_key(&at)
            || !matches!(cell.value, Value::Number(_) | Value::Text(_) | Value::Bool(_) | Value::Error(_))
        {
            return None;
        }
        let external = workbook_reference_ordinals(&formula.text).any(|(_, ordinal)| ordinal > 0);
        let has_candidate = formula.with_expr(|e| external || contains_unavailable_candidate(wb, sheet, e));
        if !external && has_candidate != Some(true) {
            return None;
        }
        Some(Self { formula: Arc::clone(formula), value: cell.value.clone(), unparsed_external: has_candidate.is_none() })
    }

    pub(super) fn same_formula(&self, wb: &Workbook, (sheet, at): Key) -> bool {
        wb.sheet(sheet).and_then(|sh| sh.cell(at)).and_then(|cell| cell.formula.as_ref()).is_some_and(|f| Arc::ptr_eq(f, &self.formula))
    }

    pub(super) fn resolve(&self, value: Value) -> (Value, Option<SavedFormulaReason>) {
        let reason = unavailable_error(&value);
        if reason.is_some() { (self.value.clone(), reason) } else { (value, None) }
    }
}

fn unavailable_error(value: &Value) -> Option<SavedFormulaReason> {
    match value {
        Value::Error(CellError::UnavailableWorkbook) => Some(SavedFormulaReason::ExternalWorkbook),
        Value::Error(CellError::UnavailableFunction) => Some(SavedFormulaReason::UnknownFunction),
        Value::Array(a) => a.data.iter().find_map(unavailable_error),
        _ => None,
    }
}

/// Walk in evaluation scope order. A LET value can use only earlier bindings; a LAMBDA's
/// parameters apply only to its body. An explicit stack handles long flat operator chains.
fn contains_unavailable_candidate(wb: &Workbook, sheet: usize, root: &Expr) -> bool {
    scan_expr(wb, sheet, root, &mut HashSet::new(), false, false)
}

fn scan_expr(
    wb: &Workbook,
    sheet: usize,
    root: &Expr,
    followed: &mut HashSet<(usize, *const DefinedName, bool)>,
    in_named_formula: bool,
    deferred: bool,
) -> bool {
    enum Visit<'a> {
        // The invocation sheet may differ from `sheet`, and this node is an immediate callee.
        Expr(&'a Expr, bool, bool),
        Bind(&'a str),
        Leave(usize),
    }
    let mut locals = Vec::<&str>::new();
    let mut pending = vec![Visit::Expr(root, deferred, false)];
    while let Some(visit) = pending.pop() {
        let (expr, deferred, immediate_lambda) = match visit {
            Visit::Expr(expr, deferred, immediate_lambda) => (expr, deferred, immediate_lambda),
            Visit::Bind(name) => {
                locals.push(name);
                continue;
            }
            Visit::Leave(size) => {
                locals.truncate(size);
                continue;
            }
        };
        match expr {
            Expr::Name(name) if !gridcraft_formula::may_be_bound(name) || !locals.iter().any(|local| same_name(local, name)) => {
                if deferred && !name.contains('!') {
                    return true;
                }
                if let Some((_, _, Some(definition))) = wb.parsed_name_reference(sheet, name)
                    && enter_name(wb, definition, sheet, deferred, followed)
                {
                    return true;
                }
            }
            Expr::Call(name, args) if name == "LET" => {
                let Some((body, pairs)) = args.split_last() else { continue };
                let (pairs, remainder) = pairs.as_chunks::<2>();
                if pairs.is_empty() || !remainder.is_empty() || !pairs.iter().all(|[name, _]| matches!(name, Expr::Name(_))) {
                    continue;
                }
                pending.push(Visit::Leave(locals.len()));
                pending.push(Visit::Expr(body, deferred, false));
                for pair in pairs.iter().rev() {
                    if let [Expr::Name(name), value] = pair {
                        pending.push(Visit::Bind(name));
                        pending.push(Visit::Expr(value, deferred, false));
                    }
                }
            }
            Expr::Call(name, args) if name == "LAMBDA" => {
                let Some((body, parameters)) = args.split_last() else { continue };
                if !parameters.iter().all(|parameter| matches!(parameter, Expr::Name(_))) {
                    continue;
                }
                pending.push(Visit::Leave(locals.len()));
                // A named formula evaluates here, but can return a Lambda to an invoking sheet.
                let may_change_sheet = in_named_formula && !immediate_lambda && wb.sheets.len() > 1;
                pending.push(Visit::Expr(body, deferred || may_change_sheet, false));
                for parameter in parameters {
                    if let Expr::Name(name) = parameter {
                        locals.push(name.trim_start_matches('[').trim_end_matches(']'));
                    }
                }
            }
            Expr::Call(name, args) => {
                // A literal Boolean condition always takes the scalar IF path. Conditions
                // that can change or produce an array keep the conservative scan of both arms.
                if name == "IF"
                    && let [Expr::Bool(condition), arms @ ..] = args.as_slice()
                    && arms.len() <= 2
                {
                    if let Some(arm) = arms.get(usize::from(!*condition)) {
                        pending.push(Visit::Expr(arm, deferred, false));
                    }
                    continue;
                }
                if !is_known_function(name) && (!gridcraft_formula::may_be_bound(name) || !locals.iter().any(|local| same_name(local, name))) {
                    if deferred && !name.contains('!') {
                        return true;
                    }
                    let visible_name = wb.parsed_name_reference(sheet, name).and_then(|(_, _, definition)| definition);
                    if visible_name.is_none_or(|definition| enter_name(wb, definition, sheet, deferred, followed)) {
                        return true;
                    }
                }
                pending.extend(args.iter().rev().map(|expr| Visit::Expr(expr, deferred, false)));
            }
            Expr::Array(rows) => pending.extend(rows.iter().flatten().rev().map(|expr| Visit::Expr(expr, deferred, false))),
            Expr::Unary(_, expr) => pending.push(Visit::Expr(expr, deferred, false)),
            Expr::Paren(expr) => pending.push(Visit::Expr(expr, deferred, immediate_lambda)),
            Expr::Binary(_, left, right) => {
                pending.push(Visit::Expr(right, deferred, false));
                pending.push(Visit::Expr(left, deferred, false));
            }
            Expr::Invoke(callee, args) => {
                pending.extend(args.iter().rev().map(|expr| Visit::Expr(expr, deferred, false)));
                pending.push(Visit::Expr(callee, deferred, true));
            }
            _ => {}
        }
    }
    false
}

fn enter_name(
    wb: &Workbook,
    definition: &DefinedName,
    caller_sheet: usize,
    deferred: bool,
    followed: &mut HashSet<(usize, *const DefinedName, bool)>,
) -> bool {
    const MAX_NAMES_FOLLOWED: usize = 64;
    let sheet = definition.scope.unwrap_or(caller_sheet);
    // An explicit definition scope fixes immediate lookups. A workbook-wide name inherits the caller.
    let unresolved_scope = deferred && definition.scope.is_none();
    let key = (sheet, std::ptr::from_ref(definition), unresolved_scope);
    if followed.contains(&key) {
        return false;
    }
    if followed.len() >= MAX_NAMES_FOLLOWED {
        // Keep the scalar eligible if this scan cannot finish. Evaluation still
        // has to reach an unavailable dependency before using the saved value.
        return true;
    }
    followed.insert(key);
    workbook_reference_ordinals(&definition.formula).any(|(_, ordinal)| ordinal > 0)
        || gridcraft_formula::parse_name(&definition.formula).is_ok_and(|body| scan_expr(wb, sheet, &body, followed, true, unresolved_scope))
}

#[cfg(test)]
mod tests {
    use super::contains_unavailable_candidate;
    use gridcraft_core::{CellError, CellRef, Value};
    use gridcraft_formula::parse;
    use gridcraft_model::{Cell, DefinedName, Formula, Workbook};

    fn name(name: &str, scope: Option<usize>, formula: &str) -> DefinedName {
        DefinedName { name: name.into(), scope, formula: formula.into(), comment: String::new(), hidden: false }
    }

    #[test]
    fn saved_formula_scan_follows_defined_names_with_evaluator_scope_and_bindings() {
        let mut wb = Workbook::new();
        wb.names.push(name("Missing", None, "LAMBDA(x,AddInFunction())"));
        wb.names.push(name("Alias", None, "Missing"));
        wb.names.push(name("Scoped", Some(0), "7"));
        wb.names.push(name("Scoped", None, "AddInFunction()"));

        assert!(contains_unavailable_candidate(&wb, 0, &parse("Alias").unwrap()));
        assert!(!contains_unavailable_candidate(&wb, 0, &parse("LET(Missing,LAMBDA(x,x),Missing(1))").unwrap()));
        assert!(!contains_unavailable_candidate(&wb, 0, &parse("LET(Missing,7,Missing)").unwrap()));
        assert!(contains_unavailable_candidate(&wb, 0, &parse("LET([0]!Missing,7,[0]!Missing)").unwrap()));
        assert!(contains_unavailable_candidate(&wb, 0, &parse("LET([0]!Missing,LAMBDA(x,x),[0]!Missing(1))").unwrap()));
        assert!(!contains_unavailable_candidate(&wb, 0, &parse("Scoped").unwrap()));
        assert!(contains_unavailable_candidate(&wb, 0, &parse("[0]!Scoped").unwrap()));
    }

    #[test]
    fn saved_formula_scan_bounds_cyclic_defined_name_aliases() {
        let mut wb = Workbook::new();
        wb.names.push(name("First", None, "Second"));
        wb.names.push(name("Second", None, "First"));
        assert!(!contains_unavailable_candidate(&wb, 0, &parse("First").unwrap()));
    }

    #[test]
    fn saved_scalar_stays_eligible_when_defined_name_scan_reaches_its_limit() {
        let mut wb = Workbook::new();
        for i in 0..64 {
            wb.names.push(name(&format!("NameStep_{i}"), None, &format!("NameStep_{}", i + 1)));
        }
        wb.names.push(name("NameStep_64", None, "AddInFunction()"));
        assert!(contains_unavailable_candidate(&wb, 0, &parse("NameStep_0").unwrap()));
    }

    #[test]
    fn saved_unavailable_fallback_reaches_external_and_unknown_calls_through_names() {
        use crate::{
            Calc,
            SavedFormulaReason::{ExternalWorkbook, UnknownFunction},
        };
        use std::sync::Arc;

        let mut wb = Workbook::new();
        wb.names.push(name("Alias", None, "Missing"));
        wb.names.push(name("Missing", None, "AddInFunction()"));
        wb.names.push(name("ExternalValue", None, "'[2]Output'!A1"));
        wb.names.push(name("CallerLocal", Some(1), "AddInFunction()"));
        wb.names.push(name("GlobalAlias", None, "CallerLocal"));
        wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Other")));
        let sheet = wb.sheet_mut(0).unwrap();
        for (col, formula, value) in [
            (0, "=Alias", Value::Number(41.0)),
            (1, "=ExternalValue", Value::text("kept")),
            (2, "=NoSuchName", Value::Number(99.0)),
            (3, "=LET(Missing,7,Missing)", Value::Number(99.0)),
            (4, "=LET([0]!Missing,7,[0]!Missing)", Value::Number(23.0)),
        ] {
            sheet.cells.set(CellRef::new(0, col), Cell { value, ..Cell::formula(Formula::new(formula)) });
        }
        wb.sheet_mut(1)
            .unwrap()
            .cells
            .set(CellRef::new(0, 0), Cell { value: Value::Number(17.0), ..Cell::formula(Formula::new("=[0]!GlobalAlias")) });
        let mut calc = Calc::new();
        assert_eq!(
            calc.recalc_all_with_saved_unavailable(&mut wb),
            [
                ((0, CellRef::new(0, 0)), UnknownFunction),
                ((0, CellRef::new(0, 1)), ExternalWorkbook),
                ((0, CellRef::new(0, 4)), UnknownFunction),
                ((1, CellRef::new(0, 0)), UnknownFunction),
            ]
        );
        let sheet = wb.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 0)), Value::Number(41.0));
        assert_eq!(sheet.value(CellRef::new(0, 1)), Value::text("kept"));
        assert_eq!(sheet.value(CellRef::new(0, 2)), Value::Error(CellError::Name));
        assert_eq!(sheet.value(CellRef::new(0, 3)), Value::Number(7.0));
        assert_eq!(sheet.value(CellRef::new(0, 4)), Value::Number(23.0));
        assert_eq!(wb.sheet(1).unwrap().value(CellRef::new(0, 0)), Value::Number(17.0));
    }

    #[test]
    fn workbook_name_in_deferred_lambda_uses_invoking_sheet_scope() {
        use crate::{Calc, SavedFormulaReason::UnknownFunction};
        use std::sync::Arc;

        let mut wb = Workbook::new();
        wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Other")));
        wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Invoker")));
        wb.names.push(name("Dependency", Some(1), "7"));
        wb.names.push(name("Dependency", Some(2), "AddInFunction()"));
        wb.names.push(name("Bridge", None, "Dependency"));
        wb.names.push(name("Fn", Some(1), "LAMBDA(acc,item,Other!Bridge)"));
        wb.names.push(name("BridgeFn", None, "LET(saved,Dependency,LAMBDA(x,saved))"));
        wb.names.push(name("CallingFn", Some(1), "LAMBDA(acc,item,[0]!BridgeFn(item))"));
        wb.sheet_mut(2)
            .unwrap()
            .cells
            .set(CellRef::new(0, 0), Cell { value: Value::Number(57.0), ..Cell::formula(Formula::new("=REDUCE(0,1,Other!Fn)")) });
        wb.sheet_mut(2)
            .unwrap()
            .cells
            .set(CellRef::new(0, 1), Cell { value: Value::Number(58.0), ..Cell::formula(Formula::new("=REDUCE(0,1,Other!CallingFn)")) });
        wb.sheet_mut(1).unwrap().cells.set(CellRef::new(0, 0), Cell { value: Value::Number(9.0), ..Cell::formula(Formula::new("=Other!Bridge")) });

        let mut calc = Calc::new();
        assert_eq!(
            calc.recalc_all_with_saved_unavailable(&mut wb),
            [((2, CellRef::new(0, 0)), UnknownFunction), ((2, CellRef::new(0, 1)), UnknownFunction)]
        );
        assert_eq!(wb.sheet(2).unwrap().value(CellRef::new(0, 0)), Value::Number(57.0));
        assert_eq!(wb.sheet(2).unwrap().value(CellRef::new(0, 1)), Value::Number(58.0));
        assert_eq!(wb.sheet(1).unwrap().value(CellRef::new(0, 0)), Value::Number(7.0));
    }

    #[test]
    fn saved_formula_scan_keeps_reducer_lambda_dependency_scope_deferred() {
        use crate::{Calc, SavedFormulaReason::UnknownFunction};
        use std::sync::Arc;

        let mut wb = Workbook::new();
        wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Other")));
        wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Invoker")));
        wb.names.push(name("Dependency", Some(1), "7"));
        wb.names.push(name("Dependency", Some(2), "AddInFunction()"));
        wb.names.push(name("Fn", Some(1), "LAMBDA(acc,item,Dependency)"));
        wb.sheet_mut(2)
            .unwrap()
            .cells
            .set(CellRef::new(0, 0), Cell { value: Value::Number(57.0), ..Cell::formula(Formula::new("=REDUCE(0,1,Other!Fn)")) });
        wb.sheet_mut(1)
            .unwrap()
            .cells
            .set(CellRef::new(0, 0), Cell { value: Value::Number(9.0), ..Cell::formula(Formula::new("=Other!Dependency")) });

        let mut calc = Calc::new();
        assert_eq!(calc.recalc_all_with_saved_unavailable(&mut wb), [((2, CellRef::new(0, 0)), UnknownFunction)]);
        assert_eq!(wb.sheet(2).unwrap().value(CellRef::new(0, 0)), Value::Number(57.0));
        assert_eq!(wb.sheet(1).unwrap().value(CellRef::new(0, 0)), Value::Number(7.0));
    }

    #[test]
    fn saved_scalar_fallback_tracks_missing_function_in_named_lambda_tail_call() {
        use crate::{Calc, SavedFormulaReason::UnknownFunction};

        let mut wb = Workbook::new();
        wb.names.push(name("TailFunction", None, "LAMBDA(x,AddInFunction())"));
        wb.names.push(name("TailError", None, "LAMBDA(x,1/0)"));
        let sheet = wb.sheet_mut(0).unwrap();
        sheet.cells.set(CellRef::new(0, 0), Cell { value: Value::Number(42.0), ..Cell::formula(Formula::new("=TailFunction(1)")) });
        sheet.cells.set(CellRef::new(0, 1), Cell { value: Value::Number(99.0), ..Cell::formula(Formula::new("=TailError(1)")) });

        let mut calc = Calc::new();
        assert_eq!(calc.recalc_all_with_saved_unavailable(&mut wb), [((0, CellRef::new(0, 0)), UnknownFunction)]);
        let sheet = wb.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 0)), Value::Number(42.0));
        assert_eq!(sheet.value(CellRef::new(0, 1)), Value::Error(CellError::Div0));
    }
}
