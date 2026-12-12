use crate::MetafileDiagnostics;

/// Why a metafile could not be accepted, parsed or represented.
///
/// Parseability and renderability are separate: an [`Self::Incomplete`]
/// picture parsed successfully but may miss visible content, and
/// [`Self::UnsupportedRendering`] is reserved for a rasterizer that cannot draw
/// an item the parser did represent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MetafileError {
    /// The bytes are not EMF, placeable WMF or standard WMF.
    #[error("not an EMF or WMF metafile")]
    UnsupportedFormat,
    /// The encoded input is over the caller's limit; checked before parsing.
    #[error("encoded metafile is {size} bytes, over the {limit}-byte limit")]
    EncodedTooLarge { size: usize, limit: usize },
    /// A raster side was zero.
    #[error("raster width and height must both be non-zero")]
    ZeroRasterSide,
    /// The target raster is over a limit, or a limit is inconsistent.
    #[error("raster {width}x{height} is over the limit ({reason})")]
    RasterTooLarge { width: u32, height: u32, reason: &'static str },
    /// A size or byte count did not fit.
    #[error("raster size arithmetic overflowed")]
    SizeOverflow,
    /// The metafile header is recognizable but the records are damaged.
    #[error("malformed metafile: {0}")]
    Malformed(String),
    /// The reader returned an error that is not a known header/record case.
    #[error("metafile parse failed: {0}")]
    Parse(String),
    /// The picture parsed, but the reader reported losses or the record walk
    /// was structurally unsound. The reason distinguishes the two so an
    /// unsound walk with zero loss counters is not reported as losses.
    #[error("metafile is only partially represented: {0}; {1}")]
    Incomplete(MetafileDiagnostics, &'static str),
    /// A raster buffer did not match its declared size.
    #[error("raster buffer is {actual} bytes, expected {expected}")]
    RasterLength { expected: usize, actual: usize },
    /// The picture has more items than the limit allows.
    #[error("metafile has {count} items, over the {limit} limit")]
    ItemLimit { count: usize, limit: usize },
    /// Path and clip geometry is over the limit.
    #[error("path and clip geometry has {operations} operations, over the {limit} limit")]
    PathLimit { operations: usize, limit: usize },
    /// One bitmap or pattern tile is wider or taller than allowed.
    #[error("bitmap {width}x{height} is over the {limit}-pixel side limit")]
    BitmapSide { width: u32, height: u32, limit: u32 },
    /// The unique bitmap and pattern pixels are over the byte budget.
    #[error("bitmap and pattern pixels need {bytes} bytes, over the {limit}-byte limit")]
    BitmapBudget { bytes: u64, limit: u64 },
    /// Clip nesting on one item is deeper than allowed.
    #[error("clip nesting is {depth} layers deep, over the {limit} limit")]
    ClipDepth { depth: usize, limit: usize },
    /// The placed items use more clip layers than allowed.
    #[error("placed items use {layers} clip layers, over the {limit} limit")]
    ClipLayers { layers: usize, limit: usize },
    /// The placed paths have more elements than allowed.
    #[error("placed geometry has {elements} elements, over the {limit} limit")]
    PlacedGeometry { elements: usize, limit: usize },
    /// A coordinate, rect or transform is non-finite or outside the supported range.
    #[error("invalid placed geometry: {0}")]
    InvalidGeometry(&'static str),
    /// The parsed picture holds an item the rasterizer cannot draw faithfully.
    #[error("unsupported rendering feature: {0}")]
    UnsupportedRendering(&'static str),
    /// Text layout failed (font resolution, invalid font data, or shaping).
    #[error("text layout failed: {0}")]
    TextLayout(String),
    /// Text geometry is over a `TextLimits` budget.
    #[error("text {reason} is {count}, over the {limit} limit")]
    TextLimit { reason: &'static str, count: usize, limit: usize },
}
