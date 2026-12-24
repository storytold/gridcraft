use super::*;

const REPLACEMENT: &str = "Sheet1!$K$1:$L$2";
const LOST_SELECTION: &str = r#"=IF(ISBLANK(G6),"Closed","Open")"#;

fn dependent_report(status_formula: &str, other_status: &str, prior_save_error: bool) -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Amount"], ["Jan", 19]]})).unwrap();
    if prior_save_error {
        // This report precedes Dependent in the writer, so its earlier error can mask a new one.
        s.execute("range.setValues", json!({"range": "O10", "values": [["Month", "Status", "Amount"], ["Jan", "Open", 5]]})).unwrap();
        add_report(&mut s, "Sheet1!$O$10:$Q$11", "AlreadyBroken", "T13");
        s.execute("pivot.filter", json!({"pivot": "AlreadyBroken", "field": "Status", "selected": ["Open"]})).unwrap();
    }
    s.execute(
        "range.setValues",
        json!({"range": "O1", "values": [["Month", "Status", "Amount"], ["Mar", status_formula, 7], ["Apr", other_status, 13]]}),
    )
    .unwrap();
    add_report(&mut s, "Sheet1!$O$1:$Q$3", "Dependent", "T4");
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["Open"]})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
    if prior_save_error {
        s.execute("cell.set", json!({"cell": "P11", "input": "Closed"})).unwrap();
    }
    s
}

/// A separate report loses its sole selected item when repair clears the old total.
#[test]
fn repair_cannot_make_a_dependent_report_unsavable() {
    let mut s = dependent_report(LOST_SELECTION, "Closed", false);
    rejects_without_edit(&mut s, "pivot.refresh", json!({"pivot": "Repair1"}), "field name is not valid");
    s.execute("cell.set", json!({"cell": "Z19", "input": "retained edit"})).unwrap();
    s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_report(&s, "G6");
    assert_eq!(value(&s, "P2"), Value::text("Open"));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();

    let d = s.doc().unwrap();
    let (before, saved) = (Arc::clone(&d.wb), Arc::clone(&d.saved));
    let history = (d.undo.len(), d.redo.len(), d.is_dirty());
    let error = match s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})) {
        Err(error) => error.to_string(),
        Ok(_) => {
            let (tail, status) = (value(&s, "G6"), value(&s, "P2"));
            let save = s.execute("file.saveBytes", json!({"format": "xlsx"})).map(|_| ()).map_err(|error| error.to_string());
            panic!("repair cleared the old total to {tail:?} and changed Dependent's status to {status:?}; immediate XLSX save: {save:?}");
        }
    };
    assert!(error.contains("XLSX") && error.contains("Dependent"), "{error}");
    let d = s.doc().unwrap();
    assert!(Arc::ptr_eq(&before, &d.wb));
    assert!(Arc::ptr_eq(&saved, &d.saved));
    assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);
    assert_repair_history_still_works(&mut s, true);
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_report(&s, "G6");
    assert_eq!(value(&s, "P2"), Value::text("Open"));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
}

/// A changed source item is safe when it leaves the dependent report's selection intact.
#[test]
fn repair_allows_a_dependent_report_to_keep_its_selection() {
    let mut s = dependent_report(r#"=IF(ISBLANK(G6),"Closed","Pending")"#, "Open", false);
    assert_eq!(value(&s, "P2"), Value::text("Pending"));
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "P2"), Value::text("Closed"));
    assert_eq!(value(&s, "G6"), Value::Empty);

    let mut s = reopen(&mut s);
    assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "G5"), Value::Number(19.0));
    s.execute("cell.set", json!({"cell": "Q3", "input": "31"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
    assert_eq!(value(&s, "U6"), Value::Number(31.0));
}

/// An existing export error neither hides a newly invalid report nor blocks a valid repair.
#[test]
fn repair_checks_new_export_errors_independently_of_existing_ones() {
    let mut s = dependent_report(LOST_SELECTION, "Closed", true);
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "AlreadyBroken");
    let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
    rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), "Dependent");

    s.execute("cell.set", json!({"cell": "P3", "input": "Open"})).unwrap();
    s.execute("pivot.changeSource", repair).unwrap();
    assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
    assert_eq!(value(&s, "G6"), Value::Empty);
    assert_eq!(value(&s, "P2"), Value::text("Closed"));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "AlreadyBroken");
}

/// Changing a formula header can also prevent export, without losing a filter item.
#[test]
fn repair_checks_calculated_bindings_of_another_report() {
    let mut s = dependent_report(LOST_SELECTION, "Open", false);
    s.execute("pivot.calculatedField", json!({"pivot": "Dependent", "name": "Fee", "formula": "=Amount*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "O1", "input": r#"=IF(ISBLANK(G6),"Fee","Month")"#})).unwrap();
    assert_eq!(value(&s, "O1"), Value::text("Month"));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), "calculated field `Fee`");
    assert_eq!(value(&s, "O1"), Value::text("Month"));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
}

/// Export would silently omit the page filter if its source header disappeared.
#[test]
fn repair_cannot_remove_another_reports_filter_header() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("cell.set", json!({"cell": "P1", "input": r#"=IF(ISBLANK(G6),"Obsolete","Status")"#})).unwrap();
    let mut s = reopen(&mut s);
    assert_eq!(value(&s, "P1"), Value::text("Status"));
    assert_eq!(value(&s, "U6"), Value::Number(7.0));
    match s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})) {
        Ok(_) => {
            let mut s = reopen(&mut s);
            s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
            let pt = s.doc().unwrap().wb.active().unwrap().pivots.iter().find(|pt| pt.name == "Dependent").unwrap();
            let total = s.doc().unwrap().wb.active().unwrap().value(pt.last_range.unwrap().end);
            panic!("after reopening Dependent has {} filters and total {total:?}", pt.filters.len());
        }
        Err(error) => assert!(error.to_string().contains("Status"), "{error}"),
    }
    assert_eq!(value(&s, "P1"), Value::text("Status"));
    assert_report(&s, "G6");
}

/// Only a spill child changes inside the source. Its formula lives outside the range.
#[test]
fn repair_checks_spilled_items_of_another_report() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("edit.clearContents", json!({"range":"O2:P2"})).unwrap();
    s.execute("cell.set", json!({"cell":"N2","input":r#"=IF(ISBLANK(G6),{"","Mar","Closed"},{"","Mar","Open"})"#})).unwrap();
    assert_eq!(value(&s, "P2"), Value::text("Open"));
    assert!(s.doc().unwrap().wb.active().unwrap().spill.contains_key(&CellRef::parse("P2").unwrap()));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPLACEMENT}), "Dependent");
    assert_eq!(value(&s, "P2"), Value::text("Open"));
}

/// A formula may lose its input even when its own calculated field keeps its name.
#[test]
fn repair_preserves_references_inside_another_reports_calculations() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("pivot.calculatedField", json!({"pivot": "Dependent", "name": "Fee", "formula": "=Amount*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "Q1", "input": r#"=IF(ISBLANK(G6),"Cost","Amount")"#})).unwrap();
    s.execute("pivot.removeField", json!({"pivot":"Dependent","field":"Amount","area":"values"})).unwrap();
    assert_eq!(value(&s, "U6"), Value::Number(14.0));
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), "Amount");
    assert_eq!(value(&s, "Q1"), Value::text("Amount"));
}
