//! Plugins: worksheet functions served by a helper process (`docs/plugins.md`).
//!
//! A manifest file names a program. It is started once, describes its functions, and from then
//! on answers one JSON line per call. The functions are registered with `gridcraft_functions`,
//! so formulas use them as they use built-in ones.
//!
//! A plugin is a child process, which the browser doesn't have: on wasm32 the crate is empty.
#![cfg(not(target_arch = "wasm32"))]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gridcraft_core::{CellError, Value};
use gridcraft_functions::{ExternalCaller, ExternalSpec, register_external};
use serde_json::{Value as Json, json};

mod codec;

const PROTOCOL: u64 = 1;
/// The longest line a plugin may answer with.
const MAX_LINE: u64 = 16 << 20;
/// After a failure a plugin is left alone this long and its functions are `#N/A` meanwhile:
/// a recalculation of ten thousand cells must not wait ten thousand time limits.
const REST: Duration = Duration::from_secs(5);

/// What a manifest declares: `{"command": "bin/plugin", "args": [], "timeout_ms": 30000}`.
struct Manifest {
    command: PathBuf,
    args: Vec<String>,
    /// The time limit of one call.
    limit: Duration,
}

fn read_manifest(path: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let json: Json = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut command = PathBuf::from(json["command"].as_str().ok_or("no `command`")?);
    // `bin/plugin` is relative to the manifest's folder; `plugin` alone is looked up on PATH.
    if let Some(dir) = path.parent().filter(|_| command.is_relative() && command.components().count() > 1) {
        command = dir.join(command);
    }
    let args = json["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect();
    Ok(Manifest { command, args, limit: Duration::from_millis(json["timeout_ms"].as_u64().unwrap_or(30_000)) })
}

/// Kills and reaps the child when dropped, so no path leaves a stray or zombie process.
struct Reaper(Child);

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A running plugin. A thread owns its pipes, so a plugin that stops reading or writing can't
/// hold a call past its time limit: the caller waits on a channel. Dropping the `Proc` kills the
/// process, which ends the thread.
struct Proc {
    requests: Sender<String>,
    answers: Receiver<Vec<u8>>,
    _child: Reaper,
}

impl Proc {
    fn spawn(m: &Manifest) -> Result<Proc, String> {
        let failed = |e: std::io::Error| format!("can't start `{}`: {e}", m.command.display());
        let mut child = Reaper(Command::new(&m.command).args(&m.args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(failed)?);
        let (Some(mut stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else { return Err("no pipes".into()) };
        let (requests, outgoing) = mpsc::channel::<String>();
        let (incoming, answers) = mpsc::channel();
        let serve = move || {
            let mut stdout = BufReader::new(stdout);
            for request in outgoing {
                let mut line = Vec::new();
                let read = writeln!(stdin, "{request}")
                    .and_then(|()| stdin.flush())
                    .and_then(|()| (&mut stdout).take(MAX_LINE).read_until(b'\n', &mut line));
                // A broken pipe, the end of the output or a line past the limit: the plugin is done.
                if read.is_err() || line.last() != Some(&b'\n') || incoming.send(line).is_err() {
                    break;
                }
            }
        };
        std::thread::Builder::new().name("gridcraft-plugin".into()).spawn(serve).map_err(failed)?;
        Ok(Proc { requests, answers, _child: child })
    }

    fn ask(&self, request: Json, limit: Duration) -> Result<Json, String> {
        self.requests.send(request.to_string()).map_err(|_| "it stopped")?;
        match self.answers.recv_timeout(limit) {
            Ok(line) => serde_json::from_slice(&line).map_err(|e| format!("its answer isn't JSON: {e}")),
            Err(RecvTimeoutError::Timeout) => Err(format!("no answer within {} ms", limit.as_millis())),
            Err(RecvTimeoutError::Disconnected) => Err("it stopped".into()),
        }
    }
}

struct Plugin {
    manifest: Manifest,
    /// The process, `None` once it has failed, and until when the plugin rests after a failure.
    state: Mutex<(Option<Proc>, Option<Instant>)>,
}

impl ExternalCaller for Plugin {
    /// Returns within the time limit. A failure is `#N/A`, and the next call after the rest
    /// starts the program again.
    #[allow(clippy::disallowed_methods)] // the crate isn't built for wasm, where the clock traps
    fn call(&self, name: &str, args: &[Value]) -> Value {
        // The state is replaced whole, so a panic can't leave it half-written.
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.1.is_some_and(|until| Instant::now() < until) {
            return Value::Error(CellError::NA);
        }
        let request = json!({"call": name, "args": args.iter().map(codec::to_json).collect::<Vec<Json>>()});
        let proc = match &mut state.0 {
            Some(proc) => Ok(proc),
            stopped => Proc::spawn(&self.manifest).map(|proc| stopped.insert(proc)),
        };
        match proc.and_then(|proc| proc.ask(request, self.manifest.limit)) {
            Ok(answer) => codec::from_json(&answer),
            Err(e) => {
                log::warn!("plugin `{}`: {name}: {e}; its functions are #N/A for {} s", self.manifest.command.display(), REST.as_secs());
                // Dropping the process kills it: what it writes after a time-out can't be matched to a call.
                *state = (None, Some(Instant::now() + REST));
                Value::Error(CellError::NA)
            }
        }
    }
}

/// One function of a description: `{"name", "summary", "args": [{"name", "optional"}], "volatile"}`.
fn spec(f: &Json) -> ExternalSpec {
    let name = f["name"].as_str().unwrap_or_default().to_string();
    let args = f["args"].as_array().map(Vec::as_slice).unwrap_or_default();
    let optional = |a: &Json| a["optional"].as_bool() == Some(true);
    let label = |a: &Json| {
        let name = a["name"].as_str().unwrap_or("value");
        if optional(a) { format!("[{name}]") } else { name.to_string() }
    };
    ExternalSpec {
        signature: format!("{name}({})", args.iter().map(label).collect::<Vec<_>>().join(", ")),
        description: f["summary"].as_str().unwrap_or_default().to_string(),
        // Optional arguments are the trailing ones.
        min_args: args.iter().rposition(|a| !optional(a)).map_or(0, |last| last + 1),
        max_args: args.len(),
        volatile: f["volatile"].as_bool() == Some(true),
        name,
    }
}

/// Starts the plugin that a manifest file declares and registers its functions.
pub fn load(manifest: &Path) -> Result<Arc<dyn ExternalCaller>, String> {
    let start = || {
        let manifest = read_manifest(manifest)?;
        let proc = Proc::spawn(&manifest)?;
        let described = proc.ask(json!({"describe": PROTOCOL}), manifest.limit)?;
        if described["protocol"].as_u64() != Some(PROTOCOL) {
            return Err(format!("it speaks protocol {}, and this GridCraft protocol {PROTOCOL}", described["protocol"]));
        }
        let specs = described["functions"].as_array().ok_or("it describes no `functions`")?.iter().map(spec).collect();
        let plugin = Arc::new(Plugin { manifest, state: Mutex::new((Some(proc), None)) });
        Ok((register_external(specs, plugin.clone()), plugin))
    };
    let (refused, plugin) = start().map_err(|e: String| format!("plugin {}: {e}", manifest.display()))?;
    if !refused.is_empty() {
        log::warn!("plugin {}: not registered (the name is taken or isn't a plain identifier): {}", manifest.display(), refused.join(", "));
    }
    Ok(plugin)
}

/// Loads the `*.json` manifests of a folder, in name order, and returns what failed. One that
/// fails doesn't stop the others; a folder that doesn't exist declares none.
pub fn load_dir(dir: &Path) -> Vec<String> {
    let mut manifests: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    manifests.sort();
    manifests.iter().filter_map(|m| load(m).err()).collect()
}
