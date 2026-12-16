//! Checks of the parsed model before any expensive allocation.
//!
//! `craft-metafile` already enforces its own caps while parsing. This module
//! adds the caller's tighter budget on the model it returned, and checks the
//! placed geometry before `vello_cpu` gets a `RenderContext`.

use std::collections::HashSet;
use std::sync::Arc;

use craft_metafile::{Item, Picture, PlacedItem};
use kurbo::{Affine, BezPath, PathEl, Rect};

use crate::{MetafileError, RenderLimits, TextLimits};

/// A rectangle in a clip region is expanded to a four-line path plus its close.
const REGION_RECT_ELEMENTS: usize = 5;
/// The coordinate bound `craft-metafile`'s `place` already applies.
const MAX_COORD: f64 = 1_000_000.0;

fn add(total: usize, n: usize) -> Result<usize, MetafileError> {
    total.checked_add(n).ok_or(MetafileError::SizeOverflow)
}

fn pixel_bytes(width: u32, height: u32) -> Result<u64, MetafileError> {
    u64::from(width).checked_mul(u64::from(height)).and_then(|pixels| pixels.checked_mul(4)).ok_or(MetafileError::SizeOverflow)
}

fn check_bitmap(width: u32, height: u32, side: u32) -> Result<u64, MetafileError> {
    if width == 0 || height == 0 {
        return Err(MetafileError::ZeroRasterSide);
    }
    if width > side || height > side {
        return Err(MetafileError::BitmapSide { width, height, limit: side });
    }
    pixel_bytes(width, height)
}

fn check_depth(clips: usize, region: bool, limit: usize) -> Result<usize, MetafileError> {
    let depth = clips.checked_add(usize::from(region)).ok_or(MetafileError::SizeOverflow)?;
    if depth > limit { Err(MetafileError::ClipDepth { depth, limit }) } else { Ok(depth) }
}

fn region_elements(region: &Option<Vec<[f32; 4]>>) -> Result<usize, MetafileError> {
    let Some(rects) = region else { return Ok(0) };
    for rect in rects {
        if !rect.iter().all(|v| v.is_finite()) || rect[0] > rect[2] || rect[1] > rect[3] {
            return Err(MetafileError::InvalidGeometry("clip region"));
        }
    }
    rects.len().checked_mul(REGION_RECT_ELEMENTS).ok_or(MetafileError::SizeOverflow)
}

fn add_clip_ops(ops: &mut usize, clips: &[Arc<craft_metafile::ClipPath>], seen: &mut HashSet<usize>) -> Result<(), MetafileError> {
    for clip in clips {
        if seen.insert(Arc::as_ptr(clip) as usize) {
            *ops = add(*ops, clip.segs.len())?;
        }
    }
    Ok(())
}

/// Checks the picture's items, unique pixel buffers and clip structure.
/// `text_limits: None` keeps the pre-004C contract: any text item is unsupported.
pub(crate) fn picture(picture: &Picture, limits: &RenderLimits, text_limits: Option<&TextLimits>) -> Result<(), MetafileError> {
    let item_limit = limits.item_limit();
    if picture.items.len() > item_limit {
        return Err(MetafileError::ItemLimit { count: picture.items.len(), limit: item_limit });
    }
    let path_limit = limits.path_limit();
    let bitmap_limit = limits.bitmap_byte_limit();
    let bitmap_side = limits.bitmap_side_limit();
    let clip_depth = limits.clip_depth_limit();
    let mut path_ops = 0usize;
    let mut bitmap_bytes = 0u64;
    let mut text_chars = 0usize;
    let mut seen_tiles = HashSet::new();
    let mut seen_clips = HashSet::new();
    for item in &picture.items {
        match item {
            Item::Path { segs, region, clips, .. } => {
                check_depth(clips.len(), region.is_some(), clip_depth)?;
                path_ops = add(path_ops, segs.len())?;
                path_ops = add(path_ops, region_elements(region)?)?;
                add_clip_ops(&mut path_ops, clips, &mut seen_clips)?;
            }
            Item::Bitmap { width, height, rgba, region, clips, .. } => {
                check_depth(clips.len(), region.is_some(), clip_depth)?;
                let bytes = check_bitmap(*width, *height, bitmap_side)?;
                let expected = usize::try_from(bytes).map_err(|_| MetafileError::SizeOverflow)?;
                if rgba.len() != expected {
                    return Err(MetafileError::RasterLength { expected, actual: rgba.len() });
                }
                bitmap_bytes = bitmap_bytes.checked_add(bytes).ok_or(MetafileError::SizeOverflow)?;
                path_ops = add(path_ops, region_elements(region)?)?;
                add_clip_ops(&mut path_ops, clips, &mut seen_clips)?;
            }
            Item::Pattern { segs, tile, region, clips, .. } => {
                check_depth(clips.len(), region.is_some(), clip_depth)?;
                path_ops = add(path_ops, segs.len())?;
                path_ops = add(path_ops, region_elements(region)?)?;
                add_clip_ops(&mut path_ops, clips, &mut seen_clips)?;
                // The same brush tile may fill many items; its pixels count once.
                if seen_tiles.insert(Arc::as_ptr(tile) as usize) {
                    let bytes = check_bitmap(tile.width, tile.height, bitmap_side)?;
                    let expected = usize::try_from(bytes).map_err(|_| MetafileError::SizeOverflow)?;
                    if tile.rgba.len() != expected {
                        return Err(MetafileError::RasterLength { expected, actual: tile.rgba.len() });
                    }
                    bitmap_bytes = bitmap_bytes.checked_add(bytes).ok_or(MetafileError::SizeOverflow)?;
                }
            }
            Item::Text(t) => {
                let Some(text_limits) = text_limits else {
                    return Err(MetafileError::UnsupportedRendering("text"));
                };
                check_depth(t.clips.len(), t.region.is_some(), clip_depth)?;
                text_chars = add(text_chars, t.text.chars().count())?;
                if text_chars > text_limits.max_chars_total {
                    return Err(MetafileError::TextLimit { reason: "characters", count: text_chars, limit: text_limits.max_chars_total });
                }
                path_ops = add(path_ops, region_elements(&t.region)?)?;
                add_clip_ops(&mut path_ops, &t.clips, &mut seen_clips)?;
            }
        }
    }
    if bitmap_bytes > bitmap_limit {
        return Err(MetafileError::BitmapBudget { bytes: bitmap_bytes, limit: bitmap_limit });
    }
    if path_ops > path_limit {
        return Err(MetafileError::PathLimit { operations: path_ops, limit: path_limit });
    }
    Ok(())
}

fn point_ok(p: &kurbo::Point) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD
}

fn check_path(path: &BezPath) -> Result<(), MetafileError> {
    for element in path.elements() {
        let ok = match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => point_ok(p),
            PathEl::QuadTo(a, b) => point_ok(a) && point_ok(b),
            PathEl::CurveTo(a, b, c) => point_ok(a) && point_ok(b) && point_ok(c),
            PathEl::ClosePath => true,
        };
        if !ok {
            return Err(MetafileError::InvalidGeometry("coordinate"));
        }
    }
    Ok(())
}

fn check_affine(transform: Affine) -> Result<(), MetafileError> {
    if transform.as_coeffs().iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD) {
        Ok(())
    } else {
        Err(MetafileError::InvalidGeometry("transform"))
    }
}

fn check_rect(rect: Rect) -> Result<(), MetafileError> {
    let finite = [rect.x0, rect.y0, rect.x1, rect.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD);
    if finite && rect.width() >= 0.0 && rect.height() >= 0.0 { Ok(()) } else { Err(MetafileError::InvalidGeometry("bitmap rect")) }
}

fn check_placed_limits(elements: usize, layers: usize, limits: &RenderLimits) -> Result<(), MetafileError> {
    let element_limit = limits.placed_element_limit();
    if elements > element_limit {
        return Err(MetafileError::PlacedGeometry { elements, limit: element_limit });
    }
    let layer_limit = limits.clip_layer_limit();
    if layers > layer_limit {
        return Err(MetafileError::ClipLayers { layers, limit: layer_limit });
    }
    Ok(())
}

/// Charges one clip use: shared geometry is validated once per `Arc`
/// identity (CR-016), while the element/layer counts accrue per use and
/// the budgets are checked as they grow, so a huge shared clip cannot be
/// walked once per item before any limit fires.
fn add_clip_budget(
    clip: &Arc<craft_metafile::PlacedClip>,
    seen: &mut HashSet<usize>,
    elements: &mut usize,
    layers: &mut usize,
    limits: &RenderLimits,
) -> Result<(), MetafileError> {
    if seen.insert(Arc::as_ptr(clip) as usize) {
        check_path(&clip.path)?;
    }
    *elements = add(*elements, clip.path.elements().len())?;
    *layers = add(*layers, 1)?;
    check_placed_limits(*elements, *layers, limits)
}

fn add_region_budget(
    region: &Arc<BezPath>,
    seen: &mut HashSet<usize>,
    elements: &mut usize,
    layers: &mut usize,
    limits: &RenderLimits,
) -> Result<(), MetafileError> {
    if seen.insert(Arc::as_ptr(region) as usize) {
        check_path(region)?;
    }
    *elements = add(*elements, region.elements().len())?;
    *layers = add(*layers, 1)?;
    check_placed_limits(*elements, *layers, limits)
}

/// Checks placed geometry, clip layers and the aggregate element count.
/// With `allow_text`, placed text is checked like other items (its glyph geometry is
/// budgeted separately by the text limits in the renderer).
pub(crate) fn placed(items: &[PlacedItem], limits: &RenderLimits, allow_text: bool) -> Result<(), MetafileError> {
    let mut elements = 0usize;
    let mut layers = 0usize;
    let mut seen_clips: HashSet<usize> = HashSet::new();
    let mut seen_regions: HashSet<usize> = HashSet::new();
    for item in items {
        match item {
            PlacedItem::Path { path, region, clips, .. } => {
                check_path(path)?;
                elements = add(elements, path.elements().len())?;
                if let Some(region) = region {
                    add_region_budget(region, &mut seen_regions, &mut elements, &mut layers, limits)?;
                }
                for clip in clips {
                    add_clip_budget(clip, &mut seen_clips, &mut elements, &mut layers, limits)?;
                }
            }
            PlacedItem::Bitmap { rect, transform, region, clips, .. } => {
                check_rect(*rect)?;
                check_affine(*transform)?;
                elements = add(elements, 4)?;
                if let Some(region) = region {
                    add_region_budget(region, &mut seen_regions, &mut elements, &mut layers, limits)?;
                }
                for clip in clips {
                    add_clip_budget(clip, &mut seen_clips, &mut elements, &mut layers, limits)?;
                }
            }
            PlacedItem::Pattern { path, tile, region, clips, .. } => {
                check_path(path)?;
                check_affine(*tile)?;
                elements = add(elements, path.elements().len())?;
                if let Some(region) = region {
                    add_region_budget(region, &mut seen_regions, &mut elements, &mut layers, limits)?;
                }
                for clip in clips {
                    add_clip_budget(clip, &mut seen_clips, &mut elements, &mut layers, limits)?;
                }
            }
            PlacedItem::Text { transform, clip, region, clips, .. } => {
                if !allow_text {
                    return Err(MetafileError::UnsupportedRendering("text"));
                }
                check_affine(*transform)?;
                if let Some(clip) = clip {
                    check_rect(*clip)?;
                    // CR-015: the renderer pushes this ETO_CLIPPED rect as a
                    // clip layer of paths (render.rs), so it pays the same
                    // one layer + rectangle elements as a region clip.
                    elements = add(elements, REGION_RECT_ELEMENTS)?;
                    layers = add(layers, 1)?;
                    check_placed_limits(elements, layers, limits)?;
                }
                elements = add(elements, 1)?;
                if let Some(region) = region {
                    add_region_budget(region, &mut seen_regions, &mut elements, &mut layers, limits)?;
                }
                for clip in clips {
                    add_clip_budget(clip, &mut seen_clips, &mut elements, &mut layers, limits)?;
                }
            }
        }
    }
    check_placed_limits(elements, layers, limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_metafile::{ClipPath, Item, LineStyle, Picture, Seg, Tile};
    use kurbo::{BezPath, Point};
    use std::sync::Arc;

    fn bitmap(width: u32, height: u32, rgba_len: usize) -> Item {
        Item::Bitmap {
            rect: [0.0, 0.0, 10.0, 10.0],
            transform: [10.0, 0.0, 0.0, 10.0, 0.0, 0.0],
            width,
            height,
            rgba: vec![0; rgba_len],
            region: None,
            clips: Vec::new(),
        }
    }

    fn path(segs: Vec<Seg>, region: Option<Vec<[f32; 4]>>, clips: Vec<Arc<ClipPath>>) -> Item {
        Item::Path { segs, fill: None, stroke: None, line: LineStyle::default(), even_odd: false, region, clips }
    }

    fn picture(items: Vec<Item>) -> Picture {
        Picture { width: 100.0, height: 100.0, items, ..Picture::default() }
    }

    #[test]
    fn item_bitmap_path_and_clip_limits_are_reported() {
        let three = vec![path(vec![], None, vec![]), path(vec![], None, vec![]), path(vec![], None, vec![])];
        let limits = RenderLimits { max_items: 2, ..RenderLimits::default() };
        assert!(matches!(super::picture(&picture(three), &limits, None), Err(MetafileError::ItemLimit { count: 3, limit: 2 })));

        let limits = RenderLimits { max_bitmap_side: 4096, ..RenderLimits::default() };
        assert!(matches!(picture_of(vec![bitmap(5000, 1, 4)], &limits), Err(MetafileError::BitmapSide { limit: 4096, .. })));

        let limits = RenderLimits { max_bitmap_bytes: 100, ..RenderLimits::default() };
        assert!(matches!(picture_of(vec![bitmap(10, 10, 400)], &limits), Err(MetafileError::BitmapBudget { bytes: 400, limit: 100 })));

        let limits = RenderLimits { max_path_ops: 10, ..RenderLimits::default() };
        assert!(matches!(picture_of(vec![path(vec![Seg::Line(0.0, 0.0); 100], None, vec![])], &limits), Err(MetafileError::PathLimit { .. })));

        let clip = Arc::new(ClipPath { segs: vec![], even_odd: false });
        let limits = RenderLimits { max_clip_depth: 2, ..RenderLimits::default() };
        assert!(matches!(
            picture_of(vec![path(vec![], Some(vec![[0.0, 0.0, 1.0, 1.0]]), vec![clip.clone(), clip])], &limits),
            Err(MetafileError::ClipDepth { depth: 3, limit: 2 })
        ));
    }

    fn picture_of(items: Vec<Item>, limits: &RenderLimits) -> Result<(), MetafileError> {
        super::picture(&picture(items), limits, None)
    }

    #[test]
    fn rgba_length_is_checked_before_premultiplying() {
        let limits = RenderLimits::default();
        assert_eq!(picture_of(vec![bitmap(2, 2, 3)], &limits), Err(MetafileError::RasterLength { expected: 16, actual: 3 }));
    }

    #[test]
    fn shared_pattern_tiles_count_once() {
        let tile = Arc::new(Tile { width: 10, height: 10, rgba: vec![0; 400], cell: [1.0, 1.0], origin: [0.0, 0.0] });
        let items = vec![
            Item::Pattern { segs: vec![], even_odd: false, tile: Arc::clone(&tile), region: None, clips: vec![] },
            Item::Pattern { segs: vec![], even_odd: false, tile, region: None, clips: vec![] },
        ];
        let limits = RenderLimits { max_bitmap_bytes: 500, ..RenderLimits::default() };
        assert_eq!(picture_of(items, &limits), Ok(()));
    }

    fn placed_path(path: BezPath, clips: Vec<Arc<craft_metafile::PlacedClip>>) -> PlacedItem {
        PlacedItem::Path { path, fill: None, stroke: None, line: LineStyle::default(), even_odd: false, region: None, clips }
    }

    #[test]
    fn placed_geometry_and_clip_layers_are_checked() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 0..20 {
            path.line_to((f64::from(i), 0.0));
        }
        let limits = RenderLimits { max_placed_elements: 1, ..RenderLimits::default() };
        assert!(matches!(super::placed(&[placed_path(path.clone(), vec![])], &limits, false), Err(MetafileError::PlacedGeometry { .. })));

        let clip = Arc::new(craft_metafile::PlacedClip { path: BezPath::new(), even_odd: false });
        let limits = RenderLimits { max_clip_layers: 1, ..RenderLimits::default() };
        assert!(matches!(
            super::placed(&[placed_path(path, vec![clip.clone(), clip])], &limits, false),
            Err(MetafileError::ClipLayers { layers: 2, limit: 1 })
        ));
    }

    #[test]
    fn non_finite_and_extreme_geometry_is_refused() {
        let mut path = BezPath::new();
        path.move_to(Point::new(f64::INFINITY, 0.0));
        assert_eq!(super::placed(&[placed_path(path, vec![])], &RenderLimits::default(), false), Err(MetafileError::InvalidGeometry("coordinate")));

        let extreme = PlacedItem::Bitmap {
            index: 0,
            rect: kurbo::Rect::new(0.0, 0.0, 1.0, 1.0),
            transform: Affine::new([10_000_000.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            region: None,
            clips: vec![],
        };
        assert_eq!(super::placed(&[extreme], &RenderLimits::default(), false), Err(MetafileError::InvalidGeometry("transform")));
    }

    /// GC-EMF-011B CR-015: an ETO_CLIPPED local rect is one clip layer (the
    /// renderer pushes it as a layer), so it must pay the layer budget.
    #[test]
    fn text_local_clip_pays_a_clip_layer() {
        let mk = || PlacedItem::Text {
            index: 0,
            transform: Affine::IDENTITY,
            clip: Some(kurbo::Rect::new(0.0, 0.0, 10.0, 10.0)),
            region: None,
            clips: vec![],
        };
        let limits = RenderLimits { max_clip_layers: 0, ..RenderLimits::default() };
        assert!(matches!(super::placed(&[mk()], &limits, true), Err(MetafileError::ClipLayers { layers: 1, limit: 0 })));
        assert_eq!(super::placed(&[mk()], &RenderLimits::default(), true), Ok(()), "default budget admits one local clip");
    }

    /// GC-EMF-011B CR-016: a clip shared by many items is validated once
    /// but charged per use, and the element budget fires during the walk
    /// (per-use counting preserved: 3 uses of a 100-element clip plus
    /// 2-element paths exceed a 250-element budget, fit a 400 one).
    #[test]
    fn shared_clip_charged_per_use_validated_once() {
        let mut clip_path = BezPath::new();
        clip_path.move_to((0.0, 0.0));
        for i in 1..100 {
            clip_path.line_to((f64::from(i), 0.0));
        }
        let clip = Arc::new(craft_metafile::PlacedClip { path: clip_path, even_odd: false });
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        let items: Vec<PlacedItem> = (0..3).map(|_| placed_path(path.clone(), vec![Arc::clone(&clip)])).collect();
        let over = RenderLimits { max_placed_elements: 250, ..RenderLimits::default() };
        assert!(
            matches!(super::placed(&items, &over, false), Err(MetafileError::PlacedGeometry { .. })),
            "3 uses x (100 clip + 2 path) elements exceed 250"
        );
        let fits = RenderLimits { max_placed_elements: 400, ..RenderLimits::default() };
        assert_eq!(super::placed(&items, &fits, false), Ok(()), "306 charged elements fit 400");

        // Invalid shared geometry is still caught (on its first use).
        let mut bad_path = BezPath::new();
        bad_path.move_to(Point::new(f64::INFINITY, 0.0));
        let bad_clip = Arc::new(craft_metafile::PlacedClip { path: bad_path, even_odd: false });
        let bad_items: Vec<PlacedItem> = (0..3).map(|_| placed_path(path.clone(), vec![Arc::clone(&bad_clip)])).collect();
        assert_eq!(
            super::placed(&bad_items, &RenderLimits::default(), false),
            Err(MetafileError::InvalidGeometry("coordinate")),
            "shared invalid clip is refused"
        );
    }
}
