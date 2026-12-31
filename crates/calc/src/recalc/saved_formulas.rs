//! Saved scalar cells whose formulas need an unavailable workbook or function.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_formula::{Expr, same_name, workbook_reference_ordinals};
use gridcraft_model::{Cell, Formula, Workbook};

use super::Key;
use crate::eval::SavedInputs;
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
    pub(super) inputs: SavedInputs,
    preserve_spill: bool,
    pub(super) unparsed_external: bool,
}

impl SavedFormula {
    pub(super) fn capture(wb: &Workbook, sheet: usize, at: CellRef, cell: &Cell, regional_names: bool) -> Option<Self> {
        let formula = cell.formula.as_ref()?;
        if formula.array.is_some()
            || wb.sheet(sheet)?.spill_ranges.contains_key(&at)
            || !matches!(cell.value, Value::Number(_) | Value::Text(_) | Value::Bool(_) | Value::Error(_))
        {
            return None;
        }
        let external = workbook_reference_ordinals(&formula.text).any(|(_, ordinal)| ordinal > 0);
        let parsed = formula.with_expr(|e| if external { Some((SavedInputs::All, false)) } else { saved_inputs(wb, sheet, e, regional_names) });
        let (inputs, preserve_spill) = parsed.unwrap_or(external.then_some((SavedInputs::All, false)))?;
        Some(Self { formula: Arc::clone(formula), value: cell.value.clone(), inputs, preserve_spill, unparsed_external: parsed.is_none() })
    }

    pub(super) fn same_formula(&self, wb: &Workbook, (sheet, at): Key) -> bool {
        wb.sheet(sheet).and_then(|sh| sh.cell(at)).and_then(|cell| cell.formula.as_ref()).is_some_and(|f| Arc::ptr_eq(f, &self.formula))
    }

    pub(super) fn resolve(&self, mut value: Value) -> (Value, Option<SavedFormulaReason>) {
        let Some(reason) = unavailable_error(&value) else { return (value, None) };
        // A saved scalar cannot replace a regional spill: other elements may be
        // calculated values or genuine errors. A one-cell result can still use it.
        if self.preserve_spill && matches!(&value, Value::Array(a) if a.data.len() > 1) {
            restore_spill_errors(&mut value);
            return (value, None);
        }
        (self.value.clone(), Some(reason))
    }
}

/// Evaluation-only errors must not escape into the sheet or its dependents.
fn restore_spill_errors(value: &mut Value) {
    match value {
        Value::Error(CellError::UnavailableFunction) => *value = Value::Error(CellError::Name),
        Value::Error(CellError::UnavailableWorkbook) => *value = Value::Error(CellError::Ref),
        Value::Array(a) => Arc::make_mut(a).data.iter_mut().for_each(restore_spill_errors),
        _ => {}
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

/// Check once per load. Only inspect the stored parse of a matching definition:
/// a quoted mention alone shouldn't keep a copy of every name reader's result.
/// Evaluation resolves the actual names on the LAMBDA's calling sheet.
pub(super) fn has_regional_names(wb: &Workbook) -> bool {
    const FUNCTION: &[u8] = b"NUMBERSTRING";
    wb.names.iter().enumerate().any(|(i, def)| {
        if !def.formula.as_bytes().windows(FUNCTION.len()).any(|s| s.eq_ignore_ascii_case(FUNCTION)) {
            return false;
        }
        let Some(body) = wb.names.parsed(i) else { return false };
        let mut found = false;
        body.walk(&mut |expr| {
            if let Expr::Call(name, _) | Expr::Name(name) = expr {
                found |= gridcraft_functions::lookup(name).is_some_and(|f| f.name == "NUMBERSTRING");
            }
        });
        found
    })
}

/// Walk in evaluation scope order. A LET value can use only earlier bindings; a LAMBDA's
/// parameters apply only to its body. An explicit stack handles long flat operator chains.
fn saved_inputs(wb: &Workbook, sheet: usize, root: &Expr, regional_names: bool) -> Option<(SavedInputs, bool)> {
    enum Visit<'a> {
        Expr(&'a Expr),
        Bind(&'a str),
        Leave(usize),
    }
    let mut locals = Vec::<&str>::new();
    let mut pending = vec![Visit::Expr(root)];
    let mut regional = false;
    let mut unbound_numberstring = false;
    while let Some(visit) = pending.pop() {
        let expr = match visit {
            Visit::Expr(expr) => expr,
            Visit::Bind(name) => {
                locals.push(name);
                continue;
            }
            Visit::Leave(size) => {
                locals.truncate(size);
                continue;
            }
        };
        let local = |name: &str| gridcraft_formula::may_be_bound(name) && locals.iter().any(|bound| same_name(bound, name));
        match expr {
            // Higher-order functions can take a named LAMBDA or a bare built-in.
            Expr::Name(name) if !local(name) => {
                regional |= regional_names || gridcraft_functions::lookup(name).is_some_and(|f| f.name == "NUMBERSTRING");
            }
            Expr::Call(name, args) if name == "LET" => {
                let Some((body, pairs)) = args.split_last() else { continue };
                let (pairs, remainder) = pairs.as_chunks::<2>();
                if pairs.is_empty() || !remainder.is_empty() || !pairs.iter().all(|[name, _]| matches!(name, Expr::Name(_))) {
                    continue;
                }
                pending.push(Visit::Leave(locals.len()));
                pending.push(Visit::Expr(body));
                for pair in pairs.iter().rev() {
                    if let [Expr::Name(name), value] = pair {
                        pending.push(Visit::Bind(name));
                        pending.push(Visit::Expr(value));
                    }
                }
            }
            Expr::Call(name, args) if name == "LAMBDA" => {
                let Some((body, parameters)) = args.split_last() else { continue };
                if !parameters.iter().all(|parameter| matches!(parameter, Expr::Name(_))) {
                    continue;
                }
                pending.push(Visit::Leave(locals.len()));
                pending.push(Visit::Expr(body));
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
                        pending.push(Visit::Expr(arm));
                    }
                    continue;
                }
                // Preserve the pre-registration test for an unknown call. A previously
                // bound NUMBERSTRING adds eligibility only for the regional function.
                let spec = gridcraft_functions::lookup(name);
                let numberstring = spec.is_some_and(|f| f.name == "NUMBERSTRING");
                regional |= numberstring;
                if (numberstring || (spec.is_none() && !is_known_function(name))) && !local(name) {
                    let visible_name = wb.parsed_name_reference(sheet, name).and_then(|(_, _, definition)| definition);
                    if visible_name.is_some() {
                        regional |= regional_names;
                    } else if numberstring {
                        // Keep tracking missing add-ins as before registration, but a
                        // direct regional call can itself lift over an array of styles.
                        // Keep looking for an independent unknown call.
                        unbound_numberstring = true;
                    } else {
                        return Some((SavedInputs::All, false));
                    }
                }
                pending.extend(args.iter().rev().map(Visit::Expr));
            }
            Expr::Array(rows) => pending.extend(rows.iter().flatten().rev().map(Visit::Expr)),
            Expr::Unary(_, expr) | Expr::Paren(expr) => pending.push(Visit::Expr(expr)),
            Expr::Binary(_, left, right) => {
                pending.push(Visit::Expr(right));
                pending.push(Visit::Expr(left));
            }
            Expr::Invoke(callee, args) => {
                pending.extend(args.iter().rev().map(Visit::Expr));
                pending.push(Visit::Expr(callee));
            }
            _ => {}
        }
    }
    let inputs = if unbound_numberstring { SavedInputs::All } else { SavedInputs::RegionalOnly };
    regional.then_some((inputs, true))
}

#[test]
fn direct_numberstring_keeps_calculated_spill_elements_beside_an_unavailable_style() {
    use self::SavedFormulaReason::{ExternalWorkbook, UnknownFunction};
    use super::Calc;

    let mut wb = Workbook::new();
    wb.region = gridcraft_core::region::lookup("ko-KR");
    let sheet = wb.sheet_mut(0).unwrap();
    let at = |s: &str| CellRef::parse(s).unwrap();
    for (address, formula) in [
        ("A1", "=NUMBERSTRING(30000,{2,1})"),
        ("A2", "=NUMBERSTRING(30000,2)"),
        ("A3", "=IF({TRUE,FALSE},NUMBERSTRING(30000,1),AddInFunction())"),
        ("A4", "=IF({TRUE,FALSE},NUMBERSTRING(30000,1),'[2]Output'!A1)"),
    ] {
        sheet.cells.set(at(address), Cell { value: Value::text("saved"), ..Cell::formula(Formula::new(formula)) });
    }
    let retained = Calc::new().recalc_all_with_saved_unavailable(&mut wb);
    assert_eq!(retained, [((0, at("A2")), UnknownFunction), ((0, at("A3")), UnknownFunction), ((0, at("A4")), ExternalWorkbook)]);
    let sheet = wb.sheet(0).unwrap();
    assert_eq!(sheet.value(at("A1")), Value::Error(CellError::Name));
    assert_eq!(sheet.value(at("B1")), Value::from("삼만"));
    for address in ["A2", "A3", "A4"] {
        assert_eq!(sheet.value(at(address)), Value::from("saved"), "{address}");
    }
}
