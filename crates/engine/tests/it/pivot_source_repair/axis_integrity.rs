use super::*;

/// A displayed header must keep the same grouping column through repair and XLSX.
#[test]
fn retained_axes_keep_their_source_binding_on_repair_and_save() {
    const REPLACEMENT: &str = "Sheet1!$K$1:$N$3";
    const BINDING_ERROR: &str = "cannot keep its XLSX source field binding";
    for (rows, columns, label_cell) in [(["1.00"], ["Month"], "F5"), (["Month"], ["1.00"], "G4")] {
        let mut s = source();
        s.execute("range.setValues", json!({"range": "B1", "parse": false, "values": [["1.00"], ["East"], ["West"]]})).unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"source": OLD_SOURCE, "destination": "Sheet1!F3", "name": "Repair1", "rows": rows, "columns": columns, "values": ["Amount"]}),
        )
        .unwrap();
        let mut s = reopen(&mut s);
        s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
        s.execute(
            "range.setValues",
            json!({"range": "K1", "parse": false, "values": [["Month", 1, "Amount", "Other"], ["2026-01", "East", 19, "West"], ["2026-02", "West", 25, "East"]]}),
        )
        .unwrap();
        s.execute("home.numberFormat", json!({"range": "L1", "code": "0.00"})).unwrap();
        let repair = json!({"pivot": "Repair1", "source": REPLACEMENT});
        for header in ["Other", "'1.00"] {
            // The cache first lacks the displayed name, then finds it in the other column.
            s.execute("cell.set", json!({"cell": "N1", "input": header})).unwrap();
            rejects_without_edit(&mut s, "pivot.changeSource", repair.clone(), BINDING_ERROR);
            assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
            assert_eq!(value(&s, label_cell), Value::text("East"));
            assert_eq!(value(&s, "G5"), Value::Number(17.0));
        }

        s.execute("cell.set", json!({"cell": "N1", "input": "Other"})).unwrap();
        s.execute("cell.set", json!({"cell": "L1", "input": "'1.00"})).unwrap();
        let repaired = s.execute("pivot.changeSource", repair).unwrap();
        assert_eq!(repaired["dropped"], json!([]));
        assert_eq!(value(&s, label_cell), Value::text("East"));
        assert_eq!(value(&s, "G5"), Value::Number(19.0));
        let mut s = reopen(&mut s);
        let pivot = &s.doc().unwrap().wb.active().unwrap().pivots[0];
        assert_eq!(pivot.rows.iter().map(|field| field.source_col.as_str()).collect::<Vec<_>>(), rows);
        assert_eq!(pivot.columns.iter().map(|field| field.source_col.as_str()).collect::<Vec<_>>(), columns);
        s.execute("cell.set", json!({"cell": "M2", "input": "27"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        assert_eq!(value(&s, label_cell), Value::text("East"));
        assert_eq!(value(&s, "G5"), Value::Number(27.0));

        // Header edits can recreate either mismatch without another Change Data Source.
        s.execute("cell.set", json!({"cell": "L1", "input": "1"})).unwrap();
        s.execute("home.numberFormat", json!({"range": "L1", "code": "0.00"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), BINDING_ERROR);
        s.execute("pivot.removeField", json!({"pivot": "Repair1", "field": "Amount", "area": "values"})).unwrap();
        s.execute("cell.set", json!({"cell": "N1", "input": "'1.00"})).unwrap();
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), BINDING_ERROR);
    }
}

/// Unique trimmed lookup can redirect two different report fields to a single XLSX field.
#[test]
fn distinct_fields_cannot_collapse_into_one_cache_column() {
    for filters in [false, true] {
        let mut s = source();
        s.execute("range.setValues", json!({"range":"D1", "parse":false, "values":[[" Status "], ["Closed"], ["Open"]]})).unwrap();
        let rows = if filters { json!(["Month"]) } else { json!(["Status", " Status "]) };
        s.execute(
            "insert.pivotTable",
            json!({"source": OLD_SOURCE, "rows": rows, "values": ["Amount"], "name": "Repair1", "destination": "Sheet1!F3"}),
        )
        .unwrap();
        if filters {
            for (field, item) in [("Status", "Open"), (" Status ", "Closed")] {
                s.execute("pivot.filter", json!({"field": field, "selected": [item]})).unwrap();
            }
        }
        s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
        let repair = json!({"pivot": "Repair1", "source": REPAIRED_SOURCE});
        rejects_without_edit(&mut s, "pivot.changeSource", repair, "same XLSX source field");
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    }
}
