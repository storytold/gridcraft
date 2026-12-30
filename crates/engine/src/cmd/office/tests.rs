use serde_json::{Value as Json, json};

use crate::Session;

/// Office add-ins are process-wide: these tests take turns.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// A minimal add-in manifest (written for these tests from the public schema) with `permissions`.
fn add_addin(guid: &str, permissions: &str) -> String {
    let xml = format!(
        r#"<OfficeApp xmlns="http://schemas.microsoft.com/office/appforoffice/1.1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="TaskPaneApp">
  <Id>{guid}</Id><Version>1.0</Version><ProviderName>Tests</ProviderName><DefaultLocale>en-US</DefaultLocale>
  <DisplayName DefaultValue="Sync Test"/><Hosts><Host Name="Workbook"/></Hosts>
  <DefaultSettings><SourceLocation DefaultValue="https://tests.example/pane.html"/></DefaultSettings>
  <Permissions>{permissions}</Permissions></OfficeApp>"#
    );
    let m = gridcraft_plugin::office::parse_manifest(&xml, "gridcraft").unwrap();
    let id = m.id.clone();
    gridcraft_plugin::install(m, std::env::temp_dir()).unwrap();
    id
}

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn sync(s: &mut Session, addin: &str, actions: Json) -> Json {
    s.execute("office.sync", json!({"addin": addin, "actions": actions})).unwrap()
}

fn range(sheet: &str, addr: &str) -> Json {
    json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": [sheet]}, {"m": "getRange", "a": [addr]}])
}

#[test]
fn a_sync_writes_and_reads_ranges_as_one_undo_step() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000001", "ReadWriteDocument");
    let mut s = session();
    s.execute("cell.set", json!({"cell": "A1", "input": "keep"})).unwrap();
    let undo = s.active().unwrap().undo.len();
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "B2:C3"), "prop": "values", "value": [[1, 2], [3, "=B2+C2"]]},
            {"op": "set", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["sheet1"]}, {"m": "getRange", "a": ["B2:C3"]}, {"p": "format"}, {"p": "font"}], "prop": "bold", "value": true},
            {"op": "set", "path": range("Sheet1", "D1"), "prop": "values", "value": "filled"},
            {"op": "set", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": ["D1"]}, {"p": "format"}, {"p": "fill"}], "prop": "color", "value": "#FFFF00"},
            {"op": "set", "path": range("Sheet1", "B2"), "prop": "numberFormat", "value": "0.00"},
            {"op": "load", "path": range("Sheet1", "B2:C3"), "props": ["values", "formulas", "text", "address", "rowCount"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": ["B2"]}, {"p": "format"}, {"p": "font"}], "props": ["bold", "name"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}], "props": ["items"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": ["D1"]}, {"p": "format"}, {"p": "fill"}], "props": ["color"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[5]["values"], json!([[1.0, 2.0], [3.0, 3.0]]), "{out}");
    assert_eq!(r[5]["formulas"][1][1], "=B2+C2");
    assert_eq!(r[5]["text"][0][0], "1.00");
    assert_eq!(r[5]["address"], "Sheet1!B2:C3");
    assert_eq!(r[5]["rowCount"], 2);
    assert_eq!(r[6]["bold"], true);
    assert_eq!(r[7]["items"][0]["name"], "Sheet1");
    assert_eq!(r[8]["color"], "#FFFF00", "a fill colour reads back as #RRGGBB");
    assert_eq!(s.active().unwrap().undo.len(), undo + 1, "the whole sync is one undo step");
    s.execute("edit.undo", json!({})).unwrap();
    let back = sync(&mut s, &id, json!([{"op": "load", "path": range("Sheet1", "A1:B2"), "props": ["values"]}]));
    assert_eq!(back["results"][0]["values"], json!([["keep", null], [null, null]]));
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn an_array_number_format_is_one_command_and_one_undo_step() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000005", "ReadWriteDocument");
    let mut s = session();
    let undo = s.active().unwrap().undo.len();
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "A1:B2"), "prop": "numberFormat",
             "value": [["0.00", "0%"], ["General", "#,##0"]]},
            {"op": "load", "path": range("Sheet1", "A1:B2"), "props": ["numberFormat"]},
        ]),
    );
    assert_eq!(out["results"][1]["numberFormat"], json!([["0.00", "0%"], ["General", "#,##0"]]), "{out}");
    assert_eq!(s.active().unwrap().undo.len(), undo + 1, "the whole grid is one undo step");
    let bad = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "A1:B2"), "prop": "numberFormat", "value": [["0.00"]]}
        ]),
    );
    assert_eq!(bad["error"]["code"], "InvalidArgument");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_failing_action_changes_nothing_and_names_itself() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000002", "ReadWriteDocument");
    let mut s = session();
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": [[5]]},
            {"op": "set", "path": range("Nowhere", "A1"), "prop": "values", "value": [[6]]},
        ]),
    );
    assert_eq!(out["error"]["code"], "ItemNotFound");
    assert_eq!(out["error"]["action"], 1);
    let a1 = sync(&mut s, &id, json!([{"op": "load", "path": range("Sheet1", "A1"), "props": ["values"]}]));
    assert_eq!(a1["results"][0]["values"], json!([[null]]), "the first action was taken back");
    // Sizes must match, as in Excel; a single value fills.
    let wrong = sync(&mut s, &id, json!([{"op": "set", "path": range("Sheet1", "A1:B2"), "prop": "values", "value": [[1]]}]));
    assert_eq!(wrong["error"]["code"], "InvalidArgument");
    let unknown = sync(&mut s, &id, json!([{"op": "call", "path": range("Sheet1", "A1"), "method": "explode"}]));
    assert_eq!(unknown["error"]["code"], "NotImplemented");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn permissions_bound_what_an_add_in_does() {
    let _g = serial();
    let reader = add_addin("aaaaaaaa-0000-4000-8000-000000000003", "ReadDocument");
    let restricted = add_addin("aaaaaaaa-0000-4000-8000-000000000004", "Restricted");
    let mut s = session();
    let w = sync(&mut s, &reader, json!([{"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": 1}]));
    assert_eq!(w["error"]["code"], "AccessDenied");
    assert!(sync(&mut s, &reader, json!([{"op": "load", "path": range("Sheet1", "A1"), "props": ["values"]}]))["results"].is_array());
    let r = sync(&mut s, &restricted, json!([{"op": "load", "path": range("Sheet1", "A1"), "props": ["values"]}]));
    assert_eq!(r["error"]["code"], "AccessDenied");
    // Settings are always the add-in's own.
    let saved = sync(
        &mut s,
        &restricted,
        json!([{"op": "call", "path": [{"p": "settings"}], "method": "save", "args": [{"theme": "dark"}]}, {"op": "load", "path": [{"p": "settings"}]}]),
    );
    assert_eq!(saved["results"][1], json!({"theme": "dark"}));
    let other = sync(&mut s, &reader, json!([{"op": "load", "path": [{"p": "settings"}]}]));
    assert_eq!(other["results"][0], json!({}), "one add-in doesn't see another's settings");
    assert!(gridcraft_plugin::unload(&reader) && gridcraft_plugin::unload(&restricted));
}

#[test]
fn the_selection_sheets_and_common_api() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000005", "ReadWriteDocument");
    let mut s = session();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a", 1], ["b", 2]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "load", "path": [{"p": "workbook"}, {"m": "getSelectedRange"}], "props": ["address"]},
            {"op": "load", "path": [{"p": "workbook"}, {"m": "getSelectedRange"}, {"m": "getCell", "a": [1, 1]}], "props": ["values", "address"]},
            {"op": "call", "path": [{"p": "document"}], "method": "getSelectedData", "args": ["text"]},
            {"op": "call", "path": [{"p": "document"}], "method": "getSelectedData", "args": ["matrix"]},
            {"op": "call", "path": [{"p": "workbook"}, {"p": "worksheets"}], "method": "add", "args": ["Prices"]},
            {"op": "set", "path": range("Prices", "A1"), "prop": "values", "value": "here"},
            {"op": "call", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Prices"]}], "method": "activate"},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}], "props": ["name", "position"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[0]["address"], "Sheet1!A1:B2", "{out}");
    assert_eq!(r[1]["address"], "Sheet1!B2");
    assert_eq!(r[1]["values"], json!([[2.0]]));
    assert_eq!(r[2], "a\t1\nb\t2");
    assert_eq!(r[3], json!([["a", 1.0], ["b", 2.0]]));
    assert_eq!(r[4]["name"], "Prices");
    assert_eq!(r[7], json!({"name": "Prices", "position": 1}));
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn office_commands_open_their_pane() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000006", "ReadDocument");
    let mut s = session();
    let out = s.execute("plugins.run", json!({"plugin": id, "command": "taskpane"})).unwrap();
    assert_eq!(out["office"]["kind"], "showTaskpane");
    assert!(
        s.take_ui_requests().iter().any(
            |q| matches!(q, crate::UiRequest::OfficePane { url, title, .. } if url == "https://tests.example/pane.html" && title == "Sync Test")
        )
    );
    assert!(s.execute("office.sync", json!({"addin": "nope", "actions": []})).is_err());
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn colours_may_be_names_and_read_back_as_hex() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000007", "ReadWriteDocument");
    let mut s = session();
    let fill = |a: &str| json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": [a]}, {"p": "format"}, {"p": "fill"}]);
    let font = |a: &str| json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": [a]}, {"p": "format"}, {"p": "font"}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": fill("A1"), "prop": "color", "value": "yellow"},
            {"op": "set", "path": font("A1"), "prop": "color", "value": "LightBlue"},
            {"op": "set", "path": fill("B1"), "prop": "color", "value": "#0f8"},
            {"op": "set", "path": font("B1"), "prop": "color", "value": "#a52a2a"},
            {"op": "load", "path": fill("A1"), "props": ["color"]},
            {"op": "load", "path": font("A1"), "props": ["color"]},
            {"op": "load", "path": fill("B1"), "props": ["color"]},
            {"op": "load", "path": font("B1"), "props": ["color"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[4]["color"], "#FFFF00", "{out}");
    assert_eq!(r[5]["color"], "#ADD8E6");
    assert_eq!(r[6]["color"], "#00FF88");
    assert_eq!(r[7]["color"], "#A52A2A");
    // Not a colour: the whole batch fails with InvalidArgument and names the action.
    let out = sync(
        &mut s,
        &id,
        json!([{"op": "set", "path": range("Sheet1", "C1"), "prop": "values", "value": 1}, {"op": "set", "path": fill("C1"), "prop": "color", "value": "bluish"}]),
    );
    assert_eq!(out["error"]["code"], "InvalidArgument", "{out}");
    assert_eq!(out["error"]["action"], 1);
    assert_eq!(s.execute("sheet.read", json!({"range": "C1"})).unwrap()["values"], json!([[null]]));
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn worksheets_add_without_a_name_is_the_next_sheet_at_the_end() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000008", "ReadWriteDocument");
    let mut s = session();
    let sheets = json!([{"p": "workbook"}, {"p": "worksheets"}]);
    let added = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getAdded", "a": ["t1"]}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "call", "path": sheets, "method": "add", "args": [null, {"token": "t1"}]},
            {"op": "set", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getAdded", "a": ["t1"]}, {"m": "getRange", "a": ["A1"]}], "prop": "values", "value": "new"},
            {"op": "load", "path": added, "props": ["name", "position"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}], "props": ["name"]},
            {"op": "call", "path": sheets, "method": "add", "args": ["Named"]},
            {"op": "set", "path": added, "prop": "name", "value": "Renamed"},
            {"op": "load", "path": added, "props": ["name"]},
            {"op": "load", "path": sheets, "props": ["items"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[0]["name"], "Sheet2", "{out}");
    assert_eq!(r[2], json!({"name": "Sheet2", "position": 1}));
    assert_eq!(r[3]["name"], "Sheet1", "adding leaves the active worksheet as it was");
    assert_eq!(r[6]["name"], "Renamed", "the proxy follows a rename");
    let names: Vec<&str> = r[7]["items"].as_array().unwrap().iter().filter_map(|i| i["name"].as_str()).collect();
    assert_eq!(names, ["Sheet1", "Renamed", "Named"], "added at the end");
    assert_eq!(s.execute("sheet.read", json!({"range": "Renamed!A1"})).unwrap()["values"], json!([["new"]]));
    let gone = sync(
        &mut s,
        &id,
        json!([{"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getAdded", "a": ["nope"]}], "props": ["name"]}]),
    );
    assert_eq!(gone["error"]["code"], "ItemNotFound");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_read_only_add_in_is_refused_before_any_part_of_the_batch_touches_the_workbook() {
    let _g = serial();
    let reader = add_addin("aaaaaaaa-0000-4000-8000-000000000009", "ReadDocument");
    let mut s = session();
    s.execute("cell.set", json!({"cell": "A1", "input": "keep"})).unwrap();
    let undo = s.active().unwrap().undo.len();
    let out = sync(
        &mut s,
        &reader,
        json!([
            // Allowed: a read of the cell the batch will try to change.
            {"op": "load", "path": range("Sheet1", "A1"), "props": ["values"]},
            // Denied before the path is even resolved (`Nowhere` does not exist): a write is
            // not an `ItemNotFound` for an add-in that may not write.
            {"op": "set", "path": range("Nowhere", "A1"), "prop": "values", "value": [[9]]},
            {"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": [[9]]},
        ]),
    );
    assert_eq!(out["error"]["code"], "AccessDenied", "{out}");
    assert_eq!(out["error"]["action"], 1);
    assert_eq!(s.active().unwrap().undo.len(), undo, "a refused write adds no undo step");
    let a1 = sync(&mut s, &reader, json!([{"op": "load", "path": range("Sheet1", "A1"), "props": ["values"]}]));
    assert_eq!(a1["results"][0]["values"], json!([["keep"]]), "the workbook is unchanged");
    // A write-shaped call is refused the same way; reads of the selection stay available.
    let call = sync(
        &mut s,
        &reader,
        json!([{"op": "call", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}], "method": "activate"}]),
    );
    assert_eq!(call["error"]["code"], "AccessDenied");
    assert!(
        sync(&mut s, &reader, json!([{"op": "call", "path": [{"p": "document"}], "method": "getSelectedData", "args": ["text"]}]))["results"]
            .is_array()
    );
    assert!(gridcraft_plugin::unload(&reader));
}

#[test]
fn defined_names_and_tables_are_read_and_changed_through_the_bridge() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000a", "ReadWriteDocument");
    let mut s = session();
    s.execute("range.setValues", json!({"range": "A1:C2", "values": [["Name", "Value", "Note"], ["Widget", 2, "ok"]]})).unwrap();
    s.execute("insert.table", json!({"range": "Sheet1!A1:C2", "name": "Sales", "header": true})).unwrap();
    let names = json!([{"p": "workbook"}, {"p": "names"}]);
    let name = json!([{"p": "workbook"}, {"p": "names"}, {"m": "getItem", "a": ["Rate"]}]);
    let tables = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}]);
    let table = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales"]}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "call", "path": names, "method": "add", "args": ["Rate", "=Sheet1!$B$2"]},
            {"op": "load", "path": names, "props": ["items"]},
            {"op": "load", "path": name, "props": ["name", "formula", "scope", "visible"]},
            {"op": "load", "path": tables, "props": ["items"]},
            {"op": "load", "path": table, "props": ["name", "rangeAddress", "columns", "showHeaders", "showTotals"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales"]}, {"m": "getRange"}], "props": ["address", "values"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales"]}, {"m": "getHeaderRowRange"}], "props": ["address", "values"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales"]}, {"m": "getDataBodyRange"}], "props": ["address", "values"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[0]["name"], "Rate", "{out}");
    assert!(r[1]["items"].as_array().is_some_and(|items| items.iter().any(|n| n["name"] == "Rate")), "{out}");
    assert_eq!(r[2], json!({"name": "Rate", "formula": "=Sheet1!$B$2", "scope": "Workbook", "visible": true}));
    assert_eq!(r[3]["items"][0]["name"], "Sales");
    assert_eq!(r[4]["rangeAddress"], "Sheet1!A1:C2");
    assert_eq!(r[4]["columns"], json!([{"name": "Name", "index": 0}, {"name": "Value", "index": 1}, {"name": "Note", "index": 2}]));
    assert_eq!(r[5]["address"], "Sheet1!A1:C2");
    assert_eq!(r[5]["values"][1][0], "Widget");
    assert_eq!(r[6]["address"], "Sheet1!A1:C1");
    assert_eq!(r[6]["values"], json!([["Name", "Value", "Note"]]));
    assert_eq!(r[7]["address"], "Sheet1!A2:C2");
    assert_eq!(r[7]["values"], json!([["Widget", 2.0, "ok"]]));

    // A name's formula and a table's name are writable; the collection sees the new values.
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": name, "prop": "formula", "value": "=Sheet1!$A$1"},
            {"op": "set", "path": table, "prop": "name", "value": "Sales2"},
            {"op": "load", "path": name, "props": ["formula"]},
            {"op": "load", "path": tables, "props": ["items"]},
            {"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales2"]}], "props": ["name"]},
            {"op": "call", "path": name, "method": "delete"},
            {"op": "load", "path": names, "props": ["items"]},
        ]),
    );
    let r = &out["results"];
    assert_eq!(r[2]["formula"], "=Sheet1!$A$1", "{out}");
    assert_eq!(r[3]["items"][0]["name"], "Sales2");
    assert_eq!(r[4]["name"], "Sales2");
    assert!(r[6]["items"].as_array().is_some_and(|items| items.iter().all(|n| n["name"] != "Rate")), "the deleted name is gone");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_read_only_add_in_may_read_names_and_tables_but_not_change_them() {
    let _g = serial();
    let reader = add_addin("aaaaaaaa-0000-4000-8000-00000000000b", "ReadDocument");
    let mut s = session();
    s.execute("range.setValues", json!({"range": "A1:C2", "values": [["Name", "Value", "Note"], ["Widget", 2, "ok"]]})).unwrap();
    s.execute("insert.table", json!({"range": "Sheet1!A1:C2", "name": "Sales", "header": true})).unwrap();
    let names = json!([{"p": "workbook"}, {"p": "names"}]);
    let table = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Sales"]}]);
    let read = sync(
        &mut s,
        &reader,
        json!([
            {"op": "load", "path": names, "props": ["items"]},
            {"op": "load", "path": table, "props": ["name", "columns"]},
        ]),
    );
    assert_eq!(read["results"][1]["name"], "Sales", "{read}");
    let add = sync(&mut s, &reader, json!([{"op": "call", "path": names, "method": "add", "args": ["Rate", "=1"]}]));
    assert_eq!(add["error"]["code"], "AccessDenied");
    let rename = sync(&mut s, &reader, json!([{"op": "set", "path": table, "prop": "name", "value": "Sales2"}]));
    assert_eq!(rename["error"]["code"], "AccessDenied");
    let after = sync(&mut s, &reader, json!([{"op": "load", "path": names, "props": ["items"]}, {"op": "load", "path": table, "props": ["name"]}]));
    assert!(after["results"][0]["items"].as_array().is_some_and(|items| items.iter().all(|n| n["name"] != "Rate")));
    assert_eq!(after["results"][1]["name"], "Sales");
    assert!(gridcraft_plugin::unload(&reader));
}

#[test]
fn a_specific_clear_clears_only_its_mode_and_an_unknown_one_is_refused() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000d", "ReadWriteDocument");
    let mut s = session();
    s.execute("cell.set", json!({"cell": "A1", "input": "keep"})).unwrap();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://gridcraft.example"})).unwrap();
    let a1 = range("Sheet1", "A1");
    let out = sync(&mut s, &id, json!([{"op": "call", "path": a1, "method": "clear", "args": ["Hyperlinks"]}]));
    assert!(out.get("error").is_none(), "{out}");
    let read = sync(&mut s, &id, json!([{"op": "load", "path": a1, "props": ["values"]}]));
    assert_eq!(read["results"][0]["values"], json!([["keep"]]), "Hyperlinks keeps the content: {read}");
    assert!(!s.active().unwrap().wb.active().unwrap().hyperlinks.contains_key(&gridcraft_core::CellRef::new(0, 0)), "the link is gone");
    let bad = sync(&mut s, &id, json!([{"op": "call", "path": a1, "method": "clear", "args": ["Sideways"]}]));
    assert_eq!(bad["error"]["code"], "InvalidArgument", "{bad}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn an_empty_table_has_no_data_body_and_no_totals() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000f", "ReadWriteDocument");
    let mut s = session();
    // A header row and nothing under it: the body is empty, not the header itself.
    s.execute("insert.table", json!({"range": "Sheet1!A1:C1", "name": "Tiny", "header": true})).unwrap();
    let table = |m: &str| {
        json!([
            {"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"p": "tables"}, {"m": "getItem", "a": ["Tiny"]}, {"m": m},
        ])
    };
    let out = sync(&mut s, &id, json!([{"op": "load", "path": table("getDataBodyRange"), "props": ["address"]}]));
    assert_eq!(out["error"]["code"], "ItemNotFound", "{out}");
    assert!(out["error"]["message"].as_str().is_some_and(|m| m.contains("no data rows")), "{out}");
    let out = sync(&mut s, &id, json!([{"op": "load", "path": table("getTotalRowRange"), "props": []}]));
    assert_eq!(out["error"]["code"], "ItemNotFound", "{out}");
    assert!(out["error"]["message"].as_str().is_some_and(|m| m.contains("no totals row")), "{out}");

    // With a data row the body answers, and totals are still absent.
    s.execute("range.setValues", json!({"range": "A2:C2", "values": [["Widget", 2, "ok"]]})).unwrap();
    let body = sync(&mut s, &id, json!([{"op": "load", "path": table("getDataBodyRange"), "props": ["address", "values"]}]));
    assert_eq!(body["results"][0]["address"], "Sheet1!A2:C2", "{body}");
    assert_eq!(body["results"][0]["values"], json!([["Widget", 2.0, "ok"]]));
    // And a totals row is returned only when the table has one.
    s.execute("table.totalRow", json!({"table": "Tiny", "on": true})).unwrap();
    let total = sync(&mut s, &id, json!([{"op": "load", "path": table("getTotalRowRange"), "props": ["address"]}]));
    assert_eq!(total["results"][0]["address"], "Sheet1!A3:C3", "{total}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn range_alignment_and_wrap_are_read_and_written() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000c", "ReadWriteDocument");
    let mut s = session();
    let format =
        json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]}, {"m": "getRange", "a": ["A1:B1"]}, {"p": "format"}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": format, "prop": "horizontalAlignment", "value": "Center"},
            {"op": "set", "path": format, "prop": "verticalAlignment", "value": "Top"},
            {"op": "set", "path": format, "prop": "wrapText", "value": true},
            {"op": "load", "path": format, "props": ["horizontalAlignment", "verticalAlignment", "wrapText"]},
        ]),
    );
    assert_eq!(out["results"][3], json!({"horizontalAlignment": "Center", "verticalAlignment": "Top", "wrapText": true}), "{out}");
    let bad = sync(&mut s, &id, json!([{"op": "set", "path": format, "prop": "horizontalAlignment", "value": "Sideways"}]));
    assert_eq!(bad["error"]["code"], "InvalidArgument");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn editing_a_name_keeps_its_metadata_and_deleting_it_keeps_other_scopes() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000b", "ReadWriteDocument");
    let mut s = session();
    s.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=Sheet1!$B$2", "comment": "source", "hidden": true})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=Sheet1!$A$1", "scope": "Sheet1"})).unwrap();
    let name = json!([{"p": "workbook"}, {"p": "names"}, {"m": "getItem", "a": ["Rate"]}]);
    let out = sync(&mut s, &id, json!([{"op": "set", "path": name, "prop": "formula", "value": "=Sheet1!$A$2"}]));
    assert!(out.get("error").is_none(), "{out}");
    let names = &s.active().unwrap().wb.names;
    let edited = names.iter().find(|n| n.name == "Rate" && n.scope.is_none()).expect("workbook name");
    assert_eq!(edited.formula, "Sheet1!$A$2");
    assert_eq!(edited.comment, "source");
    assert!(edited.hidden, "the add-in's edit keeps the name hidden");

    let out = sync(&mut s, &id, json!([{"op": "call", "path": name, "method": "delete"}]));
    assert!(out.get("error").is_none(), "{out}");
    let names = &s.active().unwrap().wb.names;
    assert!(!names.iter().any(|n| n.name == "Rate" && n.scope.is_none()), "the workbook name is gone");
    assert!(names.iter().any(|n| n.name == "Rate" && n.scope == Some(0)), "the sheet's name stays");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_range_address_cannot_name_another_worksheet() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000c", "ReadWriteDocument");
    let mut s = session();
    s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    let load = |addr: &str| {
        json!([{"op": "load", "path": [
            {"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Sheet1"]},
            {"m": "getRange", "a": [addr]}], "props": ["values"]}])
    };
    let bad = sync(&mut s, &id, load("Sheet2!A1"));
    assert_eq!(bad["error"]["code"], "InvalidArgument", "{bad}");
    let good = sync(&mut s, &id, load("Sheet1!A1"));
    assert!(good.get("error").is_none(), "{good}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_quoted_worksheet_address_round_trips() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000012", "ReadWriteDocument");
    let mut s = session();
    s.execute("home.insertSheet", json!({"name": "Sales Data"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "O'Brien"})).unwrap();
    let path =
        |sheet: &str, addr: &str| json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": [sheet]}, {"m": "getRange", "a": [addr]}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": path("Sales Data", "'Sales Data'!A1"), "prop": "values", "value": "space"},
            {"op": "set", "path": path("O'Brien", "'O''Brien'!B2"), "prop": "values", "value": "apostrophe"},
            {"op": "load", "path": path("Sales Data", "A1"), "props": ["address", "values"]},
            {"op": "load", "path": path("O'Brien", "B2"), "props": ["address", "values"]},
        ]),
    );
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["results"][2]["address"], "'Sales Data'!A1");
    assert_eq!(out["results"][2]["values"], json!([["space"]]));
    assert_eq!(out["results"][3]["address"], "'O''Brien'!B2");
    assert_eq!(out["results"][3]["values"], json!([["apostrophe"]]));
    // Another sheet's quoted name is still refused.
    let bad = sync(&mut s, &id, json!([{"op": "load", "path": path("O'Brien", "'Sales Data'!A1"), "props": ["values"]}]));
    assert_eq!(bad["error"]["code"], "InvalidArgument", "{bad}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn settings_in_a_failed_batch_are_not_committed() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000d", "ReadWriteDocument");
    let mut s = session();
    let save = |theme: &str| json!({"op": "call", "path": [{"p": "settings"}], "method": "save", "args": [{"theme": theme}]});
    let load = json!({"op": "load", "path": [{"p": "settings"}]});
    let ok = sync(&mut s, &id, json!([save("dark"), load.clone()]));
    assert_eq!(ok["results"][1], json!({"theme": "dark"}), "the batch sees its own staged settings");
    let bad = sync(&mut s, &id, json!([save("blue"), {"op": "load", "path": [{"p": "workbook"}, {"m": "noSuchMethod"}]}]));
    assert!(bad.get("error").is_some(), "{bad}");
    let after = sync(&mut s, &id, json!([load]));
    assert_eq!(after["results"][0], json!({"theme": "dark"}), "the failed save was never published");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_huge_scalar_range_is_refused_before_allocation() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000e", "ReadWriteDocument");
    let mut s = session();
    let out = sync(&mut s, &id, json!([{"op": "set", "path": range("Sheet1", "A1:XFD1048576"), "prop": "values", "value": "x".repeat(4096)}]));
    assert!(out.get("error").is_some(), "the expanded payload must be bounded: {out}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn settings_load_reports_the_workbook_without_a_workbook_read() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000f", "ReadWriteDocument");
    let mut s = session();
    let out = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}], "props": ["__craftSettings"]}]));
    assert_eq!(out["results"][0]["workbookId"], json!(s.active().unwrap().uid), "{out}");
    assert_eq!(out["results"][0]["settings"], json!({}), "{out}");
    // A user setting named workbookId stays readable and does not collide with the identity.
    let saved = sync(&mut s, &id, json!([{"op": "call", "path": [{"p": "settings"}], "method": "save", "args": [{"workbookId": "user-value"}]}]));
    assert!(saved.get("error").is_none(), "{saved}");
    let all = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}]}]));
    assert_eq!(all["results"][0], json!({"workbookId": "user-value"}), "{all}");
    let out = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}], "props": ["__craftSettings"]}]));
    assert_eq!(out["results"][0]["workbookId"], json!(s.active().unwrap().uid), "{out}");
    assert_eq!(out["results"][0]["settings"], json!({"workbookId": "user-value"}), "{out}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_settings_save_for_another_workbook_is_refused() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000010", "ReadWriteDocument");
    let mut s = session();
    let other = s.active().unwrap().uid + 1_000;
    let out = sync(
        &mut s,
        &id,
        json!([{"op": "call", "path": [{"p": "settings"}], "method": "save",
            "args": [{"theme": "blue"}, {"workbookId": other}]}]),
    );
    assert_eq!(out["error"]["code"], "GeneralException", "{out}");
    let after = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}]}]));
    assert_eq!(after["results"][0], json!({}), "the other workbook's settings were untouched");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn settings_save_checks_the_workbook_uid_not_its_title() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-000000000011", "ReadWriteDocument");
    let mut s = session();
    let first = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}], "props": ["__craftSettings"]}]));
    let book = first["results"][0]["workbookId"].clone();
    assert_eq!(book, json!(s.active().unwrap().uid), "{first}");
    let save = |theme: &str| {
        json!([{"op": "call", "path": [{"p": "settings"}], "method": "save",
            "args": [{"theme": theme}, {"workbookId": book.clone()}]}])
    };
    let ok = sync(&mut s, &id, save("dark"));
    assert!(ok.get("error").is_none(), "{ok}");
    // A title change (Save As) keeps the workbook's identity, so a later save still matches.
    s.active_mut().unwrap().title = "Renamed.xlsx".into();
    let ok = sync(&mut s, &id, save("light"));
    assert!(ok.get("error").is_none(), "{ok}");
    // A second open workbook with the same display title has its own identity: the settings
    // loaded from the first must not overwrite its store.
    s.new_workbook();
    let title = s.active().unwrap().title.clone();
    s.active_mut().unwrap().title = "Renamed.xlsx".into();
    assert_eq!(s.active().unwrap().display_title(), "Renamed.xlsx");
    let second = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}]}]));
    assert_eq!(second["results"][0], json!({}), "the second workbook starts empty: {second} {title}");
    let refused = sync(&mut s, &id, save("stolen"));
    assert_eq!(refused["error"]["code"], "GeneralException", "{refused}");
    let second = sync(&mut s, &id, json!([{"op": "load", "path": [{"p": "settings"}]}]));
    assert_eq!(second["results"][0], json!({}), "the refused save left the second workbook untouched");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_failed_sync_keeps_the_redo_stack() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000a", "ReadWriteDocument");
    let mut s = session();
    s.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let redo = s.active().unwrap().redo.len();
    assert!(redo > 0, "the undone edit must be available to redo");
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": [[9]]},
            {"op": "set", "path": range("Nowhere", "A1"), "prop": "values", "value": [[9]]},
        ]),
    );
    assert!(out.get("error").is_some(), "{out}");
    assert_eq!(s.active().unwrap().redo.len(), redo, "a rejected batch must not clear Redo");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_sync_reports_the_active_worksheet_each_action_that_uses_it_resolved() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000c", "ReadWriteDocument");
    let mut s = session();
    let active_range = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}, {"m": "getRange", "a": ["A1"]}]);
    let active_sheet = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}]);
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": active_range, "prop": "values", "value": [[1]]},
            {"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": [[2]]},
            {"op": "set", "path": active_sheet, "prop": "name", "value": "Archive"},
            {"op": "set", "path": active_range, "prop": "values", "value": [[3]]},
        ]),
    );
    assert_eq!(out["active"], json!(["Sheet1", null, "Sheet1", "Archive"]), "{out}");
    assert_eq!(out["results"], json!([null, null, null, null]), "{out}");
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_write_only_add_in_can_write_through_the_active_worksheet() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000d", "WriteDocument");
    let mut s = session();
    let active_range = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}, {"m": "getRange", "a": ["A1"]}]);
    let out = sync(&mut s, &id, json!([{"op": "set", "path": active_range, "prop": "values", "value": [[5]]}]));
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["results"], json!([null]));
    assert_eq!(out["active"], json!(["Sheet1"]), "the host reports the resolved active worksheet without a workbook read");
    let cell = s.active().unwrap().wb.sheets[0].value(crate::core::CellRef::new(0, 0));
    assert_eq!(cell, crate::core::Value::Number(5.0));
    assert!(gridcraft_plugin::unload(&id));
}

#[test]
fn a_failed_office_batch_does_not_evict_journal_history() {
    let _g = serial();
    let id = add_addin("aaaaaaaa-0000-4000-8000-00000000000b", "ReadWriteDocument");
    let mut s = session();
    s.journal = (0..crate::JOURNAL_MAX_ENTRIES - 2).map(|i| (format!("older{i}"), json!({}))).collect();
    let first = s.journal[0].0.clone();
    let out = sync(
        &mut s,
        &id,
        json!([
            {"op": "set", "path": range("Sheet1", "A1"), "prop": "values", "value": [[1]]},
            {"op": "set", "path": range("Sheet1", "A2"), "prop": "values", "value": [[2]]},
            {"op": "set", "path": range("Sheet1", "A3"), "prop": "values", "value": [[3]]},
            {"op": "set", "path": range("Sheet1", "A4"), "prop": "values", "value": [[4]]},
            {"op": "set", "path": range("Nowhere", "A1"), "prop": "values", "value": [[9]]},
        ]),
    );
    assert!(out.get("error").is_some(), "{out}");
    assert_eq!(s.journal.len(), crate::JOURNAL_MAX_ENTRIES - 1, "only the outer sync entry is kept");
    assert_eq!(s.journal[0].0, first, "old journal entries survived the rejected batch");
    assert!(gridcraft_plugin::unload(&id));
}
