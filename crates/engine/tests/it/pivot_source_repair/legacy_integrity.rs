//! Native workbooks generated here model the format before value origins were stored.
use super::*;
use gridcraft_engine::io::{base64_decode, base64_encode};
use gridcraft_engine::model::PivotValueOrigin;

/// Reopen through the native file reader, omitting value origins for the legacy format.
pub(super) fn native(s: &mut Session, legacy: bool) -> Session {
    let saved = s.execute("file.saveBytes", json!({"format": "json"})).unwrap();
    let mut bytes = base64_decode(saved["base64"].as_str().unwrap()).unwrap();
    if legacy {
        let mut book: Json = serde_json::from_slice(&bytes).unwrap();
        for v in book["sheets"][0]["pivots"][0]["values"].as_array_mut().unwrap() {
            v.as_object_mut().unwrap().remove("origin").unwrap();
        }
        bytes = serde_json::to_vec(&book).unwrap();
    }
    let mut session = Session::new();
    session.execute("file.open", json!({"name": "report.json", "base64": base64_encode(&bytes)})).unwrap();
    session
}

/// Either a calculated value or a renamed column can have the same saved name and totals.
fn legacy_report(from_column: bool) -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5","values":false})).unwrap();
    let header = if from_column { "Margin" } else { "Renamed" };
    s.execute("range.setValues", json!({"range":"D1","values":[[header],[8.5],[11.5]]})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Margin","area":"values","name":"Selected margin"})).unwrap();
    s.execute("cell.set", json!({"cell":"D1","input":"Renamed"})).unwrap();
    let expected = if from_column { PivotValueOrigin::Source } else { PivotValueOrigin::Calculated };
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values[1].origin, expected);
    native(&mut s, true)
}

/// Complete current headers and even a matching cached total cannot prove what was selected.
#[test]
fn legacy_export_explains_how_to_resolve_a_missing_origin() {
    let calculated = legacy_report(false);
    let renamed = legacy_report(true);
    assert_eq!(calculated.doc().unwrap().wb.active().unwrap().pivots, renamed.doc().unwrap().wb.active().unwrap().pivots);
    for mut s in [calculated, renamed] {
        assert_eq!(value(&s, "D1"), Value::text("Renamed"));
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        let v = &s.doc().unwrap().wb.active().unwrap().pivots[0].values[1];
        assert_eq!(v.origin, PivotValueOrigin::Unknown);
        assert_eq!(v.source_col, "Margin");
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "remove it from Values");
    }
}

/// Repair needs the same explicit decision before it can retain or drop a legacy value.
#[test]
fn legacy_repair_requests_reselection_before_changing_the_source() {
    for from_column in [false, true] {
        let mut s = legacy_report(from_column);
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "remove it from Values");
    }
}

/// Explicit reselection must persist both possible choices, including after a later refresh.
#[test]
fn reselecting_a_legacy_value_preserves_the_intended_field_in_native_and_xlsx() {
    for (from_column, field, origin, total) in
        [(false, "Margin", PivotValueOrigin::Calculated, 21.0), (true, "Renamed", PivotValueOrigin::Source, 30.0)]
    {
        let mut s = legacy_report(from_column);
        s.execute("pivot.removeField", json!({"pivot":"Repair1","field":"Selected margin","area":"values"})).unwrap();
        s.execute("pivot.addField", json!({"pivot":"Repair1","field":field,"area":"values","name":"Selected margin"})).unwrap();
        let mut s = native(&mut s, false);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values[1].origin, origin);
        if !from_column {
            s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
        }
        let mut s = reopen(&mut s);
        let v = &s.doc().unwrap().wb.active().unwrap().pivots[0].values[1];
        assert_eq!(v.origin, origin);
        assert_eq!(v.source_col, field);
        s.execute("range.setValues", json!({"range":"C2","values":[[19,18.5]]})).unwrap();
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(total));
    }
}

/// A report whose source no longer resolves cannot reselect anything until the name is restored.
#[test]
fn legacy_reselection_needs_the_current_source_to_be_available() {
    let mut s = source();
    let definition = json!({"name":"SourceData","refersTo":OLD_SOURCE});
    s.execute("formulas.defineName", definition.clone()).unwrap();
    add_report(&mut s, "SourceData", "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5"})).unwrap();
    s.execute("formulas.deleteName", json!({"name":"SourceData"})).unwrap();
    let mut s = native(&mut s, true);
    let remove = json!({"pivot":"Repair1","area":"values","field":"Margin"});
    rejects_without_edit(&mut s, "pivot.removeField", remove.clone(), "reference isn't valid");
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "restore the current source");
    s.execute("formulas.defineName", definition).unwrap();
    s.execute("pivot.removeField", remove.clone()).unwrap();
    s.execute("pivot.addField", remove).unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
}

/// Imported calculated names can have outer spaces. Repair must not silently drop a matching legacy value.
#[test]
fn legacy_repair_does_not_drop_a_padded_calculated_value() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5"})).unwrap();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
    pt.calculated_fields[0].name = " Margin ".into();
    pt.values[1].source_col = " Margin ".into();
    let mut s = native(&mut reopen(&mut s), true);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values[1].source_col, " Margin ");
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "ambiguous binding for value");
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    for hint in ["distinct name", "without outer spaces"] {
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), hint);
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), hint);
    }
    assert_eq!(value(&s, "H6"), Value::Number(20.0));

    // The owner confirms the formula under a distinct, selectable name.
    let caption = s.doc().unwrap().wb.active().unwrap().pivots[0].values[1].name.clone();
    s.execute("pivot.removeField", json!({"pivot":"Repair1","area":"values","field":caption})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Net","formula":"=Amount*0.5"})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
}
