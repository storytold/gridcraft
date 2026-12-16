//! Sheet groups: an edit on the active sheet is repeated on the other grouped sheets.

use gridcraft_core::{CellRef, Value};
use serde_json::json;

use super::s;
use crate::Session;

/// Three sheets, the first one active.
fn three_sheets() -> Session {
    let mut s = s();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s
}

fn at(s: &Session, sheet: usize, cell: &str) -> Value {
    s.doc().unwrap().wb.sheets[sheet].value(CellRef::parse(cell).unwrap())
}

fn grouped(s: &Session) -> Vec<usize> {
    s.doc().unwrap().grouped.clone()
}

#[test]
fn an_edit_is_repeated_on_the_other_grouped_sheets() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    assert_eq!(grouped(&s), [0, 2]);
    s.execute("cell.set", json!({"cell": "B2", "input": "shared"})).unwrap();
    assert_eq!(at(&s, 0, "B2"), Value::from("shared"));
    assert_eq!(at(&s, 2, "B2"), Value::from("shared"));
    assert!(at(&s, 1, "B2").is_empty(), "a sheet outside the group is untouched");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0, "the active sheet stays where it was");
}

#[test]
fn one_undo_takes_back_a_grouped_edit_on_every_sheet() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    let steps = s.doc().unwrap().undo.len();
    s.execute("cell.set", json!({"cell": "B2", "input": "shared"})).unwrap();
    assert_eq!(s.doc().unwrap().undo.len(), steps + 1, "one step for the whole group");
    s.execute("edit.undo", json!({})).unwrap();
    assert!(at(&s, 0, "B2").is_empty() && at(&s, 2, "B2").is_empty());
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0, "undo leaves the active sheet where it was");
    assert_eq!(grouped(&s), [0, 2], "and keeps the group");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(at(&s, 2, "B2"), Value::from("shared"));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
}

#[test]
fn formatting_is_repeated_too() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s.execute("home.bold", json!({})).unwrap();
    let d = s.doc().unwrap();
    let bold = |i: usize| d.wb.styles.get(d.wb.sheets[i].style_id(CellRef::parse("B2").unwrap())).font.bold;
    assert!(bold(0) && bold(2));
    assert!(!bold(1), "a sheet outside the group is untouched");
}

#[test]
fn a_call_that_names_its_sheet_is_not_repeated() {
    let mut s = three_sheets();
    s.execute("cell.set", json!({"cell": "A2", "input": "marker"})).unwrap();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("home.insertRows", json!({"rows": "2:2", "sheet": 0})).unwrap();
    assert_eq!(at(&s, 0, "A3"), Value::from("marker"), "one row was inserted");
    assert!(at(&s, 0, "A4").is_empty(), "not two");
}

#[test]
fn a_group_ends_when_its_sheets_change() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("sheet.rename", json!({"name": "Renamed"})).unwrap();
    assert!(grouped(&s).is_empty(), "a renamed sheet ends the group");
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    assert!(grouped(&s).is_empty(), "so does activating a sheet outside it");
}

#[test]
fn activating_a_grouped_sheet_keeps_the_group_and_edits_repeat_from_there() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 2})).unwrap();
    assert_eq!(grouped(&s), [0, 2]);
    s.execute("cell.set", json!({"cell": "C1", "input": "from the last"})).unwrap();
    assert_eq!(at(&s, 0, "C1"), Value::from("from the last"));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 2);
}

#[test]
fn a_command_the_group_does_not_repeat_says_so() {
    let mut s = three_sheets();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    let r = s.execute("home.lockCell", json!({})).unwrap();
    assert_eq!(r.get("groupNotRepeated"), Some(&json!(true)));
    let r = s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    assert!(r.get("groupNotRepeated").is_none());
}

#[test]
fn a_toggle_gives_every_grouped_sheet_the_state_the_active_sheet_took() {
    let mut s = three_sheets();
    // B2 is already bold on the last sheet, and not on the first.
    s.execute("sheet.activate", json!({"sheet": 2})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s.execute("home.bold", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    s.execute("home.bold", json!({})).unwrap();
    let d = s.doc().unwrap();
    let bold = |i: usize| d.wb.styles.get(d.wb.sheets[i].style_id(CellRef::parse("B2").unwrap())).font.bold;
    assert!(bold(0) && bold(2), "flipping each sheet on its own would have turned the last one off");
}

#[test]
fn a_repeat_that_fails_on_one_sheet_changes_no_sheet() {
    let mut s = three_sheets();
    s.execute("sheet.activate", json!({"sheet": 2})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("sheet.group", json!({"sheets": [0, 2]})).unwrap();
    let steps = s.doc().unwrap().undo.len();
    let error = s.execute("cell.set", json!({"cell": "B2", "input": "x"})).unwrap_err();
    assert!(error.to_string().contains("grouped sheet"), "{error}");
    assert!(at(&s, 0, "B2").is_empty(), "the active sheet was rolled back too");
    assert_eq!(s.doc().unwrap().undo.len(), steps, "and no undo step was made");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(grouped(&s), [0, 2], "the group is kept");
}
