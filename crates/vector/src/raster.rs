use crate::{MetafileError, RasterSize};

/// Straight (not premultiplied) RGBA8 pixels, rows top-down.
///
/// This is the result type a future rasterizer returns. Nothing in this crate
/// fabricates one: there is no rasterizer yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    size: RasterSize,
    rgba: Vec<u8>,
}

impl Raster {
    /// Checks that `rgba` is exactly `size.width * size.height * 4` bytes.
    pub fn new(size: RasterSize, rgba: Vec<u8>) -> Result<Self, MetafileError> {
        let expected = usize::try_from(size.checked_rgba_bytes().ok_or(MetafileError::SizeOverflow)?).map_err(|_| MetafileError::SizeOverflow)?;
        if rgba.len() != expected {
            return Err(MetafileError::RasterLength { expected, actual: rgba.len() });
        }
        Ok(Self { size, rgba })
    }

    pub fn size(&self) -> RasterSize {
        self.size
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }
}
