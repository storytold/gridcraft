//! Change Data Source can repair an imported PivotTable without accepting invalid headers.

use std::sync::Arc;

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use serde_json::{Value as Json, json};

mod axis_integrity;
mod dependent_integrity;
mod explicit_values;
mod formula_integrity;
mod indirect_integrity;
mod legacy_integrity;
mod recalc_integrity;
mod refresh_integrity;
mod selection_integrity;

const OLD_SOURCE: &str = "Sheet1!$A$1:$D$3";
const REPAIRED_SOURCE: &str = "Sheet1!$A$1:$C$3";
const REPORTS: [(&str, &str, &str); 4] = [("Repair1", "F3", "G6"), ("Repair2", "M3", "N6"), ("Repair3", "F12", "G15"), ("Repair4", "M12", "N15")];

/// Build fictional source data with an unused fourth field for repair regressions.
fn source() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [
            ["Month", "Status", "Amount", "Unused"],
            ["2026-01", "Open", 17, ""],
            ["2026-02", "Open", 23, ""]
        ]}),
    )
    .unwrap();
    s
}

/// Insert a named monthly report at a chosen anchor so reports can be tested independently.
fn add_report(s: &mut Session, source: &str, name: &str, anchor: &str) {
    s.execute(
        "insert.pivotTable",
        json!({"source": source, "destination": format!("Sheet1!{anchor}"), "name": name, "rows": ["Month"], "values": ["Amount"]}),
    )
    .unwrap();
}

/// Create up to four reports, then invalidate their shared source by clearing an unused header.
fn broken_reports(count: usize) -> Session {
    let mut s = source();
    for (name, anchor, total) in REPORTS.iter().take(count) {
        add_report(&mut s, OLD_SOURCE, name, anchor);
        assert_report(&s, total);
    }
    // The fourth field is unused by every report. Its blank header still makes the old
    // four-column source invalid; the user must explicitly select the valid three columns.
    s.execute("edit.clearContents", json!({"range": "D1:D3"})).unwrap();
    s
}

/// Read an active-sheet value by A1 address for concise report and source assertions.
fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

/// Check the two monthly rows and grand total relative to a report's total cell.
fn assert_report(s: &Session, total: &str) {
    let total = CellRef::parse(total).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(total.row, total.col - 1)), Value::text("Grand Total"));
    assert_eq!(sh.value(total), Value::Number(40.0));
    assert_eq!(sh.value(CellRef::new(total.row - 2, total.col - 1)), Value::text("2026-01"));
    assert_eq!(sh.value(CellRef::new(total.row - 2, total.col)), Value::Number(17.0));
    assert_eq!(sh.value(CellRef::new(total.row - 1, total.col - 1)), Value::text("2026-02"));
    assert_eq!(sh.value(CellRef::new(total.row - 1, total.col)), Value::Number(23.0));
}

/// Inspect a named report's stored source to distinguish repair from cached output.
fn pivot_source<'a>(s: &'a Session, name: &str) -> &'a str {
    &s.doc().unwrap().wb.active().unwrap().pivots.iter().find(|p| p.name == name).unwrap().source
}

/// Round-trip a session through XLSX bytes to exercise imported pivot state without fixtures.
fn reopen(s: &mut Session) -> Session {
    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name": "source-repair.xlsx", "base64": saved["base64"]})).unwrap();
    reopened
}

/// Require the expected command error while preserving workbook identity and undo/redo lengths.
fn rejects_without_edit(s: &mut Session, command: &str, params: Json, message: &str) {
    let d = s.doc().unwrap();
    let before = d.wb.clone();
    let (undo, redo) = (d.undo.len(), d.redo.len());
    let error = s.execute(command, params).unwrap_err().to_string();
    assert!(error.contains(message), "{error}");
    let d = s.doc().unwrap();
    assert!(Arc::ptr_eq(&before, &d.wb), "a rejected operation must preserve the workbook");
    assert_eq!((d.undo.len(), d.redo.len()), (undo, redo), "a rejected operation must preserve history");
}

/// Repair four imported reports with blank unused headers, including undo, redo, and refresh.
#[test]
fn four_imported_pivots_with_blank_unused_headers_can_be_repaired() {
    let mut original = broken_reports(4);
    let mut s = reopen(&mut original);
    let refreshed = s.execute("data.refreshAll", json!({})).unwrap();
    assert_eq!(refreshed["refreshed"], 0);
    let errors = refreshed["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 4);
    assert!(errors.iter().all(|e| e["error"].as_str().unwrap().contains("field name is not valid")));
    for (name, _, total) in REPORTS {
        let repaired = s.execute("pivot.changeSource", json!({"pivot": name, "source": REPAIRED_SOURCE})).unwrap();
        assert_eq!(repaired["dropped"], json!([]), "no selected field was removed");
        assert_eq!(pivot_source(&s, name), REPAIRED_SOURCE);
        assert_report(&s, total);
    }
    // Repair is one ordinary undoable edit; undo restores the invalid source rather than
    // silently rewriting its missing header, and redo restores the chosen replacement.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pivot_source(&s, "Repair4"), OLD_SOURCE);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(pivot_source(&s, "Repair4"), REPAIRED_SOURCE);
    let refreshed = s.execute("data.refreshAll", json!({})).unwrap();
    assert_eq!(refreshed["refreshed"], 4);
    assert_eq!(refreshed["errors"], json!([]));
    for (_, _, total) in REPORTS {
        assert_report(&s, total);
    }
    assert_eq!(value(&s, "D1"), Value::Empty, "repair does not invent a header in the old source");
}

/// Allow an explicit valid replacement when a report's original defined source name is gone.
#[test]
fn a_pivot_whose_defined_source_name_was_deleted_can_be_repaired() {
    let mut s = source();
    s.execute("formulas.defineName", json!({"name": "SourceData", "refersTo": OLD_SOURCE})).unwrap();
    add_report(&mut s, "SourceData", "Repair1", "F3");
    s.execute("formulas.deleteName", json!({"name": "SourceData"})).unwrap();
    assert!(s.execute("pivot.refresh", json!({"pivot": "Repair1"})).is_err());
    let repaired = s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPAIRED_SOURCE})).unwrap();
    assert_eq!(repaired["dropped"], json!([]));
    assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
    assert_report(&s, "G6");
}

/// Reject invalid creation, refresh, and replacement without changing the workbook or history.
#[test]
fn invalid_sources_still_refuse_creation_refresh_and_replacement() {
    let mut s = broken_reports(1);
    s.execute("cell.set", json!({"cell": "Z20", "input": "temporary edit"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(!s.doc().unwrap().redo.is_empty(), "failed repairs must also preserve an existing redo branch");
    rejects_without_edit(&mut s, "pivot.refresh", json!({"pivot": "Repair1"}), "field name is not valid");
    rejects_without_edit(
        &mut s,
        "insert.pivotTable",
        json!({"source": OLD_SOURCE, "destination": "Sheet1!M3", "name": "Invalid"}),
        "field name is not valid",
    );
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": OLD_SOURCE}), "field name is not valid");
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": "MissingSource"}), "reference isn't valid");
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
}

/// Reject blank replacements instead of silently repairing from the active selection.
#[test]
fn blank_replacements_preserve_invalid_source_and_history() {
    let mut s = broken_reports(1);
    s.execute("cell.set", json!({"cell": "Z20", "input": "temporary edit"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    assert!(!s.doc().unwrap().redo.is_empty(), "rejected replacements must preserve an existing redo branch");
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1"}), "missing `source`");
    for field in ["source", "range"] {
        for blank in ["", " ", "\t\r\n", "\u{2003}"] {
            let mut params = json!({"pivot": "Repair1"});
            params[field] = json!(blank);
            rejects_without_edit(&mut s, "pivot.changeSource", params, "missing `source`");
            assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
            assert_report(&s, "G6");
        }
    }
    // A nonblank explicit range still repairs the pivot, with surrounding whitespace allowed.
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "range": format!(" {REPAIRED_SOURCE} ")})).unwrap();
    assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
    assert_report(&s, "G6");
}

/// Reject source repair on a protected sheet or when report expansion would overwrite data.
#[test]
fn repairing_a_source_preserves_protection_and_existing_target_data() {
    for protected in [false, true] {
        let mut s = broken_reports(1);
        // The new valid source adds March, so the report needs F7:G7 beyond its old extent.
        s.execute(
            "range.setValues",
            json!({"range": "I1", "values": [["Month", "Status", "Amount"], ["2026-01", "Open", 17], ["2026-02", "Open", 23], ["2026-03", "Open", 5]]}),
        )
        .unwrap();
        s.execute("cell.set", json!({"cell": "F7", "input": "Keep this note"})).unwrap();
        if protected {
            s.execute("review.protectSheet", json!({})).unwrap();
        }
        rejects_without_edit(
            &mut s,
            "pivot.changeSource",
            json!({"pivot": "Repair1", "source": "Sheet1!$I$1:$K$4"}),
            if protected { "protected sheet" } else { "already data in Sheet1!F7" },
        );
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "F7"), Value::text("Keep this note"));
    }
}

/// A smaller report still clears the old total row, which can contain the proposed headers.
#[test]
fn repair_integrity_rejects_source_in_vacated_report_cells() {
    let mut s = broken_reports(1);
    let data = json!({"range": "F6", "values": [["Month", "Amount"], ["Jan", 19]]});
    s.execute("range.setValues", data.clone()).unwrap();
    let replacement = "Sheet1!$F$6:$G$7";
    s.execute("formulas.defineName", json!({"name": "ReplacementData", "refersTo": replacement})).unwrap();
    s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    for (source, replace) in [(replacement, false), ("ReplacementData", true)] {
        rejects_without_edit(
            &mut s,
            "pivot.changeSource",
            json!({"pivot": "Repair1", "source": source, "replace": replace}),
            "overlap its source data",
        );
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "F6"), Value::text("Month"));
        assert_eq!(value(&s, "G6"), Value::text("Amount"));
        assert_eq!(value(&s, "G7"), Value::Number(19.0));
    }
    assert_repair_history_still_works(&mut s, false);

    // The same coordinates on another sheet are safe. The old total row must still be cleared.
    s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
    s.execute("range.setValues", data).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let repaired = s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": "Data!$F$6:$G$7"})).unwrap();
    assert_eq!(repaired["range"], "F3:G5");
    assert_eq!(value(&s, "F6"), Value::Empty);
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "G5"), Value::Number(19.0));
}

/// Preserve the repaired source across XLSX round-trips and refresh from subsequent source edits.
#[test]
fn repaired_source_and_report_values_survive_save_open_and_refresh() {
    let mut s = broken_reports(1);
    s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPAIRED_SOURCE})).unwrap();
    let mut total = 40.0;
    for january in [19.0, 21.0] {
        s = reopen(&mut s);
        assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
        assert_eq!(value(&s, "G6"), Value::Number(total), "the rendered report survives saving and reopening");
        s.execute("cell.set", json!({"cell": "C2", "input": january.to_string()})).unwrap();
        let refreshed = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(refreshed["refreshed"], 1);
        assert_eq!(refreshed["errors"], json!([]));
        total = january + 23.0;
        assert_eq!(value(&s, "G4"), Value::Number(january));
        assert_eq!(value(&s, "G5"), Value::Number(23.0));
        assert_eq!(value(&s, "G6"), Value::Number(total), "refresh reads the repaired source, not a stale imported report");
    }
}

/// A report with direct and chained calculated values, followed by an invalid unused header.
fn broken_report_with_calculated_values() -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    for (name, formula) in [("Margin", "=Amount*0.5"), ("DoubleMargin", "=Margin*2")] {
        s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": name, "formula": formula})).unwrap();
    }
    assert_eq!(value(&s, "G6"), Value::Number(40.0));
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    assert_eq!(value(&s, "I6"), Value::Number(40.0));
    s.execute("edit.clearContents", json!({"range": "D1:D3"})).unwrap();
    s
}

/// A valid replacement retains calculated values and chained formulas through refresh and undo.
#[test]
fn repair_preserves_calculated_values_and_their_dependencies() {
    let mut s = broken_report_with_calculated_values();
    // Calculated identity is verifiable only once the old source's headers are complete.
    s.execute("cell.set", json!({"cell":"D1","input":"Unused"})).unwrap();
    let repaired = s.execute("pivot.changeSource", json!({"pivot": "Repair1", "source": REPAIRED_SOURCE})).unwrap();
    assert_eq!(repaired["dropped"], json!([]));
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.values.len(), 3);
    assert_eq!(pt.calculated_fields.len(), 2);
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    assert_eq!(value(&s, "I6"), Value::Number(40.0));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    s.execute("edit.redo", json!({})).unwrap();
    s = reopen(&mut s);
    s.execute("cell.set", json!({"cell": "C2", "input": "19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "G6"), Value::Number(42.0));
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    assert_eq!(value(&s, "I6"), Value::Number(42.0));
}

/// Preserve calculated fields whose names overlap generated date grouping names in XLSX.
#[test]
fn repaired_calculated_value_survives_xlsx_date_group_name_collision() {
    use gridcraft_engine::model::{PivotDateGroup, PivotValueOrigin};

    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Date", "Amount"], [45000, 17], [45366, 23]]})).unwrap();
    s.execute("range.setValues", json!({"range": "I1", "values": [["Date", "Amount"], [45000, 19], [45366, 25]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "source": "Sheet1!$A$1:$B$3", "destination": "Sheet1!D6", "name": "DateRepair",
            "rows": [{"field": "Date", "group": "months"}], "values": ["Amount"]
        }),
    )
    .unwrap();
    // Seed a two-level date hierarchy, then import it from XLSX before repairing it.
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
    let mut years = pt.rows[0].clone();
    years.date_group = PivotDateGroup::Years;
    pt.rows.insert(0, years);
    let mut s = reopen(&mut s);
    s.execute("pivot.calculatedField", json!({"pivot": "DateRepair", "name": "Years", "formula": "=Amount*2"})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot": "DateRepair", "name": "yEaRs2", "formula": "=Years*2", "values": false})).unwrap();

    let definitions = s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields.clone();
    let replacement = "Sheet1!$I$1:$J$3";
    let repair = s.execute("pivot.changeSource", json!({"pivot": "DateRepair", "source": replacement})).unwrap();
    assert_eq!(repair["dropped"], json!([]));
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.calculated_fields, definitions, "the repair must keep both formulas, including the unselected field");
    let total = pt.last_range.unwrap().end.a1();
    assert_eq!(value(&s, &total), Value::Number(88.0));

    let mut s = reopen(&mut s);
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.calculated_fields, definitions, "the export must keep both formulas, including the suffixed name");
    assert!(pt.values.iter().any(|field| field.source_col == "Years" && field.origin == PivotValueOrigin::Calculated));
    assert_eq!(pt.rows.iter().map(|field| field.date_group).collect::<Vec<_>>(), [PivotDateGroup::Years, PivotDateGroup::Months]);
    assert_eq!(pivot_source(&s, "DateRepair"), replacement);
    s.execute("cell.set", json!({"cell": "J2", "input": "23"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "DateRepair"})).unwrap();
    assert_eq!(value(&s, &total), Value::Number(96.0));
}

/// A formatted number can pass repair and still shadow a calculated dependency in the XLSX cache.
#[test]
fn repaired_calculated_dependency_cannot_be_shadowed_by_raw_xlsx_header() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "1", "formula": "=Amount*2", "values": false})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "Double", "formula": "='1'*2"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range": "I1", "values": [["Month", "Status", "Amount", 1], ["2026-01", "Open", 19, 8], ["2026-02", "Open", 25, 12]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range": "L1", "code": "0.00"})).unwrap();
    let replacement = "Sheet1!$I$1:$L$3";
    let repair_params = json!({"pivot": "Repair1", "source": replacement});
    let conflict = "calculated field `1` conflicts with an XLSX source field name";
    assert_eq!(value(&s, "L1"), Value::Number(1.0));
    rejects_without_edit(&mut s, "pivot.changeSource", repair_params.clone(), conflict);
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);

    s.execute("cell.set", json!({"cell": "L1", "input": "Units"})).unwrap();
    let repaired = s.execute("pivot.changeSource", repair_params).unwrap();
    assert_eq!(repaired["dropped"], json!([]));
    assert_eq!(pivot_source(&s, "Repair1"), replacement);
    assert_eq!(value(&s, "H6"), Value::Number(176.0), "the repaired pivot uses the calculated dependency");

    // A later worksheet edit can create the same collision without running Change Data Source.
    s.execute("cell.set", json!({"cell": "L1", "input": "1"})).unwrap();
    let d = s.doc().unwrap();
    let before = Arc::clone(&d.wb);
    let definitions = d.wb.active().unwrap().pivots[0].calculated_fields.clone();
    let history = (d.undo.len(), d.redo.len(), d.is_dirty());
    let error = match s.execute("file.saveBytes", json!({"format": "xlsx"})) {
        Err(error) => error.to_string(),
        Ok(saved) => {
            let mut reopened = Session::new();
            reopened.execute("file.open", json!({"name": "numeric-header.xlsx", "base64": saved["base64"]})).unwrap();
            let pt = &reopened.doc().unwrap().wb.active().unwrap().pivots[0];
            panic!("XLSX save succeeded with a conflicting cache name; reopened definitions: {:?}", pt.calculated_fields);
        }
    };
    assert!(error.contains(conflict), "{error}");
    let d = s.doc().unwrap();
    assert!(Arc::ptr_eq(&before, &d.wb));
    assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);

    // A distinct source header lets both formulas round-trip and recalculate normally.
    s.execute("cell.set", json!({"cell": "L1", "input": "Units"})).unwrap();
    let mut s = reopen(&mut s);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields, definitions);
    s.execute("cell.set", json!({"cell": "K2", "input": "23"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(192.0));
}

/// A displayed header may survive repair while disappearing from the XLSX values area.
#[test]
fn xlsx_retained_pivot_source_value_must_bind_to_its_replacement_column() {
    for duplicate in [false, true] {
        let mut s = source();
        s.execute("cell.set", json!({"cell": "C1", "input": "'1.00"})).unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"source": OLD_SOURCE, "destination": "Sheet1!F3", "name": "Repair1", "rows": ["Month"], "values": ["1.00"]}),
        )
        .unwrap();
        s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
        s.execute("range.setValues", json!({"range": "I1", "values": [["Month", 1, "Other"], ["2026-01", 19, 100], ["2026-02", 25, 200]]})).unwrap();
        s.execute("home.numberFormat", json!({"range": "J1", "code": "0.00"})).unwrap();
        if duplicate {
            // The cache can resolve "1.00", but to the other column.
            s.execute("cell.set", json!({"cell": "K1", "input": "'1.00"})).unwrap();
        }
        let replacement = json!({"pivot": "Repair1", "source": "Sheet1!$I$1:$K$3"});
        rejects_without_edit(&mut s, "pivot.changeSource", replacement.clone(), "cannot keep its XLSX source field binding");
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "G6"), Value::Number(40.0));

        s.execute("cell.set", json!({"cell": "K1", "input": "Other"})).unwrap();
        s.execute("cell.set", json!({"cell": "J1", "input": "'1.00"})).unwrap();
        let repaired = s.execute("pivot.changeSource", replacement).unwrap();
        assert_eq!(repaired["dropped"], json!([]));
        assert_eq!(value(&s, "G6"), Value::Number(44.0));
        let mut s = reopen(&mut s);
        let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
        assert_eq!(pt.values.len(), 1);
        assert_eq!(pt.values[0].source_col, "1.00");
        s.execute("cell.set", json!({"cell": "J2", "input": "27"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
        assert_eq!(value(&s, "G6"), Value::Number(52.0));

        // A later worksheet edit can lose the binding or redirect it to another column.
        s.execute("cell.set", json!({"cell": "J1", "input": "1"})).unwrap();
        if duplicate {
            s.execute("cell.set", json!({"cell": "K1", "input": "'1.00"})).unwrap();
        }
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "cannot keep its XLSX source field binding");

        // A genuine rename can leave a stale value name rather than an inconsistent binding.
        s.execute("cell.set", json!({"cell": "J1", "input": "Renamed"})).unwrap();
        s.execute("cell.set", json!({"cell": "K1", "input": "Other"})).unwrap();
        s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    }
}

/// A filter lost or redirected through a raw XLSX header would silently include excluded records.
#[test]
fn repair_integrity_preserves_filter_column_and_selection_in_xlsx() {
    let mut s = source();
    s.execute("cell.set", json!({"cell": "B1", "input": "'1.00"})).unwrap();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.filter", json!({"pivot": "Repair1", "field": "1.00", "selected": ["Open"]})).unwrap();
    let filters = s.doc().unwrap().wb.active().unwrap().pivots[0].filters.clone();
    s.execute("edit.clearContents", json!({"range": "D1"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range": "I1", "values": [["Month", 1, "Amount", "Other"], ["Jan", "Open", 19, "Closed"], ["Feb", "Closed", 25, "Open"]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range": "J1", "code": "0.00"})).unwrap();
    let replacement = json!({"pivot": "Repair1", "source": "Sheet1!$I$1:$L$3"});
    let reason = "filter `1.00` cannot keep its XLSX source field binding";
    // First the cache has no such field, then a different column claims the name.
    for label in ["Other", "'1.00"] {
        s.execute("cell.set", json!({"cell": "L1", "input": label})).unwrap();
        rejects_without_edit(&mut s, "pivot.changeSource", replacement.clone(), reason);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters, filters);
    }
    s.execute("cell.set", json!({"cell": "L1", "input": "Other"})).unwrap();
    s.execute("cell.set", json!({"cell": "J1", "input": "'1.00"})).unwrap();
    let repaired = s.execute("pivot.changeSource", replacement.clone()).unwrap();
    assert_eq!(repaired["dropped"], json!([]));
    assert_eq!(value(&s, "G5"), Value::Number(19.0));
    let mut s = reopen(&mut s);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters, filters);
    s.execute("cell.set", json!({"cell": "K2", "input": "27"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    assert_eq!(value(&s, "F5"), Value::text("Grand Total"));
    assert_eq!(value(&s, "G5"), Value::Number(27.0));

    // Later edits can reintroduce the mismatch, even with no ordinary values left.
    s.execute("cell.set", json!({"cell": "J1", "input": "1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "J1", "code": "0.00"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
    s.execute("pivot.removeField", json!({"pivot": "Repair1", "field": "Amount", "area": "values"})).unwrap();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), reason);
    s.execute("cell.set", json!({"cell": "J1", "input": "Status"})).unwrap();
    let repaired = s.execute("pivot.changeSource", replacement).unwrap();
    assert_eq!(repaired["dropped"], json!(["1.00"]));
    assert!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters.is_empty());
    let mut s = reopen(&mut s);
    assert!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters.is_empty());
    s.execute("pivot.refresh", json!({"pivot": "Repair1"})).unwrap();
    let months = [value(&s, "F4"), value(&s, "F5")];
    assert!(months.contains(&Value::text("Jan")) && months.contains(&Value::text("Feb")));
}

/// XLSX must preserve definitions even if the Values area uses only source columns.
#[test]
fn xlsx_retained_pivot_unselected_calculation_cannot_be_shadowed() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot": "Repair1", "name": "1", "formula": "=Amount*2", "values": false})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "D1", "code": "0.00"})).unwrap();
    let definitions = s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields.clone();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format": "xlsx"}), "calculated field `1` conflicts with an XLSX source field name");
    s.execute("cell.set", json!({"cell": "D1", "input": "Units"})).unwrap();
    let mut s = reopen(&mut s);
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.calculated_fields, definitions, "XLSX must preserve the unselected calculation");
    assert_eq!(pt.values.len(), 1, "the calculation stayed outside the Values area");
    s.execute("pivot.addField", json!({"pivot": "Repair1", "field": "1", "area": "values"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(80.0));
}

/// Reject replacement headers that shadow calculated fields, or break their dependencies.
#[test]
fn repair_rejects_calculated_field_collisions_and_invalid_dependencies_atomically() {
    for (headers, message) in [
        (["Month", "Amount", "Margin", "Unused"], "source header conflicts with calculated field"),
        (["Month", "Amount", "mArGiN", "Unused"], "source header conflicts with calculated field"),
        (["Month", "Amount", " Margin", "Margin "], "source header conflicts with calculated field"),
        (["Month", "Status", "Other", "Unused"], "is invalid with this source"),
    ] {
        let mut s = broken_report_with_calculated_values();
        // Complete the old headers so the identity guard cannot satisfy these assertions.
        s.execute("cell.set", json!({"cell": "D1", "input": "Unused"})).unwrap();
        s.execute("range.setValues", json!({"range": "Q1", "values": [headers, ["2026-01", "17", "999", "1000"], ["2026-02", "23", "999", "1000"]]}))
            .unwrap();
        s.execute("cell.set", json!({"cell": "Z20", "input": "temporary"})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot": "Repair1", "source": "Sheet1!$Q$1:$T$3"}), message);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        assert_eq!(value(&s, "I6"), Value::Number(40.0));
    }
}

/// A source field renamed like an existing calculation cannot silently become that calculation.
#[test]
fn repair_distinguishes_recorded_and_ambiguous_previous_source_values() {
    for duplicate in [false, true] {
        let mut s = source();
        let old_source = if duplicate {
            s.execute("range.setValues", json!({"range":"E1","values":[["Extra"],[10],[20]]})).unwrap();
            "Sheet1!$A$1:$E$3"
        } else {
            OLD_SOURCE
        };
        add_report(&mut s, old_source, "Repair1", "G10");
        let name = if duplicate { "Unused2" } else { "Margin" };
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":name,"formula":"=Amount*0.5","values":false})).unwrap();
        if duplicate {
            s.execute("cell.set", json!({"cell":"E1","input":"Unused"})).unwrap();
        } else {
            s.execute("range.setValues", json!({"range":"D1","values":[["Margin"],[10],[20]]})).unwrap();
        }
        s.execute("pivot.addField", json!({"pivot":"Repair1","field":name,"area":"values"})).unwrap();
        assert_eq!(value(&s, "I13"), Value::Number(30.0), "the retained value currently uses source records");
        explicit_values::assert_column_dropped(&mut s, "source");
        let mut s = legacy_integrity::native(&mut s, true);
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
        assert_eq!(pivot_source(&s, "Repair1"), old_source);
        assert_eq!(value(&s, "I13"), Value::Number(30.0));
    }
}

/// A stored name can still refer to the former source column after spaces are added to its header.
#[test]
fn repair_distinguishes_value_origins_when_previous_source_header_has_spaces() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "G10");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5","values":false})).unwrap();
    s.execute("range.setValues", json!({"range":"D1","values":[["Margin"],[10],[20]]})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Margin","area":"values"})).unwrap();
    s.execute("range.setValues", json!({"range":"D1","values":[[" Margin "]]})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "I13"), Value::Number(30.0));

    explicit_values::assert_column_dropped(&mut s, "range");
    let mut s = legacy_integrity::native(&mut s, true);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_eq!(value(&s, "I13"), Value::Number(30.0));
}

/// A selected source column remains a source value after a nonblank header rename.
#[test]
fn repair_drops_the_selected_source_value_after_a_nonblank_rename() {
    for (header, imported, parameter) in [("Margin", false, "source"), (" Margin ", true, "range")] {
        let mut s = source();
        add_report(&mut s, OLD_SOURCE, "Repair1", "G10");
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5","values":false})).unwrap();
        s.execute("range.setValues", json!({"range":"D1","values":[[header],[10],[20]]})).unwrap();
        s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Margin","area":"values","name":"Selected margin"})).unwrap();
        if imported {
            s = reopen(&mut s);
        }
        let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
        assert_eq!(pt.calculated_fields[0].name, "Margin");
        assert_eq!(pt.values[1].source_col, header);
        s.execute("range.setValues", json!({"range":"D1","values":[["Renamed"]]})).unwrap();
        assert_eq!(value(&s, "I13"), Value::Number(30.0));

        let mut params = json!({"pivot":"Repair1"});
        params[parameter] = json!(REPAIRED_SOURCE);
        let repaired = s.execute("pivot.changeSource", params).unwrap();
        assert_eq!(repaired["dropped"], json!([header]));
        assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
        assert_eq!(value(&s, "H13"), Value::Number(40.0));
        assert_eq!(value(&s, "I13"), Value::Empty);
        assert_eq!(value(&s, "D1"), Value::text("Renamed"));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(value(&s, "I13"), Value::Number(30.0));
        // XLSX must not serialize the unresolved source value as a calculation.
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "ambiguous binding for value `Selected margin`");
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
        assert_eq!(value(&s, "I13"), Value::Empty);
    }
}

/// A workbook saved without value origins cannot confirm a matching calculated name.
#[test]
fn repair_does_not_guess_legacy_calculated_value_origin() {
    let mut s = broken_report_with_calculated_values();
    s.execute("cell.set", json!({"cell":"D1","input":"Unused"})).unwrap();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let v = &mut wb.sheet_mut(0).unwrap().pivots[0].values[1];
    let mut legacy = serde_json::to_value(&*v).unwrap();
    legacy.as_object_mut().unwrap().remove("origin").unwrap();
    *v = serde_json::from_value(legacy).unwrap();

    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "ambiguous binding for value");
}

/// Imported definitions with space aliases still need their own formula validation.
#[test]
fn repair_validates_each_imported_calculated_definition() {
    let mut s = broken_report_with_calculated_values();
    s.execute("cell.set", json!({"cell":"D1","input":"Unused"})).unwrap();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
    pt.calculated_fields.push(gridcraft_engine::model::PivotCalcField { name: "Margin ".into(), formula: "='Missing Field'".into() });
    let expected_fields = pt.calculated_fields.clone();
    let mut s = reopen(&mut s);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields, expected_fields);
    assert_eq!(value(&s, "I6"), Value::Number(40.0));
    s.execute("cell.set", json!({"cell":"Z20","input":"redo branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();

    rejects_without_edit(
        &mut s,
        "pivot.changeSource",
        json!({"pivot":"Repair1","source":REPAIRED_SOURCE}),
        "calculated field `Margin ` is invalid with this source",
    );
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
    assert_eq!(value(&s, "I6"), Value::Number(40.0));
    assert!(!s.doc().unwrap().is_dirty());
}

/// Missing source metadata must not make the repair guess whether a value is calculated.
#[test]
fn repair_does_not_guess_calculated_identity_after_source_name_is_deleted() {
    let mut s = source();
    s.execute("formulas.defineName", json!({"name":"SourceData","refersTo":OLD_SOURCE})).unwrap();
    add_report(&mut s, "SourceData", "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5"})).unwrap();
    s.execute("formulas.deleteName", json!({"name":"SourceData"})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    assert_eq!(pivot_source(&s, "Repair1"), "SourceData");
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
}

/// Clearing a renamed source header must not turn a retained source value into a calculation.
#[test]
fn repair_distinguishes_value_origins_after_clearing_a_colliding_header() {
    for duplicate in [false, true] {
        for parameter in ["source", "range"] {
            let mut s = source();
            let old_source = if duplicate {
                s.execute("range.setValues", json!({"range":"E1","values":[["Extra"],[10],[20]]})).unwrap();
                "Sheet1!$A$1:$E$3"
            } else {
                OLD_SOURCE
            };
            add_report(&mut s, old_source, "Repair1", "G10");
            let name = if duplicate { "Unused2" } else { "Margin" };
            s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":name,"formula":"=Amount*0.5","values":false})).unwrap();
            let header = if duplicate { "E1" } else { "D1" };
            if duplicate {
                s.execute("cell.set", json!({"cell":header,"input":"Unused"})).unwrap();
            } else {
                s.execute("range.setValues", json!({"range":"D1","values":[["Margin"],[10],[20]]})).unwrap();
            }
            s.execute("pivot.addField", json!({"pivot":"Repair1","field":name,"area":"values"})).unwrap();
            assert_eq!(value(&s, "I13"), Value::Number(30.0));
            s.execute("edit.clearContents", json!({"range":header})).unwrap();
            explicit_values::assert_column_dropped(&mut s, parameter);
            let mut s = legacy_integrity::native(&mut s, true);
            s.execute("cell.set", json!({"cell":"Z20","input":"redo branch"})).unwrap();
            s.execute("edit.undo", json!({})).unwrap();
            let saved = s.doc().unwrap().saved.clone();
            let dirty = s.doc().unwrap().is_dirty();
            let mut params = json!({"pivot":"Repair1"});
            params[parameter] = json!(REPAIRED_SOURCE);
            rejects_without_edit(&mut s, "pivot.changeSource", params, "cannot identify calculated field");
            assert_eq!(pivot_source(&s, "Repair1"), old_source);
            assert_eq!(value(&s, "I13"), Value::Number(30.0), "source total must not become the calculated total of 20");
            assert!(Arc::ptr_eq(&saved, &s.doc().unwrap().saved));
            assert_eq!(s.doc().unwrap().is_dirty(), dirty);
            assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values.len(), 2);
        }
    }
}

/// Incomplete headers cannot prove calculated identity even when the cleared field looks unused.
#[test]
fn repair_refuses_incomplete_old_headers_with_selected_calculations() {
    let mut s = broken_report_with_calculated_values();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    assert_eq!(value(&s, "I6"), Value::Number(40.0));
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
}

/// Exercise the pre-existing redo edit and, for modified imports, the retained undo edit.
fn assert_repair_history_still_works(s: &mut Session, dirty: bool) {
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(s, "Z20"), Value::text("redo branch"));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(s, "Z20"), Value::Empty);
    if dirty {
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(value(s, "Z19"), Value::Empty);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(value(s, "Z19"), Value::text("retained edit"));
    }
}

/// Imported cyclic calculations reject source replacement without altering data or either history branch.
#[test]
fn repair_rejects_imported_cyclic_calculated_fields_without_changing_data_or_history() {
    for (direct_cycle, parameter, dirty) in [
        (false, "source", false),
        (false, "source", true),
        (false, "range", false),
        (false, "range", true),
        (true, "source", false),
        (true, "source", true),
        (true, "range", false),
        (true, "range", true),
    ] {
        let mut original = broken_report_with_calculated_values();
        original.execute("cell.set", json!({"cell": "D1", "input": "Unused"})).unwrap();
        // Build hostile but entirely fictional import metadata. The command API rejects
        // cycles at creation time; XLSX can supply them directly while retaining cached cells.
        let wb = Arc::make_mut(&mut original.doc_mut().unwrap().wb);
        let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
        pt.calculated_fields[0].formula = if direct_cycle { "=Margin*2" } else { "=DoubleMargin" }.into();
        pt.calculated_fields[1].formula = "=Margin*2".into();
        let expected_fields = pt.calculated_fields.clone();
        let mut s = reopen(&mut original);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields, expected_fields);
        assert!(!s.doc().unwrap().is_dirty(), "the generated XLSX starts as a saved workbook");
        assert_report(&s, "G6");
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        assert_eq!(value(&s, "I6"), Value::Number(40.0));
        if dirty {
            s.execute("cell.set", json!({"cell": "Z19", "input": "retained edit"})).unwrap();
        }
        s.execute("cell.set", json!({"cell": "Z20", "input": "redo branch"})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        let saved = s.doc().unwrap().saved.clone();
        assert_eq!(s.doc().unwrap().is_dirty(), dirty);
        assert!(!s.doc().unwrap().redo.is_empty());
        if dirty {
            assert!(!s.doc().unwrap().undo.is_empty());
        }
        let mut params = json!({"pivot": "Repair1"});
        params[parameter] = json!(REPAIRED_SOURCE);
        rejects_without_edit(&mut s, "pivot.changeSource", params, "calculated field `Margin` refers to itself through its formula");
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].calculated_fields, expected_fields);
        assert_report(&s, "G6");
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        assert_eq!(value(&s, "I6"), Value::Number(40.0));
        assert_eq!(value(&s, "C2"), Value::Number(17.0));
        assert_eq!(value(&s, "C3"), Value::Number(23.0));
        assert_eq!(value(&s, "Z19"), if dirty { Value::text("retained edit") } else { Value::Empty });
        assert_eq!(value(&s, "Z20"), Value::Empty);
        assert!(Arc::ptr_eq(&saved, &s.doc().unwrap().saved));
        assert_eq!(s.doc().unwrap().is_dirty(), dirty);
        assert_repair_history_still_works(&mut s, dirty);
        assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);
        assert_report(&s, "G6");
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        assert_eq!(value(&s, "I6"), Value::Number(40.0));
        assert!(Arc::ptr_eq(&saved, &s.doc().unwrap().saved));
        assert_eq!(s.doc().unwrap().is_dirty(), dirty);
    }
}
