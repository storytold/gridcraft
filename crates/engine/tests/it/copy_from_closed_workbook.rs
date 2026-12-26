//! Copy mode ends when the workbook the cells were copied from closes.

use gridcraft_core::{CellRef, Value};
use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) -> Json {
    s.execute(command, params).unwrap()
}

fn set(s: &mut Session, cell: &str, input: &str) {
    run(s, "cell.set", json!({"cell": cell, "input": input}));
}

fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn close(s: &mut Session) {
    run(s, "file.close", json!({"force": true, "document": true}));
}

#[test]
fn copy_mode_ends_only_when_the_workbook_copied_from_closes() {
    for command in ["edit.copy", "edit.cut"] {
        let mut s = Session::new();
        s.new_workbook();
        set(&mut s, "A1", "copied");
        run(&mut s, command, json!({"range": "A1"}));
        set(&mut s, "A9", "edited");
        run(&mut s, "file.close", json!({"document": true}));
        assert!(s.copy_mode().is_some(), "{command}: a close waiting for an answer keeps copy mode");

        s.new_workbook();
        close(&mut s);
        assert!(s.copy_mode().is_some(), "{command}: another workbook closed");

        run(&mut s, "view.newWindow", json!({}));
        run(&mut s, "file.close", json!({}));
        assert!(s.copy_mode().is_some(), "{command}: one of the workbook's two windows closed");

        close(&mut s);
        assert!(s.copy_mode().is_none(), "{command}");
        s.new_workbook();
        assert!(s.copy_mode().is_none(), "{command}: a new workbook is not the closed one");
    }
}

#[test]
fn opening_a_file_over_the_untouched_new_workbook_ends_its_copy_mode() {
    let mut file = Session::new();
    file.new_workbook();
    set(&mut file, "A1", "saved");
    let bytes = run(&mut file, "file.saveBytes", json!({}))["base64"].clone();

    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "edit.copy", json!({"range": "A1"}));
    run(&mut s, "file.open", json!({"base64": bytes, "name": "saved.xlsx"}));
    assert_eq!(s.documents().len(), 1);
    assert!(s.copy_mode().is_none());
    assert_eq!(value(&s, "A1"), Value::from("saved"));
}

#[test]
fn a_paste_asked_for_still_brings_the_cells_and_their_look() {
    for command in ["edit.copy", "edit.cut"] {
        let mut s = Session::new();
        s.new_workbook();
        set(&mut s, "A1", "copied");
        run(&mut s, "home.bold", json!({"range": "A1"}));
        run(&mut s, command, json!({"range": "A1"}));
        close(&mut s);
        s.new_workbook();
        set(&mut s, "A1", "mine");
        run(&mut s, "edit.paste", json!({"at": "A3"}));
        let wb = &s.doc().unwrap().wb;
        let style = wb.active().unwrap().style_id(CellRef::parse("A3").unwrap());
        assert!(wb.styles.get(style).font.bold, "{command}");
        assert_eq!((value(&s, "A1"), value(&s, "A3")), ("mine".into(), "copied".into()), "{command}: nothing is taken from the open workbook");
    }
}
