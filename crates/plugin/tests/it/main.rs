//! The plugin host against the reference plugin.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use gridcraft_core::{Array, CellError, Value};
use gridcraft_functions::ExternalCaller;
use serde_json::{Value as Json, json};

const DEMO: &str = env!("CARGO_BIN_EXE_gridcraft-plugin-demo");
const NA: Value = Value::Error(CellError::NA);

/// Loads the plugin of a manifest written for one test.
fn load(test: &str, manifest: Json) -> Result<Arc<dyn ExternalCaller>, String> {
    let file = std::env::temp_dir().join(format!("gridcraft-plugin-{}-{test}.json", std::process::id()));
    std::fs::write(&file, manifest.to_string()).unwrap();
    let loaded = gridcraft_plugin::load(&file);
    let _ = std::fs::remove_file(&file);
    loaded
}

fn n(v: f64) -> Value {
    Value::Number(v)
}

#[test]
fn values_cross_whole() {
    let demo = load("values", json!({"command": DEMO})).unwrap();
    let range = Value::from(Array::new(2, 2, vec![n(0.1 + 0.2), Value::text("a"), Value::Empty, NA]).unwrap());
    for v in [n(-1e300), Value::text(""), Value::Bool(true), range] {
        assert_eq!(demo.call("DEMO_ECHO", std::slice::from_ref(&v)), v);
    }
    assert_eq!(demo.call("DEMO_NO_SUCH", &[]), Value::Error(CellError::Name));
}

#[test]
fn objects_live_in_the_plugin_behind_handles() {
    let demo = load("handles", json!({"command": DEMO})).unwrap();
    let handle = demo.call("DEMO_CURVE", &[Value::text("mxn"), n(0.07)]);
    assert!(handle.as_text().is_some_and(|h| h.starts_with("mxn#")), "{handle:?}");
    assert_eq!(demo.call("DEMO_DF", &[handle.clone(), n(2.0)]), n((-0.14f64).exp()));
    // New inputs: a new handle, and the old one is stale instead of answered from the new curve.
    let rebuilt = demo.call("DEMO_CURVE", &[Value::text("mxn"), n(0.08)]);
    assert_ne!(rebuilt, handle);
    assert_eq!(demo.call("DEMO_DF", &[rebuilt]), n((-0.08f64).exp()));
    assert_eq!(demo.call("DEMO_DF", &[handle]), NA);
}

#[test]
fn a_call_past_its_time_limit_is_na_and_the_plugin_rests() {
    let demo = load("slow", json!({"command": DEMO, "timeout_ms": 300})).unwrap();
    assert_eq!(demo.call("DEMO_ECHO", &[n(1.0)]), n(1.0));
    assert_eq!(demo.call("DEMO_SLEEP", &[n(60_000.0)]), NA);
    // It rests: the calls that follow don't each wait for the limit.
    assert_eq!(demo.call("DEMO_ECHO", &[n(1.0)]), NA);
}

#[test]
fn what_is_not_a_plugin_is_refused() {
    let no_program = load("missing", json!({"command": "/nonexistent/gridcraft-no-such-plugin"}));
    assert!(no_program.is_err_and(|e| e.contains("can't start")));
    let other_protocol = load("protocol", json!({"command": DEMO, "args": ["2"]}));
    assert!(other_protocol.is_err_and(|e| e.contains("protocol 2")));
    assert!(load("empty", json!({})).is_err_and(|e| e.contains("command")));
}

#[test]
fn registers_what_the_plugin_describes() {
    load("registry", json!({"command": DEMO})).unwrap();
    let curve = gridcraft_functions::lookup("demo_curve").unwrap();
    assert_eq!((curve.min_args, curve.max_args, curve.volatile, curve.signature), (2, 2, true, "DEMO_CURVE(name, rate)"));
    let df = gridcraft_functions::lookup("DEMO_DF").unwrap();
    assert_eq!((df.min_args, df.max_args, df.volatile, df.signature), (1, 2, false, "DEMO_DF(curve, [years])"));
}
