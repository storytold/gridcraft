//! Macros through a macro add-in (protocol 1.1): the add-in reads and writes the workbook while a
//! macro runs (`host/sync`), keeps its code in the workbook's `vbaProject.bin`, and a run is one
//! undo step. The add-in is this test binary started again with `--serve-macros` (no libtest
//! harness, so standard output is the protocol's alone).

use std::io::{BufRead, Write};

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use serde_json::{Value as Json, json};

const PLUGIN: &str = "org.gridcraft.test-macros";
const PLUGIN2: &str = "org.gridcraft.test-macros-2";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list") {
        // nextest lists a custom harness's tests from `--list --format terse`: one `<name>: test`.
        if !args.iter().any(|a| a == "--ignored") {
            println!("macros: test");
        }
        return;
    }
    if args.iter().any(|a| a == "--serve-macros") {
        serve();
        return;
    }
    if args.iter().any(|a| a == "--ignored") {
        // This suite has no ignored cases; an ignored-only run must not execute it.
        return;
    }
    let tests: [(&str, fn()); 9] = [
        ("macros_run_as_one_undo_step_and_call_the_host", macros_run_as_one_undo_step_and_call_the_host),
        ("a_failing_macro_changes_nothing", a_failing_macro_changes_nothing),
        ("macro_security_gates_running", macro_security_gates_running),
        ("modules_live_in_the_workbooks_vba_project", modules_live_in_the_workbooks_vba_project),
        ("ribbon_buttons_run_their_macro_and_are_saved", ribbon_buttons_run_their_macro_and_are_saved),
        ("ribbon_buttons_keep_their_add_in_plugin", ribbon_buttons_keep_their_add_in_plugin),
        ("a_recording_saved_in_another_workbook_names_that_workbook", a_recording_saved_in_another_workbook_names_that_workbook),
        ("a_default_stop_checks_the_recording_workbook", a_default_stop_checks_the_recording_workbook),
        ("a_failed_macro_rolls_back_host_sync_settings", a_failed_macro_rolls_back_host_sync_settings),
    ];
    for (name, t) in tests {
        t();
        println!("test {name} ... ok");
    }
}

/// The add-in: `Fill` writes B1 = A1 * 2 (reading A1 through the host) and says so; `Broken`
/// writes then fails; modules are the vbaProject's bytes taken as UTF-8 text.
fn serve() {
    let second = std::env::args().any(|a| a == "--second");
    let mut second_saved: Option<String> = None;
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = std::io::stdout();
    let mut next = 0u32;
    // Sends a host request and waits for its answer.
    let mut host = |out: &mut std::io::Stdout, lines: &mut std::io::Lines<std::io::StdinLock<'_>>, method: &str, params: Json| -> Json {
        next += 1;
        let id = format!("h{next}");
        writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        out.flush().unwrap();
        for line in lines.by_ref() {
            let msg: Json = serde_json::from_str(&line.unwrap()).unwrap();
            if msg["id"] == json!(id) {
                return msg;
            }
        }
        Json::Null
    };
    let a1 = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}, {"m": "getRange", "a": ["A1"]}]);
    let b1 = json!([{"p": "workbook"}, {"p": "worksheets"}, {"m": "getActiveWorksheet"}, {"m": "getRange", "a": ["B1"]}]);
    while let Some(Ok(line)) = lines.next() {
        let Ok(msg) = serde_json::from_str::<Json>(&line) else { continue };
        let Some(id) = msg.get("id").cloned() else { break };
        let p = msg["params"].clone();
        let answer = match msg["method"].as_str() {
            Some("macros/list") if second => {
                json!({"result": {"macros": [{"name": "Module1.Other", "module": "Module1", "procedure": "Other"}]}})
            }
            Some("macros/run") if second && p["name"] == "Module1.Other" => {
                host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "set", "path": b1, "prop": "values", "value": "second"}]}));
                json!({"result": {}})
            }
            Some("macros/modules") if second => {
                let source = second_saved.clone().unwrap_or_else(|| "Sub Other()\r\nEnd Sub".to_string());
                json!({"result": {"modules": [{"name": "Module1", "kind": "standard", "source": source}]}})
            }
            Some("macros/saveModule") if second => {
                second_saved = Some(p["source"].as_str().unwrap_or("").to_string());
                json!({"result": {}})
            }
            Some("macros/list") => {
                json!({"result": {"macros": [{"name": "Module1.Fill", "module": "Module1", "procedure": "Fill"}, {"name": "Module1.Broken", "module": "Module1", "procedure": "Broken"}, {"name": "Module1.SettingsRead", "module": "Module1", "procedure": "SettingsRead"}, {"name": "Module1.SettingsBreak", "module": "Module1", "procedure": "SettingsBreak"}]}})
            }
            Some("macros/run") if p["name"] == "Module1.SettingsBreak" => {
                host(
                    &mut out,
                    &mut lines,
                    "host/sync",
                    json!({"actions": [{"op": "call", "path": [{"p": "settings"}], "method": "save", "args": [{"theme": "dark"}]}]}),
                );
                json!({"error": {"code": 1, "message": "boom"}})
            }
            Some("macros/run") if p["name"] == "Module1.SettingsRead" => {
                let r = host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "load", "path": [{"p": "settings"}]}]}));
                let theme = r["result"]["results"][0]["theme"].as_str().unwrap_or("(none)").to_string();
                host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "set", "path": b1, "prop": "values", "value": theme}]}));
                json!({"result": {}})
            }
            Some("macros/run") if p["name"] == "Module1.Fill" || p["name"] == "Fill" => {
                let r = host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "load", "path": a1, "props": ["values"]}]}));
                let x = r["result"]["results"][0]["values"][0][0].as_f64().unwrap_or(0.0);
                host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "set", "path": b1, "prop": "values", "value": x * 2.0}]}));
                host(&mut out, &mut lines, "host/message", json!({"text": format!("doubled {x}")}));
                json!({"result": {}})
            }
            // A ribbon button's callback: writes which button called it.
            Some("macros/run") if p["name"] == "Module1.Pressed" => {
                let text = format!("{}/{}", p["control"]["id"].as_str().unwrap_or("none"), p["control"]["tag"].as_str().unwrap_or(""));
                host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "set", "path": b1, "prop": "values", "value": text}]}));
                json!({"result": {}})
            }
            Some("macros/run") if p["name"] == "Module1.Broken" => {
                host(&mut out, &mut lines, "host/sync", json!({"actions": [{"op": "set", "path": b1, "prop": "values", "value": 99}]}));
                let bad = host(
                    &mut out,
                    &mut lines,
                    "host/sync",
                    json!({"actions": [{"op": "load", "path": [{"p": "workbook"}, {"p": "worksheets"}, {"m": "getItem", "a": ["Nope"]}], "props": ["name"]}]}),
                );
                json!({"error": {"code": 1, "message": format!("Run-time error '9': Subscript out of range ({})", bad["error"]["data"]["code"].as_str().unwrap_or(""))}})
            }
            Some("macros/modules") => {
                let r = host(&mut out, &mut lines, "host/vbaProject/get", json!({}));
                let text = r["result"]["base64"]
                    .as_str()
                    .map(|b| String::from_utf8(gridcraft_engine::io::base64_decode(b).unwrap()).unwrap())
                    .unwrap_or_default();
                json!({"result": {"modules": if text.is_empty() { json!([]) } else { json!([{"name": "Module1", "kind": "standard", "source": text}]) }}})
            }
            Some("macros/saveModule") => {
                let b64 = gridcraft_engine::io::base64_encode(p["source"].as_str().unwrap_or("").as_bytes());
                host(&mut out, &mut lines, "host/vbaProject/set", json!({"base64": b64}));
                json!({"result": {}})
            }
            Some("macros/record") => {
                json!({"result": {"source": format!("Sub Macro1()\r\n' {} steps\r\nEnd Sub", p["steps"].as_array().map(Vec::len).unwrap_or(0))}})
            }
            _ => json!({"result": {}}),
        };
        let mut reply = json!({"jsonrpc": "2.0", "id": id});
        if let (Some(r), Json::Object(a)) = (reply.as_object_mut(), answer) {
            r.extend(a);
        }
        if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}

/// A temporary directory removed on drop (including during unwinding).
struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new(prefix: &str, tag: &str) -> TempDir {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!("{prefix}-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}
impl std::ops::Deref for TempDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A session whose plugin directories stay alive until the fixture drops (after the test's
/// plugin unloads).
struct Fixture {
    s: Session,
    _dirs: Vec<TempDir>,
}
impl std::ops::Deref for Fixture {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.s
    }
}
impl std::ops::DerefMut for Fixture {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.s
    }
}

fn session() -> Fixture {
    let mut s = Session::new();
    s.new_workbook();
    let dir = TempDir::new("gridcraft-engine-macros", "main");
    let exe = std::env::current_exe().unwrap();
    let manifest =
        json!({"id": PLUGIN, "name": "Test macros", "macros": {"language": "TestBasic"}, "run": {"command": exe, "args": ["--serve-macros"]}});
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    s.execute("plugins.load", json!({"path": &*dir})).unwrap();
    Fixture { s, _dirs: vec![dir] }
}

fn session_with_second() -> Fixture {
    let mut s = Session::new();
    s.new_workbook();
    let exe = std::env::current_exe().unwrap();
    let mut dirs = Vec::new();
    for (tag, id, args) in [("a", PLUGIN, json!(["--serve-macros"])), ("b", PLUGIN2, json!(["--serve-macros", "--second"]))] {
        let dir = TempDir::new("gridcraft-engine-macros", tag);
        let manifest =
            json!({"id": id, "name": format!("Test macros {tag}"), "macros": {"language": "TestBasic"}, "run": {"command": exe, "args": args}});
        std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
        s.execute("plugins.load", json!({"path": &*dir})).unwrap();
        dirs.push(dir);
    }
    Fixture { s, _dirs: dirs }
}

fn value(s: &Session, a: &str) -> Value {
    s.active().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}

fn macros_run_as_one_undo_step_and_call_the_host() {
    let mut s = session();
    s.execute("cell.set", json!({"cell": "A1", "input": "21"})).unwrap();
    let list = s.execute("developer.macros", json!({})).unwrap();
    assert_eq!(list["macros"][0]["name"], "Module1.Fill");
    assert_eq!(list["macros"][0]["language"], "TestBasic");
    assert_eq!(list["enabled"], false, "a workbook's macros are off until enabled");
    s.execute("developer.enableMacros", json!({})).unwrap();
    let undo = s.active().unwrap().undo.len();
    s.execute("developer.runMacro", json!({"name": "Module1.Fill"})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(42.0));
    assert_eq!(s.active().unwrap().undo.len(), undo + 1, "one undo step for the whole macro");
    assert!(s.take_ui_requests().iter().any(|q| matches!(q, gridcraft_engine::UiRequest::Message(m) if m == "doubled 21")));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Empty);
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn a_failing_macro_changes_nothing() {
    let mut s = session();
    s.execute("developer.enableMacros", json!({})).unwrap();
    let undo = s.active().unwrap().undo.len();
    let e = s.execute("developer.runMacro", json!({"name": "Module1.Broken"})).unwrap_err().to_string();
    assert!(e.contains("Subscript out of range") && e.contains("ItemNotFound"), "{e}");
    assert_eq!(value(&s, "B1"), Value::Empty, "the write before the failure was taken back");
    assert_eq!(s.active().unwrap().undo.len(), undo);
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn macro_security_gates_running() {
    let mut s = session();
    assert!(s.execute("developer.runMacro", json!({"name": "Fill"})).unwrap_err().to_string().contains("disabled"));
    s.execute("developer.macroSecurity", json!({"level": "enable"})).unwrap();
    assert!(s.execute("developer.runMacro", json!({"name": "Fill"})).is_ok());
    s.execute("developer.macroSecurity", json!({"level": "disable"})).unwrap();
    s.execute("developer.enableMacros", json!({})).unwrap();
    assert!(s.execute("developer.runMacro", json!({"name": "Fill"})).is_err(), "Disable wins over a workbook's Enable Content");
    assert!(s.execute("developer.macroSecurity", json!({"level": "maybe"})).is_err());
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
    assert!(s.execute("developer.macros", json!({})).unwrap()["macros"].as_array().unwrap().is_empty());
    assert!(s.execute("developer.runMacro", json!({"name": "Fill"})).is_err());
}

fn modules_live_in_the_workbooks_vba_project() {
    let mut s = session();
    assert_eq!(s.execute("developer.modules", json!({})).unwrap()["modules"], json!([]));
    s.execute("developer.saveModule", json!({"name": "Module1", "source": "Sub Hello()\r\nEnd Sub"})).unwrap();
    assert_eq!(s.active().unwrap().wb.vba_project.as_deref().map(Vec::as_slice), Some(&b"Sub Hello()\r\nEnd Sub"[..]));
    assert_eq!(s.execute("developer.modules", json!({})).unwrap()["modules"][0]["source"], "Sub Hello()\r\nEnd Sub");
    // Saving a module is undoable, like any change to the workbook.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active().unwrap().wb.vba_project.is_none());
    s.execute("edit.redo", json!({})).unwrap();
    // A workbook with macros saves as .xlsm, never as an .xlsx that would lose them.
    let dir = TempDir::new("gridcraft-engine-macros", "save");
    let asked = dir.join("Budget.xlsx");
    let r = s.execute("file.save", json!({"path": asked})).unwrap();
    let saved = dir.join("Budget.xlsm");
    assert_eq!(r["path"], json!(saved.to_string_lossy()), "{r}");
    assert_eq!(r["renamedFrom"], json!(asked.to_string_lossy()));
    assert!(saved.exists() && !asked.exists());
    assert!(s.take_ui_requests().iter().any(|q| matches!(q, gridcraft_engine::UiRequest::Message(m) if m.contains("Budget.xlsm"))));
    assert_eq!(s.active().unwrap().path.as_deref(), Some(saved.to_string_lossy().as_ref()), "the document is the .xlsm now");
    let (back, _) = gridcraft_xlsx::read_xlsx(&std::fs::read(&saved).unwrap()).unwrap();
    assert!(back.vba_project.is_some());
    let code = s.execute("developer.recordToCode", json!({"steps": [{"command": "cell.set", "params": {"cell": "A1", "input": "5"}}]})).unwrap();
    assert!(code["source"].as_str().unwrap().contains("1 steps"));
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn a_default_stop_checks_the_recording_workbook() {
    let mut s = session();
    let recording = s.active().unwrap().uid;
    s.execute("developer.recordMacro", json!({})).unwrap();
    // A second workbook, shared in a room where this person can only view: a stop with no
    // `stop` flag still ends the recording, and it saves into the recording's workbook rather
    // than being refused for the read-only one that happens to be active.
    s.execute("file.new", json!({})).unwrap();
    s.collab_serve_in_memory("transport-a");
    s.execute("collab.share", json!({"plugin": "transport-a", "room": "r", "role": "view"})).unwrap();
    let r = s.execute("developer.recordMacro", json!({})).expect("the default stop is allowed");
    assert_eq!(r["doc"], json!(recording), "the recording saved into the workbook it started in");
    assert_eq!(r["recording"], json!(false));
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn a_recording_saved_in_another_workbook_names_that_workbook() {
    let mut s = session();
    let first = s.active().unwrap().uid;
    // Record in the first workbook, then work in another one.
    s.execute("developer.recordMacro", json!({})).unwrap();
    s.execute("file.new", json!({})).unwrap();
    let second = s.active().unwrap().uid;
    assert_ne!(first, second, "the second workbook is active");
    let r = s.execute("developer.recordMacro", json!({"stop": true})).unwrap();
    assert_eq!(r["doc"], json!(first), "the recording names the workbook it was saved into");
    // The module is in the recording's workbook, not in the one that was active.
    let first_wb = s.documents().iter().find(|d| d.uid == first).unwrap().wb.clone();
    assert!(first_wb.vba_project.is_some(), "the module was saved into the recording's workbook");
    let second_wb = s.documents().iter().find(|d| d.uid == second).unwrap().wb.clone();
    assert!(second_wb.vba_project.is_none(), "the other workbook has no module");
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn ribbon_buttons_keep_their_add_in_plugin() {
    let mut s = session_with_second();
    let list = s.execute("developer.macros", json!({})).unwrap();
    let macros = list["macros"].as_array().unwrap();
    assert!(macros.iter().any(|m| m["name"] == "Module1.Fill" && m["plugin"] == PLUGIN), "{list}");
    assert!(macros.iter().any(|m| m["name"] == "Module1.Other" && m["plugin"] == PLUGIN2), "{list}");

    // Modules and saves go to the selected add-in, not the first one.
    let mods = s.execute("developer.modules", json!({"plugin": PLUGIN2})).unwrap();
    assert_eq!(mods["plugin"], PLUGIN2);
    assert_eq!(mods["modules"][0]["source"], "Sub Other()\r\nEnd Sub");
    s.execute("developer.saveModule", json!({"plugin": PLUGIN2, "name": "Module1", "source": "Sub Saved()\r\nEnd Sub"})).unwrap();
    let mods = s.execute("developer.modules", json!({"plugin": PLUGIN2})).unwrap();
    assert_eq!(mods["modules"][0]["source"], "Sub Saved()\r\nEnd Sub");
    let first = s.execute("developer.modules", json!({})).unwrap();
    assert!(
        first["modules"].as_array().is_some_and(|m| m.iter().all(|m| m["source"] != "Sub Saved()\r\nEnd Sub")),
        "the first add-in's modules were untouched: {first}"
    );

    // A button remembers its add-in and pressing it runs that add-in's macro.
    let id = s.execute("developer.addRibbonButton", json!({"macro": "Module1.Other", "plugin": PLUGIN2, "label": "Other"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = s.execute("developer.ribbon", json!({})).unwrap();
    assert_eq!(r["tabs"][0]["groups"][0]["buttons"][0]["plugin"], PLUGIN2);
    assert!(s.execute("developer.editRibbonButton", json!({"id": id, "label": "Changed", "plugin": "no.such"})).is_err());
    let r = s.execute("developer.ribbon", json!({})).unwrap();
    assert_eq!(r["tabs"][0]["groups"][0]["buttons"][0]["label"], "Other", "a rejected plugin edit leaves the label unchanged");
    assert_eq!(r["tabs"][0]["groups"][0]["buttons"][0]["plugin"], PLUGIN2);
    s.execute("developer.macroSecurity", json!({"level": "enable"})).unwrap();
    s.execute("developer.pressRibbonButton", json!({"id": id})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Text("second".into()));
    assert!(s.execute("developer.addRibbonButton", json!({"macro": "Module1.Fill", "plugin": "no.such"})).is_err());

    let id = s.execute("developer.addRibbonButton", json!({"macro": "Module1.Fill", "plugin": PLUGIN})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("developer.pressRibbonButton", json!({"id": id})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(0.0), "the first add-in's Fill ran with A1 empty");
    assert!(gridcraft_plugin::unload(PLUGIN));
    assert!(gridcraft_plugin::unload(PLUGIN2));
}

fn a_failed_macro_rolls_back_host_sync_settings() {
    let mut s = session();
    s.execute("developer.enableMacros", json!({})).unwrap();
    s.execute("developer.runMacro", json!({"name": "Module1.SettingsRead"})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Text("(none)".into()));
    let e = s.execute("developer.runMacro", json!({"name": "Module1.SettingsBreak"})).unwrap_err().to_string();
    assert!(e.contains("boom"), "{e}");
    s.execute("developer.runMacro", json!({"name": "Module1.SettingsRead"})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Text("(none)".into()), "settings saved through host/sync roll back with the failed macro");
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}

fn ribbon_buttons_run_their_macro_and_are_saved() {
    let mut s = session();
    assert_eq!(s.execute("developer.ribbon", json!({})).unwrap(), json!({"tabs": [], "editable": true}));
    let id = s.execute("developer.addRibbonButton", json!({"macro": "Module1.Pressed", "label": "Go", "tab": "data", "tag": "north"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.execute("developer.addRibbonButton", json!({"macro": "Module1.Fill", "large": false})).unwrap();
    let r = s.execute("developer.ribbon", json!({})).unwrap();
    assert_eq!((r["tabs"][0]["tab"].as_str(), r["tabs"][0]["builtin"].as_str()), (Some("Data"), Some("TabData")), "{r}");
    assert_eq!(r["tabs"][0]["groups"][0]["buttons"][0]["label"], "Go");
    assert_eq!(r["tabs"][1]["tab"], "Macros", "a tab of its own by default");
    assert_eq!(r["tabs"][1]["groups"][0]["buttons"][0]["label"], "Fill", "labelled after the macro");

    // Pressing it runs the macro with the button, under Macro Security like any macro.
    assert!(s.execute("developer.pressRibbonButton", json!({"id": id})).unwrap_err().to_string().contains("disabled"));
    s.execute("developer.enableMacros", json!({})).unwrap();
    s.execute("developer.pressRibbonButton", json!({"id": id})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Text(format!("{id}/north").into()));
    assert!(s.execute("developer.pressRibbonButton", json!({"id": "nope"})).is_err());

    // Saved with the workbook as Excel's ribbon part, and read back.
    let wb = s.active().unwrap().wb.clone();
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let (back, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(back.ribbon, wb.ribbon);

    // Edits and removals are undoable; the last button gone, the workbook has no ribbon.
    s.execute("developer.editRibbonButton", json!({"id": id, "label": "Run it", "image": "HappyFace"})).unwrap();
    assert_eq!(s.active().unwrap().wb.ribbon.as_ref().unwrap().button(&id).unwrap().label, "Run it");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().wb.ribbon.as_ref().unwrap().button(&id).unwrap().label, "Go");
    assert!(s.execute("developer.editRibbonButton", json!({"id": id, "image": "<img>"})).is_err());
    assert!(s.execute("developer.addRibbonButton", json!({"macro": "x\"/><evil"})).is_err());
    let all: Vec<String> =
        s.active().unwrap().wb.ribbon.as_ref().unwrap().ids().map(str::to_string).filter(|i| i.starts_with("craftButton")).collect();
    for b in &all {
        s.execute("developer.removeRibbonButton", json!({"id": b})).unwrap();
    }
    assert!(s.active().unwrap().wb.ribbon.is_none());
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active().unwrap().wb.ribbon.as_ref().is_some_and(|r| r.button(&all[all.len() - 1]).is_some()));
    assert!(gridcraft_engine::plugin::unload(PLUGIN));
}
