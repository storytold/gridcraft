//! Manage Rules on a sheet with thousands of conditional formats (issue #3321): the list scrolls
//! inside the dialog, and only the visible rules are laid out, instead of one row per rule
//! making the window as tall as the whole list and the application window go blank.

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Vec2, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

const RULES: usize = 3000;
const SCREEN_H: f32 = 800.0;

fn harness_with_rules(n: usize) -> Harness {
    let ranges: Vec<String> = (0..n).map(|i| format!("A{}", i + 1)).collect();
    harness_with_ranges(&ranges)
}

/// One rule per entry of `ranges`, added in order (so the last one is listed first).
fn harness_with_ranges(ranges: &[String]) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    for range in ranges {
        session
            .execute(
                "home.conditionalFormat",
                json!({"range": range, "rule": {"type": "cellIs", "operator": "greaterThan", "value": "5", "preset": "yellowFill"}}),
            )
            .unwrap();
    }
    let mut h = crate::common::builder().with_size(vec2(1200.0, SCREEN_H)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h.state_mut().open_dialog("manageRules", json!({}));
    h.run_steps(6);
    h
}

fn dialog(h: &Harness) -> Rect {
    h.get_by_label("Conditional Formatting Rules Manager").rect()
}

/// The rows of the list shown inside the dialog: (rule number, row rectangle).
fn visible_rows(h: &Harness) -> Vec<(usize, Rect)> {
    let window = dialog(h);
    let mut rows: Vec<(usize, Rect)> = h
        .query_all_by_label_contains("applies to")
        .filter(|n| window.contains(n.rect().left_center()))
        .filter_map(|n| Some((n.value()?.split('.').next()?.parse().ok()?, n.rect())))
        .collect();
    rows.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    rows
}

/// The row of rule `n`, wherever it is laid out (its label may reach past the dialog's edges).
fn row_of(h: &Harness, n: usize) -> Rect {
    let prefix = format!("{n}. ");
    h.query_all_by_label_contains("applies to")
        .find(|r| r.value().is_some_and(|l| l.starts_with(&prefix)))
        .expect("the rule's row is laid out")
        .rect()
}

/// The `label` button on the row at `row`, if it is inside the dialog.
fn row_button(h: &Harness, row: Rect, label: &str) -> Option<Rect> {
    let window = dialog(h);
    h.query_all_by_label(label).map(|n| n.rect()).find(|r| window.contains_rect(*r) && (r.center().y - row.center().y).abs() < row.height() / 2.0)
}

fn wheel(h: &mut Harness, at: Pos2, delta: Vec2) {
    h.input_mut().events.push(Event::PointerMoved(at));
    h.run_steps(2);
    h.input_mut().events.push(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(30);
}

fn click(h: &mut Harness, r: Rect) {
    let pos = r.center();
    for pressed in [true, false] {
        h.input_mut()
            .events
            .extend([Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        h.step();
    }
    h.run_steps(4);
}

/// The ranges of every rule on the sheet, in list order.
fn rule_ranges(h: &Harness) -> Vec<String> {
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    sh.cond_formats.iter().map(|cf| cf.ranges.iter().map(|r| r.a1()).collect::<Vec<_>>().join(",")).collect()
}

#[test]
fn many_rules_scroll_inside_a_dialog_that_fits_the_window() {
    let mut h = harness_with_rules(RULES);
    let deletes: Vec<_> = h.query_all_by_label("Delete").collect();
    assert!(!deletes.is_empty(), "the first rules are listed");
    // One more Delete sits in the ribbon.
    assert!(deletes.len() < 100, "only the visible rules are laid out, got {}", deletes.len());
    let lowest = deletes.iter().map(|d| d.rect().bottom()).fold(0.0, f32::max);
    assert!(lowest <= SCREEN_H, "the list stays inside the window, lowest button at {lowest}");
    drop(deletes);
    let window = h.get_by_label("Conditional Formatting Rules Manager").rect();
    assert!(window.bottom() <= SCREEN_H, "the dialog fits the window, bottom at {}", window.bottom());
    // Deleting through the dialog removes the first rule and the dialog stays usable.
    // (The ribbon has a Delete button of its own, outside the dialog's window.)
    h.query_all_by_label("Delete").find(|d| window.contains_rect(d.rect())).unwrap().click();
    h.run_steps(4);
    let left = h.state().session.active().unwrap().wb.active().unwrap().cond_formats.len();
    assert_eq!(left, RULES - 1);
    let first = h.state().session.active().unwrap().wb.active().unwrap().cond_formats[0].ranges[0].a1();
    // New rules go first, so the one deleted was A3000.
    assert_eq!(first, format!("A{}", RULES - 1), "the first rule was the one removed");
}

#[test]
fn an_empty_sheet_says_so() {
    let h = harness_with_rules(0);
    h.get_by_label("There are no conditional formatting rules on this sheet.");
}

#[test]
fn a_rule_scrolled_into_view_is_moved_and_deleted() {
    let mut h = harness_with_rules(RULES);
    let before = visible_rows(&h);
    let last_shown = before.iter().map(|r| r.0).max().expect("the first rules are listed");
    // Scroll the list down, then act on a row in the middle of what is shown now.
    let at = pos2(dialog(&h).left() + 40.0, before[before.len() / 2].1.center().y);
    wheel(&mut h, at, vec2(0.0, -2000.0));
    let rows = visible_rows(&h);
    let (n, row) = rows[rows.len() / 2];
    assert!(n > last_shown, "rule {n} was not on screen before scrolling (rules 1 to {last_shown} were)");
    // Rule n is the n-th listed; new rules go first, so it applies to A{RULES + 1 - n}.
    let target = format!("A{}", RULES + 1 - n);
    assert_eq!(rule_ranges(&h)[n - 1], target);
    let down = row_button(&h, row, "▼").expect("the row's move-down button is in the dialog");
    click(&mut h, down);
    let ranges = rule_ranges(&h);
    assert_eq!(ranges[n], target, "rule {n} moved down one place");
    assert_eq!(ranges[n - 1], format!("A{}", RULES - n), "the rule below it moved up");
    // The moved rule is now rule n + 1, on the next row.
    let delete = row_button(&h, row_of(&h, n + 1), "Delete").expect("the row's Delete button is in the dialog");
    click(&mut h, delete);
    let ranges = rule_ranges(&h);
    assert_eq!(ranges.len(), RULES - 1);
    assert!(!ranges.contains(&target), "the rule scrolled to was deleted");
}

#[test]
fn a_rule_with_a_long_label_is_reached_by_scrolling_sideways() {
    let long: Vec<String> = (0..200).map(|i| format!("C{}", 2 * i + 1)).collect();
    let long = long.join(",");
    let mut h = harness_with_ranges(&["A1".into(), long.clone(), "B1".into()]);
    assert_eq!(rule_ranges(&h), ["B1", long.as_str(), "A1"]);
    let row = row_of(&h, 2);
    assert!(row_button(&h, row, "▼").is_none(), "the long rule's buttons start out of view");
    let window = dialog(&h);
    wheel(&mut h, pos2(window.left() + 40.0, row.center().y), vec2(-20000.0, 0.0));
    let down = row_button(&h, row_of(&h, 2), "▼").expect("scrolling sideways brings the move-down button into the dialog");
    click(&mut h, down);
    assert_eq!(rule_ranges(&h), ["B1", "A1", long.as_str()], "the long rule moved down");
    let delete = row_button(&h, row_of(&h, 3), "Delete").expect("the long rule's Delete button is in the dialog on its new row");
    click(&mut h, delete);
    assert_eq!(rule_ranges(&h), ["B1", "A1"], "the long rule was deleted");
}

#[test]
fn color_scale_stop_clamps_on_type_change_and_accepts_scientific_notation() {
    use egui::{Key, accesskit::Role};
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);

    // Set stop 0 to Number with 250, then change stop 0 to Percent: the draft value clamps to 100
    // immediately so the displayed field matches what OK saves.
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        let stops = d.values.get_mut("stops").and_then(|v| v.as_array_mut()).unwrap();
        stops[0]["type"] = json!("num");
        stops[0]["value"] = json!(250.0);
    }
    h.run_steps(4);
    let stop_inputs = |h: &Harness| h.query_all_by_role(Role::TextInput).filter_map(|n| n.value()).collect::<Vec<_>>();
    assert!(stop_inputs(&h).iter().any(|v| v == "250"), "Number stop starts at 250: {:?}", stop_inputs(&h));

    // Switch stop 0 from Number to Percent through the first stop type picker.
    h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("Number")).unwrap().click();
    h.run_steps(3);
    h.get_by_label("Percent").click();
    h.run_steps(4);
    let stored = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64();
    assert_eq!(stored, Some(100.0), "switching Number 250 to Percent clamps stored stop value immediately");
    assert!(stop_inputs(&h).iter().any(|v| v == "100"), "displayed stop value immediately shows 100: {:?}", stop_inputs(&h));
    assert!(!stop_inputs(&h).iter().any(|v| v == "250"), "stale 250 no longer shown: {:?}", stop_inputs(&h));

    // Switch back to Number and type scientific notation `1e-6`: accepted without rounding to 0.
    h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("Percent")).unwrap().click();
    h.run_steps(3);
    h.get_by_label("Number").click();
    h.run_steps(3);
    let field = h.query_all_by_role(Role::TextInput).find(|n| n.value().as_deref() == Some("100")).unwrap();
    field.focus();
    h.run_steps(2);
    h.input_mut().events.extend([
        Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Text("1e-6".into()),
    ]);
    h.run_steps(2);
    // Commit the number field by moving focus to the next control.
    h.key_press(Key::Tab);
    h.run_steps(3);
    let sci = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("scientific stop value");
    assert!((sci - 1e-6).abs() < 1e-12, "scientific notation 1e-6 is accepted accurately, got {sci}");
}

#[test]
fn new_formatting_rule_wraps_long_french_choice_inside_narrow_window() {
    use gridcraft_ui_egui::i18n::Language;
    let mut session = Session::new();
    session.new_workbook();
    let mut app = crate::common::app(session);
    app.ui.language = Language::Fr;
    let mut h = crate::common::builder().with_size(vec2(480.0, 560.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(6);

    let window = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("newFormattingRule"))).expect("newFormattingRule rect");
    assert!(window.width() <= 480.0, "French New Formatting Rule fits within 480pt window, got {:?}", window);
    assert!(window.left() >= -1.0 && window.right() <= 481.0, "dialog stays inside window bounds: {:?}", window);

    let formula_label = Language::Fr.tr("Use a formula to determine which cells to format");
    let formula_rect = h.get_by_label(formula_label).rect();
    assert!(formula_rect.right() <= window.right() + 1.0, "long French choice stays within dialog: {formula_rect:?} vs {window:?}");
    assert!(formula_rect.height() > 28.0, "long French choice wraps onto multiple lines instead of widening dialog: {formula_rect:?}");
}

#[test]
fn manage_rules_shift_tab_focuses_last_control_and_tab_scrolls_past_visible_rows() {
    use egui::{Key, accesskit::Role};
    let mut h = harness_with_rules(40);
    let initial_max = visible_rows(&h).iter().map(|r| r.0).max().expect("visible rules");

    // Shift+Tab with nothing focused lands on the last visible control (a bottom Delete button),
    // not the first rule's button.
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    let focused_shift = h.query_all_by(|n| n.is_focused()).next().expect("Shift+Tab focuses a control in Manage Rules");
    let window = dialog(&h);
    assert!(window.contains_rect(focused_shift.rect()), "Shift+Tab lands inside Manage Rules");
    let first_row_top = visible_rows(&h).first().unwrap().1.top();
    assert!(
        focused_shift.rect().top() > first_row_top + 40.0,
        "Shift+Tab lands near the bottom (last stop), not the first row: focused={:?} first_row_top={first_row_top}",
        focused_shift.rect()
    );

    // Tabbing from the first row's ▲ button scrolls virtualized rows into view past `initial_max`.
    h.query_all_by_role_and_label(Role::Button, "▲")
        .find(|n| window.contains_rect(n.rect()) && (n.rect().top() - first_row_top).abs() < 24.0)
        .expect("first rule ▲ button")
        .focus();
    h.run_steps(2);
    let mut max_seen = initial_max;
    for _ in 0..(initial_max * 4 + 12) {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if let Some(m) = visible_rows(&h).iter().map(|r| r.0).max() {
            max_seen = max_seen.max(m);
            if max_seen > initial_max {
                break;
            }
        }
    }
    assert!(max_seen > initial_max, "Tab scrolled Manage Rules past initial row {initial_max}, max seen={max_seen}");
}

#[test]
fn color_scale_number_field_keeps_spinbutton_for_tiny_and_large_values_and_pickers_are_named() {
    use egui::{Key, accesskit::Role};
    use egui_kittest::kittest::NodeT as _;
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);

    // Named pickers expose descriptive accessible names instead of duplicating their values.
    assert!(h.query_by_role_and_label(Role::ComboBox, "Format style").is_some(), "Format style picker is named");
    assert!(h.query_by_role_and_label(Role::ComboBox, "Minimum type").is_some(), "Minimum type picker is named");
    assert!(h.query_by_role_and_label(Role::ComboBox, "Midpoint type").is_some(), "Midpoint type picker is named");
    assert!(h.query_by_role_and_label(Role::ComboBox, "Maximum type").is_some(), "Maximum type picker is named");

    // Set stop 0 to Number with 1e-13: stays a NumberField (Role::SpinButton), does not round
    // display to "0", and ArrowUp steps its value.
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        let stops = d.values.get_mut("stops").and_then(|v| v.as_array_mut()).unwrap();
        stops[0]["type"] = json!("num");
        stops[0]["value"] = json!(100.0);
    }
    h.run_steps(4);
    let spin_node = h.query_all_by_role(Role::SpinButton).find(|n| n.value().as_deref() == Some("100")).expect("Minimum NumberField SpinButton");
    let spin_id = spin_node.accesskit_node().id();
    spin_node.focus();
    h.run_steps(2);
    h.input_mut().events.extend([
        Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Text("1e-13".into()),
    ]);
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(4);
    let stored = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("stored 1e-13");
    assert!((stored - 1e-13).abs() < 1e-18, "stored 1e-13 accurately, got {stored}");
    let tiny_spin = h
        .query_all_by_role(Role::SpinButton)
        .find(|n| n.accesskit_node().id() == spin_id)
        .expect("1e-13 stays a NumberField (Role::SpinButton) with the same widget id");
    let tiny_text = tiny_spin.value().unwrap_or_default();
    assert_ne!(tiny_text, "0", "1e-13 must not round display to '0'");
    assert_eq!(tiny_text, "0.0000000000001", "1e-13 keeps its non-zero digit: {tiny_text:?}");
    tiny_spin.focus();
    h.run_steps(2);
    h.key_press(Key::ArrowUp);
    h.run_steps(3);
    let stepped_tiny = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("stepped tiny");
    assert!(stepped_tiny > 1e-13, "ArrowUp steps a very small value (1e-13 -> {stepped_tiny})");

    // 2000000000000 displays all digits ("2000000000000", not "2e12"), stays Role::SpinButton,
    // and ArrowUp steps it to 2000000000001.
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        let stops = d.values.get_mut("stops").and_then(|v| v.as_array_mut()).unwrap();
        stops[0]["value"] = json!(2_000_000_000_000.0);
    }
    h.run_steps(4);
    let large_spin = h
        .query_all_by_role(Role::SpinButton)
        .find(|n| n.accesskit_node().id() == spin_id)
        .expect("2000000000000 stays a NumberField (Role::SpinButton)");
    assert_eq!(large_spin.value().as_deref(), Some("2000000000000"), "2000000000000 keeps all its digits");
    large_spin.focus();
    h.run_steps(2);
    h.key_press(Key::ArrowUp);
    h.run_steps(3);
    let stepped_large = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("stepped large");
    assert_eq!(stepped_large, 2_000_000_000_001.0, "ArrowUp steps 2000000000000 to 2000000000001");

    // Typing a 14-digit number ("15000000000000") across the 13-digit boundary keeps the exact
    // same NumberField without swapping widgets mid-typing.
    let field = h.query_all_by_role(Role::SpinButton).find(|n| n.accesskit_node().id() == spin_id).expect("NumberField before 14-digit typing");
    field.focus();
    h.run_steps(2);
    h.input_mut().events.extend([
        Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
    ]);
    h.run_steps(1);
    for chunk in ["150000000000", "0", "0"] {
        h.input_mut().events.push(Event::Text(chunk.into()));
        h.run_steps(2);
        let kept =
            h.query_all_by_role(Role::SpinButton).find(|n| n.accesskit_node().id() == spin_id).expect("NumberField must not swap widgets mid-typing");
        assert!(kept.is_focused(), "NumberField keeps focus after typing chunk {chunk:?}");
    }
    h.key_press(Key::Tab);
    h.run_steps(3);
    let typed_large = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("typed 14-digit number");
    assert_eq!(typed_large, 15_000_000_000_000.0, "14-digit typed number is stored without losing digits");
    let final_spin = h.query_all_by_role(Role::SpinButton).find(|n| n.accesskit_node().id() == spin_id).expect("final SpinButton");
    assert_eq!(final_spin.value().as_deref(), Some("15000000000000"));

    // Open a color scale stop's color popup: Enter in R keeps the outer dialog open, and Escape
    // closes only the color popup without closing New Formatting Rule.
    let color_btn = h
        .query_all_by_label_contains("Click to edit color")
        .next()
        .or_else(|| {
            // Fallback: color swatch button to the right of Minimum value field in the dialog.
            let win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("newFormattingRule"))).unwrap();
            let min_picker = h.get_by_role_and_label(Role::ComboBox, "Minimum type").rect();
            h.query_all_by(move |n| {
                let Some(b) = n.bounding_box() else { return false };
                let r = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                win.contains_rect(r)
                    && r.left() > min_picker.right() + 40.0
                    && (r.center().y - min_picker.center().y).abs() < 12.0
                    && r.width() <= 60.0
            })
            .last()
        })
        .expect("color scale stop swatch button");
    color_btn.click();
    h.run_steps(4);
    assert!(egui::Popup::is_any_open(&h.ctx), "clicking color stop opens the color popup");

    let r_box = h.query_all_by(|n| n.value().as_deref().is_some_and(|v| v.starts_with("R "))).next().expect("color popup R box");
    r_box.focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_some(), "Enter inside the color popup R box must not confirm/close New Formatting Rule");

    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!egui::Popup::is_any_open(&h.ctx), "Escape closes the color popup");
    assert!(h.state().dialog.is_some(), "Escape on the color popup keeps New Formatting Rule open");

    // Switch to formula rule type and verify Preset picker has a descriptive accessible name.
    h.get_by_label("Use a formula to determine which cells to format").click();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::ComboBox, "Preset").is_some(), "Preset picker is named");
}
