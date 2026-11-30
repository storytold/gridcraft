//! Picture fills: layout into `Prim::Image`, tiling, and the raster painter.

use std::sync::Arc;

use gridcraft_model::{ChartPictureFill, ChartSeriesFormat, ChartTextFormat, ChartTile};

use super::*;

/// A 1×1 opaque-red PNG (70 bytes).
const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";
/// A 1×1 opaque-red GIF, BMP and TIFF (43, 58 and 143 bytes).
const RED_GIF_B64: &str = "R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==";
const RED_BMP_B64: &str = "Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAADEDgAAxA4AAAAAAAAAAAAAAAD/AA==";
const RED_TIFF_B64: &str =
    "SUkqAAgAAAAKAAABBAABAAAAAQAAAAEBBAABAAAAAQAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAABAAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAAAQAAABcBBAABAAAAAwAAABwBAwABAAAAAQAAAAAAAAAIAAgACAD/AAA=";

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
    let data = ChartData {
        categories: vec!["A".into()],
        series: vec![series("S", &[5.0], BAR, ChartKind::ColumnClustered)],
        ..Default::default()
    };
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
    let Prim::Image { x, y, w, h, data: bytes, mime, alpha, source } = found[0] else { return };
    let eps = 0.01;
    assert!((x - expected[0]).abs() < eps && (y - expected[1]).abs() < eps, "{x},{y} vs {expected:?}");
    assert!((w - expected[2]).abs() < eps && (h - expected[3]).abs() < eps, "{w},{h} vs {expected:?}");
    assert_eq!(*alpha, 1.0);
    assert_eq!(mime, "image/png");
    assert_eq!(bytes.as_slice(), red_png().as_slice());
    assert!(source.is_none(), "an uncropped, untiled picture needs no source rect");
    assert!(bar_rect(&prims).iter().all(|v| *v == 0.0), "the picture replaces the bar's solid fill");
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
    assert!(prims.iter().any(|p| matches!(p, Prim::Text { role, .. } if role == "title")), "the text stays on top");
}

#[test]
fn raster_paints_the_picture_into_the_centre_pixel() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 10.0, h: 10.0, data: red_png(), mime: "image/png".into(), alpha: 1.0, source: None };
    let pixels = rasterize(&[prim], 10, 10, [0, 0, 0, 255]);
    assert_eq!(pixels.len(), 10 * 10 * 4);
    let centre = (5 * 10 + 5) * 4;
    assert_eq!(pixels.get(centre..centre + 4), Some(&[255, 0, 0, 255][..]));
    assert_eq!(pixels.get(0..4), Some(&[255, 0, 0, 255][..]), "the picture covers the whole box");
}

#[test]
fn raster_composites_the_picture_alpha_over_the_background() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 4.0, h: 4.0, data: red_png(), mime: "image/png".into(), alpha: 0.5, source: None };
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
        assert_eq!(rasterize(&prims, 160, 120, [255, 255, 255, 255]), rasterize(&prims, 160, 120, [255, 255, 255, 255]));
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
        let prim = Prim::Image { x: 0.0, y: 0.0, w: 4.0, h: 4.0, data, mime: mime.into(), alpha: 1.0, source: None };
        let pixels = rasterize(&[prim], 4, 4, [0, 0, 0, 255]);
        let centre = (2 * 4 + 2) * 4;
        assert_eq!(pixels.get(centre..centre + 4), Some(&[255, 0, 0, 255][..]), "{mime}");
        assert_eq!(pixels.get(0..4), Some(&[255, 0, 0, 255][..]), "{mime}");
    }
}

#[test]
fn raster_skips_pictures_in_formats_it_cannot_decode() {
    let prim = Prim::Image { x: 0.0, y: 0.0, w: 2.0, h: 2.0, data: red_png(), mime: "image/x-emf".into(), alpha: 1.0, source: None };
    let pixels = rasterize(&[prim], 2, 2, [7, 8, 9, 255]);
    assert!(pixels.chunks(4).all(|p| p == [7, 8, 9, 255]), "the background is untouched: {pixels:?}");
}
