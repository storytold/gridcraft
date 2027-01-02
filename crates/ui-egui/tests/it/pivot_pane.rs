//! Pivot field buttons use the surface color for the active theme.

use egui::{Color32, RawInput, Rect, Shape, pos2, vec2};
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, theme};
use serde_json::json;

/// Builds a pivot report at D3 and returns the painted shapes after six frames in the caller's light or dark mode.
fn render_pivot_field_buttons(dark: bool) -> Vec<Shape> {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 100], ["West", 80]]})).unwrap();
    session
        .execute("insert.pivotTable", json!({"source": "Sheet1!A1:B3", "destination": "Sheet1!D3", "rows": ["Region"], "values": ["Sales"]}))
        .unwrap();
    session.execute("selection.set", json!({"cell": "D3"})).unwrap();

    let mut app = crate::common::app(session);
    app.ui.dark = dark;
    let ctx = egui::Context::default();
    gridcraft_ui_egui::framework::install_headless(&ctx);
    let mut output = egui::FullOutput::default();
    for _ in 0..6 {
        output = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))), ..Default::default() }, |ui| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        });
        output.textures_delta.clear();
    }
    output.shapes.into_iter().map(|shape| shape.shape).collect()
}

fn field_button_fill(shapes: &[Shape], label: &str) -> Color32 {
    let text = shapes
        .iter()
        .find_map(|shape| match shape {
            Shape::Text(text) if text.galley.text() == label => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("pivot field button {label:?} was not painted"));
    let text_rect = text.galley.rect.translate(text.pos.to_vec2());
    shapes
        .iter()
        .filter_map(|shape| match shape {
            // Drag-and-drop adds a transparent rect at the same bounds as the
            // painted button; inspect the visible surface, not that hit target.
            Shape::Rect(rect) if rect.rect.contains(text_rect.center()) && rect.fill.a() != 0 => Some(rect),
            _ => None,
        })
        .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
        .unwrap_or_else(|| panic!("pivot field button {label:?} has no painted background"))
        .fill
}

#[test]
fn pivot_field_button_surfaces_follow_the_active_theme() {
    for (dark, expected) in [(false, theme::Tokens::light().ribbon), (true, theme::Tokens::dark().ribbon)] {
        let shapes = render_pivot_field_buttons(dark);
        assert_eq!(field_button_fill(&shapes, "Region ▾"), expected, "dark mode: {dark}");
    }
}

fn flatten(shape: Shape, out: &mut Vec<Shape>) {
    match shape {
        Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
        s => out.push(s),
    }
}

#[test]
fn the_field_list_scrollbar_sits_at_the_pane_edge() {
    // Regression test for #1485: with enough source fields to scroll, the field list's scrollbar
    // sat just right of the longest (short) field name instead of at the pane's right edge.
    use egui_kittest::kittest::Queryable as _;
    let names: Vec<String> = (1..=14).map(|i| format!("F{i}")).collect();
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [names.clone(), (1..=14).collect::<Vec<i32>>()]})).unwrap();
    session.execute("insert.pivotTable", json!({"source": "Sheet1!A1:N2", "destination": "Sheet1!A5", "rows": ["F1"], "values": ["F2"]})).unwrap();
    session.execute("selection.set", json!({"cell": "A5"})).unwrap();
    let mut h = egui_kittest::Harness::builder()
        .with_context_setup(gridcraft_ui_egui::framework::install_headless)
        .with_size(vec2(1200.0, 800.0))
        .build_ui_state(
            |ui, app: &mut SheetApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            SheetApp::new(session, Default::default()),
        );
    h.run_steps(4);
    let first = h.get_by_label("F1").rect();
    // A floating scrollbar is drawn while the pointer is over its area.
    h.get_by_label("F1").hover();
    h.run_steps(3);
    let mut shapes = Vec::new();
    h.output().shapes.iter().for_each(|c| flatten(c.shape.clone(), &mut shapes));
    let bar = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if r.fill.a() > 0 && r.rect.width() <= 12.0 && r.rect.height() >= 20.0 && r.rect.left() > first.left() => Some(r.rect),
            _ => None,
        })
        .max_by(|a, b| a.right().total_cmp(&b.right()))
        .expect("the field list draws a scrollbar");
    assert!(bar.right() > 1200.0 - 20.0, "the scrollbar {bar:?} sits at the pane's right edge, not beside the field names ({first:?})");
}

#[test]
fn long_pivot_field_names_wrap_inside_the_pane() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable as _;
    let long = "Quarterly Consolidated Revenue Breakdown Across International Regional Subsidiaries And Operating Divisions";
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Short", long], ["East", 100], ["West", 80]]})).unwrap();
    session.execute("insert.pivotTable", json!({"source": "Sheet1!A1:B3", "destination": "Sheet1!D3", "rows": ["Short"], "values": [long]})).unwrap();
    session.execute("selection.set", json!({"cell": "D3"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);

    let short_rect = h.get_by_role_and_label(Role::CheckBox, "Short").rect();
    let long_rect = h.get_by_role_and_label(Role::CheckBox, long).rect();
    assert!(long_rect.right() <= 1200.0, "long PivotTable field stays inside the pane: {long_rect:?}");
    assert!(
        long_rect.height() > short_rect.height() * 1.4,
        "long PivotTable field wraps vertically instead of clipping: long={long_rect:?} short={short_rect:?}"
    );
}
