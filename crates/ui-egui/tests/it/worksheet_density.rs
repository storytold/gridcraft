//! Sheet density is a display transform, independent of stored zoom and physical print units.

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::cmd::print::{PrintOptions, layout_sheet};
use gridcraft_engine::core::CellRef;
use gridcraft_engine::{DocState, Session, Trust};
use serde_json::json;

// Expected normal-view size at a saved 100%, in logical display points. Do not derive it from
// the production scale: this test must catch both a return to 0.8 and an unintended platform change.
fn base_cell_size() -> egui::Vec2 {
    if cfg!(any(target_os = "windows", target_os = "linux")) { egui::vec2(64.0, 20.0) } else { egui::vec2(51.2, 16.0) }
}

fn near(actual: egui::Vec2, expected: egui::Vec2) {
    assert!((actual - expected).abs().max_elem() < 0.01, "actual {actual:?}, expected {expected:?}");
}

fn fixture(percent: u16) -> crate::common::Harness {
    let mut source = Session::new();
    source.new_workbook();
    source.execute("cell.set", json!({"cell": "A1", "input": "Sizing sample"})).unwrap();
    source.execute("view.zoom", json!({"percent": percent})).unwrap();
    source.execute("pageLayout.pageSetup", json!({"scale": 80, "paper": "Letter"})).unwrap();
    let bytes = gridcraft_xlsx::write_xlsx(&source.active().unwrap().wb).unwrap();
    let (book, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(book.active().unwrap().zoom, percent, "the XLSX zoom is not migrated");
    assert_eq!(book.active().unwrap().print.scale, 80);
    let mut session = Session::new();
    session.add_document(DocState::from_saved(book, None, "Sizing".into(), Trust::Local));
    crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1280.0, 900.0)), crate::common::app(session), 4)
}

fn cell_size(h: &crate::common::Harness) -> egui::Vec2 {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    app.grid.geo.as_ref().unwrap().cell_rect(sheet, CellRef::new(0, 0)).size()
}

#[test]
fn saved_zoom_changes_the_grid_not_the_ribbon() {
    let h100 = fixture(100);
    let mut h125 = fixture(125);
    let base = base_cell_size();
    near(cell_size(&h100), base);
    near(cell_size(&h125), base * 1.25);
    assert_eq!(h100.ctx.zoom_factor(), 1.0);
    assert_eq!(h125.ctx.zoom_factor(), 1.0);
    assert_eq!(h100.get_by_label("Paste").rect(), h125.get_by_label("Paste").rect(), "the Home ribbon stays the same size");
    // Use real status-bar buttons, including from the off-step saved 125% zoom.
    h125.get_by_label("Zoom In").click();
    h125.run_steps(4);
    near(cell_size(&h125), base * 1.30);
    h125.get_by_label("Zoom Out").click();
    h125.run_steps(4);
    near(cell_size(&h125), base * 1.20);
}

#[test]
fn page_layout_scales_the_screen_not_the_printed_page() {
    let mut h = fixture(100);
    h.state_mut().run("view.pageLayout", json!({})).unwrap();
    h.run_steps(4);
    near(cell_size(&h), base_cell_size() * 0.8);
    let app = h.state();
    let page = app.grid.geo.as_ref().unwrap().paper.as_ref().unwrap();
    assert_eq!(page.paper_pt, (612.0, 792.0), "US Letter physical points");
    // Compare the screen layout's axes with the actual print layout, excluding screen zoom.
    let printed = layout_sheet(&app.session.active().unwrap().wb, 0, &PrintOptions::default(), None).unwrap();
    assert!((page.page_w * f64::from(printed.col_px_to_pt) * 0.8 - 612.0).abs() < 0.01);
    assert!((page.page_h * f64::from(printed.row_px_to_pt) * 0.8 - 792.0).abs() < 0.01);
    let print = |h: &mut crate::common::Harness| {
        let printed = h.state_mut().session.execute("file.print", json!({"range": "A1"})).unwrap();
        assert_eq!(printed["pages"], json!(1));
        printed["base64"].as_str().unwrap().to_owned()
    };
    let pdf_at_100 = print(&mut h);
    h.state_mut().run("view.zoom", json!({"percent": 125})).unwrap();
    h.run_steps(4);
    near(cell_size(&h), base_cell_size());
    assert_eq!(print(&mut h), pdf_at_100, "screen zoom cannot change the print-ready PDF");
}
