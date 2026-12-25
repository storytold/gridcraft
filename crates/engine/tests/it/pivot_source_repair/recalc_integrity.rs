use super::*;

const REPLACEMENT: &str = "Sheet1!$K$1:$M$2";
const CHANGE_ERROR: &str = "source changed during repair";

fn formula_replacement(status: &str, amount: &str) -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.filter", json!({"pivot": "Repair1", "field": "Status", "selected": ["Open"]})).unwrap();
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Status", "Amount"], ["Jan", status, amount]]})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
    assert_report(&s, "G6");
    assert_eq!(value(&s, "L2"), Value::text("Open"));
    assert_eq!(value(&s, "M2"), Value::Number(19.0));
    s
}

/// Shrinking a report can clear the only cell keeping its replacement's selected item present.
#[test]
fn repair_rejects_formula_that_loses_its_selected_item_after_report_cleanup() {
    let mut s = formula_replacement(r#"=IF(ISBLANK(G6),"Closed","Open")"#, "=C2+2");
    s.execute("cell.set", json!({"cell": "Z19", "input": "retained edit"})).unwrap();
    s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let d = s.doc().unwrap();
    let before = Arc::clone(&d.wb);
    let saved = Arc::clone(&d.saved);
    let history = (d.undo.len(), d.redo.len(), d.is_dirty());
    let error = match s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})) {
        Err(error) => error.to_string(),
        Ok(_) => {
            let status = value(&s, "L2");
            let tail = value(&s, "G6");
            let save = s.execute("file.saveBytes", json!({"format": "xlsx"})).map(|_| ()).map_err(|error| error.to_string());
            panic!("repair succeeded with source status {status:?} and old report tail {tail:?}; immediate XLSX save: {save:?}");
        }
    };
    assert!(error.contains(CHANGE_ERROR), "{error}");
    let d = s.doc().unwrap();
    assert!(Arc::ptr_eq(&before, &d.wb));
    assert!(Arc::ptr_eq(&saved, &d.saved));
    assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_report(&s, "G6");
    assert_eq!(value(&s, "L2"), Value::text("Open"));
    assert_repair_history_still_works(&mut s, true);
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_report(&s, "G6");
}

/// A formula change can leave a stale total even when every retained field can still be saved.
#[test]
fn repair_rejects_formula_that_changes_the_total_after_report_cleanup() {
    let mut s = formula_replacement(r#"=IF(ISBLANK(C2),"Closed","Open")"#, "=IF(ISBLANK(G6),29,19)");
    let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
    let error = match s.execute("pivot.changeSource", repair) {
        Err(error) => error.to_string(),
        Ok(_) => {
            let mut s = reopen(&mut s);
            let before = value(&s, "G5");
            s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
            let after = value(&s, "G5");
            panic!("repair succeeded; XLSX reopened with total {before:?} and refreshed to {after:?}");
        }
    };
    assert!(error.contains(CHANGE_ERROR), "{error}");
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_report(&s, "G6");
    assert_eq!(value(&s, "M2"), Value::Number(19.0));
}

/// A rejected candidate must leave other imported reports' lazy lookup indexes untouched.
#[test]
fn rejected_repair_does_not_index_another_imported_pivot() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("range.setValues", json!({"range": "Q1", "values": [["Month", "Amount"], ["Feb", 7]]})).unwrap();
    add_report(&mut s, "Sheet1!$Q$1:$R$2", "Lookup", "U3");
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Status", "Amount"], ["Jan", "Open", 19]]})).unwrap();
    s.execute("cell.set", json!({"cell": "M2", "input": r#"=IF(ISBLANK(G6),GETPIVOTDATA("Amount",U3,"Month","Feb"),19)"#})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();

    let before = Arc::clone(&s.doc().unwrap().wb);
    let lookup = before.active().unwrap().pivots.iter().find(|pt| pt.name == "Lookup").unwrap();
    assert!(lookup.data_index.cells().is_none(), "the imported report starts without a lookup index");
    assert_eq!(value(&s, "M2"), Value::Number(19.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), CHANGE_ERROR);
    assert!(lookup.data_index.cells().is_none(), "the discarded recalculation must leave the live lookup index empty");
    assert_report(&s, "G6");

    // A real first lookup refuses a stale report. A leaked index would return the old amount.
    s.execute("cell.set", json!({"cell": "Q2", "input": "Mar"})).unwrap();
    s.execute("cell.set", json!({"cell": "Z20", "input": r#"=GETPIVOTDATA("Amount",U3,"Month","Feb")"#})).unwrap();
    assert_eq!(value(&s, "Z20"), Value::Error(gridcraft_engine::core::CellError::Ref));
    s.execute("cell.set", json!({"cell": "Q2", "input": "Feb"})).unwrap();
    assert_eq!(value(&s, "Z20"), Value::Number(7.0));
}

/// Only calculations that contribute to Values make their inputs part of the rendered total.
#[test]
fn repair_checks_transitive_inputs_but_allows_changes_to_unused_calculations() {
    let mut s = source();
    s.execute("range.setValues", json!({"range": "D2", "values": [[4],[6]]})).unwrap();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Bonus", "formula": "=Unused*2", "values": false})).unwrap();
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Unused", "Amount"], ["Jan", "=IF(ISBLANK(G6),29,19)", 8]]})).unwrap();
    let mut selected = reopen(&mut s);
    selected.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "=Bonus*2"})).unwrap();
    let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
    rejects_without_edit(&mut selected, "pivot.changeSource", repair.clone(), CHANGE_ERROR);
    assert_eq!(value(&selected, "H6"), Value::Number(40.0));

    s.execute("pivot.changeSource", repair).unwrap();
    assert_eq!(value(&s, "L2"), Value::Number(29.0));
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "G5"), Value::Number(8.0));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields.len(), 1);
}

/// Unchanged replacement formulas remain eligible, including when a reference reads the old report.
#[test]
fn repair_accepts_formulas_whose_values_survive_report_cleanup() {
    let mut s = formula_replacement(r#"=IF(ISBLANK(G6),"Open","Open")"#, "=C2+2");
    let repair = s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(repair["dropped"], json!([]));
    assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
    assert_eq!(value(&s, "G6"), Value::Empty);
    assert_eq!(value(&s, "G5"), Value::Number(19.0));
    let mut s = reopen(&mut s);
    assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
    assert_eq!(value(&s, "G5"), Value::Number(19.0));
    s.execute("cell.set", json!({"cell": "C2", "input": "21"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "G5"), Value::Number(23.0));
}
