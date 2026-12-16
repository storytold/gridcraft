use gridcraft_vector::{MetafileError, MetafileFormat, detect_format};

use crate::support::{minimal_emf, minimal_wmf};

#[test]
fn recognizes_emf_and_both_wmf_headers() {
    assert_eq!(detect_format(&minimal_emf()), Ok(MetafileFormat::Emf));
    assert_eq!(detect_format(&minimal_wmf(true)), Ok(MetafileFormat::WmfPlaceable));
    assert_eq!(detect_format(&minimal_wmf(false)), Ok(MetafileFormat::WmfStandard));
}

#[test]
fn emfplus_container_detects_as_emf() {
    // GC-EMF-009 §7: EMF+ rides in an EMF container; detection is by header
    // signature through craft-metafile::sniff, the same source the parser uses.
    let only = include_bytes!("../fixtures/emfplus_shapes_only.emf");
    let dual = include_bytes!("../fixtures/emfplus_shapes_dual.emf");
    assert_eq!(detect_format(only), Ok(MetafileFormat::Emf));
    assert_eq!(detect_format(dual), Ok(MetafileFormat::Emf));
}

#[test]
fn rejects_empty_short_corrupt_and_raster_input() {
    for bytes in [b"".as_slice(), b"\x01\x00\x00", b"\x89PNG\r\n\x1a\n", b"\xFF\xD8\xFF\xE0", &[0xAB; 64]] {
        assert_eq!(detect_format(bytes), Err(MetafileError::UnsupportedFormat), "{bytes:?}");
    }
    let emf = minimal_emf();
    assert_eq!(detect_format(&emf[..20]), Err(MetafileError::UnsupportedFormat), "short EMF header");
    let mut corrupt = emf.clone();
    corrupt[40] = 0;
    assert_eq!(detect_format(&corrupt), Err(MetafileError::UnsupportedFormat), "bad EMF signature");
    let mut wmf = minimal_wmf(false);
    wmf[2] = 8;
    assert_eq!(detect_format(&wmf), Err(MetafileError::UnsupportedFormat), "bad WMF header size");
}
