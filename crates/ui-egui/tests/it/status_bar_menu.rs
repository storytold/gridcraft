//! Right-clicking the status bar opens a menu that turns its selection statistics on and off.

use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::{Session, StatusBarStats};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "9")] {
        session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn right_click(h: &mut Harness, pos: Pos2) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

#[test]
fn right_clicking_the_status_bar_turns_on_minimum() {
    let mut h = harness();
    assert!(h.query_by_label("Sum: 12, Copy").is_some(), "Sum is on by default");
    assert!(h.query_by_label("Minimum: -1, Copy").is_none(), "Minimum is off by default");
    // An empty stretch of the 26-point status bar, between the mode text and the statistics.
    right_click(&mut h, pos2(300.0, 787.0));
    h.get_by_label("Minimum").click();
    h.run_steps(4);
    assert!(h.state().session.prefs.status_bar.minimum);
    assert!(h.query_by_label("Minimum: -1, Copy").is_some(), "the status bar shows the minimum of the selection");
}

#[test]
fn right_clicking_the_status_bar_text_opens_the_menu() {
    for text in ["Sum: 12, Copy", "Ready"] {
        let mut h = harness();
        let pos = h.get_by_label(text).rect().center();
        right_click(&mut h, pos);
        assert!(h.query_by_label("Numerical Count").is_some(), "a right-click on {text:?} opens the statistics menu");
    }
}

/// On a phone-width window the statistics are drawn from the right end; anything that does not
/// fit is left out instead of painting over the mode text at the left end (#4187).
#[test]
fn statistics_that_do_not_fit_stay_clear_of_the_mode_text() {
    let mut session = Session::new();
    session.new_workbook();
    for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "9")] {
        session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(320.0, 640.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    let ready = h.get_by_label("Ready").rect();
    for text in ["Average: 4, Copy", "Count: 3, Copy", "Sum: 12, Copy"] {
        if let Some(label) = h.query_by_label(text) {
            assert!(!label.rect().intersects(ready), "{text:?} overlaps the mode text: {:?} vs {ready:?}", label.rect());
        }
    }
}

/// With every statistic on, the fitting budget counts egui's automatic item spacing as well as
/// the explicit 10-point gap, so the leftmost label still clears the mode text at the widths where
/// one more label would only just fit (#4187).
#[test]
fn all_six_statistics_clear_the_mode_text_at_boundary_widths() {
    let all = ["Average: 4, Copy", "Count: 3, Copy", "Numerical Count: 3, Copy", "Minimum: -1, Copy", "Maximum: 9, Copy", "Sum: 12, Copy"];
    let mut drawn_total = 0;
    for width in (800..=920).step_by(4).chain([1200]) {
        let mut session = Session::new();
        session.new_workbook();
        for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "9")] {
            session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
        session.prefs.status_bar = StatusBarStats { average: true, count: true, numerical_count: true, minimum: true, maximum: true, sum: true };
        let mut h = crate::common::builder().with_size(vec2(width as f32, 640.0)).build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            crate::common::app(session),
        );
        h.run_steps(4);
        let ready = h.get_by_label("Ready").rect();
        let mut drawn = 0;
        for text in all {
            if let Some(label) = h.query_by_label(text) {
                drawn += 1;
                assert!(!label.rect().intersects(ready), "at {width} points {text:?} overlaps the mode text: {:?} vs {ready:?}", label.rect());
            }
        }
        if width == 1200 {
            assert_eq!(drawn, all.len(), "all six statistics fit when there is room");
        }
        drawn_total += drawn;
    }
    assert!(drawn_total > 0, "the sweep drew statistics at some width");
}

#[test]
fn status_bar_zoom_and_statistics_are_focusable_and_menu_checkboxes_work_with_keyboard() {
    use egui::{Key, accesskit::Role};
    let mut h = harness();

    // Status bar zoom and statistics expose descriptive names starting with their visible text.
    let sum = h.get_by_role_and_label(Role::Button, "Sum: 12, Copy");
    sum.focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Sum: 12, Copy").is_focused(), "status bar statistic can take keyboard focus");

    let zoom = h.get_by_role_and_label(Role::Button, "100%, Zoom");
    zoom.focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "100%, Zoom").is_focused(), "status bar zoom percentage can take keyboard focus");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("zoom"), "Enter on focused Zoom button opens Zoom dialog");
    h.state_mut().dialog = None;
    h.run_steps(2);

    // Status bar context menu checkboxes are navigable with arrows and toggled with Space/Enter.
    right_click(&mut h, pos2(300.0, 787.0));
    assert!(!h.state().session.prefs.status_bar.minimum);
    let mut reached_min = false;
    for _ in 0..8 {
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        if h.query_by_label("Minimum").is_some_and(|n| n.is_focused()) {
            reached_min = true;
            break;
        }
    }
    assert!(reached_min, "ArrowDown reaches the Minimum checkbox in the status bar menu");
    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(h.state().session.prefs.status_bar.minimum, "Space toggles Minimum inside the status bar menu");
}

#[test]
fn status_bar_context_menu_opens_from_keyboard_and_view_buttons_expose_names_and_state() {
    use egui::{
        Key,
        accesskit::{Role, Toggled},
    };
    use egui_kittest::kittest::NodeT;

    for (key, mods) in [(Key::Menu, Modifiers::NONE), (Key::F10, Modifiers::SHIFT)] {
        let mut h = harness();
        h.get_by_role_and_label(Role::Button, "Sum: 12, Copy").focus();
        h.run_steps(2);
        h.key_press_modifiers(mods, key);
        h.run_steps(4);
        assert!(h.query_by_label("Numerical Count").is_some(), "{mods:?}+{key:?} opens status bar statistics menu");
        assert!(h.state().grid.context_menu.is_none(), "{mods:?}+{key:?} on status bar does not open cell context menu");
    }

    let mut h = harness();
    let toggled = |h: &Harness, label: &str| h.get_by_role_and_label(Role::Button, label).accesskit_node().toggled();
    assert_eq!(toggled(&h, "Normal"), Some(Toggled::True), "Normal starts active");
    assert_eq!(toggled(&h, "Page Layout"), Some(Toggled::False));
    assert_eq!(toggled(&h, "Page Break Preview"), Some(Toggled::False));

    h.get_by_role_and_label(Role::Button, "Page Layout").click();
    h.run_steps(3);
    assert_eq!(toggled(&h, "Normal"), Some(Toggled::False));
    assert_eq!(toggled(&h, "Page Layout"), Some(Toggled::True), "Page Layout exposes selected state after click");
    assert_eq!(toggled(&h, "Page Break Preview"), Some(Toggled::False));

    h.get_by_role_and_label(Role::Button, "Page Break Preview").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(toggled(&h, "Page Break Preview"), Some(Toggled::True), "Page Break Preview activates via keyboard");
}

#[test]
fn the_keyboard_status_menu_owns_space_and_returns_focus_on_escape() {
    use egui::{Key, accesskit::Role};
    for (opener, key) in [("100%, Zoom", Key::Space), ("Page Layout", Key::Escape)] {
        let mut h = harness();
        h.get_by_role_and_label(Role::Button, opener).focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::SHIFT, Key::F10);
        h.run_steps(3);
        assert!(h.get_by_label("Average").is_focused());
        let average = h.state().session.prefs.status_bar.average;
        h.key_press(key);
        h.run_steps(3);
        if key == Key::Space {
            assert_eq!(h.state().session.prefs.status_bar.average, !average);
            assert!(h.state().dialog.is_none());
        } else {
            assert!(h.query_by_label("Numerical Count").is_none());
            assert!(h.get_by_role_and_label(Role::Button, opener).is_focused());
        }
    }
}
