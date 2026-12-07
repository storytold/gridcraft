//! Bridges craft-libs' vision adapter to the engine's Ink to Math recognizer.
//!
//! The engine owns the command, raster, equation insertion and undo. This app-owned adapter owns
//! the platform/network side: the model folder, the local llama.cpp endpoint, the installed-state
//! check and the Qwen3-VL manifest come from `craft-ai-vlm` (craft-libs#6449). Weights are never
//! shipped or downloaded at startup; the endpoint is loopback-only and constructed lazily.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use craft_ai_vlm::{HttpClient, LocalVlm, MATH_PROMPT, ModelState, OpenAiVision, Recognizer, UreqClient, VisionRequest, VlmError};
use gridcraft_engine::ink_math::{InkRaster, MathModelStatus, MathRecognizeError, MathRecognizer};

/// The default llama.cpp OpenAI-compatible endpoint. It is loopback, and nothing connects to it
/// until the person asks for a conversion.
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080/v1";

/// The root below the app's data folder that holds every local model.
pub fn model_root() -> Option<PathBuf> {
    crate::app_dirs::models_dir()
}

/// The exact folder the local Qwen3-VL manifest lives in, for the model panel.
pub fn model_dir() -> Option<PathBuf> {
    Some(model_root()?.join(craft_ai_vlm::QWEN3_VL_2B_ID))
}

/// The endpoint from `GRIDCRAFT_VLM_ENDPOINT`, else the llama.cpp default.
fn endpoint() -> String {
    std::env::var("GRIDCRAFT_VLM_ENDPOINT").ok().filter(|endpoint| !endpoint.trim().is_empty()).unwrap_or_else(|| DEFAULT_ENDPOINT.to_string())
}

/// An actionable reason for a stopped local runtime, named in the panel and the command error.
fn server_problem(endpoint: &str, detail: Option<&str>) -> String {
    let detail = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    format!(
        "the local math server at {endpoint} is not running{detail}; start a compatible llama-server with both model files at that endpoint, then try again (GridCraft does not start the server)"
    )
}

/// A request failure keeps the endpoint and transport detail without claiming the server is
/// down: a running server can answer with an HTTP error.
fn request_problem(endpoint: &str, detail: &str) -> String {
    format!(
        "the local math server at {endpoint} could not answer ({detail}); check that a compatible llama-server is running there with both model files (GridCraft does not start the server)"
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
fn endpoint_reachable(endpoint: &str) -> bool {
    let Some((host, port)) = endpoint_socket(endpoint) else { return false };
    let Ok(mut addrs) = (host, port).to_socket_addrs() else { return false };
    addrs.any(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok())
}

/// Builds the recognizer when the local VLM adapter can point at a loopback endpoint.
///
/// A non-loopback `GRIDCRAFT_VLM_ENDPOINT` is refused here; the command then reports that this
/// build has no recognizer and opens the model panel, describing the model folder it expected.
pub fn recognizer() -> Option<Arc<dyn MathRecognizer>> {
    let root = model_root()?;
    let client: Arc<dyn HttpClient> = Arc::new(UreqClient);
    match LocalVlm::qwen3_vl_2b(&root, endpoint(), client.clone()) {
        Ok(local) => {
            // The engine calls `status()` immediately before every recognition, so the request
            // path uses the transport directly: `LocalVlm::recognize` would hash the same weights
            // a second time. `verified` keeps a direct caller honest when it skips that check.
            let vision = OpenAiVision::with_client(local.endpoint(), None, local.model(), client);
            Some(Arc::new(VlmMath { local, vision, verified: AtomicBool::new(false) }))
        }
        Err(error) => {
            log::warn!("Ink to Math disabled: {error}");
            None
        }
    }
}

struct VlmMath {
    local: LocalVlm,
    vision: OpenAiVision,
    verified: AtomicBool,
}

impl VlmMath {
    /// Checks files and runtime without touching the flag: every direct caller owns its check.
    fn verify(&self) -> MathModelStatus {
        let status = self.local.status();
        let mut problem = status.problem.unwrap_or_else(|| match status.state {
            ModelState::Ready => String::new(),
            ModelState::Absent => "the model folder is empty".into(),
            ModelState::Incomplete => "one or more model files are missing".into(),
            ModelState::Corrupt => "a model file or its manifest is damaged".into(),
        });
        let mut ready = status.state == ModelState::Ready;
        if ready && !endpoint_reachable(self.local.endpoint()) {
            problem = server_problem(self.local.endpoint(), None);
            ready = false;
        }
        MathModelStatus {
            name: self.local.manifest().name.clone(),
            folder: Some(self.local.dir().to_path_buf()),
            ready,
            problem: (!problem.is_empty()).then_some(problem),
        }
    }
}

impl MathRecognizer for VlmMath {
    fn model_name(&self) -> String {
        self.local.manifest().name.clone()
    }

    fn status(&self) -> MathModelStatus {
        let status = self.verify();
        self.verified.store(status.ready, Ordering::SeqCst);
        status
    }

    fn recognize(&self, ink: &InkRaster) -> Result<String, MathRecognizeError> {
        if !self.verified.swap(false, Ordering::SeqCst) {
            // A caller that did not run the engine's status check still gets one full check here.
            let status = self.verify();
            if !status.ready {
                return Err(MathRecognizeError::ModelNotReady { folder: status.folder_display(), problem: status.problem_text() });
            }
        }
        let png = ink.to_png().map_err(|error| MathRecognizeError::Refused(error.into()))?;
        let request = VisionRequest { image: &png, media_type: "image/png", prompt: MATH_PROMPT };
        map_vlm_error(self.local.endpoint(), self.local.dir(), self.vision.recognize(&request))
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
        Err(error) => Err(MathRecognizeError::Refused(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_probe_distinguishes_a_running_loopback_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback listener");
        let port = listener.local_addr().expect("address").port();
        let endpoint = format!("http://127.0.0.1:{port}/v1");
        assert!(endpoint_reachable(&format!("{endpoint} ")), "a trailing space is trimmed before probing");
        assert!(endpoint_reachable(&endpoint), "a listening loopback server is reachable");
        drop(listener);
        assert!(!endpoint_reachable(&endpoint), "a stopped server is not ready");
    }

    #[test]
    fn endpoint_parsing_defaults_ports_and_trims_whitespace() {
        assert_eq!(endpoint_socket(" http://127.0.0.1:8080 /v1 "), Some(("127.0.0.1", 8080)));
        assert_eq!(endpoint_socket("http://[::1]/v1"), Some(("::1", 80)));
        assert_eq!(endpoint_socket("https://[::1]/v1"), Some(("::1", 443)));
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
            assert!(!problem.contains("is not running"), "{problem} does not invent a stopped server");
        }
    }
}
