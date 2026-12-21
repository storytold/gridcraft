//! The plugin host against a real plugin process (`gridcraft-example-plugin`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use gridcraft_core::{CellError, Value};
use serde_json::{Value as Json, json};

/// The example plugin's names are fixed, so the tests take turns.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Writes the example plugin's manifest into a fresh folder and loads it.
fn load_example(tag: &str) -> (Arc<gridcraft_plugin::Plugin>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gridcraft-example-plugin")).arg("--manifest").output().unwrap();
    std::fs::write(dir.join("plugin.json"), out.stdout).unwrap();
    (gridcraft_plugin::load(&dir).unwrap(), dir)
}

fn call(name: &str, args: &[Value]) -> Value {
    gridcraft_calc::external::get(name).unwrap_or_else(|| panic!("{name} not registered")).call(args)
}

#[test]
fn functions_answer_through_the_process() {
    let _g = serial();
    let (p, dir) = load_example("functions");
    assert_eq!(p.status(), "ready");
    assert_eq!(call("example.hello", &[Value::Text("world".into())]), Value::Text("Hello, world!".into()));
    assert_eq!(p.status(), "running");
    let range = gridcraft_core::Array::new(2, 1, vec![Value::number(1.0), Value::number(2.0)]).unwrap();
    assert_eq!(call("EXAMPLE.SUMSQ", &[Value::from(range), Value::number(3.0)]), Value::number(14.0));
    let Value::Array(a) = call("EXAMPLE.COUNTUP", &[Value::number(3.0)]) else { panic!() };
    assert_eq!((a.rows, a.cols), (3, 1));
    assert_eq!(call("EXAMPLE.COUNTUP", &[Value::number(0.0)]), Value::Error(CellError::Num));
    // Non-volatile results are cached; volatile ones call every time.
    let n1 = call("EXAMPLE.CALLS", &[]);
    let n2 = call("EXAMPLE.CALLS", &[]);
    assert_ne!(n1, n2);
    // Through a formula.
    let wb = gridcraft_model::Workbook::new();
    let v = gridcraft_calc::evaluate(&wb, 0, gridcraft_core::CellRef::new(0, 0), "=EXAMPLE.HELLO(\"you\")&\".\"");
    assert_eq!(v, Value::Text("Hello, you!.".into()));
    assert!(gridcraft_plugin::list().iter().any(|q| q.manifest.id == "org.gridcraft.example"));
    assert!(gridcraft_plugin::unload("org.gridcraft.example"));
    assert!(gridcraft_calc::external::get("EXAMPLE.HELLO").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hangs_and_crashes_cost_an_error_value_and_restart_the_process() {
    let _g = serial();
    let (p, dir) = load_example("failures");
    // Longer than the declared 300 ms: #VALUE!, and the process is restarted on the next call.
    assert_eq!(call("EXAMPLE.SLEEP", &[Value::number(2_000.0)]), Value::Error(CellError::Value));
    assert_eq!(p.status(), "ready");
    assert_eq!(call("EXAMPLE.SLEEP", &[Value::number(1.0)]), Value::number(1.0));
    // A crash is the second failure; the third stops the plugin for good.
    assert_eq!(call("EXAMPLE.CRASH", &[]), Value::Error(CellError::Value));
    assert_eq!(call("EXAMPLE.HELLO", &[Value::Text("again".into())]), Value::Text("Hello, again!".into()));
    assert_eq!(call("EXAMPLE.CRASH", &[]), Value::Error(CellError::Value));
    assert!(p.status().starts_with("failed"), "{}", p.status());
    assert_eq!(call("EXAMPLE.HELLO", &[Value::Text("x".into())]), Value::Error(CellError::Value));
    // Reloading starts afresh.
    let (p, dir2) = load_example("failures2");
    assert_eq!(p.status(), "ready");
    assert_eq!(call("EXAMPLE.HELLO", &[Value::Text("x".into())]), Value::Text("Hello, x!".into()));
    gridcraft_plugin::unload("org.gridcraft.example");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
#[allow(clippy::disallowed_methods)] // the spawned host process and its clock exist off wasm
fn status_and_stop_do_not_wait_for_a_running_request() {
    let _g = serial();
    let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-slow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gridcraft-example-plugin")).arg("--manifest").output().unwrap();
    let mut manifest: Json = serde_json::from_slice(&out.stdout).unwrap();
    for f in manifest["functions"].as_array_mut().unwrap() {
        if f["name"] == "EXAMPLE.SLEEP" {
            f["timeoutMs"] = json!(5_000);
        }
    }
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    let p = gridcraft_plugin::load(&dir).unwrap();
    let sleep = gridcraft_calc::external::get("EXAMPLE.SLEEP").unwrap();
    let call = std::thread::spawn(move || sleep.call(&[Value::number(5_000.0)]));
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.status() != "running" && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(p.status(), "running");
    // The request is in flight for five seconds; neither call may wait for it.
    let t = Instant::now();
    assert_eq!(p.status(), "running");
    assert!(t.elapsed() < Duration::from_millis(200), "status waited for the plugin's answer");
    let t = Instant::now();
    gridcraft_plugin::set_enabled("org.gridcraft.example", false).unwrap();
    assert!(t.elapsed() < Duration::from_secs(1), "stop waited for the plugin's answer");
    assert_eq!(p.status(), "off");
    assert_eq!(call.join().unwrap(), Value::Error(CellError::Value), "the stopped request fails instead of hanging");
    assert!(gridcraft_plugin::unload("org.gridcraft.example"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[allow(clippy::disallowed_methods)] // the spawned host process and its clock exist off wasm
fn waiting_for_a_busy_connection_is_not_a_plugin_failure() {
    let _g = serial();
    let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gridcraft-example-plugin")).arg("--manifest").output().unwrap();
    let mut manifest: Json = serde_json::from_slice(&out.stdout).unwrap();
    for f in manifest["functions"].as_array_mut().unwrap() {
        match f["name"].as_str() {
            Some("EXAMPLE.SLEEP") => f["timeoutMs"] = json!(5_000),
            Some("EXAMPLE.HELLO") => f["timeoutMs"] = json!(200),
            _ => {}
        }
    }
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    let p = gridcraft_plugin::load(&dir).unwrap();
    let sleep = gridcraft_calc::external::get("EXAMPLE.SLEEP").unwrap();
    let held = std::thread::spawn(move || sleep.call(&[Value::number(3_000.0)]));
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.status() != "running" && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(p.status(), "running");
    std::thread::sleep(Duration::from_millis(150));
    // The connection is held by SLEEP: this request gives up waiting for it, but without
    // sending anything, so it must not count as a failure or stop the process.
    assert_eq!(call("EXAMPLE.HELLO", &[Value::Text("waiting".into())]), Value::Error(CellError::Value));
    assert!(!p.failed(), "waiting for a busy connection is not a permanent failure");
    assert_eq!(held.join().unwrap(), Value::number(3_000.0), "the request holding the connection completes");
    assert_eq!(call("EXAMPLE.HELLO", &[Value::Text("after".into())]), Value::Text("Hello, after!".into()));
    assert!(gridcraft_plugin::unload("org.gridcraft.example"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[allow(clippy::disallowed_methods)] // the spawned host process and its clock exist off wasm
fn an_opening_event_deadline_covers_initialization_and_required_add_ins() {
    let _g = serial();
    let write_manifest = |tag: &str, id: &str, edit: &dyn Fn(&mut Json)| -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gridcraft-example-plugin")).arg("--manifest").output().unwrap();
        let mut manifest: Json = serde_json::from_slice(&out.stdout).unwrap();
        manifest["id"] = json!(id);
        manifest["name"] = json!(id);
        manifest["events"] = json!(["documentOpened"]);
        edit(&mut manifest);
        std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
        dir
    };
    // The plugin's own initialize is slower than the opening budget.
    let slow = write_manifest("slow-self", "org.gridcraft.example", &|m| {
        m["run"]["args"] = json!(["--init-delay-ms", "600"]);
    });
    let _p = gridcraft_plugin::load(&slow).unwrap();
    let started = Instant::now();
    gridcraft_plugin::events::deliver_now(gridcraft_plugin::events::DOCUMENT_OPENED, json!({}), Duration::from_millis(120));
    assert!(started.elapsed() < Duration::from_millis(450), "slow initialize must obey the opening deadline: {:?}", started.elapsed());
    let outcomes = gridcraft_plugin::events::take_outcomes();
    assert!(
        outcomes.iter().any(|o| o.kind == gridcraft_plugin::events::OutcomeKind::Error),
        "the timed-out opening event reports an error: {outcomes:?}"
    );
    assert!(gridcraft_plugin::unload("org.gridcraft.example"));
    let _ = std::fs::remove_dir_all(slow);

    // A required add-in with a slow initialize counts against the same opening budget.
    let dep = write_manifest("slow-dep", "t.slow.dep", &|m| {
        m["version"] = json!("1.0.0");
        m["events"] = json!([]);
        m["functions"] = json!([]);
        m["commands"] = json!([]);
        m["ui"] = json!({});
        m["run"]["args"] = json!(["--init-delay-ms", "600"]);
    });
    gridcraft_plugin::load(&dep).unwrap();
    let top = write_manifest("slow-top", "org.gridcraft.example", &|m| {
        m["functions"] = json!([]);
        m["commands"] = json!([]);
        m["ui"] = json!({});
        m["requires"] = json!({"addins": [{"id": "t.slow.dep", "version": "^1.0.0"}]});
    });
    gridcraft_plugin::load(&top).unwrap();
    let started = Instant::now();
    gridcraft_plugin::events::deliver_now(gridcraft_plugin::events::DOCUMENT_OPENED, json!({}), Duration::from_millis(120));
    assert!(
        started.elapsed() < Duration::from_millis(450),
        "a required add-in's slow initialize must obey the opening deadline: {:?}",
        started.elapsed()
    );
    assert!(gridcraft_plugin::unload("org.gridcraft.example"));
    assert!(gridcraft_plugin::unload("t.slow.dep"));
    let _ = std::fs::remove_dir_all(top);
    let _ = std::fs::remove_dir_all(dep);
}

#[test]
#[allow(clippy::disallowed_methods)] // the spawned host process and its clock exist off wasm
fn a_timed_out_event_does_not_block_on_the_shutdown_handshake() {
    let _g = serial();
    let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-event-timeout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gridcraft-example-plugin")).arg("--manifest").output().unwrap();
    let mut manifest: Json = serde_json::from_slice(&out.stdout).unwrap();
    manifest["id"] = json!("t.event.timeout");
    manifest["events"] = json!(["documentOpened"]);
    manifest["functions"] = json!([]);
    manifest["commands"] = json!([]);
    manifest["ui"] = json!({});
    manifest["run"]["args"] = json!(["--event-delay-ms", "900"]);
    std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    gridcraft_plugin::load(&dir).unwrap();
    let started = Instant::now();
    gridcraft_plugin::events::deliver_now(gridcraft_plugin::events::DOCUMENT_OPENED, json!({}), Duration::from_millis(100));
    assert!(started.elapsed() < Duration::from_millis(450), "the shutdown handshake must not extend the event budget: {:?}", started.elapsed());
    assert!(gridcraft_plugin::unload("t.event.timeout"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commands_reply_with_engine_commands() {
    let _g = serial();
    let (_p, dir) = load_example("commands");
    let ctx = json!({"active": "B2", "selection": "B2:B3", "values": [[1], [2]]});
    let r = gridcraft_plugin::run_command("org.gridcraft.example", "countUp", json!({"count": 2}), ctx.clone()).unwrap();
    assert_eq!(r.commands, vec![("range.setValues".to_string(), json!({"range": "B2", "values": [[1], [2]]}))]);
    assert_eq!(r.message.as_deref(), Some("Wrote 1 to 2"));
    let r = gridcraft_plugin::run_command("org.gridcraft.example", "reverse", Json::Null, ctx.clone()).unwrap();
    assert_eq!(r.commands[0].1["values"], json!([[2], [1]]));
    assert!(gridcraft_plugin::run_command("org.gridcraft.example", "nope", Json::Null, ctx.clone()).is_err());
    assert!(gridcraft_plugin::run_command("no.plugin", "countUp", Json::Null, ctx).is_err());
    gridcraft_plugin::unload("org.gridcraft.example");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_missing_program_is_an_error_value() {
    let _g = serial();
    let m = gridcraft_plugin::Manifest::parse(
        r#"{"id": "t.missing", "name": "Missing", "run": {"command": "./no-such-program"}, "functions": [{"name": "MISSING.F"}]}"#,
    )
    .unwrap();
    gridcraft_plugin::install(m, std::env::temp_dir()).unwrap();
    assert_eq!(call("MISSING.F", &[]), Value::Error(CellError::Value));
    gridcraft_plugin::unload("t.missing");
}

#[test]
fn discover_finds_plugin_folders() {
    let root = std::env::temp_dir().join(format!("gridcraft-plugin-discover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["b", "a", "not-a-plugin", ".installing-t.tmp-1", ".replaced-t.tmp-1"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("a/plugin.json"), "{}").unwrap();
    std::fs::write(root.join("b/plugin.json"), "{}").unwrap();
    std::fs::write(root.join(".installing-t.tmp-1/plugin.json"), "{}").unwrap();
    std::fs::write(root.join(".replaced-t.tmp-1/plugin.json"), "{}").unwrap();
    assert!(!gridcraft_plugin::yields_plugins(&root.join(".replaced-t.tmp-1")), "a rollback copy is not a plugin folder");
    let found = gridcraft_plugin::discover_roots(std::slice::from_ref(&root));
    assert_eq!(found, vec![root.join("a"), root.join("b"), root.join("t.tmp")], "a crashed backup is restored and discovered");
    assert_eq!(gridcraft_plugin::discover(&[root.join("a")]), vec![root.join("a")]);
    assert_eq!(gridcraft_plugin::discover_roots(std::slice::from_ref(&root)), vec![root.join("a"), root.join("b"), root.join("t.tmp")]);
    let _ = std::fs::remove_dir_all(root);
}
