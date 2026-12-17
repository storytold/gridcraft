//! Picture fills: layout into `Prim::Image`, tiling, and the raster painter.

use std::sync::Arc;

use gridcraft_model::{ChartPictureFill, ChartSeriesFormat, ChartTextFormat, ChartTile};

use super::*;

/// A 1×1 opaque-red PNG (70 bytes).
const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";
/// A 1×1 opaque-red GIF, BMP and TIFF (43, 58 and 143 bytes).
const RED_GIF_B64: &str = "R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==";
const RED_BMP_B64: &str = "Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAADEDgAAxA4AAAAAAAAAAAAAAAD/AA==";
const RED_TIFF_B64: &str = "SUkqAAgAAAAKAAABBAABAAAAAQAAAAEBBAABAAAAAQAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAABAAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAAAQAAABcBBAABAAAAAwAAABwBAwABAAAAAQAAAAAAAAAIAAgACAD/AAA=";

const BAR: Rgba = [12, 34, 56, 255];

fn red_png() -> Arc<Vec<u8>> {
    Arc::new(gridcraft_model::b64::decode(RED_PNG_B64).unwrap_or_default())
}

fn red_picture(tile: Option<ChartTile>) -> ChartPictureFill {
    ChartPictureFill { data: red_png(), mime: "image/png".into(), tile, ..Default::default() }
}

/// A one-bar column chart with nothing else that could paint the series colour.
fn bar_chart() -> (Chart, ChartData) {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.x_title = None;
    c.y_title = None;
    let data = ChartData { categories: vec!["A".into()], series: vec![series("S", &[5.0], BAR, ChartKind::ColumnClustered)], ..Default::default() };
    (c, data)
}

fn bar_rect(prims: &[Prim]) -> [f32; 4] {
    prims
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == BAR => Some([*x, *y, *w, *h]),
            _ => None,
        })
        .unwrap_or_default()
}

fn images(prims: &[Prim]) -> Vec<&Prim> {
    prims.iter().filter(|p| matches!(p, Prim::Image { .. })).collect()
}

#[test]
fn a_bar_picture_is_one_image_prim_for_the_bar_rect() {
    let (mut c, data) = bar_chart();
    let plain = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let expected = bar_rect(&plain);
    assert!(expected[2] > 0.0 && expected[3] > 0.0, "the plain bar is a filled rect");

    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(None)), ..Default::default() });
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let found = images(&prims);
    assert_eq!(found.len(), 1, "one picture, one image primitive: {found:?}");
    let Prim::Image { x, y, w, h, data: bytes, mime, alpha, source, clip } = found[0] else { return };
    let eps = 0.01;
    assert!((x - expected[0]).abs() < eps && (y - expected[1]).abs() < eps, "{x},{y} vs {expected:?}");
    assert!((w - expected[2]).abs() < eps && (h - expected[3]).abs() < eps, "{w},{h} vs {expected:?}");
    assert_eq!(*alpha, 1.0);
    assert_eq!(mime, "image/png");
    assert_eq!(bytes.as_slice(), red_png().as_slice());
    assert!(source.is_none(), "an uncropped, untiled picture needs no source rect");
    assert!(clip.is_none(), "a rectangle needs no clip polygon");
    assert!(bar_rect(&prims).iter().all(|v| *v == 0.0), "the picture replaces the bar's solid fill");
}

/// A one-slice pie: one wedge with nothing else that could paint its area.
fn pie_chart() -> (Chart, ChartData) {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.x_title = None;
    c.y_title = None;
    let data = ChartData { categories: vec!["A".into()], series: vec![series("S", &[5.0], BAR, ChartKind::Pie)], ..Default::default() };
    (c, data)
}

#[test]
fn a_wedge_picture_is_one_image_clipped_to_its_sector() {
    let (mut c, data) = pie_chart();
    let plain = render(&c, &data, 320.0, 240.0, &ApproxMeasure);
    assert!(images(&plain).is_empty(), "a plain wedge paints no picture");
    assert!(plain.iter().any(|p| matches!(p, Prim::Wedge { .. })), "the plain slice stays a wedge");

    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(None)), ..Default::default() });
    let prims = render(&c, &data, 320.0, 240.0, &ApproxMeasure);
    let found = images(&prims);
    assert_eq!(found.len(), 1, "one picture, one image primitive: {found:?}");
    let Prim::Image { x, y, w, h, clip: Some(clip), .. } = found[0] else {
        panic!("the wedge picture is an image with a clip polygon: {:?}", found[0]);
    };
    assert!(clip.len() > 4, "a sector is not a rectangle: {clip:?}");
    assert!(clip.iter().all(|p| p[0].is_finite() && p[1].is_finite()), "{clip:?}");
    // The clip stays inside the image box (with a little slack for the arcs' chord points).
    let eps = 0.5;
    assert!(clip.iter().all(|p| p[0] >= *x - eps && p[0] <= x + w + eps && p[1] >= *y - eps && p[1] <= y + h + eps), "{clip:?} vs {x},{y},{w},{h}");
    assert!(!prims.iter().any(|p| matches!(p, Prim::Wedge { .. })), "the picture replaces the solid wedge");
}

#[test]
fn raster_masks_a_picture_by_its_clip_polygon() {
    let clip = vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
    let prim =
        Prim::Image { x: 0.0, y: 0.0, w: 10.0, h: 10.0, data: red_png(), mime: "image/png".into(), alpha: 1.0, source: None, clip: Some(clip) };
    let background = [0, 0, 255, 255];
    let pixels = rasterize(&[prim], 10, 10, background);
    let at = |x: usize, y: usize| (y * 10 + x) * 4;
    assert_eq!(pixels.get(at(1, 1)..at(1, 1) + 4), Some(&[255, 0, 0, 255][..]), "inside the triangle");
    assert_eq!(pixels.get(at(9, 9)..at(9, 9) + 4), Some(&background[..]), "outside the triangle stays background");
    assert_eq!(pixels.get(at(8, 8)..at(8, 8) + 4), Some(&background[..]), "past the hypotenuse stays background");
}

#[test]
fn a_wedge_picture_raster_keeps_pixels_outside_the_sector() {
    let (mut c, data) = pie_chart();
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(None)), ..Default::default() });
    let prims = render(&c, &data, 160.0, 120.0, &ApproxMeasure);
    let pixels = rasterize(&prims, 160, 120, [255, 255, 255, 255]);
    let at = |x: usize, y: usize| (y * 160 + x) * 4;
    assert_eq!(pixels.get(at(70, 40)..at(70, 40) + 4), Some(&[255, 0, 0, 255][..]), "inside the sector shows the image");
    assert_eq!(pixels.get(at(1, 1)..at(1, 1) + 4), Some(&[255, 255, 255, 255][..]), "the corner stays background");
}

#[test]
fn an_area_picture_is_clipped_to_its_strip() {
    let mut c = chart(ChartKind::Area);
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(None)), ..Default::default() });
    let data = sample(ChartKind::Area);
    let prims = render(&c, &data, 320.0, 240.0, &ApproxMeasure);
    let found = images(&prims);
    assert!(!found.is_empty(), "the area picture is drawn");
    for p in found {
        let Prim::Image { x, y, w, h, clip: Some(clip), .. } = p else { panic!("an area picture needs a clip polygon: {p:?}") };
        let eps = 0.5;
        assert!(clip.len() >= 3, "{clip:?}");
        assert!(
            clip.iter().all(|q| q[0] >= *x - eps && q[0] <= x + w + eps && q[1] >= *y - eps && q[1] <= y + h + eps),
            "{clip:?} vs {x},{y},{w},{h}"
        );
    }
}

#[test]
fn a_tiled_picture_is_a_grid_clipped_to_the_bar() {
    let (mut c, data) = bar_chart();
    let plain = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let expected = bar_rect(&plain);
    let tile = ChartTile { scale_x: Some(50.0), scale_y: Some(50.0), ..Default::default() };
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(Some(tile))), ..Default::default() });
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let found = images(&prims);
    assert!(found.len() > 1, "a 50% tile repeats: {}", found.len());
    let eps = 0.01;
    for p in &found {
        let Prim::Image { x, y, w, h, .. } = p else { continue };
        assert!(*x >= expected[0] - eps && *y >= expected[1] - eps, "{p:?} outside {expected:?}");
        assert!(x + w <= expected[0] + expected[2] + eps && y + h <= expected[1] + expected[3] + eps, "{p:?} outside {expected:?}");
    }
    let mut xs: Vec<f32> = found
        .iter()
        .filter_map(|p| match p {
            Prim::Image { x, .. } => Some(*x),
            _ => None,
        })
        .collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < eps);
    assert!(xs.len() > 1, "tiles start at several columns: {xs:?}");
}

#[test]
fn a_mirrored_clipped_tile_samples_the_mirrored_part_of_the_crop() {
    let (mut c, data) = bar_chart();
    // 60% tiles: the second tile is cut at the bar's right edge, keeping its left 0..2/3.
    let tile = ChartTile { scale_x: Some(60.0), scale_y: Some(100.0), mirror: Some("x".into()), ..Default::default() };
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(red_picture(Some(tile))), ..Default::default() });
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let mut tiles: Vec<(f32, [f32; 4])> = images(&prims)
        .into_iter()
        .filter_map(|p| match p {
            Prim::Image { x, source, .. } => Some((*x, (*source).unwrap_or([0.0, 0.0, 1.0, 1.0]))),
            _ => None,
        })
        .collect();
    tiles.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert!(tiles.len() >= 2, "a 60% tile repeats: {}", tiles.len());
    let (_, first) = tiles[0];
    let (_, second) = tiles[1];
    assert!((first[0]).abs() < 1e-3 && (first[2] - 1.0).abs() < 1e-3, "the first tile shows the whole picture: {first:?}");
    // Mirror the full tile first, then clip: the visible 0..2/3 is the crop's 1..1/3.
    assert!((second[0] - 1.0).abs() < 1e-3, "the mirrored tile starts at the crop's end: {second:?}");
    assert!((second[2] - 1.0 / 3.0).abs() < 1e-3, "and ends a third of the way in: {second:?}");
}

#[test]
fn a_reversed_source_crop_is_painted_by_the_rasteriser() {
    let prims = vec![Prim::Image {
        x: 0.0,
        y: 0.0,
        w: 2.0,
        h: 2.0,
        data: red_png(),
        mime: "image/png".into(),
        alpha: 1.0,
        source: Some([1.0, 0.0, 0.0, 1.0]),
        clip: None,
    }];
    let out = rasterize(&prims, 2, 2, [0, 0, 0, 255]);
    assert!(out.chunks(4).all(|px| px == [255, 0, 0, 255]), "a mirrored tile's reversed crop still paints: {out:?}");
}

/// `source_rect` holds crop insets, not edges: a right inset of 20% shows the left 80% of the
/// picture instead of a zero-height source rectangle that the guard drops as unrenderable.
#[test]
fn crop_insets_show_the_picture_the_insets_leave() {
    let (mut c, data) = bar_chart();
    let mut fill = red_picture(None);
    fill.source_rect = Some([0.0, 0.0, 20.0, 0.0]);
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(fill), ..Default::default() });
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let found = images(&prims);
    assert!(!found.is_empty(), "a right inset of 20% still shows the picture");
    let mut checked = 0;
    for p in &found {
        let Prim::Image { source, .. } = p else { continue };
        let Some(source) = source else { continue };
        checked += 1;
        assert!((source[0]).abs() < 1e-6 && (source[2] - 0.8).abs() < 1e-6, "the source is the left 80%: {source:?}");
        assert!((source[3] - 1.0).abs() < 1e-6, "no vertical crop was asked for: {source:?}");
    }
    assert!(checked > 0, "the crop reaches the source rect");
}

/// A left inset of 50% keeps the right half of the picture, not the left half.
#[test]
fn a_left_crop_keeps_the_right_half_of_the_source() {
    let (mut c, data) = bar_chart();
    let mut fill = red_picture(None);
    fill.source_rect = Some([50.0, 0.0, 0.0, 0.0]);
    c.format.series.insert(0, ChartSeriesFormat { picture: Some(fill), ..Default::default() });
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let sources: Vec<[f32; 4]> = images(&prims)
        .iter()
        .filter_map(|p| match p {
            Prim::Image { source, .. } => *source,
            _ => None,
        })
        .collect();
    assert!(!sources.is_empty(), "the cropped picture still paints");
    assert!(
        sources.iter().all(|source| (source[0] - 0.5).abs() < 1e-6 && (source[2] - 1.0).abs() < 1e-6),
        "the source starts halfway in and keeps the right edge: {sources:?}"
    );
}

#[test]
fn a_text_picture_paints_behind_its_text_role() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = false;
    c.format.text.insert("title".into(), ChartTextFormat { picture: Some(red_picture(None)), ..Default::default() });
    let data = sample(ChartKind::ColumnClustered);
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let found = images(&prims);
    assert_eq!(found.len(), 1, "the title's picture covers its text box: {found:?}");
    let Prim::Image { w, h, alpha, .. } = found[0] else { return };
    assert!(*w > 0.0 && *h > 0.0 && *alpha == 1.0);
    let image_index = prims.iter().position(|p| matches!(p, Prim::Image { .. })).expect("the picture draws");
    let title_index = prims.iter().position(|p| matches!(p, Prim::Text { role, .. } if role == "title")).expect("the title text paints");
    assert!(image_index < title_index, "the text paints after its picture");
}

#[test]
fn raster_paints_the_picture_into_the_centre_pixel() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 10.0, h: 10.0, data: red_png(), mime: "image/png".into(), alpha: 1.0, source: None, clip: None };
    let pixels = rasterize(&[prim], 10, 10, [0, 0, 0, 255]);
    assert_eq!(pixels.len(), 10 * 10 * 4);
    let centre = (5 * 10 + 5) * 4;
    assert_eq!(pixels.get(centre..centre + 4), Some(&[255, 0, 0, 255][..]));
    assert_eq!(pixels.get(0..4), Some(&[255, 0, 0, 255][..]), "the picture covers the whole box");
}

#[test]
fn raster_composites_the_picture_alpha_over_the_background() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 4.0, h: 4.0, data: red_png(), mime: "image/png".into(), alpha: 0.5, source: None, clip: None };
    let pixels = rasterize(&[prim], 4, 4, [255, 255, 255, 255]);
    assert_eq!(pixels.first(), Some(&255), "red stays");
    let green = pixels.get(1).copied().unwrap_or(0);
    assert!((126..=128).contains(&green), "half red over white leaves half green: {green}");
    assert_eq!(pixels.get(3), Some(&255), "opaque canvas");
}

#[test]
fn charts_without_pictures_emit_no_images_and_keep_their_pixels() {
    for kind in [ChartKind::ColumnClustered, ChartKind::LineMarkers, ChartKind::Area, ChartKind::Pie] {
        let c = chart(kind);
        let data = sample(kind);
        let prims = render(&c, &data, 320.0, 240.0, &ApproxMeasure);
        assert!(images(&prims).is_empty(), "{kind:?} painted a picture");
        let pixels = rasterize(&prims, 320, 240, [255, 255, 255, 255]);
        assert!(pixels.chunks(4).any(|p| p != [255, 255, 255, 255]), "{kind:?} rasterised to an empty canvas");
    }
    // An explicit empty series format is neutral: the same primitives and pixels as no format.
    let (mut c, data) = bar_chart();
    let plain = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    c.format.series.insert(0, ChartSeriesFormat::default());
    let with_empty = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    assert_eq!(plain, with_empty);
    assert_eq!(rasterize(&plain, 240, 160, [255, 255, 255, 255]), rasterize(&with_empty, 240, 160, [255, 255, 255, 255]));
}

#[test]
fn raster_decodes_gif_bmp_and_tiff_pictures() {
    for (mime, b64, format) in [
        ("image/gif", RED_GIF_B64, image::ImageFormat::Gif),
        ("image/bmp", RED_BMP_B64, image::ImageFormat::Bmp),
        ("image/tiff", RED_TIFF_B64, image::ImageFormat::Tiff),
    ] {
        assert!(format.reading_enabled(), "{mime} decoding is not compiled in");
        let data = Arc::new(gridcraft_model::b64::decode(b64).unwrap_or_default());
        let prim = Prim::Image { x: 0.0, y: 0.0, w: 4.0, h: 4.0, data, mime: mime.into(), alpha: 1.0, source: None, clip: None };
        let pixels = rasterize(&[prim], 4, 4, [0, 0, 0, 255]);
        let centre = (2 * 4 + 2) * 4;
        assert_eq!(pixels.get(centre..centre + 4), Some(&[255, 0, 0, 255][..]), "{mime}");
        assert_eq!(pixels.get(0..4), Some(&[255, 0, 0, 255][..]), "{mime}");
    }
}

#[test]
fn raster_skips_pictures_in_formats_it_cannot_decode() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 2.0, h: 2.0, data: red_png(), mime: "image/x-emf".into(), alpha: 1.0, source: None, clip: None };
    let pixels = rasterize(&[prim], 2, 2, [7, 8, 9, 255]);
    assert!(pixels.chunks(4).all(|p| p == [7, 8, 9, 255]), "the background is untouched: {pixels:?}");
}

/// Clipping an image that crosses the chart boundary keeps the matching source region instead of
/// stretching the whole payload into the visible remainder.
#[test]
fn a_clipped_image_shows_the_matching_part_of_its_source() {
    let left = Prim::Image { x: -10.0, y: 0.0, w: 20.0, h: 10.0, data: red_png(), mime: "image/png".into(), alpha: 1.0, source: None, clip: None };
    let clipped = crate::render::finalize(vec![left], 10.0, 10.0);
    let Prim::Image { source, w, .. } = &clipped[0] else { panic!("the image survives clipping: {:?}", clipped[0]) };
    let Some(source) = source else { panic!("the source rect follows the clip: {:?}", clipped[0]) };
    assert!(((source[2] - source[0]) - 0.5).abs() < 0.01, "only the visible half of the payload: {source:?}");
    assert!((*w - 10.0).abs() < 0.01, "the destination is the visible half: {w}");
}
