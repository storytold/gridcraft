//! WEBSERVICE through a host-installed fetcher. No fetcher ships with the app: these tests use a
//! canned one, and workbooks are built in code.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_engine::calc::{WebFetcher, WebOrigin, WebReason, WebRequest};
use gridcraft_engine::{DocState, Session, Trust};
use gridcraft_model::DefinedName;
use serde_json::json;

/// Answers by exact URL; any other URL fails like an unreachable host.
#[derive(Debug)]
struct CannedWeb;

impl WebFetcher for CannedWeb {
    fn get(&self, request: &WebRequest<'_>) -> Option<String> {
        match request.url {
            "https://api.test/hello" => Some("hello".into()),
            "https://api.test/search?q=a%20b%26c" => Some("found".into()),
            "https://api.test/huge" => Some("x".repeat(32_768)),
            "https://api.test/limit" => Some("y".repeat(32_767)),
            "https://api.test/empty" => Some(String::new()),
            "https://api.test/list" => Some("a,b".into()),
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
/// that mentions it, and unrelated formulas (volatile ones included), are left alone. INDIRECT and
/// OFFSET are calculated too, since either may read a fetched cell.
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
    // The WEBSERVICE cell and the two formulas that may read it through a computed reference.
    assert_eq!(s.doc().unwrap().calc.last_recalc_cells, 3, "RAND() and unrelated formulas are not calculated");
}

/// A document for `writer`'s workbook as an open would build it, before a session adds it.
fn document(writer: &Session, title: &str) -> DocState {
    DocState::new((*writer.doc().unwrap().wb).clone(), None, title.into(), Trust::FromFile)
}

fn cell_of(d: &DocState, cell: &str) -> Value {
    d.wb.sheet(0).unwrap().value(CellRef::parse(cell).unwrap())
}

fn session_with_fetcher() -> Session {
    let mut s = Session::new();
    s.set_web_fetcher(Some(Arc::new(CannedWeb)));
    s
}

/// A formula that reads a fetched cell through INDIRECT has no graph edge to it, so it is
/// recalculated too; a volatile formula that reads nothing dynamically is not.
#[test]
fn opening_recalculates_dynamic_readers_of_fetched_cells() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "C1", "=INDIRECT(\"A1\")");
    set(&mut w, "C2", "=RAND()");
    let d = document(&w, "indirect");
    let rand = cell_of(&d, "C2");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), Value::from("hello"));
    assert_eq!(value(&s, "C1"), Value::from("hello"));
    assert_eq!(value(&s, "C2"), rand);
}

/// A response that spills brings more rounds of calculation, which still leave out unrelated
/// volatile formulas.
#[test]
fn opening_a_spilled_response_leaves_unrelated_volatile_formulas_alone() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=TEXTSPLIT(WEBSERVICE(\"https://api.test/list\"),\",\")");
    set(&mut w, "A5", "=RAND()");
    let d = document(&w, "spill");
    let rand = cell_of(&d, "A5");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), Value::from("a"));
    assert_eq!(value(&s, "B1"), Value::from("b"));
    assert_eq!(value(&s, "A5"), rand, "RAND() must not move in the spill rounds");
}

/// Only calls and names are looked at, not text that spells WEBSERVICE.
#[test]
fn opening_ignores_text_that_only_spells_webservice() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=RAND()+N(\"WEBSERVICE\")");
    let d = document(&w, "literal");
    let rand = cell_of(&d, "A1");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), rand);
}

/// A sheet-scoped name wins over a workbook name of the same spelling, as in evaluation: a cell
/// using it is selected only when the name it resolves to reaches WEBSERVICE.
#[test]
fn opening_resolves_names_from_the_sheet_that_uses_them() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    w.execute("formulas.defineName", json!({"name": "Remote", "refersTo": "=WEBSERVICE(\"https://api.test/hello\")"})).unwrap();
    w.execute("formulas.defineName", json!({"name": "Remote", "scope": "Sheet1", "refersTo": "=RAND()"})).unwrap();
    set(&mut w, "A1", "=Remote");
    let d = document(&w, "scoped");
    let local = cell_of(&d, "A1");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), local, "the sheet's own RAND() name must not be recalculated");
}

fn define(s: &mut Session, name: &str, scope: Option<&str>, refers_to: &str) {
    let mut p = json!({"name": name, "refersTo": refers_to});
    if let Some(sheet) = scope {
        p["scope"] = json!(sheet);
    }
    s.execute("formulas.defineName", p).unwrap();
}

/// Volatility inside a defined name is no reason to recalculate on open, but a name that reads
/// cells through INDIRECT stays dynamic.
#[test]
fn opening_looks_through_names_for_volatility() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    define(&mut w, "Roll", None, "=RAND()");
    define(&mut w, "Peek", None, "=INDIRECT(\"A1\")");
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "B1", "=Roll");
    set(&mut w, "C1", "=Peek");
    let d = document(&w, "names");
    let rand = cell_of(&d, "B1");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "B1"), rand, "a name holding RAND() reads no cell");
    assert_eq!(value(&s, "C1"), Value::from("hello"), "a name holding INDIRECT may read the fetched cell");
}

/// A named LAMBDA is a call, not a name, in the parse; it is followed like a name.
#[test]
fn opening_follows_named_lambda_calls() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    define(&mut w, "RemoteFetch", None, "=LAMBDA(e,WEBSERVICE(e))");
    set(&mut w, "A1", "=RemoteFetch(\"https://api.test/hello\")");
    let s = session_with_fetcher_for(&w, "lambda");
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

fn session_with_fetcher_for(w: &Session, title: &str) -> Session {
    let mut s = session_with_fetcher();
    s.add_document(document(w, title));
    s
}

/// A LET variable or LAMBDA parameter shadows a workbook name of the same spelling; a use that is
/// not shadowed still counts.
#[test]
fn opening_respects_let_and_lambda_bindings() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    define(&mut w, "Remote", None, "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "A1", "=LET(Remote,RAND(),Remote*2)");
    set(&mut w, "A2", "=LAMBDA(Remote,Remote+RAND())(1)");
    set(&mut w, "A3", "=LET(x,1,Remote)");
    let d = document(&w, "bindings");
    let (a1, a2) = (cell_of(&d, "A1"), cell_of(&d, "A2"));
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), a1, "the LET variable shadows the name");
    assert_eq!(value(&s, "A2"), a2, "the LAMBDA parameter shadows the name");
    assert_eq!(value(&s, "A3"), Value::from("hello"), "x does not shadow Remote");
}

/// `Sheet1!Name` is one name in the parse; it is resolved like evaluation does.
#[test]
fn opening_resolves_sheet_qualified_names() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    define(&mut w, "RemoteData", Some("Sheet1"), "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "A1", "=Sheet1!RemoteData");
    let s = session_with_fetcher_for(&w, "qualified");
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

/// A workbook-scoped name is read on the sheet of the formula using it: the same alias reaches
/// WEBSERVICE from one sheet and RAND from another.
#[test]
fn opening_resolves_workbook_aliases_per_calling_sheet() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    w.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    define(&mut w, "Alias", None, "=Remote");
    define(&mut w, "Remote", Some("Sheet1"), "=RAND()");
    define(&mut w, "Remote", Some("Two"), "=WEBSERVICE(\"https://api.test/hello\")");
    w.execute("sheet.activate", json!({"name": "Sheet1"})).ok();
    set(&mut w, "Sheet1!A1", "=Alias");
    set(&mut w, "Two!A1", "=Alias");
    let d = document(&w, "alias");
    let rand = cell_of(&d, "A1");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), rand, "on Sheet1 the alias is RAND()");
    let two = s.doc().unwrap().wb.sheet(1).unwrap().value(CellRef::parse("A1").unwrap());
    assert_eq!(two, Value::from("hello"), "on Two it is WEBSERVICE");
}

/// A built-in written with a file prefix is the same built-in: a volatile one stays out of the
/// open-time pass, and WEBSERVICE itself is found.
#[test]
fn opening_knows_built_ins_written_with_a_file_prefix() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "A2", "=_xlws._xlfn.RAND()");
    let d = document(&w, "prefixed-rand");
    let rand = cell_of(&d, "A2");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A2"), rand);

    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=_xlws._xlfn.WEBSERVICE(\"https://api.test/hello\")");
    let s = session_with_fetcher_for(&w, "prefixed");
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

/// Iterative calculation makes a formula with a LET variable dynamic for the sake of loops; that is
/// no reading of a fetched cell.
#[test]
fn opening_with_iterative_calculation_leaves_unrelated_volatile_formulas_alone() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    set(&mut w, "A2", "=LET(x,RAND(),x)");
    let mut wb = (*w.doc().unwrap().wb).clone();
    wb.calc.iterative = true;
    let d = DocState::new(wb, None, "iterative".into(), Trust::FromFile);
    let rand = cell_of(&d, "A2");
    let mut s = session_with_fetcher();
    s.add_document(d);
    assert_eq!(value(&s, "A1"), Value::from("hello"));
    assert_eq!(value(&s, "A2"), rand);
    assert!(s.doc().unwrap().wb.calc.iterative, "the setting is put back");
}

fn name(name: &str, formula: String) -> DefinedName {
    DefinedName { name: name.into(), scope: None, formula, comment: String::new(), hidden: false }
}

/// A chain of names longer than the scan follows is calculated rather than skipped.
#[test]
fn opening_follows_a_long_chain_of_names() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=Link_0");
    let mut wb = (*w.doc().unwrap().wb).clone();
    for i in 0..70 {
        wb.names.push(name(&format!("Link_{i}"), format!("Link_{}", i + 1)));
    }
    wb.names.push(name("Link_70", "WEBSERVICE(\"https://api.test/hello\")".into()));
    let mut s = session_with_fetcher();
    s.add_document(DocState::new(wb, None, "chain".into(), Trust::FromFile));
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

/// Past the graph build's budget on names a formula is dynamic, with no edge to what its name
/// reads; it stays a reader of the fetched cells.
#[test]
fn opening_keeps_readers_that_are_dynamic_by_the_name_budget() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    // 600 names of 8,000 characters spend the 4 MiB of definition text a build resolves.
    for i in 0..600 {
        set(&mut w, &format!("B{}", i + 1), &format!("=Big_{i}"));
    }
    set(&mut w, "C700", "=Tail");
    let mut wb = (*w.doc().unwrap().wb).clone();
    let filler = "x".repeat(250);
    let long = vec![format!("\"{filler}\""); 31].join("&");
    for i in 0..600 {
        wb.names.push(name(&format!("Big_{i}"), long.clone()));
    }
    // As large as the others, so it no longer fits what is left.
    wb.names.push(name("Tail", format!("IF(FALSE,{long},Sheet1!$A$1)")));
    let mut s = session_with_fetcher();
    s.add_document(DocState::new(wb, None, "budget".into(), Trust::FromFile));
    assert_eq!(value(&s, "C700"), Value::from("hello"));
}

/// Canned answers, counting the requests made.
#[derive(Debug, Default)]
struct CountingWeb(std::sync::atomic::AtomicUsize);

impl WebFetcher for CountingWeb {
    fn get(&self, request: &WebRequest<'_>) -> Option<String> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        CannedWeb.get(request)
    }
}

/// The previews answer as the cell would, and the step-by-step one asks for each URL once.
#[test]
fn formula_previews_use_the_fetcher() {
    let web = Arc::new(CountingWeb::default());
    let mut s = Session::new();
    s.set_web_fetcher(Some(web.clone()));
    s.execute("file.new", json!({})).unwrap();
    let formula = "=LEN(WEBSERVICE(\"https://api.test/hello\"))+1";
    let out = s.execute("formulas.evaluate", json!({"formula": formula})).unwrap();
    assert!(out.to_string().contains('6'), "{out}");
    web.0.store(0, std::sync::atomic::Ordering::SeqCst);
    let out = s.execute("formulas.evaluateFormula", json!({"formula": formula})).unwrap();
    assert!(!out.to_string().contains("#VALUE!"), "{out}");
    assert_eq!(web.0.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// What a host was told about each request: document number, path, trusted and reason.
#[derive(Debug, Default)]
struct Asked(std::sync::Mutex<Vec<(WebOrigin, WebReason)>>);

impl WebFetcher for Asked {
    fn get(&self, request: &WebRequest<'_>) -> Option<String> {
        self.0.lock().unwrap().push((request.origin.clone(), request.reason));
        CannedWeb.get(request)
    }
}

impl Asked {
    fn take(&self) -> Vec<(WebOrigin, WebReason)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

/// The one thing all requests since the last look were told.
fn told(asked: &Asked) -> (WebOrigin, WebReason) {
    let all = asked.take();
    let first = all.first().expect("a request was made").clone();
    assert!(all.iter().all(|r| *r == first), "{all:?}");
    first
}

#[test]
fn a_host_is_told_which_document_asks_and_why() {
    let formula = "=WEBSERVICE(\"https://api.test/hello\")";
    let asked = Arc::new(Asked::default());
    let mut s = Session::new();
    s.set_web_fetcher(Some(asked.clone()));

    s.execute("file.new", json!({})).unwrap();
    let made_here = s.doc().unwrap().uid;
    set(&mut s, "A1", formula);
    let (origin, reason) = told(&asked);
    assert_eq!((origin.document, origin.path, origin.trusted, reason), (Some(made_here), None, true, WebReason::Calculate));

    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", formula);
    let wb = (*w.doc().unwrap().wb).clone();
    s.add_document(DocState::new(wb, Some("/somewhere/book.xlsx".into()), "book".into(), Trust::FromFile));
    let from_file = s.doc().unwrap().uid;
    assert_ne!(from_file, made_here);
    let (origin, reason) = told(&asked);
    assert_eq!(
        (origin.document, origin.path.as_deref(), origin.trusted, reason),
        (Some(from_file), Some("/somewhere/book.xlsx"), false, WebReason::Open)
    );

    s.execute("formulas.evaluate", json!({"formula": formula})).unwrap();
    let (origin, reason) = told(&asked);
    assert_eq!((origin.document, origin.trusted, reason), (Some(from_file), false, WebReason::Preview));
    s.execute("formulas.evaluateFormula", json!({"formula": formula})).unwrap();
    assert_eq!(told(&asked).1, WebReason::Preview);

    s.execute("formulas.calculateNow", json!({})).unwrap();
    assert_eq!(told(&asked).1, WebReason::Calculate);
}

/// Formulas pasted from a file's workbook are asked for as untrusted, already in the calculation
/// the paste itself runs.
#[test]
fn a_paste_from_a_file_is_not_asked_for_as_trusted() {
    let formula = "=WEBSERVICE(\"https://api.test/hello\")";
    let asked = Arc::new(Asked::default());
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", formula);
    let wb = (*w.doc().unwrap().wb).clone();

    let mut s = Session::new();
    s.set_web_fetcher(Some(asked.clone()));
    s.add_document(DocState::from_saved(wb, None, "from file".into(), Trust::FromFile));
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    assert!(asked.take().is_empty());
    s.execute("edit.paste", json!({})).unwrap();
    assert!(!told(&asked).0.trusted);
}

/// Canned answers to a session with one new workbook, and the count of requests made.
fn counting_session() -> (Arc<CountingWeb>, Session) {
    let web = Arc::new(CountingWeb::default());
    let mut s = Session::new();
    s.set_web_fetcher(Some(web.clone()));
    s.execute("file.new", json!({})).unwrap();
    (web, s)
}

#[test]
fn evaluate_formula_does_not_fetch_from_a_branch_the_formula_skips() {
    let (web, mut s) = counting_session();
    let skipped = "=IF(FALSE,WEBSERVICE(\"https://api.test/hello\"),0)";
    s.execute("formulas.evaluateFormula", json!({"formula": skipped})).unwrap();
    assert_eq!(web.0.load(std::sync::atomic::Ordering::SeqCst), 0);
}

/// Names that call one another: the one met second is still found to reach WEBSERVICE.
#[test]
fn opening_resolves_a_cycle_of_names() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=RemoteA");
    set(&mut w, "B1", "=RemoteB");
    let mut wb = (*w.doc().unwrap().wb).clone();
    wb.names.push(name("RemoteA", "IF(TRUE,WEBSERVICE(\"https://api.test/hello\"),RemoteB)".into()));
    wb.names.push(name("RemoteB", "RemoteA".into()));
    wb.calc.mode = gridcraft_model::CalcMode::Manual;
    let mut s = session_with_fetcher();
    s.add_document(DocState::new(wb, None, "cycle".into(), Trust::FromFile));
    assert_eq!(value(&s, "A1"), Value::from("hello"));
    assert_eq!(value(&s, "B1"), Value::from("hello"));
}

#[test]
fn opening_finds_webservice_passed_as_a_function() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=MAP({\"https://api.test/hello\"},WEBSERVICE)");
    let s = session_with_fetcher_for(&w, "callback");
    assert_eq!(value(&s, "A1"), Value::from("hello"));
}

/// Volatile calls in definitions don't change what the name budget has room for.
#[test]
fn opening_keeps_budget_readers_behind_volatile_definitions() {
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    for i in 0..700 {
        set(&mut w, &format!("B{}", i + 1), &format!("=Big_{i}"));
    }
    set(&mut w, "C800", "=Tail");
    let mut wb = (*w.doc().unwrap().wb).clone();
    // 700 definitions of 6,800 characters are past the 4 MiB budget; with the calls renamed to
    // something shorter they would fit.
    let long = vec!["RANDBETWEEN(1,2)"; 400].join("+");
    for i in 0..700 {
        wb.names.push(name(&format!("Big_{i}"), long.clone()));
    }
    wb.names.push(name("Tail", format!("IF(FALSE,{long},Sheet1!$A$1)")));
    let mut s = session_with_fetcher();
    s.add_document(DocState::new(wb, None, "volatile-budget".into(), Trust::FromFile));
    assert_eq!(value(&s, "C800"), Value::from("hello"));
}

/// A region change recalculates without running a command.
#[test]
fn a_region_change_tells_the_fetcher_the_current_path() {
    let asked = Arc::new(Asked::default());
    let mut s = Session::new();
    s.set_web_fetcher(Some(asked.clone()));
    s.execute("file.new", json!({})).unwrap();
    set(&mut s, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    asked.take();
    s.active_mut().unwrap().path = Some("/saved/as.xlsx".into());
    s.set_region("de-DE").unwrap();
    assert_eq!(told(&asked).0.path.as_deref(), Some("/saved/as.xlsx"));
}

#[test]
fn a_failed_paste_leaves_the_fetcher_told_the_documents_own_trust() {
    let asked = Arc::new(Asked::default());
    let mut w = Session::new();
    w.execute("file.new", json!({})).unwrap();
    set(&mut w, "A1", "text");
    let wb = (*w.doc().unwrap().wb).clone();

    let mut s = Session::new();
    s.set_web_fetcher(Some(asked.clone()));
    s.add_document(DocState::from_saved(wb, None, "from file".into(), Trust::FromFile));
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    set(&mut s, "A1", "=WEBSERVICE(\"https://api.test/hello\")");
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("edit.paste", json!({})).is_err(), "A1 is locked");
    asked.take();
    // The host calculates by itself, with no command in between to refresh anything.
    let d = s.active_mut().unwrap();
    let mut wb = (*d.wb).clone();
    d.calc.recalc_all(&mut wb);
    assert!(told(&asked).0.trusted);
}
