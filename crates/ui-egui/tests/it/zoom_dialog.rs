//! The Zoom dialog stores the Magnification the user picks.

use egui_kittest::kittest::Queryable;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::blank_harness(6)
}

fn zoom(h: &egui_kittest::Harness<'static, SheetApp>) -> u16 {
    h.state().session.active().unwrap().wb.active().unwrap().zoom
}

fn control(h: &mut egui_kittest::Harness<'static, SheetApp>, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    match handle(h.state_mut(), &ctx, method, &params) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!(null),
    }
}

#[test]
fn choosing_a_magnification_and_pressing_ok_sets_that_zoom() {
    let mut h = harness();
    h.state_mut().run("view.zoom", json!({"percent": 160})).unwrap();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(6);
    h.get_by_label("50%").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    assert!(h.state().dialog.is_none());
    assert_eq!(zoom(&h), 50);
}

#[test]
fn choosing_a_magnification_and_confirming_by_command_sets_that_zoom() {
    let mut h = harness();
    h.state_mut().run("view.zoom", json!({"percent": 180})).unwrap();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(6);
    h.get_by_label("75%").click();
    h.run_steps(6);
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(zoom(&h), 75);
}

#[test]
fn setting_the_magnification_over_the_control_channel_sets_that_zoom() {
    let mut h = harness();
    h.state_mut().run("view.zoom", json!({"percent": 180})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.set", json!({"field": "preset", "value": "25"}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(zoom(&h), 25);
}

#[test]
fn a_custom_percentage_after_a_magnification_wins_and_an_unedited_ok_keeps_the_zoom() {
    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.set", json!({"field": "preset", "value": "25"}));
    control(&mut h, "ui.dialog.set", json!({"field": "percent", "value": 225}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(zoom(&h), 225);
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(zoom(&h), 225);
}

#[test]
fn the_current_zoom_is_preselected_as_its_magnification_or_as_custom() {
    let mut h = harness();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(2);
    let d = h.state().dialog.clone().unwrap();
    assert_eq!(d.values["preset"], json!("100"));
    assert_eq!(d.values["percent"], json!(100));
    control(&mut h, "ui.dialog.cancel", json!({}));
    h.state_mut().run("view.zoom", json!({"percent": 130})).unwrap();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(2);
    let d = h.state().dialog.clone().unwrap();
    assert_eq!(d.values["preset"], json!("custom"));
    assert_eq!(d.values["percent"], json!(130));
    // An unedited OK keeps the zoom.
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(zoom(&h), 130);
}

#[test]
fn a_typed_percentage_selects_custom_and_sets_that_zoom() {
    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.set", json!({"field": "preset", "value": "fit"}));
    control(&mut h, "ui.dialog.set", json!({"field": "percent", "value": 150}));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], json!("custom"));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert_eq!(zoom(&h), 150);
}

#[test]
fn fit_selection_zooms_so_the_selected_cells_fill_the_grid() {
    let mut h = harness();
    h.state_mut().run("selection.set", json!({"range": "A1:J40"})).unwrap();
    h.run_steps(2);
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(6);
    h.get_by_label("Fit selection").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    assert!(h.state().dialog.is_none());
    let app = h.state();
    let sheet = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let range = gridcraft_engine::core::RangeRef::parse("A1:J40").unwrap();
    assert!(geo.cells.contains_rect(geo.range_rect(sheet, range)));
    assert!(zoom(&h) > 10 && zoom(&h) < 100, "{}", zoom(&h));
    // Fit selection over the control channel, before any frame is drawn, uses the grid size captured on opening.
    h.state_mut().run("selection.set", json!({"range": "A1"})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.set", json!({"field": "preset", "value": "fit"}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    let fit_ceiling = if cfg!(any(target_os = "windows", target_os = "linux")) { 320 } else { 400 };
    assert_eq!(zoom(&h), fit_ceiling);
    h.state_mut().run("view.zoom", json!({"percent": 400})).unwrap();
    assert_eq!(zoom(&h), 400, "manual zoom keeps its original maximum");
}

#[test]
fn fit_selection_keeps_normal_range_inside_the_drawn_view() {
    fit_selection_checks_rendered_range(None, "A1:E1");
}

#[test]
fn fit_selection_keeps_page_layout_range_inside_the_drawn_view() {
    fit_selection_checks_rendered_range(Some(110), "A1:E1");
}

#[test]
fn fit_selection_keeps_capped_page_layout_range_inside_the_drawn_view() {
    fit_selection_checks_rendered_range(Some(130), "A1:C1");
}

fn fit_selection_checks_rendered_range(print_scale: Option<u16>, selection: &str) {
    use gridcraft_engine::core::RangeRef;
    let mut h = crate::common::harness_with(
        crate::common::builder().with_size(egui::vec2(935.0, 800.0)),
        crate::common::app(crate::support::blank_session()),
        6,
    );
    if let Some(scale) = print_scale {
        // Five default columns stay on one page. Make printed cells bigger than sheet cells to
        // check that changing screen density doesn't accidentally clip a previously fitting range.
        h.state_mut().run("pageLayout.pageSetup", json!({"paper": "Letter", "scale": scale, "left": 0, "right": 0})).unwrap();
        h.state_mut().run("view.pageLayout", json!({})).unwrap();
        if scale == 130 {
            // Isolate the upper clamp from the independent zoom-dependent heading width.
            h.state_mut().run("view.headings", json!({"on": false})).unwrap();
        }
    }
    h.state_mut().run("selection.set", json!({"range": selection})).unwrap();
    h.run_steps(4);
    // Drive the dialog path used by users and the same app command called by the ribbon.
    control(&mut h, "ui.dialog", json!({"name": "zoom"}));
    control(&mut h, "ui.dialog.set", json!({"field": "preset", "value": "fit"}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(true));
    h.run_steps(6);
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    assert_eq!(geo.paper.as_ref().map(|p| p.scale), print_scale.map(|scale| f32::from(scale) / 100.0));
    let range = geo.range_rect(sh, RangeRef::parse(selection).unwrap());
    eprintln!("print_scale={print_scale:?} zoom={} selection={range:?} viewport={:?}", sh.zoom, geo.cells);
    assert!(geo.cells.expand(0.01).contains_rect(range), "a selection that fit previously is clipped at {}%, print_scale={print_scale:?}", sh.zoom);
    assert!(range.width() > geo.cells.width() * 0.7, "fit must still use most of the viewport");
}

fn tap(h: &mut egui_kittest::Harness<'static, SheetApp>, key: egui::Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::NONE });
    }
    h.run_steps(3);
}

#[test]
fn tab_to_magnification_option_and_enter_confirms_zoom() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(6);

    for _ in 0..10 {
        if h.get_all_by_role(Role::RadioButton).any(|n| n.is_focused()) {
            break;
        }
        tap(&mut h, egui::Key::Tab);
    }
    assert!(h.get_by_role_and_label(Role::RadioButton, "100%").is_focused(), "Tab lands on the selected 100% option");

    // Arrow down to 75% and activate with Space (stays open), then Enter confirms Zoom.
    tap(&mut h, egui::Key::ArrowDown);
    assert!(h.get_by_role_and_label(Role::RadioButton, "75%").is_focused(), "ArrowDown moves to 75%");
    tap(&mut h, egui::Key::Space);
    assert!(h.state().dialog.is_some(), "Space picks 75% without closing Zoom");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], json!("75"));

    tap(&mut h, egui::Key::Enter);
    assert!(h.state().dialog.is_none(), "Enter confirms Zoom while the radio button has focus");
    assert_eq!(zoom(&h), 75);

    // Moving focus to another radio button without pressing Space and pressing Enter confirms
    // the already-selected zoom without switching it to the merely focused option.
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(6);
    for _ in 0..10 {
        if h.get_all_by_role(Role::RadioButton).any(|n| n.is_focused()) {
            break;
        }
        tap(&mut h, egui::Key::Tab);
    }
    assert!(h.get_by_role_and_label(Role::RadioButton, "75%").is_focused());
    tap(&mut h, egui::Key::ArrowDown);
    assert!(h.get_by_role_and_label(Role::RadioButton, "50%").is_focused(), "ArrowDown moves focus to 50%");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], json!("75"), "ArrowDown alone keeps 75% selected");
    tap(&mut h, egui::Key::Enter);
    assert!(h.state().dialog.is_none(), "Enter confirms Zoom directly from a focused radio");
    assert_eq!(zoom(&h), 75);
}

#[test]
fn typing_75_in_zoom_selects_the_75_preset_regardless_of_earlier_choice() {
    use egui::{Event, Key, Modifiers, accesskit::Role};

    for (initial_zoom, initial_preset) in [(100, "100"), (130, "custom")] {
        let mut h = harness();
        h.state_mut().run("view.zoom", json!({"percent": initial_zoom})).unwrap();
        h.state_mut().open_dialog("zoom", json!({}));
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], json!(initial_preset));

        let custom_spin = h.get_by_role_and_label(Role::SpinButton, "Custom");
        custom_spin.focus();
        h.run_steps(2);
        h.input_mut().events.extend([
            Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
            Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
            Event::Text("75".into()),
        ]);
        h.run_steps(2);
        tap(&mut h, Key::Tab);
        assert_eq!(
            h.state().dialog.as_ref().unwrap().values["preset"],
            json!("75"),
            "typing 75 from {initial_preset} ({initial_zoom}%) selects the 75% preset"
        );
        assert_eq!(h.state().dialog.as_ref().unwrap().values["percent"], json!(75));

        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        assert_eq!(zoom(&h), 75);
    }

    // Typing a non-preset percentage (125) from 100% still selects Custom.
    let mut h = harness();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::SpinButton, "Custom").focus();
    h.run_steps(2);
    h.input_mut().events.extend([
        Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Text("125".into()),
    ]);
    h.run_steps(2);
    tap(&mut h, Key::Tab);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], json!("custom"));
    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(4);
    assert_eq!(zoom(&h), 125);
}
