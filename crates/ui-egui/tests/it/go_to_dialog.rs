//! Go To activates visible sheets and selects named ranges or recent references.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    session.execute("selection.set", json!({"sheet": 0})).unwrap();
    for (name, refers, scope) in [
        ("Price", "=Sheet1!$B$2:$B$5", "Workbook"),
        ("Local", "=Sheet1!$E$4", "Workbook"),
        ("Local", "=Sheet2!$C$3", "Sheet2"),
        ("Rate", "=0.07", "Workbook"),
    ] {
        session.execute("formulas.defineName", json!({"name": name, "refersTo": refers, "scope": scope})).unwrap();
    }
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn control(h: &mut Harness, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    let out = match handle(h.state_mut(), &ctx, method, &params) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!(null),
    };
    h.run_steps(2);
    out
}

fn button(h: &mut Harness, pos: Pos2, pressed: bool) {
    h.input_mut()
        .events
        .extend([Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    h.step();
}

fn double_click(h: &mut Harness, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    button(h, pos, true);
    button(h, pos, false);
    button(h, pos, true);
    button(h, pos, false);
    h.run_steps(2);
}

fn place(h: &Harness) -> (usize, String) {
    let d = h.state().session.active().unwrap();
    (d.wb.active_sheet(), d.selection.a1())
}

#[test]
fn double_clicking_a_name_scoped_to_another_sheet_goes_there() {
    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    assert!(h.query_by_label("Price").is_some(), "a workbook range name is listed");
    assert!(h.query_by_label("Rate").is_none(), "a constant is not a named range");
    double_click(&mut h, "Sheet2!Local");
    assert!(h.state().dialog.is_none(), "the dialog closed");
    assert_eq!(place(&h), (1, "C3".to_string()));
}

#[test]
fn go_to_lists_visible_sheets_and_keyboard_activation_restores_the_selection() {
    let mut h = harness();
    let session = &mut h.state_mut().session;
    session.execute("home.insertSheet", json!({"name": "Hidden data"})).unwrap();
    session.execute("sheet.hide", json!({"sheet": "Hidden data"})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    session.execute("cell.set", json!({"cell": "A1", "input": "23"})).unwrap();
    session.execute("selection.set", json!({"range": "D5:E6"})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    session.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
    session.execute("selection.set", json!({"range": "A1"})).unwrap();
    h.state_mut().begin_edit(Some("7".into()), false);
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    assert!(h.query_by_label("Hidden data").is_none());
    assert!(h.query_by_label("Sheet2!Local").is_some());

    let role = egui::accesskit::Role::Button;
    h.get_by_role_and_label(role, "Sheet2").focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(role, "Sheet2").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.wb.active().unwrap().name, "Sheet2");
    assert_eq!(doc.selection.a1(), "D5:E6");
    assert!(h.state().editor.is_none());
    let a1 = CellRef::new(0, 0);
    let destination = doc.wb.sheet_index("Sheet2").unwrap();
    assert_eq!(doc.wb.sheet(0).unwrap().value(a1), Value::Number(7.0), "the source draft commits on its own sheet");
    assert_eq!(doc.wb.sheet(destination).unwrap().value(a1), Value::Number(23.0), "the destination cell is unchanged");

    h.state_mut().run("edit.undo", json!({})).unwrap();
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.wb.sheet(0).unwrap().value(a1), Value::Number(5.0), "Undo restores the source value");
    assert_eq!(doc.wb.sheet(destination).unwrap().value(a1), Value::Number(23.0));
}

#[test]
fn go_to_sheet_keeps_the_dialog_and_draft_when_validation_stops_the_edit() {
    let mut h = harness();
    let session = &mut h.state_mut().session;
    session.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
    session.execute("data.validation", json!({"range": "A1", "type": "whole", "operator": "between", "formula1": "1", "formula2": "10"})).unwrap();
    session.execute("selection.set", json!({"range": "A1"})).unwrap();
    h.state_mut().begin_edit(Some("99".into()), false);
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    control(&mut h, "ui.dialog.set", json!({"field": "reference", "value": "B5"}));

    let role = egui::accesskit::Role::Button;
    h.get_by_role_and_label(role, "Sheet2").focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(role, "Sheet2").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(2);

    assert_eq!(place(&h), (0, "A1".to_string()), "neither the sheet row nor the reference field navigates");
    assert!(h.state().message.is_some(), "the same Enter must not dismiss the new validation alert");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("goTo"));
    assert_eq!(h.state().editor.as_ref().map(|edit| edit.text.as_str()), Some("99"));
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.wb.sheet(0).unwrap().value(CellRef::new(0, 0)), Value::Number(5.0));
    assert!(doc.go_to_recent.is_empty());
}

#[test]
fn go_to_sheet_keeps_a_point_formula_on_its_source_sheet() {
    let mut h = harness();
    let a1 = CellRef::new(0, 0);
    h.state_mut().begin_edit(Some("=".into()), false);
    let edit = h.state().editor.as_ref().unwrap();
    assert!(edit.can_point());
    let owner = (edit.doc, edit.sheet_uid, edit.cell);
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    let pos = h.get_by_role_and_label(egui::accesskit::Role::Button, "Sheet2").rect().center();
    button(&mut h, pos, true);
    button(&mut h, pos, false);
    h.run_steps(2);

    assert!(h.state().dialog.is_none());
    assert_eq!(place(&h).0, 1);
    let edit = h.state().editor.as_ref().unwrap();
    assert_eq!((edit.doc, edit.sheet_uid, edit.cell), owner);
    assert_eq!(edit.text, "=");
    assert!(edit.can_point());
    assert!(h.state().session.active().unwrap().wb.sheet(0).unwrap().value(a1).is_empty());
}

#[test]
fn a_focused_go_to_sheet_row_keeps_its_target_after_reorder() {
    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    let role = egui::accesskit::Role::Button;
    h.get_by_role_and_label(role, "Sheet2").focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(role, "Sheet2").is_focused());

    h.state_mut().session.execute("sheet.move", json!({"sheet": "Sheet2", "to": 0})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().wb.sheet_index("Sheet2"), Some(0));
    assert!(h.get_by_role_and_label(role, "Sheet2").is_focused(), "focus follows the sheet rather than its former position");
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Sheet2");
}

#[test]
fn canceling_go_to_leaves_the_current_selection_and_recents_unchanged() {
    let mut h = harness();
    let original = place(&h);
    let role = egui::accesskit::Role::Button;
    let cancel_label = " Cancel ";

    for key in [Some(Key::Enter), Some(Key::Escape), None] {
        control(&mut h, "ui.dialog", json!({"name": "goTo"}));
        control(&mut h, "ui.dialog.set", json!({"field": "reference", "value": "B5"}));
        if let Some(key) = key {
            h.get_by_role_and_label(role, cancel_label).focus();
            h.run_steps(2);
            assert!(h.get_by_role_and_label(role, cancel_label).is_focused());
            h.key_press(key);
        } else {
            let pos = h.get_by_role_and_label(role, cancel_label).rect().center();
            button(&mut h, pos, true);
            button(&mut h, pos, false);
        }
        h.run_steps(2);
        assert!(h.state().dialog.is_none(), "{key:?} left Go To open");
        assert_eq!(place(&h), original, "{key:?} moved the selection");
        assert!(h.state().session.active().unwrap().go_to_recent.is_empty(), "{key:?} recorded the canceled reference");
    }
}

#[test]
fn a_reference_entered_is_listed_and_a_double_click_returns_to_it() {
    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    control(&mut h, "ui.dialog.set", json!({"field": "reference", "value": "B14:C22,F19:G30"}));
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "Enter went");
    assert_eq!(place(&h), (0, "B14:C22,F19:G30".to_string()));

    control(&mut h, "selection.set", json!({"sheet": 1}));
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    double_click(&mut h, "Sheet1!B14:C22,Sheet1!F19:G30");
    assert!(h.state().dialog.is_none(), "the dialog closed");
    assert_eq!(place(&h), (0, "B14:C22,F19:G30".to_string()));
}

#[test]
fn go_to_list_tab_space_enter_and_accessibility_focus() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;

    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());

    // Tab reaches the Named ranges list cleanly.
    let mut reached_list = false;
    for _ in 0..12 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_all_by_role(Role::ListBoxOption).any(|n| n.is_focused()) {
            reached_list = true;
            break;
        }
    }
    assert!(reached_list, "Tab reaches the named ranges list in Go To");
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Local").is_focused());

    // Space selects Local into Reference without confirming or moving selection.
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("goTo"));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"));
    assert_eq!(place(&h), (0, "A1".to_string()));

    // ArrowDown to Price; Space keeps Go To open; Enter confirms and navigates to Price.
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Price").is_focused());
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("goTo"), "Space keeps Go To open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Enter on focused Price confirms Go To");
    assert_eq!(place(&h), (0, "B2:B5".to_string()));

    // Screen-reader Action::Focus on Sheet2!Local keeps focus there and Enter navigates to it.
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);
    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert_eq!(place(&h), (1, "C3".to_string()));
}

#[test]
fn clicking_a_name_in_go_to_focuses_reference_for_appending_while_keyboard_and_a11y_keep_list_focus() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;

    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);

    // Clicking a name focuses Reference: with the caret at the end so typing appends to it.
    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    button(&mut h, price_pos, true);
    button(&mut h, price_pos, false);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "clicking a name focuses Reference:");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    h.input_mut().events.push(Event::Text(",B2".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price,B2"));

    // Clicking an already-selected name (outside the double-click window) also focuses Reference: for appending.
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    button(&mut h, local_pos, true);
    button(&mut h, local_pos, false);
    h.run_steps(40);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"));
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    button(&mut h, local_pos, true);
    button(&mut h, local_pos, false);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());
    h.input_mut().events.push(Event::Text(",C3".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local,C3"));

    // Shift+click and Cmd/Ctrl+click on unselected and already-selected names also focus Reference: for appending.
    let click_with_mods = |h: &mut Harness, pos: Pos2, mods: Modifiers| {
        crate::support::primary_gesture_with_modifiers(h, pos, mods, |_| Vec::new());
    };
    let sheet2_pos = h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").rect().center();
    click_with_mods(&mut h, sheet2_pos, Modifiers::SHIFT);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "Shift+click focuses Reference:");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Sheet2!Local"));
    h.input_mut().events.push(Event::Text(",D4".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Sheet2!Local,D4"));

    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    click_with_mods(&mut h, price_pos, Modifiers::COMMAND);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "Cmd/Ctrl+click focuses Reference:");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    h.input_mut().events.push(Event::Text(",E5".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price,E5"));

    // Shift+click on an already-selected name (outside the double-click window) also focuses Reference:.
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    click_with_mods(&mut h, local_pos, Modifiers::NONE);
    h.run_steps(40);
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    click_with_mods(&mut h, local_pos, Modifiers::SHIFT);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "Shift+click on selected name focuses Reference:");
    h.input_mut().events.push(Event::Text(",F6".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local,F6"));

    // Keyboard navigation (ArrowDown, Space) and screen-reader Action::Focus leave focus in the list.
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    assert!(h.query_all_by_role(Role::ListBoxOption).any(|n| n.is_focused()));
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Price").is_focused(), "ArrowDown keeps focus in the list");
    assert!(!h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());
    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Price").is_focused(), "Space keeps focus in the list");
    assert!(!h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());

    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").is_focused(), "Action::Focus keeps focus in the list");
    assert!(!h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());
}

#[test]
fn typing_the_fourth_name_in_go_to_starts_list_navigation_from_that_row() {
    use egui::accesskit::Role;

    let mut session = Session::new();
    session.new_workbook();
    for (name, cell) in [("Alpha", "$A$1"), ("Beta", "$B$2"), ("Delta", "$C$3"), ("Gamma", "$D$4"), ("Omega", "$E$5")] {
        session.execute("formulas.defineName", json!({"name": name, "refersTo": format!("=Sheet1!{cell}"), "scope": "Workbook"})).unwrap();
    }
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);

    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());

    // Type the 4th name in alphabetical order ("Gamma", index 3).
    h.input_mut().events.push(Event::Text("Gamma".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Gamma"));

    // Shift+Tab into the list should focus the highlighted 4th row ("Gamma"), not row 0 ("Alpha").
    let mut reached_list = false;
    for _ in 0..8 {
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.run_steps(2);
        if h.query_all_by_role(Role::ListBoxOption).any(|n| n.is_focused()) {
            reached_list = true;
            break;
        }
    }
    assert!(reached_list, "Shift+Tab reaches the Go To list");
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Gamma").is_focused(), "list starts at the highlighted 4th row Gamma");

    // Pressing Down advances from the 4th row (Gamma) to the 5th row (Omega), not row 1 (Beta).
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Omega").is_focused(), "Down advances from Gamma to Omega");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Omega"));
}

#[test]
fn go_to_drag_away_and_right_click_do_not_change_the_chosen_reference() {
    use egui::accesskit::Role;

    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);

    // Pick "Local" first, then drag off the list (plain, Shift, Cmd/Ctrl) or onto another row (Shift).
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    button(&mut h, local_pos, true);
    button(&mut h, local_pos, false);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"));

    let list_rect = h.get_by_role_and_label(Role::ListBox, "Named ranges and recent references").rect();
    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    let other_row_pos = h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").rect().center();
    let outside = egui::pos2(list_rect.right() + 40.0, price_pos.y);

    for (mods, release_pos) in
        [(Modifiers::NONE, outside), (Modifiers::SHIFT, outside), (Modifiers::COMMAND, outside), (Modifiers::SHIFT, other_row_pos)]
    {
        crate::support::primary_gesture_with_modifiers(&mut h, price_pos, mods, |h| {
            assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"), "held press ({mods:?}) leaves Reference unchanged");
            h.input_mut().events.push(Event::PointerMoved(release_pos));
            h.step();
            assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"), "mid-drag ({mods:?}) leaves Reference unchanged");
            vec![Event::PointerButton { pos: release_pos, button: PointerButton::Primary, pressed: false, modifiers: mods }]
        });
        assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"), "drag-away ({mods:?}) leaves Reference unchanged");
    }

    // Right-click on "Price" leaves Reference unchanged too.
    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(price_pos),
            Event::PointerButton { pos: price_pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"), "right-click leaves Reference unchanged");

    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert_eq!(place(&h), (0, "E4".to_string()), "OK navigates to Local, not Price");
}

#[test]
fn go_to_click_across_row_edge_or_release_with_move_still_picks_and_focuses_reference() {
    use egui::accesskit::Role;

    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);

    // 1. Press near the lower edge of Price and release 3pt lower across the edge onto Sheet2!Local:
    //    Price is chosen and focus moves to Reference: for appending.
    let price_rect = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect();
    let sheet2_rect = h.get_by_role_and_label(Role::ListBoxOption, "Sheet2!Local").rect();
    let press_pos = egui::pos2(price_rect.center().x, price_rect.bottom() - 1.0);
    let release_pos = egui::pos2(press_pos.x, press_pos.y + 3.0);
    assert!(price_rect.contains(press_pos));
    assert!(sheet2_rect.contains(release_pos));
    h.input_mut().events.extend([
        Event::PointerMoved(press_pos),
        Event::PointerButton { pos: press_pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.input_mut().events.extend([
        Event::PointerMoved(release_pos),
        Event::PointerButton { pos: release_pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "3pt release across row edge moves focus to Reference:");

    // 2. Press Local, then send release and a move off the row in the same pass:
    //    Local is chosen and focus moves to Reference:.
    let list_rect = h.get_by_role_and_label(Role::ListBox, "Named ranges and recent references").rect();
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    let outside = egui::pos2(list_rect.right() + 60.0, local_pos.y + 40.0);
    h.input_mut().events.extend([
        Event::PointerMoved(local_pos),
        Event::PointerButton { pos: local_pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.input_mut().events.extend([
        Event::PointerButton { pos: local_pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        Event::PointerMoved(outside),
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Local"));
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "release + move off row in one pass moves focus to Reference:");
}

#[test]
fn go_to_single_pass_click_and_shift_click_focus_reference_while_single_pass_drag_ignores() {
    use egui::accesskit::Role;

    let mut h = harness();
    control(&mut h, "ui.dialog", json!({"name": "goTo"}));
    h.run_steps(2);

    // Single-pass plain click (press and release in one frame) selects Price and focuses Reference:.
    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    h.input_mut().events.extend([
        Event::PointerMoved(price_pos),
        Event::PointerButton { pos: price_pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos: price_pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "single-pass plain click focuses Reference:");

    // Move focus back onto the list, then single-pass Shift+click on the already-selected Price row:
    // Price stays selected and focus moves to Reference:.
    h.get_by_role_and_label(Role::ListBoxOption, "Price").focus();
    h.run_steps(2);
    assert!(!h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused());
    let price_pos = h.get_by_role_and_label(Role::ListBoxOption, "Price").rect().center();
    h.input_mut().events.extend([
        Event::ModifiersChanged(Modifiers::SHIFT),
        Event::PointerMoved(price_pos),
        Event::PointerButton { pos: price_pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::SHIFT },
        Event::PointerButton { pos: price_pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::SHIFT },
        Event::ModifiersChanged(Modifiers::NONE),
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"));
    assert!(
        h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(),
        "single-pass Shift+click on already-selected row focuses Reference:"
    );

    // Single-pass Shift+press on Local followed by drag outside and release in one frame must not commit Local.
    let list_rect = h.get_by_role_and_label(Role::ListBox, "Named ranges and recent references").rect();
    let local_pos = h.get_by_role_and_label(Role::ListBoxOption, "Local").rect().center();
    let outside = egui::pos2(list_rect.right() + 60.0, local_pos.y + 40.0);
    h.input_mut().events.extend([
        Event::ModifiersChanged(Modifiers::SHIFT),
        Event::PointerMoved(local_pos),
        Event::PointerButton { pos: local_pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::SHIFT },
        Event::PointerMoved(outside),
        Event::PointerButton { pos: outside, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::SHIFT },
        Event::ModifiersChanged(Modifiers::NONE),
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["reference"], json!("Price"), "single-pass Shift+drag away leaves Reference unchanged");
}
