use super::*;

/// A later header edit can change the displayed name without changing the raw cache name.
#[test]
fn saving_preserves_a_calculated_dependency_despite_a_matching_display_name() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "1.00", "formula": "=Amount*2", "values": false})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "='1.00'*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "D1", "code": "0.00"})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell": "C2", "input": "19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(168.0));
}

/// A formula referring to a calculation must not pick up a source field on export.
#[test]
fn formatted_text_cannot_redirect_a_reference_to_another_calculation() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Bonus", "formula": "=Amount*2", "values": false})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "=' Bonus '*2"})).unwrap();
    let mut s = reopen(&mut s);
    assert_eq!(value(&s, "H6"), Value::Number(160.0));
    s.execute(
        "range.setValues",
        json!({"range": "K1", "parse": false, "values": [["Month", " Bonus ", "Amount"], ["Jan", 100, 8], ["Feb", 200, 12]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range": "L1", "code": "0;0;0;\"Prefix \"@"})).unwrap();
    let repair = json!({"pivot": "Repair1", "source": "Sheet1!$K$1:$M$3"});
    rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), "XLSX formula reference");
    assert_eq!(value(&s, "H6"), Value::Number(160.0));
    s.execute("cell.set", json!({"cell": "L1", "input": "Other"})).unwrap();
    s.execute("pivot.changeSource", repair).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(80.0));
    s.execute("range.setValues", json!({"range": "L1", "parse": false, "values": [[" Bonus "]]})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "XLSX formula reference");
    // Even when the displayed header now matches, the evaluator still uses the calculation.
    s.execute("home.numberFormat", json!({"range": "L1", "code": "General"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "XLSX formula reference");
}

/// Two spellings can share a formula slot in the engine but name distinct cache fields.
#[test]
fn each_written_reference_must_keep_its_column_even_when_the_engine_shares_a_slot() {
    let mut s = source();
    s.execute("range.setValues", json!({"range": "B1", "parse": false, "values": [[" Fee "], [4], [6]]})).unwrap();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "=' Fee '+Fee"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    let mut s = reopen(&mut s);
    s.execute(
        "range.setValues",
        json!({"range": "K1", "parse": false, "values": [["Month", " Fee ", "Amount", "Fee"], ["Jan", 8, 19, 100], ["Feb", 12, 25, 200]]}),
    )
    .unwrap();
    let repair = json!({"pivot": "Repair1", "source": "Sheet1!$K$1:$N$3"});
    rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), "XLSX formula reference");
    assert_eq!(value(&s, "H6"), Value::Number(20.0));

    // Both spellings resolve uniquely again once the other header is renamed.
    s.execute("cell.set", json!({"cell": "N1", "input": "Other"})).unwrap();
    s.execute("pivot.changeSource", repair).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(40.0));
    s.execute("cell.set", json!({"cell": "N1", "input": "Fee"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "XLSX formula reference");
}

/// A formula must name the same source column in the displayed layout and in the XLSX cache.
#[test]
fn calculated_formula_source_reference_survives_repair_and_xlsx() {
    const REPLACEMENT: &str = "Sheet1!$K$1:$N$3";
    const ERROR: &str = "XLSX formula reference";

    let mut s = source();
    s.execute("range.setValues", json!({"range": "B1", "parse": false, "values": [["1.00"], [4], [6]]})).unwrap();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "='1.00'*2"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    let mut s = reopen(&mut s);

    s.execute(
        "range.setValues",
        json!({"range": "K1", "parse": false, "values": [["Month", 1, "Amount", "Other"], ["2026-01", 8, 19, 100], ["2026-02", 12, 25, 200]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range": "L1", "code": "0.00"})).unwrap();
    let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
    for other_header in ["Other", "'1.00"] {
        // The raw cache name is `1`: the reference is missing, then points at N instead of L.
        s.execute("cell.set", json!({"cell": "N1", "input": other_header})).unwrap();
        let dirty = s.doc().unwrap().is_dirty();
        rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), ERROR);
        assert_eq!(s.doc().unwrap().is_dirty(), dirty);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
    }

    // A real text header preserves the formula's binding and its result through XLSX.
    s.execute("cell.set", json!({"cell": "N1", "input": "Other"})).unwrap();
    s.execute("cell.set", json!({"cell": "L1", "input": "'1.00"})).unwrap();
    let repaired = s.execute("pivot.changeSource", repair).unwrap();
    assert_eq!(repaired["dropped"], json!([]));
    assert_eq!(value(&s, "H6"), Value::Number(40.0));
    let definitions = s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields.clone();
    let mut s = reopen(&mut s);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields, definitions);
    s.execute("cell.set", json!({"cell": "L2", "input": "10"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(44.0));

    // Worksheet edits can recreate both mismatches after a successful repair.
    s.execute("cell.set", json!({"cell": "L1", "input": "1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "L1", "code": "0.00"})).unwrap();
    let dirty = s.doc().unwrap().is_dirty();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), ERROR);
    assert_eq!(s.doc().unwrap().is_dirty(), dirty);
    s.execute("cell.set", json!({"cell": "N1", "input": "'1.00"})).unwrap();
    let dirty = s.doc().unwrap().is_dirty();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), ERROR);
    assert_eq!(s.doc().unwrap().is_dirty(), dirty);
}
