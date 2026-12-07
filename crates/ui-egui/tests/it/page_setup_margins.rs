//! Page Setup opens on the active sheet's saved margins, so OK without edits keeps them (issue #524).

use crate::common::Harness;
use egui_kittest::kittest::Queryable as _;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

fn margins(app: &SheetApp) -> [f32; 6] {
    app.session.active().and_then(|d| d.wb.active()).map(|s| s.print.margins).unwrap_or_default()
}

/// Applies six custom page margins and asserts the engine stored them.
fn harness_with_custom_margins() -> Harness {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("pageLayout.margins", json!({"left": 2.0, "right": 2.5, "top": 3.0, "bottom": 0.25, "header": 0.1, "footer": 0.2})).unwrap();
    assert_eq!(margins(app), [2.0, 2.5, 3.0, 0.25, 0.1, 0.2]);
    h
}

#[test]
fn page_setup_ok_without_edits_keeps_custom_margins() {
    // Custom Margins / File > Page Setup open it bare; Print Titles opens it on the Sheet tab.
    for params in [json!({}), json!({"tab": "Sheet"})] {
        let mut h = harness_with_custom_margins();
        h.state_mut().open_dialog("pageSetup", params);
        confirm(&mut h);
        assert_eq!(margins(h.state()), [2.0, 2.5, 3.0, 0.25, 0.1, 0.2]);
    }
}

#[test]
fn page_setup_one_edited_field_keeps_the_other_margins() {
    let mut h = harness_with_custom_margins();
    h.state_mut().open_dialog("pageSetup", json!({}));
    let ctx = h.ctx.clone();
    gridcraft_ui_egui::control::handle(h.state_mut(), &ctx, "ui.dialog.set", &json!({"field": "left", "value": 1.5}));
    confirm(&mut h);
    assert_eq!(margins(h.state()), [1.5, 2.5, 3.0, 0.25, 0.1, 0.2]);
}

fn confirm(h: &mut Harness) {
    h.run_steps(3);
    h.get_by_label_contains("OK").click();
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
}
