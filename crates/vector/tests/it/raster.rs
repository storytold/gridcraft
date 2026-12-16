use gridcraft_vector::{MetafileError, RasterSize, RenderLimits, parse, rasterize};

use crate::support::{ALPHA, CLIPS, DASH_SOLID, NEG_CLIPPATH_OR, NEG_TEXT, PATTERN, STYLES, TRANSFORMS, VECTOR_SIMPLE, wmf_with_rectangle};

fn size(width: u32, height: u32) -> RasterSize {
    RasterSize::new(width, height).expect("valid size")
}

fn render(bytes: &[u8], width: u32, height: u32) -> gridcraft_vector::Raster {
    let parsed = parse(bytes, &RenderLimits::default()).expect("parses");
    rasterize(&parsed, size(width, height), &RenderLimits::default()).expect("renders")
}

fn has_opaque(raster: &gridcraft_vector::Raster) -> bool {
    raster.rgba().chunks_exact(4).any(|p| p[3] == 255)
}

fn has_transparent(raster: &gridcraft_vector::Raster) -> bool {
    raster.rgba().chunks_exact(4).any(|p| p[3] == 0)
}

#[test]
fn vector_emf_renders_rgba_at_the_requested_size_with_a_transparent_background() {
    let raster = render(VECTOR_SIMPLE, 320, 240);
    assert_eq!(raster.size(), size(320, 240));
    assert_eq!(raster.rgba().len(), 320 * 240 * 4);
    assert!(has_opaque(&raster), "the filled and stroked shapes are drawn");
    assert!(has_transparent(&raster), "unpainted background stays transparent");
}

#[test]
fn wmf_renders_a_vector_rectangle() {
    let raster = render(&wmf_with_rectangle(), 200, 150);
    assert_eq!(raster.size(), size(200, 150));
    assert!(has_opaque(&raster));
}

#[test]
fn styles_dashes_and_patterns_render() {
    for (bytes, width, height) in [(STYLES, 480, 400), (DASH_SOLID, 320, 240), (PATTERN, 640, 360)] {
        let raster = render(bytes, width, height);
        assert!(has_opaque(&raster), "{width}x{height}");
    }
}

#[test]
fn transforms_and_clips_render() {
    for (bytes, width, height) in [(TRANSFORMS, 640, 360), (CLIPS, 640, 360)] {
        assert!(has_opaque(&render(bytes, width, height)), "{width}x{height}");
    }
    assert!(has_transparent(&render(CLIPS, 640, 360)), "a clip leaves unpainted pixels");
}

#[test]
fn bitmap_alpha_and_mixed_content_render() {
    let raster = render(ALPHA, 640, 360);
    let alphas: Vec<u8> = raster.rgba().chunks_exact(4).map(|p| p[3]).collect();
    assert!(alphas.contains(&255), "opaque content");
    assert!(alphas.iter().any(|a| *a > 0 && *a < 255), "alpha blends to intermediate values");
}

fn assert_repeats(bytes: &[u8]) {
    let parsed = parse(bytes, &RenderLimits::default()).expect("parses");
    let items = parsed.item_count();
    let diagnostics = parsed.diagnostics();
    let small = rasterize(&parsed, size(320, 180), &RenderLimits::default()).expect("small render");
    let large = rasterize(&parsed, size(640, 360), &RenderLimits::default()).expect("large render");
    let again = rasterize(&parsed, size(320, 180), &RenderLimits::default()).expect("small render again");
    assert_eq!(small.rgba(), again.rgba(), "same size is deterministic");
    assert_eq!(small.size(), size(320, 180));
    assert_eq!(large.size(), size(640, 360));
    assert_ne!(small.rgba().len(), large.rgba().len());
    assert_eq!(parsed.item_count(), items, "the model still has its items");
    assert_eq!(parsed.diagnostics(), diagnostics, "the model still has its diagnostics");
}

#[test]
fn one_parse_renders_again_for_a_bitmap_picture() {
    assert_repeats(ALPHA);
}

#[test]
fn one_parse_renders_again_for_a_pattern_picture() {
    assert_repeats(PATTERN);
}

#[test]
fn incomplete_parse_is_refused_before_drawing() {
    let parsed = parse(NEG_CLIPPATH_OR, &RenderLimits::default()).expect("well-formed");
    assert!(matches!(rasterize(&parsed, size(640, 360), &RenderLimits::default()), Err(MetafileError::Incomplete(_, _))));
}

#[test]
fn text_is_refused_as_unsupported_rendering() {
    let parsed = parse(NEG_TEXT, &RenderLimits::default()).expect("well-formed");
    assert_eq!(rasterize(&parsed, size(640, 360), &RenderLimits::default()).unwrap_err(), MetafileError::UnsupportedRendering("text"));
}

#[test]
fn oversized_zero_and_over_limit_targets_are_refused() {
    assert_eq!(RasterSize::new(0, 10), Err(MetafileError::ZeroRasterSide));
    let parsed = parse(VECTOR_SIMPLE, &RenderLimits::default()).expect("parses");
    assert!(matches!(rasterize(&parsed, size(4097, 1), &RenderLimits::default()), Err(MetafileError::RasterTooLarge { reason: "side", .. })));
    let strict = RenderLimits { max_pixels: 100, ..RenderLimits::default() };
    assert!(matches!(rasterize(&parsed, size(20, 20), &strict), Err(MetafileError::RasterTooLarge { reason: "pixels", .. })));
}

#[test]
fn malformed_input_is_an_error_not_a_raster() {
    assert_eq!(parse(b"not a metafile", &RenderLimits::default()).unwrap_err(), MetafileError::UnsupportedFormat);
}
