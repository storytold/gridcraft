//! `history.beginGroup` / `history.endGroup`: several automation commands as one undo step (#5428).

use gridcraft_engine::Session;
use serde_json::{Value, json};

fn workbook() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn value(s: &mut Session, cell: &str) -> Value {
    s.execute("cell.get", json!({"cell": cell})).unwrap()["value"].clone()
}

fn undo_labels(s: &mut Session) -> Vec<Value> {
    s.execute("history.list", json!({})).unwrap()["undo"].as_array().unwrap().clone()
}

#[test]
fn a_group_of_commands_is_one_undo_step() {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "before"})).unwrap();
    let steps_before = undo_labels(&mut s).len();

    s.execute("history.beginGroup", json!({"label": "Add Totals"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "2"})).unwrap();
    s.execute("home.bold", json!({"range": "A1:A2"})).unwrap();
    assert!(s.execute("edit.undo", json!({})).is_err(), "Undo waits while the group is open");
    let ended = s.execute("history.endGroup", json!({})).unwrap();
    assert_eq!(ended["changed"], json!(true));

    let labels = undo_labels(&mut s);
    assert_eq!(labels.len(), steps_before + 1, "the three commands made one step");
    assert_eq!(labels[0], "Add Totals", "the step has the group's name");

    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&mut s, "A1"), "before", "one Undo takes the whole group back");
    assert_eq!(value(&mut s, "A2"), Value::Null);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&mut s, "A2"), json!(2.0), "and one Redo brings it all again");
}

#[test]
fn a_rolled_back_group_leaves_the_workbook_and_its_history_as_they_were() {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    let history = s.execute("history.list", json!({})).unwrap();

    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "dropped"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "dropped"})).unwrap();
    s.execute("history.endGroup", json!({"rollback": true})).unwrap();

    assert_eq!(value(&mut s, "A1"), "kept");
    assert_eq!(value(&mut s, "B1"), Value::Null);
    assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
}

#[test]
fn a_failed_command_inside_a_group_leaves_it_open() {
    let mut s = workbook();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    assert!(s.execute("home.borders", json!({"preset": "not a preset"})).is_err());
    assert_eq!(s.execute("history.list", json!({})).unwrap()["grouping"], json!(true), "the group stays open for the caller to end");
    assert_eq!(s.execute("history.endGroup", json!({})).unwrap()["changed"], json!(true));
    assert_eq!(value(&mut s, "A1"), "kept");
}

#[test]
fn nested_groups_make_one_step_when_the_outer_one_ends() {
    let mut s = workbook();
    let steps_before = undo_labels(&mut s).len();
    s.execute("history.beginGroup", json!({"label": "Outer"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "outer"})).unwrap();
    assert_eq!(s.execute("history.beginGroup", json!({"label": "Inner"})).unwrap()["open"], json!(2));
    s.execute("cell.set", json!({"cell": "A2", "input": "inner"})).unwrap();
    assert_eq!(s.execute("history.endGroup", json!({})).unwrap()["open"], json!(1));
    assert_eq!(undo_labels(&mut s).len(), steps_before, "the inner group's step waits for the outer one");

    // Rolling back the inner group alone keeps what the outer group did before it.
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": "dropped"})).unwrap();
    s.execute("history.endGroup", json!({"rollback": true})).unwrap();
    assert_eq!(value(&mut s, "A3"), Value::Null);

    s.execute("history.endGroup", json!({})).unwrap();
    let labels = undo_labels(&mut s);
    assert_eq!(labels.len(), steps_before + 1);
    assert_eq!(labels[0], "Outer");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&mut s, "A1"), Value::Null);
    assert_eq!(value(&mut s, "A2"), Value::Null);
}

#[test]
fn ending_a_group_that_is_not_open_is_an_error() {
    let mut s = workbook();
    assert!(s.execute("history.endGroup", json!({})).is_err(), "nothing was begun");

    // Stop Action rolls the group back; ending it afterwards says no group is open.
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "stopped"})).unwrap();
    assert_eq!(s.execute("automate.stopAction", json!({})).unwrap()["stopped"], json!(true));
    assert_eq!(value(&mut s, "A1"), Value::Null);
    assert!(s.execute("history.endGroup", json!({})).is_err());
    assert_eq!(s.execute("history.list", json!({})).unwrap()["grouping"], json!(false), "Undo is available again");
}

#[test]
fn a_group_with_no_changes_adds_no_step() {
    let mut s = workbook();
    let history = s.execute("history.list", json!({})).unwrap();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.get", json!({"cell": "A1"})).unwrap();
    assert_eq!(s.execute("history.endGroup", json!({})).unwrap()["changed"], json!(false));
    assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
}

#[test]
fn ending_a_group_ends_the_one_on_the_active_workbook() {
    let mut s = workbook();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "second"})).unwrap();

    s.execute("window.activate", json!({"index": 0})).unwrap();
    let ended = s.execute("history.endGroup", json!({"rollback": true})).unwrap();
    assert_eq!(ended["open"], json!(0), "the first workbook has no group left");
    assert_eq!(value(&mut s, "A1"), Value::Null, "the first workbook's group was rolled back");

    s.execute("window.activate", json!({"index": 1})).unwrap();
    assert_eq!(value(&mut s, "A1"), "second", "the other workbook's group is untouched");
    assert_eq!(s.execute("history.list", json!({})).unwrap()["grouping"], json!(true), "and still open");
    assert_eq!(s.execute("history.endGroup", json!({})).unwrap()["changed"], json!(true));
}

#[test]
fn a_recording_leaves_out_the_group_commands_so_it_plays_back() {
    let mut s = workbook();
    s.execute("automate.recordActions", json!({})).unwrap();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("history.endGroup", json!({})).unwrap();
    let saved = s.execute("automate.recordActions", json!({"stop": true, "name": "Grouped"})).unwrap();
    assert_eq!(saved["steps"], json!(1), "only the edit is a step: {saved}");

    s.execute("cell.set", json!({"cell": "A1", "input": ""})).unwrap();
    s.execute("automate.runScript", json!({"name": "Grouped"})).unwrap();
    assert_eq!(value(&mut s, "A1"), json!(1.0), "the recorded script plays back");
}

#[test]
fn ending_a_group_by_its_id_refuses_once_it_has_ended() {
    let mut s = workbook();
    let first = s.execute("history.beginGroup", json!({})).unwrap()["group"].clone();
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    s.execute("history.endGroup", json!({"group": first})).unwrap();

    // A second caller's group is open when the first caller's end arrives again.
    let second = s.execute("history.beginGroup", json!({})).unwrap()["group"].clone();
    assert_ne!(first, second);
    s.execute("cell.set", json!({"cell": "A2", "input": "second"})).unwrap();
    assert!(s.execute("history.endGroup", json!({"group": first, "rollback": true})).is_err(), "a repeated end is refused");
    assert_eq!(value(&mut s, "A2"), "second", "and leaves the open group's edits alone");
    assert_eq!(s.execute("history.list", json!({})).unwrap()["grouping"], json!(true), "which stays open");
    assert_eq!(s.execute("history.endGroup", json!({"group": second})).unwrap()["changed"], json!(true));
}

#[test]
fn ending_a_group_by_its_id_needs_its_workbook_active() {
    let mut s = workbook();
    let first = s.execute("history.beginGroup", json!({})).unwrap()["group"].clone();
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "second"})).unwrap();

    assert!(s.execute("history.endGroup", json!({"group": first, "rollback": true})).is_err(), "the group is on the other workbook");
    assert_eq!(value(&mut s, "A1"), "second", "the active workbook's own group is left alone");
    s.execute("window.activate", json!({"index": 0})).unwrap();
    assert_eq!(value(&mut s, "A1"), "first", "and so is the named one");
    s.execute("history.endGroup", json!({"group": first})).unwrap();
}
