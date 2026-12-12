//! Toolkit-free EMF/WMF front end for GridCraft.
//!
//! The crate owns GridCraft's contract around [`craft_metafile`]: format
//! detection, encoded and target size limits, parsing, diagnostics, the parsed
//! representation and CPU rasterization with [`vello_cpu`]. It never depends on
//! egui. A [`ParsedMetafile`] keeps the parsed picture, not the source bytes, so
//! [`rasterize`] can draw it again at another size without reading the file
//! again.
//!
//! Caching is a caller concern. The boundary and the planned cache keys are
//! described in `README.md`.

mod diagnostics;
mod error;
mod format;
mod limits;
mod parsed;
mod preflight;
mod raster;
mod render;
mod text;

pub use diagnostics::MetafileDiagnostics;
pub use error::MetafileError;
pub use format::{MetafileFormat, detect_format};
pub use limits::{ABSOLUTE_MAX_PIXELS, ABSOLUTE_MAX_SIDE, RasterSize, RenderLimits};
pub use parsed::{ParsedMetafile, parse};
pub use raster::Raster;
pub use render::{TextRenderDiagnostics, rasterize, rasterize_with_fonts, rasterize_with_fonts_detailed};
pub use text::{
    Decoration, DecorationKind, FaceId, FontRequest, FontResolver, PlacedGlyph, ResolvedFace, TextBudget, TextError, TextHAlign, TextLayout,
    TextLimits, TextRun, TextVAlign, layout_text, layout_text_budgeted,
};
