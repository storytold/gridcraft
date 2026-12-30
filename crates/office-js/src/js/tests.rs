//! The library as an add-in sees it — `Excel.run`, proxies, `context.sync()`, the common API —
//! against GridCraft's real engine, in-process (`office.sync` is the transport). Run with
//! `wasm-bindgen-test-runner` (Node).

use std::cell::{Cell, RefCell};

use gridcraft_engine::Session;
use js_sys::{Array, Function, Object, Promise, Reflect};
use serde_json::{Value as Json, json};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};
use wasm_bindgen_test::wasm_bindgen_test;

use super::{from_js, install_with_transport, to_js};

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static ADDIN: RefCell<String> = const { RefCell::new(String::new()) };
    static EVENTS: RefCell<Vec<Json>> = const { RefCell::new(Vec::new()) };
    static FAIL_SAVE: Cell<bool> = const { Cell::new(false) };
    static FAIL_LOAD: Cell<bool> = const { Cell::new(false) };
}

const MANIFEST: &str = r#"<OfficeApp xmlns="http://schemas.microsoft.com/office/appforoffice/1.1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="TaskPaneApp">
  <Id>bbbbbbbb-0000-4000-8000-000000000001</Id><Version>1.0</Version><ProviderName>Tests</ProviderName><DefaultLocale>en-US</DefaultLocale>
  <DisplayName DefaultValue="Library Test"/><Hosts><Host Name="Workbook"/></Hosts>
  <DefaultSettings><SourceLocation DefaultValue="https://tests.example/pane.html"/></DefaultSettings>
  <Permissions>ReadWriteDocument</Permissions></OfficeApp>"#;

/// A manifest with write-only permission: it may change the workbook but not read it.
const WRITE_MANIFEST: &str = r#"<OfficeApp xmlns="http://schemas.microsoft.com/office/appforoffice/1.1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="TaskPaneApp">
  <Id>bbbbbbbb-0000-4000-8000-000000000002</Id><Version>1.0</Version><ProviderName>Tests</ProviderName><DefaultLocale>en-US</DefaultLocale>
  <DisplayName DefaultValue="Write-only Test"/><Hosts><Host Name="Workbook"/></Hosts>
  <DefaultSettings><SourceLocation DefaultValue="https://tests.example/pane.html"/></DefaultSettings>
  <Permissions>WriteDocument</Permissions></OfficeApp>"#;

/// A fresh workbook, the test add-in loaded, and the library installed with the engine as its host.
fn setup() {
    setup_with(MANIFEST);
}

/// [`setup`] with `manifest`'s add-in as the active task pane.
fn setup_with(manifest: &str) {
    let m = gridcraft_plugin::office::parse_manifest(manifest, "gridcraft").unwrap();
    let id = m.id.clone();
    if gridcraft_plugin::get(&id).is_none() {
        gridcraft_plugin::install(m, std::path::PathBuf::from("/addin")).unwrap();
    }
    ADDIN.with(|a| *a.borrow_mut() = id);
    let mut s = Session::new();
    s.new_workbook();
    SESSION.with(|cell| *cell.borrow_mut() = Some(s));
    FAIL_SAVE.with(|f| f.set(false));
    FAIL_LOAD.with(|f| f.set(false));
    install_with_transport(transport);
}

/// The engine as the host: a request runs as `office.sync`; an event is kept in `EVENTS`.
fn transport(request: String) -> String {
    let req: Json = serde_json::from_str(&request).unwrap_or(Json::Null);
    if req.get("event").is_some() {
        EVENTS.with(|e| e.borrow_mut().push(req));
        return "{}".into();
    }
    if FAIL_SAVE.with(|f| f.replace(false)) {
        let mut out = json!({"error": {"code": "GeneralException", "message": "settings are limited to 2 MB"}});
        out["id"] = req["id"].clone();
        return out.to_string();
    }
    if FAIL_LOAD.with(|f| f.get()) && req["actions"][0]["path"] == json!([{"p": "settings"}]) {
        let mut out = json!({"error": {"code": "GeneralException", "message": "the settings load failed"}});
        out["id"] = req["id"].clone();
        return out.to_string();
    }
    let addin = ADDIN.with(|a| a.borrow().clone());
    let answer = SESSION.with(|cell| {
        let mut guard = cell.borrow_mut();
        let s = guard.as_mut().unwrap();
        s.execute("office.sync", json!({"addin": addin, "actions": req["actions"]}))
    });
    let mut out = answer.unwrap_or_else(|e| json!({"error": {"code": "GeneralException", "message": e.to_string()}}));
    out["id"] = req["id"].clone();
    out.to_string()
}

fn engine(id: &str, params: Json) -> Json {
    SESSION.with(|cell| cell.borrow_mut().as_mut().unwrap().execute(id, params).unwrap())
}

fn global(name: &str) -> JsValue {
    Reflect::get(&js_sys::global(), &name.into()).unwrap()
}

fn g(o: &JsValue, k: &str) -> JsValue {
    Reflect::get(o, &k.into()).unwrap()
}

fn try_get(o: &JsValue, k: &str) -> Result<JsValue, JsValue> {
    Reflect::get(o, &k.into())
}

fn set(o: &JsValue, k: &str, v: Json) {
    assert!(Reflect::set(o, &k.into(), &to_js(&v)).unwrap(), "{k} is settable");
}

fn call(o: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    let f: Function = g(o, name).dyn_into().unwrap_or_else(|_| panic!("{name} is a function"));
    f.apply(o, &args.iter().cloned().collect::<Array>()).unwrap()
}

fn s(v: &str) -> JsValue {
    v.into()
}

fn code(e: &JsValue) -> String {
    g(e, "code").as_string().unwrap_or_default()
}

/// `Excel.run(batch)` with an async Rust batch; resolves with what the batch returns.
async fn excel_run<F>(batch: impl FnOnce(JsValue) -> F + 'static) -> Result<JsValue, JsValue>
where
    F: std::future::Future<Output = Result<JsValue, JsValue>> + 'static,
{
    let batch = Closure::once_into_js(move |ctx: JsValue| -> Promise { future_to_promise(batch(ctx)) });
    let run = g(&global("Excel"), "run");
    let p: Promise = run.dyn_into::<Function>().unwrap().call1(&JsValue::UNDEFINED, &batch).unwrap().dyn_into().unwrap();
    JsFuture::from(p).await
}

async fn sync(ctx: &JsValue) -> Result<JsValue, JsValue> {
    JsFuture::from(call(ctx, "sync", &[]).dyn_into::<Promise>().unwrap()).await
}

fn range(ctx: &JsValue, sheet: &str, addr: &str) -> JsValue {
    let sheets = g(&g(ctx, "workbook"), "worksheets");
    call(&call(&sheets, "getItem", &[s(sheet)]), "getRange", &[s(addr)])
}

#[wasm_bindgen_test]
async fn excel_run_writes_and_reads_back_after_sync() {
    setup();
    let out = excel_run(|ctx| async move {
        let r = range(&ctx, "Sheet1", "A1:B2");
        set(&r, "values", json!([[1, 2], [3, "=A1+B1"]]));
        set(&g(&g(&r, "format"), "font"), "bold", json!(true));
        call(&r, "load", &[s("values, address, formulas")]);
        // Not loaded until the sync: reading it throws PropertyNotLoaded.
        let early = try_get(&r, "address").unwrap_err();
        assert_eq!(code(&early), "PropertyNotLoaded");
        assert_eq!(from_js(&g(&r, "values"))[0][1], json!(2), "a value just set is known at once");
        sync(&ctx).await?;
        let font = g(&g(&r, "format"), "font");
        call(&font, "load", &[s("bold")]);
        sync(&ctx).await?;
        Ok(to_js(&json!({"values": from_js(&g(&r, "values")), "address": from_js(&g(&r, "address")), "formulas": from_js(&g(&r, "formulas")), "bold": from_js(&g(&font, "bold"))})))
    })
    .await
    .unwrap();
    let out = from_js(&out);
    assert_eq!(out["values"], json!([[1, 2], [3, 3]]), "numbers come back as JavaScript numbers");
    assert_eq!(out["address"], "Sheet1!A1:B2");
    assert_eq!(out["formulas"][1][1], "=A1+B1");
    assert_eq!(out["bold"], true);
    // One undo step took it all.
    engine("edit.undo", json!({}));
    assert_eq!(engine("sheet.read", json!({"range": "A1:B2"}))["values"], json!([[null, null], [null, null]]));
}

#[wasm_bindgen_test]
async fn names_tables_and_alignment_are_office_objects() {
    setup();
    engine("range.setValues", json!({"range": "A1:C2", "values": [["Name", "Value", "Note"], ["Widget", 2, "ok"]]}));
    engine("insert.table", json!({"range": "Sheet1!A1:C2", "name": "Sales", "header": true}));
    let out = excel_run(|ctx| async move {
        let book = g(&ctx, "workbook");
        let names = g(&book, "names");
        let rate = call(&names, "add", &[s("Rate"), s("=Sheet1!$B$2")]);
        call(&rate, "load", &[s("name,formula,scope")]);
        let sheet = call(&g(&book, "worksheets"), "getItem", &[s("Sheet1")]);
        let tables = g(&sheet, "tables");
        let table = call(&tables, "getItem", &[s("Sales")]);
        call(&table, "load", &[s("name,rangeAddress,columns")]);
        let header = call(&table, "getHeaderRowRange", &[]);
        call(&header, "load", &[s("values")]);
        let format = g(&call(&sheet, "getRange", &[s("A1")]), "format");
        set(&format, "horizontalAlignment", json!("Center"));
        set(&format, "wrapText", json!(true));
        call(&format, "load", &[s("horizontalAlignment,wrapText")]);
        sync(&ctx).await?;
        let columns = g(&g(&table, "columns"), "items").dyn_into::<Array>()?;
        let columns: Vec<String> = columns.iter().map(|c| g(&c, "name").as_string().unwrap_or_default()).collect();
        Ok(to_js(&json!({
            "name": from_js(&g(&rate, "name")),
            "formula": from_js(&g(&rate, "formula")),
            "scope": from_js(&g(&rate, "scope")),
            "table": from_js(&g(&table, "name")),
            "range": from_js(&g(&table, "rangeAddress")),
            "columns": columns,
            "header": from_js(&g(&header, "values")),
            "alignment": from_js(&g(&format, "horizontalAlignment")),
            "wrap": from_js(&g(&format, "wrapText")),
        })))
    })
    .await
    .unwrap();
    let out = from_js(&out);
    assert_eq!(out["name"], "Rate");
    assert_eq!(out["formula"], "=Sheet1!$B$2");
    assert_eq!(out["scope"], "Workbook");
    assert_eq!(out["table"], "Sales");
    assert_eq!(out["range"], "Sheet1!A1:C2");
    assert_eq!(out["columns"], json!(["Name", "Value", "Note"]));
    assert_eq!(out["header"], json!([["Name", "Value", "Note"]]));
    assert_eq!(out["alignment"], "Center");
    assert_eq!(out["wrap"], true);
}

#[wasm_bindgen_test]
async fn a_failing_sync_rejects_with_the_code() {
    setup();
    let e = excel_run(|ctx| async move {
        set(&range(&ctx, "Nowhere", "A1"), "values", json!(1));
        sync(&ctx).await
    })
    .await
    .unwrap_err();
    assert_eq!(code(&e), "ItemNotFound");
    assert_eq!(g(&e, "name").as_string().as_deref(), Some("RichApi.Error"));
    assert!(e.is_instance_of::<js_sys::Error>(), "OfficeExtension.Error is an Error");
    // Excel.run without a sync still sends what was queued.
    excel_run(|ctx| async move {
        set(&range(&ctx, "Sheet1", "C3"), "values", json!("queued"));
        Ok(JsValue::UNDEFINED)
    })
    .await
    .unwrap();
    assert_eq!(engine("sheet.read", json!({"range": "C3"}))["values"], json!([["queued"]]));
}

#[wasm_bindgen_test]
async fn a_write_only_add_in_writes_through_the_active_worksheet() {
    setup_with(WRITE_MANIFEST);
    excel_run(|ctx| async move {
        let sheets = g(&g(&ctx, "workbook"), "worksheets");
        let active = call(&sheets, "getActiveWorksheet", &[]);
        let range = call(&active, "getRange", &[s("A1")]);
        set(&range, "values", json!([["written"]]));
        sync(&ctx).await?;
        assert_eq!(from_js(&g(&range, "values")), json!([["written"]]), "the retained proxy reads its assigned value");
        Ok(JsValue::UNDEFINED)
    })
    .await
    .unwrap();
    assert_eq!(engine("sheet.read", json!({"range": "A1"}))["values"], json!([["written"]]));
}

#[wasm_bindgen_test]
async fn worksheets_are_added_listed_and_written() {
    setup();
    let names = excel_run(|ctx| async move {
        let sheets = g(&g(&ctx, "workbook"), "worksheets");
        let prices = call(&sheets, "add", &[s("Prices")]);
        set(&call(&prices, "getRange", &[s("B2")]), "values", json!([["here"]]));
        call(&prices, "activate", &[]);
        call(&sheets, "load", &[s("items/name")]);
        sync(&ctx).await?;
        let items: Array = g(&sheets, "items").dyn_into()?;
        let names: Vec<String> = items.iter().map(|w| g(&w, "name").as_string().unwrap_or_default()).collect();
        let active = call(&sheets, "getActiveWorksheet", &[]);
        call(&active, "load", &[s("name")]);
        sync(&ctx).await?;
        Ok(to_js(&json!({"names": names, "active": from_js(&g(&active, "name"))})))
    })
    .await
    .unwrap();
    let out = from_js(&names);
    assert_eq!(out["names"], json!(["Sheet1", "Prices"]));
    assert_eq!(out["active"], "Prices");
    assert_eq!(engine("sheet.read", json!({"range": "Prices!B2"}))["values"], json!([["here"]]));
}

/// Calls `Office.context.document.<name>(first, callback)` and waits for the callback's result.
async fn document_async(name: &str, first: JsValue) -> JsValue {
    let doc = g(&g(&global("Office"), "context"), "document");
    let name = name.to_string();
    let p = Promise::new(&mut |resolve, _| {
        let _ = call(&doc, &name, &[first.clone(), resolve.into()]);
    });
    JsFuture::from(p).await.unwrap()
}

#[wasm_bindgen_test]
async fn the_common_api_reads_and_writes_the_selection() {
    setup();
    engine("range.setValues", json!({"range": "A1", "values": [["a", 1], ["b", 2]]}));
    engine("selection.set", json!({"range": "A1:B2"}));
    let text = document_async("getSelectedDataAsync", s("text")).await;
    assert_eq!(g(&text, "status").as_string().as_deref(), Some("succeeded"));
    assert_eq!(g(&text, "value").as_string().as_deref(), Some("a\t1\nb\t2"));
    let matrix = document_async("getSelectedDataAsync", s("matrix")).await;
    assert_eq!(from_js(&g(&matrix, "value")), json!([["a", 1], ["b", 2]]));
    engine("selection.set", json!({"range": "D4"}));
    let set_r = document_async("setSelectedDataAsync", to_js(&json!([["x", "y"]]))).await;
    assert_eq!(g(&set_r, "status").as_string().as_deref(), Some("succeeded"));
    assert_eq!(engine("sheet.read", json!({"range": "D4:E4"}))["values"], json!([["x", "y"]]));
    let html = document_async("getSelectedDataAsync", s("html")).await;
    assert_eq!(g(&html, "status").as_string().as_deref(), Some("failed"));
    assert_eq!(g(&g(&html, "error"), "code").as_string().as_deref(), Some("NotImplemented"));
}

#[wasm_bindgen_test]
async fn settings_save_and_come_back_and_requirements_answer() {
    setup();
    let office = global("Office");
    let info = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    assert_eq!(g(&info, "host").as_string().as_deref(), Some("Excel"));
    let settings = g(&g(&g(&office, "context"), "document"), "settings");
    call(&settings, "set", &[s("theme"), s("dark")]);
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"));
    let saved = document_async_on(&settings, "saveAsync").await;
    assert_eq!(g(&saved, "status").as_string().as_deref(), Some("succeeded"));
    // Installed again (the pane reloaded), the settings come back from the host.
    install_with_transport_again();
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"));
    assert!(call(&settings, "get", &[s("missing")]).is_null());
    let req = g(&g(&office, "context"), "requirements");
    assert_eq!(call(&req, "isSetSupported", &[s("ExcelApi"), s("1.4")]).as_bool(), Some(true));
    assert_eq!(call(&req, "isSetSupported", &[s("ExcelApi"), s("1.9")]).as_bool(), Some(false));
    assert_eq!(call(&req, "isSetSupported", &[s("WordApi"), s("1.1")]).as_bool(), Some(false));
    // The globals can't be replaced by a later script (Microsoft's office.js, say).
    let _ = Reflect::set(&js_sys::global(), &"Office".into(), &JsValue::from(1));
    assert!(global("Office").is_object());
}

fn document_async_start(o: &JsValue, name: &str) -> Promise {
    let o = o.clone();
    let name = name.to_string();
    Promise::new(&mut |resolve, _| {
        let _ = call(&o, &name, &[resolve.into()]);
    })
}

async fn document_async_on(o: &JsValue, name: &str) -> JsValue {
    JsFuture::from(document_async_start(o, name)).await.unwrap()
}

#[wasm_bindgen_test]
async fn a_setter_reads_its_object_once() {
    setup();
    let reads = std::rc::Rc::new(Cell::new(0u32));
    let reads_in = reads.clone();
    let outcome = excel_run(|ctx| async move {
        let r = range(&ctx, "Sheet1", "A1");
        // A getter returning a different object on a later read would reject the whole set
        // after `values` was queued: the one read already sees the invalid nested key.
        let getter = Closure::<dyn Fn() -> JsValue>::new(move || {
            reads_in.set(reads_in.get() + 1);
            to_js(&json!({"typo": true}))
        });
        let props = Object::new();
        let _ = Reflect::set(&props, &"values".into(), &to_js(&json!([[9]])));
        let desc = Object::new();
        let _ = Reflect::set(&desc, &"get".into(), &getter.into_js_value());
        let _ = Reflect::set(&desc, &"enumerable".into(), &true.into());
        let _ = Reflect::define_property(&props, &"format".into(), &desc);
        let set: Function = g(&r, "set").dyn_into().unwrap();
        let err = set.call1(&r, &props).unwrap_err();
        assert_eq!(code(&err), "InvalidArgument");
        Ok(JsValue::UNDEFINED)
    })
    .await
    .unwrap();
    let _ = outcome;
    assert_eq!(reads.get(), 1, "the input object is read exactly once");
    assert_eq!(engine("sheet.read", json!({"range": "A1"}))["values"], json!([[null]]), "the rejected setter queued nothing");
}

#[wasm_bindgen_test]
async fn a_valid_setter_reads_the_input_once_and_writes() {
    setup();
    let reads = std::rc::Rc::new(Cell::new(0u32));
    let reads_in = reads.clone();
    excel_run(|ctx| async move {
        let r = range(&ctx, "Sheet1", "A1");
        let getter = Closure::<dyn Fn() -> JsValue>::new(move || {
            reads_in.set(reads_in.get() + 1);
            to_js(&json!({}))
        });
        let props = Object::new();
        let _ = Reflect::set(&props, &"values".into(), &to_js(&json!([[9]])));
        let desc = Object::new();
        let _ = Reflect::set(&desc, &"get".into(), &getter.into_js_value());
        let _ = Reflect::set(&desc, &"enumerable".into(), &true.into());
        let _ = Reflect::define_property(&props, &"format".into(), &desc);
        let set: Function = g(&r, "set").dyn_into().unwrap();
        set.call1(&r, &props).unwrap();
        sync(&ctx).await?;
        Ok(JsValue::UNDEFINED)
    })
    .await
    .unwrap();
    assert_eq!(reads.get(), 1, "the input object is read exactly once");
    assert_eq!(engine("sheet.read", json!({"range": "A1"}))["values"], json!([[9]]));
}

#[wasm_bindgen_test]
async fn settings_saves_are_serialized_and_acknowledged() {
    setup();
    let office = global("Office");
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    let settings = g(&g(&g(&office, "context"), "document"), "settings");
    call(&settings, "set", &[s("a"), s("1")]);
    let first = document_async_start(&settings, "saveAsync");
    call(&settings, "set", &[s("b"), s("2")]);
    let second = document_async_start(&settings, "saveAsync");
    let r1 = JsFuture::from(first).await.unwrap();
    let r2 = JsFuture::from(second).await.unwrap();
    assert_eq!(g(&r1, "status").as_string().as_deref(), Some("succeeded"));
    assert_eq!(g(&r2, "status").as_string().as_deref(), Some("succeeded"));
    assert_eq!(call(&settings, "get", &[s("a")]).as_string().as_deref(), Some("1"), "the acknowledged snapshot stays readable");
    assert_eq!(call(&settings, "get", &[s("b")]).as_string().as_deref(), Some("2"));
    // Both values reached the host: the second save built on the first one's snapshot.
    install_with_transport_again();
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    assert_eq!(call(&settings, "get", &[s("a")]).as_string().as_deref(), Some("1"));
    assert_eq!(call(&settings, "get", &[s("b")]).as_string().as_deref(), Some("2"));
}

#[wasm_bindgen_test]
async fn settings_get_keeps_inflight_edits_and_removals_visible() {
    setup();
    // Newer local edits win over the save in flight, which wins over the acknowledged snapshot.
    super::SETTINGS.with(|s| {
        let mut m = s.borrow_mut();
        m.insert("theme".into(), json!("light"));
        m.insert("zoom".into(), json!(1));
    });
    super::SETTINGS_INFLIGHT.with(|f| {
        let mut m = f.borrow_mut();
        m.insert("theme".into(), Some(json!("dark")));
        m.insert("zoom".into(), None);
    });
    super::SETTINGS_PENDING.with(|p| {
        p.borrow_mut().insert("zoom".into(), Some(json!(2)));
    });
    let settings: JsValue = super::settings().into();
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"), "the in-flight edit is visible");
    assert_eq!(call(&settings, "get", &[s("zoom")]).as_f64(), Some(2.0), "a newer edit wins over the in-flight value");
    super::SETTINGS_PENDING.with(|p| {
        p.borrow_mut().clear();
    });
    assert!(call(&settings, "get", &[s("zoom")]).is_null(), "an in-flight removal hides the snapshot value");
    super::SETTINGS_INFLIGHT.with(|f| f.borrow_mut().clear());
    super::SETTINGS.with(|s| s.borrow_mut().clear());
}

#[wasm_bindgen_test]
async fn a_save_without_a_loaded_settings_snapshot_is_rejected() {
    setup();
    FAIL_LOAD.with(|f| f.set(true));
    install_with_transport_again();
    let office = global("Office");
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    let settings = g(&g(&g(&office, "context"), "document"), "settings");
    call(&settings, "set", &[s("zoom"), s("2")]);
    let r = document_async_on(&settings, "saveAsync").await;
    assert_eq!(g(&r, "status").as_string().as_deref(), Some("failed"));
    assert_eq!(g(&g(&r, "error"), "code").as_string().as_deref(), Some("GeneralException"));
    assert_eq!(call(&settings, "get", &[s("zoom")]).as_string().as_deref(), Some("2"), "the rejected save keeps the pending edit");
    FAIL_LOAD.with(|f| f.set(false));
}

#[wasm_bindgen_test]
async fn a_failed_settings_save_keeps_pending_edits() {
    setup();
    let office = global("Office");
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    let settings = g(&g(&g(&office, "context"), "document"), "settings");
    call(&settings, "set", &[s("theme"), s("dark")]);
    FAIL_SAVE.with(|f| f.set(true));
    let r = document_async_on(&settings, "saveAsync").await;
    assert_eq!(g(&r, "status").as_string().as_deref(), Some("failed"));
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"), "the failed edit is still pending");
    let r = document_async_on(&settings, "saveAsync").await;
    assert_eq!(g(&r, "status").as_string().as_deref(), Some("succeeded"));
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"));
    install_with_transport_again();
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    assert_eq!(call(&settings, "get", &[s("theme")]).as_string().as_deref(), Some("dark"));
}

/// Reinstalls over the same session (the settings stay in the host).
fn install_with_transport_again() {
    install_with_transport(transport);
}

/// Waits for the library's queued work (callbacks it calls "later").
async fn tick() {
    for _ in 0..5 {
        let _ = JsFuture::from(Promise::resolve(&JsValue::UNDEFINED)).await;
    }
}

/// `Promise` resolved by a JavaScript function the page would pass (here a Rust closure that
/// records its argument).
fn recorder() -> (Function, Promise) {
    let slot: std::rc::Rc<RefCell<Option<Function>>> = Default::default();
    let p = {
        let slot = slot.clone();
        Promise::new(&mut |resolve, _| *slot.borrow_mut() = Some(resolve))
    };
    let f = Closure::<dyn Fn(JsValue)>::new(move |v: JsValue| {
        if let Some(r) = slot.borrow().as_ref() {
            let _ = r.call1(&JsValue::UNDEFINED, &v);
        }
    });
    (f.into_js_value().dyn_into().unwrap(), p)
}

#[wasm_bindgen_test]
async fn the_common_api_has_its_enums_host_and_harmless_unsupported_calls() {
    setup();
    let office = global("Office");
    assert_eq!(g(&g(&office, "context"), "host").as_string().as_deref(), Some("Excel"));
    let e = |name: &str, k: &str| g(&g(&office, name), k).as_string().unwrap_or_default();
    assert_eq!(e("EventType", "DocumentSelectionChanged"), "documentSelectionChanged");
    assert_eq!(e("Index", "First"), "first");
    assert_eq!(e("GoToType", "Index"), "index");
    assert_eq!(e("HostType", "OneNote"), "OneNote");
    assert_eq!(e("CoercionType", "SlideRange"), "slideRange");
    assert_eq!(e("StartupBehavior", "load"), "Load");
    assert_eq!(e("BindingType", "Table"), "table");
    // Members can't be swapped by a later script.
    let _ = Reflect::set(&office, &"onReady".into(), &JsValue::from(1));
    assert!(g(&office, "onReady").is_function());
    // `new Excel.RequestContext()` is a context like Excel.run's.
    let ctor: Function = g(&global("Excel"), "RequestContext").dyn_into().unwrap();
    let ctx = Reflect::construct(&ctor, &Array::new()).unwrap();
    set(&range(&ctx, "Sheet1", "A1"), "values", json!("made"));
    sync(&ctx).await.unwrap();
    assert_eq!(engine("sheet.read", json!({"range": "A1"}))["values"], json!([["made"]]));
    // Promise-based methods GridCraft lacks reject; *Async ones answer NotSupported.
    let shown = JsFuture::from(call(&g(&office, "addin"), "showAsTaskpane", &[]).dyn_into::<Promise>().unwrap()).await.unwrap_err();
    assert_eq!(code(&shown), "NotImplemented");
    let doc = g(&g(&office, "context"), "document");
    let (cb, p) = recorder();
    call(&doc, "goToByIdAsync", &[s("Sheet1!A1"), s("namedItem"), cb.into()]);
    let r = JsFuture::from(p).await.unwrap();
    assert_eq!(g(&r, "status").as_string().as_deref(), Some("failed"));
    assert_eq!(g(&g(&r, "error"), "code").as_string().as_deref(), Some("NotSupported"));
    let (cb, p) = recorder();
    let (handler, fired) = recorder();
    call(&doc, "addHandlerAsync", &[s("bindingDataChanged"), handler.clone().into(), cb.into()]);
    assert_eq!(g(&g(&JsFuture::from(p).await.unwrap(), "error"), "code").as_string().as_deref(), Some("NotSupported"));
    // DocumentSelectionChanged is delivered.
    let (cb, p) = recorder();
    call(&doc, "addHandlerAsync", &[s("documentSelectionChanged"), handler.into(), cb.into()]);
    assert_eq!(g(&JsFuture::from(p).await.unwrap(), "status").as_string().as_deref(), Some("succeeded"));
    call(&js_sys::global().into(), "__craftOfficeEvent", &[s(r#"{"type":"documentSelectionChanged"}"#)]);
    let ev = JsFuture::from(fired).await.unwrap();
    assert_eq!(g(&ev, "type").as_string().as_deref(), Some("documentSelectionChanged"));
    let (cb, p) = recorder();
    call(&doc, "removeHandlerAsync", &[s("documentSelectionChanged"), cb.into()]);
    assert_eq!(g(&JsFuture::from(p).await.unwrap(), "status").as_string().as_deref(), Some("succeeded"));
}

#[wasm_bindgen_test]
async fn set_takes_many_properties_and_add_needs_no_name() {
    setup();
    let out = excel_run(|ctx| async move {
        let sheets = g(&g(&ctx, "workbook"), "worksheets");
        let added = call(&sheets, "add", &[]);
        let a1 = call(&added, "getRange", &[s("A1")]);
        call(&a1, "set", &[to_js(&json!({"values": [["x"]], "format": {"fill": {"color": "yellow"}, "font": {"bold": true, "color": "Navy"}}}))]);
        let bad = Reflect::get(&a1, &"set".into()).unwrap().dyn_into::<Function>().unwrap().call1(&a1, &to_js(&json!({"nope": 1})));
        assert_eq!(code(&bad.unwrap_err()), "InvalidArgument");
        call(&added, "load", &[s("name, position")]);
        let fill = g(&g(&a1, "format"), "fill");
        call(&fill, "load", &[]);
        sync(&ctx).await?;
        Ok(to_js(&json!({"name": from_js(&g(&added, "name")), "position": from_js(&g(&added, "position")), "fill": from_js(&g(&fill, "color"))})))
    })
    .await
    .unwrap();
    let out = from_js(&out);
    assert_eq!(out["name"], "Sheet2");
    assert_eq!(out["position"], 1);
    assert_eq!(out["fill"], "#FFFF00");
    assert_eq!(engine("sheet.read", json!({"range": "Sheet2!A1"}))["values"], json!([["x"]]));
}

#[wasm_bindgen_test]
async fn function_commands_get_their_event_and_report_completed() {
    setup();
    EVENTS.with(|e| e.borrow_mut().clear());
    let office = global("Office");
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    assert!(EVENTS.with(|e| e.borrow().iter().any(|v| v["event"] == "ready")), "the host hears the library is ready");
    // Associated: called with event.source.id; completed() tells the host.
    let (seen, called) = recorder();
    let f = Closure::<dyn Fn(JsValue)>::new(move |event: JsValue| {
        let _ = seen.call1(&JsValue::UNDEFINED, &g(&g(&event, "source"), "id"));
        let _ = call(&event, "completed", &[]);
        let _ = call(&event, "completed", &[]);
    });
    call(&g(&office, "actions"), "associate", &[s("writeValue"), f.into_js_value()]);
    let run = |json: Json| call(&js_sys::global().into(), "__craftOfficeRunFunction", &[s(&json.to_string())]);
    run(json!({"call": 7, "name": "writeValue", "control": "Tests.Button"}));
    assert_eq!(JsFuture::from(called).await.unwrap().as_string().as_deref(), Some("Tests.Button"));
    tick().await;
    let done: Vec<Json> = EVENTS.with(|e| e.borrow().iter().filter(|v| v["event"] == "functionDone").cloned().collect());
    assert_eq!(done, vec![json!({"event": "functionDone", "call": 7})], "once, without an error");
    // A global function (function files without associate) is found too; one that is missing or
    // throws reports an error.
    let (seen, called) = recorder();
    let legacy = Closure::<dyn Fn(JsValue)>::new(move |event: JsValue| {
        let _ = seen.call1(&JsValue::UNDEFINED, &event);
        let _ = call(&event, "completed", &[]);
    });
    assert!(Reflect::set(&js_sys::global(), &"legacyCommand".into(), &legacy.into_js_value()).unwrap());
    run(json!({"call": 8, "name": "legacyCommand", "control": "Tests.Legacy"}));
    JsFuture::from(called).await.unwrap();
    run(json!({"call": 9, "name": "missing", "control": "Tests.Missing"}));
    tick().await;
    let done: Vec<Json> = EVENTS.with(|e| e.borrow().iter().filter(|v| v["event"] == "functionDone").cloned().collect());
    assert_eq!(done[1], json!({"event": "functionDone", "call": 8}));
    assert_eq!(done[2]["call"], 9);
    assert!(done[2]["error"].as_str().unwrap_or_default().contains("missing"), "{done:?}");
}

#[wasm_bindgen_test]
async fn initialize_assigned_after_ready_is_still_called() {
    setup();
    let office = global("Office");
    let _ = JsFuture::from(call(&office, "onReady", &[]).dyn_into::<Promise>().unwrap()).await.unwrap();
    let (init, called) = recorder();
    assert!(Reflect::set(&office, &"initialize".into(), &init.clone().into()).unwrap());
    assert_eq!(JsFuture::from(called).await.unwrap().as_string().as_deref(), Some("inserted"));
    assert!(Object::is(&g(&office, "initialize"), &init));
    assert!(Reflect::set(&office, &"initialize".into(), &JsValue::UNDEFINED).unwrap());
}
