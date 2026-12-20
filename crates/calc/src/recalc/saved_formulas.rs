//! Saved scalar cells whose formulas need an unavailable workbook or function.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_formula::{Expr, same_name, workbook_reference_ordinals};
use gridcraft_model::{Cell, Formula, Workbook};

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
        let has_candidate = formula.with_expr(|e| external || contains_unknown_call(wb, sheet, e));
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
fn contains_unknown_call(wb: &Workbook, sheet: usize, root: &Expr) -> bool {
    enum Visit<'a> {
        Expr(&'a Expr),
        Bind(&'a str),
        Leave(usize),
    }
    let mut locals = Vec::<&str>::new();
    let mut pending = vec![Visit::Expr(root)];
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
        match expr {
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
                // Match dispatch even when file prefixes survive parsing. NUMBERSTRING can
                // need the saved result depending on the region and evaluated arguments.
                if let Some(spec) = gridcraft_functions::lookup(name) {
                    if spec.name == "NUMBERSTRING" {
                        return true;
                    }
                } else if !is_known_function(name) && !locals.iter().any(|local| same_name(local, name)) {
                    let visible_name = wb.parsed_name_reference(sheet, name).and_then(|(_, _, definition)| definition);
                    if visible_name.is_none() {
                        return true;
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
    false
}
