//! Quick Analysis: where the corner button sits, and when it keeps out of the way.

use egui::{Rect, Vec2, pos2, vec2};
use gridcraft_engine::Session;
use gridcraft_engine::core::RangeRef;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::grid::Geo;
use gridcraft_ui_egui::quick_analysis::{button_rect, is_hidden, toggle};
use serde_json::json;

fn app() -> SheetApp {
    let mut s = Session::new();
    s.new_workbook();
    SheetApp::new(s, Default::default())
}

fn geo(app: &SheetApp) -> Geo {
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    Geo::new(sheet, Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 800.0)), Vec2::ZERO)
}

#[test]
fn the_button_sits_below_right_of_the_corner_clear_of_the_fill_handle() {
    let app = app();
    let (g, sh) = (geo(&app), app.session.active().unwrap().wb.active().unwrap());
    let sel = RangeRef::parse("B2:D5").unwrap();
    let corner = g.range_rect(sh, sel).right_bottom();
    let (button, visible) = button_rect(&g, sh, sel);
    assert!(visible);
    assert!(button.left() > corner.x && button.top() > corner.y, "below and right of the corner");
    // The fill handle is a 9 x 9 square centred on the corner.
    assert!(!button.intersects(Rect::from_center_size(corner, vec2(9.0, 9.0))), "clear of the fill handle");
}

#[test]
fn at_the_grid_edge_the_button_flips_inside_and_far_corners_are_not_visible() {
    let app = app();
    let (g, sh) = (geo(&app), app.session.active().unwrap().wb.active().unwrap());
    let near_edge = RangeRef::parse("A1:ZZ1").unwrap();
    let (far, visible) = button_rect(&g, sh, near_edge);
    assert!(!visible, "the corner is scrolled out of view");
    assert!(g.cells.contains_rect(far), "the popup still has an anchor inside the grid");
    let (b, _) = button_rect(&g, sh, RangeRef::parse("A1:A200").unwrap());
    assert!(g.cells.contains_rect(b));
}

#[test]
fn the_button_hides_for_single_cells_several_areas_editing_dialogs_and_page_layout() {
    let mut app = app();
    app.run("selection.set", json!({"cell": "B2"})).unwrap();
    let hidden = |app: &SheetApp| {
        let g = geo(app);
        is_hidden(app, &g, app.session.active().unwrap().wb.active().unwrap())
    };
    assert!(hidden(&app), "a single cell");
    app.run("selection.set", json!({"range": "B2:D5"})).unwrap();
    assert!(!hidden(&app));
    app.begin_edit(None, false);
    assert!(hidden(&app), "while editing");
    app.editor = None;
    app.open_dialog("find", json!({}));
    assert!(hidden(&app), "while a dialog is open");
    app.dialog = None;
    assert!(!hidden(&app));
    app.run("view.pageLayout", json!({})).unwrap();
    assert!(hidden(&app), "Page Layout view");
    app.run("view.normal", json!({})).unwrap();
    assert!(!hidden(&app));
}

#[test]
fn several_areas_are_refused_with_a_message_rather_than_guessed() {
    let mut app = app();
    app.run("selection.set", json!({"range": "B2:D5,F2:G5"})).unwrap();
    let err = toggle(&mut app, Some(true)).unwrap_err();
    assert!(err.contains("one block"), "{err}");
    assert!(app.grid.quick_analysis.open.is_none());
    assert!(hidden_for_areas(&app));
}

fn hidden_for_areas(app: &SheetApp) -> bool {
    let g = geo(app);
    is_hidden(app, &g, app.session.active().unwrap().wb.active().unwrap())
}

/// The popup is tied to the sheet it was opened on: a sheet that remembers the same selection
/// must not inherit it, or the tiles would act on the wrong sheet.
#[test]
fn switching_sheets_closes_the_popup_even_for_the_same_selection() {
    let mut app = app();
    app.run("home.insertSheet", json!({})).unwrap();
    app.run("sheet.activate", json!({"sheet": 0})).unwrap();
    app.run("selection.set", json!({"range": "B2:D5"})).unwrap();
    toggle(&mut app, Some(true)).unwrap();
    let frame = |app: &mut SheetApp| {
        let sh = app.session.active().unwrap().wb.active().unwrap().clone();
        let g = Geo::new(&sh, Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 800.0)), Vec2::ZERO);
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| gridcraft_ui_egui::quick_analysis::show(app, ui, &g, &sh)).drop_without_applying_deltas();
    };
    frame(&mut app);
    assert!(app.grid.quick_analysis.open.is_some(), "the popup stays open on its own sheet");
    app.run("sheet.activate", json!({"sheet": 1})).unwrap();
    app.run("selection.set", json!({"range": "B2:D5"})).unwrap();
    frame(&mut app);
    assert!(app.grid.quick_analysis.open.is_none(), "another sheet with the same selection closes it");
}

/// Esc dismisses the popup and nothing else: the pending copy (and an armed Format Painter) stay.
#[test]
fn escape_closes_the_popup_without_cancelling_the_pending_copy() {
    use egui_kittest::kittest::Queryable as _;
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3], [4, 5, 6]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:C2"})).unwrap();
    session.execute("edit.copy", json!({})).unwrap();
    let mut h = crate::support::harness(session, 4);
    assert!(h.state().session.clipboard.is_some());
    let esc = |h: &mut crate::common::Harness| {
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
    };
    for focus_tab in [false, true] {
        toggle(h.state_mut(), Some(true)).unwrap();
        h.run_steps(3);
        assert!(h.state().grid.quick_analysis.open.is_some());
        if focus_tab {
            h.get_by_label("Sparklines").focus();
            h.run_steps(2);
            assert!(h.get_by_label("Sparklines").is_focused());
        }
        esc(&mut h);
        assert!(h.state().grid.quick_analysis.open.is_none(), "Esc closes the popup");
        assert!(h.state().session.clipboard.is_some(), "the copy stays pending");
    }
    esc(&mut h);
    assert!(h.state().session.clipboard.is_none(), "a second Esc, with no popup, cancels the copy as before");
}

/// The launcher and the tiles are named buttons. The popup hands the keyboard to its first tile,
/// an arrow moves the focus to the next one and Enter runs it.
#[test]
fn launcher_and_tiles_are_named_buttons_that_work_by_keyboard() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable as _;
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3], [4, 5, 6]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:C2"})).unwrap();
    let mut h = crate::support::harness(session, 4);
    h.get_by_role_and_label(Role::Button, "Quick Analysis (Ctrl+Q)");

    toggle(h.state_mut(), Some(true)).unwrap();
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, "Data Bars").is_focused(), "the first tile takes the focus");
    h.get_by_role_and_label(Role::Button, "Clear Rules");

    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Color Scale").is_focused(), "an arrow moves the focus to the next tile");
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().grid.quick_analysis.open.is_none(), "the chosen tile closes the popup");
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sheet.cond_formats.len(), 1, "and its color scale is applied");
}

/// Whether a frame of the launcher and popup draws the popup focus ring (a 2 px stroke).
fn draws_focus_ring(app: &mut SheetApp, frames: usize) -> bool {
    let sh = app.session.active().unwrap().wb.active().unwrap().clone();
    let g = Geo::new(&sh, Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 800.0)), Vec2::ZERO);
    let ctx = egui::Context::default();
    // No fade-in, so the colours are the theme's own.
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let ring = gridcraft_ui_egui::theme::Tokens::get(&ctx).popup_focus_ring();
    let mut seen = false;
    for _ in 0..frames {
        let out = ctx.run_ui(egui::RawInput::default(), |ui| gridcraft_ui_egui::quick_analysis::show(app, ui, &g, &sh));
        seen = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == ring && r.stroke.width == 2.0));
        out.drop_without_applying_deltas();
    }
    seen
}

/// The focused tile shows a ring, so a keyboard user can see where they are.
#[test]
fn the_focused_tile_shows_a_visible_focus_ring() {
    let mut app = app();
    app.run("selection.set", json!({"range": "B2:D5"})).unwrap();
    assert!(!draws_focus_ring(&mut app, 3), "no ring while the popup is closed");
    toggle(&mut app, Some(true)).unwrap();
    assert!(draws_focus_ring(&mut app, 3), "the first tile has the focus and a ring");
}
