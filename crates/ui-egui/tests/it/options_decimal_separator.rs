//! File › Options: the width and Maximum Change fields read typed numbers with the same
//! interface decimal separator.

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp, i18n::Language};
use serde_json::json;

/// German and French read the same inputs in both numeric fields: a comma or a dot as the decimal
/// mark, and a grouping dot refused.
#[test]
fn options_numeric_fields_share_the_interface_decimal_separator() {
    for language in [Language::De, Language::Fr] {
        let mut session = Session::new();
        session.new_workbook();

        let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 1800.0)).build_ui_state(
            |ui, app: &mut SheetApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            crate::common::prepare(SheetApp::new(session, Services::default())),
        );
        h.run_steps(4);
        h.state_mut().run("app.language.set", json!({"language": language.code()})).unwrap();
        h.run_steps(2);
        h.state_mut().run("formulas.calculationOptions", json!({"iterative": true})).unwrap();
        h.run_steps(2);
        h.state_mut().run("file.options", json!({})).unwrap();
        h.run_steps(3);

        let width_label = language.tr("Default column width for new workbooks (pixels)");
        let change_label = language.tr("Maximum Change:");

        assert_eq!(displayed(&mut h, change_label), "0,001", "{language:?}: Maximum Change shows the interface decimal separator");

        type_input(&mut h, width_label, "112,5");
        type_input(&mut h, change_label, "112,5");
        assert_eq!(h.state().session.prefs.default_column_width, 112.5, "{language:?}: width accepts the comma");
        assert_eq!(h.state().session.active().unwrap().wb.calc.max_change, 112.5, "{language:?}: Maximum Change accepts the comma");
        assert_eq!(displayed(&mut h, width_label), "112,5", "{language:?}: width displays the committed comma");
        assert_eq!(displayed(&mut h, change_label), "112,5", "{language:?}: Maximum Change displays the committed comma");

        type_input(&mut h, width_label, "1,125");
        type_input(&mut h, change_label, "1,125");
        assert_eq!(h.state().session.prefs.default_column_width, 1.125, "{language:?}: width round-trips a comma decimal");
        assert_eq!(h.state().session.active().unwrap().wb.calc.max_change, 1.125, "{language:?}: Maximum Change round-trips a comma decimal");
        assert_eq!(displayed(&mut h, change_label), "1,125", "{language:?}: Maximum Change displays a round-tripped comma decimal");

        type_input(&mut h, width_label, "90.5");
        type_input(&mut h, change_label, "90.5");
        assert_eq!(h.state().session.prefs.default_column_width, 90.5, "{language:?}: width accepts the dot");
        assert_eq!(h.state().session.active().unwrap().wb.calc.max_change, 90.5, "{language:?}: Maximum Change accepts the dot");

        type_input(&mut h, width_label, "1.500");
        assert_eq!(h.state().session.prefs.default_column_width, 90.5, "{language:?}: width refuses the grouping dot");
        assert!(h.state().message.is_some(), "{language:?}: width reports the grouping dot");
        dismiss_message(&mut h);

        type_input(&mut h, change_label, "1.500");
        assert_eq!(h.state().session.active().unwrap().wb.calc.max_change, 90.5, "{language:?}: Maximum Change refuses the grouping dot");
        assert!(h.state().message.is_some(), "{language:?}: Maximum Change reports the grouping dot");
        dismiss_message(&mut h);
    }
}

fn displayed(h: &mut crate::common::Harness, label: &str) -> String {
    h.get_by_role_and_label(Role::TextInput, label).scroll_to_me();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, label).value().unwrap_or_default()
}

fn type_input(h: &mut crate::common::Harness, label: &str, input: &str) {
    h.get_by_role_and_label(Role::TextInput, label).scroll_to_me();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, label).click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    for c in input.chars() {
        h.input_mut().events.push(egui::Event::Text(c.to_string()));
        h.run_steps(1);
    }
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

fn dismiss_message(h: &mut crate::common::Harness) {
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
}
