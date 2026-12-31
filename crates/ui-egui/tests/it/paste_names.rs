//! F3 opens the Paste Name dialog when the workbook has names: OK puts the selected name into the
//! formula being edited, and Paste List writes every name and what it refers to, as in Excel.

use egui::{Event, Key, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(names: bool) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    if names {
        session.execute("formulas.defineName", json!({"name": "Sales", "refersTo": "=Sheet1!$A$1:$A$3"})).unwrap();
        session.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=0.07"})).unwrap();
    }
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(6);
    h
}

fn dialog(h: &Harness) -> Option<&str> {
    h.state().dialog.as_ref().map(|d| d.name())
}

fn editor_text(h: &Harness) -> Option<String> {
    h.state().editor.as_ref().map(|e| e.text.clone())
}

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn press(h: &mut Harness, key: Key) {
    h.key_press(key);
    h.run_steps(3);
}

#[test]
fn create_from_selection_ribbon_offers_four_edges_without_committing_on_cancel() {
    let mut h = harness(false);
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:B2", "values": [["Revenue", 42], ["Expense", 17]]})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.state_mut().ui.ribbon_tab = "Formulas".into();
    h.run_steps(3);

    h.get_by_label("Create from Selection").click();
    h.run_steps(3);
    assert_eq!(dialog(&h), Some("createFromSelection"));
    for label in ["Top row", "Left column", "Bottom row", "Right column"] {
        h.get_by_label(label);
    }
    assert!(h.state().session.active().unwrap().wb.names.is_empty());
    press(&mut h, Key::Escape);
    assert_eq!(dialog(&h), None);
    assert!(h.state().session.active().unwrap().wb.names.is_empty());

    h.get_by_label("Create from Selection").click();
    h.run_steps(3);
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None);
    let names = &h.state().session.active().unwrap().wb.names;
    assert!(names.iter().any(|name| name.name == "Revenue" && name.formula == "Sheet1!$B$1:$B$1"));
    assert!(names.iter().any(|name| name.name == "Expense" && name.formula == "Sheet1!$B$2:$B$2"));
}

#[test]
fn f3_opens_paste_name_only_when_the_workbook_has_names() {
    let mut h = harness(false);
    press(&mut h, Key::F3);
    assert_eq!(dialog(&h), None, "no names: F3 does nothing");
    let mut h = harness(true);
    press(&mut h, Key::F3);
    assert_eq!(dialog(&h), Some("pasteName"));
    // The names are listed in alphabetical order.
    let rate = h.get_by_label("Rate").rect().top();
    let sales = h.get_by_label("Sales").rect().top();
    assert!(rate < sales, "Rate is listed above Sales");
}

#[test]
fn ok_starts_a_formula_with_the_selected_name() {
    let mut h = harness(true);
    press(&mut h, Key::F3);
    h.get_by_label("Sales").click();
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"));
}

#[test]
fn the_control_channel_confirms_the_dialog_like_ok() {
    let mut h = harness(true);
    let ctx = h.ctx.clone();
    for (method, params) in
        [("ui.dialog", json!({"name": "pasteName"})), ("ui.dialog.set", json!({"field": "name", "value": "Sales"})), ("ui.dialog.confirm", json!({}))]
    {
        match handle(h.state_mut(), &ctx, method, &params) {
            Outcome::Done(v) => assert_eq!(v["ok"], json!(true), "{method}: {v}"),
            Outcome::Screenshot { .. } => panic!("{method} took a screenshot"),
        }
    }
    h.run_steps(2);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"));
}

#[test]
fn arrow_keys_choose_the_name_and_leave_the_active_cell() {
    let mut h = harness(true);
    press(&mut h, Key::F3);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"), "Down moved from Rate to Sales");
    let active = h.state().session.active().unwrap().selection.active;
    assert_eq!(active, CellRef::new(0, 0), "the arrow went to the dialog, not the grid");
}

#[test]
fn tab_down_and_enter_insert_a_name_beyond_the_first_visible_rows() {
    use egui::accesskit::Role;
    let mut h = harness(false);
    for i in 1..=15 {
        h.state_mut().session.execute("formulas.defineName", json!({"name": format!("Name{i:02}"), "refersTo": "=1"})).unwrap();
    }
    press(&mut h, Key::F3);
    assert!(h.query_by_label("Name15").is_none());
    press(&mut h, Key::Tab);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Name01").is_focused());
    for _ in 1..15 {
        press(&mut h, Key::ArrowDown);
    }
    let list = h.get_by_role_and_label(Role::ListBox, "Paste name").rect();
    let last = h.get_by_role_and_label(Role::ListBoxOption, "Name15");
    assert!(last.is_focused());
    assert!(list.contains(last.rect().center()));
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Name15"));
}

#[test]
fn paste_name_buttons_lend_arrows_to_the_list_and_keep_focus() {
    use egui::accesskit::Role;
    let mut h = harness(true);
    press(&mut h, Key::F3);
    press(&mut h, Key::Tab);
    press(&mut h, Key::Tab);
    assert!(h.get_by_role_and_label(Role::Button, "Paste List").is_focused());
    for (button, key, name) in [("Paste List", Key::ArrowDown, "Sales"), ("   OK   ", Key::ArrowUp, "Rate"), (" Cancel ", Key::ArrowDown, "Sales")] {
        h.get_by_role_and_label(Role::Button, button).focus();
        h.run_steps(2);
        press(&mut h, key);
        assert!(h.get_by_role_and_label(Role::Button, button).is_focused());
        assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!(name));
    }
}

#[test]
fn while_editing_the_name_goes_in_at_the_caret_and_the_edit_goes_on() {
    let mut h = harness(true);
    h.state_mut().begin_edit(Some("=SUM(".into()), false);
    h.run_steps(4);
    press(&mut h, Key::F3);
    assert_eq!(dialog(&h), Some("pasteName"), "F3 in the cell editor opens the dialog");
    // While the dialog is open, typed text and arrow keys do not change the formula being edited.
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    press(&mut h, Key::ArrowLeft);
    assert_eq!(editor_text(&h).as_deref(), Some("=SUM("), "the formula is unchanged while the dialog is open");
    h.get_by_label("Sales").click();
    h.run_steps(2);
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None, "Enter is the dialog's OK");
    assert_eq!(editor_text(&h).as_deref(), Some("=SUM(Sales"), "the cell is still being edited");
    assert_eq!(value(&h, "A1"), Value::Empty, "nothing was entered yet");
}

#[test]
fn cancel_leaves_the_selected_text_selected() {
    let mut h = harness(true);
    h.state_mut().begin_edit(Some("=SUM(A1".into()), false);
    // Edit mode (F2): the arrow keys move the caret instead of leaving the cell.
    if let Some(ed) = h.state_mut().editor.as_mut() {
        ed.enter_mode = false;
    }
    h.run_steps(4);
    for _ in 0..2 {
        h.key_press_modifiers(egui::Modifiers::SHIFT, Key::ArrowLeft);
        h.run_steps(2);
    }
    press(&mut h, Key::F3);
    assert_eq!(dialog(&h), Some("pasteName"));
    h.get_by_label(" Cancel ").click();
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    h.input_mut().events.push(Event::Text("B2".into()));
    h.run_steps(2);
    assert_eq!(editor_text(&h).as_deref(), Some("=SUM(B2"), "typing replaces the text selected before the dialog opened");
}

#[test]
fn accessibility_focus_on_second_name_then_enter_inserts_it() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;

    let mut h = harness(true);
    press(&mut h, Key::F3);
    assert_eq!(dialog(&h), Some("pasteName"));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!("Rate"));

    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Sales").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);

    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Sales").is_focused(), "screen-reader focus stays on the second name");
    // Space selects only without confirming.
    press(&mut h, Key::Space);
    assert_eq!(dialog(&h), Some("pasteName"), "Space keeps Paste Name open");
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"), "Enter inserts the focused second name");

    // Reopen and verify direct Action::Focus followed immediately by Enter inserts the second name.
    h.state_mut().editor = None;
    h.run_steps(2);
    press(&mut h, Key::F3);
    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Sales").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Sales").is_focused());
    press(&mut h, Key::Enter);
    assert_eq!(dialog(&h), None);
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"));
}

#[test]
fn paste_list_writes_the_names_from_the_active_cell() {
    let mut h = harness(true);
    h.state_mut().run("selection.set", json!({"range": "C2"})).unwrap();
    h.run_steps(2);
    press(&mut h, Key::F3);
    h.get_by_label("Paste List").click();
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    assert_eq!(value(&h, "C2"), Value::text("Rate"));
    assert_eq!(value(&h, "D2"), Value::text("=0.07"));
    assert_eq!(value(&h, "C3"), Value::text("Sales"));
    assert_eq!(value(&h, "D3"), Value::text("=Sheet1!$A$1:$A$3"));
    assert_eq!(editor_text(&h), None);
}

#[test]
fn paste_name_drag_away_and_right_click_do_not_change_the_choice_ok_inserts() {
    use egui::{Modifiers, PointerButton, accesskit::Role};

    #[derive(Clone, Copy, Debug)]
    enum Gesture {
        DragOff(Modifiers),
        DragToOtherRow(Modifiers),
        RightClick,
    }

    for gesture in [
        Gesture::DragOff(Modifiers::NONE),
        Gesture::DragOff(Modifiers::SHIFT),
        Gesture::DragOff(Modifiers::COMMAND),
        Gesture::DragToOtherRow(Modifiers::SHIFT),
        Gesture::RightClick,
    ] {
        let mut h = harness(true);
        press(&mut h, Key::F3);
        assert_eq!(dialog(&h), Some("pasteName"));
        assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!("Rate"));

        let list_rect = h.get_by_role_and_label(Role::ListBox, "Paste name").rect();
        let sales_pos = h.get_by_role_and_label(Role::ListBoxOption, "Sales").rect().center();
        let rate_pos = h.get_by_role_and_label(Role::ListBoxOption, "Rate").rect().center();
        match gesture {
            Gesture::RightClick => {
                for pressed in [true, false] {
                    h.input_mut().events.extend([
                        Event::PointerMoved(sales_pos),
                        Event::PointerButton { pos: sales_pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE },
                    ]);
                    h.step();
                }
            }
            Gesture::DragOff(mods) | Gesture::DragToOtherRow(mods) => {
                let release_pos = match gesture {
                    Gesture::DragOff(_) => egui::pos2(list_rect.right() + 40.0, sales_pos.y),
                    Gesture::DragToOtherRow(_) => rate_pos,
                    Gesture::RightClick => unreachable!(),
                };
                h.input_mut().events.extend([
                    Event::PointerMoved(sales_pos),
                    Event::PointerButton { pos: sales_pos, button: PointerButton::Primary, pressed: true, modifiers: mods },
                ]);
                h.step();
                assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!("Rate"), "{gesture:?}: held press must keep Rate");
                h.input_mut().events.push(Event::PointerMoved(release_pos));
                h.step();
                assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!("Rate"), "{gesture:?}: mid-drag must keep Rate");
                h.input_mut().events.push(Event::PointerButton { pos: release_pos, button: PointerButton::Primary, pressed: false, modifiers: mods });
                h.step();
            }
        }
        h.run_steps(3);
        assert_eq!(h.state().dialog.as_ref().unwrap().values["name"], json!("Rate"), "{gesture:?} must not switch Paste Name from Rate to Sales");
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(3);
        assert_eq!(dialog(&h), None);
        assert_eq!(editor_text(&h).as_deref(), Some("=Rate"), "{gesture:?}: OK inserts Rate, not Sales");
    }

    // Double-clicking Sales still confirms and inserts Sales.
    let mut session = Session::new();
    session.new_workbook();
    session.execute("formulas.defineName", json!({"name": "Sales", "refersTo": "=Sheet1!$A$1:$A$3"})).unwrap();
    session.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=0.07"})).unwrap();
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    press(&mut h, Key::F3);
    let sales_pos = h.get_by_role_and_label(Role::ListBoxOption, "Sales").rect().center();
    for _ in 0..2 {
        for pressed in [true, false] {
            h.input_mut().events.extend([
                Event::PointerMoved(sales_pos),
                Event::PointerButton { pos: sales_pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
            h.step();
        }
    }
    h.run_steps(3);
    assert_eq!(dialog(&h), None, "double-click confirms Paste Name");
    assert_eq!(editor_text(&h).as_deref(), Some("=Sales"));
}
