//! WEBSERVICE through a host-installed fetcher. No fetcher ships with the app: these tests use a
//! canned one, and workbooks are built in code.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_engine::calc::WebFetcher;
use gridcraft_engine::{DocState, Session, Trust};
use serde_json::json;

/// Answers by exact URL; any other URL fails like an unreachable host.
#[derive(Debug)]
struct CannedWeb;

impl WebFetcher for CannedWeb {
    fn get(&self, url: &str) -> Option<String> {
        match url {
            "https://api.test/hello" => Some("hello".into()),
            "https://api.test/search?q=a%20b%26c" => Some("found".into()),
            "https://api.test/huge" => Some("x".repeat(32_768)),
            "https://api.test/limit" => Some("y".repeat(32_767)),
            "https://api.test/empty" => Some(String::new()),
            _ => None,
        }
    }
}

fn set(s: &mut Session, cell: &str, input: &str) {
    s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
}

fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse(cell).unwrap())
}

const VALUE_ERR: Value = Value::Error(CellError::Value);

#[test]
fn webservice_returns_what_the_fetcher_gives() {
    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    s.execute("file.new", json!({})).unwrap();
    set(&mut s, "V1", "=NA()");
    let cases: &[(&str, Value)] = &[
        ("=WEBSERVICE(\"https://api.test/hello\")", Value::from("hello")),
        ("=WEBSERVICE(\"https://api.test/search?q=\"&ENCODEURL(\"a b&c\"))", Value::from("found")),
        ("=WEBSERVICE(\"https://api.test/empty\")", Value::from("")),
        ("=LEN(WEBSERVICE(\"https://api.test/limit\"))", Value::Number(32_767.0)),
        ("=WEBSERVICE(\"https://api.test/huge\")", VALUE_ERR),
        ("=WEBSERVICE(\"https://nowhere.test/\")", VALUE_ERR),
        ("=WEBSERVICE(\"ftp://api.test/hello\")", VALUE_ERR),
        ("=WEBSERVICE(\"file:///etc/hosts\")", VALUE_ERR),
        ("=WEBSERVICE(\"\")", VALUE_ERR),
        ("=WEBSERVICE(\"https://api.test/\"&REPT(\"a\",2040))", VALUE_ERR),
        ("=WEBSERVICE(V1)", Value::Error(CellError::NA)),
        ("=IFERROR(WEBSERVICE(\"https://nowhere.test/\"),\"none\")", Value::from("none")),
    ];
    for (i, (formula, _)) in cases.iter().enumerate() {
        set(&mut s, &format!("A{}", i + 1), formula);
    }
    for (i, (formula, want)) in cases.iter().enumerate() {
        assert_eq!(&value(&s, &format!("A{}", i + 1)), want, "{formula}");
    }
}

/// Without a fetcher (the app as shipped) WEBSERVICE is #VALUE! for every URL.
#[test]
fn webservice_without_fetcher_is_value_error() {
    let mut s = Session::new();
    s.execute("file.new", json!({})).unwrap();
    set(&mut s, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    assert_eq!(value(&s, "A1"), VALUE_ERR);
}

fn temp(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gridcraft-webservice-{tag}-{}.xlsx", std::process::id()))
}

/// A workbook opened after the host installs a fetcher shows fetched values at once, and opens clean.
#[test]
fn opening_a_workbook_uses_the_installed_fetcher() {
    let path = temp("open");
    let mut writer = Session::new();
    writer.execute("file.new", json!({})).unwrap();
    set(&mut writer, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    assert_eq!(value(&writer, "A1"), VALUE_ERR);
    writer.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();

    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    s.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(value(&s, "A1"), Value::from("hello"));
    assert!(!s.doc().unwrap().is_dirty(), "recalculating on open must not leave the workbook modified");
}

/// A formula that reads a defined name holding WEBSERVICE is calculated with the fetcher on open too.
#[test]
fn opening_a_workbook_finds_webservice_in_defined_names() {
    let path = temp("name");
    let mut writer = Session::new();
    writer.execute("file.new", json!({})).unwrap();
    writer.execute("formulas.defineName", json!({"name": "RemoteData", "refersTo": "=WEBSERVICE(\"https://api.test/hello\")"})).unwrap();
    set(&mut writer, "A1", "=RemoteData");
    writer.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();

    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    s.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

/// `DocState::from_saved` keeps the file's values until an edit reaches them, fetcher or not.
#[test]
fn from_saved_documents_keep_their_values() {
    let mut writer = Session::new();
    writer.execute("file.new", json!({})).unwrap();
    set(&mut writer, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    let wb = (*writer.doc().unwrap().wb).clone();

    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    s.add_document(DocState::from_saved(wb, None, "saved".into(), Trust::FromFile));
    assert_eq!(value(&s, "A1"), VALUE_ERR);
}

/// Only the formulas that reach WEBSERVICE are calculated when a document opens: an unused name
/// that mentions it, and unrelated formulas (dynamic ones included), are left alone.
#[test]
fn opening_calculates_only_formulas_that_reach_webservice() {
    let mut writer = Session::new();
    writer.execute("file.new", json!({})).unwrap();
    writer.execute("formulas.defineName", json!({"name": "Unused", "refersTo": "=WEBSERVICE(\"https://api.test/hello\")"})).unwrap();
    set(&mut writer, "A1", "=1+1");
    let wb = (*writer.doc().unwrap().wb).clone();
    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    let mut d = DocState::new(wb, None, "unused".into(), Trust::FromFile);
    d.calc.last_recalc_cells = 999;
    s.add_document(d);
    assert_eq!(s.doc().unwrap().calc.last_recalc_cells, 999, "nothing reaches the name, so nothing is calculated");

    let mut writer = Session::new();
    writer.execute("file.new", json!({})).unwrap();
    set(&mut writer, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut writer, "A2", "=INDIRECT(\"C1\")");
    set(&mut writer, "A3", "=RAND()");
    set(&mut writer, "A4", "=OFFSET(C1,0,0)");
    let wb = (*writer.doc().unwrap().wb).clone();
    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    let d = DocState::new(wb, None, "dynamic".into(), Trust::FromFile);
    let rand_before = d.wb.sheet(0).unwrap().value(CellRef::parse("A3").unwrap());
    s.add_document(d);
    assert_eq!(value(&s, "A1"), Value::from("hello"));
    assert_eq!(value(&s, "A3"), rand_before, "RAND() must not be recalculated by the open-time pass");
    assert_eq!(s.doc().unwrap().calc.last_recalc_cells, 1, "only the WEBSERVICE cell is calculated");
}
