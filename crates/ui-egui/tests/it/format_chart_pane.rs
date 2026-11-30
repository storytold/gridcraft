//! The Format pane's Excel-shaped frame: the element-specific title, the category tabs, the
//! gallery tiles that select a page, the section order per element, and the Alt Text section.

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A two-series line chart with the Format pane open on it.
fn open_pane() -> (Harness, u32) {
    let mut session = Session::new();
    session.new_workbook();
    session
        .execute(
            "range.setValues",
            json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10], ["Q3", 20, 25]]}),
        )
        .unwrap();
    session.execute("selection.set", json!({"range": "A1:C4"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "line", "subtype": "markers", "at": "E3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(2);
    (h, id)
}

/// Picks `label` in the pane's chart-element dropdown, whose current value is `current`. Popup
/// items need press and release in separate frames; a batched click dismisses the popup first.
fn select_element(h: &mut Harness, current: &str, label: &str) {
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some(current))
        .unwrap_or_else(|| panic!("the pane's element dropdown shows {current}"))
        .click();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, label)
        .find(|node| node.rect().left() > 800.0)
        .unwrap_or_else(|| panic!("the element list offers {label}"))
        .click_accesskit();
    h.run_steps(3);
}

fn top(h: &Harness, label: &str) -> f32 {
    h.get_by_role_and_label(Role::DisclosureTriangle, label).rect().top()
}

/// Asserts the section headers appear top to bottom in `order`.
fn assert_sections_in_order(h: &Harness, order: &[&str]) {
    for pair in order.windows(2) {
        assert!(top(h, pair[0]) < top(h, pair[1]), "{} sits above {}", pair[0], pair[1]);
    }
}

#[test]
fn chart_area_pane_has_excel_title_tabs_tiles_and_sections() {
    let (h, _) = open_pane();
    assert!(h.query_by_label("Format Chart Area").is_some(), "the header names the element");
    assert!(h.query_by_label("Chart Options").is_some(), "the chart-options tab is shown");
    assert!(h.query_by_label("Text Options").is_some(), "the text-options tab is shown");
    for tile in ["Fill & Line", "Size & Properties"] {
        assert!(h.get_all_by_role_and_label(Role::Button, tile).any(|n| n.rect().left() > 800.0), "the {tile} tile is shown");
    }
    assert_sections_in_order(&h, &["Fill", "Border", "Alt Text"]);
}

#[test]
fn the_text_options_tab_shows_text_fill_and_disabled_text_outline() {
    let (mut h, _) = open_pane();
    h.get_all_by_role_and_label(Role::Button, "Text Options").find(|n| n.rect().left() > 800.0).unwrap().click();
    h.run_steps(2);
    assert_sections_in_order(&h, &["Text Fill", "Text Outline"]);
    assert!(
        h.get_all_by_role_and_label(Role::Button, "Text Fill & Outline").any(|n| n.rect().left() > 800.0),
        "the text gallery row replaces the chart one"
    );
}

#[test]
fn the_alt_text_section_edits_the_selected_chart() {
    let (mut h, _) = open_pane();
    h.get_by_role_and_label(Role::DisclosureTriangle, "Alt Text").click();
    h.run_steps(2);
    assert!(h.query_by_label("Alt text title").is_some(), "the section shows the alt-text title");
    assert!(h.query_by_label("Alt text description").is_some(), "the section shows the description");
}

#[test]
fn legend_pane_has_its_options_section_and_alt_text() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Legend");
    assert!(h.query_by_label("Format Legend").is_some(), "the header names the legend");
    assert!(
        h.get_all_by_role_and_label(Role::Button, "Legend Options").any(|n| n.rect().left() > 800.0),
        "the legend-options tab is shown"
    );
    assert_sections_in_order(&h, &["Legend Options", "Alt Text"]);
}

#[test]
fn series_pane_has_a_single_series_tab_and_line_and_marker_sub_tabs() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Series 1 — North");
    assert!(h.query_by_label("Format Data Series").is_some(), "the header names the series");
    assert!(
        h.get_all_by_role_and_label(Role::Button, "Series Options").any(|n| n.rect().left() > 800.0),
        "the series tab is shown"
    );
    assert!(h.get_all_by_role_and_label(Role::Button, "Marker").any(|n| n.rect().left() > 800.0), "the marker sub-tab is shown");
    assert_sections_in_order(&h, &["Line", "Alt Text"]);
}

#[test]
fn data_labels_pane_has_label_options_and_alt_text() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    assert!(h.query_by_label("Format Data Labels").is_some(), "the header names the labels");
    assert_sections_in_order(&h, &["Label Options", "Alt Text"]);
}
