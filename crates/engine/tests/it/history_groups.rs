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
    for format in ["csv", "html", "CSV", "htm", "txt"] {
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

/// Runs the journal of `s` in a new session with a blank workbook.
fn replay(s: &Session) -> Session {
    let mut again = workbook();
    for (id, params) in s.journal.clone() {
        again.execute(&id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    }
    again
}

#[test]
fn a_recording_waits_for_a_group_opened_through_the_api() {
    let mut s = workbook();
    s.execute("automate.recordActions", json!({})).unwrap();
    let token = s.group_begin("Host").unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    let stop = json!({"stop": true, "name": "Host"});
    assert!(s.execute("automate.recordActions", stop.clone()).is_err());
    s.group_end(token).unwrap();
    assert_eq!(s.execute("automate.recordActions", stop).unwrap()["steps"], json!(1));
}

#[test]
fn a_replay_leaves_out_an_api_group_rolled_back_inside_a_kept_one() {
    let mut s = workbook();
    let outer = begin(&mut s, "Outer");
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    let failed: Result<(), _> = s.grouped("Inner", |s| {
        s.execute("cell.set", json!({"cell": "B1", "input": "discarded"}))?;
        s.execute("home.borders", json!({"preset": "not a preset"})).map(|_| ())
    });
    assert!(failed.is_err());
    end(&mut s, &outer);
    let mut again = replay(&s);
    assert_eq!(value(&mut again, "A1"), "kept");
    assert_eq!(value(&mut again, "B1"), Value::Null);
}

/// A request can name another workbook to run in, which the journal doesn't tell: a rollback
/// there must not reach the edits made meanwhile in the workbook in front.
#[test]
fn a_replay_keeps_edits_made_beside_a_group_rolled_back_on_another_workbook() {
    let mut s = workbook();
    let behind = s.active().unwrap().uid;
    s.execute("file.new", json!({})).unwrap();
    let on = |s: &mut Session, id: &str, params: Value| {
        let guard = s.enter_target(gridcraft_engine::Target::Doc(behind)).unwrap();
        let r = s.execute(id, params).unwrap();
        s.leave_target(guard);
        r
    };
    let g = on(&mut s, "history.beginGroup", json!({}))["group"].clone();
    s.execute("cell.set", json!({"cell": "A1", "input": "in front"})).unwrap();
    on(&mut s, "history.endGroup", json!({"group": g, "rollback": true}));
    assert_eq!(value(&mut s, "A1"), "in front");
    assert_eq!(value(&mut replay(&s), "A1"), "in front");
}

#[test]
fn a_rollback_keeps_the_region_in_the_journal_and_the_recording() {
    for script in [false, true] {
        let mut s = workbook();
        s.execute("automate.recordActions", json!({})).unwrap();
        let g = begin(&mut s, "");
        let region = json!({"region": "it-IT"});
        let edit = json!({"cell": "A1", "input": "dropped"});
        if script {
            let steps = json!([{"command": "cell.set", "params": edit}, {"command": "app.region", "params": region}]);
            s.execute("automate.runScript", json!({"commands": steps})).unwrap();
        } else {
            s.execute("cell.set", edit).unwrap();
            s.execute("app.region", region).unwrap();
        }
        roll_back(&mut s, &g);
        let mut again = replay(&s);
        let saved = s.execute("automate.recordActions", json!({"stop": true, "name": "Region"})).unwrap();
        assert_eq!(saved["steps"], json!(1), "script: {script}, {saved}");
        for s in [&mut s, &mut again] {
            assert_eq!(s.execute("app.region", json!({})).unwrap()["region"], "it-IT", "script: {script}");
            assert_eq!(value(s, "A1"), Value::Null);
        }
    }
}

#[test]
fn a_rollback_puts_back_the_copy_made_before_the_group() {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "before"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A2", "input": "dropped"})).unwrap();
    roll_back(&mut s, &g);
    s.execute("edit.paste", json!({"at": "B1"})).unwrap();
    assert_eq!(value(&mut s, "B1"), "before", "an earlier copy stays");
    assert_eq!(value(&mut replay(&s), "B1"), "before");

    let g = begin(&mut s, "");
    s.execute("cell.set", json!({"cell": "A2", "input": "dropped"})).unwrap();
    s.execute("edit.copy", json!({"range": "A2"})).unwrap();
    roll_back(&mut s, &g);
    s.execute("edit.paste", json!({"at": "B2"})).unwrap();
    assert_eq!(value(&mut s, "B2"), "before", "the copied cell was discarded, and the earlier copy is back");
    assert_eq!(value(&mut replay(&s), "B2"), "before");

    // With nothing copied before the group, a copy made in it leaves nothing to paste.
    s.execute("edit.clearClipboard", json!({})).unwrap();
    let g = begin(&mut s, "");
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    roll_back(&mut s, &g);
    assert!(s.execute("edit.paste", json!({"at": "B3"})).is_err());
    assert!(replay(&s).clipboard.is_none());
}

#[test]
fn a_replay_does_not_stop_another_workbooks_group() {
    let mut s = workbook();
    let stopped = s.active().unwrap().uid;
    begin(&mut s, "");
    s.execute("file.new", json!({})).unwrap();
    let kept = begin(&mut s, "Kept");
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    for stops in [true, false] {
        let guard = s.enter_target(gridcraft_engine::Target::Doc(stopped)).unwrap();
        assert_eq!(s.execute("automate.stopAction", json!({})).unwrap()["stopped"], json!(stops));
        s.leave_target(guard);
    }
    end(&mut s, &kept);
    assert_eq!(value(&mut replay(&s), "A1"), "kept");
}

#[test]
fn open_groups_are_limited() {
    let mut s = workbook();
    let opened = (0..1000).take_while(|_| s.execute("history.beginGroup", json!({})).is_ok()).count();
    assert!(opened < 1000, "each open group keeps a snapshot");
}

#[test]
fn a_given_group_id_must_be_new() {
    let mut s = workbook();
    let given = s.execute("history.beginGroup", json!({"group": 7})).unwrap()["group"].clone();
    assert_eq!(given, json!(7));
    assert!(s.execute("history.beginGroup", json!({"group": 7})).is_err());
    end(&mut s, &given);
    let next = begin(&mut s, "");
    assert_eq!(next, json!(8));
    end(&mut s, &next);
    // The last id there is: the next begin is refused rather than given one a replay can't use.
    assert!(s.execute("history.beginGroup", json!({"group": 1u64 << 53})).is_err());
    let last = s.execute("history.beginGroup", json!({"group": (1u64 << 53) - 1})).unwrap()["group"].clone();
    end(&mut s, &last);
    assert!(s.execute("history.beginGroup", json!({})).is_err());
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

    let mut again = replay(&s);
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

/// The journal drops its oldest entries past a cap: a long group must still replay as one step.
#[test]
fn a_group_whose_beginning_the_journal_outgrew_still_replays_as_one_step() {
    for trimmed_after_the_end in [false, true] {
        let mut s = workbook();
        let old = begin(&mut s, "Old");
        end(&mut s, &old);
        let long = begin(&mut s, "Long");
        // Stands for the many commands of a long run.
        let filler = |n: usize| std::iter::repeat_n(("selection.set".to_string(), json!({"range": "B1"})), n);
        s.journal.extend(filler(if trimmed_after_the_end { 6_000 } else { 10_000 }));
        s.execute("cell.set", json!({"cell": "A2", "input": "kept"})).unwrap();
        s.execute("cell.set", json!({"cell": "A4", "input": "kept too"})).unwrap();
        end(&mut s, &long);
        if trimmed_after_the_end {
            s.journal.extend(filler(4_000));
        }
        s.execute("cell.set", json!({"cell": "A3", "input": "after"})).unwrap();
        assert!(s.journal.len() < 10_000, "the journal was trimmed");

        let mut again = replay(&s);
        assert_eq!(value(&mut again, "A2"), "kept");
        assert_eq!(value(&mut again, "A4"), "kept too");
        assert_eq!(grouping(&mut again), grouping(&mut s));
        let labels = undo_labels(&mut again);
        assert_eq!(labels.iter().filter(|l| **l == "Long").count(), 1, "{labels:?}");
        // Only the beginning that still has an end is kept.
        assert_eq!(s.journal.iter().filter(|(id, _)| id == "history.beginGroup").count(), 1);
    }
}

/// The trim that bounds the journal keeps the beginnings of open groups, so they must stay small.
#[test]
fn a_groups_beginning_takes_little_room_in_the_journal() {
    let mut s = workbook();
    let huge = "x".repeat(1_000_000);
    assert!(s.execute("history.beginGroup", json!({"label": huge})).is_err());
    assert_eq!(grouping(&mut s), json!(false));
    let padded = format!("{0}Named{0}", " ".repeat(huge.len()));
    for (params, name) in [(json!({"label": padded, "note": huge}), Some("Named")), (json!({"label": [huge]}), None)] {
        let g = s.execute("history.beginGroup", params).unwrap()["group"].clone();
        s.execute("cell.set", json!({"cell": "A1", "input": g})).unwrap();
        end(&mut s, &g);
        let begun = s.journal.iter().rfind(|(id, _)| id == "history.beginGroup").unwrap();
        assert!(begun.1.to_string().len() < huge.len(), "only what a replay needs is kept");
        let label = undo_labels(&mut s)[0].clone();
        assert!(name.is_none_or(|name| label == name));
        assert_eq!(undo_labels(&mut replay(&s))[0], label);
    }
}

/// A cut that a rolled-back group pasted is waiting again, as its cells are: live and in a replay.
#[test]
fn a_rollback_puts_back_the_cut_its_group_pasted() {
    // What the group does with the cut: pastes it, cancels it or copies something else.
    for used in [("edit.paste", json!({"at": "C1"})), ("edit.clearClipboard", json!({})), ("edit.copy", json!({"range": "D1"}))] {
        let mut s = workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "moved"})).unwrap();
        let text = s.execute("edit.cut", json!({"range": "A1"})).unwrap()["text"].clone();
        let g = begin(&mut s, "");
        s.execute(used.0, used.1.clone()).unwrap();
        roll_back(&mut s, &g);
        assert_eq!(value(&mut s, "A1"), "moved");
        s.execute("edit.paste", json!({"at": "B1", "text": text})).unwrap();
        for s in [&mut replay(&s), &mut s] {
            assert_eq!(value(s, "B1"), "moved", "{}", used.0);
            assert_eq!(value(s, "A1"), Value::Null, "{}: the cut moves its cells", used.0);
        }
    }
}

/// What another workbook's commands did with the clipboard meanwhile isn't undone with the group.
#[test]
fn a_rollback_leaves_the_clipboard_another_workbook_changed() {
    let copy = json!({"range": "A1"});
    let script = json!({"commands": [{"command": "edit.copy", "params": copy}]});
    for (used, params, there) in [("edit.copy", copy, "theirs"), ("automate.runScript", script, "theirs"), ("edit.clearClipboard", json!({}), "")] {
        let mut s = workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "mine"})).unwrap();
        s.execute("edit.cut", json!({"range": "A1"})).unwrap();
        let g = begin(&mut s, "");
        s.execute("file.new", json!({})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "theirs"})).unwrap();
        s.execute(used, params).unwrap();
        s.execute("window.activate", json!({"index": 0})).unwrap();
        roll_back(&mut s, &g);
        for s in [&mut replay(&s), &mut s] {
            assert_eq!(s.clipboard.as_ref().map_or("", |c| c.text.trim_end()), there, "{used}");
        }
    }
}

/// Runs `command` on the workbook with uid `doc`, which stays in front.
fn on(s: &mut Session, doc: u64, command: &str, params: Value) -> Value {
    let index = s.documents().iter().position(|d| d.uid == doc).unwrap();
    s.execute("window.activate", json!({"index": index})).unwrap();
    s.execute(command, params).unwrap()
}

fn copied(s: &Session) -> &str {
    s.clipboard.as_ref().map_or("", |c| c.text.trim_end())
}

/// Two workbooks with "one" and "two" in A1, and their uids. The first one is copied.
fn two_workbooks() -> (Session, u64, u64) {
    let mut s = workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "one"})).unwrap();
    let one = s.active().unwrap().uid;
    s.execute("file.new", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "two"})).unwrap();
    let two = s.active().unwrap().uid;
    on(&mut s, one, "edit.copy", json!({"range": "A1"}));
    (s, one, two)
}

#[test]
fn a_rollback_does_not_bring_back_a_copy_another_workbook_cancelled_again() {
    let (mut s, one, two) = two_workbooks();
    let g = on(&mut s, one, "history.beginGroup", json!({}))["group"].clone();
    on(&mut s, one, "edit.clearClipboard", json!({}));
    on(&mut s, two, "edit.clearClipboard", json!({}));
    on(&mut s, one, "history.endGroup", json!({"group": g, "rollback": true}));
    assert_eq!((copied(&s), copied(&replay(&s))), ("", ""));
}

#[test]
fn a_rollback_does_not_bring_back_a_copy_another_group_discarded() {
    let (mut s, one, two) = two_workbooks();
    let begin = |s: &mut Session, doc| on(s, doc, "history.beginGroup", json!({}))["group"].clone();
    let (first, second) = (begin(&mut s, one), begin(&mut s, two));
    on(&mut s, one, "edit.copy", json!({"range": "A1:B1"}));
    on(&mut s, two, "edit.copy", json!({"range": "A1"}));
    for (doc, g) in [(one, first), (two, second)] {
        on(&mut s, doc, "history.endGroup", json!({"group": g, "rollback": true}));
    }
    assert_eq!(s.clipboard.as_ref().map(|c| c.range.a1()), Some("A1".into()), "the copy made before both groups");
    assert_eq!((copied(&s), copied(&replay(&s))), ("one", "one"));
}

/// A host's own group ends the ones opened inside it, and a replay must end them too.
#[test]
fn a_replay_ends_a_group_that_a_hosts_group_ended() {
    let mut s = workbook();
    let host = s.group_begin("Host").unwrap();
    let outer = begin(&mut s, "Outer");
    begin(&mut s, "Inner");
    s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
    s.group_end(host).unwrap();
    assert!(s.execute("history.endGroup", json!({"group": outer})).is_err());
    let mut again = replay(&s);
    assert_eq!(grouping(&mut again), grouping(&mut s));
    assert_eq!(value(&mut again, "A1"), "kept");
    again.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&mut again, "A1"), Value::Null);
}

/// The host's token names its workbook, which needn't be the one in front.
#[test]
fn a_replay_ends_a_hosts_group_on_a_workbook_behind() {
    let (mut s, one, two) = two_workbooks();
    on(&mut s, one, "window.activate", json!({"index": 0}));
    let host = s.group_begin("Host").unwrap();
    begin(&mut s, "Inner");
    s.execute("cell.set", json!({"cell": "A2", "input": "kept"})).unwrap();
    on(&mut s, two, "cell.set", json!({"cell": "A2", "input": "in front"}));
    s.group_end(host).unwrap();
    let mut again = replay(&s);
    for s in [&mut s, &mut again] {
        assert_eq!(value(s, "A2"), "in front", "the workbook in front stays there");
        s.execute("window.activate", json!({"index": 0})).unwrap();
        assert_eq!(grouping(s), json!(false));
        assert_eq!(value(s, "A2"), "kept");
    }
}

/// The dry run before a macro is debugged copies and puts the clipboard back: that is no copy of
/// the macro's workbook.
#[test]
fn a_rollback_discards_its_copy_after_another_workbooks_dry_run() {
    let (mut s, one, two) = two_workbooks();
    on(&mut s, one, "edit.clearClipboard", json!({}));
    let steps = json!([{"command": "edit.copy", "params": {"range": "A1"}}]);
    on(&mut s, two, "macro.save", json!({"macro": {"name": "Copies", "output": {"onConflict": "fail"}, "steps": steps}}));
    let g = on(&mut s, one, "history.beginGroup", json!({}))["group"].clone();
    on(&mut s, one, "edit.copy", json!({"range": "A1"}));
    on(&mut s, two, "macro.debug", json!({"name": "Copies", "action": "start"}));
    on(&mut s, one, "history.endGroup", json!({"group": g, "rollback": true}));
    assert_eq!(copied(&s), "");
}

/// Rolling back a group takes the ones inside it out of the journal whole, also when one ended
/// while another workbook was in front.
#[test]
fn a_rollback_takes_out_an_inner_group_that_ended_behind() {
    let (mut s, one, two) = two_workbooks();
    on(&mut s, one, "window.activate", json!({"index": 0}));
    let outer = begin(&mut s, "Outer");
    let inner = begin(&mut s, "Inner");
    on(&mut s, two, "history.endGroup", json!({"group": inner, "anyWorkbook": true}));
    on(&mut s, one, "history.endGroup", json!({"group": outer, "rollback": true}));
    let mut again = replay(&s);
    assert_eq!((grouping(&mut s), grouping(&mut again)), (json!(false), json!(false)));
}

/// A macro being debugged locks its workbook, but a copy can still be cancelled there, for good.
#[test]
fn a_rollback_does_not_bring_back_a_copy_cancelled_while_debugging() {
    let (mut s, one, two) = two_workbooks();
    let steps = json!([{"command": "cell.set", "params": {"cell": "B1", "input": "1"}}]);
    on(&mut s, two, "macro.save", json!({"macro": {"name": "Steps", "steps": steps}}));
    on(&mut s, two, "macro.debug", json!({"name": "Steps", "action": "start"}));
    let g = on(&mut s, one, "history.beginGroup", json!({}))["group"].clone();
    on(&mut s, two, "edit.clearClipboard", json!({}));
    on(&mut s, one, "history.endGroup", json!({"group": g, "rollback": true}));
    assert_eq!(copied(&s), "");
}

/// Runs a script of `steps` that then fails.
fn fail_script(s: &mut Session, steps: Value) {
    let mut steps = steps.as_array().unwrap().clone();
    steps.push(json!({"command": "no.such", "params": {}}));
    assert!(s.execute("automate.runScript", json!({"commands": steps})).is_err());
}

/// A script that fails takes back what it did, its copies and cuts included: nothing journals them.
#[test]
fn a_failed_script_leaves_the_clipboard_as_it_was() {
    let (mut s, one, two) = two_workbooks();
    let g = on(&mut s, one, "history.beginGroup", json!({}))["group"].clone();
    on(&mut s, two, "edit.formatPainter", json!({"sticky": true}));
    let copy = json!({"command": "edit.copy", "params": {}});
    // Inserting a slider opens an undo group of its own, which notes the clipboard.
    let slider = json!({"command": "insert.slider", "params": {"at": "D4"}});
    for steps in [json!([copy]), json!([copy, slider]), json!([{"command": "edit.clearClipboard", "params": {}}])] {
        fail_script(&mut s, steps.clone());
        assert_eq!(copied(&s), "one", "{steps}");
        assert!(s.format_painter.is_some(), "{steps}");
    }
    on(&mut s, one, "history.endGroup", json!({"group": g, "rollback": true}));
    assert_eq!((copied(&s), copied(&replay(&s))), ("one", "one"));
}

/// A script stays in its workbook, also through a form button that switches windows: its journal
/// entry goes with one workbook, whose rollback takes it out.
#[test]
fn a_script_cannot_press_a_button_that_switches_workbooks() {
    let (mut s, one, two) = two_workbooks();
    let b = on(&mut s, one, "insert.button", json!({"at": "E12", "text": "Other"}))["control"].clone();
    s.execute("control.assign", json!({"id": b, "command": "view.switchWindows", "params": {"doc": two}})).unwrap();
    let set = json!({"command": "cell.set", "params": {"cell": "B1", "input": "scripted"}});
    let press = json!({"command": "control.press", "params": {"id": b}});
    assert!(s.execute("automate.runScript", json!({"commands": [set, press]})).is_err());
    assert_eq!(s.active().unwrap().uid, one, "back on the script's workbook");
    assert_eq!(value(&mut s, "B1"), Value::Null);
    s.execute("control.press", json!({"id": b})).unwrap();
    assert_eq!(s.active().unwrap().uid, two, "the button itself still works");
}
