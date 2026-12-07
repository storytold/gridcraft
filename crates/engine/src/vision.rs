//! The seam between the engine and a vision-language model.
//!
//! The engine never owns a model, a network client or a file picker. A front end installs one
//! [`VisionRecognizer`] on the session (the desktop app wraps `craft-ai-vlm`); commands ask it
//! for text and parse that text into cells. A test installs a deterministic fake, so table OCR
//! is exercised without weights, sockets or a model folder.

use std::sync::Arc;

/// What the recognizer is asked to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionTask {
    /// A table: the answer is one JSON object with `headerDetected` and rectangular `rows`.
    Table,
    /// Handwritten mathematics: the answer is one LaTeX expression.
    Math,
}

impl VisionTask {
    pub fn as_str(self) -> &'static str {
        match self {
            VisionTask::Table => "table",
            VisionTask::Math => "math",
        }
    }
}

/// A vision model behind a small, platform-free trait.
pub trait VisionRecognizer: Send + Sync {
    /// Read `image` (PNG/JPEG/WebP bytes) for `task` and return the model's text. Implementations
    /// validate the image and bound the answer; an error is a message for the person.
    fn recognize(&self, task: VisionTask, image: &[u8], media_type: &str) -> Result<String, String>;

    /// Where the model lives, for an actionable install error. `None` when the host has no model
    /// folder to name.
    fn model_hint(&self) -> Option<String> {
        None
    }
}

/// The session's recognizer. `None` means the host has no vision model installed; commands then
/// refuse with an error naming [`VisionRecognizer::model_hint`] instead of touching the workbook.
pub type SharedVision = Arc<dyn VisionRecognizer>;
