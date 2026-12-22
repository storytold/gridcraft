//! One isolated interpreter per request; all exits kill and reap it. No shell is involved.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const MAX_FRAME: u64 = 16 << 20;
const MAX_REQUESTS: usize = 100_000;

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[allow(clippy::disallowed_methods)] // Native-only module: the clock cannot trap on wasm.
fn timed<T>(reader: &Receiver<T>, until: Instant, cancelled: &AtomicBool) -> Result<T, String> {
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err("VBA execution cancelled".into());
        }
        let left = until.checked_duration_since(Instant::now()).ok_or("VBA execution timed out")?;
        match reader.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("VBA interpreter disconnected".into()),
        }
    }
}

struct Frame(Vec<u8>);
impl Write for Frame {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) as u64 > MAX_FRAME {
            return Err(std::io::Error::other("VBA frame exceeds 16 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[allow(clippy::disallowed_methods)] // Native-only module: the clock cannot trap on wasm.
fn send(
    writer: &SyncSender<Vec<u8>>,
    acks: &Receiver<Result<(), String>>,
    until: Instant,
    cancelled: &AtomicBool,
    packet: &Value,
) -> Result<(), String> {
    let mut bytes = Frame(Vec::new());
    serde_json::to_writer(&mut bytes, packet).map_err(|e| e.to_string())?;
    bytes.0.push(b'\n');
    writer.try_send(bytes.0).map_err(|_| "interpreter input is unavailable")?;
    timed(acks, until, cancelled)?
}

pub fn request(executable: &Path, method: &str, params: Value, host: impl FnMut(&str, Value) -> Result<Value, String>) -> Result<Value, String> {
    request_timeout(executable, method, params, host, Duration::from_secs(30))
}

fn request_timeout(
    executable: &Path,
    method: &str,
    params: Value,
    host: impl FnMut(&str, Value) -> Result<Value, String>,
    timeout: Duration,
) -> Result<Value, String> {
    request_command(&mut Command::new(executable), method, params, host, timeout, &AtomicBool::new(false))
}

#[allow(clippy::disallowed_methods)] // This process client is compiled only for native targets.
fn request_command(
    command: &mut Command,
    method: &str,
    params: Value,
    mut host: impl FnMut(&str, Value) -> Result<Value, String>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    let mut worker = Worker(
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("cannot start craft-vba: {e}"))?,
    );
    let mut input = worker.0.stdin.take().ok_or("no interpreter input")?;
    let output = worker.0.stdout.take().ok_or("no interpreter output")?;
    let (writer, packets) = sync_channel::<Vec<u8>>(1);
    let (done, acks) = sync_channel(1);
    std::thread::Builder::new()
        .name("vba-writer".into())
        .spawn(move || {
            while let Ok(packet) = packets.recv() {
                let result = input.write_all(&packet).and_then(|()| input.flush()).map_err(|e| e.to_string());
                let failed = result.is_err();
                if done.send(result).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let (tx, rx) = sync_channel(4);
    std::thread::Builder::new()
        .name("vba-reader".into())
        .spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut bytes = Vec::new();
                let read = std::io::Read::take(&mut reader, MAX_FRAME + 1).read_until(b'\n', &mut bytes);
                let msg = match read {
                    Ok(0) => Err("craft-vba closed its output".into()),
                    Ok(_) if bytes.len() as u64 > MAX_FRAME || !bytes.ends_with(b"\n") => {
                        Err("interpreter frame exceeds limit or is incomplete".into())
                    }
                    Ok(_) => serde_json::from_slice(&bytes).map_err(|e| format!("invalid interpreter response: {e}")),
                    Err(e) => Err(format!("interpreter output: {e}")),
                };
                let failed = msg.is_err();
                if tx.send(msg).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut until = Instant::now() + timeout;
    let needs_debug = params.get("debug").is_some_and(|p| !p.is_null());
    let needs_forms = params.get("persistState").and_then(Value::as_bool) == Some(true)
        || method == "macros/forms"
        || params.get("forms").and_then(Value::as_array).is_some_and(|forms| !forms.is_empty())
        || params.get("kind").and_then(Value::as_str) == Some("class");
    for (id, method, params) in [(1, "initialize", json!({"protocolVersion":1,"host":{"id":"gridcraft"}})), (2, method, params)] {
        let packet = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        send(&writer, &acks, until, cancelled, &packet)?;
        let mut answer = None;
        for _ in 0..MAX_REQUESTS {
            let msg: Value = timed(&rx, until, cancelled)??;
            if msg.get("jsonrpc") != Some(&json!("2.0")) {
                return Err("invalid JSON-RPC version".into());
            }
            if let Some(method) = msg.get("method").and_then(Value::as_str) {
                let request_id = msg.get("id").filter(|id| id.is_number() || id.is_string()).ok_or("host request has no valid id")?;
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let waiting = method == "host/debug" || method == "host/userform" && params.get("op").and_then(Value::as_str) == Some("await");
                let before = Instant::now();
                let reply = match host(method, params) {
                    Ok(result) => json!({"jsonrpc":"2.0","id":request_id,"result":result}),
                    Err(message) => json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32000,"message":message}}),
                };
                // Only time explicitly waiting for a UI event is exempt from the CPU/RPC deadline.
                if waiting {
                    until += before.elapsed();
                }
                send(&writer, &acks, until, cancelled, &reply)?;
            } else {
                if msg.get("id") != Some(&json!(id)) {
                    return Err("unexpected interpreter response id".into());
                }
                if let Some(error) = msg.get("error") {
                    return Err(format!("VBA: {error}"));
                }
                answer = Some(msg.get("result").cloned().ok_or("interpreter response has no result")?);
                break;
            }
        }
        let result = answer.ok_or("too many VBA host requests")?;
        if id == 2 {
            return Ok(result);
        }
        if needs_debug && result.pointer("/capabilities/macros/debugger/version").and_then(Value::as_u64) != Some(4) {
            return Err("install the matching craft-vba debugger build".into());
        }
        if needs_forms && result.pointer("/capabilities/macros/userForms/version").and_then(Value::as_u64) != Some(14) {
            return Err("this craft-vba version does not support this UserForms/ListBox protocol; install the matching interpreter build".into());
        }
        if needs_forms && result.pointer("/capabilities/macros/userForms/runtimeState").and_then(Value::as_u64) != Some(22) {
            return Err("install the matching craft-vba runtime checkpoint build (version 21)".into());
        }
        if needs_forms && result.pointer("/capabilities/macros/documentEvents/version").and_then(Value::as_u64) != Some(2) {
            return Err("install the matching craft-vba document events build (version 2)".into());
        }
    }
    Err("no VBA response".into())
}

/// A request awaiting a main-thread host action. Dropping it cancels that action.
pub struct HostCall {
    pub method: String,
    pub params: Value,
    reply: SyncSender<Result<Value, String>>,
}
impl HostCall {
    pub fn respond(self, result: Result<Value, String>) {
        let _ = self.reply.try_send(result);
    }
}
pub enum Update {
    Host(HostCall),
    Finished(Result<Value, String>),
}
/// The worker never borrows the engine. UI frames service bounded host messages explicitly.
pub struct Task {
    updates: Receiver<Update>,
    cancelled: Arc<AtomicBool>,
}
impl Task {
    pub fn start(executable: &Path, method: &str, params: Value) -> Result<Self, String> {
        Self::start_command(Command::new(executable), method.to_string(), params, Duration::from_secs(30))
    }
    fn start_command(mut command: Command, method: String, params: Value, timeout: Duration) -> Result<Self, String> {
        let (tx, updates) = sync_channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        std::thread::Builder::new()
            .name("vba-runtime".into())
            .spawn(move || {
                let result = request_command(
                    &mut command,
                    &method,
                    params,
                    |method, params| {
                        let (reply, response) = sync_channel(1);
                        tx.try_send(Update::Host(HostCall { method: method.to_string(), params, reply }))
                            .map_err(|_| "VBA host unavailable".to_string())?;
                        loop {
                            if stop.load(Ordering::Relaxed) {
                                return Err("VBA execution cancelled".into());
                            }
                            match response.recv_timeout(Duration::from_millis(50)) {
                                Ok(result) => return result,
                                Err(RecvTimeoutError::Timeout) => {}
                                Err(RecvTimeoutError::Disconnected) => return Err("VBA host action abandoned".into()),
                            }
                        }
                    },
                    timeout,
                    &stop,
                );
                let _ = tx.try_send(Update::Finished(result));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { updates, cancelled })
    }
    pub fn poll(&self) -> Option<Update> {
        match self.updates.try_recv() {
            Ok(update) => Some(update),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Update::Finished(Err("VBA worker exited".into()))),
        }
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn script(source: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        // Invoke the installed shell directly; temporary executable files can race with exec.
        let mut command = Command::new("/bin/sh");
        command.args(["-c", source]);
        request_command(&mut command, "macros/list", params, |_, _| Ok(Value::Null), timeout, &AtomicBool::new(false))
    }
    #[test]
    fn older_form_runtime_is_refused_before_running_code() {
        let result = script(
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"userForms":{"version":1}}}}}'
read -r line"#,
            json!({"forms":[{"name":"Entry","controls":["Catalog"]}]}),
            Duration::from_secs(2),
        );
        assert!(result.unwrap_err().contains("matching interpreter build"));
    }
    #[test]
    fn old_checkpoint_runtime_is_refused_before_running_code() {
        let result = script(
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"userForms":{"version":14,"runtimeState":11}}}}}'
read -r line"#,
            json!({"persistState":true}),
            Duration::from_secs(2),
        );
        assert!(result.unwrap_err().contains("checkpoint build (version 21)"));
    }
    #[test]
    fn old_document_events_are_refused() {
        let result = script(
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"userForms":{"version":14,"runtimeState":22}}}}}'
read -r line"#,
            json!({"persistState":true}),
            Duration::from_secs(2),
        );
        assert!(result.unwrap_err().contains("document events build (version 2)"));
    }
    #[test]
    fn old_debugger_is_refused_before_start() {
        let result = script(
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"documentEvents":{"version":2},"userForms":{"version":14,"runtimeState":22}}}}}'
read -r line"#,
            json!({"debug":{"stopOnEntry":true,"breakpoints":[]}}),
            Duration::from_secs(2),
        );
        assert!(result.unwrap_err().contains("matching craft-vba debugger"));
    }
    #[test]
    fn invalid_protocol_and_closed_pipes_return_errors() {
        for _ in 0..20 {
            let error = script(
                r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":9,"result":{}}'
read -r line"#,
                json!({}),
                Duration::from_secs(2),
            )
            .unwrap_err();
            assert_eq!(error, "unexpected interpreter response id");
        }
        assert!(script("exit 0", json!({}), Duration::from_secs(2)).is_err());
    }
    #[test]
    fn blocked_output_and_input_are_both_timed_out() {
        assert!(script("while :; do :; done", json!({}), Duration::from_millis(200)).is_err());
        let error = script(
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
while :; do :; done"#,
            json!({"source":"x".repeat(2<<20)}),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(error.contains("timeout") || error.contains("timed out"), "{error}");
    }
}

#[cfg(all(test, unix))]
mod cooperative_tests {
    use super::*;
    fn await_call(task: &Task) -> Option<Update> {
        for _ in 0..2000 {
            if let Some(update) = task.poll() {
                return Some(update);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }
    fn task(timeout: Duration) -> Result<Task, String> {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"documentEvents":{"version":2},"userForms":{"version":14,"runtimeState":22}}}}}'
read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":"h1","method":"host/userform","params":{"form":"Entry","op":"await"}}'
read -r line
case "$line" in
  *'"error"'*) printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":1,"message":"host refused"}}' ;;
  *) printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{}}' ;;
esac"#,
        ]);
        Task::start_command(command, "macros/run".into(), json!({"persistState":true}), timeout)
    }
    #[test]
    fn paused_debugger_does_not_consume_execution_deadline() {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"macros":{"debugger":{"version":4}}}}}'
read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":"pause","method":"host/debug","params":{"version":1}}'
read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{}}'"#,
        ]);
        let task = Task::start_command(command, "macros/run".into(), json!({"debug":{}}), Duration::from_millis(500)).unwrap();
        let Update::Host(call) = await_call(&task).unwrap() else { panic!("pause expected") };
        std::thread::sleep(Duration::from_millis(650));
        call.respond(Ok(json!({"action":"continue","breakpoints":[]})));
        let Update::Finished(result) = await_call(&task).unwrap() else { panic!("completion expected") };
        assert!(result.is_ok(), "{result:?}");
    }
    #[test]
    fn explicit_ui_wait_pauses_deadline_and_abandoned_host_call_fails() {
        let task = task(Duration::from_millis(250)).unwrap();
        let Update::Host(call) = await_call(&task).unwrap() else {
            panic!("expected host call");
        };
        std::thread::sleep(Duration::from_millis(350));
        call.respond(Ok(json!({"name":"Save_Click"})));
        let Update::Finished(result) = await_call(&task).unwrap() else {
            panic!("expected completion");
        };
        assert!(result.is_ok(), "{result:?}");
        let task = super::cooperative_tests::task(Duration::from_secs(2)).unwrap();
        let Update::Host(call) = await_call(&task).unwrap() else {
            panic!("expected host call");
        };
        drop(call);
        let Update::Finished(result) = await_call(&task).unwrap() else {
            panic!("expected completion");
        };
        assert!(result.is_err());
    }
}
