//! The reference plugin (`docs/plugins.md`), which the host's tests run against. It keeps flat
//! discount curves behind handles: `DEMO_CURVE` builds one and `DEMO_DF` reads it.

use std::collections::HashMap;
use std::io::Write;

use serde_json::{Value as Json, json};

fn main() {
    // The tests pass a protocol number to claim, one that the host doesn't speak.
    let protocol: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut curves: HashMap<String, (String, f64)> = HashMap::new();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let request: Json = serde_json::from_str(&line).unwrap_or_default();
        let args = &request["args"];
        let answer = match request["call"].as_str() {
            None => json!({"protocol": protocol, "functions": [
                {"name": "DEMO_CURVE", "summary": "Builds a flat discount curve and returns its handle.", "volatile": true,
                 "args": [{"name": "name"}, {"name": "rate"}]},
                {"name": "DEMO_DF", "summary": "A curve's discount factor at a time in years (1 if omitted).",
                 "args": [{"name": "curve"}, {"name": "years", "optional": true}]},
                {"name": "DEMO_ECHO", "summary": "Its argument.", "args": [{"name": "value"}]},
                {"name": "DEMO_SLEEP", "summary": "Answers after some milliseconds.", "args": [{"name": "ms"}]}]}),
            Some("DEMO_CURVE") => match (args[0].as_str(), args[1].as_f64()) {
                (Some(name), Some(rate)) => {
                    // The handle carries a hash of the inputs: new inputs give a new text, so
                    // every cell that takes the handle is calculated again.
                    let handle = format!("{name}#{:08x}", (rate.to_bits() >> 32) ^ (rate.to_bits() & 0xffff_ffff));
                    curves.insert(name.to_string(), (handle.clone(), rate));
                    json!(handle)
                }
                _ => json!({"e": "#VALUE!"}),
            },
            // A handle that isn't the curve now under its name is stale: an error, never another curve.
            Some("DEMO_DF") => match args[0].as_str().and_then(|h| curves.get(h.split('#').next()?).filter(|c| c.0 == h)) {
                Some((_, rate)) => json!((-rate * args[1].as_f64().unwrap_or(1.0)).exp()),
                None => json!({"e": "#N/A"}),
            },
            Some("DEMO_ECHO") => args[0].clone(),
            Some("DEMO_SLEEP") => {
                std::thread::sleep(std::time::Duration::try_from_secs_f64(args[0].as_f64().unwrap_or(0.0) / 1000.0).unwrap_or_default());
                json!(true)
            }
            Some(_) => json!({"e": "#NAME?"}),
        };
        if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() {
            return;
        }
    }
}
