use super::*;

thread_local! {
    /// The program of this test, in place of the environment variable every test shares.
    pub(super) static PROGRAM: std::cell::RefCell<Option<std::ffi::OsString>> = const { std::cell::RefCell::new(None) };
}

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn answer(columns: Json, rows: Json) -> Json {
    json!({"results": [{"columns": columns, "rows": rows, "truncated": false, "errors": []}]})
}

#[test]
fn text_stays_text_and_dates_become_dates() {
    let a = answer(
        json!([{"name": "Code"}, {"name": "Day", "date_kind": "date"}, {"name": "At", "date_kind": "datetime"}, {"name": "Hour", "date_kind": "time"}]),
        json!([["001", "2026-01-02", "2026-01-02T12:00:00", "1899-12-30T06:00:00"], ["=1+1", "1850-01-01", null, "1899-12-30"]]),
    );
    for dates in [DateSystem::D1900, DateSystem::D1904] {
        let (wb, src, _) = read_answer(&a, dates, None).unwrap();
        let sh = wb.sheet(0).unwrap();
        assert_eq!(src.a1(), "A1:D3");
        assert_eq!(sh.value(at("A2")), Value::text("001"));
        assert_eq!(sh.value(at("A3")), Value::text("=1+1"));
        assert!(sh.cell(at("A3")).unwrap().formula.is_none());
        let day = date::serial_from_ymd(dates, 2026, 1, 2).unwrap();
        assert_eq!(sh.value(at("B2")), Value::number(day));
        assert_eq!(sh.value(at("C2")), Value::number(day + 0.5));
        assert_eq!(sh.value(at("D2")), Value::number(0.25));
        assert_eq!(sh.value(at("B3")), Value::text("1850-01-01"), "a sheet has no such date");
        assert_eq!(sh.value(at("C3")), Value::Empty);
        assert_ne!(wb.styles.get(sh.style_id(at("B2"))).num_fmt.as_str(), "General");
    }
}

#[test]
fn a_cut_answer_is_refused_unless_a_limit_asked_for_it() {
    let mut a = answer(json!([{"name": "N"}]), json!([[1]]));
    a["results"][0]["truncated"] = json!(true);
    assert!(read_answer(&a, DateSystem::D1900, None).is_err());
    assert!(read_answer(&a, DateSystem::D1900, Some(1)).unwrap().2.truncated);
    let two = answer(json!([{"name": "N"}]), json!([[1], [2]]));
    assert!(read_answer(&two, DateSystem::D1900, Some(1)).is_err(), "more rows than asked for");
}

#[test]
fn times_and_zones_are_read_or_stay_as_written() {
    let a = answer(
        json!([{"name": "Hour", "date_kind": "time"}, {"name": "At", "date_kind": "datetimezone"}]),
        json!([["06:00:00", "2026-01-02T12:00:00Z"], ["x", "2026-01-02T12:00:00.5-05:30"], ["1899-12-30", "2026-01-02T12:00:00"]]),
    );
    let (wb, ..) = read_answer(&a, DateSystem::D1900, None).unwrap();
    let value = |a1: &str| wb.sheet(0).unwrap().value(at(a1));
    assert_eq!(value("A2"), Value::number(0.25));
    assert_eq!(value("A3"), Value::text("x"));
    assert_eq!(value("A4"), Value::number(0.0));
    let noon = Value::number(date::serial_from_ymd(DateSystem::D1900, 2026, 1, 2).unwrap() + 0.5);
    assert_eq!(value("B2"), noon);
    assert_eq!(value("B4"), noon);
    assert!(matches!(value("B3"), Value::Number(_)));
}

#[test]
fn hostile_answers_are_errors() {
    for a in [
        json!(null),
        json!([]),
        json!({"results": []}),
        json!({"results": [{"columns": {}, "rows": []}]}),
        json!({"results": [{"columns": [], "rows": []}]}),
        json!({"results": [{"error": {"message": "boom"}, "columns": [], "rows": []}]}),
        json!({"error": "boom"}),
    ] {
        assert!(read_answer(&a, DateSystem::D1900, None).is_err(), "{a}");
    }
    // Rows shorter or longer than the columns, values of another shape and dates that aren't.
    let odd = answer(
        json!([{"name": 1, "date_kind": "date"}, {"date_kind": "time"}]),
        json!([[], 3, ["9999999999999999999-1-1", "T"], ["2026-01-02T", "x", 5], [{"a": 1}, [2]], ["1-2", "T1:2"]]),
    );
    assert_eq!(read_answer(&odd, DateSystem::D1900, None).unwrap().1.a1(), "A1:B7");
}

/// Sets a program that keeps what it was given and answers with `answer`.
#[cfg(unix)]
fn program(dir: &std::path::Path, answer: &Json) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("program");
    let given = dir.join("given");
    std::fs::write(&path, format!("#!/bin/sh\ncat > '{}'\ncat <<'END'\n{answer}\nEND\n", given.display())).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    PROGRAM.with(|p| *p.borrow_mut() = Some(path.into_os_string()));
}

#[cfg(unix)]
#[test]
fn a_query_lands_on_the_sheet_as_one_undo_step() {
    let dir = tempfile::tempdir().unwrap();
    let rows = answer(json!([{"name": "Region"}, {"name": "Sales"}]), json!([["North", 10], ["South", 32]]));
    program(dir.path(), &rows);
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "B2", "input": "old"})).unwrap();
    let query = "let a = \"é\" in\n#table({}, {})";
    let folder = dir.path().to_str().unwrap();
    let out = s.execute(ID, json!({"query": query, "folder": folder, "at": "B2"})).unwrap();
    assert_eq!(out["range"], "B2:C4");
    let value = |s: &Session, a1: &str| s.doc().unwrap().wb.sheet(0).unwrap().value(at(a1));
    assert_eq!(value(&s, "C4"), Value::number(32.0));
    let given: Json = serde_json::from_slice(&std::fs::read(dir.path().join("given")).unwrap()).unwrap();
    assert_eq!(given[0]["params"]["expression"], query);
    assert_eq!(given[0]["params"]["data_root"], folder);
    assert!(given[0]["params"].get("allow_connectors").is_none(), "no network source is asked for");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "B2"), Value::text("old"));
}

#[cfg(unix)]
#[test]
fn a_folder_outside_the_read_root_never_reaches_the_program() {
    use crate::file_access::{AutomationRoots, confine};
    let (root, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    program(other.path(), &answer(json!([{"name": "N"}]), json!([[1]])));
    let roots = AutomationRoots::new(Some(root.path()), None).unwrap();
    let mut s = Session::new();
    s.new_workbook();
    let p = json!({"query": "1", "folder": other.path().to_str().unwrap()});
    assert!(confine(roots.as_ref(), || s.execute(ID, p)).is_err());
    assert!(!other.path().join("given").exists());
}

#[cfg(unix)]
#[test]
fn a_stored_script_never_starts_the_program() {
    let dir = tempfile::tempdir().unwrap();
    program(dir.path(), &answer(json!([{"name": "N"}]), json!([[1]])));
    let mut s = Session::new();
    s.new_workbook();
    let steps = json!([{"command": "cell.set", "params": {"cell": "A1", "input": "1"}}, {"command": ID, "params": {"query": "1"}}]);
    assert!(s.execute("automate.runScript", json!({"commands": steps})).is_err());
    assert!(!dir.path().join("given").exists());
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().value(at("A1")), Value::Empty, "refused before any step");
}

#[cfg(unix)]
#[test]
fn a_new_sheet_gets_a_table_whatever_names_are_taken() {
    let dir = tempfile::tempdir().unwrap();
    program(dir.path(), &answer(json!([{"name": "N"}]), json!([[1]])));
    let mut s = Session::new();
    s.new_workbook();
    s.execute("formulas.defineName", json!({"name": "Table1", "refersTo": "=Sheet1!$A$1"})).unwrap();
    s.execute(ID, json!({"query": "1"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(1).unwrap().tables.len(), 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 1, "one undo step");
}
