//! Persistent broker pipes with bounded frames and a deadline covering both writes and reads.
use super::automation::{Error, FRAME, Frame, Result, VERSION};
use serde_json::{Value as Json, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct Client {
    child: ChildGuard,
    writer: SyncSender<Vec<u8>>,
    ack: Receiver<std::result::Result<(), String>>,
    reader: Receiver<std::result::Result<Json, String>>,
    next: u64,
}
#[allow(clippy::disallowed_methods)] // Native-only module; no clock is read on WASM.
fn receive<T>(r: &Receiver<T>, until: Instant) -> Result<T> {
    r.recv_timeout(until.checked_duration_since(Instant::now()).ok_or_else(|| Error::new(462, "COM broker timed out"))?)
        .map_err(|_| Error::new(462, "COM broker disconnected or timed out"))
}
impl Client {
    pub fn start(executable: &Path, allowed: &Json) -> Result<(Self, String)> {
        let mut child = ChildGuard(
            Command::new(executable)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| Error::new(429, format!("Cannot start COM broker: {e}")))?,
        );
        let mut input = child.0.stdin.take().ok_or_else(|| Error::new(429, "COM broker has no input"))?;
        let output = child.0.stdout.take().ok_or_else(|| Error::new(429, "COM broker has no output"))?;
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
        let (acks, ack) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                while let Ok(bytes) = rx.recv() {
                    let result = input.write_all(&bytes).and_then(|_| input.flush()).map_err(|e| e.to_string());
                    let failed = result.is_err();
                    if acks.send(result).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|e| Error::new(429, format!("Cannot start COM writer: {e}")))?;
        let (replies, reader) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let mut output = BufReader::new(output);
                loop {
                    let mut bytes = Vec::new();
                    let result = (|| -> std::result::Result<Json, String> {
                        output.by_ref().take(FRAME as u64 + 1).read_until(b'\n', &mut bytes).map_err(|e| e.to_string())?;
                        if bytes.len() > FRAME || bytes.last() != Some(&b'\n') {
                            return Err("Invalid COM frame".into());
                        }
                        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
                    })();
                    let failed = result.is_err();
                    if replies.send(result).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|e| Error::new(429, format!("Cannot start COM reader: {e}")))?;
        let mut client = Self { child, writer: tx, ack, reader, next: 0 };
        let mut initialize = if allowed.is_array() { json!({"progIds":allowed}) } else { allowed.clone() };
        initialize["op"] = json!("initialize");
        let hello = client.request(initialize)?;
        let platform = hello
            .get("platform")
            .and_then(Json::as_str)
            .filter(|s| s.len() <= 64)
            .ok_or_else(|| Error::new(429, "Invalid COM broker handshake"))?
            .to_string();
        if hello.get("version").and_then(Json::as_u64) != Some(VERSION) {
            return Err(Error::new(429, "COM broker protocol mismatch"));
        }
        Ok((client, platform))
    }
    #[allow(clippy::disallowed_methods)] // Native-only process deadline.
    pub fn request(&mut self, mut p: Json) -> Result<Json> {
        if !p.is_object() {
            return Err(Error::new(5, "COM request must be an object"));
        }
        self.next = self.next.checked_add(1).ok_or_else(|| Error::new(7, "COM request counter exhausted"))?;
        p["v"] = json!(VERSION);
        p["id"] = json!(self.next);
        let mut frame = Frame(Vec::new());
        serde_json::to_writer(&mut frame, &p).map_err(|e| Error::new(7, e.to_string()))?;
        frame.0.push(b'\n');
        let until = Instant::now() + Duration::from_secs(2);
        self.writer.try_send(frame.0).map_err(|_| Error::new(462, "COM broker writer is unavailable"))?;
        receive(&self.ack, until)?.map_err(|e| Error::new(462, e))?;
        let r = receive(&self.reader, until)?.map_err(|e| Error::new(462, e))?;
        if r.get("v").and_then(Json::as_u64) != Some(VERSION) || r.get("id").and_then(Json::as_u64) != Some(self.next) {
            return Err(Error::new(462, "COM broker response does not match request"));
        }
        if let Some(e) = r.get("error") {
            return Err(Error::new(
                e.get("number").and_then(Json::as_i64).and_then(|v| i32::try_from(v).ok()).unwrap_or(440),
                e.get("message").and_then(Json::as_str).unwrap_or("COM failure"),
            ));
        }
        r.get("value").cloned().ok_or_else(|| Error::new(462, "Missing COM broker result"))
    }
    pub fn process_id(&self) -> u32 {
        self.child.0.id()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    struct Script(std::path::PathBuf);
    impl Script {
        fn new(body: &str) -> std::io::Result<Self> {
            let path = std::env::temp_dir().join(format!("gridcraft-com-pipe-{}-{}.sh", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            f.write_all(body.as_bytes())?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
            Ok(Self(path))
        }
    }
    impl Drop for Script {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    #[test]
    fn response_sequences_and_broker_version_are_checked() {
        let script =
            Script::new("#!/bin/sh\nread line\nprintf '%s\\n' '{\"v\":99,\"id\":1,\"value\":{\"version\":1,\"platform\":\"test-fixture\"}}'\n")
                .unwrap();
        assert!(Client::start(&script.0, &json!([])).is_err());
    }
    #[test]
    fn blocked_reads_and_writes_are_timed_out_and_child_is_reaped() {
        let script = Script::new(
            "#!/bin/sh\nread line\nprintf '%s\\n' '{\"v\":1,\"id\":1,\"value\":{\"version\":1,\"platform\":\"test-fixture\"}}'\nexec /bin/sleep 20\n",
        )
        .unwrap();
        for bytes in [1, 900_000] {
            let (mut client, _) = Client::start(&script.0, &json!([])).unwrap();
            let pid = client.process_id();
            assert_eq!(client.request(json!("invalid packet")).unwrap_err().number, 5);
            assert_eq!(client.request(json!({"op":"invoke","padding":"x".repeat(bytes)})).unwrap_err().number, 462);
            drop(client);
            assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        }
    }
}
