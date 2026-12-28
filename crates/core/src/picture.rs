//! How a picture sits in its cell (IMAGE's sizing argument), and which pictures are supported.

use serde::{Deserialize, Serialize};

/// Largest custom height or width, in pixels.
pub const MAX_PICTURE_PIXELS: i64 = 16_384;

/// Most pixels a picture may have: its decoded size stays within what files and the screen hold.
const MAX_PIXELS: u64 = 16_000_000;
/// Longest side of a picture, in pixels.
const MAX_SIDE: u32 = 8192;

/// The media type and file extension of a PNG or JPEG picture whose header gives a size of at most
/// 8192 pixels a side and 16 million pixels, which files store and the screen draws. `None` for
/// any other data, a truncated header included. Only the header is read: full decoding is left to
/// whoever draws the picture.
pub fn picture_type(data: &[u8]) -> Option<(&'static str, &'static str)> {
    let dimensions = if data.len() >= 33 && data.starts_with(b"\x89PNG\r\n\x1a\n") && data.get(8..16)? == b"\0\0\0\rIHDR" {
        let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
        Some((w, h, "image/png", "png"))
    } else if data.starts_with(&[0xff, 0xd8]) {
        jpeg_dimensions(data).map(|(w, h)| (w, h, "image/jpeg", "jpeg"))
    } else {
        None
    };
    let (w, h, mime, ext) = dimensions?;
    (w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE && u64::from(w) * u64::from(h) <= MAX_PIXELS).then_some((mime, ext))
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut offset = 2usize;
    while offset < data.len() {
        if *data.get(offset)? != 0xff {
            return None;
        }
        while data.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *data.get(offset)?;
        offset += 1;
        if matches!(marker, 0xd9 | 0xda) {
            return None;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let len = usize::from(u16::from_be_bytes(data.get(offset..offset.checked_add(2)?)?.try_into().ok()?));
        let end = offset.checked_add(len)?;
        if len < 2 || end > data.len() {
            return None;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) && len >= 8 {
            let h = u16::from_be_bytes(data.get(offset + 3..offset + 5)?.try_into().ok()?);
            let w = u16::from_be_bytes(data.get(offset + 5..offset + 7)?.try_into().ok()?);
            return Some((u32::from(w), u32::from(h)));
        }
        offset = end;
    }
    None
}

/// How a picture is sized in its cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PictureSizing {
    /// Fits inside the cell, keeping its aspect ratio (IMAGE sizing 0).
    #[default]
    Fit,
    /// Stretches to cover the cell, ignoring the aspect ratio (IMAGE sizing 1).
    Fill,
    /// Shown at its own pixel size from the cell's top-left; may run past the cell (IMAGE sizing 2).
    Original,
    /// Shown at the given size in pixels from the cell's top-left (IMAGE sizing 3).
    Custom { width: u32, height: u32 },
}

impl PictureSizing {
    /// The sizing IMAGE's `sizing` code gives, with its optional `height` and `width` in pixels.
    /// `None` when the combination is not valid: a code outside 0–3, height or width given
    /// with codes 0–2, or a custom size missing either dimension or outside 1–16,384.
    pub fn from_code(code: i64, height: Option<i64>, width: Option<i64>) -> Option<Self> {
        match code {
            0..=2 if height.is_none() && width.is_none() => Some(match code {
                0 => PictureSizing::Fit,
                1 => PictureSizing::Fill,
                _ => PictureSizing::Original,
            }),
            3 => Some(PictureSizing::Custom { width: pixels(width?)?, height: pixels(height?)? }),
            _ => None,
        }
    }

    /// Whether this is the default, which files and the model leave out.
    pub fn is_default(&self) -> bool {
        *self == PictureSizing::Fit
    }
}

fn pixels(value: i64) -> Option<u32> {
    (1..=MAX_PICTURE_PIXELS).contains(&value).then_some(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_map_to_sizing_and_reject_invalid_combinations() {
        assert_eq!(PictureSizing::from_code(0, None, None), Some(PictureSizing::Fit));
        assert_eq!(PictureSizing::from_code(1, None, None), Some(PictureSizing::Fill));
        assert_eq!(PictureSizing::from_code(2, None, None), Some(PictureSizing::Original));
        assert_eq!(PictureSizing::from_code(3, Some(40), Some(60)), Some(PictureSizing::Custom { width: 60, height: 40 }));
        assert_eq!(PictureSizing::from_code(0, Some(40), None), None);
        assert_eq!(PictureSizing::from_code(2, None, Some(60)), None);
        assert_eq!(PictureSizing::from_code(3, Some(40), None), None);
        assert_eq!(PictureSizing::from_code(3, Some(0), Some(60)), None);
        assert_eq!(PictureSizing::from_code(3, Some(40), Some(MAX_PICTURE_PIXELS + 1)), None);
        assert_eq!(PictureSizing::from_code(4, None, None), None);
        assert_eq!(PictureSizing::from_code(-1, None, None), None);
    }
}
