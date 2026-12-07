//! Bridges craft-libs' vision adapter to the engine's Ink to Math recognizer.
//!
//! The engine owns the command, raster, equation insertion and undo. This app-owned adapter owns
//! the platform/network side: the model folder, the local llama.cpp endpoint, the installed-state
//! check and the Qwen3-VL manifest come from `craft-ai-vlm` (craft-libs#6449). Weights are never
//! shipped or downloaded at startup; the endpoint is loopback-only and constructed lazily.

use std::path::PathBuf;
use std::sync::Arc;

use craft_ai_vlm::{HttpClient, LocalVlm, MATH_PROMPT, ModelState, Recognizer, UreqClient, VisionRequest, VlmError};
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

/// Builds the recognizer when the local VLM adapter can point at a loopback endpoint.
///
/// A non-loopback `GRIDCRAFT_VLM_ENDPOINT` is refused here; the command then reports that this
/// build has no recognizer and opens the model panel, describing the model folder it expected.
pub fn recognizer() -> Option<Arc<dyn MathRecognizer>> {
    let root = model_root()?;
    let client: Arc<dyn HttpClient> = Arc::new(UreqClient);
    match LocalVlm::qwen3_vl_2b(&root, endpoint(), client) {
        Ok(local) => Some(Arc::new(VlmMath { local })),
        Err(error) => {
            log::warn!("Ink to Math disabled: {error}");
            None
        }
    }
}

struct VlmMath {
    local: LocalVlm,
}

impl MathRecognizer for VlmMath {
    fn model_name(&self) -> String {
        self.local.manifest().name.clone()
    }

    fn status(&self) -> MathModelStatus {
        let status = self.local.status();
        let problem = status.problem.unwrap_or_else(|| match status.state {
            ModelState::Ready => String::new(),
            ModelState::Absent => "the model folder is empty".into(),
            ModelState::Incomplete => "one or more model files are missing".into(),
            ModelState::Corrupt => "a model file or its manifest is damaged".into(),
        });
        MathModelStatus {
            name: self.local.manifest().name.clone(),
            folder: Some(self.local.dir().to_path_buf()),
            ready: status.state == ModelState::Ready,
            problem: (!problem.is_empty()).then_some(problem),
        }
    }

    fn recognize(&self, ink: &InkRaster) -> Result<String, MathRecognizeError> {
        let png = ink.to_png().map_err(|error| MathRecognizeError::Refused(error.into()))?;
        let request = VisionRequest { image: &png, media_type: "image/png", prompt: MATH_PROMPT };
        match self.local.recognize(&request) {
            Ok(latex) => Ok(latex),
            Err(VlmError::ModelMissing { dir }) => {
                Err(MathRecognizeError::ModelNotReady { folder: dir, problem: "the model is not installed".into() })
            }
            Err(VlmError::ModelCorrupt { file, problem }) => Err(MathRecognizeError::ModelNotReady { folder: file, problem }),
            Err(error) => Err(MathRecognizeError::Refused(error.to_string())),
        }
    }
}
