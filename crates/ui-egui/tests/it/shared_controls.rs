use crate::support::{blank_harness, blank_session, harness};
use egui::{Key, Modifiers, Shape, accesskit::Role};
use egui_kittest::kittest::Queryable as _;
use gridcraft_ui_egui::theme;
use serde_json::json;

#[test]
fn escape_after_hiding_a_statistic_returns_to_its_opener_or_zoom() {
    for (opener, toggle, hidden, target) in
        [("Average: 4, Copy", "Count", "Count: 3, Copy", "Average: 4, Copy"), ("Sum: 12, Copy", "Sum", "Sum: 12, Copy", "100%, Zoom")]
    {
        let mut session = blank_session();
        for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "9")] {
            session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
        let mut h = harness(session, 4);
        h.get_by_role_and_label(Role::Button, opener).focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::SHIFT, Key::F10);
        h.run_steps(3);
        assert!(h.get_by_label("Average").is_focused());
        h.get_by_role_and_label(Role::CheckBox, toggle).focus();
        h.run_steps(2);
        h.key_press(Key::Space);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::Button, hidden).is_none());
        assert!(h.get_by_role_and_label(Role::CheckBox, toggle).is_focused());
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::CheckBox, toggle).is_none());
        assert!(h.get_by_role_and_label(Role::Button, target).is_focused());
    }
}

#[test]
fn a_mouse_opened_ribbon_picker_leaves_the_next_arrow_to_the_sheet() {
    for close in [Key::Escape, Key::Enter] {
        let mut h = blank_harness(4);
        h.state_mut().run("ui.ribbonTab", json!({"tab": "View"})).unwrap();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ComboBox, "Display theme").click();
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::ListBoxOption, "Light").is_focused());
        if close == Key::Enter {
            h.key_press(Key::ArrowDown);
            h.run_steps(2);
            assert!(h.get_by_role_and_label(Role::ListBoxOption, "Dark").is_focused());
        }
        h.key_press(close);
        h.run_steps(3);
        assert!(h.query_by_role(Role::ListBox).is_none());
        assert_eq!(h.state().ui.dark, close == Key::Enter);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A1");
        h.key_press(Key::ArrowRight);
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B1");
    }
}

#[test]
fn a_focused_ribbon_picker_regains_focus_on_escape() {
    let mut h = blank_harness(4);
    h.state_mut().run("ui.ribbonTab", json!({"tab": "View"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Display theme").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Light").is_focused());
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_role(Role::ListBox).is_none());
    assert!(h.get_by_role_and_label(Role::ComboBox, "Display theme").is_focused());
}

#[test]
fn file_button_and_comment_link_paint_their_named_labels_in_style() {
    let mut h = blank_harness(4);
    h.state_mut().run("review.newComment", json!({"cell": "B2", "text": "Check this cell", "author": "Ada"})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(3);
    let painted = |role, label: &str| {
        let rect = h.get_by_role_and_label(role, label).rect();
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text == label && rect.contains(t.galley.rect.translate(t.pos.to_vec2()).center()) => Some(t),
                _ => None,
            })
            .expect("painted text inside the named control")
    };
    let file = painted(Role::Button, "File");
    let format = &file.galley.job.sections[0].format;
    let color = file.override_text_color.unwrap_or(if format.color == egui::Color32::PLACEHOLDER { file.fallback_color } else { format.color });
    assert_eq!(color, theme::Tokens::get(&h.ctx).accent);
    assert_eq!(format.font_id.size, 13.5);
    let cell = painted(Role::Link, "B2");
    assert_eq!(cell.galley.job.sections[0].format.font_id.family, egui::FontFamily::Name(theme::UI_BOLD.into()));
}
