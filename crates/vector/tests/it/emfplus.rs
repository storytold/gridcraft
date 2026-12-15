//! GC-EMF-007: real GDI+ EMF+ Only/Dual fixtures through the pinned parser.
//! The parser plays EMF+ records (and skips the classic fallback in dual
//! files); these tests pin the integration contract: EMF+ Only files are not
//! rejected for GDI+'s trailing classic BITBLT stub, dual files render from
//! their EMF+ records, and text needs the resolver like any metafile text.

use std::sync::Arc;

use gridcraft_vector::{
    FaceId, FontRequest, FontResolver, RasterSize, RenderLimits, ResolvedFace, TextLimits, parse, rasterize, rasterize_with_fonts,
};

const ONLY: &[u8] = include_bytes!("../fixtures/emfplus_shapes_only.emf");
const DUAL: &[u8] = include_bytes!("../fixtures/emfplus_shapes_dual.emf");
const TEXT_ONLY: &[u8] = include_bytes!("../fixtures/emfplus_text_only.emf");
const CLASSIC: &[u8] = include_bytes!("../fixtures/vector_simple.emf");

fn limits() -> RenderLimits {
    RenderLimits::DEFAULT
}

#[test]
fn emfplus_only_rasterizes_despite_the_gdiplus_stub_bitblt() {
    let parsed = parse(ONLY, &limits()).expect("parses");
    assert!(parsed.has_emfplus());
    assert_eq!(parsed.item_count(), 4, "the EMF+ shapes were played");
    let diag = parsed.diagnostics();
    assert_eq!(diag.unplayed_raster_ops, 1, "the classic stub BITBLT is counted, visibly: {diag}");
    assert_eq!(diag.skipped_records, 0);
    parsed.ensure_complete().expect("the stub alone does not refuse the picture");
    let raster = rasterize(&parsed, RasterSize::new(320, 256).unwrap(), &limits()).expect("rasterizes");
    assert!(raster.rgba().iter().any(|&b| b != 0), "something was drawn");
}

#[test]
fn emfplus_dual_rasterizes_from_its_plus_records() {
    let (only, dual) = (parse(ONLY, &limits()).unwrap(), parse(DUAL, &limits()).unwrap());
    assert!(dual.has_emfplus());
    assert_eq!(dual.diagnostics().unplayed_raster_ops, 0, "classic fallback records are skipped, not counted");
    assert_eq!(dual.item_count(), only.item_count(), "same picture from the EMF+ records");
    let a = rasterize(&only, RasterSize::new(320, 256).unwrap(), &limits()).unwrap();
    let b = rasterize(&dual, RasterSize::new(320, 256).unwrap(), &limits()).unwrap();
    assert_eq!(a.rgba(), b.rgba(), "Only and Dual render identically through the EMF+ records");
}

#[test]
fn classic_emf_reports_no_emfplus() {
    let parsed = parse(CLASSIC, &limits()).unwrap();
    assert!(!parsed.has_emfplus());
    parsed.ensure_complete().unwrap();
}

struct OneFace(ResolvedFace);

impl FontResolver for OneFace {
    fn resolve(&self, _r: &FontRequest) -> Option<ResolvedFace> {
        Some(self.0.clone())
    }
}

/// GC-F008: the stub exemption is accounted — every counted unplayed raster op
/// must be a proven GDI+ stub BITBLT (ROP 0x00AA0029 after the first EMF+
/// comment). A genuine unsupported ROP, a merely injected EMF+ comment, a
/// signature outside its own record, or a damaged EMF+ stream must not pass.
#[test]
fn stub_exemption_is_accounted_not_blanket() {
    const DSTINVERT_INJECTED: &[u8] = include_bytes!("../fixtures/emfplus_dstinvert_injected.emf");
    const STUB_TWICE: &[u8] = include_bytes!("../fixtures/emfplus_stub_twice.emf");
    const COMMENT_INJECTED: &[u8] = include_bytes!("../fixtures/emfplus_comment_injected_classic.emf");
    const SIG_OUTSIDE: &[u8] = include_bytes!("../fixtures/emfplus_sig_outside.emf");
    const DAMAGED: &[u8] = include_bytes!("../fixtures/emfplus_damaged_comment.emf");
    const CLASSIC_ROP: &[u8] = include_bytes!("../fixtures/emfplus_classic_rop.emf");

    // Genuine Only file: one stub, one unplayed op — accounted, renders.
    let only = parse(ONLY, &limits()).unwrap();
    assert_eq!(only.emfplus_stub_bitblts(), 1);
    assert_eq!(only.diagnostics().unplayed_raster_ops, 1);
    only.ensure_complete().unwrap();

    // Two stubs, two unplayed ops — still fully accounted, renders.
    let twice = parse(STUB_TWICE, &limits()).unwrap();
    assert_eq!(twice.emfplus_stub_bitblts(), 2);
    assert_eq!(twice.diagnostics().unplayed_raster_ops, 2);
    twice.ensure_complete().expect("both unplayed ops are proven stubs");
    rasterize(&twice, RasterSize::new(320, 256).unwrap(), &limits()).expect("renders");

    // Stub + one genuine DSTINVERT: the second op is unaccounted — refused.
    let injected = parse(DSTINVERT_INJECTED, &limits()).unwrap();
    assert!(injected.has_emfplus());
    assert_eq!(injected.emfplus_stub_bitblts(), 1);
    assert_eq!(injected.diagnostics().unplayed_raster_ops, 2, "stub + genuine DSTINVERT");
    assert!(injected.ensure_complete().is_err(), "a genuine unsupported ROP is not exempted");
    assert!(rasterize(&injected, RasterSize::new(320, 256).unwrap(), &limits()).is_err());

    // An EMF+ comment injected into a classic file does not launder its DSTINVERT.
    let classic = parse(COMMENT_INJECTED, &limits()).unwrap();
    assert!(classic.has_emfplus());
    assert_eq!(classic.emfplus_stub_bitblts(), 0, "no stub records in a classic file");
    assert!(classic.ensure_complete().is_err());

    // The plain classic ROP file (DSTINVERT, no EMF+ at all) refuses as before.
    let rop = parse(CLASSIC_ROP, &limits()).unwrap();
    assert!(!rop.has_emfplus());
    assert!(rop.ensure_complete().is_err());

    // Signature bytes outside the comment record's own bounds do not count.
    let outside = parse(SIG_OUTSIDE, &limits()).unwrap();
    assert!(!outside.has_emfplus(), "the identifier must lie inside its record");

    // Damaged EMF+ stream: content is lost and the picture must not read as a
    // successful render (zero placed items is an error, never a blank success).
    let damaged = parse(DAMAGED, &limits()).unwrap();
    assert_eq!(damaged.item_count(), 0, "the drawing comment was destroyed: {damaged:?}");
    assert!(rasterize(&damaged, RasterSize::new(320, 256).unwrap(), &limits()).is_err());
}

/// GC-EMF-008-R1 (GC-F008): the exemption is positional and cbData-checked.
/// A stub in a skipped dual fallback cannot account for a genuine ROP played
/// in a GetDC window; cbData that is too small, beyond its record, or short
/// with nonzero padding unsounds the scan; a truncated stub counts nothing;
/// an extreme record size unsounds the walk even when counters read zero.
#[test]
fn stub_scan_is_positional_and_cbdata_checked() {
    const DUAL_GETDC: &[u8] = include_bytes!("../fixtures/emfplus_dual_getdc_dstinvert.emf");
    const CB_BELOW: &[u8] = include_bytes!("../fixtures/emfplus_cbdata_below_signature.emf");
    const CB_BEYOND: &[u8] = include_bytes!("../fixtures/emfplus_cbdata_beyond_record.emf");
    const CB_PADDING: &[u8] = include_bytes!("../fixtures/emfplus_cbdata_padding.emf");
    const SHORT_STUB: &[u8] = include_bytes!("../fixtures/emfplus_short_bitblt_plus_dstinvert.emf");
    const HUGE_STUB: &[u8] = include_bytes!("../fixtures/emfplus_stub_huge_size.emf");
    const FALSE_COMMENT: &[u8] = include_bytes!("../fixtures/emfplus_false_comment_cbdata.emf");

    // Dual + GetDC DSTINVERT: the trailing stub is in the skipped fallback.
    let dual = parse(DUAL_GETDC, &limits()).unwrap();
    assert_eq!(dual.diagnostics().unplayed_raster_ops, 1, "the GetDC DSTINVERT is played and counted");
    assert_eq!(dual.emfplus_stub_bitblts(), 0, "the fallback stub was never played");
    assert!(dual.emfplus_other_unplayed());
    assert!(dual.ensure_complete().is_err(), "a skipped stub cannot launder a played DSTINVERT");
    assert!(rasterize(&dual, RasterSize::new(320, 256).unwrap(), &limits()).is_err());

    // Only with a truncated (40-byte, ROP-less) stub plus a genuine DSTINVERT.
    let short = parse(SHORT_STUB, &limits()).unwrap();
    assert_eq!(short.diagnostics().unplayed_raster_ops, 1);
    assert_eq!(short.emfplus_stub_bitblts(), 0, "a BITBLT without its ROP field is not a stub");
    assert!(short.ensure_complete().is_err());

    // Genuine stub present but the scan is unsound: exemption denied.
    for (name, bytes) in [("cbData below signature", CB_BELOW), ("cbData beyond record", CB_BEYOND), ("cbData nonzero padding", CB_PADDING)] {
        let parsed = parse(bytes, &limits()).unwrap();
        assert!(!parsed.emfplus_scan_sound(), "{name}: scan must be unsound: {parsed:?}");
        assert_eq!(parsed.emfplus_stub_bitblts(), 1, "{name}: the played stub is still counted");
        assert!(parsed.ensure_complete().is_err(), "{name}: exemption denied");
        assert!(rasterize(&parsed, RasterSize::new(320, 256).unwrap(), &limits()).is_err(), "{name}");
    }

    // Extreme record size: parser stops at the stub, counters read zero, but
    // the walk never reached the rest of the file.
    let huge = parse(HUGE_STUB, &limits()).unwrap();
    assert!(huge.diagnostics().is_complete(), "no counter sees the truncation: {:?}", huge.diagnostics());
    assert!(!huge.emfplus_scan_sound());
    assert!(huge.ensure_complete().is_err(), "an unsound walk refuses even with zero counters");

    // A sole EMF+ comment whose cbData does not cover the identifier is not
    // an EMF+ comment at all.
    let false_comment = parse(FALSE_COMMENT, &limits()).unwrap();
    assert!(!false_comment.has_emfplus());
    assert!(!false_comment.emfplus_scan_sound());
    assert!(false_comment.ensure_complete().is_err());
}

#[test]
fn emfplus_text_needs_and_uses_the_resolver() {
    let parsed = parse(TEXT_ONLY, &limits()).unwrap();
    assert!(parsed.has_text());
    let plain = rasterize(&parsed, RasterSize::new(320, 256).unwrap(), &limits());
    assert!(plain.is_err(), "text still refused without a resolver: {plain:?}");
    let face = ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false).unwrap();
    let with_fonts = rasterize_with_fonts(&parsed, RasterSize::new(320, 256).unwrap(), &limits(), &OneFace(face), &TextLimits::default());
    assert!(with_fonts.is_ok(), "text EMF+ Only renders with a resolver: {with_fonts:?}");
}

/// Walks EMF records from offset 108; returns (offset, type, size) triples.
fn emf_records(bytes: &[u8]) -> Vec<(usize, u32, u32)> {
    let mut out = Vec::new();
    let mut pos = 108usize;
    while pos + 8 <= bytes.len() {
        let typ = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap());
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if size == 0 || pos + size > bytes.len() {
            break;
        }
        out.push((pos, typ, size as u32));
        pos += size;
        if typ == 14 {
            break;
        }
    }
    out
}

/// GC-EMF-011B CR-001: a destination-dependent ROP the pinned parser only
/// approximates over white paper (here the GDI+ stub BITBLT re-roped to
/// SRCINVERT) must not read as exact: the parser counts no loss for it, so
/// the scan records the approximation and the strict gate refuses.
#[test]
fn approximated_rop_is_not_accepted_as_exact() {
    let mut bytes = ONLY.to_vec();
    let (at, _, size) = emf_records(&bytes).into_iter().find(|&(_, t, _)| t == 76 || t == 77).expect("the GDI+ stub BITBLT");
    bytes[at + 40..at + 44].copy_from_slice(&0x0066_0046u32.to_le_bytes()); // SRCINVERT
    if size >= 100 {
        bytes[at + 96..at + 100].copy_from_slice(&32u32.to_le_bytes());
    }
    let parsed = parse(&bytes, &limits()).unwrap();
    assert_eq!(parsed.diagnostics().unplayed_raster_ops, 0, "the parser plays (approximates) SRCINVERT without counting it");
    let err = parsed.ensure_complete().expect_err("approximated ROP must refuse");
    assert!(parsed.unsupported_rendering(), "approximated ROP is unsupported rendering, not damage");
    // The re-roped stub is also extra classic drawing in an EMF+ Only file,
    // so the structural reason legitimately takes priority here; a plain
    // sheared/ROP-only file reports the unsupported reason (unit-tested).
    assert!(
        err.to_string().contains("cannot represent exactly") || err.to_string().contains("structurally unsound"),
        "reason reaches the user: {err}"
    );
    assert!(rasterize(&parsed, RasterSize::new(320, 256).unwrap(), &limits()).is_err());
}

/// CR2 nitpick: unsupported approximated ROPs must be refused as
/// unsupported rendering even when the record walk is sound and the reader
/// reports no losses. A plain EMF with a valid source bitmap and SRCINVERT
/// exercises exactly that path (no classic drawing outside GetDC).
#[test]
fn plain_emf_srcinvert_is_unsupported_rendering_not_structural() {
    fn rec(typ: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    // EMR_BITBLT (76): 24bpp 2x2 source bitmap, SRCINVERT ROP.
    let mut bitblt = vec![0u8; 156];
    bitblt[0..4].copy_from_slice(&76u32.to_le_bytes());
    bitblt[4..8].copy_from_slice(&156u32.to_le_bytes());
    for (at, v) in [(8usize, 0i32), (12, 0), (16, 10), (20, 10), (24, 0), (28, 0), (32, 10), (36, 10)] {
        bitblt[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    bitblt[40..44].copy_from_slice(&0x0066_0046u32.to_le_bytes()); // SRCINVERT
    bitblt[44..48].copy_from_slice(&0i32.to_le_bytes());
    bitblt[48..52].copy_from_slice(&0i32.to_le_bytes());
    bitblt[84..88].copy_from_slice(&100u32.to_le_bytes()); // BMI offset
    bitblt[88..92].copy_from_slice(&40u32.to_le_bytes()); // BMI size
    bitblt[92..96].copy_from_slice(&140u32.to_le_bytes()); // bits offset
    bitblt[96..100].copy_from_slice(&16u32.to_le_bytes()); // bits size
    let bmi = &mut bitblt[100..140];
    bmi[0..4].copy_from_slice(&40u32.to_le_bytes());
    bmi[4..8].copy_from_slice(&2i32.to_le_bytes());
    bmi[8..12].copy_from_slice(&2i32.to_le_bytes());
    bmi[12..14].copy_from_slice(&1u16.to_le_bytes());
    bmi[14..16].copy_from_slice(&24u16.to_le_bytes());
    bmi[20..24].copy_from_slice(&16u32.to_le_bytes());
    for (i, b) in bitblt[140..156].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(17).wrapping_add(3);
    }
    let eof = rec(14, &[0u8; 12]);
    let body = [bitblt, eof].concat();
    let mut header = vec![0u8; 88];
    let total = (88 + body.len()) as u32;
    header[0..4].copy_from_slice(&1u32.to_le_bytes());
    header[4..8].copy_from_slice(&88u32.to_le_bytes());
    for (at, v) in [(8usize, 0i32), (12, 0), (16, 10), (20, 10), (24, 0), (28, 0), (32, 10), (36, 10)] {
        header[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    header[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
    header[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[48..52].copy_from_slice(&total.to_le_bytes());
    header[52..56].copy_from_slice(&2u32.to_le_bytes());
    header[72..76].copy_from_slice(&100i32.to_le_bytes());
    header[76..80].copy_from_slice(&100i32.to_le_bytes());
    header[80..84].copy_from_slice(&100i32.to_le_bytes());
    header[84..88].copy_from_slice(&100i32.to_le_bytes());
    let bytes = [header, body].concat();
    let parsed = parse(&bytes, &limits()).expect("parses");
    assert!(!parsed.has_emfplus());
    assert!(parsed.emfplus_scan_sound(), "the record walk is structurally sound");
    assert!(parsed.diagnostics().is_complete(), "no reader losses reported: {:?}", parsed.diagnostics());
    let err = parsed.ensure_complete().expect_err("approximated ROP must be refused");
    assert!(parsed.unsupported_rendering());
    assert!(err.to_string().contains("cannot represent exactly"), "unsupported-rendering reason: {err}");
    assert!(rasterize(&parsed, RasterSize::new(32, 32).unwrap(), &limits()).is_err());
}

/// GC-EMF-011B CR-009/CR-014: a truncated EMR_EOF body refuses with the
/// structural reason in the message, not zero counters alone.
#[test]
fn truncated_eof_refuses_with_structural_reason() {
    let mut bytes = CLASSIC.to_vec();
    let (at, typ, _) = *emf_records(&bytes).last().expect("records");
    assert_eq!(typ, 14, "fixture ends with EMR_EOF");
    bytes[at + 4..at + 8].copy_from_slice(&8u32.to_le_bytes());
    bytes.truncate(at + 8);
    let total = bytes.len() as u32;
    bytes[48..52].copy_from_slice(&total.to_le_bytes());
    let parsed = parse(&bytes, &limits()).unwrap();
    assert!(parsed.diagnostics().is_complete(), "the parser counts no loss at the bare EOF header");
    let err = parsed.ensure_complete().expect_err("truncated EOF must refuse");
    assert!(err.to_string().contains("structurally unsound"), "message carries the reason: {err}");
}

/// GC-EMF-011B CR-012: a WMF whose record size runs past the file keeps
/// only a prefix in the pinned parser; the boundary walk refuses it with
/// the structural reason. The untouched fixture stays complete.
#[test]
fn truncated_wmf_tail_refuses_with_structural_reason() {
    const WMF: &[u8] = include_bytes!("../fixtures/text_cyrillic.wmf");
    parse(WMF, &limits()).unwrap().ensure_complete().expect("untouched WMF fixture is complete");

    let placeable = WMF[0..4] == [0xD7, 0xCD, 0xC6, 0x9A];
    let hdr = if placeable { 22 } else { 0 };
    let hsize = u16::from_le_bytes(WMF[hdr + 2..hdr + 4].try_into().unwrap()) as usize;
    let mut pos = hdr + hsize * 2;
    let mut starts = Vec::new();
    while pos + 6 <= WMF.len() {
        let words = u32::from_le_bytes(WMF[pos..pos + 4].try_into().unwrap()) as usize;
        if words < 3 || pos + words * 2 > WMF.len() {
            break;
        }
        starts.push(pos);
        pos += words * 2;
    }
    assert!(starts.len() >= 2, "fixture has several records");
    let mut bytes = WMF.to_vec();
    let at = starts[starts.len() - 2];
    let words = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    bytes[at..at + 4].copy_from_slice(&(words + 500).to_le_bytes());
    let parsed = parse(&bytes, &limits()).unwrap();
    let err = parsed.ensure_complete().expect_err("record overrunning the file must refuse");
    assert!(err.to_string().contains("structurally unsound"), "message carries the reason: {err}");
}
