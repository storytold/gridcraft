//! Floating pictures on the sheet, with original synthetic pictures.

use std::io::Cursor;
use std::sync::Arc;

use egui::{Shape, TextureId};
use gridcraft_engine::core::CellRef;
use gridcraft_engine::model::{Anchor, AnchorMode, Image, Sheet, Workbook};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

const EMF: &[u8] = include_bytes!("../../../vector/tests/fixtures/vector_simple.emf");
const TEXT_EMF: &[u8] = include_bytes!("../../../vector/tests/fixtures/neg_text.emf");

fn png(color: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(120, 60, image::Rgba(color));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::blank_harness(4)
}

fn picture_textures(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<TextureId> {
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => Some(mesh.texture_id),
            _ => None,
        })
        .collect()
}

/// Picture ids are per workbook, so two open workbooks both have a picture 1. Each must show its
/// own picture, even when the two are the same number of bytes: the texture cache used to tell
/// pictures apart by id and size alone, for the whole app.
#[test]
fn each_workbook_shows_its_own_picture() {
    let (green, red) = (png([24, 150, 110, 255]), png([200, 40, 40, 255]));
    assert_eq!(green.len(), red.len());
    let mut h = harness();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(&green), "at": "B2"})).unwrap();
    h.run_steps(4);
    let first = picture_textures(&h);
    assert_eq!(first.len(), 1, "the picture is painted");

    h.state_mut().run("file.new", json!({})).unwrap();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(&red), "at": "B2"})).unwrap();
    h.run_steps(4);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.wb.active().unwrap().images[0].id, h.state().session.documents()[0].wb.active().unwrap().images[0].id);
    let second = picture_textures(&h);
    assert_eq!(second.len(), 1);
    assert_ne!(second, first, "another workbook's picture 1 has a texture of its own");

    // Closing the workbook and painting again leaves the first one's picture as it was.
    h.state_mut().run("file.close", json!({"force": true})).unwrap();
    h.run_steps(4);
    assert_eq!(picture_textures(&h), first);
}

#[test]
fn emf_and_text_metafiles_go_through_the_floating_picture_pipeline() {
    let mut h = harness();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(EMF), "at": "B2", "mime": "image/x-emf"})).unwrap();
    h.run_steps(4);
    assert_eq!(picture_textures(&h).len(), 1, "the EMF is painted");

    h.state_mut().run("file.new", json!({})).unwrap();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(TEXT_EMF), "at": "B2", "mime": "image/x-emf"})).unwrap();
    h.run_steps(4);
    assert_eq!(picture_textures(&h).len(), 1, "text EMF is painted since GC-EMF-004D (placeholder was the pre-004D behaviour)");
}

#[test]
fn jpeg_pictures_keep_the_existing_raster_pipeline() {
    let image = image::RgbImage::from_pixel(40, 20, image::Rgb([10, 200, 30]));
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image).write_to(&mut bytes, image::ImageFormat::Jpeg).unwrap();
    let mut h = harness();
    h.state_mut()
        .run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(bytes.get_ref()), "at": "B2", "mime": "image/jpeg"}))
        .unwrap();
    h.run_steps(4);
    assert_eq!(picture_textures(&h).len(), 1);
}

#[test]
fn emf_media_bytes_mime_and_anchor_survive_an_xlsx_round_trip() {
    let anchor = Anchor { cell: CellRef::new(3, 1), dx: 5.0, dy: 7.0, width: 320.0, height: 240.0, mode: AnchorMode::MoveOnly };
    let mut sheet = Sheet::new("Synthetic");
    sheet.images.push(Image { id: 7, anchor, data: Arc::new(EMF.to_vec()), mime: "image/x-emf".into(), alt: "synthetic EMF".into() });
    let workbook = Workbook { sheets: vec![Arc::new(sheet)], ..Workbook::default() };
    let bytes = gridcraft_xlsx::write_xlsx(&workbook).unwrap();
    let (back, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let image = &back.sheets[0].images[0];
    assert_eq!(image.data.as_slice(), EMF, "the original media bytes are kept");
    assert_eq!(image.mime, "image/x-emf");
    assert_eq!(image.anchor.mode, AnchorMode::MoveOnly);
    assert_eq!((image.anchor.width, image.anchor.height), (320.0, 240.0));
    assert_eq!((image.anchor.dx, image.anchor.dy), (5.0, 7.0));
}
