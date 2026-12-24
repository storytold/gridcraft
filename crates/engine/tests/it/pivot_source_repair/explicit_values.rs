//! Generated reports with recorded source and calculated values, including imported names.
use super::*;
use gridcraft_engine::model::PivotValueOrigin;

/// Compare a modern native copy with the same report saved without origins by the caller.
pub(super) fn assert_column_dropped(original: &mut Session, parameter: &str) {
    let mut s = legacy_integrity::native(original, false);
    let before = s.doc().unwrap().wb.clone();
    let pt = &before.active().unwrap().pivots[0];
    let column = &pt.values[1];
    assert_eq!(column.origin, PivotValueOrigin::Source);
    assert_eq!(column.source_col, pt.calculated_fields[0].name);
    assert_eq!(value(&s, "I13"), Value::Number(30.0));

    let mut params = json!({"pivot":"Repair1"});
    params[parameter] = json!(REPAIRED_SOURCE);
    let repaired = s.execute("pivot.changeSource", params).unwrap();
    assert_eq!(repaired["dropped"], json!([column.source_col]));
    assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
    assert_report(&s, "H13");
    assert_eq!(value(&s, "I13"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0], *pt);
    assert_eq!(value(&s, "I13"), Value::Number(30.0));
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "I13"), Value::Empty);
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    let restored = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(restored.calculated_fields, pt.calculated_fields);
    assert_eq!(restored.values.len(), 1);
    assert_eq!(value(&s, "H13"), Value::Number(42.0));
    assert_eq!(value(&s, "I13"), Value::Empty);
}

/// Simulate an imported calculation whose displayed name includes both outer spaces.
fn padded() -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5"})).unwrap();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
    pt.calculated_fields[0].name = " Margin ".into();
    pt.values[1].source_col = " Margin ".into();
    reopen(&mut s)
}

#[test]
fn padded_calculation_survives_repair_and_xlsx_refresh() {
    let mut s = padded();
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.values[1].origin, PivotValueOrigin::Calculated);
    assert_eq!(pt.values[1].source_col, " Margin ");
    assert_eq!(pt.calculated_fields[0].name, " Margin ");
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    let repair = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    assert_eq!(repair["dropped"], json!([]));
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"25"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(24.0));
}

#[test]
fn refresh_distinguishes_padded_calculation_from_unpadded_neighbour() {
    let mut s = padded();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*2"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    assert_eq!(value(&s, "I6"), Value::Number(80.0));
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Difference","formula":"=Margin-' Margin '"})).unwrap();
    assert_eq!(value(&s, "J6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","range":REPAIRED_SOURCE})).unwrap();
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    assert_eq!(value(&s, "I6"), Value::Number(84.0));
    assert_eq!(value(&s, "J6"), Value::Number(63.0));
}

#[test]
fn a_calculation_can_depend_on_a_padded_field() {
    let mut s = padded();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Margin '*3"})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(63.0));
}

#[test]
fn padded_calculated_dependencies_cannot_hide_a_cycle() {
    for indirect in [false, true] {
        let mut s = padded();
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
        // No selected calculation can trigger an unrelated value identity error.
        pt.values.pop().unwrap();
        pt.calculated_fields[0].formula = if indirect { "=Bonus" } else { "=' Margin '" }.into();
        if indirect {
            pt.calculated_fields.push(gridcraft_engine::model::PivotCalcField { name: "Bonus".into(), formula: "=' Margin '*2".into() });
        }
        let mut s = reopen(&mut s);
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "refers to itself");
    }
}

#[test]
fn an_unmatched_calculated_value_cannot_disappear_on_export() {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].calculated_fields[0].name = "Margin".into();
    let mut s = legacy_integrity::native(&mut s, false);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "calculated field");
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
}

/// A selection can still distinguish these names in a native report. XLSX cannot.
#[test]
fn xlsx_must_not_collapse_two_calculations_with_different_results() {
    for (first, second) in [("Écart", "écart"), (" Écart ", " écart ")] {
        let mut s = padded();
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
        pt.calculated_fields[0].name = first.into();
        pt.calculated_fields.push(gridcraft_engine::model::PivotCalcField { name: second.into(), formula: "=Amount*2".into() });
        pt.values[1].source_col = second.into();
        let mut s = legacy_integrity::native(&mut s, false);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(80.0));
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "same XLSX name");
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "same XLSX name");
        assert_eq!(value(&s, "H6"), Value::Number(80.0));
    }
}

/// A header edit can give an existing calculation and a source field the same name.
fn renamed_header(header: &str, formula: &str) -> Session {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].values.pop().unwrap();
    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[[header],[10],[20]]})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":formula})).unwrap();
    s
}

#[test]
fn refresh_keeps_a_source_reference_when_a_padded_calculation_shares_the_header() {
    let mut s = renamed_header(" Margin ", "=Margin");
    assert_eq!(value(&s, "H6"), Value::Number(30.0));
    s.execute("cell.set", json!({"cell":"D2","input":"15"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(35.0));
}

#[test]
fn xlsx_must_not_redirect_a_source_reference_to_a_padded_calculation() {
    let mut s = renamed_header("Margin", "=' Margin '*2");
    assert_eq!(value(&s, "H6"), Value::Number(60.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "XLSX formula reference");
}

/// A non-exact spelling in a saved formula used to resolve to the unpadded calculation.
#[test]
fn a_non_exact_spelling_keeps_the_unpadded_dependency() {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].values.pop().unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*2","values":false})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"='Margin '*3"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(240.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(252.0));
}
