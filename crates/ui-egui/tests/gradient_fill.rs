//! Format Cells › Fill: creating, cancelling and replacing a gradient through real controls.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::model::{Color, Fill, PatternType};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.run("range.setValues", json!({"range": "A1", "values": [[1]]})).unwrap();
    session.run("selection.set", json!({"range": "A1"})).unwrap();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        SheetApp::new(session, Default::default()),
    );
    h.run_steps(6);
    h
}

fn fill(h: &egui_kittest::Harness<'static, SheetApp>, cell: &str) -> Fill {
    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    doc.wb.styles.get(sheet.style_id(CellRef::parse(cell).unwrap())).fill.clone()
}

#[test]
fn gradient_can_be_created_cancelled_and_replaced_by_solid() {
    let mut h = harness();
    assert_eq!(fill(&h, "A1"), Fill::default());

    // Cancel keeps the original fill.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);
    h.get_by_label(" Cancel ").click();
    h.run_steps(6);
    assert_eq!(fill(&h, "A1"), Fill::default());

    // OK applies a two-stop linear gradient.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    let applied = fill(&h, "A1");
    let gradient = applied.gradient.as_ref().expect("gradient fill");
    assert!(gradient.is_linear());
    assert_eq!(gradient.stops.len(), 2);

    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(fill(&h, "A1"), Fill::default());

    // Switching the same cell to Solid clears the gradient rather than leaving both active.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);
    h.get_by_label("Solid").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    let solid = fill(&h, "A1");
    assert_eq!(solid.pattern, PatternType::Solid);
    assert!(solid.gradient.is_none());
}

#[test]
fn switching_an_automatic_first_stop_to_solid_keeps_a_visible_colour() {
    let mut h = harness();
    h.state_mut()
        .run(
            "home.formatCells",
            json!({"range": "A1", "style": {"fill": {"gradient": {
                "kind": {"Linear": {"degree": 90.0}},
                "stops": [{"position": 0.0, "color": "Auto"}, {"position": 1.0, "color": {"Rgb": 16777215}}]
            }}}}),
        )
        .unwrap();
    assert_eq!(fill(&h, "A1").gradient.as_ref().and_then(|g| g.stops.first()).map(|s| s.color), Some(Color::Auto));

    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Solid").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);

    // An automatic stop would be no light at all: Solid must keep a colour that shows.
    let solid = fill(&h, "A1");
    assert_eq!(solid.pattern, PatternType::Solid);
    assert!(solid.gradient.is_none());
    assert_ne!(solid.fg, Color::Auto, "an automatic first stop must not become an invisible solid fill");
}

#[test]
fn every_gradient_stop_control_names_the_stop_it_edits() {
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);
    h.get_by_label("Add Stop").click();
    h.run_steps(6);

    let slider_labels: Vec<String> = h.get_all_by_role(Role::Slider).filter_map(|n| n.accesskit_node().label()).collect();
    for i in 1..=3 {
        assert!(slider_labels.iter().any(|l| l == &format!("Stop{i}")), "stop {i}'s slider is named for it: {slider_labels:?}");
        assert_eq!(h.get_all_by_label(&format!("Stop{i} Fill Color")).count(), 1, "stop {i}'s colour button is named for it");
        assert_eq!(h.get_all_by_label(&format!("Delete Stop{i}")).count(), 1, "stop {i}'s remove button is named for it");
    }
}

fn drag(h: &mut egui_kittest::Harness<'static, SheetApp>, from: Pos2, to: Pos2) {
    let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(from), press(from, true)]);
    h.step();
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        h.input_mut().events.push(Event::PointerMoved(from + (to - from) * t));
        h.step();
    }
    h.input_mut().events.push(press(to, false));
    h.run_steps(3);
}

fn stop_slider(n: &egui_kittest::Node<'_>) -> bool {
    let r = n.rect();
    r.left() > 400.0 && r.top() > 340.0 && r.top() < 500.0
}

fn focused_stop(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<usize> {
    h.get_all_by_role(Role::Slider).filter(|n| stop_slider(n)).position(|n| n.accesskit_node().is_focused())
}

fn tab_until(h: &mut egui_kittest::Harness<'static, SheetApp>, want: usize) {
    for _ in 0..400 {
        if focused_stop(h) == Some(want) {
            return;
        }
        h.key_press(Key::Tab);
        h.step();
    }
    panic!("could not focus gradient stop {want}");
}

fn shift_tab_until(h: &mut egui_kittest::Harness<'static, SheetApp>, want: usize) {
    for _ in 0..20 {
        if focused_stop(h) == Some(want) {
            return;
        }
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.step();
    }
    panic!("could not focus gradient stop {want} backwards");
}

#[test]
fn dragging_a_stop_past_its_neighbour_keeps_editing_that_stop() {
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);

    let stops: Vec<_> = h.get_all_by_role(Role::Slider).filter(|n| stop_slider(n)).collect();
    assert_eq!(stops.len(), 2, "two gradient stop sliders");
    let (first_rect, second_rect) = (stops[0].rect(), stops[1].rect());

    // Move the second stop to roughly the middle.
    drag(
        &mut h,
        pos2(second_rect.right() - 5.0, second_rect.center().y),
        pos2(second_rect.left() + second_rect.width() * 0.5, second_rect.center().y),
    );
    // Drag the first stop from 0% past the second to roughly 80%.
    drag(&mut h, pos2(first_rect.left() + 5.0, first_rect.center().y), pos2(first_rect.left() + first_rect.width() * 0.8, first_rect.center().y));

    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    let applied = fill(&h, "A1");
    let gradient = applied.gradient.expect("gradient fill");
    let first = gradient.stops.iter().find(|s| s.color == Color::Theme(4, 0)).expect("start stop");
    let second = gradient.stops.iter().find(|s| s.color == Color::Theme(0, 0)).expect("end stop");
    assert!(first.position > second.position, "the dragged stop kept its identity: {gradient:?}");
    assert!(first.position > 0.6, "first stop should be near 80%: {gradient:?}");
    assert!((0.3..0.7).contains(&second.position), "second stop should be near 50%: {gradient:?}");
}

#[test]
fn a_long_stop_list_scrolls_and_keeps_ok_reachable() {
    let mut h = harness();
    let stops: Vec<_> = (0..40).map(|i| json!({"position": i as f64 / 39.0, "color": {"Rgb": 0x010000 + i}})).collect();
    h.state_mut()
        .run("home.formatCells", json!({"range": "A1", "style": {"fill": {"gradient": {"kind": {"Linear": {"degree": 90.0}}, "stops": stops}}}}))
        .unwrap();
    h.run_steps(4);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    let ok = h.get_by_label("   OK   ").rect();
    assert!(ok.bottom() <= 800.0 && ok.top() >= 0.0, "a long stop list must not push OK out of the 800 px window: {ok:?}");
    assert_eq!(h.get_all_by_label("Stop1 Fill Color").count(), 1);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    let gradient = fill(&h, "A1").gradient.expect("gradient fill");
    assert_eq!(gradient.stops.len(), 40, "OK still applies every stop after the list scrolled");
}

#[test]
fn a_huge_stop_list_draws_only_the_visible_rows_and_can_be_replaced() {
    let mut h = harness();
    let total = 5000usize;
    let stops: Vec<_> = (0..total).map(|i| json!({"position": i as f64 / (total - 1) as f64, "color": {"Rgb": 0x010000 + (i % 1000)}})).collect();
    h.state_mut()
        .run("home.formatCells", json!({"range": "A1", "style": {"fill": {"gradient": {"kind": {"Linear": {"degree": 90.0}}, "stops": stops}}}}))
        .unwrap();
    h.run_steps(2);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(4);
    let sliders = h.get_all_by_role(Role::Slider).filter(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("Stop"))).count();
    assert!(sliders > 0, "the first visible stop is drawn");
    assert!(sliders < 100, "only the visible stop controls are built, not all {total}: {sliders}");
    // The mode selector stays reachable: Solid replaces the huge fill in one click.
    h.get_by_label("Solid").click();
    h.run_steps(4);
    h.get_by_label("   OK   ").click();
    h.run_steps(4);
    let applied = fill(&h, "A1");
    assert_eq!(applied.pattern, PatternType::Solid);
    assert!(applied.gradient.is_none(), "Solid replaces the huge gradient");
}

#[test]
fn an_open_colour_popup_keeps_its_stop_row_fixed() {
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);

    let stops: Vec<_> = h.get_all_by_role(Role::Slider).filter(|n| stop_slider(n)).collect();
    assert_eq!(stops.len(), 2, "two gradient stop sliders");
    let (first_rect, second_rect) = (stops[0].rect(), stops[1].rect());
    drag(
        &mut h,
        pos2(second_rect.right() - 5.0, second_rect.center().y),
        pos2(second_rect.left() + second_rect.width() * 0.5, second_rect.center().y),
    );
    drag(&mut h, pos2(first_rect.left() + 5.0, first_rect.center().y), pos2(first_rect.left() + first_rect.width() * 0.8, first_rect.center().y));
    let positions = |h: &egui_kittest::Harness<'static, SheetApp>| -> Vec<f64> {
        let style = h.state().dialog.as_ref().expect("dialog open").values.get("style").expect("style").clone();
        style["fill"]["gradient"]["stops"].as_array().into_iter().flatten().filter_map(|s| s["position"].as_f64()).collect()
    };
    let before = positions(&h);
    assert!(before.len() == 2 && before[0] > before[1], "the dragged stops stay in row order while their slider holds focus: {before:?}");

    // Opening the first row's colour popup takes focus from the slider; the stored stops must
    // not reorder under the open popup, or its next edit would change the stop that moved in.
    h.get_by_label("Stop1 Fill Color").click();
    h.run_steps(3);
    assert_eq!(positions(&h), before, "the open colour popup stays bound to its stop");
    // Clicking outside closes the popup; the stored stops sort again afterwards.
    h.get_by_label("Linear").click();
    h.run_steps(3);
    let after = positions(&h);
    assert!(after.len() == 2 && after[0] <= after[1], "the stops sort once the popup closes: {after:?}");
}

#[test]
fn keyboard_editing_a_stop_past_its_neighbour_keeps_editing_that_stop() {
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);

    // Focus the second stop with Tab and move it to roughly 50%.
    tab_until(&mut h, 1);
    for _ in 0..50 {
        h.key_press(Key::ArrowLeft);
        h.step();
    }

    // Move focus back to the first stop and drag its value past the second.
    shift_tab_until(&mut h, 0);
    for _ in 0..80 {
        h.key_press(Key::ArrowRight);
        h.step();
    }
    h.get_by_label("   OK   ").click();
    h.run_steps(6);

    let applied = fill(&h, "A1");
    let gradient = applied.gradient.expect("gradient fill");
    let first = gradient.stops.iter().find(|s| s.color == Color::Theme(4, 0)).expect("start stop");
    let second = gradient.stops.iter().find(|s| s.color == Color::Theme(0, 0)).expect("end stop");
    assert!(first.position > second.position, "the keyboard-edited stop kept its identity: {gradient:?}");
    assert!(first.position > 0.6, "first stop should be near 80%: {gradient:?}");
    assert!((0.3..0.7).contains(&second.position), "second stop should be near 50%: {gradient:?}");
}

fn focused_label(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<String> {
    [Role::Slider, Role::Button, Role::ColorWell]
        .into_iter()
        .find_map(|role| h.get_all_by_role(role).filter(|n| n.accesskit_node().is_focused()).find_map(|n| n.accesskit_node().label()))
}

fn focused_stop_number(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<usize> {
    h.get_all_by_role(Role::Slider)
        .filter(|n| n.accesskit_node().is_focused())
        .find_map(|n| n.accesskit_node().label())
        .and_then(|label| label.strip_prefix("Stop")?.parse().ok())
}

#[test]
fn keyboard_tab_reaches_stops_scrolled_out_of_the_built_rows() {
    let mut h = harness();
    let total = 40usize;
    let stops: Vec<_> = (0..total).map(|i| json!({"position": i as f64 / (total - 1) as f64, "color": {"Rgb": 0x010000 + i}})).collect();
    h.state_mut()
        .run("home.formatCells", json!({"range": "A1", "style": {"fill": {"gradient": {"kind": {"Linear": {"degree": 90.0}}, "stops": stops}}}}))
        .unwrap();
    h.run_steps(2);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    let built = h.get_all_by_role(Role::Slider).filter(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("Stop"))).count();
    assert!(built < total, "the list is virtualized: only {built} of {total} stops are built");

    // Tab from the first stop's slider through the built rows and past the last built one.
    for _ in 0..200 {
        if focused_stop_number(&h) == Some(1) {
            break;
        }
        h.key_press(Key::Tab);
        h.step();
    }
    assert_eq!(focused_stop_number(&h), Some(1), "Tab reaches the first stop's slider");
    let mut jumped = None;
    for _ in 0..200 {
        h.key_press(Key::Tab);
        h.step();
        if let Some(rest) = focused_label(&h).and_then(|l| l.strip_prefix("Stop").map(str::to_string))
            && let Some((num, tail)) = rest.split_once(' ')
            && let Ok(n) = num.parse::<usize>()
            && n > built
        {
            jumped = Some((n, tail.to_string()));
            break;
        }
    }
    let (stop_number, control) = jumped.expect("Tab should scroll to and focus a stop outside the built rows");
    assert_eq!(control, "Fill Color", "the jump focuses the stop's first control");

    // The scrolled-in stop's slider is reachable and edits that stop.
    h.key_press(Key::Tab);
    h.step();
    assert_eq!(focused_label(&h).as_deref(), Some(format!("Stop{stop_number}").as_str()));
    for _ in 0..5 {
        h.key_press(Key::ArrowRight);
        h.step();
    }
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    let gradient = fill(&h, "A1").gradient.expect("gradient fill");
    let edited = gradient.stops.iter().find(|s| s.color == Color::Rgb(0x010000 + stop_number as u32 - 1)).expect("edited stop");
    let original = (stop_number - 1) as f64 / (total - 1) as f64;
    assert!(edited.position > original + 0.03, "the keyboard edit reached the stop beyond the viewport: {edited:?} vs {original}");
}

#[test]
fn an_external_style_update_refreshes_the_format_cells_draft() {
    use gridcraft_ui_egui::control::handle;
    let mut h = harness();
    h.state_mut().run("home.formatCells", json!({"range": "A1", "style": {"fill": {"pattern": "Solid", "fg": {"Rgb": 16711680}}}})).unwrap();
    assert_eq!(fill(&h, "A1").fg, Color::Rgb(16711680));
    h.state_mut().open_dialog("formatCells", json!({"tab": "Font"}));
    h.run_steps(4);
    // The dialog's cached draft holds the red style; an external update replaces it with blue.
    let mut style = h.state().dialog.as_ref().unwrap().values.get("style").expect("style").clone();
    style["fill"] = json!({"pattern": "Solid", "fg": {"Rgb": 255}, "bg": "Auto"});
    let ctx = h.ctx.clone();
    handle(h.state_mut(), &ctx, "ui.dialog.set", &json!({"field": "style", "value": style}));
    h.run_steps(4);
    h.get_by_label("Bold").click();
    h.run_steps(4);
    h.get_by_label("   OK   ").click();
    h.run_steps(4);

    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    let style = doc.wb.styles.get(sheet.style_id(CellRef::parse("A1").unwrap()));
    assert_eq!(style.fill.fg, Color::Rgb(255), "the external blue fill is kept, not overwritten by the stale red draft");
    assert!(style.font.bold, "the Bold toggle applies on top of the external style");
}

#[test]
fn tab_to_delete_removes_the_stop_its_row_shows() {
    let mut h = harness();
    h.state_mut()
        .run(
            "home.formatCells",
            json!({"range": "A1", "style": {"fill": {"gradient": {
                "kind": {"Linear": {"degree": 90.0}},
                "stops": [
                    {"position": 0.0, "color": {"Rgb": 255}},
                    {"position": 0.8, "color": {"Rgb": 65280}},
                    {"position": 0.4, "color": {"Rgb": 16711680}}
                ]
            }}}}),
        )
        .unwrap();
    h.run_steps(4);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    let stops: Vec<_> = h.get_all_by_role(Role::Slider).filter(|n| stop_slider(n)).collect();
    assert_eq!(stops.len(), 3);
    let first = stops[0].rect();
    drag(&mut h, pos2(first.left() + 5.0, first.center().y), pos2(first.left() + first.width() * 0.95, first.center().y));
    tab_until(&mut h, 0);
    h.key_press(Key::Tab);
    h.step();
    assert!(h.get_all_by_label("Delete Stop1").any(|n| n.accesskit_node().is_focused()), "Tab from the row's slider reaches its Delete");
    h.key_press(Key::Enter);
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(4);
    let gradient = fill(&h, "A1").gradient.expect("gradient fill");
    let positions: Vec<f64> = gradient.stops.iter().map(|s| s.position).collect();
    assert_eq!(positions.len(), 2, "the focused row's Delete removes one stop: {positions:?}");
    assert!(
        positions.iter().all(|p| (*p - 0.4).abs() < 0.05 || (*p - 0.8).abs() < 0.05),
        "the moved 0.9 stop was deleted, not a neighbour: {positions:?}"
    );
}

#[test]
fn enter_on_add_stop_leaves_the_dialog_open() {
    fn add_stop_focused(h: &egui_kittest::Harness<'static, SheetApp>) -> bool {
        h.get_all_by_label("Add Stop").any(|n| n.accesskit_node().is_focused())
    }
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Fill"}));
    h.run_steps(6);
    h.get_by_label("Gradient").click();
    h.run_steps(6);
    for _ in 0..80 {
        if add_stop_focused(&h) {
            break;
        }
        h.key_press(Key::Tab);
        h.step();
    }
    assert!(add_stop_focused(&h), "Tab reaches Add Stop");
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(fill(&h, "A1"), Fill::default(), "Enter on Add Stop must not apply the draft");
    assert!(h.state().dialog.is_some(), "the dialog stays open");
    // A pointer click on Add Stop still adds a stop without confirming, so the dialog is usable.
    h.get_by_label("Add Stop").click();
    h.run_steps(2);
    assert!(h.state().dialog.is_some());
    h.get_by_label(" Cancel ").click();
    h.run_steps(4);
    assert_eq!(fill(&h, "A1"), Fill::default());
}
