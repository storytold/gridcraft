use std::fmt;

use craft_metafile::Picture;

/// What the metafile reader left out or drew differently.
///
/// A non-zero field does not make the file unreadable: the picture is still
/// returned with what could be read. It does mean the picture may not show
/// everything the file asks for, so the first integration uses the strict
/// contract: call [`crate::ParsedMetafile::ensure_complete`] before drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MetafileDiagnostics {
    /// Records of a type the reader does not play.
    pub skipped_records: u32,
    /// The parse stopped at a limit before the end of the file.
    pub truncated: bool,
    /// Images the file asks to draw that were not read.
    pub dropped_images: u32,
    /// Clip changes that were not applied as the file asks.
    pub ignored_clips: u32,
    /// Raster operations that were not played.
    pub unplayed_raster_ops: u32,
}

impl MetafileDiagnostics {
    /// Whether the reader represented the whole file without known losses.
    pub fn is_complete(&self) -> bool {
        self.skipped_records == 0 && !self.truncated && self.dropped_images == 0 && self.ignored_clips == 0 && self.unplayed_raster_ops == 0
    }

    /// The opposite of [`Self::is_complete`].
    pub fn has_losses(&self) -> bool {
        !self.is_complete()
    }

    pub(crate) fn from_picture(picture: &Picture) -> Self {
        Self {
            skipped_records: picture.skipped_records,
            truncated: picture.truncated,
            dropped_images: picture.dropped_images,
            ignored_clips: picture.ignored_clips,
            unplayed_raster_ops: picture.unplayed_raster_ops,
        }
    }
}

impl fmt::Display for MetafileDiagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "skipped_records={} truncated={} dropped_images={} ignored_clips={} unplayed_raster_ops={}",
            self.skipped_records, self.truncated, self.dropped_images, self.ignored_clips, self.unplayed_raster_ops
        )
    }
}
