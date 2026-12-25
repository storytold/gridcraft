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

fn grouping(s: &mut Session) -> Value {
    s.execute("history.list", json!({})).unwrap()["grouping"].clone()
}

/// Opens a group and returns its id.
fn begin(s: &mut Session, label: &str) -> Value {
    s.execute("history.beginGroup", json!({"label": label})).unwrap()["group"].clone()
}

fn end(s: &mut Session, group: &Value) -> Value {
    s.execute("history.endGroup", json!({"group": group})).unwrap()
}

fn roll_back(s: &mut Session, group: &Value) -> Value {
    s.execute("history.endGroup", json!({"group": group, "rollback": true})).unwrap()
}

#[test]
fn a_group_of_commands_is_one_undo_step() {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "before"})).unwrap();
    let steps_before = undo_labels(&mut s).len();

    let g = begin(&mut s, "Add Totals");
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "2"})).unwrap();
    s.execute("home.bold", json!({"range": "A1:A2"})).unwrap();
    assert!(s.execute("edit.undo", json!({})).is_err(), "Undo waits while the group is open");
    assert_eq!(end(&mut s, &g)["changed"], json!(true));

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

    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "dropped"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "dropped"})).unwrap();
    roll_back(&mut s, &g);

    assert_eq!(value(&mut s, "A1"), "kept");
    assert_eq!(value(&mut s, "B1"), Value::Null);
    assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
}

#[test]
fn a_failed_command_inside_a_group_leaves_it_open() {
    let mut s = workbook();
    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    assert!(s.execute("home.borders", json!({"preset": "not a preset"})).is_err());
    assert_eq!(grouping(&mut s), json!(true), "the group stays open for the caller to end");
    assert_eq!(end(&mut s, &g)["changed"], json!(true));
    assert_eq!(value(&mut s, "A1"), "kept");
}

#[test]
fn nested_groups_make_one_step_when_the_outer_one_ends() {
    let mut s = workbook();
    let steps_before = undo_labels(&mut s).len();
    let outer = begin(&mut s, "Outer");
    s.execute("cell.set", json!({"cell": "A1", "input": "outer"})).unwrap();
    let begun = s.execute("history.beginGroup", json!({"label": "Inner"})).unwrap();
    assert_eq!(begun["open"], json!(2));
    let inner = begun["group"].clone();
    assert!(s.execute("history.endGroup", json!({"group": outer})).is_err(), "the outer group waits for the inner one");
    s.execute("cell.set", json!({"cell": "A2", "input": "inner"})).unwrap();
    assert_eq!(end(&mut s, &inner)["open"], json!(1));
    assert_eq!(undo_labels(&mut s).len(), steps_before, "the inner group's step waits for the outer one");

    // Rolling back an inner group alone keeps what the outer group did before it.
    let dropped = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A3", "input": "dropped"})).unwrap();
    assert_eq!(roll_back(&mut s, &dropped)["open"], json!(1));
    assert_eq!(value(&mut s, "A3"), Value::Null);

    assert_eq!(end(&mut s, &outer)["open"], json!(0));
    let labels = undo_labels(&mut s);
    assert_eq!(labels.len(), steps_before + 1);
    assert_eq!(labels[0], "Outer");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&mut s, "A1"), Value::Null);
    assert_eq!(value(&mut s, "A2"), Value::Null);
}

#[test]
fn ending_a_group_needs_its_id_and_refuses_once_it_has_ended() {
    let mut s = workbook();
    assert!(s.execute("history.endGroup", json!({"group": 1})).is_err(), "nothing was begun");
    let first = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    assert!(s.execute("history.endGroup", json!({})).is_err(), "an end without the id ends nothing");
    end(&mut s, &first);

    // A second caller's group is open when the first caller's end arrives again.
    let second = begin(&mut s, "");
    assert_ne!(first, second);
    s.execute("cell.set", json!({"cell": "A2", "input": "second"})).unwrap();
    assert!(s.execute("history.endGroup", json!({"group": first, "rollback": true})).is_err(), "a repeated end is refused");
    assert_eq!(value(&mut s, "A2"), "second", "and leaves the open group's edits alone");
    assert_eq!(grouping(&mut s), json!(true), "which stays open");

    // Stop Action rolls the group back; ending it afterwards is refused too.
    assert_eq!(s.execute("automate.stopAction", json!({})).unwrap()["stopped"], json!(true));
    assert_eq!(value(&mut s, "A2"), Value::Null);
    assert!(s.execute("history.endGroup", json!({"group": second})).is_err());
    assert_eq!(grouping(&mut s), json!(false), "Undo is available again");
}

#[test]
fn a_group_with_no_changes_adds_no_step() {
    let mut s = workbook();
    let history = s.execute("history.list", json!({})).unwrap();
    let g = begin(&mut s, "");
    s.execute("cell.get", json!({"cell": "A1"})).unwrap();
    assert_eq!(end(&mut s, &g)["changed"], json!(false));
    assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
}

#[test]
fn ending_a_group_needs_its_workbook_active() {
    let mut s = workbook();
    let first = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    let second = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "second"})).unwrap();

    assert!(s.execute("history.endGroup", json!({"group": first, "rollback": true})).is_err(), "the group is on the other workbook");
    assert_eq!(value(&mut s, "A1"), "second", "the active workbook's own group is left alone");
    s.execute("window.activate", json!({"index": 0})).unwrap();
    assert_eq!(value(&mut s, "A1"), "first", "and so is the named one");
    assert_eq!(roll_back(&mut s, &first)["open"], json!(0));
    assert_eq!(value(&mut s, "A1"), Value::Null);

    s.execute("window.activate", json!({"index": 1})).unwrap();
    assert_eq!(value(&mut s, "A1"), "second", "the other workbook's group is untouched");
    assert_eq!(end(&mut s, &second)["changed"], json!(true));
}

#[test]
fn a_recording_keeps_what_a_group_kept_and_drops_what_it_rolled_back() {
    let mut s = workbook();
    s.execute("automate.recordActions", json!({})).unwrap();
    let kept = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    end(&mut s, &kept);
    let dropped = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A2", "input": "2"})).unwrap();
    roll_back(&mut s, &dropped);
    let saved = s.execute("automate.recordActions", json!({"stop": true, "name": "Grouped"})).unwrap();
    assert_eq!(saved["steps"], json!(1), "only the kept edit is a step: {saved}");

    s.execute("cell.set", json!({"cell": "A1", "input": ""})).unwrap();
    s.execute("automate.runScript", json!({"name": "Grouped"})).unwrap();
    assert_eq!(value(&mut s, "A1"), json!(1.0), "the recorded script plays back");
    assert_eq!(value(&mut s, "A2"), Value::Null, "without the rolled-back edit");
}

#[test]
fn saving_waits_for_an_open_group() {
    let mut s = workbook();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grouped.xlsx");
    s.execute("macro.record", json!({"name": "Recorded"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A2", "input": "2"})).unwrap();

    assert!(s.execute("file.save", json!({"path": path})).is_err(), "a rollback could not take the file back");
    assert!(!path.exists());
    let pdf = dir.path().join("grouped.pdf");
    for cmd in ["file.save", "file.saveAs"] {
        assert!(s.execute(cmd, json!({"path": pdf})).is_err(), "{cmd} to a PDF waits too");
    }
    assert!(!pdf.exists());
    assert!(s.execute("file.saveBytes", json!({"format": "xlsx"})).is_err(), "and so does the browser's download");
    for format in ["csv", "html"] {
        assert!(s.execute("file.saveBytes", json!({"format": format})).is_ok(), "the browser's {format} export doesn't");
    }
    let dialogs = s.ui_requests.len();
    for cmd in ["file.save", "file.saveAs"] {
        assert!(s.execute(cmd, json!({})).is_err(), "{cmd} of a book with no file yet");
    }
    assert_eq!(s.ui_requests.len(), dialogs, "gets no Save As dialog to download through");
    assert!(s.execute("macro.record", json!({"stop": true})).is_err(), "nor the saved macro");

    end(&mut s, &g);
    assert_eq!(s.execute("macro.record", json!({"stop": true})).unwrap()["saved"], "Recorded", "the recording waited");
    s.execute("file.save", json!({"path": path})).unwrap();
    assert!(path.exists());
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
}

#[test]
fn a_recording_is_not_saved_elsewhere_while_a_group_is_open() {
    let mut s = workbook();
    s.execute("automate.recordActions", json!({})).unwrap();
    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "pending"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    let stop = json!({"stop": true, "name": "Pending"});
    assert!(s.execute("automate.recordActions", stop.clone()).is_err(), "the group on the other workbook may still be rolled back");
    s.execute("window.activate", json!({"index": 0})).unwrap();
    roll_back(&mut s, &g);
    let saved = s.execute("automate.recordActions", stop).unwrap();
    assert_eq!(saved["steps"], json!(2), "the recording waited: only the new workbook and the switch back are left: {saved}");
}

/// The journal is what the control protocol returns, to run again in another session.
#[test]
fn the_journal_replays_groups_and_the_workbooks_opened_inside_them() {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    let dropped = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "dropped"})).unwrap();
    // Opened from the grouped workbook, but not undone with it.
    s.execute("file.new", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "second"})).unwrap();
    s.execute("window.activate", json!({"index": 0})).unwrap();
    roll_back(&mut s, &dropped);
    // Sorting out its own steps, a command may use undo groups too: they don't shift the ids.
    s.grouped("Internal", |s| s.execute("cell.set", json!({"cell": "B1", "input": "x"}))).unwrap();
    let stopped = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A1", "input": "stopped"})).unwrap();
    s.execute("automate.stopAction", json!({})).unwrap();
    assert!(s.execute("history.endGroup", json!({"group": stopped})).is_err());
    let kept = begin(&mut s, "Kept");
    s.execute("cell.set", json!({"cell": "A2", "input": "kept"})).unwrap();
    end(&mut s, &kept);

    let mut again = workbook();
    for (id, params) in s.journal.clone() {
        again.execute(&id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    }
    assert_eq!(undo_labels(&mut again)[0], "Kept");
    for index in [0, 1] {
        for session in [&mut s, &mut again] {
            session.execute("window.activate", json!({"index": index})).unwrap();
        }
        for cell in ["A1", "A2", "B1"] {
            assert_eq!(value(&mut again, cell), value(&mut s, cell), "{cell} of workbook {index}");
        }
    }
    assert_eq!(value(&mut s, "A1"), "second");
}
