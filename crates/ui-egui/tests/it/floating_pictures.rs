//! Floating pictures on the sheet, with original synthetic pictures.

use std::io::Cursor;

use egui::{Shape, TextureId};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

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

fn picture_meshes(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<(TextureId, egui::Rect)> {
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => Some((mesh.texture_id, mesh.calc_bounds())),
            _ => None,
        })
        .collect()
}

/// A picture larger than its drawn size lands on whole physical pixels with a 1:1 texture, on
/// both normal and right-to-left sheets at fractional DPI scaling.
#[test]
fn floating_picture_lands_on_whole_pixels_with_matching_texture() {
    let ppp = 1.25_f32;
    let img = image::RgbaImage::from_pixel(300, 180, image::Rgba([20, 100, 210, 255]));
    let mut bytes = Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let b64 = gridcraft_engine::io::base64_encode(&bytes.into_inner());

    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    // 1201.0 * 1.25 = 1501.25 ensures a fractional physical viewport width / RTL mirror axis.
    let mut h = crate::common::builder().with_pixels_per_point(ppp).with_size(egui::vec2(1201.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.state_mut().run("insert.picture", json!({"base64": b64, "at": "B2", "width": 95.3, "height": 57.7})).unwrap();
    h.run_steps(4);

    let check = |h: &egui_kittest::Harness<'static, SheetApp>, label: &str| {
        let meshes = picture_meshes(h);
        assert_eq!(meshes.len(), 1, "{label}: one picture mesh");
        let (id, rect) = meshes[0];
        let min_px = rect.min.to_vec2() * ppp;
        let size_px = rect.size() * ppp;
        assert!((min_px.x - min_px.x.round()).abs() < 1e-3, "{label}: min_px.x={}", min_px.x);
        assert!((min_px.y - min_px.y.round()).abs() < 1e-3, "{label}: min_px.y={}", min_px.y);
        assert!((size_px.x - size_px.x.round()).abs() < 1e-3, "{label}: size_px.x={}", size_px.x);
        assert!((size_px.y - size_px.y.round()).abs() < 1e-3, "{label}: size_px.y={}", size_px.y);
        let tex_size = h.ctx.tex_manager().read().meta(id).expect("picture texture registered").size;
        assert_eq!(tex_size, [size_px.x.round() as usize, size_px.y.round() as usize], "{label}: texture matches drawn pixels");
    };

    check(&h, "LTR");
    h.state_mut().run("view.rightToLeft", json!({"on": true})).unwrap();
    h.run_steps(4);
    check(&h, "RTL");
}
