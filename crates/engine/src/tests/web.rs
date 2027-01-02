//! Data › From Web: importing, refreshing by hand and by time, and what never fetches. A test
//! hands over responses itself, as the desktop app does with what it fetched.

use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{WebFormat, Workbook};
use serde_json::{Value as Json, json};

use crate::file_access::{AutomationRoots, confine};
use crate::web::{Delivered, WebResponse};
use crate::{DocState, Session, Trust};

const FEED: &str = "https://example.com/feed.csv?key=SECRET";
const MINUTE: f64 = 60_000.0;

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.web.host = true;
    s
}

fn answer(kind: &str, body: impl Into<Vec<u8>>) -> Result<WebResponse, String> {
    Ok(WebResponse { content_type: kind.into(), body: body.into() })
}

/// Hands `response` over for the one job waiting.
fn arrive(s: &mut Session, response: Result<WebResponse, String>) -> Delivered {
    let jobs = s.take_web_jobs();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    s.deliver_web(jobs[0].id, response).unwrap()
}

fn csv(rows: std::ops::Range<u32>) -> String {
    let mut text = String::from("id,amount,note\n");
    for i in rows {
        text.push_str(&format!("{i},{i}.5,=1+{i}\n"));
    }
    text
}

/// A workbook with the feed imported as `Feed`, and a sum over its amounts on the first sheet.
fn imported() -> Session {
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": FEED, "name": "Feed", "sheet": "Feed"})).unwrap();
    arrive(&mut s, answer("text/csv", csv(0..4))).result.unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "=SUM(Table1[amount])"})).unwrap();
    s
}

fn refresh(s: &mut Session, response: Result<WebResponse, String>) -> Delivered {
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    arrive(s, response)
}

fn wb(s: &Session) -> Arc<Workbook> {
    s.doc().unwrap().wb.clone()
}

fn value(s: &Session, sheet: usize, a1: &str) -> Value {
    wb(s).sheet(sheet).unwrap().value(CellRef::parse(a1).unwrap())
}

fn sum(s: &Session) -> f64 {
    match value(s, 0, "A1") {
        Value::Number(n) => n,
        v => panic!("{v:?}"),
    }
}

fn table(s: &Session) -> RangeRef {
    wb(s).sheet(1).unwrap().tables[0].range
}

fn connection(s: &mut Session) -> Json {
    s.execute("data.webConnections", json!({})).unwrap()["connections"][0].clone()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().undo.len()
}

/// The workbook saved and opened again, as a file from anyone.
fn reopened(s: &Session) -> Session {
    let bytes = gridcraft_xlsx::write_xlsx(&wb(s)).unwrap();
    let (book, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut t = session();
    t.add_document(DocState::new(book, None, "Reopened".into(), Trust::FromFile));
    t
}

#[test]
fn an_import_is_a_table_of_values_with_a_saved_connection_in_one_undo_step() {
    let mut s = session();
    let before = wb(&s);
    s.execute("data.fromWeb", json!({"url": FEED, "sheet": "Feed", "refreshEvery": 5})).unwrap();
    assert!(Arc::ptr_eq(&before, &wb(&s)), "nothing changes until the data is there");
    let r = arrive(&mut s, answer("text/csv", csv(0..4))).result.unwrap();
    assert_eq!((r["sheet"].as_str(), r["rows"].as_u64()), (Some("Feed"), Some(4)));
    assert_eq!(value(&s, 1, "C3"), Value::text("=1+1"), "text from the web is never a formula");
    assert_eq!(value(&s, 1, "B3"), Value::Number(1.5));
    let kept = &wb(&s).web_connections;
    assert_eq!((kept[0].url.as_str(), &kept[0].format, kept[0].interval_minutes), (FEED, &WebFormat::Csv, 5));
    assert_eq!(kept[0].table_id, Some(wb(&s).sheet(1).unwrap().tables[0].id));
    assert_eq!(undo_steps(&s), 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!((wb(&s).sheets.len(), wb(&s).web_connections.len()), (1, 0));
}

#[test]
fn a_refresh_resizes_the_table_and_recalculates_what_reads_it() {
    let mut s = imported();
    let first = sum(&s);
    let steps = undo_steps(&s);
    refresh(&mut s, answer("text/csv", csv(0..9))).result.unwrap();
    assert_eq!(table(&s).height(), 10);
    assert!(sum(&s) > first);
    assert_eq!(undo_steps(&s), steps + 1);
    refresh(&mut s, answer("text/csv", csv(0..2))).result.unwrap();
    assert_eq!(table(&s).height(), 3);
    assert_eq!(value(&s, 1, "A6"), Value::Empty, "rows the table gave up are cleared");
    assert!(sum(&s) < first);
    // A feed can be empty: its table keeps one blank row.
    refresh(&mut s, answer("text/csv", csv(0..0))).result.unwrap();
    assert_eq!((table(&s).height(), sum(&s)), (2, 0.0));
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!((table(&s).height(), sum(&s)), (5, first));
}

#[test]
fn the_same_data_again_changes_nothing() {
    let mut s = imported();
    let (before, steps) = (wb(&s), undo_steps(&s));
    let r = refresh(&mut s, answer("text/csv", csv(0..4))).result.unwrap();
    assert_eq!(r["changed"], json!(false));
    assert!(Arc::ptr_eq(&before, &wb(&s)));
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn a_refresh_that_fails_keeps_the_last_good_data_through_save_and_reopen() {
    let mut s = imported();
    let before = wb(&s);
    let cut = csv(0..9);
    let cases: Vec<(&str, Result<WebResponse, String>)> = vec![
        ("no answer", Err("the site answered 503".into())),
        ("an error page", answer("text/html", "<html><body><h1>Sorry</h1></body></html>")),
        ("a short last line", answer("text/csv", &cut.as_bytes()[..cut.len() - 7])),
        ("an open quote", answer("text/csv", "id,amount,note\n1,2.5,\"cut off\n3,4,")),
        ("another column", answer("text/csv", "id,amount,comment\n1,2,x\n")),
        ("nothing", answer("text/csv", "")),
        ("too much", answer("text/csv", vec![b'x'; crate::web::MAX_RESPONSE_BYTES + 1])),
    ];
    for (case, response) in cases {
        let r = refresh(&mut s, response);
        let e = r.result.unwrap_err();
        assert!(!e.contains("SECRET") && !e.contains("Sorry"), "{case}: {e}");
        assert!(Arc::ptr_eq(&before, &wb(&s)), "{case}");
        assert_eq!(connection(&mut s)["error"], json!(e), "{case}");
    }
    // Rows below the table are someone's: it doesn't grow over them.
    s.execute("cell.set", json!({"cell": "A7", "sheet": 1, "input": "mine"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    s.execute("cell.set", json!({"cell": "A7", "input": "mine"})).unwrap();
    refresh(&mut s, answer("text/csv", csv(0..9))).result.unwrap_err();
    assert_eq!(value(&s, 1, "A7"), Value::text("mine"));
    let first = sum(&s);
    let t = reopened(&s);
    assert_eq!((table(&t), sum(&t)), (table(&s), first));
    // It works again by itself once the data does.
    s.execute("cell.clear", json!({"cell": "A7"})).ok();
    let r = refresh(&mut s, answer("text/csv", csv(0..5)));
    r.result.unwrap();
    assert_eq!(connection(&mut s)["error"], Json::Null);
}

#[test]
fn a_workbook_from_a_file_fetches_nothing_until_the_person_allows_it() {
    let mut s = imported();
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 1, "refreshOnOpen": true})).unwrap();
    let mut t = reopened(&s);
    assert_eq!(connection(&mut t)["allowed"], json!(false));
    for minute in 0..5 {
        t.tick_web(f64::from(minute) * MINUTE);
    }
    t.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap_err();
    let all = t.execute("data.refreshAll", json!({})).unwrap();
    assert_eq!((all["fetching"].as_u64(), all["errors"].as_array().map(Vec::len)), (Some(0), Some(1)));
    // Neither an agent held to its folders nor a script can allow it, or bring its own address.
    let agent = AutomationRoots::none();
    let allow = json!({"sites": ["https://example.com"]});
    for (id, params) in [("data.allowConnections", allow.clone()), ("data.fromWeb", json!({"url": FEED})), ("data.webPreview", json!({"url": FEED}))]
    {
        assert!(confine(Some(&agent), || t.execute(id, params.clone())).is_err(), "{id}");
        let script = json!({"commands": [{"command": id, "params": params}], "trusted": true});
        assert!(t.execute("automate.runScript", script).is_err(), "{id}");
    }
    assert!(t.take_web_jobs().is_empty());

    // Consent is for the sites it names, of those the workbook has.
    t.execute("data.allowConnections", json!({})).unwrap_err();
    let other = t.execute("data.allowConnections", json!({"sites": ["https://example.org"]})).unwrap();
    assert_eq!((&other["allowed"], &connection(&mut t)["allowed"]), (&json!([]), &json!(false)));
    t.execute("data.allowConnections", allow).unwrap();
    arrive(&mut t, answer("text/csv", csv(0..6))).result.unwrap();
    assert_eq!(table(&t).height(), 7, "a connection that refreshes on open does so once allowed");
    // The permission is this workbook's and this session's.
    assert_eq!(connection(&mut reopened(&t))["allowed"], json!(false));
    t.execute("data.allowConnections", json!({"allow": false})).unwrap();
    t.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap_err();
}

#[test]
fn only_https_addresses_without_a_password_are_fetched() {
    let mut s = session();
    for url in ["http://example.com/a.csv", "https://me:secret@example.com/a.csv", "file:///c:/a.csv", "https://", "example.com"] {
        s.execute("data.fromWeb", json!({"url": url})).unwrap_err();
    }
    assert!(s.take_web_jobs().is_empty());
    // Where nothing can fetch (a script host, the web app) the command says so.
    s.web.host = false;
    s.execute("data.fromWeb", json!({"url": FEED})).unwrap_err();
}

#[test]
fn timed_refreshes_run_while_the_workbook_is_open_and_share_one_undo_step() {
    let mut s = imported();
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 10})).unwrap();
    let (steps, first) = (undo_steps(&s), sum(&s));
    // Another workbook is the active one all along.
    let doc = s.doc().unwrap().uid;
    s.new_workbook();
    let other = wb(&s);
    let start = s.tick_web(0.0).unwrap();
    assert!(start > 0.0 && s.take_web_jobs().is_empty(), "not due yet");
    let mut now = 0.0;
    for round in 1..4u32 {
        now += 10.0 * MINUTE;
        s.tick_web(now);
        s.tick_web(now + 1.0);
        let r = arrive(&mut s, answer("text/csv", csv(0..4 + round)));
        assert!(r.timed && r.doc == doc && r.result.is_ok(), "{r:?}");
    }
    assert!(Arc::ptr_eq(&other, &wb(&s)), "the active workbook isn't the one refreshed");
    // A failure waits a whole interval, and is said once.
    for repeated in [false, true] {
        now += 10.0 * MINUTE;
        s.tick_web(now);
        assert_eq!(arrive(&mut s, Err("the site answered 503".into())).repeated, repeated);
        s.tick_web(now + MINUTE);
        assert!(s.take_web_jobs().is_empty());
    }
    s.set_active(0);
    assert_eq!(table(&s).height(), 8);
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(sum(&s), first, "one Undo goes back to before the first of them");
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 0})).unwrap();
    assert_eq!(s.tick_web(now + 100.0 * MINUTE), None);
}

#[test]
fn data_that_arrives_late_is_not_written_into_something_else() {
    let mut s = imported();
    // The connection was deleted while its data was on its way.
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    s.execute("data.deleteConnection", json!({"name": "Feed"})).unwrap();
    let before = wb(&s);
    arrive(&mut s, answer("text/csv", csv(0..9))).result.unwrap_err();
    assert!(Arc::ptr_eq(&before, &wb(&s)));
    // Deleted and imported again into the same table: the first connection's data comes last.
    let mut s = imported();
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    let old = s.take_web_jobs();
    s.execute("data.deleteConnection", json!({"name": "Feed"})).unwrap();
    s.execute("data.fromWeb", json!({"url": FEED, "into": "Table1"})).unwrap();
    arrive(&mut s, answer("text/csv", csv(0..6))).result.unwrap();
    let before = wb(&s);
    assert!(s.deliver_web(old[0].id, answer("text/csv", csv(0..9))).is_none());
    assert!(Arc::ptr_eq(&before, &wb(&s)));
    // An edit made meanwhile is no reason to refuse it.
    let mut s = imported();
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    s.execute("cell.set", json!({"cell": "D9", "input": "typed meanwhile"})).unwrap();
    arrive(&mut s, answer("text/csv", csv(0..9))).result.unwrap();
    assert_eq!((table(&s).height(), value(&s, 0, "D9")), (10, Value::text("typed meanwhile")));
    // The workbook was closed.
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    let jobs = s.take_web_jobs();
    s.execute("file.close", json!({"force": true})).unwrap();
    s.new_workbook();
    assert!(!s.wants_web_job(jobs[0].id));
    assert!(s.deliver_web(jobs[0].id, answer("text/csv", csv(0..9))).is_none());
}

#[test]
fn formatting_the_person_chose_stays_and_new_rows_take_it() {
    let mut s = imported();
    s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    s.execute("home.numberFormat", json!({"range": "B2:B5", "format": "0.000"})).unwrap();
    refresh(&mut s, answer("text/csv", csv(3..12))).result.unwrap();
    let w = wb(&s);
    let sh = w.sheet(1).unwrap();
    let format = |a1: &str| w.styles.get(sh.style_id(CellRef::parse(a1).unwrap())).num_fmt.as_str().to_string();
    assert_ne!(format("B2"), "General");
    assert_eq!(format("B2"), format("B10"));
}

const PAGE: &str = r#"<html><head><meta charset="utf-8"></head><body>
<table class="layout"><tr><td>Menu<table id="rates">
<tr><th rowspan="2">Date</th><th colspan="2">Rates in SEK</th><th></th></tr>
<tr><th>1 EUR</th><th>1 USD</th><th></th></tr>
<tr><td>02/01/2026</td><td>10,8&nbsp;</td><td>9,2<br>x</td><td></td></tr>
<tr><td>05/01/2026</td><td>=1+1</td><td>&euro;</td><td></td></tr>
</table></td></tr></table>
<table><tr><th>City</th><th>City</th></tr><tr><td rowspan="2">Lund</td><td>1</td></tr><tr><td>2</td></tr></table>
<table><tr><th>Cut</th></tr><tr><td>off"#;

#[test]
fn a_page_shows_its_tables_and_the_one_picked_comes_in_as_the_page_shows_it() {
    let mut s = session();
    let url = "https://example.com/rates";
    s.execute("data.webPreview", json!({"url": url})).unwrap();
    arrive(&mut s, answer("text/html", PAGE)).result.unwrap();
    let seen = s.execute("data.webConnections", json!({})).unwrap()["preview"]["found"].clone();
    let names: Vec<&str> = seen["tables"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"rates") && names.contains(&"Table 3") && !names.contains(&"Table 4"), "{names:?}");
    // The page is at hand, so importing from it asks for nothing more.
    s.execute("data.fromWeb", json!({"url": url, "table": "rates", "name": "Rates"})).unwrap();
    assert!(s.take_web_jobs().is_empty());
    let w = wb(&s);
    let columns: Vec<&str> = w.sheet(1).unwrap().tables[0].columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["Date", "Rates in SEK\n1 EUR", "Rates in SEK\n1 USD"]);
    assert_eq!((value(&s, 1, "B2"), value(&s, 1, "B3")), (Value::text("10,8"), Value::text("=1+1")));
    let before = wb(&s);
    // The same labels under another group are other data.
    for page in [
        PAGE.replace("Rates in SEK", "Rates in NOK"),
        PAGE.replace("id=\"rates\"", ""),
        "<p>Moved</p>".into(),
        PAGE.split("05/01").next().unwrap().into(),
    ] {
        s.execute("data.refreshConnection", json!({"name": "Rates"})).unwrap();
        arrive(&mut s, answer("text/html", page)).result.unwrap_err();
        assert!(Arc::ptr_eq(&before, &wb(&s)));
    }
    s.execute("data.refreshConnection", json!({"name": "Rates"})).unwrap();
    arrive(&mut s, answer("text/html", PAGE.replace("10,8", "11,1"))).result.unwrap();
    assert_eq!(value(&s, 1, "B2"), Value::text("11,1"));
}

#[test]
fn json_records_keep_their_types_and_fill_columns_by_name() {
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": "https://example.com/api", "name": "Feed"})).unwrap();
    let first = r#"[{"id": 1, "name": "2026-01-05", "ok": true}, {"id": 2, "ok": null, "extra": "=A1"}]"#;
    arrive(&mut s, answer("application/json", first)).result.unwrap();
    assert_eq!((value(&s, 1, "A2"), value(&s, 1, "B2"), value(&s, 1, "C2")), (Value::Number(1.0), Value::text("2026-01-05"), Value::Bool(true)));
    assert_eq!((value(&s, 1, "B3"), value(&s, 1, "D3")), (Value::Empty, Value::text("=A1")));
    let before = wb(&s);
    for bad in [
        r#"[{"id": 1, "name": "a", "ok": true, "extra": [1]}]"#,
        r#"[{"error": "busy"}]"#,
        r#"{"id": 1}"#,
        r#"[{"id": 1}] x"#,
        "[{}]",
        "[{\"id\": 1",
        r#"[{"id": 9007199254740993.0, "name": "a", "ok": true, "extra": "x"}]"#,
    ] {
        refresh(&mut s, answer("application/json", bad)).result.unwrap_err();
        assert!(Arc::ptr_eq(&before, &wb(&s)), "{bad}");
    }
    refresh(&mut s, answer("application/json", r#"[{"extra": "x", "ok": false, "name": "b", "id": 7}]"#)).result.unwrap();
    assert_eq!((value(&s, 1, "A2"), value(&s, 1, "D2")), (Value::Number(7.0), Value::text("x")));
}

#[test]
fn an_import_can_fill_a_table_that_is_there() {
    let mut s = session();
    s.execute("range.setValues", json!({"range": "C5", "values": [["id", "amount", "note"], [0, 0, "old"]]})).unwrap();
    s.execute("insert.table", json!({"range": "C5:E6", "header": true, "name": "Mine"})).unwrap();
    let import = |s: &mut Session, into: &str| s.execute("data.fromWeb", json!({"url": FEED, "into": into}));
    import(&mut s, "Nobody").unwrap_err();
    import(&mut s, "Mine").unwrap();
    arrive(&mut s, answer("text/csv", csv(0..4))).result.unwrap();
    assert_eq!((wb(&s).sheets.len(), value(&s, 0, "D9")), (1, Value::Number(3.5)));
    import(&mut s, "Mine").unwrap_err();
    // A table made while the data is on its way may get the id of one that went.
    let mut s = session();
    s.execute("range.setValues", json!({"range": "A1", "values": [["n", "", "n"], [1, "", "mine"]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:A2", "header": true})).unwrap();
    import(&mut s, "Table1").unwrap();
    s.execute("table.convertToRange", json!({"table": "Table1"})).unwrap();
    s.execute("insert.table", json!({"range": "C1:C2", "header": true})).unwrap();
    arrive(&mut s, answer("text/csv", "n\n7\n")).result.unwrap_err();
    assert_eq!(value(&s, 0, "C2"), Value::text("mine"));
    // It may also be made in the same place, around what the person typed there.
    import(&mut s, "Table1").unwrap();
    s.execute("table.convertToRange", json!({"table": "Table1"})).unwrap();
    s.execute("cell.set", json!({"cell": "C2", "input": "typed"})).unwrap();
    s.execute("insert.table", json!({"range": "C1:C2", "header": true})).unwrap();
    arrive(&mut s, answer("text/csv", "n\n7\n")).result.unwrap_err();
    assert_eq!(value(&s, 0, "C2"), Value::text("typed"));
}

#[test]
fn refresh_all_brings_the_new_data_to_the_pivot_tables_that_read_it() {
    let mut s = imported();
    s.execute("insert.pivotTable", json!({"source": "Table1", "sheet": 0, "destination": "Sheet1!F1", "values": ["amount"]})).unwrap();
    let shown = |s: &Session| {
        let w = wb(s);
        let sheet = w.sheets.iter().find(|sh| !sh.pivots.is_empty()).unwrap();
        let report = sheet.pivots[0].last_range.unwrap();
        sheet.cells.iter_range(report).find_map(|(_, c)| if let Value::Number(n) = c.value { Some(n) } else { None })
    };
    let old = (shown(&s), value(&s, 1, "A2"));
    s.execute("data.refreshAll", json!({})).unwrap();
    let steps = undo_steps(&s);
    arrive(&mut s, answer("text/csv", csv(5..9))).result.unwrap();
    assert!(shown(&s) != old.0 && value(&s, 1, "A2") != old.1);
    assert_eq!(undo_steps(&s), steps + 1, "the data and the report are one step");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!((shown(&s), value(&s, 1, "A2")), old);
    // One that read only rows that went is named.
    s.execute("insert.pivotTable", json!({"source": "Feed!A3:C5", "sheet": 0, "destination": "Sheet1!K1"})).unwrap();
    s.execute("data.refreshAll", json!({})).unwrap();
    let r = arrive(&mut s, answer("text/csv", csv(0..1))).result.unwrap();
    assert_eq!(r["errors"].as_array().unwrap().len(), 1, "{r}");
}

#[test]
fn looking_at_an_address_allows_nothing_and_a_late_look_is_dropped() {
    let mut s = imported();
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 1})).unwrap();
    s.execute("data.allowConnections", json!({"allow": false})).unwrap();
    s.execute("data.webPreview", json!({"url": "https://example.com/old.csv"})).unwrap();
    let old = s.take_web_jobs();
    s.execute("data.webPreview", json!({"url": "https://example.com/new.csv"})).unwrap();
    arrive(&mut s, answer("text/csv", "new\n1\n")).result.unwrap();
    assert!(s.deliver_web(old[0].id, answer("text/csv", "old\n1\n")).is_none());
    let state = s.execute("data.webConnections", json!({})).unwrap();
    assert_eq!(state["preview"]["url"], json!("https://example.com/new.csv"));
    // Another workbook's look leaves this one's.
    let first = s.doc().unwrap().uid;
    s.new_workbook();
    s.execute("data.webPreview", json!({"url": "https://example.com/other.csv"})).unwrap();
    arrive(&mut s, answer("text/csv", "other\n1\n")).result.unwrap();
    let state = s.execute_in(crate::Target::Doc(first), "data.webConnections", json!({})).unwrap();
    assert_eq!(state["preview"]["url"], json!("https://example.com/new.csv"));
    s.execute("file.close", json!({"force": true})).unwrap();
    assert_eq!(s.doc().unwrap().uid, first);
    // The workbook's own connection to the same site didn't come along.
    assert_eq!(state["connections"][0]["allowed"], json!(false));
    s.tick_web(5.0 * MINUTE);
    assert!(s.take_web_jobs().is_empty());
    // Taking the permission back also stops an import on its way.
    s.execute("data.fromWeb", json!({"url": "https://example.com/new.csv?2"})).unwrap();
    let job = s.take_web_jobs();
    s.execute("data.fromWeb", json!({"url": "https://example.com/new.csv?3"})).unwrap();
    s.execute("data.allowConnections", json!({"allow": false})).unwrap();
    assert!(s.take_web_jobs().is_empty());
    let before = wb(&s);
    assert!(s.deliver_web(job[0].id, answer("text/csv", "a\n1\n")).is_none());
    assert!(Arc::ptr_eq(&before, &wb(&s)));
}

#[test]
fn digits_a_number_would_lose_stay_as_text() {
    let long = ["9007199254740993", "00123", "'5", "123456789012345.01", "5%", "1e-400"];
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": FEED})).unwrap();
    arrive(
        &mut s,
        answer(
            "text/csv",
            format!("id,n\n{},1\n{},0.30000000000000004\n{},-1.50\n{},-2e-3\n{},0\n{},0.0\n", long[0], long[1], long[2], long[3], long[4], long[5]),
        ),
    )
    .result
    .unwrap();
    for (row, text) in (2..).zip(long) {
        assert_eq!(value(&s, 1, &format!("A{row}")), Value::text(text));
        assert!(matches!(value(&s, 1, &format!("B{row}")), Value::Number(_)));
    }
    s.execute("data.fromWeb", json!({"url": "https://example.com/list"})).unwrap();
    arrive(&mut s, answer("application/json", format!(r#"[{{"id":{},"n":-12}}]"#, long[0]))).result.unwrap();
    assert_eq!((value(&s, 2, "A2"), value(&s, 2, "B2")), (Value::text(long[0]), Value::Number(-12.0)));
}

#[test]
fn page_text_is_what_the_page_shows() {
    let page = "<!-- <meta charset=windows-1251> --><meta charset=utf-8><table><tr><th>City</th><th>Fee</th></tr>\
        <tr><th>Q1</th><td></td></tr><tr><td><span style='display: none'>007<span>x</span></span>Malm\u{f6} &mdash; 5&euro;</td><td>1</td></tr>\
        <tr><td><b hidden>008</b>R&amp;D Malm\u{f6}<br hidden>A&amp;B < 5' caf\u{e9}s</td><td><template>9<template>9</template>9</template>2</td></tr></table>\
        <template><table><tr><td>{{row}}</td></tr></table></template>";
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": "https://example.com/p"})).unwrap();
    arrive(&mut s, answer("text/html", page)).result.unwrap();
    assert_eq!(value(&s, 1, "A1"), Value::text("City"));
    assert_eq!(value(&s, 1, "A2"), Value::text("Q1"), "a row's name isn't a second heading");
    assert_eq!(value(&s, 1, "A3"), Value::text("Malm\u{f6} \u{2014} 5\u{20ac}"));
    assert_eq!((value(&s, 1, "A4"), value(&s, 1, "B4")), (Value::text("R&D Malm\u{f6} A&B < 5' caf\u{e9}s"), Value::text("2")));
    // Two columns that name each row aren't a second heading either; one under a blank corner is.
    for (second, first_row) in [("<th>N</th><th>Q1</th><td></td>", "N"), ("<td></td><th>Q1</th><th>Q2</th>", "x")] {
        let page = format!("<table><tr><th>R</th><th>Q</th><th>V</th></tr><tr>{second}</tr><tr><td>x</td><td>y</td><td>1</td></tr></table>");
        s.execute("data.fromWeb", json!({"url": "https://example.com/p"})).unwrap();
        arrive(&mut s, answer("text/html", page)).result.unwrap();
        let last = wb(&s).sheets.len() - 1;
        assert_eq!(value(&s, last, "A2"), Value::text(first_row), "{second}");
    }
    // Bytes that don't fit the character set the page names aren't replaced unseen.
    let before = wb(&s);
    s.execute("data.fromWeb", json!({"url": "https://example.com/p"})).unwrap();
    arrive(&mut s, answer("text/html; charset=utf-8", b"<table><tr><th>A</th></tr><tr><td>Caf\xe9</td></tr></table>".to_vec())).result.unwrap_err();
    // A page that broke off in the table's closing tag, a tag too long to be read to its end, and
    // small pages that would fill the memory are refused.
    let row = "<table><tr><th>A</th></tr><tr><td>1</td></tr>";
    let long = format!("<table><tr><th>A</th></tr><tr><td><b {}hidden>9</b>1</td></tr></table>", "x ".repeat(5_000));
    let wide = format!("<table><tr><th colspan=16383>A</th><th>B</th></tr>{}</table>", "<tr></tr>".repeat(500_000));
    let group = format!("<tr><th colspan=16384>{}</th></tr><tr>{}</tr>", "g".repeat(32_000), "<th>n</th>".repeat(16_384));
    // A heading that is too long once the second of its name has its number.
    let twice = format!("<table><tr><th colspan=2>{}</th></tr><tr><th>n</th><th>n</th></tr><tr><td>1</td><td>2</td></tr></table>", "g".repeat(253));
    for page in [format!("{row}</table"), long, wide, twice, format!("<table>{group}<tr><td>1</td></tr></table>")] {
        s.execute("data.fromWeb", json!({"url": "https://example.com/p"})).unwrap();
        arrive(&mut s, answer("text/html", page)).result.unwrap_err();
    }
    assert!(Arc::ptr_eq(&before, &wb(&s)));
}

#[test]
fn an_address_is_asked_for_as_a_browser_would_and_read_in_the_character_set_it_names() {
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": "https://m\u{fc}nchen.de/\u{e5}.csv"})).unwrap();
    let job = s.take_web_jobs().remove(0);
    assert_eq!(job.url, "https://xn--mnchen-3ya.de/%C3%A5.csv");
    // Names that differ in case only are the same column, as everywhere else.
    let kind = "text/csv; x-charset=windows-1251; charset=\"utf-8\"";
    s.deliver_web(job.id, answer(kind, "caf\u{e9},CAF\u{c9}\n1,2\n")).unwrap().result.unwrap();
    assert_eq!((value(&s, 1, "A1"), value(&s, 1, "B1")), (Value::text("caf\u{e9}"), Value::text("CAF\u{c9}2")));
}

#[test]
fn what_is_on_its_way_to_a_workbook_goes_when_it_closes() {
    let mut s = imported();
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    let job = s.take_web_jobs().remove(0);
    assert!(s.wants_web_job(job.id));
    s.close_document(0);
    assert!(!s.wants_web_job(job.id));
}

#[test]
fn a_filtered_table_or_one_with_a_python_cell_keeps_its_data() {
    for (command, params) in [("data.filterBy", json!({"column": 0, "values": ["1"]})), ("python.set", json!({"cell": "B2", "code": "1 + 1"}))] {
        let mut s = imported();
        s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
        s.execute("selection.set", json!({"range": "A1"})).unwrap();
        s.execute(command, params).unwrap();
        let before = wb(&s);
        refresh(&mut s, answer("text/csv", csv(5..12))).result.unwrap_err();
        assert!(Arc::ptr_eq(&before, &wb(&s)), "{command}");
    }
}

#[test]
fn blank_rows_that_come_and_go_reach_formulas_and_take_the_format() {
    let mut s = imported();
    s.execute("cell.set", json!({"cell": "A2", "input": "=ROWS(Table1)"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    s.execute("home.numberFormat", json!({"range": "B2:B5", "format": "0.000"})).unwrap();
    refresh(&mut s, answer("text/csv", csv(0..4) + ",,\n,,\n")).result.unwrap();
    assert_eq!(value(&s, 0, "A2"), Value::Number(6.0));
    refresh(&mut s, answer("text/csv", csv(0..5) + ",,\n")).result.unwrap();
    let w = wb(&s);
    let format = |a1: &str| w.styles.get(w.sheet(1).unwrap().style_id(CellRef::parse(a1).unwrap())).num_fmt.as_str().to_string();
    assert_eq!(format("B6"), format("B2"), "a row that came in blank");
    refresh(&mut s, answer("text/csv", csv(0..5))).result.unwrap();
    assert_eq!(value(&s, 0, "A2"), Value::Number(5.0));
}

#[test]
fn a_timer_waits_after_a_slow_failure_and_stops_with_its_table() {
    let mut s = imported();
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 1})).unwrap();
    s.tick_web(MINUTE);
    let job = s.take_web_jobs();
    s.tick_web(3.0 * MINUTE);
    s.deliver_web(job[0].id, Err("the request timed out".into())).unwrap().result.unwrap_err();
    s.tick_web(3.0 * MINUTE + 10.0);
    assert!(s.take_web_jobs().is_empty(), "not at once again");
    s.execute("home.deleteSheet", json!({"sheet": "Feed"})).unwrap();
    s.tick_web(9.0 * MINUTE);
    assert!(s.take_web_jobs().is_empty());
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap_err();
}

#[test]
fn data_isnt_written_into_an_open_group_that_may_be_rolled_back() {
    let mut s = imported();
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap();
    let group = s.group_begin("Macro").unwrap();
    let before = wb(&s);
    arrive(&mut s, answer("text/csv", csv(0..9))).result.unwrap_err();
    assert!(Arc::ptr_eq(&before, &wb(&s)));
    s.group_rollback(group).unwrap();
}

#[test]
fn a_csv_field_means_the_same_whatever_the_others_hold() {
    let mut s = session();
    s.execute("data.fromWeb", json!({"url": FEED, "name": "Feed"})).unwrap();
    arrive(&mut s, answer("text/csv", "id,day,iso\nA,03/04/2026,2026-04-03\nB,13/04/2026,2026-04-13\n")).result.unwrap();
    let first = (value(&s, 1, "B2"), value(&s, 1, "C2"));
    refresh(&mut s, answer("text/csv", "id,day,iso\nA,03/04/2026,2026-04-03\n")).result.unwrap();
    assert_eq!((value(&s, 1, "B2"), value(&s, 1, "C2")), first);
    assert_eq!(first.0, Value::text("03/04/2026"), "day or month first is a guess");
    assert!(matches!(first.1, Value::Number(_)));
}

#[test]
fn an_import_fills_the_table_it_was_asked_for_and_leaves_no_key_behind() {
    let mut s = session();
    for (at, name) in [("A1:A2", "First"), ("D1:D2", "Second")] {
        s.execute("cell.set", json!({"cell": &at[..2], "input": "n"})).unwrap();
        s.execute("insert.table", json!({"range": at, "header": true})).unwrap();
        let made = wb(&s).sheet(0).unwrap().tables.last().unwrap().name.clone();
        s.execute("table.rename", json!({"table": made, "name": name})).unwrap();
    }
    s.execute("data.fromWeb", json!({"url": FEED, "into": "First"})).unwrap();
    s.execute("table.rename", json!({"table": "First", "name": "Earlier"})).unwrap();
    s.execute("table.rename", json!({"table": "Second", "name": "First"})).unwrap();
    arrive(&mut s, answer("text/csv", "n\n7\n")).result.unwrap();
    assert_eq!((value(&s, 0, "A2"), value(&s, 0, "D2")), (Value::Number(7.0), Value::Empty));
    assert!(!format!("{:?}", s.journal).contains("SECRET"));
}

#[test]
fn a_timed_refresh_costs_the_person_no_undo_step_and_a_refused_one_nothing() {
    let mut s = imported();
    s.execute("data.connectionProperties", json!({"name": "Feed", "refreshEvery": 1})).unwrap();
    let mut now = 0.0;
    let mut timed = |s: &mut Session, body: String| {
        now += MINUTE;
        s.tick_web(now);
        arrive(s, answer("text/csv", body))
    };
    timed(&mut s, csv(0..5)).result.unwrap();
    for i in 0..200 {
        s.execute("cell.set", json!({"cell": "C1", "input": i.to_string()})).unwrap();
    }
    timed(&mut s, csv(0..6)).result.unwrap();
    let oldest = |s: &Session| s.doc().unwrap().undo[0].wb.clone();
    let (steps, first) = (undo_steps(&s), oldest(&s));
    timed(&mut s, csv(0..7)).result.unwrap();
    assert!(Arc::ptr_eq(&first, &oldest(&s)) && undo_steps(&s) == steps);
    let revision = s.doc().unwrap().revision;
    timed(&mut s, "other,columns\n1,2\n".into()).result.unwrap_err();
    assert_eq!((undo_steps(&s), s.doc().unwrap().revision), (steps, revision));
}

#[test]
fn a_macro_tried_out_fetches_nothing() {
    let mut s = imported();
    let _sandbox = crate::io::ScriptSandbox::enter();
    s.execute("data.refreshConnection", json!({"name": "Feed"})).unwrap_err();
    assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["fetching"], json!(0));
    assert!(s.take_web_jobs().is_empty());
}

#[test]
fn a_connection_named_after_its_address_is_shown_as_its_site() {
    let mut s = imported();
    for (name, shown) in [
        ("https://example.com/feed?key=SECRET", "example.com"),
        ("Query: Example.com/feed?key=SEC", "example.com"),
        ("example.com#SECRET", "example.com"),
        ("me:SECRET@example.com", "example.com"),
        ("example.com rates", "example.com rates"),
    ] {
        let c = &mut Arc::make_mut(&mut s.active_mut().unwrap().wb).web_connections[0];
        (c.url, c.name) = ("https://example.com/feed?key=SECRET".into(), name.into());
        let c = connection(&mut s);
        assert_eq!((&c["name"], &c["title"]), (&json!(name), &json!(shown)));
        s.execute("data.connectionProperties", json!({"name": name, "refreshEvery": 5})).unwrap();
    }
    assert!(!format!("{:?}", s.journal).contains("SECRET"));
}

#[test]
fn a_look_at_a_page_with_more_tables_than_it_lists_says_how_many() {
    let mut s = session();
    s.execute("data.webPreview", json!({"url": FEED})).unwrap();
    let page = "<table><tr><th>a</th></tr><tr><td>1</td></tr></table>".repeat(130);
    arrive(&mut s, answer("text/html", page)).result.unwrap();
    let found = s.execute("data.webConnections", json!({})).unwrap()["preview"]["found"].clone();
    let listed = found["tables"].as_array().unwrap().len() as u64;
    assert!(listed < 130);
    assert_eq!(listed + found["more"].as_u64().unwrap(), 130);
}
