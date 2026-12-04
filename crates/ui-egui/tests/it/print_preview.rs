//! File › Print's preview shows the page as it prints: a cell's fill, font colour and border, not
//! only its text in the default colour.

use egui::{Color32, Shape, vec2};
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

const TEXT: &str = "Ink";
const FILL: Color32 = Color32::from_rgb(0xFF, 0xE6, 0x99);
const INK: Color32 = Color32::from_rgb(0xC0, 0x10, 0x30);
const EDGE: Color32 = Color32::from_rgb(0x10, 0x60, 0xB0);

#[test]
fn print_preview_shows_fills_font_colours_and_borders_as_printed() {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = crate::common::app(session);
    app.run("cell.set", json!({"cell": "B2", "input": TEXT})).unwrap();
    app.run("home.fillColor", json!({"range": "B2", "color": "#FFE699"})).unwrap();
    app.run("home.fontColor", json!({"range": "B2", "color": "#C01030"})).unwrap();
    app.run("home.borders", json!({"range": "B2", "preset": "thickOutside", "color": "#1060B0"})).unwrap();
    app.run("ui.backstage", json!({"page": "print"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    let shapes: Vec<&Shape> = h.output().shapes.iter().map(|clipped| &clipped.shape).collect();
    let text = shapes
        .iter()
        .find_map(|shape| match shape {
            Shape::Text(text) if text.galley.text() == TEXT => Some(text),
            _ => None,
        })
        .expect("the preview shows the cell's text");
    let filled = shapes
        .iter()
        .find_map(|shape| match shape {
            Shape::Rect(rect) if rect.fill == FILL => Some(rect.rect),
            _ => None,
        })
        .expect("the preview shows the cell's fill");
    assert!(filled.expand(1.0).contains_rect(text.visual_bounding_rect().shrink(1.0)), "the text sits on its cell's fill");
    let coloured = text.fallback_color == INK || text.galley.job.sections.iter().any(|section| section.format.color == INK);
    assert!(coloured, "the text is drawn in its font colour");
    let edged = shapes.iter().any(|shape| match shape {
        Shape::LineSegment { stroke, .. } => stroke.color == EDGE,
        Shape::Path(path) => path.stroke.color == egui::epaint::ColorMode::Solid(EDGE),
        _ => false,
    });
    assert!(edged, "the preview shows the cell's border");
}
