//! The connection to a plugin process: newline-delimited JSON-RPC 2.0 over its standard input
//! and output. Reading and writing happen on their own threads, so a plugin that stops reading
//! or never answers costs a timeout, never a hung app. Standard error goes to the log.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use serde_json::Value as Json;

use crate::Manifest;

/// A failed request. `fatal`: the connection can't be trusted any more (the process exited, a
/// timeout left an answer in flight, the stream broke) and is restarted.
#[derive(Debug)]
pub struct RequestError {
    pub message: String,
    pub fatal: bool,
}

/// The host's answer to a plugin's request (protocol 1.1): `Ok(result)` or an error.
pub type HostHandler<'a> = dyn FnMut(&str, &Json) -> Result<Json, HostError> + 'a;

/// A JSON-RPC error the host answers a plugin's request with.
#[derive(Debug)]
pub struct HostError {
    pub code: i64,
    pub message: String,
    pub data: Json,
}

impl HostError {
    /// The plugin asked for a method the host doesn't have.
    pub fn unknown() -> HostError {
        HostError { code: -32601, message: "the host has no such method".into(), data: Json::Null }
    }
}

impl RequestError {
    fn fatal(message: impl Into<String>) -> RequestError {
        RequestError { message: message.into(), fatal: true }
    }
}

/// Why a line could not be queued for a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueFull {
    /// The queue is full, or its byte budget is used up: the plugin isn't reading.
    Busy,
    /// The plugin's input is gone.
    Disconnected,
}

/// A plugin's input queue, bounded by message count and by bytes: a slow transport can otherwise
/// hold the serialized lines of a whole resync (base64 chunks of up to 16 MiB each) in memory.
/// Every admitted line adds its length; the writer subtracts it as it takes the line out.
#[derive(Clone)]
struct Queue {
    tx: SyncSender<Vec<u8>>,
    bytes: Arc<AtomicUsize>,
    budget: usize,
}

impl Queue {
    fn send(&self, bytes: Vec<u8>) -> Result<(), QueueFull> {
        let len = bytes.len();
        let before = self.bytes.fetch_add(len, Ordering::SeqCst);
        if before.saturating_add(len) > self.budget {
            self.bytes.fetch_sub(len, Ordering::SeqCst);
            return Err(QueueFull::Busy);
        }
        match self.tx.try_send(bytes) {
            Ok(()) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                self.bytes.fetch_sub(len, Ordering::SeqCst);
                Err(QueueFull::Busy)
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                self.bytes.fetch_sub(len, Ordering::SeqCst);
                Err(QueueFull::Disconnected)
            }
        }
    }
}

/// Sends lines to a running plugin without waiting for anything (protocol 2: notifications and
/// answers to the plugin's own requests, interleaved with the app's requests).
#[derive(Clone)]
pub struct Notifier(Queue);

impl Notifier {
    /// Sends one JSON-RPC message. Never blocks: a plugin that stopped reading gets an explicit
    /// error instead of the app waiting on it.
    pub fn send(&self, msg: &Json) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(msg).map_err(|e| format!("encoding a message: {e}"))?;
        bytes.push(b'\n');
        match self.0.send(bytes) {
            Ok(()) => Ok(()),
            Err(QueueFull::Busy) => Err("the plugin isn't reading: its input queue is full".to_string()),
            Err(QueueFull::Disconnected) => Err("the plugin stopped reading".to_string()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::Connection;

#[cfg(target_arch = "wasm32")]
pub use web::Connection;

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;

    /// The browser can't start processes: plugins need the desktop app or the CLI.
    pub struct Connection;

    impl Connection {
        /// The browser never starts a process, so there is only generation 0.
        pub fn generation(&self) -> u64 {
            0
        }
        pub fn start(_m: &Manifest, _dir: &Path, _generation: u64, _cancel: Arc<AtomicBool>) -> Result<Connection, String> {
            Err("plugins need the desktop app or the CLI".into())
        }
        pub fn request(&mut self, _method: &str, _params: Json, _timeout: Duration) -> Result<Json, RequestError> {
            Err(RequestError::fatal("plugins need the desktop app or the CLI"))
        }
        pub fn request_with(&mut self, _method: &str, _params: Json, _timeout: Duration, _host: &mut HostHandler<'_>) -> Result<Json, RequestError> {
            Err(RequestError::fatal("plugins need the desktop app or the CLI"))
        }
        pub fn shutdown(&mut self) {}
        pub fn notify(&self, _method: &str, _params: Json) -> Result<(), String> {
            Err("plugins need the desktop app or the CLI".into())
        }
        pub fn sender(&self) -> Option<Notifier> {
            None
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // off wasm only: the clock works here
mod native {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
    use std::time::Instant;

    use crate::push::{self, FloodMeter, Incoming};

    use serde_json::json;

    use super::{Arc, AtomicBool, Duration, HostError, HostHandler, Json, Manifest, Notifier, Path, Queue, QueueFull, RequestError};

    /// Longest line read from a plugin (a large array result fits).
    const MAX_LINE: u64 = 64 << 20;
    const MAX_STDERR_LINE: u64 = 64 << 10;

    /// Messages a plugin may have queued unread before a send reports it: 64 KiB covers the
    /// largest host answer; past it, the writer would block while `notify` keeps succeeding.
    const WRITE_QUEUE: usize = 64;
    /// The writer queue's byte budget: `WRITE_QUEUE` slots of 16 MiB resync chunks would hold
    /// about a gibibyte of serialized lines while a transport stopped reading. A budget matching
    /// the active-request inbox's caps the queue at a few chunks.
    const WRITE_MAX_BYTES: usize = 64 << 20;

    /// Host requests waiting while one request is being answered. A caller that never drains
    /// them (a plugin that keeps asking) must not grow the app's memory without bound.
    const INBOX_QUEUE: usize = 1_024;
    /// The active-request inbox's byte budget: queued `host/…` requests cannot hold more than
    /// this, however many small queue slots remain.
    const INBOX_MAX_BYTES: usize = 64 << 20;

    /// The active-request inbox with a running byte total: every admitted message adds its
    /// serialized line length, the request loop subtracts it as it consumes the message.
    struct Inbox {
        tx: SyncSender<(usize, Result<Json, String>)>,
        bytes: Arc<AtomicUsize>,
        /// The byte budget the queued messages must stay within.
        budget: usize,
    }

    impl Inbox {
        fn send(&self, len: usize, msg: Result<Json, String>) -> bool {
            let before = self.bytes.fetch_add(len, Ordering::SeqCst);
            if before.saturating_add(len) > self.budget {
                self.bytes.fetch_sub(len, Ordering::SeqCst);
                return false;
            }
            match self.tx.try_send((len, msg)) {
                Ok(()) => true,
                Err(_) => {
                    self.bytes.fetch_sub(len, Ordering::SeqCst);
                    false
                }
            }
        }
    }

    pub struct Connection {
        id: String,
        /// Which connection this is (each start of the plugin counts up), so a stale exit event
        /// from a process a replacement replaced can be told apart.
        generation: u64,
        /// The plugin's last lines of standard error, for the message when it exits.
        stderr_tail: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        child: Child,
        to_plugin: Queue,
        from_plugin: Receiver<(usize, Result<Json, String>)>,
        inbox_bytes: Arc<AtomicUsize>,
        next_id: u64,
        /// A request of the app's is waiting for its answer: the plugin's own requests go to it
        /// (protocol 1.1 `host/…`), not to the push queue.
        in_request: std::sync::Arc<AtomicBool>,
        /// Set when the plugin is stopped: a waiting request gives up instead of running to its
        /// timeout, so stopping never waits for the plugin's answer.
        cancel: Arc<AtomicBool>,
    }

    impl Connection {
        /// Which connection this is, for a stale exit event to be told apart.
        pub fn generation(&self) -> u64 {
            self.generation
        }

        pub fn start(m: &Manifest, dir: &Path, generation: u64, cancel: Arc<AtomicBool>) -> Result<Connection, String> {
            let program =
                if m.run.command.contains('/') || m.run.command.contains('\\') { dir.join(&m.run.command) } else { m.run.command.clone().into() };
            let mut child = Command::new(&program)
                .args(&m.run.args)
                .current_dir(dir)
                .env("GRIDCRAFT_PLUGIN_DIR", dir)
                .env("CRAFT_PLUGIN_DIR", dir)
                .env("CRAFT_HOST", crate::HOST_ID)
                .env("GRIDCRAFT_VERSION", env!("CARGO_PKG_VERSION"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("can't start {}: {e}", program.display()))?;
            let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the plugin's standard input and output are not available".into());
            };
            let id = m.id.clone();

            let (to_plugin, outbox) = sync_channel::<Vec<u8>>(WRITE_QUEUE);
            let write_bytes: Arc<AtomicUsize> = Default::default();
            let queue = Queue { tx: to_plugin, bytes: write_bytes.clone(), budget: WRITE_MAX_BYTES };
            let writer = std::thread::Builder::new().name(format!("plugin-{id}-in")).spawn(move || {
                let mut stdin = stdin;
                while let Ok(bytes) = outbox.recv() {
                    write_bytes.fetch_sub(bytes.len(), Ordering::SeqCst);
                    if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                        break;
                    }
                }
            });

            let (inbox_tx, from_plugin) = sync_channel::<(usize, Result<Json, String>)>(INBOX_QUEUE);
            let inbox_bytes: Arc<AtomicUsize> = Default::default();
            let inbox = Inbox { tx: inbox_tx, bytes: inbox_bytes.clone(), budget: INBOX_MAX_BYTES };
            let rid = id.clone();
            let in_request: std::sync::Arc<AtomicBool> = Default::default();
            let busy = in_request.clone();
            let reader_cancel = cancel.clone();
            let reply_tx = queue.clone();
            let reader = std::thread::Builder::new().name(format!("plugin-{id}-out")).spawn(move || {
                let mut out = BufReader::new(stdout);
                let mut line = Vec::new();
                let mut meter = FloodMeter::default();
                let start = Instant::now();
                let mut flooded = false;
                loop {
                    line.clear();
                    match out.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                        Ok(0) => {
                            push::push(&rid, Incoming::Exited { why: "the plugin exited".into(), generation }, generation);
                            let _ = inbox.send(0, Err("the plugin exited".into()));
                            break;
                        }
                        Ok(_) if !line.ends_with(b"\n") && line.len() as u64 >= MAX_LINE => {
                            push::push(&rid, Incoming::Exited { why: "the plugin sent a message larger than 64 MiB".into(), generation }, generation);
                            let _ = inbox.send(0, Err("the plugin sent a message larger than 64 MiB".into()));
                            break;
                        }
                        Ok(_) => match serde_json::from_slice::<Json>(&line) {
                            Ok(msg) => {
                                let method = msg.get("method").and_then(Json::as_str);
                                // A busy macro's `host/log` request would wait for the main loop,
                                // which is blocked by that macro. It needs no workbook state, so
                                // answer it from here; a plain notification still goes on.
                                if busy.load(Ordering::SeqCst) && method == Some("host/log") && msg.get("id").is_some() {
                                    if meter.hit(start.elapsed().as_secs()) {
                                        log::warn!("plugin {rid}: more than {} messages a second: stopped", push::FLOOD_RATE);
                                        flooded = true;
                                        push::flood(&rid, generation);
                                        continue;
                                    }
                                    let text = msg.get("params").and_then(|p| p.get("text")).and_then(Json::as_str).unwrap_or("");
                                    log::info!("plugin {rid}: {}", text.chars().take(4000).collect::<String>());
                                    let answer =
                                        serde_json::json!({"jsonrpc": "2.0", "id": msg.get("id").cloned().unwrap_or(Json::Null), "result": {}});
                                    if let Ok(mut bytes) = serde_json::to_vec(&answer) {
                                        bytes.push(b'\n');
                                        let _ = reply_tx.send(bytes);
                                    }
                                    continue;
                                }
                                // A busy macro's `host/functions/invalidate` request also cannot
                                // wait for the main loop. Invalidation is safe from any thread, so
                                // answer it here; a notification still invalidates without a reply.
                                if busy.load(Ordering::SeqCst) && method == Some("host/functions/invalidate") {
                                    if meter.hit(start.elapsed().as_secs()) {
                                        log::warn!("plugin {rid}: more than {} messages a second: stopped", push::FLOOD_RATE);
                                        flooded = true;
                                        push::flood(&rid, generation);
                                        continue;
                                    }
                                    let params = msg.get("params").cloned().unwrap_or(Json::Null);
                                    let answer = crate::invalidate_request(&rid, &params);
                                    if let Some(id) = msg.get("id") {
                                        let reply = match answer {
                                            Ok(result) => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}),
                                            Err(e) => serde_json::json!({
                                                "jsonrpc": "2.0", "id": id,
                                                "error": {"code": e.code, "message": e.message, "data": e.data}
                                            }),
                                        };
                                        if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                                            bytes.push(b'\n');
                                            let _ = reply_tx.send(bytes);
                                        }
                                    }
                                    continue;
                                }
                                // `host/log` is an anytime request even while an app request is in
                                // flight: it belongs on the main loop, not in the active request's
                                // reply inbox (protocol 1.1 calls stay). `host/message` belongs to
                                // the request that is busy (a macro or event), which shows it.
                                let anytime = method.is_some_and(|m| matches!(m, "host/log"));
                                // Protocol 2: what the plugin says on its own goes to the app's
                                // main loop; other `host/…` requests during an app request are
                                // answered by that request.
                                let pushed = method.is_some_and(|m| m.starts_with("collab/") || anytime || !busy.load(Ordering::SeqCst));
                                if pushed {
                                    if flooded {
                                        continue;
                                    }
                                    if line.len() > push::MAX_PUSH_LINE {
                                        log::warn!("plugin {rid}: dropped a message of {} bytes (at most 16 MiB)", line.len());
                                        push::push(&rid, Incoming::Overlong, generation);
                                        continue;
                                    }
                                    if meter.hit(start.elapsed().as_secs()) {
                                        log::warn!("plugin {rid}: more than {} messages a second: stopped", push::FLOOD_RATE);
                                        flooded = true;
                                        push::flood(&rid, generation);
                                        continue;
                                    }
                                    push::push(&rid, Incoming::Message(msg), generation);
                                } else if !inbox.send(line.len(), Ok(msg)) {
                                    let why = "the plugin sent too many requests while the host was busy".to_string();
                                    push::push(&rid, Incoming::Exited { why: why.clone(), generation }, generation);
                                    reader_cancel.store(true, Ordering::Relaxed);
                                    break;
                                }
                            }
                            Err(_) => {
                                let text = String::from_utf8_lossy(&line);
                                if !text.trim().is_empty() {
                                    let shown: String = text.trim().chars().take(300).collect();
                                    log::warn!("plugin {rid}: ignored a line that is not JSON: {shown}");
                                }
                            }
                        },
                        Err(e) => {
                            push::push(&rid, Incoming::Exited { why: format!("reading from the plugin: {e}"), generation }, generation);
                            let _ = inbox.send(0, Err(format!("reading from the plugin: {e}")));
                            break;
                        }
                    }
                }
            });

            let stderr_tail: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
            if let Some(stderr) = child.stderr.take() {
                let eid = id.clone();
                let tail = stderr_tail.clone();
                let _ = std::thread::Builder::new().name(format!("plugin-{id}-err")).spawn(move || {
                    let mut err = BufReader::new(stderr);
                    let mut line = Vec::new();
                    loop {
                        line.clear();
                        match err.by_ref().take(MAX_STDERR_LINE).read_until(b'\n', &mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let text = String::from_utf8_lossy(&line).trim_end().to_string();
                                log::info!("plugin {eid}: {text}");
                                let mut t = match tail.lock() {
                                    Ok(g) => g,
                                    Err(p) => p.into_inner(),
                                };
                                if t.len() >= 3 {
                                    t.remove(0);
                                }
                                t.push(text.chars().take(300).collect());
                            }
                        }
                    }
                });
            }

            if writer.is_err() || reader.is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return Err("can't start the plugin's I/O threads".into());
            }
            Ok(Connection { id, generation, stderr_tail, child, to_plugin: queue, from_plugin, inbox_bytes, next_id: 1, in_request, cancel })
        }

        pub fn request(&mut self, method: &str, params: Json, timeout: Duration) -> Result<Json, RequestError> {
            self.request_with(method, params, timeout, &mut |_, _| Err(HostError::unknown()))
        }

        /// [`Connection::request`], answering the plugin's own requests (protocol 1.1: `host/…`)
        /// with `host` while it works. Each answer starts the timeout again: a macro that keeps
        /// calling the host is working, not hung.
        pub fn request_with(&mut self, method: &str, params: Json, timeout: Duration, host: &mut HostHandler<'_>) -> Result<Json, RequestError> {
            self.in_request.store(true, Ordering::SeqCst);
            let r = self.request_inner(method, params, timeout, host);
            self.in_request.store(false, Ordering::SeqCst);
            r
        }

        /// Sends a notification (no answer expected), interleaved with requests.
        pub fn notify(&self, method: &str, params: Json) -> Result<(), String> {
            Notifier(self.to_plugin.clone()).send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
        }

        /// One line to the plugin, without waiting for it to read: a full queue is an explicit
        /// error, not a blocked app thread.
        fn send_to_plugin(&self, bytes: Vec<u8>) -> Result<(), RequestError> {
            match self.to_plugin.send(bytes) {
                Ok(()) => Ok(()),
                Err(QueueFull::Busy) => Err(RequestError::fatal("the plugin isn't reading: its input queue is full")),
                Err(QueueFull::Disconnected) => Err(RequestError::fatal("the plugin stopped reading")),
            }
        }

        /// A handle that sends to this plugin from anywhere, without the connection.
        pub fn sender(&self) -> Option<Notifier> {
            Some(Notifier(self.to_plugin.clone()))
        }

        fn request_inner(&mut self, method: &str, params: Json, timeout: Duration, host: &mut HostHandler<'_>) -> Result<Json, RequestError> {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            let mut bytes = serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
                .map_err(|e| RequestError::fatal(format!("encoding the request: {e}")))?;
            bytes.push(b'\n');
            self.send_to_plugin(bytes)?;
            // Two clocks: the request's own overall deadline (host calls don't extend it — a
            // plugin that keeps asking but never answers is hung), and an inactivity window the
            // productive host calls keep open. Both bounded.
            let overall = Instant::now() + timeout;
            let mut idle = overall;
            loop {
                // Check both clocks before taking a message: a busy plugin can keep the inbox
                // full after the deadline, and a reply arriving after cancellation is no answer.
                if self.cancel.load(Ordering::Relaxed) {
                    return Err(RequestError::fatal("the plugin was stopped"));
                }
                if Instant::now() >= overall {
                    return Err(RequestError::fatal(format!("{method} took longer than {} ms", timeout.as_millis())));
                }
                let left = overall.min(idle).saturating_duration_since(Instant::now());
                // Wait in short slices, so a stop is noticed without waiting for the timeout.
                let wait = left.min(Duration::from_millis(25));
                let msg = match self.from_plugin.recv_timeout(wait) {
                    Ok((len, Ok(msg))) => {
                        self.inbox_bytes.fetch_sub(len, Ordering::SeqCst);
                        if self.cancel.load(Ordering::Relaxed) {
                            return Err(RequestError::fatal("the plugin was stopped"));
                        }
                        if Instant::now() >= overall {
                            return Err(RequestError::fatal(format!("{method} took longer than {} ms", timeout.as_millis())));
                        }
                        msg
                    }
                    Ok((len, Err(e))) => {
                        self.inbox_bytes.fetch_sub(len, Ordering::SeqCst);
                        return Err(RequestError::fatal(self.with_stderr(e)));
                    }
                    Err(RecvTimeoutError::Timeout) if self.cancel.load(Ordering::Relaxed) => {
                        return Err(RequestError::fatal("the plugin was stopped"));
                    }
                    Err(RecvTimeoutError::Timeout) if wait >= left => {
                        let what = if Instant::now() >= overall { "took longer than" } else { "went silent for" };
                        return Err(RequestError::fatal(format!("{method} {what} {} ms", timeout.as_millis())));
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return Err(RequestError::fatal("the plugin exited")),
                };
                if let Some(call) = msg.get("method").and_then(Json::as_str) {
                    // The plugin asks the host something while it works (or notifies it).
                    let answer = host(call, msg.get("params").unwrap_or(&Json::Null));
                    if let Some(rid) = msg.get("id") {
                        let reply = match answer {
                            Ok(result) => json!({"jsonrpc": "2.0", "id": rid, "result": result}),
                            Err(e) => json!({"jsonrpc": "2.0", "id": rid, "error": {"code": e.code, "message": e.message, "data": e.data}}),
                        };
                        let mut bytes = serde_json::to_vec(&reply).map_err(|e| RequestError::fatal(format!("encoding an answer: {e}")))?;
                        bytes.push(b'\n');
                        self.send_to_plugin(bytes)?;
                    }
                    idle = Instant::now() + timeout;
                    continue;
                }
                if msg.get("id").and_then(Json::as_u64) != Some(id) {
                    log::debug!("plugin {}: ignored message {msg}", self.id);
                    continue;
                }
                if let Some(err) = msg.get("error") {
                    let text = err.get("message").and_then(Json::as_str).map(str::to_string).unwrap_or_else(|| err.to_string());
                    return Err(RequestError { message: text, fatal: false });
                }
                let Some(result) = msg.get("result") else {
                    return Err(RequestError { message: "a reply needs `result` or `error`".into(), fatal: false });
                };
                return Ok(result.clone());
            }
        }

        /// `message`, then what the plugin last wrote to standard error (why it exited, say).
        fn with_stderr(&self, message: String) -> String {
            // Give the error reader a moment to catch the process's last words.
            std::thread::sleep(Duration::from_millis(50));
            let tail = match self.stderr_tail.lock() {
                Ok(g) => g.join(" / "),
                Err(p) => p.into_inner().join(" / "),
            };
            if tail.is_empty() { message } else { format!("{message}: {tail}") }
        }

        /// Asks the plugin to exit, then makes sure it has.
        pub fn shutdown(&mut self) {
            let _ = self.to_plugin.send(b"{\"jsonrpc\":\"2.0\",\"method\":\"shutdown\"}\n".to_vec());
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Connection {
        fn drop(&mut self) {
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The active-request inbox holds messages by count and by bytes: a plugin that asks
        /// many big questions cannot fill the app's memory.
        #[test]
        fn the_active_request_inbox_is_bounded_by_bytes() {
            let (tx, rx) = sync_channel::<(usize, Result<Json, String>)>(16);
            let bytes = Arc::new(AtomicUsize::new(0));
            let inbox = Inbox { tx, bytes: bytes.clone(), budget: 100 };
            assert!(inbox.send(60, Ok(Json::Null)), "a message within the budget is queued");
            assert_eq!(bytes.load(Ordering::SeqCst), 60, "the queued bytes are counted");
            assert!(!inbox.send(60, Ok(Json::Null)), "a message past the byte budget is refused");
            assert_eq!(bytes.load(Ordering::SeqCst), 60, "a refused message leaves no bytes behind");
            // Consuming a message frees its bytes again.
            let (len, _) = rx.try_recv().unwrap();
            bytes.fetch_sub(len, Ordering::SeqCst);
            assert!(inbox.send(60, Ok(Json::Null)), "the freed bytes take the next message");
            assert_eq!(bytes.load(Ordering::SeqCst), 60);
        }

        /// The writer queue holds lines by count and by bytes: a transport that stopped reading
        /// cannot make the app hold the serialized lines of a whole resync.
        #[test]
        fn the_writer_queue_is_bounded_by_bytes() {
            let (tx, rx) = sync_channel::<Vec<u8>>(16);
            let bytes: Arc<AtomicUsize> = Default::default();
            let queue = Queue { tx, bytes: bytes.clone(), budget: 100 };
            assert!(queue.send(vec![0u8; 60]).is_ok(), "a line within the budget is queued");
            assert_eq!(bytes.load(Ordering::SeqCst), 60, "the queued bytes are counted");
            assert_eq!(queue.send(vec![0u8; 60]), Err(QueueFull::Busy), "a line past the byte budget is refused");
            assert_eq!(bytes.load(Ordering::SeqCst), 60, "a refused line leaves no bytes behind");
            // The writer taking a line out releases its bytes.
            let line = rx.try_recv().unwrap();
            bytes.fetch_sub(line.len(), Ordering::SeqCst);
            assert!(queue.send(vec![0u8; 60]).is_ok(), "the freed bytes take the next line");
            assert_eq!(bytes.load(Ordering::SeqCst), 60);
        }
    }
}
