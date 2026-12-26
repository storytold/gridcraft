//! Recalculate before saving (#3539): on by default, a save in manual calculation mode
//! recalculates the workbook first, so the document and the file hold the same current results.
//! The cases follow the issue: A1 = 1 and B1 `=A1*2`, calculated, then A1 changed in manual mode.

use std::io::Read as _;
use std::path::PathBuf;

use gridcraft_engine::{Session, core::CellRef, core::Value, io};
use serde_json::json;

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn value(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}

fn set(s: &mut Session, cell: &str, input: &str) {
    s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
}

/// A manual-mode workbook whose B1 (`=A1*2`) still shows 2 after A1 changed to `a1`.
fn stale(a1: &str, recalculate_before_save: bool) -> Session {
    let mut s = session();
    set(&mut s, "A1", "1");
    set(&mut s, "B1", "=A1*2");
    s.execute("formulas.calculationOptions", json!({"mode": "manual", "recalculateBeforeSave": recalculate_before_save})).unwrap();
    set(&mut s, "A1", a1);
    assert_eq!(value(&s, "B1"), Value::Number(2.0), "manual mode leaves B1 as it was");
    s
}

fn dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::UNIX_EPOCH.elapsed().map(|d| d.as_nanos()).unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("gridcraft-calc-on-save-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A cell's result as the file holds it (opening the file would recalculate it).
fn file_result(bytes: &[u8], at: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    z.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut xml).unwrap();
    let cell = xml.split(&format!("<c r=\"{at}\"")).nth(1).unwrap();
    cell.split("<v>").nth(1).and_then(|r| r.split("</v>").next()).unwrap().to_string()
}

fn file_b1(bytes: &[u8]) -> Value {
    Value::Number(file_result(bytes, "B1").parse().unwrap())
}

fn save_bytes(s: &mut Session) -> Vec<u8> {
    let r = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    io::base64_decode(r["base64"].as_str().unwrap()).unwrap()
}

#[test]
fn a_manual_save_recalculates_first() {
    // Before, the file held B1 = 2 next to A1 = 5.
    let dir = dir("manual-on");
    let path = dir.join("manual.xlsx");
    let mut s = stale("5", true);
    let undo = s.doc().unwrap().undo.len();
    s.execute("file.save", json!({"path": path})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(10.0), "the document holds the current result");
    assert_eq!(file_b1(&std::fs::read(&path).unwrap()), Value::Number(10.0), "and so does the file");
    // The recalculation is part of the save: no undo step of its own, and the workbook is clean.
    let d = s.doc().unwrap();
    assert_eq!(d.undo.len(), undo);
    assert!(!d.is_dirty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_a_manual_save_with_the_setting_on_recalculates() {
    // With the setting off, the workbook and the file keep the last calculated results.
    let mut s = stale("7", false);
    assert_eq!(file_b1(&save_bytes(&mut s)), Value::Number(2.0));
    assert_eq!(value(&s, "B1"), Value::Number(2.0));
    // In automatic mode the results are current already: the save leaves the workbook as it was.
    let mut s = session();
    set(&mut s, "A1", "1");
    set(&mut s, "B1", "=A1*2");
    let wb = s.doc().unwrap().wb.clone();
    save_bytes(&mut s);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb));
}

#[test]
fn a_copy_or_an_export_of_a_manual_workbook_holds_current_results() {
    // A copy recalculates the open workbook too, so the copy and the open workbook agree.
    let dir = dir("copies");
    let mut s = stale("11", true);
    assert_eq!(file_b1(&save_bytes(&mut s)), Value::Number(22.0));
    assert_eq!(value(&s, "B1"), Value::Number(22.0), "the open workbook is recalculated as well");
    // A recalculation that changes nothing leaves a saved workbook clean.
    s.execute("file.save", json!({"path": dir.join("copy.xlsx")})).unwrap();
    let wb = s.doc().unwrap().wb.clone();
    save_bytes(&mut s);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb));
    assert!(!s.doc().unwrap().is_dirty());
    // An export writes the recalculated workbook.
    set(&mut s, "A1", "4");
    s.execute("file.exportCsv", json!({"path": dir.join("export.csv")})).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("export.csv")).unwrap().trim_end(), "4,8");
    assert_eq!(value(&s, "B1"), Value::Number(8.0));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_save_recalculation_moves_linked_controls_and_the_revision() {
    // A slider linked to B1 follows B1's new result, so the file's control and cell agree, and the
    // new results come with a new revision of the document.
    let mut s = stale("5", true);
    s.execute("insert.slider", json!({"link": "B1", "max": 100})).unwrap();
    let slider = |s: &Session| s.doc().unwrap().wb.active().unwrap().controls[0].value;
    assert_eq!(slider(&s), 2, "the slider starts at B1's last result");
    let revision = s.doc().unwrap().revision;
    save_bytes(&mut s);
    assert_eq!(value(&s, "B1"), Value::Number(10.0));
    assert_eq!(slider(&s), 10, "the slider follows its linked cell");
    assert!(s.doc().unwrap().revision > revision, "the revision moves with the results");
    // A save that changes no result leaves the revision as it was.
    let revision = s.doc().unwrap().revision;
    save_bytes(&mut s);
    assert_eq!(s.doc().unwrap().revision, revision);
}

#[test]
fn a_failed_save_leaves_the_workbook_as_it_was() {
    // The recalculated workbook becomes the document's only once its file is written: a save that
    // fails leaves the last calculated results and the revision as they were.
    let dir = dir("failed");
    let mut s = stale("5", true);
    let (wb, revision) = (s.doc().unwrap().wb.clone(), s.doc().unwrap().revision);
    let path = dir.join("no such folder").join("book.xlsx");
    assert!(s.execute("file.save", json!({"path": path})).is_err());
    assert!(s.execute("file.exportCsv", json!({"path": dir.join("no such folder").join("book.csv")})).is_err());
    let d = s.doc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&d.wb, &wb), "B1 is {:?}", value(&s, "B1"));
    assert_eq!(d.revision, revision);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_save_that_changes_no_result_keeps_its_random_draws() {
    // A save's recalculation draws `RAND`'s numbers even when every result comes out as it was
    // (A1 is `=RAND()*0`), and the next calculation goes on after those draws. Before, it drew
    // them again, so a workbook that had saved drew the same numbers as one that had not.
    let next_draw = |saves: bool| {
        let mut s = session();
        s.execute("formulas.calculationOptions", json!({"mode": "manual"})).unwrap();
        set(&mut s, "A1", "=RAND()*0");
        s.execute("formulas.calculateNow", json!({})).unwrap();
        if saves {
            let wb = s.doc().unwrap().wb.clone();
            save_bytes(&mut s);
            assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb), "the save changes no result");
        }
        set(&mut s, "B1", "=RAND()");
        s.execute("formulas.calculateNow", json!({})).unwrap();
        value(&s, "B1")
    };
    assert_ne!(next_draw(true), next_draw(false));
}

#[test]
fn a_save_as_recalculates_under_the_new_file_name() {
    // `CELL("filename")` names the file the save writes, in the file and in the open workbook.
    // Before, the save recalculated under the workbook's old name and took the new one after.
    let dir = dir("save-as");
    let mut s = session();
    s.execute("formulas.calculationOptions", json!({"mode": "manual"})).unwrap();
    set(&mut s, "A1", "=CELL(\"filename\")");
    let named = |s: &Session| value(s, "A1").as_text().unwrap_or_default().to_string();
    s.execute("file.save", json!({"path": dir.join("first.xlsx")})).unwrap();
    assert!(named(&s).contains("[first.xlsx]"), "A1 is {:?}", named(&s));
    let second = dir.join("second.xlsx");
    s.execute("file.save", json!({"path": second})).unwrap();
    assert!(named(&s).contains("[second.xlsx]") && !named(&s).contains("first"), "A1 is {:?}", named(&s));
    assert!(file_result(&std::fs::read(&second).unwrap(), "A1").contains("[second.xlsx]"));
    assert!(!s.doc().unwrap().is_dirty());
    // A new name alone is no new result: with nothing naming the file, the revision stays.
    set(&mut s, "A1", "1");
    let revision = s.doc().unwrap().revision;
    s.execute("file.save", json!({"path": dir.join("third.xlsx")})).unwrap();
    assert_eq!(s.doc().unwrap().revision, revision);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gridcraft_json_keeps_the_setting_and_leaves_it_out_while_it_is_on() {
    // On writes nothing, so a workbook saves the same JSON as before the setting existed, and such
    // a file opens with it on; off is written and read back.
    let mut s = session();
    let bytes = io::save_bytes(&s.doc().unwrap().wb, "book.json").unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("recalculate_before_save"));
    let (wb, _) = io::open_bytes("book.json", &bytes).unwrap();
    assert!(wb.calc.recalculate_before_save);
    s.execute("formulas.calculationOptions", json!({"recalculateBeforeSave": false})).unwrap();
    let bytes = io::save_bytes(&s.doc().unwrap().wb, "book.json").unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("\"recalculate_before_save\": false"));
    let (wb, _) = io::open_bytes("book.json", &bytes).unwrap();
    assert!(!wb.calc.recalculate_before_save);
}
