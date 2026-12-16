use std::fmt;

use crate::MetafileError;

/// The metafile containers GridCraft reads.
///
/// EMF+ is not a separate file format here: it is played inside an EMF
/// container by `craft-metafile`. PICT and CGM, which `craft-metafile` also
/// reads, are deliberately outside GridCraft's scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MetafileFormat {
    Emf,
    /// WMF with the 22-byte placeable header.
    WmfPlaceable,
    /// WMF with only the standard 9-word header.
    WmfStandard,
}

impl MetafileFormat {
    pub fn is_emf(self) -> bool {
        matches!(self, Self::Emf)
    }

    pub fn is_wmf(self) -> bool {
        matches!(self, Self::WmfPlaceable | Self::WmfStandard)
    }
}

impl fmt::Display for MetafileFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Emf => "EMF",
            Self::WmfPlaceable => "placeable WMF",
            Self::WmfStandard => "WMF",
        })
    }
}

/// The placeable WMF header key ([MS-WMF] 2.2.2.9).
const WMF_PLACEABLE_KEY: u32 = 0x9AC6_CDD7;

/// Recognizes EMF and WMF from their headers, never from a MIME type or a
/// file extension. Empty, short, corrupt and raster inputs are unsupported.
pub fn detect_format(bytes: &[u8]) -> Result<MetafileFormat, MetafileError> {
    match craft_metafile::sniff(bytes) {
        Some(craft_metafile::Kind::Emf) => Ok(MetafileFormat::Emf),
        Some(craft_metafile::Kind::Wmf) => Ok(if is_placeable_wmf(bytes) { MetafileFormat::WmfPlaceable } else { MetafileFormat::WmfStandard }),
        _ => Err(MetafileError::UnsupportedFormat),
    }
}

fn is_placeable_wmf(bytes: &[u8]) -> bool {
    let Some(key) = bytes.get(..4) else { return false };
    u32::from_le_bytes(key.try_into().expect("four bytes")) == WMF_PLACEABLE_KEY
}
