use super::*;

const REPLACEMENT: &str = "Sheet1!$K$1:$M$4";
const SELECTION_ERROR: &str = "cannot keep its XLSX filter selection";

/// Generate a broken report with a page or axis filter and a separate replacement.
fn filtered(axis: bool, selected: &[&str], items: Json) -> Session {
    let mut s = source();
    let rows = if axis { ["Status"] } else { ["Month"] };
    s.execute("insert.pivotTable", json!({"source": OLD_SOURCE, "destination": "Sheet1!F3", "name": "Repair1", "rows": rows, "values": ["Amount"]}))
        .unwrap();
    s.execute("pivot.filter", json!({"pivot": "Repair1", "field": "Status", "selected": selected})).unwrap();
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range": "K1", "parse": false, "values": [["Month", "Status", "Amount"], ["Jan", items[0], 19], ["Feb", items[1], 25], ["Mar", items[2], 7]]}),
    )
    .unwrap();
    s
}

/// A missing selection can reopen as unrestricted. An explicit full set must still exclude future records.
#[test]
fn retained_selection_must_survive_the_replacement_cache() {
    for axis in [false, true] {
        for (selected, items) in [
            (vec!["Open"], json!(["Closed", "Closed", "Closed"])),
            (vec!["Open", "New"], json!(["Open", "Closed", "Closed"])),
            (vec!["Open", "Closed"], json!(["Open", "Closed", "Closed"])),
            (vec!["1.00"], json!([1, 2, 3])),
            (vec!["É"], json!(["é", "Closed", "Closed"])),
        ] {
            let mut s = filtered(axis, &selected, items);
            s.execute("home.numberFormat", json!({"range": "L2:L4", "code": "0.00"})).unwrap();
            rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "range": REPLACEMENT}), SELECTION_ERROR);
            assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        }
    }
}

/// A later edit can make a previously valid selection impossible to represent.
#[test]
fn repaired_filter_survives_refresh_and_rejects_later_item_loss() {
    for axis in [false, true] {
        let mut s = filtered(axis, &["Open", "New"], json!(["Open", "Closed", "New"]));
        s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
        let mut s = reopen(&mut s);
        s.execute("cell.set", json!({"cell": "M2", "input": "27"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        let pivot = &s.doc().unwrap().wb.active().unwrap().pivots[0];
        let total = pivot.last_range.unwrap().end.a1();
        assert_eq!(value(&s, &total), Value::Number(34.0));
        s.execute("cell.set", json!({"cell": "L4", "input": "Closed"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), SELECTION_ERROR);
        // Clearing the restriction deliberately makes all records visible.
        s.execute("pivot.filter", json!({"pivot": "Repair1", "field": "Status", "selected": null})).unwrap();
        let mut s = reopen(&mut s);
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
        assert_eq!(value(&s, &total), Value::Number(59.0));
    }
}

/// A page field can encode an explicit single item even when it is the only one in the cache.
#[test]
fn repaired_single_page_selection_still_excludes_new_items() {
    let mut s = filtered(false, &["Open"], json!(["Open", "Open", "Open"]));
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell": "L3", "input": "Closed"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
    assert_eq!(value(&s, &total), Value::Number(26.0));
}

/// With only one distinct item, hiding it would leave an invalid empty selection.
#[test]
fn single_axis_item_can_be_recovered_by_restoring_an_excluded_item_or_clearing() {
    for clear in [false, true] {
        let mut s = filtered(true, &["Open"], json!(["Open", "Open", "Open"]));
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPLACEMENT}), "Restore an excluded item");
        s.execute("cell.set", json!({"cell":"L3","input":"Closed"})).unwrap();
        s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPLACEMENT})).unwrap();
        s.execute("cell.set", json!({"cell":"L3","input":"Open"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "Restore an excluded item");
        rejects_without_edit(&mut s, "pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":[]}), "at least one item");
        if clear {
            s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":null})).unwrap();
        } else {
            s.execute("edit.undo", json!({})).unwrap();
        }
        let mut s = reopen(&mut s);
        s.execute("cell.set", json!({"cell":"L3","input":"Future"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
        assert_eq!(value(&s, &total), Value::Number(if clear { 51.0 } else { 26.0 }));
    }
}

/// Both the engine and XLSX accept a lowercase exponent in a selected number.
#[test]
fn scientific_filter_matches_the_same_record_after_reopening() {
    for axis in [false, true] {
        let mut s = filtered(axis, &["1e+15"], json!([1e15, 2e15, 3e15]));
        s.execute("home.numberFormat", json!({"range": "L2:L4", "code": "0E+00"})).unwrap();
        s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
        let mut s = reopen(&mut s);
        s.execute("cell.set", json!({"cell": "M2", "input": "23"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
        assert_eq!(value(&s, &total), Value::Number(23.0));
    }
}

/// A text record alongside numeric dates would silently turn a grouped axis into a plain field.
#[test]
fn retained_date_group_must_be_representable_in_the_cache() {
    let mut s = source();
    s.execute("range.setValues", json!({"range": "A2", "values": [[45000], [45001]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"source": OLD_SOURCE, "destination": "Sheet1!F3", "name": "Repair1", "rows": [{"field": "Month", "group": "months"}], "values": ["Amount"]}),
    )
    .unwrap();
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
    s.execute("range.setValues", json!({"range": "K1", "values": [["Month", "Amount"], [45000, 19], ["unknown", 25]]})).unwrap();
    let repair = json!({"pivot": "Repair1", "source": "Sheet1!$K$1:$L$3"});
    let reason = "cannot keep its XLSX date grouping";
    rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), reason);
    s.execute("cell.set", json!({"cell": "K3", "input": "45001"})).unwrap();
    s.execute("pivot.changeSource", repair).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].rows[0].date_group, gridcraft_engine::model::PivotDateGroup::Months);
    s.execute("cell.set", json!({"cell": "K3", "input": "unknown"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
}

/// Two different engine records must not disagree with the selection encoded by the cache.
#[test]
fn filter_membership_must_match_the_serialized_items() {
    for (selected, items, format) in
        [("É", json!(["É", "é", "Closed"]), false), ("1", json!([1, 2, 3]), true), ("1", json!([1, "1", "Closed"]), false)]
    {
        let mut s = filtered(false, &[selected], items);
        if format {
            s.execute("home.numberFormat", json!({"range": "L2:L4", "code": "0.00"})).unwrap();
        }
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT}), SELECTION_ERROR);
    }
}

/// A filter on an existing, unrepaired report also has to survive serialization.
#[test]
fn saving_an_explicit_axis_selection_requires_a_hidden_item() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.filter", json!({"pivot": "Repair1", "field": "Month", "selected": ["2026-01"]})).unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": "'2026-01"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), SELECTION_ERROR);
    s.execute("edit.undo", json!({})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
    assert_eq!(value(&s, &total), Value::Number(17.0));
}

/// An explicit full set is different from a selection containing an item absent from the cache.
#[test]
fn explain_when_every_item_is_selected_but_not_when_one_is_missing() {
    for axis in [false, true] {
        let mut s = filtered(axis, &["Open", "New"], json!(["Open", "Closed", "New"]));
        s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
        s.execute("cell.set", json!({"cell": "L3", "input": "Open"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "every item");
        s.execute("cell.set", json!({"cell": "L4", "input": "Open"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "Check the source items");
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        let mut s = reopen(&mut s);
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        let total = s.doc().unwrap().wb.active().unwrap().pivots[0].last_range.unwrap().end.a1();
        assert_eq!(value(&s, &total), Value::Number(26.0));
    }
}
