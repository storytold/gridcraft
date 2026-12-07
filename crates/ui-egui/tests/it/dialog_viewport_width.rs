//! Format Cells with a long custom number code (the Accounting format) stays inside a phone-width
//! viewport instead of running past both edges, with its OK button on screen.

use egui::vec2;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// Opens Format Cells on a cell using the Accounting format (its code is long enough to push the
/// form wide), on `tab`, in a window `width` points across.
fn harness_with_tab(width: f32, tab: &str) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": 1234.5})).unwrap();
    s.execute("home.accounting", json!({"range": "A1", "symbol": "$"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(width, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.state_mut().open_dialog("formatCells", json!({"tab": tab}));
    h.run_steps(6);
    h
}

/// Opens Format Cells on the Number tab, where the long Accounting code lives.
fn harness_on_accounting(width: f32) -> Harness {
    harness_with_tab(width, "Number")
}

/// The remembered window rectangle of a dialog by name.
fn rect_of(h: &Harness, name: &str) -> egui::Rect {
    h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with(name))).unwrap()
}

/// The dialog's remembered window rectangle.
fn dialog_rect(h: &Harness) -> egui::Rect {
    rect_of(h, "formatCells")
}

#[test]
/// Format Cells with the Accounting code fits a 412-point viewport, and OK is clickable.
fn format_cells_with_a_long_code_fits_a_phone_width_window() {
    let mut h = harness_on_accounting(412.0);
    let rect = dialog_rect(&h);
    assert!(rect.left() >= 0.0 && rect.right() <= 412.0, "the dialog is {rect:?} in a 412-point viewport");
    let ok = h.get_by_label_contains("OK").rect();
    assert!(ok.left() >= rect.left() && ok.right() <= rect.right(), "OK is on the dialog: {ok:?} in {rect:?}");
    assert!(ok.right() <= 412.0, "OK is on screen: {ok:?}");
    h.get_by_label_contains("OK").click();
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "OK confirms and closes");
}

#[test]
/// A very narrow window still shows the whole dialog inside it, and not just through the
/// 320-point case: 300 points exercises the floor, where the margin has no room left.
fn format_cells_fits_very_narrow_windows() {
    for width in [320.0, 300.0] {
        let mut h = harness_on_accounting(width);
        let rect = dialog_rect(&h);
        assert!(rect.left() >= 0.0 && rect.right() <= width, "{width}: the dialog is {rect:?}");
        let ok = h.get_by_label_contains("OK").rect();
        assert!(ok.left() >= 0.0 && ok.right() <= width, "{width}: OK is on screen: {ok:?}");
        h.get_by_label_contains("OK").click();
        h.run_steps(2);
        assert!(h.state().dialog.is_none(), "{width}: OK confirms and closes");
    }
}

#[test]
/// A wide window is unchanged: the dialog keeps its full width instead of taking the clamp's.
fn format_cells_keeps_its_width_on_a_wide_window() {
    let wide = dialog_rect(&harness_on_accounting(1200.0)).width();
    let normal = dialog_rect(&harness_on_accounting(800.0)).width();
    assert!((wide - normal).abs() < 1.0, "the dialog is {wide} points wide at 1200 and {normal} at 800");
    assert!(wide > dialog_rect(&harness_on_accounting(412.0)).width(), "a wide window gives the dialog more room than a phone one");
}
