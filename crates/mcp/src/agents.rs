//! Agents in the open window: GridCraft's side of the ArtCraft Launcher's switch.
//!
//! While the launcher's *Settings › AI agents* switch names GridCraft (behind the suite's `AI-MCP`
//! flag), the desktop app serves its control channel on loopback and publishes where in its
//! settings folder (`craft_automation::agents::AgentLink`). Plain `gridcraft-cli mcp` reads that
//! file on every tool call ([`LiveBackend`], over the shared `craft_control::agents::Live`), so an
//! MCP client's configuration holds no port and no token, and the app may start, quit or move to
//! another port while the client stays connected. Adding GridCraft to MCP clients is the
//! launcher's job (one entry for every Craft app); GridCraft writes no client configuration.
//!
//! What is GridCraft's here: its launcher id, its agent settings file ([`SETTINGS_FILE`]), its
//! window client ([`Window`], which authenticates the app before it proves it holds the token)
//! and its headless session ([`Headless`] with the agent folders as automation roots).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use craft_automation::security::{self, ProofRole};
use craft_control::agents::{self as shared, AgentFolders, AgentSettings, Consent, HeadlessFolders, Route, WhenAppClosed};
use gridcraft_engine::file_access::AutomationRoots;
use serde_json::{Value, json};

use crate::backend::Backend;
use crate::headless::Headless;

/// The id the ArtCraft Launcher's app list names GridCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "gridcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/GridCraft`).
pub const APP_NAME: &str = "GridCraft";
/// The desktop app's file name beside the CLI (without `.exe`).
pub const APP_EXE: &str = "gridcraft";
/// The agent settings in the settings folder: `{"controlPort", "readRoot", "writeRoot",
/// "whenAppClosed", "allowAgentControl"}` (`craft_control::agents::AgentSettings`). The app writes it
/// when they change, so `gridcraft-cli mcp` reads the current choice on every tool call.
pub const SETTINGS_FILE: &str = "agents.json";
/// The method the `agent_folders` tool calls: the folders this session's file commands may use.
pub const FOLDERS_METHOD: &str = "agent.folders";

/// The largest settings file read; the settings are a few short strings.
const MAX_SETTINGS_FILE: u64 = 64 * 1024;

/// GridCraft's settings folder for the platform `platform` (`std::env::consts::OS`), with
/// environment variables from `env`: `%APPDATA%\GridCraft`, `~/Library/Application Support/GridCraft`,
/// else `$XDG_CONFIG_HOME/gridcraft` (`~/.config/gridcraft`). The desktop app keeps `ui.json`,
/// `prefs.json` and its agent files there; `gridcraft-cli mcp` looks for the open window there.
pub fn settings_dir_for(platform: &str, env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    match platform {
        "macos" => env("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/GridCraft")),
        "windows" => env("APPDATA").map(|a| PathBuf::from(a).join("GridCraft")),
        _ => env("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join("gridcraft")),
    }
}

/// [`settings_dir_for`] this system.
pub fn settings_dir() -> Option<PathBuf> {
    settings_dir_for(std::env::consts::OS, &|key| std::env::var_os(key))
}

/// The agent settings saved in `dir`; the defaults when nothing is saved or the file can't be
/// read, so neither the app nor the CLI fails over them. One bad value resets only itself.
pub fn read_settings(dir: &Path) -> AgentSettings {
    let Ok(file) = std::fs::File::open(dir.join(SETTINGS_FILE)) else { return AgentSettings::default() };
    let mut text = String::new();
    if file.take(MAX_SETTINGS_FILE + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_SETTINGS_FILE {
        return AgentSettings::default();
    }
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else { return AgentSettings::default() };
    let mut settings = AgentSettings::default();
    for (key, value) in saved {
        let mut one = serde_json::to_value(&settings).unwrap_or_default();
        if let Some(o) = one.as_object_mut()
            && o.contains_key(&key)
        {
            o.insert(key, value);
            if let Ok(next) = serde_json::from_value(one) {
                settings = next;
            }
        }
    }
    settings
}

/// Saves `settings` in `dir` (created when missing), replacing the file in one step so a
/// `gridcraft-cli mcp` reading it at the same time sees the old or the new settings, never half.
pub fn write_settings(dir: &Path, settings: &AgentSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    let partial = dir.join(format!("{SETTINGS_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, dir.join(SETTINGS_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

/// Whether the person lets agents use GridCraft now: with the suite's `AI-MCP` flag, the
/// launcher's switch. GridCraft had no agent consent of its own before the switch, so without the
/// flag agents get a headless session, as `mcp` always gave them.
pub fn allowed_now() -> bool {
    shared::agents_allowed(shared::mcp_flag(), shared::launcher_allows(LAUNCHER_APP_ID), false)
}

/// The automation roots for `folders`: what a session with these folders may open and save. A
/// direction without a folder is refused, and so is everything when there is no folder at all.
pub fn roots_for(folders: &AgentFolders) -> Result<Arc<AutomationRoots>, String> {
    Ok(AutomationRoots::new(folders.read.as_deref(), folders.write.as_deref())?.unwrap_or_else(AutomationRoots::none))
}

/// The `agent_folders` answer for these roots.
pub fn folders_answer(roots: Option<&AutomationRoots>) -> Value {
    match roots {
        Some(roots) => {
            let mut folders = AgentFolders::default();
            folders.read = roots.read_root().map(Path::to_path_buf);
            folders.write = roots.write_root().map(Path::to_path_buf);
            shared::folders_answer(&folders)
        }
        // A session started with no automation roots (`--headless` without them, or with the
        // agents switch off) isn't confined: say so rather than claim it has no folders.
        None => json!({
            "read_folder": null,
            "write_folder": null,
            "unrestricted": true,
            "note": "This session was started without automation roots: its file commands open and save wherever the user can.",
        }),
    }
}

// ---- The open window ---------------------------------------------------------------------------

/// How long connecting to the window may take: it is on loopback.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
/// How long a reply may take: the app's own deadline (60 s) plus a margin, so its timeout error
/// arrives first.
const CALL_TIMEOUT: Duration = Duration::from_secs(65);
/// Longest reply line read from the app.
const MAX_REPLY: u64 = 256 * 1024 * 1024;

/// A client that opens a fresh authenticated connection for each request to the open window. The app proves it holds the token first
/// (`auth.challenge`), then the client answers with its own proof: the token never crosses the
/// wire, and a program that took a stale port learns nothing derived from it.
pub struct Window {
    addr: SocketAddr,
    token: String,
    next_id: u64,
}

impl Window {
    /// A client for the window on `127.0.0.1:port` with `token`. It only stores them: each call
    /// opens and authenticates its own connection.
    pub fn new(port: u16, token: String) -> Self {
        Self { addr: SocketAddr::from(([127, 0, 0, 1], port)), token, next_id: 1 }
    }

    /// Checks reachability and the challenge handshake without keeping a socket idle.
    pub fn connect(&self) -> Result<(), String> {
        self.open_connection().map(drop).map_err(AttemptError::message)
    }

    /// Checks only that something accepts connections on the window's port, without the
    /// handshake: the first call authenticates anyway.
    fn reachable(&self) -> Result<(), String> {
        self.tcp_connect().map(drop).map_err(AttemptError::message)
    }

    fn tcp_connect(&self) -> Result<TcpStream, AttemptError> {
        TcpStream::connect_timeout(&self.addr, CONNECT_TIMEOUT)
            .map_err(|e| AttemptError::Unsent(format!("could not connect to the GridCraft window ({e})")))
    }

    fn open_connection(&self) -> Result<(BufReader<TcpStream>, TcpStream), AttemptError> {
        let stream = self.tcp_connect()?;
        stream.set_nodelay(true).ok();
        let setup_error = |e: io::Error| AttemptError::Unsent(e.to_string());
        stream.set_read_timeout(Some(CALL_TIMEOUT)).map_err(setup_error)?;
        stream.set_write_timeout(Some(CALL_TIMEOUT)).map_err(setup_error)?;
        let mut conn = (BufReader::new(stream.try_clone().map_err(setup_error)?), stream);
        self.authenticate(&mut conn)
            .map_err(|e| AttemptError::Handshake(format!("the GridCraft window handshake failed ({e}); the command was not sent")))?;
        Ok(conn)
    }

    fn authenticate(&self, conn: &mut (BufReader<TcpStream>, TcpStream)) -> Result<(), String> {
        let client_nonce = security::generate_nonce().map_err(|e| e.to_string())?;
        let challenge = round_trip(conn, 0, &request_line(0, security::CHALLENGE_METHOD, json!({"clientNonce": client_nonce})))
            .map_err(AttemptError::message)?
            .map_err(|e| format!("{} refused challenge authentication ({e}); the control token was not used", self.addr))?;
        let field = |key: &str| challenge.get(key).and_then(Value::as_str).filter(|v| security::is_hex256(v)).map(str::to_owned);
        let (Some(server_nonce), Some(server_proof)) = (field("serverNonce"), field("serverProof")) else {
            return Err(format!("{} answered the challenge without a proof; the control token was not used", self.addr));
        };
        if !security::proof_matches(&self.token, ProofRole::Server, &client_nonce, &server_nonce, &server_proof) {
            return Err(format!("{} could not prove it holds GridCraft's agent token; nothing was sent to it", self.addr));
        }
        let proof = security::handshake_proof(&self.token, ProofRole::Client, &client_nonce, &server_nonce).map_err(|e| e.to_string())?;
        round_trip(conn, 0, &request_line(0, security::AUTH_METHOD, json!({"proof": proof})))
            .map_err(AttemptError::message)?
            .map_err(|e| format!("GridCraft refused the agent token: {e}"))?;
        Ok(())
    }
}

enum AttemptError {
    Unsent(String),
    Handshake(String),
    OutcomeUnknown(String),
}

impl AttemptError {
    fn message(self) -> String {
        match self {
            Self::Unsent(message) | Self::Handshake(message) | Self::OutcomeUnknown(message) => message,
        }
    }

    fn unknown_io(error: io::Error) -> Self {
        Self::OutcomeUnknown(error.to_string())
    }
}

fn retry_unsent<T>(mut attempt: impl FnMut() -> Result<T, AttemptError>) -> Result<T, AttemptError> {
    match attempt() {
        Err(AttemptError::Unsent(_)) => attempt(),
        result => result,
    }
}

fn request_line(id: u64, method: &str, params: Value) -> String {
    json!({"id": id, "method": method, "params": params}).to_string()
}

/// Sends one request and distinguishes a transport failure from an error reply from the app.
fn round_trip(conn: &mut (impl BufRead, impl Write), id: u64, line: &str) -> Result<Result<Value, String>, AttemptError> {
    let (reader, writer) = conn;
    let bytes = line.as_bytes();
    // Only the initial write can prove that no request bytes were accepted.
    let written = loop {
        match writer.write(bytes) {
            Ok(0) => return Err(AttemptError::Unsent(io::Error::from(io::ErrorKind::WriteZero).to_string())),
            Ok(n) => break n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(AttemptError::Unsent(e.to_string())),
        }
    };
    writer.write_all(&bytes[written..]).and_then(|()| writer.write_all(b"\n")).and_then(|()| writer.flush()).map_err(AttemptError::unknown_io)?;

    let mut reply = String::new();
    let n = reader.by_ref().take(MAX_REPLY).read_line(&mut reply).map_err(AttemptError::unknown_io)?;
    if n == 0 || !reply.ends_with('\n') {
        return Err(AttemptError::OutcomeUnknown("the window closed the connection".into()));
    }
    let v: Value = serde_json::from_str(reply.trim()).map_err(|e| AttemptError::OutcomeUnknown(format!("bad reply from the window: {e}")))?;
    if v.get("id").and_then(Value::as_u64) != Some(id) {
        return Err(AttemptError::OutcomeUnknown("the window answered another request".into()));
    }
    Ok(if v.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(v.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_owned())
    })
}

impl Backend for Window {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let line = request_line(id, method, params);
        match retry_unsent(|| {
            let mut conn = self.open_connection()?;
            round_trip(&mut conn, id, &line)
        }) {
            Ok(answer) => answer,
            Err(AttemptError::Unsent(e)) => Err(format!("could not send the request to the GridCraft window ({e})")),
            Err(AttemptError::Handshake(e)) => Err(e),
            Err(AttemptError::OutcomeUnknown(e)) => {
                Err(format!("lost the reply from the GridCraft window ({e}); the command may have run. Check the workbook before retrying."))
            }
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("the open GridCraft window ({})", self.addr)
    }
}

/// The environment variable a client takes the control token from instead of the settings folder.
pub const TOKEN_ENV: &str = "GRIDCRAFT_CONTROL_TOKEN";

/// The client for a `gridcraft --control` window at `addr` (`7979`, `127.0.0.1:7979` or
/// `localhost:7979`; loopback only, as the server is), with the token from [`TOKEN_ENV`] or the
/// window's `agent-control.token` in the settings folder. The window authenticates first (the
/// challenge handshake), so nothing derived from the token goes to another program on that port.
pub fn control_window(addr: &str) -> Result<Window, String> {
    let port = match addr.rsplit_once(':') {
        None => addr.trim().parse::<u16>().ok(),
        Some(("127.0.0.1" | "localhost", port)) => port.trim().parse::<u16>().ok(),
        Some(_) => return Err(format!("{addr} is not a loopback address: GridCraft's control server listens on 127.0.0.1 only")),
    }
    .ok_or_else(|| format!("expected a port, 0-65535 (or 127.0.0.1:<port>), not `{addr}`"))?;
    let supplied = std::env::var(TOKEN_ENV).ok().filter(|t| !t.trim().is_empty());
    let file = settings_dir().map(|d| d.join(shared::TOKEN_FILE));
    let names = craft_automation::args::EnvNames::for_app("GRIDCRAFT");
    let token = match supplied {
        Some(t) => security::client_token(Some(t.trim()), None, &craft_automation::args::FlagNames::default(), &names),
        None => security::client_token(None, file.as_deref(), &craft_automation::args::FlagNames::default(), &names),
    }
    .map_err(|e| format!("no control token: {e} (start GridCraft with --control on this machine and user, or set {TOKEN_ENV})"))?;
    let window = Window::new(port, token);
    window
        .reachable()
        .map_err(|e| format!("cannot reach the GridCraft app on 127.0.0.1:{port}: {e} (start it with `gridcraft --control {port}`)"))?;
    Ok(window)
}

// ---- The live backend --------------------------------------------------------------------------

type SharedWindow = Arc<Mutex<Window>>;
type SharedHeadless = Arc<Mutex<Headless>>;

/// Prepares a fresh headless session (the CLI's `--in` / `--sample`).
pub type PrepareFn = Box<dyn Fn(&mut Headless) -> Result<(), String> + Send + Sync>;

/// What plain `gridcraft-cli mcp` needs to find the window.
pub struct LiveConfig {
    /// The app's settings folder: connection file, token file and agent settings.
    pub config_dir: PathBuf,
    /// Overrides the app's closed-app choice (`--when-closed`).
    pub when_closed: Option<WhenAppClosed>,
    /// The command's folders (`--automation-read-root`, `--automation-write-root`).
    pub read_root: Option<PathBuf>,
    pub write_root: Option<PathBuf>,
    /// Starts the app; `None` when this install can't.
    pub launch: Option<shared::LaunchFn>,
    pub launch_timeout: Duration,
    /// Whether agents may use the app now ([`allowed_now`]); tests replace it.
    pub allowed: fn() -> bool,
    /// The default agent folder for an empty folder setting; tests replace it.
    pub default_folder: Option<PathBuf>,
    /// Prepares each new headless session.
    pub prepare: Option<PrepareFn>,
}

impl LiveConfig {
    /// The settings in `config_dir`, the launcher's switch, the default agent folder.
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            when_closed: None,
            read_root: None,
            write_root: None,
            launch: None,
            launch_timeout: shared::LAUNCH_TIMEOUT,
            allowed: allowed_now,
            default_folder: shared::default_folder(APP_NAME),
            prepare: None,
        }
    }
}

/// Plain `gridcraft-cli mcp`: every call goes to the open window while the person lets agents use
/// it, otherwise to a headless session; a closed app follows the closed-app choice. The lookup is
/// the shared `craft_control::agents::Live`; a session that went headless stays headless.
pub struct LiveBackend {
    live: shared::Live<SharedWindow, SharedHeadless>,
}

impl LiveBackend {
    pub fn new(cfg: LiveConfig) -> Self {
        let LiveConfig { config_dir, when_closed, read_root, write_root, launch, launch_timeout, allowed, default_folder, prepare } = cfg;
        let consent = move |dir: &Path| Consent::new(allowed(), read_settings(dir));
        let connect = |w: &shared::Window| -> Result<SharedWindow, String> {
            let window = Window::new(w.port, w.token.clone());
            window.connect()?;
            Ok(Arc::new(Mutex::new(window)))
        };
        let headless = move |folders: &HeadlessFolders| -> Result<SharedHeadless, String> {
            // Each folder grants its direction and a missing one denies it, as in every Craft
            // app: with no folder at all (none given, or an agent folder that couldn't be made)
            // nothing may be opened or saved.
            let roots = if folders.read.is_empty() && folders.write.is_none() {
                Some(AutomationRoots::none())
            } else {
                let mut wanted = AgentFolders::default();
                wanted.read = folders.read.first().cloned();
                wanted.write = folders.write.clone();
                Some(roots_for(&wanted)?)
            };
            let mut session = Headless::new().with_automation_roots(roots);
            if let Some(prepare) = &prepare {
                prepare(&mut session)?;
            }
            Ok(Arc::new(Mutex::new(session)))
        };
        let mut shared_cfg = shared::LiveConfig::new(APP_NAME, config_dir.clone(), consent, connect, headless);
        shared_cfg.when_closed = when_closed;
        shared_cfg.read_roots = read_root.into_iter().collect();
        shared_cfg.write_root = write_root;
        shared_cfg.launch = launch;
        shared_cfg.launch_timeout = launch_timeout;
        shared_cfg.default_folder = default_folder;
        Self { live: shared::Live::new(shared_cfg) }
    }
}

impl Backend for LiveBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match self.live.resolve()? {
            Route::Window(w) => w.lock().unwrap_or_else(PoisonError::into_inner).call(method, params),
            Route::Headless(h) => h.lock().unwrap_or_else(PoisonError::into_inner).call(method, params),
        }
    }

    fn has_ui(&self) -> bool {
        matches!(self.live.resolve(), Ok(Route::Window(_)))
    }

    fn describe(&self) -> String {
        "the open GridCraft window while AI agents may use it (ArtCraft Launcher › Settings › AI agents), otherwise a session without a window".into()
    }
}

#[cfg(test)]
mod transport_tests {
    use super::{AttemptError, request_line, retry_unsent, round_trip};
    use serde_json::{Value, json};
    use std::io::{self, BufReader, Cursor, Read, Write};

    struct LimitedWriter(usize);

    impl Write for LimitedWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let written = self.0.min(bytes.len());
            self.0 -= written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct TimedOut;

    impl Read for TimedOut {
        fn read(&mut self, _bytes: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::TimedOut.into())
        }
    }

    #[test]
    fn retries_once_after_an_unsent_request() {
        let line = request_line(7, "engine.execute", Value::Null);
        let mut attempts = 0;
        let mut request = Vec::new();
        let result = retry_unsent(|| {
            attempts += 1;
            if attempts == 1 {
                round_trip(&mut (Cursor::new(b""), LimitedWriter(0)), 7, &line)
            } else {
                round_trip(&mut (Cursor::new(b"{\"id\":7,\"ok\":true,\"result\":42}\n"), &mut request), 7, &line)
            }
        });
        assert!(matches!(result, Ok(Ok(reply)) if reply == json!(42)));
        assert_eq!(request.as_slice(), format!("{line}\n").as_bytes());
        assert_eq!(attempts, 2);
    }

    #[test]
    fn does_not_retry_after_a_partial_write_or_incomplete_reply() {
        let line = request_line(7, "engine.execute", Value::Null);
        for capacity in [2, line.len(), line.len() + 1] {
            let mut attempts = 0;
            let mut conn = (Cursor::new(b"{\"id\":7,\"ok\":true}"), LimitedWriter(capacity));
            let result = retry_unsent(|| {
                attempts += 1;
                round_trip(&mut conn, 7, &line)
            });
            assert!(matches!(result, Err(AttemptError::OutcomeUnknown(_))));
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn never_writes_the_request_again_after_a_reply_timeout() {
        let line = request_line(7, "engine.execute", Value::Null);
        let mut conn = (BufReader::new(TimedOut), Vec::new());
        let result = retry_unsent(|| round_trip(&mut conn, 7, &line));
        assert!(matches!(result, Err(AttemptError::OutcomeUnknown(_))));
        assert_eq!(conn.1.as_slice(), format!("{line}\n").as_bytes());
    }
}
