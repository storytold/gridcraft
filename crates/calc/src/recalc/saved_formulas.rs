//! Saved scalar cells whose formulas need an unavailable workbook or function.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_formula::{Expr, same_name, workbook_reference_ordinals};
use gridcraft_model::{Cell, Formula, Workbook};

use super::{HashSet, Key};
use crate::eval::{NameLookup, SavedInputs};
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
    pub(super) unparsed_external: bool,
}

impl SavedFormula {
    pub(super) fn capture(wb: &Workbook, sheet: usize, at: CellRef, cell: &Cell, names: &mut NameLookup) -> Option<Self> {
        let formula = cell.formula.as_ref()?;
        if formula.array.is_some()
            || wb.sheet(sheet)?.spill_ranges.contains_key(&at)
            || !matches!(cell.value, Value::Number(_) | Value::Text(_) | Value::Bool(_) | Value::Error(_))
        {
            return None;
        }
        let external = workbook_reference_ordinals(&formula.text).any(|(_, ordinal)| ordinal > 0);
        let parsed = formula.with_expr(|e| if external { Some(SavedInputs::All) } else { saved_inputs(wb, sheet, e, names) });
        let inputs = parsed.unwrap_or(external.then_some(SavedInputs::All))?;
        Some(Self { formula: Arc::clone(formula), value: cell.value.clone(), inputs, unparsed_external: parsed.is_none() })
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

fn saved_inputs(wb: &Workbook, sheet: usize, root: &Expr, names: &mut NameLookup) -> Option<SavedInputs> {
    // A defined name can wrap NUMBERSTRING. Visit each stored definition once per scope,
    // without carrying the caller's local bindings into it or recursing through name cycles.
    let mut seen = HashSet::default();
    let mut pending = Vec::new();
    let mut next = Some((sheet, root, SavedInputs::All));
    while let Some((sheet, expr, inputs)) = next {
        if scan_calls(expr, |name, call| {
            let position = names.reference(wb, sheet, name);
            let Some((i, body)) = position.and_then(|i| Some((i, wb.names.parsed(i)?))) else {
                // Only a missing call in the cell itself was eligible before regional functions.
                return inputs == SavedInputs::All && call;
            };
            let scope = wb.names.get(i).and_then(|def| def.scope).unwrap_or(sheet);
            if seen.insert((scope, i)) {
                pending.push((scope, body.as_ref(), SavedInputs::RegionalOnly));
            }
            false
        }) {
            return Some(inputs);
        }
        next = pending.pop();
    }
    None
}

/// Walk in evaluation scope order. A LET value can use only earlier bindings; a LAMBDA's
/// parameters apply only to its body. An explicit stack handles long flat operator chains.
fn scan_calls(root: &Expr, mut visit_name: impl FnMut(&str, bool) -> bool) -> bool {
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
        let local = |name: &str| gridcraft_formula::may_be_bound(name) && locals.iter().any(|bound| same_name(bound, name));
        match expr {
            Expr::Name(name) if !local(name) && visit_name(name, false) => return true,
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
                } else if !is_known_function(name) && !local(name) && visit_name(name, true) {
                    return true;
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
