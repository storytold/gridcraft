//! Bridges craft-libs' vision adapter to the engine's Ink to Math recognizer.
//!
//! The engine owns the command, raster, equation insertion and undo. This host adapter owns the
//! platform/network side: the models root, the local llama.cpp endpoint, the installed-state
//! check and the Qwen3-VL manifest come from `craft-ai-vlm` (craft-libs#6449). Weights are never
//! shipped or downloaded at startup; the endpoint is loopback-only and constructed lazily.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use craft_ai_vlm::{
    HttpClient, HttpError, LocalVlm, MATH_PROMPT, ModelFile, ModelManifest, ModelState, OpenAiVision, QWEN3_VL_2B_ID, Recognizer, VerifyError,
    VisionRequest, VlmError,
};
use gridcraft_engine::Session;
use gridcraft_engine::ink_math::{InkRaster, MathModelStatus, MathRecognizeError, MathRecognizer, model_dir_from_env};
use sha2::{Digest, Sha256};

/// The default llama.cpp OpenAI-compatible endpoint. It is loopback, and nothing connects to it
/// until the person asks for a conversion.
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080/v1";

/// The setup steps the model panel shows for the desktop adapter.
const SETUP_HELP: &str = "Install Qwen3VL-2B-Instruct-Q4_K_M.gguf and mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf in this folder, then start a compatible llama-server at the configured endpoint (GRIDCRAFT_VLM_ENDPOINT, default http://127.0.0.1:8080/v1). GridCraft does not start the server. Choose Ink to Math again.";

/// Environment variable that explicitly grants confined automation (agents/control driving an open
/// window) permission to run Ink to Math inference. Truthy values are `1`, `true`, `yes` and `on`.
pub const AUTOMATION_ENV: &str = "GRIDCRAFT_INK_MATH_AUTOMATION";

/// Whether the host explicitly allows automation to run Ink to Math inference.
pub fn automation_allowed() -> bool {
    std::env::var(AUTOMATION_ENV).ok().is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// Resolves the models root: `GRIDCRAFT_INK_MATH_MODEL_DIR` when set and non-empty, else
/// `default` (the host's data folder's `models` folder).
pub fn model_root(default: Option<PathBuf>) -> Option<PathBuf> {
    model_dir_from_env().or(default)
}

/// The exact folder the local Qwen3-VL manifest lives in, for the recognizer and the model panel.
pub fn model_dir(root: Option<&Path>) -> Option<PathBuf> {
    Some(root?.join(QWEN3_VL_2B_ID))
}

/// Installs the local adapter on a headless session that has no recognizer yet, and names its
/// model folder for the model panel. `default` is the host's `models` folder; a headless caller
/// passes `None` so only an explicit `GRIDCRAFT_INK_MATH_MODEL_DIR` opts in to inference.
pub fn install_default(session: &mut Session, default: Option<PathBuf>) {
    // Headless/embedded hosts call this: mark the session as automation-driven so the inference
    // grant still applies when file-access confinement has no roots.
    session.set_automation_session(true);
    let from_env = model_dir_from_env().is_some();
    let root = model_root(default);
    if session.math_model_dir().is_none() {
        session.set_math_model_dir(model_dir(root.as_deref()));
    }
    if session.math_recognizer().is_none() {
        session.set_math_recognizer(recognizer(root));
    }
    // A headless host's model-dir env is its explicit opt-in; a windowed host needs the
    // separate automation grant.
    if from_env || automation_allowed() {
        session.set_math_automation_allowed(true);
    }
}

/// The endpoint from `GRIDCRAFT_VLM_ENDPOINT`, else the llama.cpp default.
fn endpoint() -> String {
    std::env::var("GRIDCRAFT_VLM_ENDPOINT").ok().filter(|endpoint| !endpoint.trim().is_empty()).unwrap_or_else(|| DEFAULT_ENDPOINT.to_string())
}

/// The endpoint as diagnostics show it: without credentials and without query values, so a
/// configured URL never leaks a secret into a log line or a model-status error.
fn display_endpoint(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else { return strip_userinfo(trimmed) };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    format!("{scheme}://{host}{}", &tail[..path_end])
}

/// Removes `user:password@` from every URL in a message, keeping the host visible.
fn strip_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let (head, tail) = rest.split_at(pos + 3);
        let end = tail.find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace()).unwrap_or(tail.len());
        let authority = &tail[..end];
        out.push_str(head);
        match authority.rfind('@') {
            Some(at) => out.push_str(&authority[at + 1..]),
            None => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// An actionable reason for a stopped local runtime, named in the panel and the command error.
fn server_problem(endpoint: &str, detail: Option<&str>) -> String {
    let detail = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    let endpoint = display_endpoint(endpoint);
    format!(
        "the local math server at {endpoint} is not running{detail}; start a compatible llama-server with both model files at that endpoint, then try again (GridCraft does not start the server)"
    )
}

/// A request failure keeps the endpoint and transport detail without claiming the server is
/// down: a running server can answer with an HTTP error.
fn request_problem(endpoint: &str, detail: &str) -> String {
    let endpoint = display_endpoint(endpoint);
    let detail = strip_userinfo(detail);
    format!(
        "the local math server at {endpoint} could not answer ({detail}); the handwriting may have been sent to it; check that a compatible llama-server is running there with both model files (GridCraft does not start the server)"
    )
}

/// Parses the configured loopback endpoint into host and port, defaulting by scheme like a URL.
fn endpoint_socket(endpoint: &str) -> Option<(&str, u16)> {
    let (scheme, rest) = endpoint.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    let host_port = authority.rsplit('@').next()?.trim();
    let default_port = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    if let Some(inner) = host_port.strip_prefix('[') {
        let (host, tail) = inner.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None => default_port,
        };
        Some((host, port))
    } else if let Some((host, tail)) = host_port.rsplit_once(':') {
        Some((host, tail.parse().ok()?))
    } else {
        Some((host_port, default_port))
    }
}

/// A cheap reachability probe for the loopback endpoint. The engine has already checked the model
/// files; this says whether the runtime the files need is listening.
#[cfg(test)]
fn endpoint_reachable(endpoint: &str) -> bool {
    endpoint_reachable_within(endpoint, Duration::from_millis(500))
}

fn endpoint_reachable_within(endpoint: &str, timeout: Duration) -> bool {
    if timeout.is_zero() {
        return false;
    }
    let Some((host, port)) = endpoint_socket(endpoint) else { return false };
    let Ok(mut addrs) = (host, port).to_socket_addrs() else { return false };
    addrs.any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
}

/// Builds the recognizer when the local VLM adapter can point at a loopback endpoint.
///
/// A non-loopback `GRIDCRAFT_VLM_ENDPOINT` is refused here; the returned not-ready recognizer
/// keeps the configuration error and setup help so the command and model panel can explain it.
pub fn recognizer(root: Option<PathBuf>) -> Option<Arc<dyn MathRecognizer>> {
    recognizer_for(root, endpoint())
}

fn recognizer_for(root: Option<PathBuf>, endpoint: String) -> Option<Arc<dyn MathRecognizer>> {
    let root = root?;
    let client: Arc<dyn HttpClient> = Arc::new(LoopbackClient { budget: None });
    match LocalVlm::qwen3_vl_2b(&root, endpoint.clone(), client.clone()) {
        Ok(local) => Some(Arc::new(VlmMath { local })),
        Err(error) => {
            let shown = display_endpoint(&endpoint);
            let detail = strip_userinfo(&error.to_string()).replace(endpoint.trim(), &shown);
            let problem = format!("the local math adapter could not be configured for {shown}: {detail}");
            log::warn!("Ink to Math disabled: {problem}");
            Some(Arc::new(InvalidVlm { name: "Local Qwen3-VL".into(), folder: model_dir(Some(&root)).unwrap_or(root), problem }))
        }
    }
}

/// A recognizer that cannot start because the local adapter configuration is invalid: it stays
/// visible as not ready with the configuration error and setup help, without allowing inference.
struct InvalidVlm {
    name: String,
    folder: PathBuf,
    problem: String,
}

impl MathRecognizer for InvalidVlm {
    fn model_name(&self) -> String {
        self.name.clone()
    }
    fn status(&self) -> MathModelStatus {
        MathModelStatus::not_ready(self.name.clone(), Some(self.folder.clone()), self.problem.clone())
    }
    fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
        Err(MathRecognizeError::ModelNotReady { folder: self.folder.display().to_string(), problem: self.problem.clone() })
    }
    fn setup_help(&self) -> Option<&'static str> {
        Some(SETUP_HELP)
    }
}

/// Bytes hashed between deadline checks while verifying a model file.
const HASH_CHUNK_BYTES: usize = 64 * 1024;

/// The deadline-aware form of [`craft_ai_vlm::check_dir`]: same states and messages. The deadline
/// is polled between 64 KiB hash chunks, so hashing stops soon after it passes; a blocked file
/// open or read is not interrupted.
fn check_model_before(manifest: &ModelManifest, dir: &Path, deadline: web_time::Instant) -> Option<(ModelState, Option<String>)> {
    let corrupt = |problem: String| Some((ModelState::Corrupt, Some(problem)));
    if let Err(error) = manifest.validate() {
        return corrupt(format!("the manifest is damaged: {error}"));
    }
    match std::fs::metadata(dir) {
        Err(_) => return Some((ModelState::Absent, None)),
        Ok(meta) if !meta.is_dir() => return corrupt("the model path is not a directory".into()),
        Ok(_) => {}
    }
    let mut missing = 0usize;
    for file in &manifest.files {
        match verify_file_before(dir, file, deadline) {
            Some(Ok(())) => {}
            Some(Err(VerifyError::Missing { .. } | VerifyError::NotAFile { .. })) => missing += 1,
            Some(Err(error)) => return corrupt(error.to_string()),
            None => return None,
        }
    }
    if missing > 0 {
        return Some((ModelState::Incomplete, Some(format!("{missing} of {} model files are missing", manifest.files.len()))));
    }
    Some((ModelState::Ready, None))
}

/// Checks one model file the way [`craft_ai_vlm::verify_file`] does, stopping with `None` when the
/// deadline runs out during its hash.
fn verify_file_before(dir: &Path, file: &ModelFile, deadline: web_time::Instant) -> Option<Result<(), VerifyError>> {
    let Some(safe) = file.safe_name() else {
        return Some(Err(VerifyError::UnsafeName(file.name.clone())));
    };
    let path = dir.join(safe);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(_) => return Some(Err(VerifyError::Missing { name: file.name.clone() })),
    };
    if !meta.is_file() {
        return Some(Err(VerifyError::NotAFile { name: file.name.clone() }));
    }
    if meta.len() != file.bytes {
        return Some(Err(VerifyError::Size { name: file.name.clone(), expected: file.bytes, got: meta.len() }));
    }
    let (len, hash) = match sha256_file_before(&path, deadline) {
        Some(Ok(hashed)) => hashed,
        Some(Err(error)) => return Some(Err(VerifyError::Io { name: file.name.clone(), problem: error.to_string() })),
        None => return None,
    };
    if len != file.bytes {
        return Some(Err(VerifyError::Changed { name: file.name.clone() }));
    }
    if !hash.eq_ignore_ascii_case(&file.sha256) {
        return Some(Err(VerifyError::Hash { name: file.name.clone() }));
    }
    Some(Ok(()))
}

/// Hashes `path` in [`HASH_CHUNK_BYTES`] chunks, polling `expired` before each read and returning
/// `None` when it reports the budget is gone.
fn sha256_file_chunks(path: &Path, mut expired: impl FnMut() -> bool) -> Option<std::io::Result<(u64, String)>> {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => return Some(Err(error)),
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_CHUNK_BYTES];
    let mut len = 0u64;
    loop {
        if expired() {
            return None;
        }
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => {
                len = len.saturating_add(read as u64);
                hasher.update(buf.get(..read).unwrap_or_default());
            }
            Err(error) => return Some(Err(error)),
        }
    }
    Some(Ok((len, hex(&hasher.finalize()))))
}

/// Hashes `path` in chunks, returning `None` between chunks once `deadline` passes.
#[allow(clippy::disallowed_methods)] // gridcraft-vlm is native-only
fn sha256_file_before(path: &Path, deadline: web_time::Instant) -> Option<std::io::Result<(u64, String)>> {
    sha256_file_chunks(path, || web_time::Instant::now() >= deadline)
}

/// Lower-case hex, matching the manifest's digest spelling.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

struct VlmMath {
    local: LocalVlm,
}

impl VlmMath {
    /// Checks files and runtime before every recognition, so no verification state outlives the
    /// conversion that asked for it. A macro budget is polled between model-file hash chunks and
    /// clamps the probe; an exhausted budget stops hashing without network work and leaves the
    /// deadline error to recognition. A blocked file read is not interrupted.
    #[allow(clippy::disallowed_methods)] // gridcraft-vlm is native-only
    fn verify(&self, budget: Option<Duration>) -> MathModelStatus {
        let started = web_time::Instant::now();
        if budget.is_some_and(|budget| budget.is_zero()) {
            return MathModelStatus::expired(
                self.local.manifest().name.clone(),
                Some(self.local.dir().to_path_buf()),
                "the macro deadline expired before the model could be checked",
            );
        }
        let (state, problem) = match budget.and_then(|budget| started.checked_add(budget)) {
            None => {
                let status = self.local.status();
                (status.state, status.problem)
            }
            Some(deadline) => match check_model_before(self.local.manifest(), self.local.dir(), deadline) {
                Some(found) => found,
                None => {
                    return MathModelStatus::expired(
                        self.local.manifest().name.clone(),
                        Some(self.local.dir().to_path_buf()),
                        "the macro deadline expired while verifying the model files",
                    );
                }
            },
        };
        let mut problem = problem.unwrap_or_else(|| match state {
            ModelState::Ready => String::new(),
            ModelState::Absent => "the model folder is empty".into(),
            ModelState::Incomplete => "one or more model files are missing".into(),
            ModelState::Corrupt => "a model file or its manifest is damaged".into(),
        });
        let mut ready = state == ModelState::Ready;
        if ready {
            let remaining = budget.map(|budget| budget.saturating_sub(started.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                return MathModelStatus::expired(
                    self.local.manifest().name.clone(),
                    Some(self.local.dir().to_path_buf()),
                    "the macro deadline expired before the local math server could be checked",
                );
            } else {
                let timeout = remaining.map_or(Duration::from_millis(500), |remaining| remaining.min(Duration::from_millis(500)));
                if !endpoint_reachable_within(self.local.endpoint(), timeout) {
                    problem = server_problem(self.local.endpoint(), None);
                    ready = false;
                }
            }
        }
        MathModelStatus {
            name: self.local.manifest().name.clone(),
            folder: Some(self.local.dir().to_path_buf()),
            ready,
            problem: (!problem.is_empty()).then_some(problem),
            expired: false,
        }
    }
}

impl VlmMath {
    // gridcraft-vlm is native-only; the web host installs no recognizer.
    #[allow(clippy::disallowed_methods)]
    fn recognize_with_budget(&self, ink: &InkRaster, budget: Option<Duration>) -> Result<String, MathRecognizeError> {
        let started = web_time::Instant::now();
        // An exhausted budget stops here: no verification, no encoding, nothing sent.
        if budget.is_some_and(|budget| budget.is_zero()) {
            return Err(MathRecognizeError::Refused("the macro deadline expired before the handwriting could be sent".into()));
        }
        let status = self.verify(budget);
        if !status.ready {
            if status.expired {
                return Err(MathRecognizeError::Refused(status.problem_text()));
            }
            return Err(MathRecognizeError::ModelNotReady { folder: status.folder_display(), problem: status.problem_text() });
        }
        let png = ink.to_png().map_err(|error| MathRecognizeError::Refused(error.into()))?;
        let request = VisionRequest { image: &png, media_type: "image/png", prompt: MATH_PROMPT };
        let remaining = budget.map(|budget| budget.saturating_sub(started.elapsed()));
        if remaining.is_some_and(|budget| budget.is_zero()) {
            return Err(MathRecognizeError::Refused("the macro deadline expired while preparing the handwriting; it was not sent".into()));
        }
        let client: Arc<dyn HttpClient> = Arc::new(LoopbackClient { budget: remaining });
        let vision = OpenAiVision::with_client(self.local.endpoint(), None, self.local.model(), client);
        map_vlm_error(self.local.endpoint(), self.local.dir(), vision.recognize(&request))
    }
}

impl MathRecognizer for VlmMath {
    fn model_name(&self) -> String {
        self.local.manifest().name.clone()
    }

    fn status(&self) -> MathModelStatus {
        self.verify(None)
    }

    fn status_within(&self, budget: Option<Duration>) -> MathModelStatus {
        self.verify(budget)
    }

    fn recognize(&self, ink: &InkRaster) -> Result<String, MathRecognizeError> {
        self.recognize_with_budget(ink, None)
    }

    fn recognize_within(&self, ink: &InkRaster, budget: Option<Duration>) -> Result<String, MathRecognizeError> {
        self.recognize_with_budget(ink, budget)
    }

    fn setup_help(&self) -> Option<&'static str> {
        Some(SETUP_HELP)
    }
}

/// A request failure is not proof that the server stopped: keep the endpoint and the underlying
/// detail so the panel can explain any HTTP error, not just a transport failure.
fn map_vlm_error(endpoint: &str, folder: &Path, result: Result<String, VlmError>) -> Result<String, MathRecognizeError> {
    match result {
        Ok(latex) => Ok(latex),
        Err(VlmError::Http(message)) => {
            Err(MathRecognizeError::ModelNotReady { folder: folder.display().to_string(), problem: request_problem(endpoint, &message) })
        }
        Err(VlmError::BadResponse(message)) => {
            Err(MathRecognizeError::Refused(format!("the handwriting was sent to the local recognizer: {message}")))
        }
        Err(error) => Err(MathRecognizeError::Refused(error.to_string())),
    }
}

/// The loopback transport: ureq with environment proxies explicitly disabled and no redirects,
/// so a configured `HTTP_PROXY`/`ALL_PROXY` cannot receive the ink image and a redirect cannot
/// send the request off the configured loopback origin. The endpoint is the person's own
/// loopback llama-server; llama.cpp exposes no authenticated identity to verify beyond that.
#[derive(Clone, Copy, Debug, Default)]
struct LoopbackClient {
    budget: Option<Duration>,
}

fn agent_for(budget: Option<Duration>) -> ureq::Agent {
    let cap = |limit: Duration| Some(budget.map_or(limit, |budget| budget.min(limit)));
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(budget)
        .timeout_connect(cap(Duration::from_secs(15)))
        .timeout_send_request(cap(Duration::from_secs(30)))
        .timeout_send_body(cap(Duration::from_secs(60)))
        .timeout_recv_response(cap(Duration::from_secs(300)))
        .timeout_recv_body(cap(Duration::from_secs(300)))
        .build()
        .into()
}

fn request_error(error: ureq::Error) -> HttpError {
    match error {
        ureq::Error::StatusCode(401 | 403) => HttpError::new("authentication failed — check the API token"),
        ureq::Error::StatusCode(404) => HttpError::new("model or endpoint not found — check both fields"),
        ureq::Error::StatusCode(code) => HttpError::new(format!("HTTP {code}")),
        other => HttpError::new(other.to_string()),
    }
}

impl HttpClient for LoopbackClient {
    fn post_json(&self, url: &str, bearer: Option<&str>, body: &[u8], max_response: usize) -> Result<Vec<u8>, HttpError> {
        let mut request = agent_for(self.budget).post(url).header("Content-Type", "application/json");
        if let Some(token) = bearer.filter(|token| !token.is_empty()) {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = request.send(body).map_err(request_error)?;
        let limit = u64::try_from(max_response).unwrap_or(u64::MAX);
        response.body_mut().with_config().limit(limit).read_to_vec().map_err(|error| HttpError::new(format!("the reply could not be read: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests that bind loopback ports run one at a time, so a just-freed port cannot be taken by
    /// another test in this module before the stopped-server assertion runs.
    static PORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn port_guard() -> std::sync::MutexGuard<'static, ()> {
        PORT_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn loopback_agent_disables_proxies_and_redirects() {
        let agent = agent_for(None);
        assert!(agent.config().proxy().is_none(), "environment proxies are ignored");
        assert_eq!(agent.config().max_redirects(), 0, "redirects cannot leave the loopback origin");
    }

    #[test]
    fn endpoint_probe_distinguishes_a_running_loopback_server() {
        let _guard = port_guard();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback listener");
        let port = listener.local_addr().expect("address").port();
        let endpoint = format!("http://127.0.0.1:{port}/v1");
        assert!(endpoint_reachable(&format!("{endpoint} ")), "a trailing space is trimmed before probing");
        assert!(endpoint_reachable(&endpoint), "a listening loopback server is reachable");
        drop(listener);
        assert!(!endpoint_reachable(&endpoint), "a stopped server is not ready");
    }

    #[test]
    fn adapter_configuration_errors_stay_visible_to_the_caller() {
        let root = std::env::temp_dir().join(format!("gridcraft-vlm-invalid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let recognizer = recognizer_for(Some(root.clone()), "http://example.com:8080/v1".into()).expect("adapter stays visible");
        let status = recognizer.status();
        assert!(!status.ready, "invalid configuration is not ready");
        let problem = status.problem.expect("configuration error is visible");
        assert!(problem.contains("example.com") || problem.contains("loopback"), "{problem}");
        assert!(recognizer.setup_help().is_some(), "actionable setup help stays available");
        let error = recognizer.recognize(&InkRaster { width: 8, height: 8, luma: vec![255; 64] }).unwrap_err();
        assert!(matches!(error, MathRecognizeError::ModelNotReady { .. }), "{error:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn diagnostics_redact_endpoint_credentials_and_query_values() {
        let endpoint = "http://user:secret@127.0.0.1:8080/v1?token=abc";
        let shown = display_endpoint(endpoint);
        assert_eq!(shown, "http://127.0.0.1:8080/v1", "credentials and query values are dropped");
        assert!(!shown.contains("secret") && !shown.contains("token"), "{shown}");
        assert_eq!(strip_userinfo("the endpoint http://user:secret@127.0.0.1:8080/v1 refused"), "the endpoint http://127.0.0.1:8080/v1 refused");
        let problem = request_problem(endpoint, "the endpoint http://user:secret@127.0.0.1:8080/v1 did not answer");
        assert!(!problem.contains("secret") && !problem.contains("token"), "{problem}");
        assert!(problem.contains("127.0.0.1:8080"), "the host stays visible: {problem}");
    }

    #[test]
    fn endpoint_parsing_defaults_ports_and_trims_whitespace() {
        assert_eq!(endpoint_socket(" http://127.0.0.1:8080 /v1 "), Some(("127.0.0.1", 8080)));
        assert_eq!(endpoint_socket("http://[::1]/v1"), Some(("::1", 80)));
        assert_eq!(endpoint_socket("https://[::1]/v1"), Some(("::1", 443)));
    }

    #[test]
    fn unusable_answers_note_that_the_request_was_sent() {
        let error = map_vlm_error("http://127.0.0.1:8080/v1", Path::new("models"), Err(VlmError::BadResponse("no choices".into())))
            .expect_err("a bad answer is a refusal");
        let MathRecognizeError::Refused(message) = error else { panic!("{error:?}") };
        assert!(message.contains("was sent"), "{message}");
    }

    #[test]
    fn request_errors_keep_transport_details_without_claiming_the_server_is_down() {
        let endpoint = "http://127.0.0.1:8080/v1";
        for detail in ["connection refused", "HTTP 404"] {
            let error = map_vlm_error(endpoint, Path::new("models"), Err(VlmError::Http(detail.into())))
                .expect_err("a request failure keeps the folder in the error");
            let MathRecognizeError::ModelNotReady { folder, problem } = error else { panic!("{error:?}") };
            assert_eq!(folder, "models");
            assert!(problem.contains(endpoint), "{problem} names the endpoint");
            assert!(problem.contains(detail), "{problem} keeps the transport detail");
            assert!(problem.contains("llama-server"), "{problem} says where to look");
            assert!(problem.contains("may have been sent"), "{problem} does not claim confirmed delivery");
            assert!(!problem.contains("is not running"), "{problem} does not invent a stopped server");
        }
    }

    #[derive(Default)]
    struct JsonHttp {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl HttpClient for JsonHttp {
        fn post_json(&self, _url: &str, _bearer: Option<&str>, _body: &[u8], _max_response: usize) -> Result<Vec<u8>, HttpError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(br#"{"choices":[{"finish_reason":"stop","message":{"content":"x"}}]}"#.to_vec())
        }
    }

    #[test]
    fn recognize_rechecks_model_files_after_an_earlier_ready_status() {
        let _guard = port_guard();
        let bytes = b"model bytes";
        let manifest = craft_ai_vlm::ModelManifest {
            id: "tiny-model".into(),
            name: "Tiny".into(),
            repo: "owner/tiny".into(),
            revision: "0123456789abcdef".into(),
            license: "Apache-2.0".into(),
            source_url: "https://huggingface.co/owner/tiny".into(),
            files: vec![craft_ai_vlm::ModelFile {
                name: "model.gguf".into(),
                bytes: bytes.len() as u64,
                sha256: craft_ai_vlm::sha256_hex(bytes),
                url: "https://huggingface.co/owner/tiny/resolve/main/model.gguf".into(),
            }],
        };
        let root = std::env::temp_dir().join(format!("gridcraft-vlm-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(&manifest.id);
        std::fs::create_dir_all(&dir).expect("model folder");
        std::fs::write(dir.join("model.gguf"), bytes).expect("model file");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("endpoint listener");
        let endpoint = format!("http://127.0.0.1:{}/v1", listener.local_addr().expect("address").port());
        let client = Arc::new(JsonHttp::default());
        let local = LocalVlm::new(manifest, &root, endpoint, "Tiny", client.clone()).expect("local adapter");
        let vlm = VlmMath { local };
        assert!(vlm.status().ready, "the model starts ready");
        let short = vlm.status_within(Some(Duration::from_nanos(1)));
        assert!(!short.ready && short.expired, "a positive budget exhausted during verification expires instead of reporting ready");
        let expired = vlm.status_within(Some(Duration::ZERO));
        assert!(!expired.ready && expired.expired, "an exhausted budget is an explicit expiration, not ready");
        assert!(expired.problem.as_deref().is_some_and(|problem| problem.contains("deadline")), "{:?}", expired.problem);

        // Preparation consumes a tiny budget: refuse with a deadline error before contacting the
        // server rather than starting a request after the macro deadline.
        let tiny = vlm
            .recognize_within(&InkRaster { width: 8, height: 8, luma: vec![255; 64] }, Some(Duration::from_nanos(1)))
            .expect_err("the tiny budget is exhausted by preparation");
        let MathRecognizeError::Refused(message) = tiny else { panic!("{tiny:?}") };
        assert!(message.contains("deadline"), "{message}");

        // Drain the connections the readiness probes above left queued on the listener.
        listener.set_nonblocking(true).expect("nonblocking listener");
        while listener.accept().is_ok() {}

        // Removing a file between status() and a direct recognize() must not be missed, and no
        // image may reach the server: a real connection attempt would show up on the listener.
        std::fs::remove_file(dir.join("model.gguf")).expect("remove model file");
        let error = vlm.recognize(&InkRaster { width: 8, height: 8, luma: vec![255; 64] }).expect_err("the model is now incomplete");
        let MathRecognizeError::ModelNotReady { problem, .. } = error else { panic!("{error:?}") };
        assert!(problem.contains("missing"), "{problem}");
        assert!(
            matches!(&listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "no image request reaches the server once the files are gone"
        );
        drop(listener);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn model_verification_honours_a_positive_deadline() {
        let bytes = b"model bytes";
        let manifest = craft_ai_vlm::ModelManifest {
            id: "deadline-model".into(),
            name: "Deadline".into(),
            repo: "owner/deadline".into(),
            revision: "0123456789abcdef".into(),
            license: "Apache-2.0".into(),
            source_url: "https://huggingface.co/owner/deadline".into(),
            files: vec![craft_ai_vlm::ModelFile {
                name: "model.gguf".into(),
                bytes: bytes.len() as u64,
                sha256: craft_ai_vlm::sha256_hex(bytes),
                url: "https://huggingface.co/owner/deadline/resolve/main/model.gguf".into(),
            }],
        };
        let root = std::env::temp_dir().join(format!("gridcraft-vlm-deadline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(&manifest.id);
        std::fs::create_dir_all(&dir).expect("model folder");
        std::fs::write(dir.join("model.gguf"), bytes).expect("model file");
        let future = web_time::Instant::now() + Duration::from_secs(5);
        assert_eq!(check_model_before(&manifest, &dir, future), Some((ModelState::Ready, None)), "a budget that lasts completes verification");
        assert_eq!(
            check_model_before(&manifest, &dir, web_time::Instant::now() - Duration::from_millis(1)),
            None,
            "a positive budget that has run out stops verification instead of reporting a result"
        );
        std::fs::write(dir.join("model.gguf"), b"model bytez").expect("changed model file");
        let changed = check_model_before(&manifest, &dir, future).expect("a live budget reports the change");
        assert_eq!(changed.0, ModelState::Corrupt);
        assert!(changed.1.as_deref().is_some_and(|problem| problem.contains("SHA-256")), "{changed:?}");
        std::fs::remove_file(dir.join("model.gguf")).expect("remove model file");
        assert_eq!(
            check_model_before(&manifest, &dir, future),
            Some((ModelState::Incomplete, Some("1 of 1 model files are missing".into()))),
            "a missing file stays distinguishable from a corrupt one"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hashing_stops_between_chunks_when_the_deadline_passes() {
        let root = std::env::temp_dir().join(format!("gridcraft-vlm-chunks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp folder");
        let path = root.join("model.gguf");
        // More than one 64 KiB chunk, so the deadline is polled between reads.
        let bytes: Vec<u8> = (0..(HASH_CHUNK_BYTES * 3 + 17)).map(|index| (index % 251) as u8).collect();
        std::fs::write(&path, &bytes).expect("model file");
        let mut polls = 0usize;
        let stopped = sha256_file_chunks(&path, || {
            polls += 1;
            polls > 2
        });
        assert!(stopped.is_none(), "the hash stops once the deadline passes between chunks");
        assert_eq!(polls, 3, "the deadline is polled per chunk, not only before hashing starts");
        let complete = sha256_file_chunks(&path, || false).expect("an open deadline hashes the file").expect("hash succeeds");
        assert_eq!(complete.0, bytes.len() as u64);
        assert_eq!(complete.1, craft_ai_vlm::sha256_hex(&bytes), "the chunked hash matches the reference digest");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn loopback_budget_caps_a_slow_server() {
        use std::io::Read;

        let _guard = port_guard();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("slow listener");
        let port = listener.local_addr().expect("slow address").port();
        let _server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("slow server accepts");
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            std::thread::sleep(Duration::from_millis(1500));
        });
        let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
        let start = std::time::Instant::now();
        let result = LoopbackClient { budget: Some(Duration::from_millis(200)) }.post_json(&url, None, b"{}", 1024);
        assert!(result.is_err(), "a slow server times out: {result:?}");
        assert!(start.elapsed() < Duration::from_millis(900), "the request stayed within budget: {:?}", start.elapsed());
    }

    #[test]
    fn loopback_client_ignores_environment_proxies() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, Ordering};

        let _guard = port_guard();

        if std::env::var_os("GRIDCRAFT_VLM_PROXY_CHILD").is_some() {
            let target = std::net::TcpListener::bind("127.0.0.1:0").expect("target listener");
            let port = target.local_addr().expect("target address").port();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = target.accept().expect("target accepts the direct request");
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = br#"{"ok":true}"#;
                let headers =
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(headers.as_bytes()).expect("headers");
                stream.write_all(body).expect("body");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(50));
            });
            let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
            let reply =
                LoopbackClient { budget: None }.post_json(&url, None, b"{}", 1024).expect("direct loopback request succeeds despite HTTP_PROXY");
            assert_eq!(reply, br#"{"ok":true}"#);
            server.join().expect("target server");
            return;
        }

        let proxy = std::net::TcpListener::bind("127.0.0.1:0").expect("proxy listener");
        proxy.set_nonblocking(true).expect("nonblocking listener");
        let proxy_port = proxy.local_addr().expect("proxy address").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let proxy_thread = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                if let Ok((mut stream, _)) = proxy.accept() {
                    let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let proxy_url = format!("http://127.0.0.1:{proxy_port}");
        let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
        command
            .args(["--exact", "tests::loopback_client_ignores_environment_proxies", "--test-threads=1"])
            .env("GRIDCRAFT_VLM_PROXY_CHILD", "1")
            .env("HTTP_PROXY", &proxy_url)
            .env("http_proxy", &proxy_url)
            .env("HTTPS_PROXY", &proxy_url)
            .env("https_proxy", &proxy_url)
            .env("ALL_PROXY", &proxy_url)
            .env("all_proxy", &proxy_url)
            .env("NO_PROXY", "")
            .env("no_proxy", "");
        let status = command.status().expect("child test runs");
        stop.store(true, Ordering::Relaxed);
        let _ = proxy_thread.join();
        assert!(status.success(), "the loopback request must reach the target directly, not the configured proxy");
    }
}
