//! Saved web connections in `xl/connections.xml` (`web_conn.rs`): a save and reopen gives them
//! back with their table, interval and refresh on open, and a file's other connections stay as the
//! file held them. Packages are built in code. Several cases follow #1484's `web_conn.rs` (setzor).

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Cell, MAX_WEB_CONNECTIONS, Table, TableColumn, TotalsFn, WebConnection, WebFormat, Workbook};

use super::make_zip;
use crate::xml::{self, El};
use crate::{read_xlsx, write_xlsx};

const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const PART: &str = "xl/connections.xml";
const CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml";
/// Another program's connections: a database query and a deleted connection, around a comment
/// that holds an end tag.
const FOREIGN_QUERY: &str = r#"<connection id="1" keepAlive="1" name="Query - Sales" type="5" refreshedVersion="8" background="1"><dbPr connection="Provider=Example;Location=Sales" command="SELECT * FROM [Sales]"/></connection>"#;
const FOREIGN_COMMENT: &str = "<!-- </connection> -->";
const FOREIGN_DELETED: &str = r#"<connection id="3" name="Old" type="1" refreshedVersion="2" deleted="1"/>"#;
/// Another program's connection after the GridCraft ones, with an id they don't hold.
const OTHER: &str =
    r#"<connection id="1" name="Other" type="5" refreshedVersion="6"><dbPr connection="Provider=Example" command="SELECT 17"/></connection>"#;
/// A GridCraft connection from a newer build: a format this one doesn't know.
const NEWER: &str = r#"<connection id="7" name="Later" type="4" refreshedVersion="6"><webPr url="https://example.com/x"/><extLst><ext uri="{A8DD6010-3AD6-4AD6-81BC-61DC0A822334}" xmlns:gc="https://gridcraft.app/ns/spreadsheetml/2026/webconnection"><gc:webConnection format="parquet"/></ext></extLst></connection>"#;

fn column(name: &str) -> TableColumn {
    TableColumn { name: name.into(), totals: TotalsFn::None, totals_label: None, formula: None, unique_name: None, query_field_id: None, xml: None }
}

/// A workbook with the table "Rates" holding one row of data, and a connection in each format:
/// the HTML one refreshes every hour, the CSV one on open, the JSON one fills no table.
fn workbook() -> Workbook {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(CellRef::parse("B2").unwrap(), Cell::value(Value::Number(11.25)));
    sh.tables.push(Table {
        id: 1,
        name: "Rates".into(),
        range: RangeRef::parse("A1:B2").unwrap(),
        header_row: true,
        totals_row: false,
        columns: vec![column("Code"), column("Rate")],
        style: "TableStyleLight1".into(),
        banded_rows: true,
        banded_cols: false,
        first_col: false,
        last_col: false,
        filter_button: true,
        filter: vec![],
        table_type: None,
        connection_id: None,
        query_table: None,
    });
    let connection = |name: &str, url: &str, format| WebConnection {
        name: name.into(),
        url: url.into(),
        format,
        table_id: Some(1),
        interval_minutes: 0,
        refresh_on_open: false,
        connection_id: None,
        extension_only: false,
    };
    wb.web_connections = vec![
        WebConnection {
            interval_minutes: 60,
            ..connection("Rates page", "https://example.com/rates.html?key=a&b=\"c\"", WebFormat::Html { table: "rates".into(), occurrence: 1 })
        },
        WebConnection { refresh_on_open: true, ..connection("Export", "https://example.com/export.csv", WebFormat::Csv) },
        WebConnection { table_id: None, ..connection("Feed", "http://example.com/feed.json", WebFormat::Json) },
    ];
    wb
}

/// `wb`'s connections as a reopened workbook holds them, without their file ids: bound to its
/// table of the same name.
fn bound_to(wb: &Workbook, reopened: &Workbook) -> Vec<WebConnection> {
    let name_of = |w: &Workbook, id: u32| w.sheets.iter().flat_map(|s| s.tables.iter()).find(|t| t.id == id).map(|t| t.name.clone());
    let id_of = |name: String| reopened.sheets.iter().flat_map(|s| s.tables.iter()).find(|t| t.name == name).map(|t| t.id);
    let bound = |c: &WebConnection| WebConnection { table_id: c.table_id.and_then(|id| name_of(wb, id)).and_then(id_of), ..c.clone() };
    plain(&wb.web_connections.iter().map(bound).collect::<Vec<_>>())
}

/// Connections without what a read records of the file: their ids and whether the file held them
/// in GridCraft's own form only.
fn plain(conns: &[WebConnection]) -> Vec<WebConnection> {
    conns.iter().map(|c| WebConnection { connection_id: None, extension_only: false, ..c.clone() }).collect()
}

fn unzip(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut data = vec![];
            f.read_to_end(&mut data).unwrap();
            (f.name().unwrap().to_string(), data)
        })
        .collect()
}

fn rezip(parts: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let items: Vec<(&str, &[u8])> = parts.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    make_zip(&items)
}

fn connections_text(bytes: &[u8]) -> Option<String> {
    unzip(bytes).remove(PART).map(|b| String::from_utf8(b).unwrap())
}

/// The saved connections, in file order.
fn saved(bytes: &[u8]) -> Vec<El> {
    let text = connections_text(bytes).expect("a connections part");
    xml::parse(text.as_bytes()).unwrap().kids("connection").cloned().collect()
}

/// The saved connections' ids, in file order.
fn file_ids(bytes: &[u8]) -> Vec<u32> {
    saved(bytes).iter().map(|c| c.attr_u32("id").unwrap()).collect()
}

/// The GridCraft extension of a test connection.
fn ext(attrs: &str) -> String {
    format!(
        r#"<extLst><ext uri="{{A8DD6010-3AD6-4AD6-81BC-61DC0A822334}}" xmlns:gc="https://gridcraft.app/ns/spreadsheetml/2026/webconnection"><gc:webConnection {attrs}/></ext></extLst>"#
    )
}

/// A file whose connections part holds `connections`.
fn file_with(connections: &str) -> Vec<u8> {
    let part = format!(r#"<?xml version="1.0"?><connections xmlns="{NS_MAIN}">{connections}</connections>"#);
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#;
    super::minimal("<sheetData/>", &[(PART, part.as_str())], rel, "")
}

/// `wb` saved once, with `foreign` in its connections part next to the GridCraft connections, and
/// `root` as that part's start tag.
fn with_foreign(wb: &Workbook, root: &str, foreign: &[&str]) -> Vec<u8> {
    let mut parts = unzip(&write_xlsx(wb).unwrap());
    let text = String::from_utf8(parts.remove(PART).unwrap()).unwrap();
    let ours = text.split_once('>').and_then(|(_, rest)| rest.split_once('>')).map(|(_, rest)| rest.trim_end_matches("</connections>")).unwrap();
    let close = format!("</{}>", root.trim_start_matches('<').split([' ', '>']).next().unwrap());
    parts.insert(
        PART.into(),
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{root}{}{ours}{close}"#, foreign.concat()).into_bytes(),
    );
    rezip(&parts)
}

#[test]
fn web_connections_come_back_from_a_save() {
    let wb = workbook();
    let first = write_xlsx(&wb).unwrap();
    let (again, _) = read_xlsx(&first).unwrap();
    assert_eq!(plain(&again.web_connections), bound_to(&wb, &again));
    // Only the JSON connection, which names no standard type, was in GridCraft's own form only.
    let own: Vec<bool> = again.web_connections.iter().map(|c| c.extension_only).collect();
    assert_eq!(own, wb.web_connections.iter().map(|c| c.format == WebFormat::Json).collect::<Vec<_>>());
    // The table's last data is in its cells, usable without a refresh.
    assert_eq!(again.sheets[0].cells.get(CellRef::parse("B2").unwrap()).map(|c| c.value.clone()), Some(Value::Number(11.25)));
    // The second save merges into the part the file now carries, with the same result.
    let (third, _) = read_xlsx(&write_xlsx(&again).unwrap()).unwrap();
    assert_eq!(plain(&third.web_connections), bound_to(&again, &third));
    let ids = |w: &Workbook| w.web_connections.iter().map(|c| c.connection_id).collect::<Vec<_>>();
    assert_eq!(ids(&third), ids(&again), "each connection keeps its id");
}

#[test]
fn saved_connections_use_the_standard_attributes() {
    let all = saved(&write_xlsx(&workbook()).unwrap());
    let by_name = |n: &str| all.iter().find(|c| c.attr("name") == Some(n)).unwrap();
    // ECMA-376 §18.13.1: type 4 is a web query, 6 a text source.
    assert_eq!(by_name("Rates page").attr("type"), Some("4"));
    assert_eq!(by_name("Export").attr("type"), Some("6"));
    // MS-OI29500 2.1.836 e: Excel requires `<textFields>` in `<textPr>`.
    assert!(by_name("Export").path(&["textPr", "textFields", "textField"]).is_some());
    // A web query would fetch the JSON address as a page: the JSON connection names no type.
    assert!(by_name("Feed").attr("type").is_none() && by_name("Feed").child("webPr").is_none());
    assert_eq!(by_name("Rates page").attr_u32("interval"), Some(60));
    assert!(by_name("Export").flag("refreshOnLoad", false));
    // Off unless set: no interval and no refresh on open.
    assert!(by_name("Feed").attr("interval").is_none());
    assert!(!by_name("Feed").flag("refreshOnLoad", false));
    assert!(all.iter().all(|c| c.flag("saveData", false)), "every connection says its data is saved with the workbook");
    let ids: HashSet<_> = all.iter().map(|c| c.attr_u32("id")).collect();
    assert_eq!(ids.len(), all.len());
}

#[test]
fn a_workbook_without_web_connections_writes_no_part() {
    let mut wb = workbook();
    wb.web_connections.clear();
    let parts = unzip(&write_xlsx(&wb).unwrap());
    assert!(!parts.contains_key(PART));
    assert!(!String::from_utf8_lossy(&parts["xl/_rels/workbook.xml.rels"]).contains("/connections\""));
}

#[test]
fn foreign_connections_are_kept_byte_for_byte_with_their_ids() {
    let wb = workbook();
    let root = format!(
        r#"<connections xmlns="{NS_MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="xr16" xmlns:xr16="http://schemas.microsoft.com/office/spreadsheetml/2017/revision16">"#
    );
    let file = with_foreign(&wb, &root, &[FOREIGN_QUERY, FOREIGN_COMMENT, FOREIGN_DELETED, NEWER]);
    let (opened, _) = read_xlsx(&file).unwrap();
    assert_eq!(plain(&opened.web_connections), bound_to(&wb, &opened), "only GridCraft's own connections are read");

    let saved_bytes = write_xlsx(&opened).unwrap();
    let text = connections_text(&saved_bytes).unwrap();
    for kept in [root.as_str(), FOREIGN_QUERY, FOREIGN_COMMENT, FOREIGN_DELETED, NEWER] {
        assert!(text.contains(kept), "{kept} is kept as it was: {text}");
    }
    // The file had GridCraft connections under ids 1 to 3 too; none is written twice.
    let all = saved(&saved_bytes);
    assert_eq!(all.len(), 3 + wb.web_connections.len());
    let ids: HashSet<_> = all.iter().map(|c| c.attr_u32("id")).collect();
    assert_eq!(ids.len(), all.len(), "connection ids are unique: {text}");
    let (again, _) = read_xlsx(&saved_bytes).unwrap();
    assert_eq!(plain(&again.web_connections), bound_to(&opened, &again));

    // Removing the web connections leaves the others as they were.
    let mut cleared = again.clone();
    cleared.web_connections.clear();
    let text = connections_text(&write_xlsx(&cleared).unwrap()).unwrap();
    for kept in [root.as_str(), FOREIGN_QUERY, FOREIGN_COMMENT, FOREIGN_DELETED, NEWER] {
        assert!(text.contains(kept), "{kept} is kept as it was: {text}");
    }
    assert!(!text.contains("format=\"html\""), "{text}");
}

#[test]
fn a_part_left_with_no_connection_is_dropped() {
    let (mut opened, _) = read_xlsx(&write_xlsx(&workbook()).unwrap()).unwrap();
    assert!(opened.preserved.is_some());
    opened.web_connections.clear();
    let parts = unzip(&write_xlsx(&opened).unwrap());
    assert!(!parts.contains_key(PART));
    assert!(!String::from_utf8_lossy(&parts["xl/_rels/workbook.xml.rels"]).contains("/connections\""));
}

#[test]
fn a_prefixed_root_puts_web_connections_in_the_spreadsheet_namespace() {
    use quick_xml::events::Event;
    use quick_xml::name::ResolveResult;

    // Only the root's prefix binds SpreadsheetML: there is no default namespace.
    let root = format!(r#"<x:connections xmlns:x="{NS_MAIN}">"#);
    let foreign = r#"<x:connection id="1" name="Query" type="5" refreshedVersion="6"><x:dbPr connection="Provider=Example" command="SELECT 1"/></x:connection>"#;
    let mut parts = unzip(&write_xlsx(&workbook()).unwrap());
    parts.insert(PART.into(), format!(r#"<?xml version="1.0"?>{root}{foreign}</x:connections>"#).into_bytes());
    let (mut opened, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert!(opened.web_connections.is_empty());
    opened.web_connections = workbook().web_connections;
    let text = connections_text(&write_xlsx(&opened).unwrap()).unwrap();
    assert!(text.contains(&root) && text.contains(foreign), "{text}");
    // A namespace-aware reader finds every connection in the SpreadsheetML namespace.
    let mut reader = quick_xml::NsReader::from_reader(text.as_bytes());
    let mut buf = Vec::new();
    let mut in_main = 0;
    loop {
        buf.clear();
        let (ns, event) = reader.read_resolved_event_into(&mut buf).unwrap();
        let main = matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS_MAIN);
        match event {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) if main && e.local_name().as_ref() == "connection" => in_main += 1,
            _ => {}
        }
    }
    assert_eq!(in_main, 1 + opened.web_connections.len(), "{text}");
}

#[test]
fn damaged_hostile_or_foreign_web_connections_are_not_read_and_stay_in_the_file() {
    let only_ours =
        |id: u32, name: &str, attrs: &str| format!(r#"<connection id="{id}" name="{name}" refreshedVersion="6">{}</connection>"#, ext(attrs));
    let page = |id: u32, kind: &str, web: &str, gc: &str| {
        format!(
            r#"<connection id="{id}" name="Page {id}" type="{kind}" refreshedVersion="6"><webPr url="https://example.com/" {web}/>{gc}</connection>"#
        )
    };
    let html = ext(r#"format="html" pageTable="t""#);
    let long = "n".repeat(300);
    let left = [
        only_ours(1, "Script", r#"format="json" url="javascript:alert(1)""#),
        format!(
            r#"<connection id="2" name="File" type="6" refreshedVersion="6"><textPr sourceFile="file:///C:/data/export.csv" comma="1"/>{}</connection>"#,
            ext(r#"format="csv""#)
        ),
        only_ours(3, "Spaced", r#"format="json" url="https://a b/""#),
        only_ours(4, &long, r#"format="json" url="https://example.com/""#),
        page(5, "4", r#"htmlTables="1""#, &ext(r#"format="html""#)),
        only_ours(6, "No source", r#"format="json""#),
        // Incomplete addresses: no host.
        only_ours(8, "No host", r#"format="json" url="https://""#),
        only_ours(9, "Empty host", r#"format="json" url="http:///path""#),
        only_ours(10, "Port only", r#"format="json" url="https://user@:8080/""#),
        // Malformed hosts: two ports, and a name in brackets.
        only_ours(16, "Two ports", r#"format="json" url="https://rates.invalid:123:456/rates""#),
        only_ours(17, "Bracketed name", r#"format="json" url="https://[rates.invalid]/rates""#),
        // The GridCraft element names in another program's namespace.
        page(11, "4", r#"htmlTables="1""#, &html.replace("https://gridcraft.app/ns/spreadsheetml/2026/webconnection", "urn:other-owner")),
        // A whole GridCraft extension, but the source element or the type in another namespace.
        format!(
            r#"<connection id="18" name="Other source" type="4" refreshedVersion="6"><o:webPr xmlns:o="urn:other" url="https://example.com/" htmlTables="1"/>{html}</connection>"#
        ),
        format!(
            r#"<connection id="19" name="Other type" xmlns:o="urn:other" o:type="4" refreshedVersion="6"><webPr url="https://example.com/" htmlTables="1"/>{html}</connection>"#
        ),
        // A standard part that does not match the format: a text source, and a whole page.
        page(12, "6", r#"htmlTables="1""#, &html),
        page(13, "4", "", &html),
        // JSON as a web query, which would fetch it as a page.
        page(14, "4", "", &ext(r#"format="json""#)),
        // A connection in another namespace.
        format!(
            r#"<o:connection xmlns:o="urn:other" id="15" name="Elsewhere" refreshedVersion="6">{}</o:connection>"#,
            ext(r#"format="json" url="https://example.com/""#)
        ),
    ];
    let fine = format!(
        r#"<connection id="7" name="Huge interval" type="4" refreshedVersion="6" interval="4294967295" refreshOnLoad="yes"><webPr url="HTTPS://example.com/" htmlTables="1"/>{}</connection>"#,
        ext(r#"format="html" pageTable="t" table="Nowhere""#)
    );
    let feed = only_ours(30, "Feed", r#"format="json" url="https://example.com/feed.json" interval="15" refreshOnLoad="1""#);
    let (wb, rep) = read_xlsx(&file_with(&format!("{}{fine}{feed}", left.concat()))).unwrap();
    assert_eq!(wb.web_connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Huge interval", "Feed"]);
    let (c, json) = (&wb.web_connections[0], &wb.web_connections[1]);
    assert!(c.interval_minutes <= WebConnection::MAX_INTERVAL_MINUTES);
    assert!(!c.refresh_on_open, "a value that is not a boolean leaves refresh on open off");
    assert!(c.table_id.is_none());
    // The missing table is reported for the connection by its place, not its name.
    assert!(rep.warnings.iter().any(|w| w.contains("not found")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().all(|w| !w.contains("Huge interval")), "{:?}", rep.warnings);
    // GridCraft's own that were not read are counted, without their names or addresses.
    assert!(rep.warnings.iter().any(|w| w.contains("could not be read")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().all(|w| !w.contains("://") && !w.contains("javascript") && !w.contains("Script")), "{:?}", rep.warnings);
    // A JSON connection's settings come from the extension.
    assert!(json.format == WebFormat::Json && json.interval_minutes == 15 && json.refresh_on_open);
    // What was not read is saved as the file held it, and what was read keeps its id.
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    for l in &left {
        assert!(text.contains(l.as_str()), "{l} is kept: {text}");
    }
    assert!(file_ids(&bytes).ends_with(&[7, 30]), "{text}");
}

#[test]
fn connection_ids_and_order_survive_saves() {
    // The GridCraft connections hold ids 41, 2 and 3, and another program's connection comes after
    // them with id 1: tables and query tables refer to all of these by id.
    let mut parts = unzip(&write_xlsx(&workbook()).unwrap());
    let text = String::from_utf8(parts.remove(PART).unwrap()).unwrap();
    assert!(text.contains(r#"<connection id="1" "#), "{text}");
    let text = text.replacen(r#"<connection id="1" "#, r#"<connection id="41" "#, 1).replace("</connections>", &format!("{OTHER}</connections>"));
    parts.insert(PART.into(), text.into_bytes());
    let (opened, _) = read_xlsx(&rezip(&parts)).unwrap();
    let first = write_xlsx(&opened).unwrap();
    assert_eq!(file_ids(&first), [41, 2, 3, 1]);
    assert!(connections_text(&first).unwrap().contains(OTHER));
    let (again, _) = read_xlsx(&first).unwrap();
    assert_eq!(file_ids(&write_xlsx(&again).unwrap()), [41, 2, 3, 1]);

    // Removing one leaves the others' ids; a new one, added in the same edit, takes an id no
    // connection in the file held, so whatever referred to the removed one does not move to it.
    let mut edited = again.clone();
    edited.web_connections.remove(1);
    edited.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..edited.web_connections[0].clone() });
    let bytes = write_xlsx(&edited).unwrap();
    assert_eq!(file_ids(&bytes), [41, 3, 4, 1]);
    assert!(connections_text(&bytes).unwrap().contains(OTHER));
}

#[test]
fn a_new_connection_does_not_take_an_id_a_table_refers_to() {
    let mut wb = workbook();
    wb.sheet_mut(0).unwrap().tables[0].connection_id = Some(1);
    assert_eq!(file_ids(&write_xlsx(&wb).unwrap()), [2, 3, 4]);
}

/// `wb` with its table made a query table whose part alone names the connection `id`, as Excel
/// may write it.
fn query_table_on(wb: &mut Workbook, id: u32) {
    let t = &mut wb.sheet_mut(0).unwrap().tables[0];
    t.table_type = Some("queryTable".into());
    t.connection_id = None;
    t.query_table = Some(format!(r#"<queryTable xmlns="{NS_MAIN}" name="Rates" connectionId="{id}"/>"#));
}

#[test]
fn a_query_table_keeps_the_id_of_a_removed_connection_from_a_new_one() {
    // The query table names the first connection, and another program removed that connection
    // from the file: the reference dangles when GridCraft opens it.
    let (mut opened, _) = read_xlsx(&write_xlsx(&workbook()).unwrap()).unwrap();
    let first = opened.web_connections[0].connection_id.unwrap();
    query_table_on(&mut opened, first);
    let mut parts = unzip(&write_xlsx(&opened).unwrap());
    let text = String::from_utf8(parts.remove(PART).unwrap()).unwrap();
    let start = text.find(&format!(r#"<connection id="{first}" "#)).expect("the first connection is in the part");
    let stop = start + text[start..].find("</connection>").unwrap() + "</connection>".len();
    parts.insert(PART.into(), format!("{}{}", &text[..start], &text[stop..]).into_bytes());
    let (dangling, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert!(dangling.web_connections.iter().all(|c| c.connection_id != Some(first)), "{:?}", dangling.web_connections);
    // A reference the file already left dangling does not fail a save, and survives it.
    let (mut again, _) = read_xlsx(&write_xlsx(&dangling).unwrap()).unwrap();
    let t = &again.sheets[0].tables[0];
    assert!(t.connection_id.is_none() && t.query_table.as_deref().is_some_and(|q| q.contains("connectionId")), "{t:?}");
    // Added after a reopen, it must not take the id the query table still refers to.
    again.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..again.web_connections[0].clone() });
    let ids = file_ids(&write_xlsx(&again).unwrap());
    assert!(!ids.contains(&first) && ids.iter().collect::<HashSet<_>>().len() == ids.len(), "{ids:?}");
}

#[test]
fn removing_a_web_connection_a_table_still_uses_fails_the_save() {
    let refused = |wb: &Workbook| {
        let err = write_xlsx(wb).expect_err("a table would be left pointing at no connection").to_string();
        assert!(err.contains("web connection") && err.contains("unlink"), "{err}");
        assert!(["Rates", "Export", "Feed", "://", "example"].iter().all(|s| !err.contains(s)), "{err}");
    };
    // The last connection, which a table refers to: the part would be dropped.
    let mut one = workbook();
    one.web_connections.truncate(1);
    let (opened, _) = read_xlsx(&write_xlsx(&one).unwrap()).unwrap();
    let mut removed = opened.clone();
    removed.sheet_mut(0).unwrap().tables[0].connection_id = opened.web_connections[0].connection_id;
    removed.web_connections.clear();
    refused(&removed);
    // With the table unlinked first, the connection goes with its part.
    removed.sheet_mut(0).unwrap().tables[0].connection_id = None;
    assert!(connections_text(&write_xlsx(&removed).unwrap()).is_none());

    // One of several, which only a query table's part names.
    let (opened, _) = read_xlsx(&write_xlsx(&workbook()).unwrap()).unwrap();
    let first = opened.web_connections[0].connection_id.unwrap();
    let mut used = opened.clone();
    query_table_on(&mut used, first);
    let mut removed = used.clone();
    removed.web_connections.remove(0);
    refused(&removed);
    // Removing one that nothing refers to saves, and so does removing the query table's link with
    // the connection.
    let mut unused = used.clone();
    unused.web_connections.remove(1);
    assert!(file_ids(&write_xlsx(&unused).unwrap()).contains(&first));
    let t = &mut removed.sheet_mut(0).unwrap().tables[0];
    t.table_type = None;
    t.query_table = None;
    assert!(!file_ids(&write_xlsx(&removed).unwrap()).contains(&first));

    // A table on another program's connection, which the save keeps, does not stop it.
    let foreign = OTHER.replace(r#"id="1""#, r#"id="9""#);
    let (mut opened, _) = read_xlsx(&with_foreign(&workbook(), &format!(r#"<connections xmlns="{NS_MAIN}">"#), &[foreign.as_str()])).unwrap();
    opened.sheet_mut(0).unwrap().tables[0].connection_id = Some(9);
    opened.web_connections.clear();
    let text = connections_text(&write_xlsx(&opened).unwrap()).unwrap();
    assert!(text.contains(&foreign) && !text.contains("Rates page"), "{text}");
}

#[test]
fn ids_and_deleted_flags_are_read_however_the_file_spells_them() {
    let conn = |id: &str, deleted: &str, name: &str| {
        format!(
            r#"<connection id="{id}" name="{name}" refreshedVersion="6"{deleted}>{}</connection>"#,
            ext(r#"format="json" url="https://example.com/x""#)
        )
    };
    let gone = [conn("&#49;", r#" deleted="1""#, "Gone 1"), conn("4", r#" deleted="&#x31;""#, "Gone 4")];
    let live = [conn("2", "", "Live 2"), conn("3", "", "Live 3")];
    let (mut wb, _) = read_xlsx(&file_with(&format!("{}{}", gone.concat(), live.concat()))).unwrap();
    assert_eq!(wb.web_connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Live 2", "Live 3"]);
    wb.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..wb.web_connections[0].clone() });
    for _ in 0..2 {
        let bytes = write_xlsx(&wb).unwrap();
        let text = connections_text(&bytes).unwrap();
        for g in &gone {
            assert!(text.contains(g.as_str()), "{g} is kept as the file wrote it: {text}");
        }
        let ids = file_ids(&bytes);
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "{ids:?}");
        wb = read_xlsx(&bytes).unwrap().0;
        assert_eq!(wb.web_connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Live 2", "Live 3", "New"]);
    }
}

#[test]
fn a_web_connection_without_a_usable_id_keeps_what_the_file_held() {
    for id in ["", r#" id="x""#, r#" id="0""#] {
        let c = format!(
            r#"<connection{id} name="Bank" description="From the bank" background="1" refreshedVersion="6">{}</connection>"#,
            ext(r#"format="json" url="https://example.com/x""#)
        );
        let (mut wb, _) = read_xlsx(&file_with(&c)).unwrap();
        let text = connections_text(&write_xlsx(&wb).unwrap()).unwrap();
        assert!(text.contains(&c), "{c} is kept: {text}");
        // A new connection next to it leaves it as it was.
        wb.web_connections = workbook().web_connections;
        let text = connections_text(&write_xlsx(&wb).unwrap()).unwrap();
        assert!(text.contains(&c), "{c} is kept: {text}");
    }
}

#[test]
fn an_edit_keeps_or_refuses_what_gridcraft_does_not_write() {
    let csv = |prompt: &str| {
        format!(
            r#"<connection id="1" name="Export" type="6" refreshedVersion="6" saveData="1"><textPr{prompt} codePage="65001" sourceFile="https://example.com/x.csv" tab="0" comma="1"><textFields count="1"><textField/></textFields></textPr>{}</connection>"#,
            ext(r#"format="csv""#)
        )
    };
    // Prompting for a file on refresh, said so or by default, and an interval and refresh on open
    // on a connection whose form keeps them in its extension.
    let timed = format!(
        r#"<connection id="1" name="Feed" refreshedVersion="6" interval="5" refreshOnLoad="1" saveData="1">{}</connection>"#,
        ext(r#"format="json" url="https://example.com/x" interval="5""#)
    );
    let held = |c: &El| {
        let prompt = c.child("textPr").is_none_or(|t| t.flag("prompt", true));
        prompt && (c.attr("name") != Some("Feed") || (c.attr("interval").is_some() && c.attr("refreshOnLoad").is_some()))
    };
    for c in [csv(r#" prompt="1""#), csv(""), timed] {
        let (wb, _) = read_xlsx(&file_with(&c)).unwrap();
        assert_eq!(wb.web_connections.len(), 1, "{c}");
        assert!(connections_text(&write_xlsx(&wb).unwrap()).unwrap().contains(&c), "unchanged, it is kept: {c}");
        let mut edited = wb;
        edited.web_connections[0].interval_minutes = 42;
        // A save may refuse the edit; one that takes it keeps the settings and saves the edit.
        if let Ok(bytes) = write_xlsx(&edited) {
            let first = &saved(&bytes)[0];
            assert!(held(first), "{c} lost a setting: {:?}", connections_text(&bytes));
            assert!(!c.contains("<textPr") || first.child("textPr").is_some(), "{c} lost its source: {:?}", connections_text(&bytes));
            let (again, _) = read_xlsx(&bytes).unwrap();
            assert_eq!(again.web_connections[0].interval_minutes, 42, "{c}");
        }
    }
    // Without a prompt, the edit is saved.
    let (mut wb, _) = read_xlsx(&file_with(&csv(r#" prompt="0""#))).unwrap();
    wb.web_connections[0].interval_minutes = 42;
    let (again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(again.web_connections[0].interval_minutes, 42);
}

#[test]
fn an_edit_keeps_the_name_of_a_table_that_was_not_found() {
    let c = format!(
        r#"<connection id="1" name="Feed" refreshedVersion="6" saveData="1">{}</connection>"#,
        ext(r#"format="json" url="https://example.com/x" table="Later""#)
    );
    let (mut wb, _) = read_xlsx(&file_with(&c)).unwrap();
    assert!(wb.web_connections[0].table_id.is_none());
    wb.web_connections[0].interval_minutes = 42;
    let bytes = write_xlsx(&wb).unwrap();
    let gc = saved(&bytes)[0].path(&["extLst", "ext", "webConnection"]).cloned().unwrap();
    assert_eq!((gc.attr("table"), gc.attr_u32("interval")), (Some("Later"), Some(42)));
}

#[test]
fn diagnostics_do_not_show_a_connection_name() {
    // A name may be the address itself.
    let url = "https://example.com/private-token-123/rates.json";
    let c = format!(
        r#"<connection id="1" name="{url}" refreshedVersion="6" saveData="1">{}</connection>"#,
        ext(&format!(r#"format="json" url="{url}" table="Missing""#))
    );
    let (mut wb, rep) = read_xlsx(&file_with(&c)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    assert!(rep.warnings.iter().any(|w| w.contains("not found")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().all(|w| !w.contains("private-token")), "{:?}", rep.warnings);
    wb.web_connections[0].interval_minutes = WebConnection::MAX_INTERVAL_MINUTES + 1;
    let err = write_xlsx(&wb).expect_err("an interval a reopen would not give back").to_string();
    assert!(err.contains("web connection") && !err.contains("private-token"), "{err}");
}

#[test]
fn a_connection_that_names_no_table_opens_without_a_warning() {
    let mut wb = workbook();
    wb.web_connections.retain(|c| c.table_id.is_none());
    let (again, rep) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(plain(&again.web_connections), plain(&wb.web_connections));
    assert!(rep.warnings.iter().all(|w| !w.contains("web connection")), "{:?}", rep.warnings);
}

#[test]
fn a_connection_a_reopen_would_not_give_back_fails_the_save() {
    let url = "https://example.com/private-token-123/rates.html";
    let base = WebConnection { url: url.into(), ..workbook().web_connections[0].clone() };
    let html = |table: &str| WebFormat::Html { table: table.into(), occurrence: 0 };
    let broken = [
        WebConnection { name: "  ".into(), ..base.clone() },
        WebConnection { name: "n".repeat(256), ..base.clone() },
        WebConnection { name: "Line\nbreak".into(), ..base.clone() },
        WebConnection { format: html(""), ..base.clone() },
        WebConnection { format: html("Tab\tbed"), ..base.clone() },
        WebConnection { url: "file:///C:/private/rates.csv".into(), ..base.clone() },
        WebConnection { url: "https://".into(), ..base.clone() },
        WebConnection { interval_minutes: WebConnection::MAX_INTERVAL_MINUTES + 1, ..base.clone() },
    ];
    for c in broken {
        let mut wb = workbook();
        wb.web_connections.push(c.clone());
        let err = write_xlsx(&wb).expect_err(&format!("{c:?} can't be saved")).to_string();
        assert!(err.contains("web connection") && !err.contains("private"), "{err}");
        // A file that already holds a part refuses it too.
        let (mut opened, _) = read_xlsx(&write_xlsx(&workbook()).unwrap()).unwrap();
        opened.web_connections.push(c);
        assert!(write_xlsx(&opened).is_err());
    }
    // What does pass comes back as it was.
    let mut wb = workbook();
    wb.web_connections.push(WebConnection { name: "n".repeat(255), format: html(&"t".repeat(255)), ..base });
    let (again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(plain(&again.web_connections), bound_to(&wb, &again));
}

#[test]
fn a_deleted_web_connection_stays_inert_and_in_the_file() {
    let deleted = |id: u32, flag: &str| {
        format!(
            r#"<connection id="{id}" name="Gone {id}" type="4" refreshedVersion="6" deleted="{flag}" saveData="1"><webPr url="https://example.com/{id}" htmlTables="1"/>{}</connection>"#,
            ext(r#"format="html" pageTable="t""#)
        )
    };
    let gone = [deleted(1, "1"), deleted(2, "true")];
    let live = format!(r#"<connection id="3" name="Live" refreshedVersion="6">{}</connection>"#, ext(r#"format="json" url="https://example.com/x""#));
    let (mut wb, rep) = read_xlsx(&file_with(&format!("{}{live}", gone.concat()))).unwrap();
    assert_eq!(wb.web_connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Live"]);
    assert!(rep.warnings.iter().all(|w| !w.contains("could not be read")), "a deleted connection is not a damaged one: {:?}", rep.warnings);
    wb.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..wb.web_connections[0].clone() });
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    for g in &gone {
        assert!(text.contains(g.as_str()), "{g} is kept: {text}");
    }
    assert_eq!(file_ids(&bytes), [1, 2, 3, 4]);
}

/// A GridCraft HTML connection as Excel might save it: a description, `background`, a revision
/// id, a comment and another program's extension, none of which GridCraft writes.
const EXCEL_TOUCHED: &str = r#"<connection id="5" xr16:uid="{0B0C2E54-0000-4000-8000-000000000001}" name="Bank rates" description="Rates from the bank" type="4" refreshedVersion="8" background="1" saveData="1"><!-- checked --><webPr url="https://example.com/rates" htmlTables="1"/><extLst><ext uri="{8A6D2C4E-0000-4000-8000-000000000002}" xmlns:o="urn:other-program"><o:note v="kept"/></ext><ext uri="{A8DD6010-3AD6-4AD6-81BC-61DC0A822334}" xmlns:gc="https://gridcraft.app/ns/spreadsheetml/2026/webconnection"><gc:webConnection format="html" pageTable="rates" occurrence="0"/></ext></extLst></connection>"#;

#[test]
fn settings_another_program_added_survive_an_unchanged_save() {
    let root = format!(r#"<connections xmlns="{NS_MAIN}" xmlns:xr16="http://schemas.microsoft.com/office/spreadsheetml/2017/revision16">"#);
    let mut parts = unzip(&file_with(""));
    parts.insert(PART.into(), format!(r#"<?xml version="1.0"?>{root}{FOREIGN_QUERY}{EXCEL_TOUCHED}</connections>"#).into_bytes());
    let (wb, rep) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.iter().map(|c| (c.name.as_str(), c.connection_id)).collect::<Vec<_>>(), [("Bank rates", Some(5))]);
    assert!(rep.warnings.iter().all(|w| !w.contains("web connection")), "{:?}", rep.warnings);

    // Unchanged, it goes back byte for byte, and a new connection next to it changes nothing.
    let mut added = wb.clone();
    added.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..wb.web_connections[0].clone() });
    for w in [&wb, &added] {
        let bytes = write_xlsx(w).unwrap();
        let text = connections_text(&bytes).unwrap();
        assert!(text.contains(EXCEL_TOUCHED) && text.contains(FOREIGN_QUERY), "{text}");
        let (again, _) = read_xlsx(&bytes).unwrap();
        assert_eq!(again.web_connections, read_xlsx(&write_xlsx(&again).unwrap()).unwrap().0.web_connections);
    }

    // Changed, writing it anew would drop the comment and the other program's extension: the save
    // fails instead.
    let mut edited = wb.clone();
    edited.web_connections[0].interval_minutes = 30;
    let err = write_xlsx(&edited).expect_err("an edit must not drop another program's extension silently").to_string();
    assert!(err.contains("web connection") && !err.contains("Bank rates") && !err.contains("example.com"), "{err}");

    // With nothing but attributes of its own, a changed connection is written anew with them.
    let attrs_only = EXCEL_TOUCHED
        .replace("<!-- checked -->", "")
        .replace(r#"<ext uri="{8A6D2C4E-0000-4000-8000-000000000002}" xmlns:o="urn:other-program"><o:note v="kept"/></ext>"#, "");
    parts.insert(PART.into(), format!(r#"<?xml version="1.0"?>{root}{FOREIGN_QUERY}{attrs_only}</connections>"#).into_bytes());
    let (mut plain_edit, _) = read_xlsx(&rezip(&parts)).unwrap();
    plain_edit.web_connections[0].interval_minutes = 30;
    let bytes = write_xlsx(&plain_edit).unwrap();
    let c = saved(&bytes).into_iter().find(|c| c.attr("name") == Some("Bank rates")).unwrap();
    assert_eq!(c.attr_u32("interval"), Some(30));
    assert_eq!(c.attr("description"), Some("Rates from the bank"));
    assert!(c.flag("background", false) && c.attr("uid").is_some());
    let (again, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(again.web_connections, plain_edit.web_connections);
    // Removed, it is gone, and the other program's connection stays.
    let mut removed = wb;
    removed.web_connections.clear();
    let text = connections_text(&write_xlsx(&removed).unwrap()).unwrap();
    assert!(text.contains(FOREIGN_QUERY) && !text.contains("Bank rates"), "{text}");
}

#[test]
fn a_web_connection_with_settings_that_change_the_refresh_is_not_read() {
    let gc = |attrs: &str| ext(attrs);
    let html = gc(r#"format="html" pageTable="rates""#);
    let csv = gc(r#"format="csv""#);
    let text_pr =
        |attrs: &str| format!(r#"<textPr {attrs} sourceFile="https://example.com/x.csv"><textFields count="1"><textField/></textFields></textPr>"#);
    let unsupported = [
        // Excel's own table selection, POST data and parameters.
        format!(
            r#"<connection id="1" name="Tables" type="4" refreshedVersion="8"><webPr url="https://example.com/" htmlTables="1"><tables count="1"><s v="rates"/></tables></webPr>{html}</connection>"#
        ),
        format!(
            r#"<connection id="2" name="Post" type="4" refreshedVersion="8"><webPr url="https://example.com/" htmlTables="1" post="a=1"/>{html}</connection>"#
        ),
        format!(
            r#"<connection id="3" name="Params" type="4" refreshedVersion="8"><webPr url="https://example.com/" htmlTables="1"/><parameters count="1"><parameter name="p"/></parameters>{html}</connection>"#
        ),
        // A text source split on semicolons too, by tabs (on unless set off), in another code page,
        // or with typed fields.
        format!(
            r#"<connection id="4" name="Semicolons" type="6" refreshedVersion="8">{}{csv}</connection>"#,
            text_pr(r#"codePage="65001" tab="0" comma="1" semicolon="1""#)
        ),
        format!(r#"<connection id="5" name="Tabs" type="6" refreshedVersion="8">{}{csv}</connection>"#, text_pr(r#"codePage="65001" comma="1""#)),
        format!(
            r#"<connection id="6" name="Latin" type="6" refreshedVersion="8">{}{csv}</connection>"#,
            text_pr(r#"codePage="1252" tab="0" comma="1""#)
        ),
        format!(
            r#"<connection id="7" name="Typed" type="6" refreshedVersion="8"><textPr codePage="65001" tab="0" comma="1" sourceFile="https://example.com/x.csv"><textFields count="1"><textField type="text"/></textFields></textPr>{csv}</connection>"#
        ),
        // A definition from a connection file, and a GridCraft setting from a newer build.
        format!(
            r#"<connection id="8" name="File" odcFile="C:\x.odc" type="4" refreshedVersion="8"><webPr url="https://example.com/" htmlTables="1"/>{html}</connection>"#
        ),
        format!(
            r#"<connection id="9" name="Newer" refreshedVersion="6">{}</connection>"#,
            gc(r#"format="json" url="https://example.com/x" headers="secret""#)
        ),
        // Settings GridCraft does not write, under an id another connection also holds.
        EXCEL_TOUCHED.replace(r#"id="5""#, r#"id="1""#),
    ];
    let (mut wb, rep) = read_xlsx(&file_with(&unsupported.concat())).unwrap();
    assert!(wb.web_connections.is_empty(), "{:?}", wb.web_connections);
    let warning = rep.warnings.iter().find(|w| w.contains("could not be read")).expect("a warning");
    assert!(warning.starts_with(&unsupported.len().to_string()) && !warning.contains("example.com"), "{warning}");
    wb.web_connections = workbook().web_connections;
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    for u in &unsupported {
        assert!(text.contains(u.as_str()), "{u} is kept: {text}");
    }
    let ids = file_ids(&bytes);
    assert_eq!(ids[unsupported.len()..], [10, 11, 12], "new connections take ids nothing in the file holds: {ids:?}");
}

#[test]
fn web_connections_past_the_limit_are_kept_as_the_file_held_them() {
    let conn = |i: usize| {
        format!(
            r#"<connection id="{}" name="Feed {i}" refreshedVersion="6" saveData="1">{}</connection>"#,
            1000 + i,
            ext(&format!(r#"format="json" url="https://example.com/{i}.json""#))
        )
    };
    let all: Vec<String> = (0..MAX_WEB_CONNECTIONS + 2).map(conn).collect();
    let (wb, rep) = read_xlsx(&file_with(&all.concat())).unwrap();
    assert_eq!(wb.web_connections.len(), MAX_WEB_CONNECTIONS);
    assert!(rep.warnings.iter().any(|w| w.contains("not read")), "{:?}", rep.warnings);
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    for past in &all[MAX_WEB_CONNECTIONS..] {
        assert!(text.contains(past.as_str()), "{past} is kept");
    }
    assert_eq!(file_ids(&bytes), (0..all.len()).map(|i| u32::try_from(1000 + i).unwrap()).collect::<Vec<_>>());
    let (again, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(again.web_connections, wb.web_connections, "the same connections are read again");
    // One more would be in the file but not read back: the save fails instead.
    let mut over = again;
    over.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..over.web_connections[0].clone() });
    assert!(write_xlsx(&over).is_err());
}

#[test]
fn an_address_too_long_for_a_standard_web_query_is_kept_in_the_extension() {
    let mut wb = workbook();
    let long = format!("https://example.com/{}", "a".repeat(300));
    wb.web_connections.truncate(1);
    wb.web_connections[0].url.clone_from(&long);
    let bytes = write_xlsx(&wb).unwrap();
    let c = &saved(&bytes)[0];
    assert!(c.attr("type").is_none() && c.child("webPr").is_none(), "MS-OI29500 2.1.837 b: Excel takes at most 230 characters");
    let (again, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(plain(&again.web_connections), bound_to(&wb, &again));
}

#[test]
fn an_unreadable_connections_part_fails_a_save_that_would_lose_web_connections() {
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#;
    let file = super::minimal("<sheetData/>", &[(PART, "<connections><connection id=\"1\">")], rel, "");
    let (mut wb, _) = read_xlsx(&file).unwrap();
    assert!(wb.web_connections.is_empty());
    // Nothing of ours to write: the part goes back as it came.
    assert_eq!(connections_text(&write_xlsx(&wb).unwrap()).as_deref(), Some("<connections><connection id=\"1\">"));
    wb.web_connections = workbook().web_connections;
    assert!(write_xlsx(&wb).is_err(), "a save must not drop the web connections or the file's part silently");
}

/// `bytes` with a query table part that names the connection `id` and that the first worksheet
/// relates to directly at `target`, as for a query table on a range rather than a table. The part
/// is UTF-16LE with a byte order mark when `utf16`, else UTF-8.
fn with_sheet_query(bytes: &[u8], id: u32, target: &str, utf16: bool) -> Vec<u8> {
    let mut parts = unzip(bytes);
    let query = format!(r#"<queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="{id}"/>"#);
    let query: Vec<u8> = if utf16 {
        let text = format!(r#"<?xml version="1.0" encoding="UTF-16"?>{query}"#);
        [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
    } else {
        format!(r#"<?xml version="1.0"?>{query}"#).into_bytes()
    };
    parts.insert("xl/queryTables/queryTable1.xml".into(), query);
    let mut add = |name: &str, end: &str, item: &str| {
        let text = String::from_utf8(parts.remove(name).unwrap()).unwrap();
        assert!(text.contains(end), "{text}");
        parts.insert(name.into(), text.replacen(end, &format!("{item}{end}"), 1).into_bytes());
    };
    let rel = format!(
        r#"<Relationship Id="rId90" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/queryTable" Target="{target}"/>"#
    );
    add("xl/worksheets/_rels/sheet1.xml.rels", "</Relationships>", &rel);
    let ct = r#"<Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/>"#;
    add("[Content_Types].xml", "</Types>", ct);
    rezip(&parts)
}

#[test]
fn a_query_table_on_a_worksheet_keeps_its_connection_and_id() {
    let refused = |wb: &Workbook| {
        let err = write_xlsx(wb).expect_err("the worksheet's query table would be left on no connection").to_string();
        assert!(err.contains("unlink"), "{err}");
    };
    let new = |c: &WebConnection| WebConnection { name: "New".into(), connection_id: None, ..c.clone() };
    let first_save = write_xlsx(&workbook()).unwrap();
    assert_eq!(file_ids(&first_save), [1, 2, 3]);
    // The part names the same connection in either encoding.
    let targets = ["../queryTables/queryTable1.xml", "/xl/queryTables/queryTable1.xml"];
    for (target, utf16) in targets.into_iter().flat_map(|t| [(t, false), (t, true)]) {
        // Removing the connection it names fails: alone, as the last one, or for a new one.
        let input = with_sheet_query(&first_save, 1, target, utf16);
        let (opened, _) = read_xlsx(&input).unwrap();
        let mut removed = opened.clone();
        removed.web_connections.remove(0);
        refused(&removed);
        let mut cleared = opened.clone();
        cleared.web_connections.clear();
        refused(&cleared);
        removed.web_connections.push(new(&opened.web_connections[0]));
        refused(&removed);
        // Removing one nothing refers to saves.
        let mut unused = opened.clone();
        unused.web_connections.remove(1);
        let saved = write_xlsx(&unused).unwrap();
        assert!(file_ids(&saved).contains(&1));
        // The query table part goes back byte for byte, in the encoding the file had.
        let part = |b: &[u8]| unzip(b).remove("xl/queryTables/queryTable1.xml");
        assert_eq!(part(&saved), part(&input));

        // A reference the file already left dangling keeps its id from a new connection, with a
        // connections part and without one.
        let (mut dangling, _) = read_xlsx(&with_sheet_query(&first_save, 4, target, utf16)).unwrap();
        dangling.web_connections.push(new(&dangling.web_connections[0]));
        let ids = file_ids(&write_xlsx(&dangling).unwrap());
        assert!(!ids.contains(&4) && ids.iter().collect::<HashSet<_>>().len() == ids.len(), "{ids:?}");
        let mut none = workbook();
        none.web_connections.clear();
        let (mut none, _) = read_xlsx(&with_sheet_query(&write_xlsx(&none).unwrap(), 1, target, utf16)).unwrap();
        none.web_connections = workbook().web_connections;
        assert!(!file_ids(&write_xlsx(&none).unwrap()).contains(&1));
    }
}

#[test]
fn an_edit_keeps_the_save_data_setting_the_file_had() {
    for save in [r#" saveData="0""#, r#" saveData="false""#, "", r#" saveData="1""#] {
        let c = format!(
            r#"<connection id="1" name="Rates" type="4" refreshedVersion="6" interval="15"{save}><webPr url="https://example.com/rates" htmlTables="1"/>{}</connection>"#,
            ext(r#"format="html" pageTable="rates" occurrence="0""#)
        );
        let (mut wb, _) = read_xlsx(&file_with(&c)).unwrap();
        assert_eq!(wb.web_connections.len(), 1, "{c}");
        wb.web_connections[0].interval_minutes = 42;
        wb.web_connections.push(WebConnection { name: "New".into(), connection_id: None, ..wb.web_connections[0].clone() });
        for _ in 0..2 {
            let bytes = write_xlsx(&wb).unwrap();
            let text = connections_text(&bytes).unwrap();
            let edited = &text[..text.find("</connection>").unwrap()];
            assert!(edited.contains(r#"interval="42""#) && edited.contains(save), "{text}");
            assert_eq!(edited.matches("saveData").count(), usize::from(!save.is_empty()), "{text}");
            // A connection GridCraft adds saves its data.
            assert!(saved(&bytes)[1].flag("saveData", false), "{text}");
            wb = read_xlsx(&bytes).unwrap().0;
        }
    }
    // Written anew, one without a usable id would take another id and lose its setting: it is
    // kept as the file held it.
    let c =
        format!(r#"<connection name="Feed" refreshedVersion="6" saveData="0">{}</connection>"#, ext(r#"format="json" url="https://example.com/x""#));
    let (mut wb, _) = read_xlsx(&file_with(&c)).unwrap();
    assert!(wb.web_connections.is_empty());
    wb.web_connections = workbook().web_connections;
    assert!(connections_text(&write_xlsx(&wb).unwrap()).unwrap().contains(&c));
}

#[test]
fn a_deeply_nested_connections_part_opens_quickly_and_is_kept() {
    // Another program's connection nested far past what the XML reader takes: the part is not read,
    // stays as the file held it, and opening it does not walk every open element for each one.
    let depth = 100_000;
    let deep = format!(r#"<connection id="9" name="Deep" type="1">{}{}</connection>"#, "<a>".repeat(depth), "</a>".repeat(depth));
    let mut one = workbook();
    one.web_connections.truncate(1);
    let bytes = with_foreign(&one, &format!(r#"<connections xmlns="{NS_MAIN}">"#), &[deep.as_str()]);
    let before = connections_text(&bytes).unwrap();
    let (opened, _) = read_xlsx(&bytes).unwrap();
    assert!(opened.web_connections.is_empty());
    assert_eq!(connections_text(&write_xlsx(&opened).unwrap()).unwrap(), before);
}

#[test]
fn a_namespace_declared_inside_a_connections_part_ends_with_its_element() {
    // Each redeclares the default namespace or our prefix, closed by an end tag or by itself.
    let feed = feed();
    for other in [
        r#"<o:x xmlns:o="urn:other" xmlns="urn:other"><connection id="8"/></o:x>"#,
        r#"<o:x xmlns:o="urn:other" xmlns="urn:other"/>"#,
        r#"<o:x xmlns:o="urn:other" xmlns:gc="urn:other"><o:y xmlns:gc="urn:inner"/></o:x>"#,
    ] {
        let (wb, _) = read_xlsx(&file_with(&format!("{other}{feed}"))).unwrap();
        assert_eq!(wb.web_connections.len(), 1, "{other}");
        // While it is in force, the same connection is not one of ours.
        let inside = format!(r#"<o:x xmlns:o="urn:other" xmlns="urn:other">{feed}</o:x>"#);
        let (wb, _) = read_xlsx(&file_with(&format!("{inside}{other}"))).unwrap();
        assert!(wb.web_connections.is_empty(), "{other}");
    }
}

#[test]
fn removing_a_web_connection_a_kept_pivot_cache_uses_fails_the_save() {
    let mut one = workbook();
    one.web_connections.truncate(1);
    let (opened, _) = read_xlsx(&write_xlsx(&one).unwrap()).unwrap();
    let id = opened.web_connections[0].connection_id.unwrap();
    let mut removed = opened.clone();
    let mut kept = removed.preserved.as_deref().cloned().unwrap_or_default();
    let name = "xl/pivotCache/pivotCacheDefinition1.xml";
    kept.rels.push(gridcraft_model::PreservedRel {
        id: "rId900".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
        target: name.into(),
        ..Default::default()
    });
    let cache = format!(r#"<pivotCacheDefinition xmlns="{NS_MAIN}"><cacheSource type="external" connectionId="{id}"/></pivotCacheDefinition>"#);
    kept.parts.push(gridcraft_model::PreservedPart {
        name: name.into(),
        content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml".into(),
        data: cache.into_bytes().into(),
        ..Default::default()
    });
    removed.preserved = Some(std::sync::Arc::new(kept));
    removed.web_connections.clear();
    // No PivotTable uses the cache any more (its sheet was deleted): the save leaves the cache out,
    // and the connection may go.
    assert!(write_xlsx(&removed).is_ok());
    // A PivotTable on a sheet still uses it.
    let mut sheet_kept = gridcraft_model::Preserved::default();
    sheet_kept.parts.push(gridcraft_model::PreservedPart {
        name: "xl/pivotTables/pivotTable1.xml".into(),
        content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml".into(),
        data: format!(r#"<pivotTableDefinition xmlns="{NS_MAIN}" name="P" cacheId="1"/>"#).into_bytes().into(),
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId1".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
            target: format!("/{name}"),
            ..Default::default()
        }],
        ..Default::default()
    });
    removed.sheet_mut(0).unwrap().preserved = Some(std::sync::Arc::new(sheet_kept));
    let err = match write_xlsx(&removed) {
        Ok(_) => panic!("a kept PivotTable would point at no connection"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("PivotTable") && err.contains("unlink"), "{err}");
}

#[test]
fn a_connection_names_its_table_as_the_worksheet_writes_it() {
    // A name a worksheet table can't have is written with `_` for the space.
    let mut wb = workbook();
    wb.sheet_mut(0).unwrap().tables[0].name = "Sales Data".into();
    let (again, rep) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(again.web_connections.iter().filter(|c| c.format != WebFormat::Json).all(|c| c.table_id.is_some()), "{:?}", again.web_connections);
    assert!(rep.warnings.iter().all(|w| !w.contains("not found")), "{:?}", rep.warnings);
}

#[test]
fn a_connection_left_unread_takes_no_place_under_the_limit() {
    // First, one of ours that is not read: no id, and settings a save would lose writing it anew.
    let unread =
        format!(r#"<connection name="Lead" refreshedVersion="6" saveData="0">{}</connection>"#, ext(r#"format="json" url="https://example.com/x""#));
    let all: String = (0..MAX_WEB_CONNECTIONS)
        .map(|i| {
            format!(
                r#"<connection id="{}" name="Feed {i}" refreshedVersion="6" saveData="1">{}</connection>"#,
                1000 + i,
                ext(&format!(r#"format="json" url="https://example.com/{i}.json""#))
            )
        })
        .collect();
    let (wb, rep) = read_xlsx(&file_with(&format!("{unread}{all}"))).unwrap();
    assert_eq!(wb.web_connections.len(), MAX_WEB_CONNECTIONS);
    assert!(rep.warnings.iter().all(|w| !w.contains("past the first")), "{:?}", rep.warnings);
    // In a part pass-through drops, one with a usable id is left unread for its `saveData` alone.
    let dropped = format!(
        r#"<connection id="1" name="Lead" refreshedVersion="6" saveData="0">{}</connection>"#,
        ext(r#"format="json" url="https://example.com/x""#)
    );
    let (wb, rep) = read_xlsx(&file_not_kept(&format!("{dropped}{all}"))).unwrap();
    assert_eq!(wb.web_connections.len(), MAX_WEB_CONNECTIONS);
    assert!(rep.warnings.iter().all(|w| !w.contains("past the first")), "{:?}", rep.warnings);
}

#[test]
fn renaming_or_removing_its_table_keeps_what_the_file_held() {
    // An HTML connection in GridCraft's own form, with a comment GridCraft does not write: written
    // anew it would lose the comment and become a standard web query.
    let held = format!(
        r#"<connection id="1" name="Rates page" refreshedVersion="6" saveData="1"><!-- checked -->{}</connection>"#,
        ext(r#"format="html" url="https://example.com/rates" pageTable="rates" occurrence="0" table="Rates""#)
    );
    let mut parts = unzip(&write_xlsx(&workbook()).unwrap());
    parts.insert(PART.into(), format!(r#"<?xml version="1.0"?><connections xmlns="{NS_MAIN}">{held}</connections>"#).into_bytes());
    let (wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    let kept = |c: &El| c.attr("type").is_none() && c.child("webPr").is_none();
    let table = |c: &El| c.path(&["extLst", "ext", "webConnection"]).and_then(|g| g.attr("table")).map(str::to_string);

    let mut renamed = wb.clone();
    renamed.sheet_mut(0).unwrap().tables[0].name = "Rates2027".into();
    let bytes = write_xlsx(&renamed).unwrap();
    let text = connections_text(&bytes).unwrap();
    let c = &saved(&bytes)[0];
    assert!(text.contains("<!-- checked -->") && kept(c), "{text}");
    assert_eq!(table(c).as_deref(), Some("Rates2027"));
    let (again, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(again.web_connections[0].table_id, Some(again.sheets[0].tables[0].id));

    let mut removed = wb;
    removed.sheet_mut(0).unwrap().tables.clear();
    let bytes = write_xlsx(&removed).unwrap();
    let c = &saved(&bytes)[0];
    assert!(connections_text(&bytes).unwrap().contains("<!-- checked -->") && kept(c));
    assert_eq!(table(c), None);
}

/// A file whose connections part holds `connections` and relates to a part the package lacks:
/// pass-through drops it, so a save writes every connection anew.
fn file_not_kept(connections: &str) -> Vec<u8> {
    let part = format!(
        r#"<?xml version="1.0"?><connections xmlns="{NS_MAIN}" xmlns:xr16="http://schemas.microsoft.com/office/spreadsheetml/2017/revision16">{connections}</connections>"#
    );
    let part_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="urn:example:other" Target="missing.xml"/></Relationships>"#;
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#;
    super::minimal("<sheetData/>", &[(PART, part.as_str()), ("xl/_rels/connections.xml.rels", part_rels)], rel, "")
}

#[test]
fn a_connection_whose_part_is_not_kept_is_not_saved_without_its_settings() {
    let conn = |id: u32, name: &str, attrs: &str| {
        format!(
            r#"<connection id="{id}"{attrs} name="{name}" refreshedVersion="6">{}</connection>"#,
            ext(r#"format="json" url="https://example.com/x""#)
        )
    };
    // Excel writes a revision id on every connection: a save may drop it.
    let excel = conn(3, "Excel", r#" xr16:uid="{0B0C2E54-0000-4000-8000-000000000001}" saveData="1""#);
    let (wb, rep) =
        read_xlsx(&file_not_kept(&format!("{}{}{excel}", conn(1, "Held", r#" saveData="0""#), conn(2, "Plain", r#" saveData="1""#)))).unwrap();
    assert!(wb.preserved.as_deref().is_none_or(|p| p.parts.iter().all(|q| !q.name.ends_with("connections.xml"))), "the part is not kept");
    assert_eq!(wb.web_connections.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Plain", "Excel"]);
    // What is left out is counted as lost on save, not as kept in the file.
    assert!(rep.warnings.iter().any(|w| w.starts_with('1') && w.contains("leaves them out")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().all(|w| !w.contains("keeps them") && !w.contains("Held") && !w.contains("://")), "{:?}", rep.warnings);
    let bytes = write_xlsx(&wb).unwrap();
    let all = saved(&bytes);
    assert!(all.iter().any(|c| c.attr("name") == Some("Excel")), "{:?}", connections_text(&bytes));
    assert!(all.iter().all(|c| c.attr("name") != Some("Held") || !c.flag("saveData", false)), "{:?}", connections_text(&bytes));
}

#[test]
fn a_table_named_in_another_case_is_kept_byte_for_byte() {
    let mut one = workbook();
    one.web_connections.truncate(1);
    let mut parts = unzip(&write_xlsx(&one).unwrap());
    let text = String::from_utf8(parts.remove(PART).unwrap()).unwrap();
    assert!(text.contains(r#"table="Rates""#), "{text}");
    let text = text.replace(r#"table="Rates""#, r#"table="rates""#);
    parts.insert(PART.into(), text.clone().into_bytes());
    let (wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert!(wb.web_connections[0].table_id.is_some());
    let start = text.find("<connection ").unwrap();
    let stop = text.find("</connection>").unwrap() + "</connection>".len();
    let again = connections_text(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(again.contains(&text[start..stop]), "{again}");
}

#[test]
fn removing_a_connection_a_table_uses_fails_when_its_part_is_not_kept() {
    let conn = format!(
        r#"<connection id="1" name="Feed" refreshedVersion="6" saveData="1">{}</connection>"#,
        ext(r#"format="json" url="https://example.com/x""#)
    );
    let (opened, _) = read_xlsx(&file_not_kept(&conn)).unwrap();
    assert_eq!(opened.web_connections.len(), 1);
    let with_table = |id: u32| {
        let mut wb = opened.clone();
        let mut table = workbook().sheets[0].tables[0].clone();
        table.connection_id = Some(id);
        wb.sheet_mut(0).unwrap().tables.push(table);
        wb.web_connections.clear();
        wb
    };
    let err = match write_xlsx(&with_table(1)) {
        Ok(_) => panic!("the table would be left on no connection"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("unlink"), "{err}");
    // A connection the file did not hold is not this save's to refuse.
    assert!(write_xlsx(&with_table(7)).is_ok());
}

#[test]
fn an_imported_connection_keeps_the_form_the_file_gave_it() {
    // An HTML connection in GridCraft's own form, with an address short enough for a standard web
    // query: other programs were not told how to refresh it, and a save must not tell them.
    let own = |id: &str| {
        format!(
            r#"<connection{id} name="Page" refreshedVersion="6" saveData="1">{}</connection>"#,
            ext(r#"format="html" url="https://example.com/rates" pageTable="rates" interval="5""#)
        )
    };
    let standard = format!(
        r#"<connection id="2" name="Std" type="4" refreshedVersion="6" saveData="1"><webPr url="https://example.com/std" htmlTables="1"/>{}</connection>"#,
        ext(r#"format="html" pageTable="rates""#)
    );
    let form = |bytes: &[u8], name: &str| {
        let c = saved(bytes).into_iter().find(|c| c.attr("name") == Some(name)).unwrap();
        c.attr("type").is_some() || c.child("webPr").is_some() || c.attr("interval").is_some()
    };
    // Without an id, which a save gives it; when pass-through drops the part; after an edit.
    let (no_id, _) = read_xlsx(&file_with(&own(""))).unwrap();
    let (dropped, _) = read_xlsx(&file_not_kept(&own(r#" id="1""#))).unwrap();
    let (mut edited, _) = read_xlsx(&file_with(&format!("{}{standard}", own(r#" id="1""#)))).unwrap();
    for c in &mut edited.web_connections {
        c.interval_minutes = 42;
    }
    for wb in [&no_id, &dropped, &edited] {
        assert!(wb.web_connections.iter().any(|c| c.name == "Page"), "{:?}", wb.web_connections);
        let bytes = write_xlsx(wb).unwrap();
        assert!(!form(&bytes, "Page"), "{:?}", connections_text(&bytes));
        let (again, _) = read_xlsx(&bytes).unwrap();
        assert!(!form(&write_xlsx(&again).unwrap(), "Page"));
    }
    // A standard one stays standard.
    assert!(form(&write_xlsx(&edited).unwrap(), "Std"));
}

#[test]
fn an_edit_that_would_fit_a_standard_source_keeps_gridcrafts_own_form() {
    // A JSON connection and one whose address is too long for a standard web query: both are in
    // GridCraft's own form only, and stay so when an edit makes them fit a standard source.
    let own = |id: u32, gc: &str| format!(r#"<connection id="{id}" name="Own {id}" refreshedVersion="6" saveData="1">{}</connection>"#, ext(gc));
    let long = format!(r#"format="html" url="https://example.com/{}" pageTable="rates""#, "a".repeat(300));
    let (mut wb, _) = read_xlsx(&file_with(&format!("{}{}", own(1, r#"format="json" url="https://example.com/x.json""#), own(2, &long)))).unwrap();
    assert_eq!(wb.web_connections.len(), 2);
    wb.web_connections[0].format = WebFormat::Csv;
    wb.web_connections[0].url = "https://example.com/x.csv".into();
    wb.web_connections[1].url = "https://example.com/rates".into();
    let standard = |c: &El| c.attr("type").is_some() || c.child("webPr").is_some() || c.child("textPr").is_some();
    let bytes = write_xlsx(&wb).unwrap();
    assert!(saved(&bytes).iter().all(|c| !standard(c)), "{:?}", connections_text(&bytes));
    let (again, _) = read_xlsx(&bytes).unwrap();
    assert!(saved(&write_xlsx(&again).unwrap()).iter().all(|c| !standard(c)));
}

/// A GridCraft JSON connection under id 1.
fn feed() -> String {
    format!(
        r#"<connection id="1" name="Feed" refreshedVersion="6" saveData="1">{}</connection>"#,
        ext(r#"format="json" url="https://example.com/x""#)
    )
}

#[test]
fn removing_a_connection_a_table_uses_fails_after_the_native_format() {
    let (opened, _) = read_xlsx(&file_with(&feed())).unwrap();
    let json = serde_json::to_string(&opened).unwrap();
    let mut wb: Workbook = serde_json::from_str(&json).unwrap();
    assert!(wb.preserved.is_none(), "the native format keeps no part");
    let mut table = workbook().sheets[0].tables[0].clone();
    table.connection_id = Some(1);
    wb.sheet_mut(0).unwrap().tables.push(table);
    wb.web_connections.clear();
    assert!(write_xlsx(&wb).is_err(), "the table would be left on no connection");
}

#[test]
fn removing_the_last_web_connection_keeps_what_else_the_part_holds() {
    // Another program's connection held only in a markup-compatibility fallback.
    let alt = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Fallback><connection id="2" name="Other" type="5" refreshedVersion="6"><dbPr connection="Provider=Example" command="SELECT 17"/></connection></mc:Fallback></mc:AlternateContent>"#;
    let (mut wb, _) = read_xlsx(&file_with(&format!("{}{alt}", feed()))).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    wb.web_connections.clear();
    let text = connections_text(&write_xlsx(&wb).unwrap()).expect("the part is kept");
    assert!(text.contains(alt) && !text.contains("Feed"), "{text}");
}

#[test]
fn a_table_the_save_leaves_out_does_not_hold_on_to_a_removed_connection() {
    let base = workbook().sheets[0].tables[0].clone();
    // Only a totals row: the save writes no table.
    let totals_only = Table { header_row: false, totals_row: true, range: RangeRef::parse("A1:B1").unwrap(), connection_id: Some(1), ..base.clone() };
    // A query table without its part is written as a plain table, which names no connection.
    let plain = Table { table_type: Some("queryTable".into()), connection_id: Some(1), ..base };
    for file in [file_with(&feed()), file_not_kept(&feed())] {
        let (opened, _) = read_xlsx(&file).unwrap();
        assert_eq!(opened.web_connections.len(), 1);
        for t in [&totals_only, &plain] {
            let mut wb = opened.clone();
            wb.sheet_mut(0).unwrap().tables.push(t.clone());
            wb.web_connections.clear();
            assert!(write_xlsx(&wb).is_ok(), "{t:?}");
        }
    }
}

#[test]
fn a_table_written_under_a_connections_missing_table_name_does_not_bind_it() {
    // A table named "Sales Data", written as `Sales_Data`, and a connection that names
    // `Sales_Data`, which the workbook does not hold.
    let mut one = workbook();
    one.web_connections.truncate(1);
    let mut parts = unzip(&write_xlsx(&one).unwrap());
    let table_part = parts.keys().find(|k| k.starts_with("xl/tables/table")).cloned().unwrap();
    let t = String::from_utf8(parts[&table_part].clone()).unwrap();
    assert!(t.contains(r#"displayName="Rates""#), "{t}");
    parts.insert(table_part, t.replace(r#"="Rates""#, r#"="Sales Data""#).into_bytes());
    let c = String::from_utf8(parts[PART].clone()).unwrap();
    assert!(c.contains(r#"table="Rates""#), "{c}");
    parts.insert(PART.into(), c.replace(r#"table="Rates""#, r#"table="Sales_Data""#).into_bytes());
    let (wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.sheets[0].tables[0].name, "Sales Data");
    assert!(wb.web_connections[0].table_id.is_none());
    let (again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(again.sheets[0].tables[0].name.eq_ignore_ascii_case("Sales_Data"), "{}", again.sheets[0].tables[0].name);
    assert!(again.web_connections[0].table_id.is_none(), "a save bound it to a table");
}

#[test]
fn a_new_connection_does_not_take_an_id_held_in_compatibility_content() {
    // Another program's connection held only in a markup-compatibility fallback, under id 2.
    let alt = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Fallback><connection id="2" name="Other" type="5" refreshedVersion="6"><dbPr connection="Provider=Example" command="SELECT 17"/></connection></mc:Fallback></mc:AlternateContent>"#;
    let (mut wb, _) = read_xlsx(&file_with(&format!("{}{alt}", feed()))).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    wb.web_connections.push(WebConnection { connection_id: None, extension_only: false, ..workbook().web_connections[2].clone() });
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    assert!(text.contains(alt), "{text}");
    let ids = file_ids(&bytes);
    assert_eq!(ids.len(), 2, "{text}");
    assert!(!ids[1..].iter().any(|id| [1, 2].contains(id)), "{ids:?}");
}

#[test]
fn a_native_connection_that_does_not_say_its_form_is_saved_in_gridcrafts_own() {
    let standard = |c: &El| c.attr("type").is_some() || c.child("webPr").is_some() || c.child("textPr").is_some();
    let mut json = serde_json::to_value(workbook()).unwrap();
    // A connection GridCraft adds keeps the standard form through the native format.
    let new: Workbook = serde_json::from_value(json.clone()).unwrap();
    assert!(saved(&write_xlsx(&new).unwrap()).iter().any(standard));
    // One whose native file does not say what form it had is not given the standard one.
    for c in json["web_connections"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("extension_only");
    }
    let old: Workbook = serde_json::from_value(json).unwrap();
    let bytes = write_xlsx(&old).unwrap();
    assert!(!saved(&bytes).iter().any(standard), "{:?}", connections_text(&bytes));
}

/// [`workbook`] with one connection, bound to the second of two tables called "Rates" on different
/// sheets.
fn two_tables_of_one_name() -> Workbook {
    let mut wb = workbook();
    wb.web_connections.truncate(1);
    let mut second = gridcraft_model::Sheet::new("Two");
    second.tables.push(Table { id: 2, range: RangeRef::parse("D4:E9").unwrap(), ..wb.sheets[0].tables[0].clone() });
    wb.sheets.push(std::sync::Arc::new(second));
    wb.web_connections[0].table_id = Some(2);
    wb
}

#[test]
fn a_connection_does_not_reopen_on_another_table_of_the_same_name() {
    let (again, report) = read_xlsx(&write_xlsx(&two_tables_of_one_name()).unwrap()).unwrap();
    match again.web_connections[0].table_id {
        Some(id) => assert_eq!(Some(id), again.sheets[1].tables.first().map(|t| t.id), "bound to the other table"),
        None => assert!(report.warnings.iter().any(|w| w.starts_with("web connection number 1:")), "{:?}", report.warnings),
    }
}

#[test]
fn a_file_with_two_tables_of_one_name_binds_its_connection_to_neither() {
    // Written under two names, then given one in the file, as another program may.
    let mut wb = two_tables_of_one_name();
    wb.sheet_mut(1).unwrap().tables[0].name = "Other".into();
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    for (name, data) in &mut parts {
        if name.starts_with("xl/tables/table") || name == PART {
            *data = String::from_utf8(data.clone()).unwrap().replace(r#"="Other""#, r#"="rates""#).into_bytes();
        }
    }
    let (wb, report) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.sheets.iter().flat_map(|s| s.tables.iter()).filter(|t| t.name.eq_ignore_ascii_case("rates")).count(), 2);
    assert_eq!(wb.web_connections[0].table_id, None);
    assert!(report.warnings.iter().any(|w| w.contains("more than one table")), "{:?}", report.warnings);
    // Nor once one of the tables is gone: which one it filled is still not known.
    let (mut again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(again.web_connections[0].table_id, None);
    again.sheet_mut(1).unwrap().tables.clear();
    let (again, _) = read_xlsx(&write_xlsx(&again).unwrap()).unwrap();
    assert_eq!(again.web_connections[0].table_id, None);
}

/// Adds a Data Model PivotTable to `wb` on a sheet of its own, asking for connection id `id`.
fn attach_model(wb: &mut Workbook, id: u32) {
    try_attach_model(wb, id).unwrap();
}

fn try_attach_model(wb: &mut Workbook, id: u32) -> Result<(), crate::IoError> {
    use crate::{ModelPivotColumn, ModelPivotDataType, ModelPivotFieldRef, ModelPivotLayout, ModelPivotMeasure, ModelPivotScalar};
    use crate::{ModelPivotSpec, ModelPivotTable, ModelPivotValue, attach_model_pivot};
    let column = |name: &str, data_type| ModelPivotColumn { name: name.into(), caption: name.into(), data_type };
    let spec = ModelPivotSpec {
        name: "ModelPivot".into(),
        cache_id: 1,
        connection_id: id,
        tables: vec![ModelPivotTable {
            name: "Sales".into(),
            connection: "WorksheetConnection_book.xlsx!Sales".into(),
            columns: vec![column("Region", ModelPivotDataType::Text), column("Amount", ModelPivotDataType::Number)],
        }],
        relationships: vec![],
        measures: vec![ModelPivotMeasure { table: "Sales".into(), name: "Total".into(), formula: "SUM(Sales[Amount])".into(), number_format: None }],
        row_fields: vec![ModelPivotFieldRef { table: "Sales".into(), column: "Region".into() }],
        row_members: vec![vec![ModelPivotScalar::Text("East".into())]],
        column_fields: vec![],
        column_members: vec![],
        filters: vec![],
        values: vec![ModelPivotValue { measure: "Total".into(), caption: "Total".into(), number_format: None }],
        layout: ModelPivotLayout::Tabular,
        row_subtotals: false,
        column_subtotals: false,
        subtotal_top: false,
        grand_totals: false,
        style: None,
    };
    let report = [vec![Value::text("Region"), Value::text("Total")], vec![Value::text("East"), Value::Number(10.0)]];
    if wb.sheet_index("Pivot").is_none() {
        wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Pivot")));
    }
    attach_model_pivot(wb, "Pivot", CellRef::parse("A3").unwrap(), &spec, &report, None).map(|_| ())
}

/// The id of the one model connection in a saved file. The file's connections must be in one part,
/// related and declared once, under ids of their own, and the PivotTable's cache must name the
/// model connection.
fn model_id(bytes: &[u8]) -> u32 {
    let parts = unzip(bytes);
    let text = |name: &str| String::from_utf8(parts[name].clone()).unwrap();
    let roots: Vec<(&String, El)> =
        parts.iter().filter_map(|(n, data)| Some((n, xml::parse(data).ok()?))).filter(|(_, x)| x.name == "connections").collect();
    let names: Vec<&String> = roots.iter().map(|(n, _)| *n).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let (name, root) = &roots[0];
    let rels = xml::parse(&parts["xl/_rels/workbook.xml.rels"]).unwrap();
    let targets: Vec<&str> =
        rels.kids("Relationship").filter(|r| r.attr("Type").unwrap().ends_with("/connections")).filter_map(|r| r.attr("Target")).collect();
    assert!(targets.len() == 1 && name.ends_with(targets[0].trim_start_matches('/')), "{name}: {targets:?}");
    assert_eq!(text("[Content_Types].xml").matches(&format!("PartName=\"/{name}\" ContentType=\"{CT}\"")).count(), 1);
    let ids: Vec<u32> = root.kids("connection").map(|c| c.attr_u32("id").unwrap()).collect();
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "{ids:?}");
    let model: Vec<u32> =
        root.kids("connection").filter(|c| c.attr("name") == Some("ThisWorkbookDataModel")).filter_map(|c| c.attr_u32("id")).collect();
    assert_eq!(model.len(), 1, "{model:?}");
    let cache = text("xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains(&format!("connectionId=\"{}\"", model[0])), "{cache}");
    model[0]
}

#[test]
fn web_connections_and_the_data_models_share_one_part() {
    // The web connections are saved first, and the model connection joins their part.
    let (mut web_first, _) = read_xlsx(&write_xlsx(&workbook()).unwrap()).unwrap();
    attach_model(&mut web_first, 1);
    // The model connection is saved first, and the web connections join its part.
    let mut model_first = workbook();
    model_first.web_connections.clear();
    attach_model(&mut model_first, 1);
    let (mut model_first, _) = read_xlsx(&write_xlsx(&model_first).unwrap()).unwrap();
    model_first.web_connections = workbook().web_connections;
    model_first.web_connections[0].table_id = model_first.sheets[0].tables.first().map(|t| t.id);
    model_first.web_connections[1].table_id = None;
    // Both are new in one save.
    let mut both_new = workbook();
    attach_model(&mut both_new, 1);
    for (wb, id) in [(web_first, 4), (model_first, 1), (both_new, 1)] {
        let bytes = write_xlsx(&wb).unwrap();
        assert_eq!(model_id(&bytes), id);
        assert_eq!(saved(&bytes).len(), 4);
        // The model connection is not read as a web connection, and both come back again.
        let (again, _) = read_xlsx(&bytes).unwrap();
        assert_eq!(plain(&again.web_connections), bound_to(&wb, &again));
        let resaved = write_xlsx(&again).unwrap();
        assert_eq!(connections_text(&resaved), connections_text(&bytes));
        assert_eq!(model_id(&resaved), id);
        assert_eq!(crate::read_model_pivots(&resaved).unwrap().0.len(), 1);
    }
}

#[test]
fn the_model_connection_joins_a_connections_part_of_another_name() {
    let mut parts = unzip(&file_with(&feed()));
    let part = parts.remove(PART).unwrap();
    parts.insert("xl/connections2.xml".into(), part);
    for name in ["[Content_Types].xml", "xl/_rels/workbook.xml.rels"] {
        let text = String::from_utf8(parts[name].clone()).unwrap();
        let types = format!("<Override PartName=\"/xl/connections2.xml\" ContentType=\"{CT}\"/></Types>");
        parts.insert(name.into(), text.replace("connections.xml", "connections2.xml").replace("</Types>", &types).into_bytes());
    }
    let (mut wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    attach_model(&mut wb, 1);
    let bytes = write_xlsx(&wb).unwrap();
    assert_eq!(model_id(&bytes), 2);
    assert_eq!(read_xlsx(&bytes).unwrap().0.web_connections, wb.web_connections);
}

#[test]
fn the_model_connection_adds_no_second_relationship_to_the_connections_part() {
    // The transitional and the strict relationship types name the same part.
    let mut parts = unzip(&file_with(&feed()));
    let name = "xl/_rels/workbook.xml.rels";
    let text = String::from_utf8(parts[name].clone()).unwrap();
    let strict = text.replace(
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections",
        "http://purl.oclc.org/ooxml/officeDocument/relationships/connections",
    );
    assert_ne!(strict, text);
    parts.insert(name.into(), strict.into_bytes());
    let (mut wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    attach_model(&mut wb, 1);
    let rels = String::from_utf8(unzip(&write_xlsx(&wb).unwrap()).remove(name).unwrap()).unwrap();
    assert_eq!(rels.matches("relationships/connections\"").count(), 1, "{rels}");
}

#[test]
fn removing_the_last_web_connection_keeps_the_model_connection() {
    let mut wb = workbook();
    attach_model(&mut wb, 1);
    let (mut wb, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(wb.web_connections.len(), 3);
    wb.web_connections.clear();
    let bytes = write_xlsx(&wb).unwrap();
    assert_eq!(model_id(&bytes), 1);
    assert_eq!(file_ids(&bytes), [1]);
    assert_eq!(crate::read_model_pivots(&bytes).unwrap().0.len(), 1);
}

#[test]
fn the_model_connection_does_not_take_an_id_a_web_connection_or_table_holds() {
    // No connections part is kept, so only the model says that id 1 is taken.
    let (mut wb, _) = read_xlsx(&file_not_kept(&feed())).unwrap();
    let mut table = workbook().sheets[0].tables[0].clone();
    table.connection_id = Some(1);
    wb.sheet_mut(0).unwrap().tables.push(table);
    attach_model(&mut wb, 1);
    let bytes = write_xlsx(&wb).unwrap();
    assert_eq!(model_id(&bytes), 2);
    let feed = saved(&bytes).into_iter().find(|c| c.attr("name") == Some("Feed")).expect("the web connection is saved");
    assert_eq!(feed.attr_u32("id"), Some(1));
    // Removed while the table still uses it: the part the model connection made never held it.
    wb.web_connections.clear();
    let err = match write_xlsx(&wb) {
        Ok(_) => panic!("the table would be left on no connection"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("unlink"), "{err}");
    // Nor does it take the id of a connection the model never read, which a table still names.
    let mut table_only = workbook();
    table_only.web_connections.clear();
    table_only.sheet_mut(0).unwrap().tables[0].connection_id = Some(1);
    attach_model(&mut table_only, 1);
    assert_eq!(model_id(&write_xlsx(&table_only).unwrap()), 2);
}

#[test]
fn removing_a_web_connection_a_model_pivot_cache_names_fails_the_save() {
    let mut wb = workbook();
    attach_model(&mut wb, 1);
    let (mut wb, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let id = wb.web_connections[0].connection_id.unwrap();
    // The PivotTable attached to the workbook, before a reopen moves it to its sheet.
    attach_model(&mut wb, 1);
    let mut kept = wb.preserved.as_deref().cloned().unwrap();
    for part in kept.parts.iter_mut().filter(|q| q.name.contains("pivotCacheDefinition")) {
        let text = String::from_utf8(part.data.to_vec()).unwrap();
        assert!(text.contains("connectionId=\"1\""), "{text}");
        part.data = text.replace("connectionId=\"1\"", &format!("connectionId=\"{id}\"")).into_bytes().into();
    }
    wb.preserved = Some(std::sync::Arc::new(kept));
    assert!(write_xlsx(&wb).is_ok());
    wb.web_connections.remove(0);
    assert!(write_xlsx(&wb).is_err(), "the PivotTable would be left on no connection");
}

/// A file whose connections part, declared as one, holds `part`.
fn file_with_part(part: Vec<u8>) -> Vec<u8> {
    let mut parts = unzip(&file_with(""));
    let types = String::from_utf8(parts["[Content_Types].xml"].clone()).unwrap();
    let declared = format!("<Override PartName=\"/{PART}\" ContentType=\"{CT}\"/></Types>");
    parts.insert("[Content_Types].xml".into(), types.replace("</Types>", &declared).into_bytes());
    parts.insert(PART.into(), part);
    rezip(&parts)
}

/// `text` as UTF-16 with a byte order mark.
fn utf16(text: &str) -> Vec<u8> {
    [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
}

#[test]
fn the_model_connection_joins_a_connections_part_however_it_is_written() {
    // A root named by prefix, with a self-closing child or itself self-closing, and a UTF-16 part.
    let prefixed = format!(r#"<?xml version="1.0"?><x:connections xmlns:x="{NS_MAIN}"><x:connection id="1" name="Sales" type="1"/></x:connections>"#);
    let empty = format!(r#"<x:connections xmlns:x="{NS_MAIN}" />"#);
    let plain = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?><connections xmlns="{NS_MAIN}"><connection id="1" name="Försäljning" type="1"/></connections>"#
    );
    let cases = [(prefixed.into_bytes(), Some("Sales"), 2), (empty.into_bytes(), None, 1), (utf16(&plain), Some("Försäljning"), 2)];
    for (part, name, id) in cases {
        let (mut wb, _) = read_xlsx(&file_with_part(part)).unwrap();
        attach_model(&mut wb, 1);
        let bytes = write_xlsx(&wb).unwrap();
        assert_eq!(model_id(&bytes), id);
        let text = connections_text(&bytes).unwrap();
        assert!(!text.contains("UTF-16"), "{text}");
        // The model connection is in the SpreadsheetML namespace whatever the root's prefix.
        assert_eq!(text.contains(&format!(r#"<connection xmlns="{NS_MAIN}" id="{id}""#)), text.contains("<x:connections"), "{text}");
        let names: Vec<String> = saved(&bytes).iter().filter_map(|c| c.attr("name").map(str::to_string)).collect();
        let want: Vec<&str> = name.into_iter().chain(["ThisWorkbookDataModel"]).collect();
        assert_eq!(names, want);
        assert_eq!(crate::read_model_pivots(&bytes).unwrap().0.len(), 1);
    }
}

#[test]
fn the_model_connection_does_not_take_an_id_held_in_compatibility_content() {
    let content = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Fallback><connection id="1" name="Old" type="1"/></mc:Fallback></mc:AlternateContent>"#;
    let part = format!(r#"<connections xmlns="{NS_MAIN}">{content}</connections>"#);
    let (mut wb, _) = read_xlsx(&file_with_part(part.into_bytes())).unwrap();
    attach_model(&mut wb, 1);
    let bytes = write_xlsx(&wb).unwrap();
    assert_eq!(model_id(&bytes), 2);
    assert!(connections_text(&bytes).unwrap().contains(content));
}

#[test]
fn web_connections_are_read_from_the_part_a_save_keeps() {
    // The first relationship names a part the package lacks, so pass-through keeps the second's.
    // Reading the first would open no web connection, and a save would drop the kept ones as removed.
    let mut parts = unzip(&file_with(&feed()));
    let name = "xl/_rels/workbook.xml.rels";
    let text = String::from_utf8(parts[name].clone()).unwrap();
    let at = text.find("<Relationship ").unwrap();
    let missing =
        r#"<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="gone.xml"/>"#;
    parts.insert(name.into(), format!("{}{missing}{}", &text[..at], &text[at..]).into_bytes());
    let (wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    assert_eq!(file_ids(&write_xlsx(&wb).unwrap()), [1]);
    // Pass-through ignores the case of the relationship's type.
    let other_case = text.replace("relationships/connections\"", "relationships/Connections\"");
    assert_ne!(other_case, text);
    parts.insert(name.into(), other_case.into_bytes());
    let (wb, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!(wb.web_connections.len(), 1);
    assert_eq!(file_ids(&write_xlsx(&wb).unwrap()), [1]);
}

#[test]
fn a_connections_part_that_cannot_be_unpacked_is_reported() {
    let mut file = file_with(&feed());
    // A wrong checksum in the package's directory, 30 bytes before the part's name there.
    let at = file.windows(PART.len()).rposition(|w| w == PART.as_bytes()).expect("the package has the part");
    file[at - 30] ^= 1;
    let (wb, report) = read_xlsx(&file).unwrap();
    assert!(wb.web_connections.is_empty());
    let about: Vec<&String> = report.warnings.iter().filter(|w| w.contains("any web connections in it were not read")).collect();
    assert_eq!(about.len(), 1, "{:?}", report.warnings);
}

#[test]
fn a_connections_part_that_cannot_take_the_model_connection_refuses_it() {
    let damaged = format!(r#"<connections xmlns="{NS_MAIN}"><connection id="1" name="A" type="1"></connections>"#);
    // Two byte order marks, which the reader skips but doesn't count.
    let marked = format!("\u{feff}\u{feff}<connections xmlns=\"{NS_MAIN}\"><connection id=\"1\" name=\"A\" type=\"1\"/></connections>");
    // The right names in no namespace or another one.
    let bare = "<connections/>";
    let foreign = r#"<connections xmlns="urn:example:other"/>"#;
    let prefixed = r#"<x:connections xmlns:x="urn:example:other"></x:connections>"#;
    for part in [damaged.as_str(), "<other><connection/></other>", marked.as_str(), bare, foreign, prefixed] {
        let (mut wb, _) = read_xlsx(&file_with_part(part.into())).unwrap();
        let before = wb.preserved.clone();
        let error = try_attach_model(&mut wb, 1).expect_err("the part can't hold the connection");
        assert!(error.to_string().contains("connections.xml"), "{error}");
        assert_eq!(wb.preserved, before);
    }
}

#[test]
fn a_connection_with_only_the_data_models_name_is_not_taken_for_it() {
    let other = r#"<connection id="1" name="ThisWorkbookDataModel" type="4"><webPr url="https://example.com/x"/></connection>"#;
    let part = format!(r#"<connections xmlns="{NS_MAIN}">{other}</connections>"#);
    let (mut wb, _) = read_xlsx(&file_with_part(part.into_bytes())).unwrap();
    attach_model(&mut wb, 1);
    let bytes = write_xlsx(&wb).unwrap();
    assert!(connections_text(&bytes).unwrap().contains(other));
    assert_eq!(file_ids(&bytes), [1, 2]);
    let cache = String::from_utf8(unzip(&bytes).remove("xl/pivotCache/pivotCacheDefinition1.xml").unwrap()).unwrap();
    assert!(cache.contains(r#"connectionId="2""#), "{cache}");
}

#[test]
fn a_text_source_that_asks_for_its_file_is_not_saved_as_one_that_does_not() {
    // The native format does not hold the prompt, so an XLSX saved from it leaves the standard source out.
    let csv = |prompt: &str| {
        let source = format!(
            r#"<textPr{prompt} codePage="65001" sourceFile="https://example.com/a.csv" tab="0" comma="1"><textFields count="1"><textField/></textFields></textPr>"#
        );
        format!(r#"<connection id="1" name="Rates" type="6" refreshedVersion="6" saveData="1">{source}{}</connection>"#, ext(r#"format="csv""#))
    };
    for (prompt, standard) in [("", false), (r#" prompt="1""#, false), (r#" prompt="0""#, true)] {
        let written = csv(prompt);
        let (wb, _) = read_xlsx(&file_with(&written)).unwrap();
        assert_eq!(wb.web_connections.len(), 1, "{prompt}");
        assert!(connections_text(&write_xlsx(&wb).unwrap()).unwrap().contains(&written), "an unchanged one is kept as it is");
        let native: Workbook = serde_json::from_str(&serde_json::to_string(&wb).unwrap()).unwrap();
        let bytes = write_xlsx(&native).unwrap();
        assert_eq!(saved(&bytes)[0].child("textPr").is_some(), standard, "{prompt}");
        assert_eq!(read_xlsx(&bytes).unwrap().0.web_connections[0].url, "https://example.com/a.csv");
    }
}

#[test]
fn the_model_connection_joins_a_strict_connections_part() {
    let strict = "http://purl.oclc.org/ooxml/spreadsheetml/main";
    for (root, close) in
        [(format!(r#"<connections xmlns="{strict}">"#), "</connections>"), (format!(r#"<x:connections xmlns:x="{strict}">"#), "</x:connections>")]
    {
        let (mut wb, _) = read_xlsx(&file_with_part(format!("{root}{close}").into_bytes())).unwrap();
        attach_model(&mut wb, 1);
        let bytes = write_xlsx(&wb).unwrap();
        assert_eq!(model_id(&bytes), 1);
        // It is in the root's namespace.
        let text = connections_text(&bytes).unwrap();
        assert!(!text.contains(NS_MAIN) && text.contains(&root), "{text}");
        assert_eq!(text.contains(&format!(r#"<connection xmlns="{strict}" id="1""#)), root.starts_with("<x:"), "{text}");
    }
}

#[test]
fn an_edit_keeps_an_attribute_in_the_quotes_the_file_used() {
    // Escaped, each of these quotes would take six bytes in place of one.
    let attr = r#"description='The "daily" rates'"#;
    let form = r#"format="json" url="https://example.com/r.json""#;
    let file = file_with(&format!(r#"<connection id="1" {attr} name="Rates" refreshedVersion="6" saveData="1">{}</connection>"#, ext(form)));
    let (mut wb, _) = read_xlsx(&file).unwrap();
    wb.web_connections[0].interval_minutes = 30;
    let bytes = write_xlsx(&wb).unwrap();
    let text = connections_text(&bytes).unwrap();
    assert!(text.contains(attr) && text.contains(r#"interval="30""#), "{text}");
    assert_eq!(saved(&bytes)[0].attr("description"), Some(r#"The "daily" rates"#));
}
