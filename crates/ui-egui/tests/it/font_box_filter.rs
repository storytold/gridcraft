//! The Home ▸ Font list grows back when a filter that matched nothing is cleared, and its filter
//! field stays where it is (egui#5225).

use egui::{Event, Key, Modifiers, accesskit::Role};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    h
}

fn key(h: &mut Harness, key: Key) {
    h.input_mut().events.extend([
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
    ]);
    h.run_steps(3);
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.to_string()));
    h.run_steps(3);
}

fn text_inputs(h: &Harness) -> Vec<egui::Rect> {
    h.get_all_by_role(Role::TextInput).map(|n| n.rect()).collect()
}

/// The bottom of the Font list's ninth row, if that row is on screen.
fn ninth_row_bottom(h: &Harness) -> Option<f32> {
    h.query_by_label("Garamond").map(|n| n.rect().bottom())
}

#[test]
fn font_list_grows_back_after_a_filter_is_cleared() {
    let mut h = harness();
    let before = text_inputs(&h);
    let font = h.state().session.active().unwrap().wb.active().unwrap().style_id(gridcraft_engine::core::CellRef::parse("A1").unwrap());
    let name = h.state().session.active().unwrap().wb.styles.get(font).font.name.clone();
    let font_box = h.get_by_role_and_label(Role::ComboBox, "Font");
    assert_eq!(font_box.value().as_deref(), Some(name.as_str()), "Font box reports the active font as its accessible value");
    font_box.click();
    h.run_steps(4);
    let open: Vec<_> = text_inputs(&h).into_iter().filter(|r| !before.contains(r)).collect();
    assert_eq!(open.len(), 1, "the open list has one filter field");
    let field = open[0];
    let full = ninth_row_bottom(&h).expect("the full list shows its ninth row");

    type_text(&mut h, "zzz");
    assert!(ninth_row_bottom(&h).is_none(), "a filter that matches nothing leaves no rows");
    assert!(text_inputs(&h).contains(&field), "the filter field stays put while the list is empty");

    for _ in 0..3 {
        key(&mut h, Key::Backspace);
    }
    assert_eq!(ninth_row_bottom(&h), Some(full), "the cleared filter shows the full list again");
    assert!(text_inputs(&h).contains(&field), "the filter field stays put after the list regrows");
}

#[test]
fn home_font_and_number_format_boxes_expose_fixed_translated_names_and_values() {
    use gridcraft_ui_egui::i18n::Language;
    let mut h = harness();
    for lang in [Language::En, Language::De] {
        h.state_mut().run("app.language.set", json!({"language": lang.code()})).unwrap();
        h.run_steps(3);
        let style_id = h.state().session.active().unwrap().wb.active().unwrap().style_id(gridcraft_engine::core::CellRef::parse("A1").unwrap());
        let expected_font = h.state().session.active().unwrap().wb.styles.get(style_id).font.name.clone();
        let font_box = h.get_by_role_and_label(Role::ComboBox, lang.tr("Font"));
        assert_eq!(font_box.value().as_deref(), Some(expected_font.as_str()), "{lang:?}: Font box value");
        let num_box = h.get_by_role_and_label(Role::ComboBox, lang.tr("Number Format"));
        assert_eq!(num_box.value().as_deref(), Some(lang.tr("General")), "{lang:?}: Number Format box value");
    }
}

#[test]
fn font_list_arrow_down_keeps_filter_focus_and_text_when_continuing_to_type() {
    let mut h = harness();
    let before = text_inputs(&h);
    h.get_by_role_and_label(Role::ComboBox, "Font").click();
    h.run_steps(4);

    let filter_rect = text_inputs(&h).into_iter().find(|r| !before.contains(r)).expect("open Font filter input");
    type_text(&mut h, "Ca");
    key(&mut h, Key::ArrowDown);
    type_text(&mut h, "l");

    let filter = h.get_all_by_role(Role::TextInput).find(|n| n.rect() == filter_rect).expect("Font filter input");
    assert_eq!(filter.value().as_deref(), Some("Cal"), "typing 'l' after ArrowDown appends to 'Ca' instead of replacing it");
    assert!(filter.is_focused(), "Font filter box keeps keyboard focus across ArrowDown");
}
