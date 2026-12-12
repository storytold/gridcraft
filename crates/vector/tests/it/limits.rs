use gridcraft_vector::{MetafileError, ParsedMetafile, Raster, RasterSize, RenderLimits, parse, rasterize};

use crate::support::{ALPHA, CLIPS, STYLES, VECTOR_SIMPLE};

fn size(width: u32, height: u32) -> RasterSize {
    RasterSize::new(width, height).expect("valid size")
}

#[test]
fn default_limits_accept_sizes_up_to_the_texture_side() {
    let limits = RenderLimits::default();
    for (width, height) in [(1, 1), (640, 480), (4096, 4096)] {
        assert_eq!(limits.check_size(size(width, height)), Ok(()), "{width}x{height}");
    }
    assert_eq!(size(4096, 4096).checked_rgba_bytes(), Some(64 * 1024 * 1024));
}

#[test]
fn zero_sides_are_refused() {
    assert_eq!(RasterSize::new(0, 1), Err(MetafileError::ZeroRasterSide));
    assert_eq!(RasterSize::new(1, 0), Err(MetafileError::ZeroRasterSide));
    assert_eq!(RasterSize::new(0, 0), Err(MetafileError::ZeroRasterSide));
}

#[test]
fn side_area_and_rgba_limits_are_refused() {
    let limits = RenderLimits::default();
    assert!(matches!(limits.check_size(size(4097, 1)), Err(MetafileError::RasterTooLarge { reason: "side", .. })));
    let area = RenderLimits { max_pixels: 100, ..RenderLimits::default() };
    assert!(matches!(area.check_size(size(11, 10)), Err(MetafileError::RasterTooLarge { reason: "pixels", .. })));
    let bytes = RenderLimits { max_rgba_bytes: 100, ..RenderLimits::default() };
    assert!(matches!(bytes.check_size(size(10, 10)), Err(MetafileError::RasterTooLarge { reason: "RGBA bytes", .. })));
}

#[test]
fn arithmetic_overflow_is_reported_and_absolute_limits_cannot_be_loosened() {
    let huge = size(u32::MAX, u32::MAX);
    assert_eq!(huge.checked_rgba_bytes(), None);
    let permissive = RenderLimits { max_side: u32::MAX, max_pixels: u64::MAX, max_rgba_bytes: u64::MAX, ..RenderLimits::default() };
    assert!(matches!(permissive.check_size(huge), Err(MetafileError::RasterTooLarge { reason: "side", .. })));
    assert_eq!(Raster::new(huge, Vec::new()).unwrap_err(), MetafileError::SizeOverflow);
    let encoded = RenderLimits { max_encoded_bytes: usize::MAX, ..RenderLimits::default() };
    assert!(matches!(encoded.check_encoded_len(64 * 1024 * 1024 + 1), Err(MetafileError::EncodedTooLarge { .. })));
}

#[test]
fn stricter_caller_limits_apply() {
    let limits = RenderLimits { max_side: 50, max_pixels: 2500, max_rgba_bytes: 10_000, ..RenderLimits::default() };
    assert_eq!(limits.check_size(size(50, 50)), Ok(()));
    assert!(matches!(limits.check_size(size(51, 1)), Err(MetafileError::RasterTooLarge { reason: "side", .. })));
}

#[test]
fn encoded_limit_is_checked_before_parsing() {
    let limits = RenderLimits { max_encoded_bytes: 8, ..RenderLimits::default() };
    assert_eq!(parse(&[0u8; 9], &limits).unwrap_err(), MetafileError::EncodedTooLarge { size: 9, limit: 8 });
}

fn picture(bytes: &[u8]) -> ParsedMetafile {
    parse(bytes, &RenderLimits::default()).expect("fixture parses")
}

#[test]
fn model_and_placed_limits_refuse_before_drawing() {
    let target = size(640, 360);
    assert!(matches!(
        rasterize(&picture(STYLES), target, &RenderLimits { max_items: 1, ..RenderLimits::default() }),
        Err(MetafileError::ItemLimit { .. })
    ));
    assert!(matches!(
        rasterize(&picture(VECTOR_SIMPLE), target, &RenderLimits { max_path_ops: 1, ..RenderLimits::default() }),
        Err(MetafileError::PathLimit { .. })
    ));
    assert!(matches!(
        rasterize(&picture(ALPHA), target, &RenderLimits { max_bitmap_side: 1, ..RenderLimits::default() }),
        Err(MetafileError::BitmapSide { .. })
    ));
    assert!(matches!(
        rasterize(&picture(ALPHA), target, &RenderLimits { max_bitmap_bytes: 16, ..RenderLimits::default() }),
        Err(MetafileError::BitmapBudget { .. })
    ));
    assert!(matches!(
        rasterize(&picture(CLIPS), target, &RenderLimits { max_clip_depth: 0, ..RenderLimits::default() }),
        Err(MetafileError::ClipDepth { .. })
    ));
    assert!(matches!(
        rasterize(&picture(CLIPS), target, &RenderLimits { max_clip_layers: 1, ..RenderLimits::default() }),
        Err(MetafileError::ClipLayers { .. })
    ));
    assert!(matches!(
        rasterize(&picture(VECTOR_SIMPLE), target, &RenderLimits { max_placed_elements: 1, ..RenderLimits::default() }),
        Err(MetafileError::PlacedGeometry { .. })
    ));
}

#[test]
fn raster_buffer_must_match_its_size() {
    let two_by_two = size(2, 2);
    assert!(Raster::new(two_by_two, vec![0; 16]).is_ok());
    assert_eq!(Raster::new(two_by_two, vec![0; 15]).unwrap_err(), MetafileError::RasterLength { expected: 16, actual: 15 });
}
