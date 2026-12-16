use std::fmt;

use crate::MetafileError;

/// Absolute encoded input bound: 64 MiB. A caller's limit is clamped to this.
pub const ABSOLUTE_MAX_ENCODED_BYTES: usize = 64 * 1024 * 1024;
/// Absolute longest raster side: 4096 pixels, the texture side GridCraft draws.
pub const ABSOLUTE_MAX_SIDE: u32 = 4096;
/// Absolute raster area: 4096 x 4096.
pub const ABSOLUTE_MAX_PIXELS: u64 = 16_777_216;
/// Absolute RGBA buffer bound: 4096 x 4096 x 4 = 64 MiB.
pub const ABSOLUTE_MAX_RGBA_BYTES: u64 = 64 * 1024 * 1024;
/// Absolute item count: `craft-metafile`'s own `MAX_ITEMS`.
pub const ABSOLUTE_MAX_ITEMS: usize = 200_000;
/// Absolute path/clip operations: `craft-metafile`'s `MAX_PATH_OPS`.
pub const ABSOLUTE_MAX_PATH_OPS: usize = 2_000_000;
/// Absolute bitmap/pattern pixel bytes: `craft-metafile`'s `MAX_BYTES` (256 MiB).
pub const ABSOLUTE_MAX_BITMAP_BYTES: u64 = 256 * 1024 * 1024;
/// Absolute bitmap side: `craft-metafile`'s `MAX_BITMAP_SIDE`.
pub const ABSOLUTE_MAX_BITMAP_SIDE: u32 = 30_000;
/// Absolute clip nesting: `craft-metafile`'s per-context clip path depth.
pub const ABSOLUTE_MAX_CLIP_DEPTH: usize = 32;
/// Absolute clip-layer count; a guard far above normal pictures, not a measured threshold.
pub const ABSOLUTE_MAX_CLIP_LAYERS: usize = 65_536;
/// Absolute placed geometry: `craft-metafile`'s `MAX_PLACED_ELEMENTS`.
pub const ABSOLUTE_MAX_PLACED_ELEMENTS: usize = 500_000;

/// Default encoded input cap: the absolute bound.
pub const DEFAULT_MAX_ENCODED_BYTES: usize = ABSOLUTE_MAX_ENCODED_BYTES;
/// Default longest raster side: the absolute bound.
pub const DEFAULT_MAX_SIDE: u32 = ABSOLUTE_MAX_SIDE;
/// Default raster area: the absolute bound.
pub const DEFAULT_MAX_PIXELS: u64 = ABSOLUTE_MAX_PIXELS;
/// Default RGBA buffer cap: the absolute bound.
pub const DEFAULT_MAX_RGBA_BYTES: u64 = ABSOLUTE_MAX_RGBA_BYTES;
/// Default item count: the upstream bound.
pub const DEFAULT_MAX_ITEMS: usize = ABSOLUTE_MAX_ITEMS;
/// Default path/clip operations: the `place` element bound.
pub const DEFAULT_MAX_PATH_OPS: usize = 500_000;
/// Default bitmap bytes: GridCraft's 128 MiB texture-cache budget.
pub const DEFAULT_MAX_BITMAP_BYTES: u64 = 128 * 1024 * 1024;
/// Default bitmap side: GridCraft's 16,384-pixel floating-picture side.
pub const DEFAULT_MAX_BITMAP_SIDE: u32 = 16_384;
/// Default clip nesting: the upstream bound.
pub const DEFAULT_MAX_CLIP_DEPTH: usize = ABSOLUTE_MAX_CLIP_DEPTH;
/// Default clip layers: the 4096-entry cap GridCraft uses for texture caches.
pub const DEFAULT_MAX_CLIP_LAYERS: usize = 4_096;
/// Default placed geometry: the `place` element bound.
pub const DEFAULT_MAX_PLACED_ELEMENTS: usize = ABSOLUTE_MAX_PLACED_ELEMENTS;

/// Upper bounds for one metafile render.
///
/// These are the base contract, not the final UI policy: a caller may pass
/// stricter values, but every field is clamped to its absolute bound. The
/// defaults are consistent with today's floating-picture texture side (4096)
/// and are stricter than its 64-million-pixel and 512-MiB decode limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderLimits {
    /// Encoded EMF/WMF bytes accepted before parsing. Values above
    /// [`ABSOLUTE_MAX_ENCODED_BYTES`] are clamped to it, never loosened.
    pub max_encoded_bytes: usize,
    /// Longest target raster side. Clamped to [`ABSOLUTE_MAX_SIDE`].
    pub max_side: u32,
    /// Largest target raster area. Clamped to [`ABSOLUTE_MAX_PIXELS`].
    pub max_pixels: u64,
    /// Largest RGBA buffer the rasterizer may produce. Clamped to
    /// [`ABSOLUTE_MAX_RGBA_BYTES`].
    pub max_rgba_bytes: u64,
    /// Items kept from the picture. Clamped to [`ABSOLUTE_MAX_ITEMS`].
    pub max_items: usize,
    /// Path segments plus clip/region path elements. Clamped to
    /// [`ABSOLUTE_MAX_PATH_OPS`].
    pub max_path_ops: usize,
    /// Unique bitmap and pattern-tile pixel bytes (straight RGBA). The same
    /// bytes bound the premultiplied pixmaps made from them. Clamped to
    /// [`ABSOLUTE_MAX_BITMAP_BYTES`].
    pub max_bitmap_bytes: u64,
    /// Longest bitmap or pattern-tile side. Clamped to
    /// [`ABSOLUTE_MAX_BITMAP_SIDE`].
    pub max_bitmap_side: u32,
    /// Clip paths and region nested on one item. Clamped to
    /// [`ABSOLUTE_MAX_CLIP_DEPTH`].
    pub max_clip_depth: usize,
    /// Clip layers summed over placed items. Clamped to
    /// [`ABSOLUTE_MAX_CLIP_LAYERS`].
    pub max_clip_layers: usize,
    /// Path elements in the placed output. Clamped to
    /// [`ABSOLUTE_MAX_PLACED_ELEMENTS`].
    pub max_placed_elements: usize,
}

impl RenderLimits {
    pub const DEFAULT: Self = Self {
        max_encoded_bytes: DEFAULT_MAX_ENCODED_BYTES,
        max_side: DEFAULT_MAX_SIDE,
        max_pixels: DEFAULT_MAX_PIXELS,
        max_rgba_bytes: DEFAULT_MAX_RGBA_BYTES,
        max_items: DEFAULT_MAX_ITEMS,
        max_path_ops: DEFAULT_MAX_PATH_OPS,
        max_bitmap_bytes: DEFAULT_MAX_BITMAP_BYTES,
        max_bitmap_side: DEFAULT_MAX_BITMAP_SIDE,
        max_clip_depth: DEFAULT_MAX_CLIP_DEPTH,
        max_clip_layers: DEFAULT_MAX_CLIP_LAYERS,
        max_placed_elements: DEFAULT_MAX_PLACED_ELEMENTS,
    };

    pub(crate) fn item_limit(&self) -> usize {
        self.max_items.min(ABSOLUTE_MAX_ITEMS)
    }

    pub(crate) fn path_limit(&self) -> usize {
        self.max_path_ops.min(ABSOLUTE_MAX_PATH_OPS)
    }

    pub(crate) fn bitmap_byte_limit(&self) -> u64 {
        self.max_bitmap_bytes.min(ABSOLUTE_MAX_BITMAP_BYTES)
    }

    pub(crate) fn bitmap_side_limit(&self) -> u32 {
        self.max_bitmap_side.min(ABSOLUTE_MAX_BITMAP_SIDE)
    }

    pub(crate) fn clip_depth_limit(&self) -> usize {
        self.max_clip_depth.min(ABSOLUTE_MAX_CLIP_DEPTH)
    }

    pub(crate) fn clip_layer_limit(&self) -> usize {
        self.max_clip_layers.min(ABSOLUTE_MAX_CLIP_LAYERS)
    }

    pub(crate) fn placed_element_limit(&self) -> usize {
        self.max_placed_elements.min(ABSOLUTE_MAX_PLACED_ELEMENTS)
    }

    /// Checks the encoded length before any parse work.
    pub fn check_encoded_len(&self, size: usize) -> Result<(), MetafileError> {
        let limit = self.max_encoded_bytes.min(ABSOLUTE_MAX_ENCODED_BYTES);
        if size > limit {
            return Err(MetafileError::EncodedTooLarge { size, limit });
        }
        Ok(())
    }

    /// Checks a target size before any raster allocation.
    ///
    /// The checks are: both sides non-zero (already true of a [`RasterSize`]),
    /// each side within `max_side`, the area within `max_pixels`, and the RGBA
    /// length within `max_rgba_bytes`. Every multiplication is checked.
    pub fn check_size(&self, size: RasterSize) -> Result<(), MetafileError> {
        let max_side = self.max_side.min(ABSOLUTE_MAX_SIDE);
        if size.width > max_side || size.height > max_side {
            return Err(MetafileError::RasterTooLarge { width: size.width, height: size.height, reason: "side" });
        }
        let pixels = size.checked_pixels().ok_or(MetafileError::SizeOverflow)?;
        if pixels > self.max_pixels.min(ABSOLUTE_MAX_PIXELS) {
            return Err(MetafileError::RasterTooLarge { width: size.width, height: size.height, reason: "pixels" });
        }
        let bytes = pixels.checked_mul(4).ok_or(MetafileError::SizeOverflow)?;
        if bytes > self.max_rgba_bytes.min(ABSOLUTE_MAX_RGBA_BYTES) {
            return Err(MetafileError::RasterTooLarge { width: size.width, height: size.height, reason: "RGBA bytes" });
        }
        Ok(())
    }
}

impl Default for RenderLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A non-zero target raster size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RasterSize {
    width: u32,
    height: u32,
}

impl RasterSize {
    /// A size with both sides non-zero.
    pub fn new(width: u32, height: u32) -> Result<Self, MetafileError> {
        if width == 0 || height == 0 {
            return Err(MetafileError::ZeroRasterSide);
        }
        Ok(Self { width, height })
    }

    pub fn width(self) -> u32 {
        self.width
    }

    pub fn height(self) -> u32 {
        self.height
    }

    /// `width * height`, or `None` if it does not fit `u64`.
    pub fn checked_pixels(self) -> Option<u64> {
        u64::from(self.width).checked_mul(u64::from(self.height))
    }

    /// `width * height * 4`, or `None` if it does not fit `u64`.
    pub fn checked_rgba_bytes(self) -> Option<u64> {
        self.checked_pixels()?.checked_mul(4)
    }
}

impl fmt::Display for RasterSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}
