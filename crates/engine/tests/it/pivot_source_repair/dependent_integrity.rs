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

/// Losing the field itself is a new error even if its selection was already invalid.
#[test]
fn an_unavailable_item_cannot_hide_a_lost_filter_column() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("cell.set", json!({"cell": "P1", "input": r#"=IF(ISBLANK(G6),"Obsolete","Status")"#})).unwrap();
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["Missing"]})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "field `Status` cannot keep");
    s.execute("cell.set", json!({"cell": "Z19", "input": "retained edit"})).unwrap();
    s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let d = s.doc().unwrap();
    let (book, saved) = (d.wb.clone(), d.saved.clone());
    let history = (d.undo.len(), d.redo.len(), d.is_dirty());
    let result = s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}));
    // Restoring the missing item must not turn a failed save into a silently unfiltered report.
    if let Err(error) = &result {
        let d = s.doc().unwrap();
        assert!(error.to_string().contains("field `Status` would lose its source column"), "{error}");
        assert!(Arc::ptr_eq(&book, &d.wb) && Arc::ptr_eq(&saved, &d.saved));
        assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);
        assert_repair_history_still_works(&mut s, true);
    }
    s.execute("cell.set", json!({"cell": "P2", "input": "Missing"})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
    let pt = s.doc().unwrap().wb.active().unwrap().pivots.iter().find(|pt| pt.name == "Dependent").unwrap();
    let total = value(&s, &pt.last_range.unwrap().end.a1());
    assert!(result.is_err(), "repair succeeded, reopened with {} filters and total {total:?}", pt.filters.len());
    assert_eq!(pt.filters[0].source_col, "Status");
    assert_eq!(total, Value::Number(7.0));
}

/// Keep the same first export error on Status while changing an independent Month field.
fn report_with_missing_status(cell: &str, formula: &str) -> Session {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("cell.set", json!({"cell": cell, "input": formula})).unwrap();
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Month", "selected": ["Mar"]})).unwrap();
    s.execute("cell.set", json!({"cell": "P2", "input": "Closed"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "field `Status` cannot keep");
    s
}

/// An error on a different field cannot excuse a lost header in the same report.
#[test]
fn repair_checks_bindings_even_when_export_still_fails() {
    let mut s = report_with_missing_status("O1", r#"=IF(ISBLANK(G6),"Old","Month")"#);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), "field `Month` would lose");
    assert_report(&s, "G6");
}

/// The writer would stop at Status before reaching the newly missing Month selection.
#[test]
fn repair_checks_each_filter_even_after_an_earlier_error_in_the_same_report() {
    let mut s = report_with_missing_status("O2", r#"=IF(ISBLANK(G6),"May","Mar")"#);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), "field `Month` cannot keep");
    assert_report(&s, "G6");
}

/// A selection can lose a second item even though its field and error message are unchanged.
#[test]
fn repair_cannot_remove_another_item_from_an_incomplete_selection() {
    let mut s = dependent_report(LOST_SELECTION, "Closed", false);
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["Missing", "Open"]})).unwrap();
    let cause = "field `Status` cannot keep";
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), cause);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), cause);
    assert_eq!(value(&s, "P2"), Value::text("Open"));
}

/// A changed source with just its old error must not block an unrelated repair.
#[test]
fn repair_can_leave_an_existing_selection_error_unchanged() {
    let mut s = report_with_missing_status("O3", r#"=IF(ISBLANK(G6),"May","Apr")"#);
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "O3"), Value::text("May"));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "field `Status` cannot keep");
    s.execute("cell.set", json!({"cell": "P2", "input": "Open"})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
    let pt = s.doc().unwrap().wb.active().unwrap().pivots.iter().find(|pt| pt.name == "Dependent").unwrap();
    assert_eq!(pt.filters.len(), 2);
    assert_eq!(value(&s, &pt.last_range.unwrap().end.a1()), Value::Number(7.0));
}

/// A calculated value does not depend on a source column that accidentally acquired its name.
#[test]
fn repair_can_remove_an_unrelated_calculated_name_collision() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("cell.set", json!({"cell": "R1", "input": "Spare"})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot": "Dependent", "source": "Sheet1!$O$1:$R$3"})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot": "Dependent", "name": "Fee", "formula": "=Amount*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "R1", "input": r#"=IF(ISBLANK(G6),"Spare","Fee")"#})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "calculated field `Fee` conflicts");
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "R1"), Value::text("Spare"));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell": "Q2", "input": "11"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
    assert_eq!(value(&s, "V6"), Value::Number(22.0));
}

/// Recovering the missing item should still leave one excluded item to encode the restriction.
#[test]
fn an_existing_missing_item_cannot_hide_loss_of_the_last_excluded_item() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("range.setValues", json!({"range": "O4", "values": [["May", "Open", 11]]})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot": "Dependent", "source": "Sheet1!$O$1:$Q$4"})).unwrap();
    s.execute("cell.set", json!({"cell": "P3", "input": r#"=IF(ISBLANK(G6),"Open","Closed")"#})).unwrap();
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["Missing", "Open"]})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "Check the source items");
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), "every item");
    s.execute("cell.set", json!({"cell": "P4", "input": "Missing"})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Dependent"})).unwrap();
    let pt = s.doc().unwrap().wb.active().unwrap().pivots.iter().find(|pt| pt.name == "Dependent").unwrap();
    assert_eq!(value(&s, &pt.last_range.unwrap().end.a1()), Value::Number(18.0));
}

/// One numeric record already disagrees with the cache. Check the second record independently.
#[test]
fn repair_checks_each_records_filter_membership() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("home.numberFormat", json!({"range": "P2:P3", "code": "0.00"})).unwrap();
    s.execute("cell.set", json!({"cell": "P2", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "P3", "input": "=IF(ISBLANK(G6),1,2)"})).unwrap();
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["1"]})).unwrap();
    let reason = "distinct, matching item labels";
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
    let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
    rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), reason);
    s.execute("cell.set", json!({"cell": "P3", "input": "=IF(ISBLANK(G6),3,2)"})).unwrap();
    s.execute("pivot.changeSource", repair).unwrap();
    assert_eq!(value(&s, "P3"), Value::Number(3.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
}

/// Separating one filter from three conflicting cache fields leaves only an old conflict.
#[test]
fn repair_can_separate_one_of_three_aliased_filter_fields() {
    let mut s = broken_reports(1);
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Amount"], ["Jan", 19]]})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range":"O1","values":[["Month","Ä",r#"=IF(ISBLANK(G6)," Ä ",1)"#,2,"Amount"],["Mar","A","A","A",7],["Apr","B","B","B",13]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range": "Q1", "code": "\" Ä \""})).unwrap();
    s.execute("home.numberFormat", json!({"range": "R1", "code": "\"ä\""})).unwrap();
    add_report(&mut s, "Sheet1!$O$1:$S$3", "Dependent", "T4");
    for field in ["Ä", " Ä ", "ä"] {
        s.execute("pivot.filter", json!({"pivot": "Dependent", "field": field, "selected": ["A"]})).unwrap();
    }
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "cannot keep its XLSX source field binding");
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "Q1"), Value::text(" Ä "));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "filter `ä` cannot keep");
}

/// Returning the first record cannot remove a hidden item from an initially empty cache.
#[test]
fn repair_can_restore_a_selected_item_in_an_empty_source() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["Open", "Missing"]})).unwrap();
    s.execute("edit.clearContents", json!({"range": "O2:Q3"})).unwrap();
    s.execute("cell.set", json!({"cell": "N2", "input": r#"=IF(ISBLANK(G6),{"","Mar","Open",7},"")"#})).unwrap();
    assert_eq!(value(&s, "P2"), Value::Empty);
    let cause = "Check the source items";
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), cause);
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "P2"), Value::text("Open"));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), cause);
}

/// A mismatched row can switch from an extra XLSX record to one missing from the file.
#[test]
fn repair_cannot_reverse_a_filter_membership_error() {
    let mut s = dependent_report("Open", "Closed", false);
    s.execute("range.setValues", json!({"range":"O4", "parse":false, "values":[["May","1",11],["Jun","2.00",17]]})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot": "Dependent", "source": "Sheet1!$O$1:$Q$5"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "P2", "code": "0.00"})).unwrap();
    s.execute("cell.set", json!({"cell": "P2", "input": "=IF(ISBLANK(G6),2,1)"})).unwrap();
    s.execute("pivot.filter", json!({"pivot": "Dependent", "field": "Status", "selected": ["1","2.00"]})).unwrap();
    let reason = "distinct, matching item labels";
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), reason);
    assert_eq!(value(&s, "P2"), Value::Number(1.0));
}
