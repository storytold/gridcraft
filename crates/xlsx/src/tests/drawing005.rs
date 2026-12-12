//! GC-EMF-005: content-sniffed picture MIME on a hand-built package.
//! Media bytes are never rewritten by this path.

use crate::drawing::image_ext;

/// Minimal EMF header (type 1, size 88, " EMF" signature at 40) + padding.
fn emf_bytes() -> Vec<u8> {
    let mut v = vec![0u8; 88];
    v[0..4].copy_from_slice(&1u32.to_le_bytes());
    v[4..8].copy_from_slice(&88u32.to_le_bytes());
    v[40..44].copy_from_slice(b" EMF");
    v
}

/// Standard WMF header (type 1, 9 words, version 0x0300, size in words) + padding.
fn wmf_bytes() -> Vec<u8> {
    let mut v = vec![0u8; 64];
    v[0..2].copy_from_slice(&1u16.to_le_bytes());
    v[2..4].copy_from_slice(&9u16.to_le_bytes());
    v[4..6].copy_from_slice(&0x0300u16.to_le_bytes());
    v[6..10].copy_from_slice(&32u32.to_le_bytes());
    v
}

#[test]
fn sniffing_finds_metafile_extensions_for_unknown_mimes() {
    assert_eq!(image_ext("application/octet-stream", &emf_bytes()), "emf");
    assert_eq!(image_ext("application/octet-stream", &wmf_bytes()), "wmf");
    assert_eq!(image_ext("application/octet-stream", b"\x89PNG garbage"), "png");
    // A declared known MIME still wins over sniffing in image_ext.
    assert_eq!(image_ext("image/png", &emf_bytes()), "png");
}

/// GC-EMF-009 §7: the XLSX sniffer agrees with the header-based detectors on
/// every supported signature, including the placeable WMF key.
#[test]
fn sniffing_agrees_on_every_supported_signature() {
    let mut placeable = vec![0u8; 64];
    placeable[0..4].copy_from_slice(&0x9AC6_CDD7u32.to_le_bytes());
    assert_eq!(image_ext("application/octet-stream", &placeable), "wmf");
    assert_eq!(image_ext("application/octet-stream", b"\xFF\xD8\xFF\xE0"), "jpeg");
    assert_eq!(image_ext("application/octet-stream", b"GIF89a"), "gif");
    assert_eq!(image_ext("application/octet-stream", b"RIFFxxxxWEBP"), "webp");
    assert_eq!(image_ext("image/x-emf", &emf_bytes()), "emf");
    assert_eq!(image_ext("image/x-wmf", &wmf_bytes()), "wmf");
}
