#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use serde_json::json;

use crate::SheetApp;

/// A folder of the test's own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("gridcraft-doc-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An app with one workbook, A1 = 1, saved at `book.xlsx` in `folder`, its file watched on the
/// test's thread.
fn app(folder: &Folder) -> (SheetApp, PathBuf) {
    let path = folder.0.join("book.xlsx");
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, crate::Services::default());
    app.doc_watch.inline();
    app.run("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    app.run("file.save", json!({"path": path})).unwrap();
    frames(&mut app);
    (app, path)
}

/// A few frames of the watcher: an inline watcher reports a version the second time it sees it.
fn frames(app: &mut SheetApp) {
    let ctx = egui::Context::default();
    for _ in 0..4 {
        app.tick_doc_watch(&ctx);
    }
}

/// Another program saves the workbook at `path` with `input` in A1.
fn rewrite(path: &Path, input: &str) {
    let mut other = Session::new();
    other.execute("file.open", json!({"path": path})).unwrap();
    other.execute("cell.set", json!({"cell": "A1", "input": input})).unwrap();
    other.execute("file.save", json!({})).unwrap();
}

fn value(app: &SheetApp, cell: &str) -> Value {
    app.session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn asking(app: &SheetApp) -> bool {
    app.dialog.as_ref().is_some_and(|d| d.name == super::DIALOG)
}

#[test]
fn a_clean_workbook_reloads_in_place() {
    let folder = Folder::new("clean");
    let (mut app, path) = app(&folder);
    let uid = app.session.active().unwrap().uid;
    rewrite(&path, "2");
    frames(&mut app);

    let d = app.session.active().unwrap();
    assert_eq!((d.uid, app.session.documents().len()), (uid, 1));
    assert_eq!(value(&app, "A1"), Value::Number(2.0));
    assert!(!d.is_dirty());
    assert!(!asking(&app));
    assert!(app.toast.is_some(), "the reload is said");

    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(value(&app, "A1"), Value::Number(1.0));
}

#[test]
fn a_version_written_after_a_reload_is_found_too() {
    let folder = Folder::new("twice");
    let (mut app, path) = app(&folder);
    rewrite(&path, "2");
    frames(&mut app);
    rewrite(&path, "3");
    frames(&mut app);
    assert_eq!(value(&app, "A1"), Value::Number(3.0));
}

#[test]
fn unsaved_changes_ask_first_and_reload_reads_the_new_version() {
    let folder = Folder::new("ask");
    let (mut app, path) = app(&folder);
    app.run("cell.set", json!({"cell": "B1", "input": "mine"})).unwrap();
    rewrite(&path, "2");
    frames(&mut app);

    assert!(asking(&app));
    assert_eq!(value(&app, "A1"), Value::Number(1.0), "nothing is replaced before the answer");
    assert!(app.session.active().unwrap().is_dirty());

    // Reload.
    app.dialog = None;
    app.reload_changed_file(true).unwrap();
    assert_eq!(value(&app, "A1"), Value::Number(2.0));
    assert_eq!(value(&app, "B1"), Value::Empty);
    assert!(!app.session.active().unwrap().is_dirty());
    frames(&mut app);
    assert!(!asking(&app), "that version is not asked about again");
}

#[test]
fn cancel_keeps_the_unsaved_changes_until_the_file_changes_again() {
    let folder = Folder::new("cancel");
    let (mut app, path) = app(&folder);
    app.run("cell.set", json!({"cell": "B1", "input": "mine"})).unwrap();
    rewrite(&path, "2");
    frames(&mut app);
    assert!(asking(&app));

    // Cancel.
    app.dialog = None;
    frames(&mut app);
    assert!(!asking(&app));
    assert_eq!(value(&app, "A1"), Value::Number(1.0));
    assert!(app.session.active().unwrap().is_dirty());

    rewrite(&path, "3");
    frames(&mut app);
    assert!(asking(&app), "a newer version is asked about");
}

#[test]
fn a_save_of_gridcrafts_own_is_not_a_change() {
    let folder = Folder::new("own");
    let (mut app, _path) = app(&folder);
    app.run("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    app.run("file.save", json!({})).unwrap();
    let history = app.session.active().unwrap().undo.len();
    frames(&mut app);

    assert!(!asking(&app));
    assert!(app.toast.is_none());
    assert_eq!(app.session.active().unwrap().undo.len(), history);
    assert_eq!(value(&app, "A1"), Value::Number(7.0));
}

#[test]
fn a_file_missing_for_a_moment_is_watched_again() {
    let folder = Folder::new("missing");
    let (mut app, path) = app(&folder);
    // A writer that replaces the file: it is gone for a moment, then there with the new version.
    let aside = folder.0.join("next.xlsx");
    std::fs::copy(&path, &aside).unwrap();
    rewrite(&aside, "2");
    std::fs::remove_file(&path).unwrap();
    frames(&mut app);
    assert_eq!(value(&app, "A1"), Value::Number(1.0));
    std::fs::rename(&aside, &path).unwrap();
    frames(&mut app);
    assert_eq!(value(&app, "A1"), Value::Number(2.0));
}

/// A workbook an agent opened is read again only inside that agent's folders: once its path
/// leads outside them, the new version is not read and the workbook stays.
#[test]
fn a_workbook_an_agent_opened_is_reloaded_only_inside_its_folders() {
    let folder = Folder::new("agent");
    let (mut app, path) = app(&folder);
    let inside = folder.0.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let uid = app.session.active().unwrap().uid;
    let roots = gridcraft_engine::file_access::AutomationRoots::new(Some(&inside), Some(&inside)).unwrap().unwrap();
    app.doc_watch.agent_opened(uid, roots);
    rewrite(&path, "2");
    frames(&mut app);

    assert_eq!(value(&app, "A1"), Value::Number(1.0));
    assert!(app.toast.is_none());
    assert!(app.notice.is_some(), "the refusal is said");
}

/// A change found while the app is busy waits. A Save to another format, the workbook's bytes
/// and a changed view meanwhile are not GridCraft's version of the file: the change still shows.
#[test]
fn a_waiting_change_outlives_a_save_elsewhere() {
    let folder = Folder::new("elsewhere");
    let (mut app, path) = app(&folder);
    app.message = Some(("GridCraft".into(), "busy".into()));
    rewrite(&path, "2");
    frames(&mut app);
    assert_eq!(value(&app, "A1"), Value::Number(1.0), "nothing is applied under a message");

    app.run("file.save", json!({"path": folder.0.join("copy.csv")})).unwrap();
    app.run("file.saveBytes", json!({})).unwrap();
    app.session.doc_mut().unwrap().store_view(&[(0, CellRef::parse("C9").unwrap())]);
    app.message = None;
    frames(&mut app);
    assert_eq!(value(&app, "A1"), Value::Number(2.0));
}

/// AutoSave waits for a workbook whose question is open, also once another of its windows is
/// in front and the question's window is not.
#[test]
fn autosave_waits_while_the_question_is_open_in_another_window() {
    let folder = Folder::new("windows");
    let (mut app, path) = app(&folder);
    let uid = app.session.active().unwrap().uid;
    app.run("cell.set", json!({"cell": "B1", "input": "mine"})).unwrap();
    rewrite(&path, "2");
    frames(&mut app);
    assert!(asking(&app) && app.autosave_waits_for_file(uid));

    app.run("view.newWindow", json!({})).unwrap();
    app.after_engine();
    assert!(!asking(&app), "the new window has no question of its own");
    assert!(app.autosave_waits_for_file(uid));
    frames(&mut app);
    assert!(!asking(&app), "and is not asked the same question again");
}

/// The control channel's answer to the question does what the window's Reload does.
#[test]
fn confirming_the_question_over_the_control_channel_reloads_and_says_so() {
    let folder = Folder::new("control");
    let (mut app, path) = app(&folder);
    app.run("cell.set", json!({"cell": "B1", "input": "mine"})).unwrap();
    rewrite(&path, "2");
    frames(&mut app);
    assert!(asking(&app));

    let ctx = egui::Context::default();
    let crate::control::Outcome::Done(reply) = crate::control::handle(&mut app, &ctx, "ui.dialog.confirm", &json!({})) else {
        panic!("ui.dialog.confirm answers at once")
    };
    assert_eq!(reply["ok"], json!(true), "{reply}");
    assert_eq!(value(&app, "A1"), Value::Number(2.0));
    assert!(app.toast.is_some());
    assert!(!asking(&app));
}
