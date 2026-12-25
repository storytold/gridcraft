use super::*;

const REPLACEMENT: &str = "Sheet1!$I$1:$K$3";

fn report_with_indirect(reference: &str, transitive: bool) -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("cell.set", json!({"cell": "Z1", "input": "13"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range": "I1", "values": [
            ["Month", "Status", "Amount"], ["2026-01", "Open", 21], ["2026-02", "Open", 23]
        ]}),
    )
    .unwrap();
    s.execute(
        "pivot.calculatedField",
        json!({
            "pivot": "Repair1", "name": "Echo", "formula": format!("=INDIRECT(\"{reference}\")"), "values": !transitive
        }),
    )
    .unwrap();
    if transitive {
        s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "=Echo*2"})).unwrap();
    }
    s
}

/// A workbook read can change even when every cell of the new source is stable.
#[test]
fn repair_rejects_changed_indirect_reads_in_selected_calculations() {
    for transitive in [false, true] {
        let mut s = report_with_indirect("G6", transitive);
        let expected = if transitive { 80.0 } else { 40.0 };
        assert_eq!(value(&s, "G6"), Value::Number(40.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        s.execute("cell.set", json!({"cell": "Z19", "input": "retained edit"})).unwrap();
        s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        let d = s.doc().unwrap();
        let before = Arc::clone(&d.wb);
        let saved = Arc::clone(&d.saved);
        let history = (d.undo.len(), d.redo.len(), d.is_dirty());
        let fields = d.wb.active().unwrap().pivots[0].calculated_fields.clone();
        let error = match s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})) {
            Err(error) => error.to_string(),
            Ok(_) => {
                let before_refresh = (value(&s, "G6"), value(&s, "H6"));
                s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
                let after_refresh = (value(&s, "G6"), value(&s, "H6"));
                panic!(
                    "repair accepted a changed INDIRECT read (transitive={transitive}); before refresh {before_refresh:?}, after refresh {after_refresh:?}"
                );
            }
        };
        assert!(error.to_lowercase().contains("calculated") && error.to_lowercase().contains("refresh"), "{error}");
        let d = s.doc().unwrap();
        assert!(Arc::ptr_eq(&before, &d.wb));
        assert!(Arc::ptr_eq(&saved, &d.saved));
        assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);
        assert_eq!(d.wb.active().unwrap().pivots[0].calculated_fields, fields);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "G6"), Value::Number(40.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        assert_repair_history_still_works(&mut s, true);
        let mut s = reopen(&mut s);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        assert_eq!(value(&s, "G6"), Value::Number(40.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
    }
}

/// Stable workbook reads remain valid through repair, history, and XLSX round-trip.
#[test]
fn repair_accepts_stable_indirect_reads_in_selected_calculations() {
    for transitive in [false, true] {
        let mut s = report_with_indirect("Z1", transitive);
        let expected = if transitive { 26.0 } else { 13.0 };
        s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
        assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
        assert_eq!(value(&s, "G6"), Value::Number(44.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "G6"), Value::Number(40.0));
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        let mut s = reopen(&mut s);
        assert_eq!(pivot_source(&s, "Repair1"), REPLACEMENT);
        assert_eq!(value(&s, "G6"), Value::Number(44.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        assert_eq!(value(&s, "G6"), Value::Number(44.0));
        assert_eq!(value(&s, "H6"), Value::Number(expected));
    }
}

/// The workbook stores the displayed value, even when the calculation returns more digits.
#[test]
fn repair_compares_calculations_at_the_workbooks_displayed_precision() {
    let mut s = report_with_indirect("Z1", false);
    s.execute("pivot.valueSettings", json!({"pivot": "Repair1", "index": 1, "numberFormat": "0.0"})).unwrap();
    s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
    s.execute("cell.set", json!({"cell": "Z1", "input": "13.27"})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(13.3));
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(13.3));
}

/// The time of a single repair must be shared by all groups and the validation pass.
#[test]
fn repair_uses_one_instant_for_time_dependent_calculations() {
    let mut s = report_with_indirect("Z1", true);
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1", "name":"Echo", "formula":r#"=NOW()+INDIRECT("Z1")"#, "values": false})).unwrap();
    let rows: Vec<_> = (0..256).map(|i| json!([format!("Item {i}"), "Open", i + 1])).collect();
    s.execute("range.setValues", json!({"range":"I2", "values": rows})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1", "source":"Sheet1!$I$1:$K$257"})).unwrap();
    let first = value(&s, "H4");
    assert!(first.is_number());
    assert_eq!(value(&s, "H259"), first);
    assert_eq!(value(&s, "H260"), first);
}

/// The empty line below a page filter is not a calculated result written by refresh.
#[test]
fn repair_accepts_an_independent_spill_across_the_filter_gap() {
    let mut s = report_with_indirect("Z1", false);
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Open"]})).unwrap();
    s.execute("cell.set", json!({"cell":"E2","input":"=SEQUENCE(1,4)"})).unwrap();
    assert_eq!(value(&s, "H2"), Value::Number(4.0));
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPLACEMENT})).unwrap();
    assert_eq!(value(&s, "H2"), Value::Number(4.0));
    assert_eq!(value(&s, "H6"), Value::Number(13.0));
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H2"), Value::Number(4.0));
    assert_eq!(value(&s, "H6"), Value::Number(13.0));
}
