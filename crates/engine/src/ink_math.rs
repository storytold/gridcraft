//! Ink to Math's recognizer seam: the ink is rasterised here, and a host-installed recognizer
//! turns that image into LaTeX. The engine never loads a model, opens a network connection or
//! chooses a platform API: [`Session::set_math_recognizer`] takes an implementation from the
//! front end (the desktop's local VLM adapter, a test's deterministic fake, or none at all).
//!
//! The recognizer owns the installed-model policy: its [`MathRecognizer::status`] says whether
//! the model is verified before any image is sent. The engine only names a folder for the model
//! panel when a build has no recognizer at all. No weights are committed or downloaded here.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::Session;

/// Environment variable a headless caller (CLI, MCP) uses to name the models root folder
/// (the parent of the model's own folder, the desktop's `models` directory).
pub const MODEL_DIR_ENV: &str = "GRIDCRAFT_INK_MATH_MODEL_DIR";
/// Most points one ink stroke may carry into the raster (the stroke command's own cap).
pub const MAX_POINTS: usize = 20_000;
/// Longest side of the raster handed to a recognizer, in pixels.
pub const RASTER_MAX_SIDE: u32 = 384;
/// Shortest side of the raster handed to a recognizer, in pixels.
pub const RASTER_MIN_SIDE: u32 = 8;
/// Largest coordinate extent the rasteriser accepts, in sheet points.
pub const MAX_EXTENT: f32 = 1_000_000.0;

/// A grayscale image of one ink stroke: 0 is ink, 255 is paper.
#[derive(Clone, PartialEq, Eq)]
pub struct InkRaster {
    pub width: u32,
    pub height: u32,
    /// Row-major pixels, `width * height` bytes.
    pub luma: Vec<u8>,
}

impl std::fmt::Debug for InkRaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InkRaster").field("width", &self.width).field("height", &self.height).field("bytes", &self.luma.len()).finish()
    }
}

/// A prepared Ink to Math conversion: the raster for a host worker, plus the target identity
/// that must still match when the result is applied on the UI thread.
#[derive(Clone, Debug)]
pub struct InkMathJob {
    pub(crate) raster: InkRaster,
    pub(crate) doc: u64,
    pub(crate) sheet: usize,
    pub(crate) sheet_name: String,
    /// The sheet's stable identity while the app runs, so a replacement sheet cannot take a
    /// prepared job.
    pub(crate) sheet_uid: u64,
    pub(crate) selection: crate::Selection,
    pub(crate) ink_id: Option<u32>,
    /// The stroke's points as they were prepared, so the applied result cannot land on a
    /// different stroke that took the same id.
    pub(crate) stroke: Vec<[f32; 2]>,
    pub(crate) anchor: gridcraft_model::Anchor,
    /// For `{points}` input, the requested sheet-point origin (top-left of the requested
    /// bounds), so a layout change before apply re-derives the cell and offset.
    pub(crate) points_origin: Option<(f32, f32)>,
    pub(crate) line: gridcraft_model::Color,
    /// The source stroke's own line colour, so a recolour while recognition runs cancels the
    /// apply even when the requested equation colour differs.
    pub(crate) stroke_line: Option<gridcraft_model::Color>,
    pub(crate) model_name: String,
    /// The invocation parameters kept for the journal entry added after a successful apply.
    pub(crate) journal_params: Json,
}

impl InkMathJob {
    /// The raster to recognize off the UI thread.
    pub fn raster(&self) -> &InkRaster {
        &self.raster
    }
}

impl InkRaster {
    /// PNG bytes for a vision adapter. The adapter checks the magic and media type itself; this
    /// only encodes the grayscale paper-and-ink image it was given.
    pub fn to_png(&self) -> Result<Vec<u8>, &'static str> {
        let image =
            image::GrayImage::from_raw(self.width, self.height, self.luma.clone()).ok_or("the raster's byte length does not match its size")?;
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).map_err(|_| "the raster could not be encoded as PNG")?;
        Ok(out.into_inner())
    }
}

/// Rasterises a stroke's points (in sheet points, relative to its own top-left) onto white paper.
///
/// The image keeps the stroke's aspect ratio, is at most [`RASTER_MAX_SIDE`] pixels on its long
/// side, and has at least [`RASTER_MIN_SIDE`] pixels on the short side where the stroke allows it.
/// Degenerate, non-finite and absurdly large strokes are refused rather than passed to a model.
pub fn rasterise(points: &[[f32; 2]]) -> Result<InkRaster, &'static str> {
    if points.len() < 2 {
        return Err("a stroke needs at least two points");
    }
    if points.len() > MAX_POINTS {
        return Err("the stroke has too many points");
    }
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in points {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err("the stroke has a point that is not a finite number");
        }
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let (extent_x, extent_y) = (max_x - min_x, max_y - min_y);
    if extent_x.max(extent_y) > MAX_EXTENT {
        return Err("the stroke is too large to recognise");
    }
    if extent_x.min(extent_y) < 0.25 && extent_x.max(extent_y) < 0.5 {
        return Err("the stroke has no size to recognise");
    }
    // A margin in sheet points keeps strokes from touching the image border. It is a fraction of
    // the stroke's own size, so a tiny mark is not shrunk to a speck by an absolute margin.
    let pad = (extent_x.max(extent_y) * 0.08).clamp(1.0, 16.0);
    let (paper_w, paper_h) = (extent_x + 2.0 * pad, extent_y + 2.0 * pad);
    let scale = RASTER_MAX_SIDE as f32 / paper_w.max(paper_h);
    let width = (paper_w * scale).round().clamp(RASTER_MIN_SIDE as f32, RASTER_MAX_SIDE as f32) as u32;
    let height = (paper_h * scale).round().clamp(RASTER_MIN_SIDE as f32, RASTER_MAX_SIDE as f32) as u32;
    let mut luma = vec![255u8; (width as usize) * (height as usize)];
    let map = |p: [f32; 2]| -> (f32, f32) {
        let x = (p[0] - min_x + pad) * scale;
        let y = (p[1] - min_y + pad) * scale;
        (x.clamp(0.0, width as f32 - 1.0), y.clamp(0.0, height as f32 - 1.0))
    };
    // A hostile stroke with many long segments would otherwise cost a model-sized image's worth
    // of sampling per segment. Refuse before spending it.
    let samples: f64 = points
        .windows(2)
        .map(|pair| {
            let (x0, y0) = map(pair[0]);
            let (x1, y1) = map(pair[1]);
            f64::from((x1 - x0).abs().max((y1 - y0).abs()) * 2.0).ceil().max(1.0)
        })
        .sum();
    if samples > 500_000.0 {
        return Err("the stroke is too complex to recognise");
    }
    // One-pixel-ish strokes at this resolution; the VLM sees a dark line on white paper.
    let radius = 1.0f32;
    for pair in points.windows(2) {
        let (x0, y0) = map(pair[0]);
        let (x1, y1) = map(pair[1]);
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()) * 2.0).ceil().max(1.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let x = x0 + (x1 - x0) * t;
            let y = y0 + (y1 - y0) * t;
            paint_dot(&mut luma, width, height, x, y, radius);
        }
    }
    Ok(InkRaster { width, height, luma })
}

fn paint_dot(luma: &mut [u8], width: u32, height: u32, x: f32, y: f32, radius: f32) {
    let (cx, cy) = (x.round(), y.round());
    let r = radius.ceil() as i32;
    for dy in -r..=r {
        for dx in -r..=r {
            if (dx * dx + dy * dy) as f32 > radius * radius + 0.5 {
                continue;
            }
            let px = cx as i32 + dx;
            let py = cy as i32 + dy;
            if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 {
                continue;
            }
            luma[py as usize * width as usize + px as usize] = 0;
        }
    }
}

/// Something that turns an ink raster into LaTeX, without delimiters.
///
/// A host installs one with [`Session::set_math_recognizer`]. The desktop supplies its local VLM
/// adapter; tests supply a deterministic fake. The engine never picks an implementation itself.
pub trait MathRecognizer: Send + Sync {
    /// The model's name, for the command's result and the model panel.
    fn model_name(&self) -> String;
    /// The installed model's verified state. Checked before any image is sent.
    fn status(&self) -> MathModelStatus;
    /// The verified state, bounded by a macro deadline when the host can honour one.
    fn status_within(&self, _budget: Option<std::time::Duration>) -> MathModelStatus {
        self.status()
    }
    /// Recognises the equation drawn in `ink`, returning LaTeX source.
    fn recognize(&self, ink: &InkRaster) -> Result<String, MathRecognizeError>;
    /// Recognises `ink`, enforcing `budget` when the host transport supports deadlines.
    fn recognize_within(&self, ink: &InkRaster, _budget: Option<std::time::Duration>) -> Result<String, MathRecognizeError> {
        self.recognize(ink)
    }
    /// Local repair steps for the model panel when this recognizer's model is not ready (the
    /// desktop adapter names its model files and llama-server). `None` when the host cannot
    /// repair it locally, so the panel shows the readiness reason alone.
    fn setup_help(&self) -> Option<&'static str> {
        None
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MathRecognizeError {
    /// The model is installed but the recognizer could not run (a missing runtime, for example).
    #[error("{0}")]
    Unavailable(String),
    /// The model ran and refused the image, or could not read it.
    #[error("{0}")]
    Refused(String),
    /// The model stopped being ready between the status check and the request.
    #[error("{problem}")]
    ModelNotReady { folder: String, problem: String },
}

/// What the installed recognizer says about its model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MathModelStatus {
    /// The model's display name ("Qwen3-VL 2B Instruct (Q4_K_M)", "deterministic fake recognizer").
    pub name: String,
    /// The folder the model lives in, when the recognizer knows it.
    pub folder: Option<PathBuf>,
    /// True only when the recognizer has verified everything it needs.
    pub ready: bool,
    /// Why it is not ready (missing files, a wrong digest, an unreachable runtime).
    pub problem: Option<String>,
    /// True when the readiness check stopped because the caller's deadline expired.
    pub expired: bool,
}

impl MathModelStatus {
    /// A verified model.
    pub fn ready(name: impl Into<String>, folder: Option<PathBuf>) -> Self {
        Self { name: name.into(), folder, ready: true, problem: None, expired: false }
    }

    /// A model that is absent, incomplete or corrupt.
    pub fn not_ready(name: impl Into<String>, folder: Option<PathBuf>, problem: impl Into<String>) -> Self {
        Self { name: name.into(), folder, ready: false, problem: Some(problem.into()), expired: false }
    }

    /// A readiness check that stopped because the caller's deadline expired before it could run.
    pub fn expired(name: impl Into<String>, folder: Option<PathBuf>, problem: impl Into<String>) -> Self {
        Self { name: name.into(), folder, ready: false, problem: Some(problem.into()), expired: true }
    }

    /// The folder to name in an error or the model panel.
    pub fn folder_display(&self) -> String {
        match &self.folder {
            Some(folder) => folder.display().to_string(),
            None => format!("models (set {MODEL_DIR_ENV})"),
        }
    }

    /// The actionable line the model panel and command error show.
    pub fn problem_text(&self) -> String {
        self.problem.clone().unwrap_or_else(|| "the model is not installed".into())
    }
}

/// The folder the session names (else the configured models root), for a host that has no
/// recognizer and therefore no model status of its own.
pub fn session_model_folder(session: &Session) -> String {
    session
        .math_model_dir()
        .map(|p| p.display().to_string())
        .or_else(|| std::env::var_os(MODEL_DIR_ENV).filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).display().to_string()))
        .unwrap_or_else(|| format!("models (set {MODEL_DIR_ENV})"))
}

/// The models root `GRIDCRAFT_INK_MATH_MODEL_DIR` names, if it is set and not empty.
pub fn model_dir_from_env() -> Option<PathBuf> {
    std::env::var_os(MODEL_DIR_ENV).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Session {
    /// Names the exact folder that holds the Ink to Math model. Front ends set it from their
    /// data folder (or the resolved models root); headless callers can install the local
    /// adapter with the host crate's helper, which uses [`model_dir_from_env`].
    pub fn set_math_model_dir(&mut self, dir: Option<PathBuf>) {
        self.math_model_dir = dir;
    }

    /// The model folder the session names, if any.
    pub fn math_model_dir(&self) -> Option<&Path> {
        self.math_model_dir.as_deref()
    }

    /// Installs the recognizer a front end supplies. `None` leaves Ink to Math reporting that
    /// this build has no local VLM adapter, without touching the workbook.
    pub fn set_math_recognizer(&mut self, recognizer: Option<std::sync::Arc<dyn MathRecognizer>>) {
        self.math_recognizer = recognizer;
    }

    /// The installed recognizer, if the host supplied one.
    pub fn math_recognizer(&self) -> Option<&std::sync::Arc<dyn MathRecognizer>> {
        self.math_recognizer.as_ref()
    }

    /// Grants confined automation (agents/control) permission to run Ink to Math inference.
    pub fn set_math_automation_allowed(&mut self, allowed: bool) {
        self.math_automation_allowed = allowed;
    }

    /// Whether confined automation may run Ink to Math inference.
    pub(crate) fn math_automation_allowed(&self) -> bool {
        self.math_automation_allowed
    }

    /// Marks this session as automation-driven (for example a rootless embedded MCP session),
    /// so Ink to Math requires the host inference grant even without file-access roots.
    pub fn set_automation_session(&mut self, automation: bool) {
        self.automation_session = automation;
    }

    /// Whether this session is automation-driven.
    pub(crate) fn automation_session(&self) -> bool {
        self.automation_session
    }

    /// Whether a stored script is currently executing.
    pub(crate) fn in_script(&self) -> bool {
        self.script_depth > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_raster_keeps_the_stroke_aspect_ratio_and_is_deterministic() {
        let wide = rasterise(&[[0.0, 10.0], [200.0, 12.0], [200.0, 14.0]]).unwrap();
        assert!(wide.width > wide.height);
        assert_eq!(wide.luma.len(), (wide.width * wide.height) as usize);
        assert!(wide.luma.iter().any(|&p| p < 128), "the stroke is drawn");
        assert_eq!(rasterise(&[[0.0, 10.0], [200.0, 12.0], [200.0, 14.0]]).unwrap(), wide);

        let tall = rasterise(&[[10.0, 0.0], [12.0, 200.0]]).unwrap();
        assert!(tall.height > tall.width);
    }

    #[test]
    fn degenerate_and_unbounded_strokes_are_refused() {
        assert!(rasterise(&[[5.0, 5.0]]).is_err());
        assert!(rasterise(&[[5.0, 5.0], [5.0, 5.0]]).is_err());
        assert!(rasterise(&[[f32::NAN, 1.0], [2.0, 3.0]]).is_err());
        assert!(rasterise(&[[0.0, 0.0], [MAX_EXTENT * 2.0, 1.0]]).is_err());
    }

    #[test]
    fn the_raster_can_be_encoded_as_a_png_for_a_vision_adapter() {
        let raster = rasterise(&[[0.0, 0.0], [100.0, 50.0], [120.0, 70.0]]).unwrap();
        let png = raster.to_png().unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        let decoded = image::load_from_memory(&png).unwrap().to_luma8();
        assert_eq!((decoded.width(), decoded.height()), (raster.width, raster.height));
        assert_eq!(decoded.into_raw(), raster.luma);
    }
}
