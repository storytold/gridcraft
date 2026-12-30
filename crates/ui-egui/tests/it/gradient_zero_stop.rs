//! A zero-stop gradient paints nothing, so the grid must keep its opaque fallbacks instead of
//! letting the merged cell's internal gridlines or the text beneath show through.

use egui::{Color32, Shape};
use gridcraft_engine::core::{CellRef, RangeRef};
use gridcraft_ui_egui::grid::Geo;
use serde_json::json;

fn white_rects(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<egui::Rect>) {
    for clipped in shapes {
        collect(&clipped.shape, out);
    }
}

fn collect(shape: &Shape, out: &mut Vec<egui::Rect>) {
    match shape {
        Shape::Rect(r) if r.fill == Color32::WHITE => out.push(r.rect),
        Shape::Vec(v) => {
            for s in v {
                collect(s, out);
            }
        }
        _ => {}
    }
}

#[test]
fn a_zero_stop_gradient_merged_cell_keeps_the_white_underlay() {
    let mut session = crate::support::blank_session();
    session.execute("home.mergeCells", json!({"range": "A1:B2"})).unwrap();
    session
        .execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"gradient": {"kind": {"Linear": {"degree": 90.0}}, "stops": []}}}}))
        .unwrap();
    let h = crate::support::harness(session, 4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let merged = geo.range_rect(sheet, RangeRef::parse("A1:B2").unwrap());
    let fill = &app.session.active().unwrap().wb.styles.get(sheet.style_id(CellRef::parse("A1").unwrap())).fill;
    assert!(fill.gradient.as_ref().is_some_and(|g| g.stops.is_empty()), "the empty gradient stays in the model");
    let mut white = Vec::new();
    white_rects(&h.output().shapes, &mut white);
    let underlay = merged.shrink(0.5);
    let near = |a: egui::Rect, b: egui::Rect| (a.min - b.min).length() < 0.01 && (a.max - b.max).length() < 0.01;
    assert!(
        white.iter().any(|r| near(*r, underlay)),
        "the merged cell paints its white underlay to clear the internal gridlines: {white:?}, expected {underlay:?}"
    );
}
