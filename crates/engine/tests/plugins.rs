//! Plugins end to end: the engine loads a plugin, formulas call its function, and its commands
//! run as one undoable step. The plugin is this test binary started again with
//! `--serve-plugin` (no libtest harness, so standard output is the protocol's alone).

use std::io::{BufRead, Write};

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellError, CellRef, Value};
use serde_json::{Value as Json, json};

const PLUGIN: &str = "org.gridcraft.test-engine";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list") {
        // nextest lists a custom harness's tests from `--list --format terse`: one `<name>: test`.
        if !args.iter().any(|a| a == "--ignored") {
            println!("plugins: test");
        }
        return;
    }
    if args.iter().any(|a| a == "--serve-plugin") {
        serve();
        return;
    }
    if args.iter().any(|a| a == "--ignored") {
        return;
    }
    let tests: [(&str, fn()); 9] = [
        ("plugin_commands_see_sheets_and_names", plugin_commands_see_sheets_and_names),
        ("functions_recalculate_when_the_plugin_arrives_and_leaves", functions_recalculate_when_the_plugin_arrives_and_leaves),
        ("plugin_commands_are_one_undo_step", plugin_commands_are_one_undo_step),
        ("plugin_commands_see_the_selections_formulas", plugin_commands_see_the_selections_formulas),
        ("a_failing_plugin_command_changes_nothing", a_failing_plugin_command_changes_nothing),
        ("a_forbidden_plugin_batch_changes_nothing", a_forbidden_plugin_batch_changes_nothing),
        ("a_batch_cannot_undo_earlier_history_or_switch_workbooks", a_batch_cannot_undo_earlier_history_or_switch_workbooks),
        ("a_bad_open_reply_changes_nothing", a_bad_open_reply_changes_nothing),
        ("plugins_turn_off_and_on_and_the_preferences_remember", plugins_turn_off_and_on_and_the_preferences_remember),
    ];
    for (name, t) in tests {
        t();
        println!("test {name} ... ok");
    }
}

/// The plugin side.
fn serve() {
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Json>(&line) else { continue };
        let Some(id) = msg.get("id").cloned() else { break };
        let p = &msg["params"];
        let result = match msg["method"].as_str() {
            Some("functions/call") => json!({"value": p["args"][0].as_f64().map(|x| json!(x * 2.0)).unwrap_or(json!({"error": "#VALUE!"}))}),
            Some("commands/run") => {
                let cmd = p["command"].as_str().unwrap_or("");
                if cmd == "forbidden" {
                    json!({"commands": [{"command": "cell.set", "params": {"cell": "A1", "input": "x"}},
                        {"command": "plugins.list", "params": {}}]})
                } else if cmd == "undo" {
                    json!({"commands": [{"command": "edit.undo", "params": {}}]})
                } else if cmd == "activate" {
                    json!({"commands": [{"command": "window.activate", "params": {"index": 0}},
                        {"command": "cell.set", "params": {"cell": "A1", "input": "x"}}]})
                } else if cmd == "badopen" {
                    json!({"open": {"path": "relative.xlsx"}, "commands": [{"command": "cell.set", "params": {"cell": "A1", "input": "x"}}]})
                } else {
                    let at = p["context"]["active"].as_str().unwrap_or("A1");
                    let mut cmds = vec![
                        json!({"command": "cell.set", "params": {"cell": at, "input": "one"}}),
                        json!({"command": "cell.set", "params": {"cell": "C1", "input": "=TESTPLUG.DOUBLE(21)"}}),
                    ];
                    if cmd == "broken" {
                        cmds.push(json!({"command": "no.suchCommand"}));
                    }
                    json!({"commands": cmds, "message": "done", "result": {"saw": p["context"]["selection"], "formulas": p["context"]["formulas"], "sheets": p["context"]["sheets"], "names": p["context"]["names"]}})
                }
            }
            _ => json!({}),
        };
        if writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "result": result})).is_err() {
            break;
        }
    }
}

/// Removes the plugin directory when the test ends, including on panic.
struct PluginDir(std::path::PathBuf);
impl PluginDir {
    fn new() -> PluginDir {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!("gridcraft-engine-plugin-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        PluginDir(dir)
    }
}
impl std::ops::Deref for PluginDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for PluginDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn load(s: &mut Session) -> PluginDir {
    let dir = PluginDir::new();
    let exe = std::env::current_exe().unwrap();
    let manifest = json!({
        "id": PLUGIN, "name": "Engine test", "homepage": "https://example.org/docs", "run": {"command": exe, "args": ["--serve-plugin"]},
        "functions": [{"name": "TESTPLUG.DOUBLE", "minArgs": 1, "maxArgs": 1}],
        "commands": [{"id": "fill", "label": "Fill"}, {"id": "broken", "label": "Broken"},
            {"id": "forbidden", "label": "Forbidden"}, {"id": "undo", "label": "Undo"},
            {"id": "activate", "label": "Activate"}, {"id": "badopen", "label": "Bad open"}],
    });
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    let info = s.execute("plugins.load", json!({"path": &*dir})).unwrap();
    assert_eq!(info["id"], PLUGIN);
    dir
}

fn value(s: &Session, a: &str) -> Value {
    s.active().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}

fn functions_recalculate_when_the_plugin_arrives_and_leaves() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=TESTPLUG.DOUBLE(B1)"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Foo", "refersTo": "=TESTPLUG.DOUBLE(21)"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "=Foo"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "4"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Name));
    assert_eq!(value(&s, "D1"), Value::Error(CellError::Name));
    let _dir = load(&mut s);
    assert_eq!(value(&s, "A1"), Value::number(8.0));
    assert_eq!(value(&s, "D1"), Value::number(42.0), "a call inside a defined name is recalculated too");
    s.execute("cell.set", json!({"cell": "B1", "input": "5"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::number(10.0));
    let listed = s.execute("home.addIns", json!({})).unwrap();
    assert!(listed["addIns"].as_array().unwrap().iter().any(|p| p["id"] == PLUGIN));
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Name));
    assert_eq!(value(&s, "D1"), Value::Error(CellError::Name), "the defined name loses the plugin's function too");
    assert!(s.execute("plugins.unload", json!({"id": PLUGIN})).is_err());
}

fn plugin_commands_are_one_undo_step() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    s.execute("selection.set", json!({"range": "B2:B3"})).unwrap();
    let undo = s.active().unwrap().undo.len();
    let journal = s.journal.len();
    let r = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "fill"})).unwrap();
    assert_eq!(r["ran"], 2);
    assert_eq!(r["result"]["saw"], "B2:B3");
    assert_eq!(value(&s, "B2"), Value::from("one"));
    assert_eq!(value(&s, "C1"), Value::number(42.0));
    assert_eq!(s.active().unwrap().undo.len(), undo + 1);
    assert_eq!(s.journal.len(), journal + 1);
    assert_eq!(s.journal.last().unwrap().0, "plugins.run");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "B2"), Value::Empty);
    assert_eq!(value(&s, "C1"), Value::Empty);
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn plugin_commands_see_the_selections_formulas() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    s.execute("cell.set", json!({"cell": "B2", "input": "=1+1"})).unwrap();
    s.execute("cell.set", json!({"cell": "B3", "input": "7"})).unwrap();
    s.execute("selection.set", json!({"range": "B2:B4"})).unwrap();
    let r = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "fill"})).unwrap();
    assert_eq!(r["result"]["formulas"], json!([["=1+1"], [null], [null]]));
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn plugin_commands_see_sheets_and_names() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.hide", json!({"sheet": 1})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("cell.set", json!({"cell": "C4", "input": "5"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=0.05"})).unwrap();
    let r = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "fill"})).unwrap();
    let sheets = r["result"]["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 2);
    assert_eq!(sheets[0]["usedRange"], "C4");
    assert_eq!(sheets[1]["visibility"], "Hidden");
    let names = r["result"]["names"].as_array().unwrap();
    assert!(names.iter().any(|n| n["name"] == "Rate" && n["refersTo"] == "=0.05" && n["hidden"] == false), "{names:?}");
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn a_failing_plugin_command_changes_nothing() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    let undo = s.active().unwrap().undo.len();
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "broken"})).unwrap_err().to_string();
    assert!(e.contains("nothing was changed"), "{e}");
    assert_eq!(value(&s, "A1"), Value::Empty);
    assert_eq!(s.active().unwrap().undo.len(), undo);
    assert!(s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "nope"})).is_err());
    assert!(s.execute("plugins.run", json!({})).is_err());
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn a_forbidden_plugin_batch_changes_nothing() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "forbidden"})).unwrap_err().to_string();
    assert!(e.contains("can't run"), "{e}");
    assert_eq!(value(&s, "A1"), Value::Empty, "the rejected batch restores the pre-host workbook");
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn a_batch_cannot_undo_earlier_history_or_switch_workbooks() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    s.execute("cell.set", json!({"cell": "A1", "input": "keep"})).unwrap();
    let undo = s.active().unwrap().undo.len();
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "undo"})).unwrap_err().to_string();
    assert!(e.contains("can't run `edit.undo`"), "{e}");
    assert_eq!(value(&s, "A1"), Value::from("keep"));
    assert_eq!(s.active().unwrap().undo.len(), undo, "pre-run undo entries are kept");
    s.execute("file.new", json!({})).unwrap();
    let second = s.active().unwrap().uid;
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "activate"})).unwrap_err().to_string();
    assert!(e.contains("can't run `window.activate`"), "{e}");
    assert_eq!(s.active().unwrap().uid, second, "the active workbook didn't change");
    assert_eq!(value(&s, "A1"), Value::Empty, "the other workbook wasn't written");
    assert_eq!(s.documents()[0].wb.sheets[0].value(CellRef::new(0, 0)), Value::from("keep"), "the first workbook kept its value");
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn a_bad_open_reply_changes_nothing() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "badopen"})).unwrap_err().to_string();
    assert!(e.contains("isn't absolute"), "{e}");
    assert_eq!(value(&s, "A1"), Value::Empty);
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
}

fn plugins_turn_off_and_on_and_the_preferences_remember() {
    let mut s = Session::new();
    s.new_workbook();
    let _dir = load(&mut s);
    s.execute("cell.set", json!({"cell": "A1", "input": "=TESTPLUG.DOUBLE(3)"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::number(6.0));

    let off = s.execute("plugins.setEnabled", json!({"id": PLUGIN, "enabled": false})).unwrap();
    assert_eq!((off["enabled"].clone(), off["status"].clone()), (json!(false), json!("off")));
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Name), "its functions go");
    assert_eq!(s.prefs.disabled_plugins, vec![PLUGIN.to_string()]);
    let e = s.execute("plugins.run", json!({"plugin": PLUGIN, "command": "fill"})).unwrap_err().to_string();
    assert!(e.contains("turned off"), "{e}");
    assert!(s.execute("plugins.list", json!({})).unwrap().as_array().unwrap().iter().any(|p| p["id"] == PLUGIN), "still listed");

    // Loading it again (as at the next start) keeps it off.
    let _dir = load(&mut s);
    assert!(!gridcraft_engine::plugin::get(PLUGIN).unwrap().enabled());
    gridcraft_engine::cmd::plugins::apply_prefs(&s.prefs);
    assert!(!gridcraft_engine::plugin::get(PLUGIN).unwrap().enabled());

    let on = s.execute("plugins.setEnabled", json!({"id": PLUGIN, "enabled": true})).unwrap();
    assert_eq!(on["enabled"], true);
    assert_eq!(value(&s, "A1"), Value::number(6.0));
    assert!(s.prefs.disabled_plugins.is_empty());
    assert!(s.execute("plugins.setEnabled", json!({"id": PLUGIN})).is_err());

    s.ui_requests.clear();
    assert_eq!(s.execute("plugins.openHomepage", json!({"id": PLUGIN})).unwrap()["url"], "https://example.org/docs");
    assert!(s.ui_requests.contains(&gridcraft_engine::UiRequest::OpenUrl("https://example.org/docs".into())));
    s.execute("plugins.unload", json!({"id": PLUGIN})).unwrap();
    assert!(s.execute("plugins.openHomepage", json!({"id": PLUGIN})).is_err());
}
