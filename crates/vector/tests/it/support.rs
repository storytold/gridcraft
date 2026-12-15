//! Small metafiles built from records, so most tests need no binary fixture.

pub const VECTOR_SIMPLE: &[u8] = include_bytes!("../fixtures/vector_simple.emf");
pub const DASH_SOLID: &[u8] = include_bytes!("../fixtures/dash_solid.emf");
pub const NEG_CLIPPATH_OR: &[u8] = include_bytes!("../fixtures/neg_clippath_or.emf");
pub const NEG_TEXT: &[u8] = include_bytes!("../fixtures/neg_text.emf");
pub const STYLES: &[u8] = include_bytes!("../fixtures/styles.emf");
pub const TRANSFORMS: &[u8] = include_bytes!("../fixtures/transforms.emf");
pub const CLIPS: &[u8] = include_bytes!("../fixtures/clips.emf");
pub const PATTERN: &[u8] = include_bytes!("../fixtures/pattern.emf");
pub const ALPHA: &[u8] = include_bytes!("../fixtures/alpha.emf");
pub const GDI_RECT: &[u8] = include_bytes!("../fixtures/gdi_rect.wmf");
pub const GDI_FILLS: &[u8] = include_bytes!("../fixtures/gdi_fills.wmf");
pub const GDI_STROKES: &[u8] = include_bytes!("../fixtures/gdi_strokes.wmf");
pub const GDI_MIXED: &[u8] = include_bytes!("../fixtures/gdi_mixed.wmf");
pub const GDI_MIXED_PLACEABLE: &[u8] = include_bytes!("../fixtures/gdi_mixed_placeable.wmf");
pub const TEXT_LATIN: &[u8] = include_bytes!("../fixtures/text_latin.emf");
pub const TEXT_CYRILLIC: &[u8] = include_bytes!("../fixtures/text_cyrillic.emf");
pub const TEXT_BACKGROUND: &[u8] = include_bytes!("../fixtures/text_background.emf");
pub const TEXT_CLIPPED: &[u8] = include_bytes!("../fixtures/text_clipped.emf");
pub const TEXT_DECOR: &[u8] = include_bytes!("../fixtures/text_decor.emf");
pub const TEXT_ENGINEERING: &[u8] = include_bytes!("../fixtures/text_engineering.emf");
pub const TEXT_MIXED: &[u8] = include_bytes!("../fixtures/text_mixed.emf");
pub const TEXT_MISSING_FONT: &[u8] = include_bytes!("../fixtures/text_missing_font.emf");
pub const TEXT_MISSING_GLYPH: &[u8] = include_bytes!("../fixtures/text_missing_glyph.emf");
pub const TEXT_ROTATED: &[u8] = include_bytes!("../fixtures/text_rotated.emf");
pub const TEXT_WIDTH: &[u8] = include_bytes!("../fixtures/text_width.emf");

fn put_u16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_i32(buf: &mut [u8], at: usize, value: i32) {
    put_u32(buf, at, value as u32);
}

fn emf_record(kind: u32, payload: &[u8]) -> Vec<u8> {
    let size = 8 + payload.len();
    assert_eq!(size % 4, 0, "EMF records are 32-bit aligned");
    let mut out = Vec::with_capacity(size);
    out.extend(kind.to_le_bytes());
    out.extend((size as u32).to_le_bytes());
    out.extend(payload);
    out
}

fn emf_file(records: &[u8], record_count: u32) -> Vec<u8> {
    let mut out = vec![0u8; 108];
    put_u32(&mut out, 0, 1); // EMR_HEADER
    put_u32(&mut out, 4, 108);
    for (at, value) in [(8, 0), (12, 0), (16, 320), (20, 240)] {
        put_i32(&mut out, at, value);
    }
    for (at, value) in [(24, 0), (28, 0), (32, 11_289), (36, 8_467)] {
        put_i32(&mut out, at, value);
    }
    put_u32(&mut out, 40, 0x464D_4520);
    put_u32(&mut out, 44, 0x0001_0000);
    put_u32(&mut out, 52, record_count);
    put_u16(&mut out, 56, 1);
    put_i32(&mut out, 72, 320);
    put_i32(&mut out, 76, 240);
    put_i32(&mut out, 80, 113);
    put_i32(&mut out, 84, 85);
    put_i32(&mut out, 96, 112_890);
    put_i32(&mut out, 100, 84_670);
    out.extend_from_slice(records);
    let total = out.len() as u32;
    put_u32(&mut out, 48, total);
    out
}

fn emf_eof() -> Vec<u8> {
    let mut payload = [0u8; 12];
    payload[8..12].copy_from_slice(&20u32.to_le_bytes()); // SizeLast: this 20-byte record
    emf_record(14, &payload)
}

/// A valid EMF: header, one SETMAPMODE and EOF.
pub fn minimal_emf() -> Vec<u8> {
    let mut records = emf_record(17, &1u32.to_le_bytes());
    records.extend(emf_eof());
    emf_file(&records, 3)
}

/// A valid EMF with a record type the reader does not play.
pub fn emf_with_unknown_record() -> Vec<u8> {
    let mut records = emf_record(999, &[]);
    records.extend(emf_eof());
    emf_file(&records, 3)
}

fn wmf_record(function: u16, params: &[u8]) -> Vec<u8> {
    let size = 6 + params.len();
    assert_eq!(size % 2, 0, "WMF records are 16-bit aligned");
    let mut out = Vec::with_capacity(size);
    out.extend(((size / 2) as u32).to_le_bytes());
    out.extend(function.to_le_bytes());
    out.extend(params);
    out
}

fn placeable_header() -> Vec<u8> {
    let mut head = Vec::with_capacity(22);
    head.extend(0x9AC6_CDD7u32.to_le_bytes());
    head.extend(0u16.to_le_bytes());
    for value in [0i16, 0, 1000, 1000] {
        head.extend(value.to_le_bytes());
    }
    head.extend(1440u16.to_le_bytes());
    head.extend(0u32.to_le_bytes());
    let checksum = head.chunks_exact(2).fold(0u16, |acc, pair| acc ^ u16::from_le_bytes([pair[0], pair[1]]));
    head.extend(checksum.to_le_bytes());
    head
}

fn wmf_file(placeable: bool, records: &[u8]) -> Vec<u8> {
    let mut out = if placeable { placeable_header() } else { Vec::new() };
    // The standard stream starts after any placeable prefix.
    let total_words = ((18 + records.len()) / 2) as u32;
    let mut max_record = 0u32;
    let mut at = 0usize;
    while at + 4 <= records.len() {
        let words = u32::from_le_bytes(records[at..at + 4].try_into().expect("record size"));
        assert!(words >= 3, "WMF records are at least 3 words");
        max_record = max_record.max(words);
        at += words as usize * 2;
    }
    assert_eq!(at, records.len(), "WMF records cover the stream");
    out.extend(1u16.to_le_bytes()); // memory metafile
    out.extend(9u16.to_le_bytes()); // header words
    out.extend(0x0300u16.to_le_bytes());
    out.extend(total_words.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // objects
    out.extend(max_record.to_le_bytes()); // largest record, words
    out.extend(0u16.to_le_bytes()); // parameters
    out.extend(records);
    out
}

/// A tiny WMF with SETMAPMODE and EOF, with or without the placeable header.
pub fn minimal_wmf(placeable: bool) -> Vec<u8> {
    let mut records = wmf_record(0x0103, &1u16.to_le_bytes());
    records.extend(wmf_record(0, &[]));
    wmf_file(placeable, &records)
}

/// A placeable WMF that draws one rectangle, for raster tests.
pub fn wmf_with_rectangle() -> Vec<u8> {
    let mut records = wmf_record(0x0103, &1u16.to_le_bytes());
    // META_RECTANGLE parameters are bottom, right, top, left.
    let mut rect = Vec::new();
    for value in [100i16, 100, 0, 0] {
        rect.extend(value.to_le_bytes());
    }
    records.extend(wmf_record(0x041B, &rect));
    records.extend(wmf_record(0, &[]));
    wmf_file(true, &records)
}
