//! Region changes recalculate formula dates without changing canonical command input.

use gridcraft_engine::core::{CellError, CellRef, DateSystem, Value};
use gridcraft_engine::{Session, Target};
use serde_json::json;
use std::sync::Arc;

/// Read a calculated cell in the active sheet.
fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

/// Produce a clean, opened workbook whose formula depends on the regional date order.
fn clean_workbook() -> Session {
    let mut source = Session::new();
    source.new_workbook();
    source.execute("cell.set", json!({"cell": "A1", "input": "=DATEVALUE(\"02/01/2026\")"})).unwrap();
    source.execute("cell.set", json!({"cell": "A2", "input": "=DAY(A1)"})).unwrap();
    let saved = source.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "regional-dates.xlsx", "base64": saved["base64"]})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    s
}

#[test]
/// Accept canonical region aliases and reject unknown tags without changing existing values.
fn region_command_validates_tags_and_works_before_a_document_is_created() {
    let mut s = Session::new();
    assert_eq!(s.execute("app.region", json!({})).unwrap()["region"], "en-US");
    assert_eq!(s.execute("app.region", json!({"region": "it_IT"})).unwrap()["region"], "it-IT");
    assert_eq!(s.execute("app.region", json!({"region": null})).unwrap()["region"], "it-IT");
    for invalid in [json!(42), json!(true), json!([]), json!({})] {
        assert!(s.execute("app.region", json!({"region": invalid})).is_err());
        assert_eq!(s.region().tag, "it-IT");
    }
    for invalid in ["", "xx-YY", "it-IT-extra"] {
        assert!(s.execute("app.region", json!({"region": invalid})).is_err());
        assert_eq!(s.execute("app.region", json!({})).unwrap()["region"], "it-IT");
    }
    s.new_workbook();
    assert_eq!(s.doc().unwrap().wb.region.tag, "it-IT");
    s.execute("cell.set", json!({"cell": "A1", "input": "=DATEVALUE(\"13/01/2026\")"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Number(46035.0));
    for invalid in ["", "xx-YY"] {
        assert!(s.set_region(invalid).is_err());
        assert_eq!(s.region().tag, "it-IT");
        assert_eq!(value(&s, "A1"), Value::Number(46035.0));
    }
}

#[test]
/// Recalculate every open document while retaining each document's existing saved state.
fn region_changes_recalculate_dependents_and_preserve_clean_and_dirty_documents() {
    let mut s = clean_workbook();
    let clean_index = 0;
    s.new_workbook();
    let dirty_index = s.documents().len() - 1;
    s.execute("cell.set", json!({"cell": "A1", "input": "=DATEVALUE(\"02/01/2026\")"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "=DAY(A1)"})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
    for (region, expected, day) in [("it-IT", 46024.0, 2.0), ("en-US", 46054.0, 1.0), ("en-GB", 46024.0, 2.0)] {
        s.set_region(region).unwrap();
        for index in [clean_index, dirty_index] {
            s.set_active(index);
            assert_eq!(s.doc().unwrap().wb.region.tag, region);
            assert_eq!(value(&s, "A1"), Value::Number(expected));
            assert_eq!(value(&s, "A2"), Value::Number(day));
            assert_eq!(s.doc().unwrap().is_dirty(), index == dirty_index);
        }
    }
}

#[test]
/// Keep history snapshots on the current region and preserve undo's return to the save point.
fn undo_and_redo_keep_the_current_region_and_the_original_save_point() {
    let mut s = clean_workbook();
    s.execute("cell.set", json!({"cell": "B1", "input": "5"})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
    s.set_region("it-IT").unwrap();
    assert!(s.doc().unwrap().is_dirty());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Empty);
    assert_eq!(value(&s, "A1"), Value::Number(46024.0));
    assert_eq!(value(&s, "A2"), Value::Number(2.0));
    assert_eq!(s.doc().unwrap().wb.region.tag, "it-IT");
    assert!(!s.doc().unwrap().is_dirty(), "undo to the saved snapshot stays clean after a region change");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(5.0));
    assert_eq!(value(&s, "A1"), Value::Number(46024.0));
    assert!(s.doc().unwrap().is_dirty());
    s.set_region("en-US").unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Number(46054.0));
    assert_eq!(value(&s, "A2"), Value::Number(1.0));
    assert!(!s.doc().unwrap().is_dirty(), "changing back also preserves the saved snapshot");
    s.set_region("ja-JP").unwrap();
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
/// Keep programmatic cell and range input canonical when formula interpretation changes.
fn canonical_command_input_is_independent_of_the_formula_region() {
    for region in ["it-IT", "ja-JP"] {
        let mut s = Session::new();
        s.set_region(region).unwrap();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "02/01/2026"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "1,234.5"})).unwrap();
        s.execute("cell.set", json!({"cell": "A3", "input": "13/01/2026"})).unwrap();
        s.execute("range.setValues", json!({"range": "B1", "values": [["02/01/2026", "1,234.5"]]})).unwrap();
        assert_eq!(value(&s, "A1"), Value::Number(46054.0), "canonical cell.set in {region}");
        assert_eq!(value(&s, "A2"), Value::Number(1234.5));
        assert_eq!(value(&s, "A3"), Value::text("13/01/2026"));
        assert_eq!(value(&s, "B1"), Value::Number(46054.0), "canonical range.setValues in {region}");
        assert_eq!(value(&s, "C1"), Value::Number(1234.5));
    }
}

#[test]
/// Round-trip F2 editor text through the canonical input parser without changing date serials.
fn editing_an_imported_numeric_date_keeps_its_value_in_every_region() {
    let mut source = Session::new();
    source.new_workbook();
    source.execute("cell.set", json!({"cell": "A1", "input": 46024})).unwrap();
    source.execute("home.numberFormat", json!({"range": "A1", "code": "m/d/yyyy"})).unwrap();
    let saved = source.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    for (region, shown) in [("en-US", "1/2/2026"), ("it-IT", "02/01/2026"), ("ja-JP", "2026/1/2")] {
        let mut s = Session::new();
        s.set_region(region).unwrap();
        s.execute("file.open", json!({"name": "imported-date.xlsx", "base64": saved["base64"]})).unwrap();
        let editor_text = {
            let d = s.doc().unwrap();
            let sh = d.wb.active().unwrap();
            let at = CellRef::parse("A1").unwrap();
            assert_eq!(gridcraft_engine::display::cell_text(&d.wb, sh, at), shown);
            let text = gridcraft_engine::display::edit_text(&d.wb, sh, at);
            assert_eq!(text, shown, "F2 shows the date as the grid does");
            // Enter in the editor respells regional text canonically before `cell.set`.
            gridcraft_engine::core::parse::canonical_typed_input(&text, d.wb.date_system, d.wb.region).unwrap_or(text)
        };
        s.execute("cell.set", json!({"cell": "A1", "input": editor_text})).unwrap();
        assert_eq!(value(&s, "A1"), Value::Number(46024.0), "F2 then Enter in {region}");
    }
}

/// Generate the original date-text source and PivotTable without a binary fixture.
fn datevalue_month_pivot(january_text: &str) -> Session {
    let mut s = Session::new();
    s.set_region("it-IT").unwrap();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [
            ["Date text", "Date", "Month", "Amount"],
            [format!("'{january_text}"), "=DATEVALUE(A2)", "=YEAR(B2)&\"-\"&RIGHT(\"00\"&MONTH(B2),2)", 17],
            ["'02/02/2026", "=DATEVALUE(A3)", "=YEAR(B3)&\"-\"&RIGHT(\"00\"&MONTH(B3),2)", 23]
        ]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"source": "Sheet1!$A$1:$D$3", "destination": "Sheet1!F3", "name": "Months", "rows": ["Month"], "columns": [], "values": ["Amount"]}),
    )
    .unwrap();
    s
}

/// Find a report label and assert its adjacent numeric total.
fn assert_report_value(s: &Session, label: &str, expected: f64) {
    let sh = s.doc().unwrap().wb.active().unwrap();
    let range = sh.pivots[0].last_range.unwrap();
    let found: Vec<_> = range.iter().filter(|c| sh.value(*c) == Value::text(label)).collect();
    assert_eq!(found.len(), 1, "one report row for {label}");
    let at = found[0];
    assert_eq!(sh.value(CellRef::new(at.row, at.col + 1)), Value::Number(expected), "report value for {label}");
}

/// Assert source values, source formulas and all three fictional report totals.
fn assert_datevalue_month_report(s: &Session, january_text: &str, january_serial: f64) {
    for (cell, expected) in [
        ("A2", Value::text(january_text)),
        ("B2", Value::Number(january_serial)),
        ("C2", Value::text("2026-01")),
        ("A3", Value::text("02/02/2026")),
        ("B3", Value::Number(46055.0)),
        ("C3", Value::text("2026-02")),
        ("D2", Value::Number(17.0)),
        ("D3", Value::Number(23.0)),
    ] {
        assert_eq!(value(s, cell), expected, "{january_text}: {cell}");
    }
    assert_report_value(s, "2026-01", 17.0);
    assert_report_value(s, "2026-02", 23.0);
    assert_report_value(s, "Grand Total", 40.0);
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (cell, formula) in [
        ("B2", "DATEVALUE(A2)"),
        ("C2", "YEAR(B2)&\"-\"&RIGHT(\"00\"&MONTH(B2),2)"),
        ("B3", "DATEVALUE(A3)"),
        ("C3", "YEAR(B3)&\"-\"&RIGHT(\"00\"&MONTH(B3),2)"),
    ] {
        assert_eq!(sh.cell(CellRef::parse(cell).unwrap()).unwrap().formula.as_ref().unwrap().text, formula, "{january_text}: {cell}");
    }
}

#[test]
/// Preserve both ambiguous and unambiguous January dates through two XLSX refresh cycles.
fn regional_datevalue_keeps_january_after_xlsx_open_and_pivot_refresh() {
    for (january_text, january_serial) in [("13/01/2026", 46035.0), ("02/01/2026", 46024.0)] {
        let mut s = datevalue_month_pivot(january_text);
        assert_datevalue_month_report(&s, january_text, january_serial);
        for _ in 0..2 {
            let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
            let mut reopened = Session::new();
            reopened.set_region("it-IT").unwrap();
            reopened.execute("file.open", json!({"name": "months.xlsx", "base64": saved["base64"]})).unwrap();
            assert_datevalue_month_report(&reopened, january_text, january_serial);
            assert!(!reopened.doc().unwrap().is_dirty());
            let refreshed = reopened.execute("data.refreshAll", json!({})).unwrap();
            assert_eq!(refreshed, json!({"refreshed": 1, "errors": []}));
            assert_datevalue_month_report(&reopened, january_text, january_serial);
            s = reopened;
        }
    }
}

#[test]
/// Recover the missing January row by changing the region and explicitly refreshing the report.
fn changing_region_recovers_january_without_rewriting_source_formulas() {
    let mut source = datevalue_month_pivot("13/01/2026");
    let saved = source.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "months.xlsx", "base64": saved["base64"]})).unwrap();
    assert_eq!(value(&s, "B2"), Value::Error(CellError::Value));
    s.execute("data.refreshAll", json!({})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(sh.pivots[0].last_range.unwrap().iter().all(|c| sh.value(c) != Value::text("2026-01")));
    s.execute("app.region", json!({"region": "it-IT"})).unwrap();
    assert_eq!(value(&s, "B2"), Value::Number(46035.0));
    let refreshed = s.execute("data.refreshAll", json!({})).unwrap();
    assert_eq!(refreshed, json!({"refreshed": 1, "errors": []}));
    assert_datevalue_month_report(&s, "13/01/2026", 46035.0);
}

#[test]
/// Share regional recalculation and history across windows while preserving their distinct views.
fn region_changes_and_undo_redo_share_one_workbook_between_windows() {
    let mut source = Session::new();
    source.new_workbook();
    for sheet in 0..2 {
        if sheet == 1 {
            source.execute("home.insertSheet", json!({"name": "Second"})).unwrap();
        }
        source.execute("cell.set", json!({"cell": "A1", "input": "=DATEVALUE(\"02/01/2026\")"})).unwrap();
        source.execute("cell.set", json!({"cell": "A2", "input": "=DAY(A1)"})).unwrap();
    }
    let saved = source.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "regional-windows.xlsx", "base64": saved["base64"]})).unwrap();
    let uid = s.doc().unwrap().uid;
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("selection.set", json!({"range": "B4"})).unwrap();
    let first = s.active_window().unwrap();
    let second = s.new_window().unwrap();
    s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    s.execute("selection.set", json!({"range": "D6"})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    s.execute_in(Target::Window(first), "cell.set", json!({"cell": "B1", "input": "5"})).unwrap();
    assert_eq!(s.active_window(), Some(second));
    assert_eq!(s.doc().unwrap().undo.len(), 1);
    s.execute("app.region", json!({"region": "it-IT"})).unwrap();
    assert_eq!(s.active_window(), Some(second));
    assert_eq!(s.documents().len(), 1);
    assert_eq!(s.windows().len(), 2);
    assert!(s.windows().iter().all(|w| w.doc_uid == uid));
    assert_eq!(s.doc().unwrap().undo.len(), 1, "a region change is not a workbook edit");
    let regional = s.doc().unwrap().wb.clone();
    for (window, sheet, selection) in [(first, 0, "B4"), (second, 1, "D6")] {
        s.activate_window(window);
        let d = s.doc().unwrap();
        assert_eq!(d.wb.active_sheet(), sheet);
        assert_eq!(d.selection.a1(), selection);
        assert_eq!(d.wb.region.tag, "it-IT");
        assert!(Arc::ptr_eq(&regional, &d.wb), "switching windows must retain the shared regional workbook");
        assert_eq!(value(&s, "A1"), Value::Number(46024.0));
        assert_eq!(value(&s, "A2"), Value::Number(2.0));
        assert!(d.is_dirty());
    }
    for (command, expected_edit, dirty) in [("edit.undo", Value::Empty, false), ("edit.redo", Value::Number(5.0), true)] {
        s.execute_in(Target::Window(first), command, json!({})).unwrap();
        assert_eq!(s.active_window(), Some(second), "a command routed to the other window restores the active window");
        let d = s.doc().unwrap();
        assert_eq!(d.uid, uid);
        assert_eq!(d.wb.region.tag, "it-IT");
        assert_eq!(d.is_dirty(), dirty);
        assert_eq!(d.wb.sheets[0].value(CellRef::parse("B1").unwrap()), expected_edit);
        assert_eq!(d.wb.sheets[1].value(CellRef::parse("B1").unwrap()), Value::Empty);
        for sheet in &d.wb.sheets {
            assert_eq!(sheet.value(CellRef::parse("A1").unwrap()), Value::Number(46024.0));
            assert_eq!(sheet.value(CellRef::parse("A2").unwrap()), Value::Number(2.0));
        }
    }
}

/// Verify that a rolled-back document uses the active region for both the formula and its dependent.
fn assert_italian_group_state(s: &Session, dirty: bool, undo: usize, redo: usize) {
    let d = s.doc().unwrap();
    assert_eq!(s.region().tag, "it-IT");
    assert_eq!(d.wb.region.tag, "it-IT");
    assert_eq!(value(s, "A1"), Value::Number(46024.0));
    assert_eq!(value(s, "A2"), Value::Number(2.0));
    assert_eq!(d.is_dirty(), dirty);
    assert_eq!((d.undo.len(), d.redo.len()), (undo, redo));
}

/// A runtime-only region change preserves clean or dirty content and creates no undo step.
#[test]
fn region_only_groups_preserve_saved_state_and_history() {
    for dirty in [false, true] {
        for rollback in [false, true] {
            let mut s = clean_workbook();
            if dirty {
                s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
            }
            let token = s.group_begin("Region only").unwrap();
            s.execute("app.region", json!({"region":"it-IT"})).unwrap();
            if rollback {
                s.group_rollback(token).unwrap();
            } else {
                assert!(!s.group_end(token).unwrap());
            }
            assert_italian_group_state(&s, dirty, usize::from(dirty), 0);
        }
    }
}

/// Failed grouped edits restore a clean snapshot under the new region and retain pre-existing redo.
#[test]
fn region_group_rollback_restores_clean_snapshot_and_redo() {
    let mut s = clean_workbook();
    s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("selection.set", json!({"range":"D4"})).unwrap();
    let token = s.group_begin("Discarded edit").unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":9})).unwrap();
    s.execute("selection.set", json!({"range":"F8"})).unwrap();
    s.execute("app.region", json!({"region":"it-IT"})).unwrap();
    s.group_rollback(token).unwrap();
    assert_eq!(value(&s, "C1"), Value::Empty);
    assert_eq!(s.doc().unwrap().selection.a1(), "D4");
    assert_italian_group_state(&s, false, 0, 1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(5.0));
    assert_italian_group_state(&s, true, 1, 0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_italian_group_state(&s, false, 0, 1);
}

/// Rolling back a group on an already edited workbook keeps its edit and original save point.
#[test]
fn region_group_rollback_preserves_dirty_history_and_undo_save_point() {
    let mut s = clean_workbook();
    s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
    let token = s.group_begin("Discarded later edit").unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":9})).unwrap();
    s.execute("app.region", json!({"region":"it-IT"})).unwrap();
    s.group_rollback(token).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(5.0));
    assert_eq!(value(&s, "C1"), Value::Empty);
    assert_italian_group_state(&s, true, 1, 0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_italian_group_state(&s, false, 0, 1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_italian_group_state(&s, true, 1, 0);
}

/// Nested rollback keeps the outer group's snapshot identity and avoids a spurious outer undo step.
#[test]
fn nested_region_group_rollback_keeps_outer_group_clean() {
    let mut s = clean_workbook();
    let outer = s.group_begin("Outer").unwrap();
    let inner = s.group_begin("Inner").unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
    s.execute("app.region", json!({"region":"it-IT"})).unwrap();
    s.group_rollback(inner).unwrap();
    assert_italian_group_state(&s, false, 0, 0);
    assert!(!s.group_end(outer).unwrap());
    assert_italian_group_state(&s, false, 0, 0);
}

/// Region changes keep completed group edits undoable as one step without undoing application options.
#[test]
fn committed_region_group_undo_redo_preserves_save_point() {
    let mut s = clean_workbook();
    let token = s.group_begin("Two edits").unwrap();
    s.execute("app.region", json!({"region":"it-IT"})).unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":9})).unwrap();
    assert!(s.group_end(token).unwrap());
    assert_italian_group_state(&s, true, 1, 0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Empty);
    assert_eq!(value(&s, "C1"), Value::Empty);
    assert_italian_group_state(&s, false, 0, 1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(5.0));
    assert_eq!(value(&s, "C1"), Value::Number(9.0));
    assert_italian_group_state(&s, true, 1, 0);
}

/// A real save inside a group remains the save point after rollback; reverting saved edits is dirty.
#[test]
fn region_group_rollback_retains_a_save_performed_inside_the_group() {
    let path = std::env::temp_dir().join(format!("gridcraft-region-group-save-{}.xlsx", std::process::id()));
    assert!(!path.exists(), "synthetic test path must be unused");
    let mut s = clean_workbook();
    s.execute("file.save", json!({"path":path})).unwrap();
    let token = s.group_begin("Saved then rolled back").unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":5})).unwrap();
    s.execute("app.region", json!({"region":"it-IT"})).unwrap();
    s.execute("file.save", json!({"path":path})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    s.group_rollback(token).unwrap();
    assert_eq!(value(&s, "B1"), Value::Empty);
    assert_italian_group_state(&s, true, 0, 0);
    let mut reopened = Session::new();
    reopened.set_region("it-IT").unwrap();
    reopened.execute("file.open", json!({"path":path})).unwrap();
    assert_eq!(value(&reopened, "B1"), Value::Number(5.0), "rollback must not change the saved file");
    s.execute("file.save", json!({"path":path})).unwrap();
    assert_italian_group_state(&s, false, 0, 0);
    std::fs::remove_file(path).unwrap();
}

/// The grouped error path rolls back edits while preserving a deliberately changed application region.
#[test]
fn failed_grouped_action_keeps_region_and_restores_clean_content() {
    let mut s = clean_workbook();
    let error = s.grouped("Failed action", |s| {
        s.execute("cell.set", json!({"cell":"B1","input":5}))?;
        s.execute("app.region", json!({"region":"it-IT"}))?;
        s.execute("cell.set", json!({"cell":"invalid-cell","input":9}))
    });
    assert!(error.is_err());
    assert_eq!(value(&s, "B1"), Value::Empty);
    assert_italian_group_state(&s, false, 0, 0);
}

/// A stored region-only script is not a content edit, even inside an undoable outer command.
#[test]
fn region_only_script_preserves_clean_state_without_an_undo_step() {
    let mut source = clean_workbook();
    source
        .execute(
            "automate.newScript",
            json!({"name":"Italian dates", "commands":[
                {"command":"app.region","params":{"region":"it-IT"}}
            ]}),
        )
        .unwrap();
    let bytes = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name":"fictional-region-script.xlsx","base64":bytes["base64"]})).unwrap();
    assert!(s.execute("automate.runScript", json!({"name":"Italian dates"})).is_err(), "imported scripts still require explicit trust");
    s.execute("automate.runScript", json!({"name":"Italian dates","trusted":true})).unwrap();
    assert_italian_group_state(&s, false, 0, 0);
    assert!(s.execute("edit.undo", json!({})).is_err(), "a region-only script must not manufacture an Undo entry");
    assert_italian_group_state(&s, false, 0, 0);
}

/// A script combining a regional option and a real edit preserves genuine content history.
#[test]
fn regional_script_with_content_edits_keeps_undo_and_save_point() {
    for region_first in [false, true] {
        let mut source = clean_workbook();
        let mut steps =
            vec![json!({"command":"app.region","params":{"region":"it-IT"}}), json!({"command":"cell.set","params":{"cell":"B1","input":5}})];
        if !region_first {
            steps.reverse();
        }
        source.execute("automate.newScript", json!({"name":"Regional edit", "commands":steps})).unwrap();
        let bytes = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        let mut s = Session::new();
        s.execute("file.open", json!({"name":"fictional-region-edit.xlsx","base64":bytes["base64"]})).unwrap();
        s.execute("automate.runScript", json!({"name":"Regional edit","trusted":true})).unwrap();
        assert_eq!(value(&s, "B1"), Value::Number(5.0));
        // Ordinary script history retains the existing command grouping behavior.
        s.execute("edit.undo", json!({"steps":s.doc().unwrap().undo.len()})).unwrap();
        assert_eq!(value(&s, "B1"), Value::Empty);
        assert!(!s.doc().unwrap().is_dirty());
        assert_eq!(s.doc().unwrap().wb.region.tag, "it-IT");
        assert_eq!(value(&s, "A1"), Value::Number(46024.0));
    }
}

#[test]
/// F2 text for a date cell reads back to the same date through the regional entry path.
fn a_date_shown_like_a_grouped_number_is_edited_as_an_iso_date() {
    let mut s = Session::new();
    s.set_region("de-DE").unwrap();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": 1})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "d\".000\""})).unwrap();
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    let at = CellRef::parse("A1").unwrap();
    assert_eq!(gridcraft_engine::display::cell_text(&d.wb, sh, at), "1.000");
    assert_eq!(gridcraft_engine::display::edit_text(&d.wb, sh, at), "1900-01-01", "1.000 would read back as 1000 in de-DE");
}

#[test]
/// F2 on a number in a Text-formatted cell shows its canonical spelling, not regional marks.
fn a_text_formatted_number_is_edited_canonically() {
    let mut s = Session::new();
    s.set_region("de-DE").unwrap();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "1.234"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "@"})).unwrap();
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert_eq!(gridcraft_engine::display::edit_text(&d.wb, sh, CellRef::parse("A1").unwrap()), "1.234");
}

fn german() -> Session {
    let mut s = Session::new();
    s.set_region("de-DE").unwrap();
    s.new_workbook();
    s
}

fn values(s: &Session, cells: &[&str]) -> Vec<Value> {
    cells.iter().map(|c| value(s, c)).collect()
}

fn date(y: i64, m: i64, d: i64) -> Value {
    Value::Number(gridcraft_engine::core::date::serial_from_ymd(DateSystem::D1900, y, m, d).unwrap())
}

#[test]
fn regional_paste_and_text_to_columns_read_the_regions_numbers_and_dates() {
    let german_values = [Value::Number(1234.5), date(2026, 2, 3), Value::Number(0.125), Value::text("1.5.x")];
    let mut s = german();
    s.execute("edit.paste", json!({"at": "A1", "text": "1.234,50\t3.2.2026\t12,5 %\t1.5.x", "regional": true})).unwrap();
    assert_eq!(values(&s, &["A1", "B1", "C1", "D1"]), german_values);
    s.execute("home.numberFormat", json!({"range": "A2", "code": "@"})).unwrap();
    s.execute("edit.paste", json!({"at": "A2", "text": "1.234,50", "regional": true})).unwrap();
    assert_eq!(value(&s, "A2"), Value::text("1.234,50"), "a Text cell keeps what is pasted");
    s.execute("cell.set", json!({"cell": "A3", "input": "1.234,50;3.2.2026"})).unwrap();
    s.execute("cell.set", json!({"cell": "A4", "input": "1.5"})).unwrap();
    s.execute("data.textToColumns", json!({"range": "A3:A4", "delimiters": [";"], "regional": true})).unwrap();
    assert_eq!(values(&s, &["A3", "B3"]), german_values[..2]);
    assert_eq!(value(&s, "A4"), Value::Number(1.5), "a number stays the number it is");
}

#[test]
fn paste_and_text_to_columns_stay_en_us_for_automation() {
    let mut s = german();
    s.execute("edit.paste", json!({"at": "A1", "text": "1,234.5\t3/2/2026"})).unwrap();
    assert_eq!(values(&s, &["A1", "B1"]), [Value::Number(1234.5), date(2026, 3, 2)]);
    s.execute("cell.set", json!({"cell": "A2", "input": "1,234.5;3/2/2026"})).unwrap();
    s.execute("data.textToColumns", json!({"range": "A2", "delimiters": [";"]})).unwrap();
    assert_eq!(values(&s, &["A2", "B2"]), [Value::Number(1234.5), date(2026, 3, 2)]);
    assert_eq!(s.execute("edit.copy", json!({"range": "A1"})).unwrap()["text"], "1,234.50\n");
}

/// 1.234 written the en-US way would come back as 1234.
#[test]
fn a_regional_copy_pastes_into_another_window_as_the_same_values() {
    for region in ["en-US", "en-GB", "de-DE", "de-CH", "fr-FR"] {
        let mut s = Session::new();
        s.set_region(region).unwrap();
        s.new_workbook();
        for (cell, input) in [("A1", "1.234"), ("B1", "1234567.5"), ("C1", "2/3/2026"), ("D1", "12.5%"), ("E1", "x, y; z")] {
            s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        let copied = s.execute("edit.copy", json!({"range": "A1:E1", "regional": true})).unwrap();
        let mut other = Session::new();
        other.set_region(region).unwrap();
        other.new_workbook();
        other.execute("edit.paste", json!({"at": "A1", "text": copied["text"], "regional": true})).unwrap();
        let cells = ["A1", "B1", "C1", "D1", "E1"];
        assert_eq!(values(&other, &cells), values(&s, &cells), "{region}: {}", copied["text"]);
    }
}

#[test]
fn a_number_recorded_by_the_source_decides_how_a_pasted_field_is_read() {
    let Value::Number(march) = date(2026, 3, 2) else { unreachable!() };
    for (region, text, recorded, want) in [
        ("de-DE", "1.234", 1.234, 1.234),
        ("de-DE", "1.234", 1234.0, 1234.0),
        ("de-DE", "1.23", 1.2345, 1.2345),
        ("de-DE", "1,234.50", 1234.5, 1234.5),
        ("en-GB", "3/2/2026", march, march),
    ] {
        let mut s = Session::new();
        s.set_region(region).unwrap();
        s.new_workbook();
        let html = format!("<table><tr><td x:num=\"{recorded}\">{text}</td></tr></table>");
        s.execute("edit.paste", json!({"at": "A1", "text": text, "html": html, "regional": true})).unwrap();
        assert_eq!(value(&s, "A1"), Value::Number(want), "{text} recorded as {recorded}");
    }
}

/// What `cell` holds after `text` is pasted at A1 as the app pastes it.
fn pasted(s: &mut Session, text: &str) -> Value {
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("edit.paste", json!({"text": text, "regional": true})).unwrap();
    value(s, "A1")
}

#[test]
fn a_currency_amount_pasted_in_a_percent_cell_is_not_a_percentage() {
    let mut s = german();
    s.execute("cell.set", json!({"cell": "A1", "input": "50%"})).unwrap();
    assert_eq!(pasted(&mut s, "3 €"), Value::Number(3.0));
    // A bare number is one there, and a written percentage is taken once.
    s.execute("cell.set", json!({"cell": "A1", "input": "50%"})).unwrap();
    assert_eq!(pasted(&mut s, "3,5"), Value::Number(0.035));
    assert_eq!(pasted(&mut s, "300 %"), Value::Number(3.0));
}

#[test]
fn text_copied_in_another_region_is_read_in_that_region() {
    let mut from = german();
    from.set_region("en-GB").unwrap();
    for (cell, input) in [("A1", "2026-02-03"), ("B1", "1234.5"), ("C1", "x")] {
        from.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    from.execute("selection.set", json!({"range": "A1:C1"})).unwrap();
    let copied = from.execute("edit.copy", json!({"html": true, "regional": true})).unwrap();
    for region in ["en-US", "de-DE", "en-GB"] {
        let mut to = Session::new();
        to.new_workbook();
        to.set_region(region).unwrap();
        to.execute("edit.paste", json!({"text": copied["text"], "html": copied["html"], "regional": true})).unwrap();
        assert_eq!(values(&to, &["A1", "B1", "C1"]), [date(2026, 2, 3), Value::Number(1234.5), Value::text("x")], "{region}");
    }
}

#[test]
fn imported_clipboard_text_is_read_in_the_region_only_when_asked() {
    let text = "Preis;Datum;Text\n1.234,5;03.02.2026;=1+1\n";
    let mut s = german();
    s.execute("data.fromTextCsv", json!({"text": text, "delimiter": ";", "at": "A1", "regional": true})).unwrap();
    assert_eq!(values(&s, &["A1", "A2", "B2", "C2"]), [Value::text("Preis"), Value::Number(1234.5), date(2026, 2, 3), Value::text("=1+1")]);
    let mut s = german();
    s.execute("data.fromTextCsv", json!({"text": "1.234,5;x\n", "delimiter": ";", "at": "A1"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::text("1.234,5"));
}

#[test]
fn text_to_columns_does_not_split_a_number_at_its_decimal_mark() {
    let mut s = german();
    s.execute("cell.set", json!({"cell": "A1", "input": "1234.5"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "'a,b"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:A2"})).unwrap();
    s.execute("data.textToColumns", json!({"delimiters": [","], "regional": true})).unwrap();
    assert_eq!(values(&s, &["A1", "B1", "A2", "B2"]), [Value::Number(1234.5), Value::Empty, Value::text("a"), Value::text("b")]);
}

/// Copies `range` of `from` with its HTML and pastes it at A1 of a new workbook in `region`.
fn across(from: &mut Session, range: &str, region: &str) -> Session {
    from.execute("selection.set", json!({"range": range})).unwrap();
    let copied = from.execute("edit.copy", json!({"html": true, "regional": true})).unwrap();
    let mut to = Session::new();
    to.new_workbook();
    to.set_region(region).unwrap();
    to.execute("edit.paste", json!({"text": copied["text"], "html": copied["html"], "regional": true})).unwrap();
    to
}

#[test]
fn a_date_copied_in_a_format_of_another_order_stays_the_same_day() {
    for (from_region, format, input, day) in [
        ("de-DE", "[$-409]m/d/yyyy", "2026-03-02", date(2026, 3, 2)),
        ("de-DE", "[$-409]m/d/yyyy", "2026-02-13", date(2026, 2, 13)),
        ("en-US", "dd/mm/yyyy", "2026-03-02", date(2026, 3, 2)),
        ("en-US", "dd/mm/yyyy", "2026-02-13", date(2026, 2, 13)),
        ("en-US", "mmm-yy", "2026-03-15", date(2026, 3, 15)),
    ] {
        let mut from = Session::new();
        from.new_workbook();
        from.set_region(from_region).unwrap();
        from.execute("cell.set", json!({"cell": "A1", "input": input})).unwrap();
        from.execute("selection.set", json!({"range": "A1"})).unwrap();
        from.execute("home.numberFormat", json!({"format": format})).unwrap();
        for region in ["en-US", "de-DE", "en-GB"] {
            assert_eq!(value(&across(&mut from, "A1", region), "A1"), day, "{format} from {from_region} to {region}");
        }
    }
}

#[test]
fn a_copied_time_text_or_day_number_is_not_made_a_date() {
    let mut from = german();
    for (cell, format) in [("A1", "h:mm"), ("B1", "d"), ("C1", "dddd")] {
        from.execute("cell.set", json!({"cell": cell, "input": "2026-03-02"})).unwrap();
        from.execute("selection.set", json!({"range": cell})).unwrap();
        from.execute("home.numberFormat", json!({"format": format})).unwrap();
    }
    let to = across(&mut from, "A1:C1", "en-US");
    assert_eq!(values(&to, &["A1", "B1", "C1"]), [Value::Number(0.0), Value::Number(2.0), Value::text("Montag")]);
}

#[test]
fn numbers_grouped_with_a_narrow_space_are_read_in_another_window() {
    let mut from = Session::new();
    from.new_workbook();
    // The mark a French system gives; the built-in region has a no-break space.
    let french = gridcraft_core::region::find("fr-FR").unwrap().with_number_symbols(',', Some('\u{202f}'));
    from.set_region_override(Box::leak(Box::new(french)));
    from.execute("cell.set", json!({"cell": "A1", "input": "1,234.50"})).unwrap();
    for region in ["en-US", "de-DE", "fr-FR"] {
        assert_eq!(value(&across(&mut from, "A1", region), "A1"), Value::Number(1234.5), "{region}");
    }
}

#[test]
fn numbers_split_into_percent_cells_are_not_percentages() {
    for regional in [false, true] {
        let mut s = german();
        s.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "12.5"})).unwrap();
        s.execute("cell.set", json!({"cell": "A3", "input": "'7;80%"})).unwrap();
        s.execute("selection.set", json!({"range": "C1:D3"})).unwrap();
        s.execute("home.numberFormat", json!({"format": "0%"})).unwrap();
        s.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
        s.execute("data.textToColumns", json!({"delimiters": [";"], "destination": "C1", "regional": regional})).unwrap();
        let want = [5.0, 12.5, 7.0, 0.8].map(Value::Number);
        assert_eq!(values(&s, &["C1", "C2", "C3", "D3"]), want, "regional: {regional}");
        // Typed there, it is one.
        s.execute("cell.set", json!({"cell": "C1", "input": "5"})).unwrap();
        assert_eq!(value(&s, "C1"), Value::Number(0.05));
    }
}

#[test]
fn clipboard_text_imported_in_the_region_keeps_text_cells_and_cut_fields() {
    let mut s = german();
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    s.execute("home.numberFormat", json!({"format": "@"})).unwrap();
    s.execute("data.fromTextCsv", json!({"text": "00123;03.02.2026\n00123;x\n", "delimiter": ";", "at": "A1", "regional": true})).unwrap();
    assert_eq!(values(&s, &["A1", "B1", "A2"]), [Value::text("00123"), Value::text("03.02.2026"), Value::Number(123.0)]);
    // Cut to what a cell holds, the field would read as 1.
    for long in [format!("1{}x", " ".repeat(32_766)), format!("1{}😀x", " ".repeat(32_765))] {
        s.execute("data.fromTextCsv", json!({"text": format!("{long};2\n"), "delimiter": ";", "at": "A4", "regional": true})).unwrap();
        assert!(matches!(value(&s, "A4"), Value::Text(_)));
        assert_eq!(value(&s, "B4"), Value::Number(2.0));
    }
}

#[test]
fn an_en_us_import_reads_a_columns_dates_in_the_order_it_shows() {
    for regional in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        let text = "Date;N\n03/02/2026;1\n13/02/2026;2\n";
        s.execute("data.fromTextCsv", json!({"text": text, "delimiter": ";", "at": "A1", "regional": regional})).unwrap();
        assert_eq!(values(&s, &["A2", "A3"]), [date(2026, 2, 3), date(2026, 2, 13)]);
    }
}
