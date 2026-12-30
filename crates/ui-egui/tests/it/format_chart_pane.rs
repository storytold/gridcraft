//! The Format pane's Excel-shaped frame: the element-specific title, the category tabs, the
//! gallery tiles that select a page, the section order per element, and the Alt Text section.

use std::sync::{Arc, Mutex};

use egui::{Event, Key, Modifiers, accesskit::Role};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::Session;
use gridcraft_engine::model::{ChartEffects, ChartFormat, ChartGradient, ChartGradientPath, ChartGradientStop};
use gridcraft_ui_egui::{Inbox, Services, SheetApp};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A two-series line chart with the Format pane open on it.
fn open_pane() -> (Harness, u32) {
    open_pane_with("line")
}

/// A two-series chart of `kind` with the Format pane open on it.
fn open_pane_with(kind: &str) -> (Harness, u32) {
    let (session, id) = chart_session(kind);
    let mut h = crate::support::harness(session, 4);
    open_pane_on(&mut h, id);
    (h, id)
}

/// A chart like `open_pane_with`'s, using the caller's host services.
fn open_pane_with_services(services: Services, kind: &str) -> (Harness, u32) {
    let (session, id) = chart_session(kind);
    let mut h = crate::support::app_harness(crate::common::prepare(SheetApp::new(session, services)), 4);
    open_pane_on(&mut h, id);
    (h, id)
}

/// Opens the Format pane on chart `id`.
fn open_pane_on(h: &mut Harness, id: u32) {
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(2);
}

/// The two-series chart every pane harness starts from.
fn chart_session(kind: &str) -> (Session, u32) {
    let mut session = Session::new();
    session.new_workbook();
    session
        .execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10], ["Q3", 20, 25]]}))
        .unwrap();
    session.execute("selection.set", json!({"range": "A1:C4"})).unwrap();
    let mut params = json!({"type": kind, "at": "E3"});
    if kind == "line" {
        params["subtype"] = json!("markers");
    }
    let chart = session.execute("insert.chart", params).unwrap();
    (session, chart["chart"].as_u64().unwrap() as u32)
}

/// Picks `label` in the pane's chart-element dropdown, whose current value is `current`. Popup
/// items need press and release in separate frames; a batched click dismisses the popup first.
/// Dismisses the combo popup that an accessibility activation leaves open: an accesskit click
/// selects the item without a pointer press, so the popup never sees its outside-click close. A
/// pointer press on the pane's own (noninteractive) title closes it without activating anything.
fn dismiss_popup(h: &mut Harness) {
    let Some(title) =
        h.get_all_by_role(Role::Label).filter(|node| node.rect().left() > 800.0).min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
    else {
        return;
    };
    let pos = title.rect().center();
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn select_element(h: &mut Harness, current: &str, label: &str) {
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some(current))
        .unwrap_or_else(|| panic!("the pane's element dropdown shows {current}"))
        .click_accesskit();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, label)
        .find(|node| node.rect().left() > 800.0)
        .unwrap_or_else(|| panic!("the element list offers {label}"))
        .click_accesskit();
    h.run_steps(3);
    dismiss_popup(h);
}

fn top(h: &Harness, label: &str) -> f32 {
    h.get_by_role_and_label(Role::DisclosureTriangle, label).rect().top()
}

/// Picks a point from the series page's Point selector, which starts on `All`.
fn pick_point(h: &mut Harness, label: &str) {
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("All"))
        .expect("the series page offers a point selector")
        .click_accesskit();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, label)
        .find(|node| node.rect().left() > 800.0)
        .unwrap_or_else(|| panic!("the point list offers {label}"))
        .click_accesskit();
    h.run_steps(3);
}

fn chart_format(h: &Harness, id: u32) -> gridcraft_engine::model::ChartFormat {
    h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().format.clone()
}

fn chart_set_count(h: &Harness) -> usize {
    h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").count()
}

fn undo_len(h: &Harness) -> usize {
    h.state().session.active().unwrap().undo.len()
}

/// Asserts the section headers appear top to bottom in `order`.
fn assert_sections_in_order(h: &Harness, order: &[&str]) {
    for pair in order.windows(2) {
        assert!(top(h, pair[0]) < top(h, pair[1]), "{} sits above {}", pair[0], pair[1]);
    }
}

/// Clicks a button inside the Format pane, which sits on the right of the window.
fn click_pane_button(h: &mut Harness, label: &str) {
    h.get_all_by_role_and_label(Role::Button, label)
        .find(|node| node.rect().left() > 800.0)
        .unwrap_or_else(|| panic!("the pane offers {label}"))
        .click_accesskit();
    h.run_steps(2);
}

/// Opens the collapsed Fill section of the element's Fill & Line page.
fn open_fill_section(h: &mut Harness) {
    h.get_by_role_and_label(Role::DisclosureTriangle, "Fill").click_accesskit();
    h.run_steps(2);
}

fn click_fill_radio(h: &mut Harness, label: &str) {
    h.get_all_by_role_and_label(Role::RadioButton, label)
        .find(|node| node.rect().left() > 800.0)
        .unwrap_or_else(|| panic!("the fill section offers {label}"))
        .click_accesskit();
    h.run_steps(2);
}

fn chart_area_gradient(h: &Harness, id: u32) -> Option<gridcraft_engine::model::ChartGradient> {
    chart_format(h, id).chart_area.gradient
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

/// The Size & Properties page shows Height and Width in inches, like the ribbon: a 200 × 300
/// point chart reads 2.78" by 4.17".
#[test]
fn size_page_shows_height_and_width_in_inches() {
    let (mut h, id) = open_pane();
    h.state_mut().session.execute("chart.set", json!({"chart": id, "width": 300.0, "height": 200.0})).unwrap();
    h.run_steps(2);
    click_pane_button(&mut h, "Size & Properties");
    assert_eq!(h.get_by_role_and_label(Role::SpinButton, "Height").value().as_deref(), Some("2.78\""), "200 points is 2.78 inches");
    assert_eq!(h.get_by_role_and_label(Role::SpinButton, "Width").value().as_deref(), Some("4.17\""), "300 points is 4.17 inches");
}

/// Typing the displayed hundredths keeps the chart's exact stored points; a new inch value
/// converts at 72 points per inch, as in the ribbon.
#[test]
fn size_fields_read_and_write_inches() {
    use egui::{Event, Key};

    let (mut h, id) = open_pane();
    h.state_mut().session.execute("chart.set", json!({"chart": id, "width": 300.0, "height": 200.0})).unwrap();
    h.run_steps(2);
    click_pane_button(&mut h, "Size & Properties");

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("4.17".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(chart_set_count(&h), 0, "re-entering the shown 4.17 inches keeps the exact 300 point width");

    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("5.91".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let chart = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().clone();
    assert!((chart.anchor.width - 5.91 * 72.0).abs() < 1e-3, "5.91 inches converts at 72 points per inch: {}", chart.anchor.width);
    assert_eq!(chart.anchor.height, 200.0, "the untouched Height stays at its points");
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
fn a_same_frame_alt_text_commit_and_format_change_both_survive() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    h.get_by_role_and_label(Role::DisclosureTriangle, "Alt Text").click_accesskit();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Alt text description").focus();
    h.run_steps(1);
    for c in "Sales".chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    let radio = h
        .get_all_by_role_and_label(Role::RadioButton, "Gradient Fill")
        .find(|node| node.rect().left() > 800.0)
        .expect("the fill section offers Gradient Fill");
    let pos = radio.rect().center();
    // One frame commits the alt text (Enter) and changes the fill (pointer click).
    h.input_mut().events.extend([
        Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.run_steps(2);
    let format = chart_format(&h, id);
    assert_eq!(format.alt_description.as_deref(), Some("Sales"), "the committed description survives the same-frame format change");
    assert!(format.chart_area.gradient.is_some(), "the fill change also survives");
}

#[test]
fn legend_pane_has_its_options_section_and_alt_text() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Legend");
    assert!(h.query_by_label("Format Legend").is_some(), "the header names the legend");
    assert!(h.get_all_by_role_and_label(Role::Button, "Legend Options").any(|n| n.rect().left() > 800.0), "the legend-options tab is shown");
    assert_sections_in_order(&h, &["Legend Options", "Alt Text"]);
}

#[test]
fn series_pane_has_a_single_series_tab_and_line_and_marker_sub_tabs() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Series 1 — North");
    assert!(h.query_by_label("Format Data Series").is_some(), "the header names the series");
    assert!(h.get_all_by_role_and_label(Role::Button, "Series Options").any(|n| n.rect().left() > 800.0), "the series tab is shown");
    assert!(h.get_all_by_role_and_label(Role::Button, "Marker").any(|n| n.rect().left() > 800.0), "the marker sub-tab is shown");
    assert_sections_in_order(&h, &["Line", "Alt Text"]);
}

#[test]
fn point_no_fill_clears_an_imported_pattern() {
    let (mut h, id) = open_pane_with("column");
    h.state_mut()
        .session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {"series": {"0": {"points": {"0": {
                "fill_color": [10, 20, 30, 255],
                "pattern": {"preset": "pct5", "foreground": [255, 0, 0, 255], "background": [255, 255, 255, 255]}
            }}}}}}),
        )
        .unwrap();
    h.run_steps(2);
    select_element(&mut h, "Chart Area", "Series 1 — North");
    pick_point(&mut h, "Point 1");
    let sets = chart_set_count(&h);
    h.get_all_by_role_and_label(Role::RadioButton, "No Fill")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point fill offers No Fill")
        .click_accesskit();
    h.run_steps(2);
    let format = chart_format(&h, id);
    let point = format.series.get(&0).and_then(|series| series.points.get(&0)).expect("point 1 keeps its override");
    assert!(point.pattern.is_none(), "choosing No Fill clears the imported pattern");
    assert_eq!(point.fill_color, Some([0, 0, 0, 0]), "the transparent solid replaces it");
    assert_eq!(chart_set_count(&h), sets + 1, "the change is one chart.set");
}

#[test]
fn combo_series_formatting_follows_the_effective_series_kind() {
    let (mut h, id) = open_pane_with("combo");
    select_element(&mut h, "Chart Area", "Series 1 — North");
    assert!(h.query_by_label("Gradient Fill").is_some(), "the combo's column series offers fill controls");
    click_fill_radio(&mut h, "Gradient Fill");
    assert!(chart_format(&h, id).series.get(&0).and_then(|series| series.gradient.as_ref()).is_some(), "the column series takes a gradient fill");
    select_element(&mut h, "Series North", "Series 2 — South");
    assert!(h.query_by_label("Gradient Fill").is_none(), "the combo's line series keeps line controls");
}

#[test]
fn data_labels_pane_has_label_options_and_alt_text() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    assert!(h.query_by_label("Format Data Labels").is_some(), "the header names the labels");
    assert_sections_in_order(&h, &["Label Options", "Alt Text"]);
}

#[test]
fn series_pane_offers_a_point_selector() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Series 1 — North");
    assert!(h.query_by_label("Point").is_some(), "the series page names the point selector");
    let selector = h
        .get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("All"))
        .expect("the point selector starts on All");
    assert!(selector.rect().width() > 0.0);
    pick_point(&mut h, "Point 2");
    assert!(
        h.get_all_by_role(Role::ComboBox).any(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("Point 2")),
        "the selector shows the chosen point"
    );
}

#[test]
fn picking_a_point_and_setting_a_fill_writes_its_override() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Series 1 — North");
    pick_point(&mut h, "Point 2");
    h.get_all_by_role_and_label(Role::RadioButton, "Solid Fill")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point fill offers Solid Fill")
        .click_accesskit();
    h.run_steps(2);
    let format = chart_format(&h, id);
    let point = format.series.get(&0).and_then(|series| series.points.get(&1)).expect("point 2 keeps its own format");
    assert_eq!(point.fill_color, Some([128, 128, 128, 255]), "the point takes the chosen fill");
}

#[test]
fn clearing_a_point_restores_the_series_value_in_one_chart_set() {
    let (mut h, id) = open_pane();
    h.state_mut().session.execute("chart.set", json!({"chart": id, "format": {"series": {"0": {"fill_color": [10, 20, 30, 255]}}}})).unwrap();
    h.run_steps(2);
    select_element(&mut h, "Chart Area", "Series 1 — North");
    pick_point(&mut h, "Point 2");
    h.get_all_by_role_and_label(Role::RadioButton, "Solid Fill")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point fill offers Solid Fill")
        .click_accesskit();
    h.run_steps(2);
    let sets = chart_set_count(&h);
    let undos = undo_len(&h);
    h.get_all_by_role_and_label(Role::Button, "Clear point formatting")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point page offers Clear point formatting")
        .click_accesskit();
    h.run_steps(2);
    let format = chart_format(&h, id);
    let series = format.series.get(&0).expect("the series keeps its own format");
    assert!(!series.points.contains_key(&1), "the point override is gone");
    assert_eq!(series.fill_color, Some([10, 20, 30, 255]), "the series value is what the point falls back to");
    assert_eq!(chart_set_count(&h), sets + 1, "clearing is one chart.set");
    assert_eq!(undo_len(&h), undos + 1, "clearing is one undo step");
}

#[test]
fn effects_tile_shows_the_excel_effect_sections() {
    let (mut h, _) = open_pane();
    assert!(
        h.get_all_by_role_and_label(Role::Button, "Effects").any(|node| node.rect().left() > 800.0),
        "the Effects tile sits beside the other pages"
    );
    click_pane_button(&mut h, "Effects");
    assert_sections_in_order(&h, &["Presets", "Shadow", "Glow", "Soft Edges", "Reflection", "Blur", "3-D Format"]);
    h.get_by_role_and_label(Role::DisclosureTriangle, "3-D Format").click_accesskit();
    h.run_steps(2);
    assert!(h.query_by_label_contains("3-D format").is_some(), "the unmodelled 3-D controls explain why they are disabled");
}

#[test]
fn an_outer_shadow_preset_writes_colour_alpha_blur_and_distance_in_one_chart_set() {
    let (mut h, id) = open_pane();
    click_pane_button(&mut h, "Effects");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "Shadow Below");
    let format = chart_format(&h, id);
    let shadow = format.chart_area.effects.outer_shadow.expect("the preset stores an outer shadow");
    assert_eq!(shadow.color, Some([0, 0, 0, 255]), "the preset uses Excel's black shadow");
    assert_eq!(shadow.alpha, Some(40), "the preset sets the shadow opacity");
    assert_eq!(shadow.blur, Some(4.0), "the preset sets the blur radius");
    assert_eq!(shadow.distance, Some(3.0), "the preset sets the distance");
    assert_eq!(chart_set_count(&h), sets + 1, "the preset is one chart.set");
}

#[test]
fn a_soft_edge_preset_writes_its_radius_in_one_chart_set() {
    let (mut h, id) = open_pane();
    click_pane_button(&mut h, "Effects");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "5 pt");
    let format = chart_format(&h, id);
    assert_eq!(format.chart_area.effects.soft_edge.map(|edge| edge.radius), Some(5.0));
    assert_eq!(chart_set_count(&h), sets + 1, "the soft-edge preset is one chart.set");
}

#[test]
fn no_effects_clears_the_block_in_one_chart_set() {
    let (mut h, id) = open_pane();
    click_pane_button(&mut h, "Effects");
    click_pane_button(&mut h, "Shadow Below");
    assert!(!chart_format(&h, id).chart_area.effects.is_default(), "the preset applies effects");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "No Effects");
    assert_eq!(chart_format(&h, id).chart_area.effects, ChartEffects::default(), "the block is back to no effects");
    assert_eq!(chart_set_count(&h), sets + 1, "clearing is one chart.set");
}

#[test]
fn the_effects_tile_binds_the_selected_series_effects() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Series 1 — North");
    click_pane_button(&mut h, "Effects");
    click_pane_button(&mut h, "Shadow Below");
    let format = chart_format(&h, id);
    assert!(format.chart_area.effects.is_default(), "the chart area keeps its own block");
    assert!(format.series.get(&0).expect("the series format is stored").effects.outer_shadow.is_some(), "the preset lands on the selected series");
}

#[test]
fn text_effects_write_the_selected_text_role_effects() {
    let (mut h, id) = open_pane();
    h.get_all_by_role_and_label(Role::Button, "Text Options").find(|node| node.rect().left() > 800.0).unwrap().click();
    h.run_steps(2);
    click_pane_button(&mut h, "Text Effects");
    click_pane_button(&mut h, "Shadow Below");
    let format = chart_format(&h, id);
    assert!(format.chart_area.effects.is_default(), "the chart-area shape keeps its own block");
    assert!(
        format.text.get("chart").expect("the chart text role is stored").effects.outer_shadow.is_some(),
        "the preset lands on the selected text role"
    );
}

#[test]
fn choosing_gradient_fill_writes_two_stops_in_one_chart_set() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Gradient Fill");
    let gradient = chart_area_gradient(&h, id).expect("the chart area takes a gradient");
    assert_eq!(gradient.stops.len(), 2, "the default gradient has two stops");
    assert_eq!(gradient.stops[0].pos, 0);
    assert_eq!(gradient.stops[0].color, [255, 255, 255, 255]);
    assert_eq!(gradient.stops[1].pos, 1000);
    assert_eq!(gradient.stops[1].color, [166, 166, 166, 255]);
    assert_eq!(gradient.angle, Some(90.0), "the default gradient is vertical");
    assert_eq!(gradient.path, Some(ChartGradientPath::Linear));
    assert_eq!(chart_set_count(&h), sets + 1, "the choice is one chart.set");
}

#[test]
fn a_gradient_preset_writes_its_two_stops_in_one_chart_set() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "Top Spotlight");
    let gradient = chart_area_gradient(&h, id).expect("the preset stores a gradient");
    assert_eq!(gradient.stops.len(), 2);
    assert_eq!(gradient.stops[0].color, [255, 255, 255, 255]);
    assert_eq!(gradient.stops[1].color, [128, 128, 128, 255]);
    assert_eq!(gradient.angle, Some(270.0), "the spotlight runs top to bottom");
    assert_eq!(chart_set_count(&h), sets + 1, "the preset is one chart.set");
}

#[test]
fn changing_the_gradient_angle_writes_it_in_one_chart_set() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    let sets = chart_set_count(&h);
    h.get_all_by_role_and_label(Role::Button, "+")
        .find(|node| node.rect().left() > 800.0)
        .expect("the angle field has a step button")
        .click_accesskit();
    h.run_steps(2);
    assert_eq!(chart_area_gradient(&h, id).and_then(|gradient| gradient.angle), Some(91.0));
    assert_eq!(chart_set_count(&h), sets + 1, "the step is one chart.set");
}

#[test]
fn switching_back_to_solid_clears_the_gradient() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Solid Fill");
    let format = chart_format(&h, id);
    assert!(format.chart_area.gradient.is_none(), "the gradient is gone");
    assert_eq!(format.chart_area.fill, Some([128, 128, 128, 255]), "a solid colour replaces it");
    assert_eq!(chart_set_count(&h), sets + 1, "the change is one chart.set");
}

#[test]
fn radial_gradient_choices_are_disabled_and_imported_paths_round_trip() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    let radial =
        h.get_all_by_role_and_label(Role::RadioButton, "Radial").find(|node| node.rect().left() > 800.0).expect("the Gradient Fill offers Radial");
    assert!(radial.accesskit_node().is_disabled(), "the unsupported radial choice is disabled");
    let sets = chart_set_count(&h);
    radial.click_accesskit();
    h.run_steps(2);
    let gradient = chart_area_gradient(&h, id).expect("the linear gradient stays");
    assert_eq!(gradient.path, Some(ChartGradientPath::Linear));
    assert_eq!(chart_set_count(&h), sets, "a disabled radial choice sends nothing");

    // An imported radial gradient stays selected and round-trips through stop edits; switching
    // back to Linear is still allowed.
    let mut imported = ChartFormat::default();
    imported.chart_area.gradient = Some(ChartGradient {
        stops: vec![
            ChartGradientStop { pos: 0, color: [255, 0, 0, 255], alpha: None },
            ChartGradientStop { pos: 1000, color: [0, 0, 255, 255], alpha: None },
        ],
        angle: None,
        path: Some(ChartGradientPath::Circle),
    });
    h.state_mut().run_or_alert("chart.set", json!({"chart": id, "format": serde_json::to_value(imported).unwrap()}));
    h.run_steps(2);
    let radial = h
        .get_all_by_role_and_label(Role::RadioButton, "Radial")
        .find(|node| node.rect().left() > 800.0)
        .expect("Radial stays visible for an imported radial gradient");
    assert!(radial.accesskit_node().is_disabled());
    let circle =
        h.get_all_by_role_and_label(Role::RadioButton, "Circle").find(|node| node.rect().left() > 800.0).expect("the imported path radios are shown");
    assert!(circle.accesskit_node().is_disabled());
    click_pane_button(&mut h, "Add Stop");
    let gradient = chart_area_gradient(&h, id).expect("the radial gradient stays");
    assert_eq!(gradient.path, Some(ChartGradientPath::Circle), "editing stops keeps the imported radial path");
    assert_eq!(gradient.angle, None);
    assert_eq!(gradient.stops.len(), 3);

    click_fill_radio(&mut h, "Linear");
    let gradient = chart_area_gradient(&h, id).expect("the gradient stays");
    assert_eq!(gradient.path, Some(ChartGradientPath::Linear));
    assert!(gradient.angle.is_some(), "switching to Linear restores a linear angle");
}

#[test]
fn the_stops_editor_guards_two_to_ten_stops() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    assert!(h.get_by_label("Remove Stop 1").accesskit_node().is_disabled(), "two stops is the minimum, so no stop can be removed");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "Remove Stop 1");
    assert_eq!(chart_set_count(&h), sets, "a disabled remove sends nothing");
    for _ in 0..8 {
        click_pane_button(&mut h, "Add Stop");
    }
    assert_eq!(chart_area_gradient(&h, id).expect("the gradient stays").stops.len(), 10);
    assert!(h.get_by_label("Add Stop").accesskit_node().is_disabled(), "ten stops is the maximum");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "Add Stop");
    assert_eq!(chart_area_gradient(&h, id).expect("the gradient stays").stops.len(), 10);
    assert_eq!(chart_set_count(&h), sets, "a disabled add sends nothing");
    for n in (3..=10).rev() {
        click_pane_button(&mut h, &format!("Remove Stop {n}"));
    }
    assert_eq!(chart_area_gradient(&h, id).expect("the gradient stays").stops.len(), 2);
    assert!(h.get_by_label("Remove Stop 1").accesskit_node().is_disabled(), "removal stops at the second stop");
}

#[test]
fn the_gradient_fill_binds_the_selected_series() {
    let (mut h, id) = open_pane_with("column");
    select_element(&mut h, "Chart Area", "Series 1 — North");
    // A filled series opens its Fill section by default.
    click_fill_radio(&mut h, "Gradient Fill");
    let gradient = chart_format(&h, id).series.get(&0).expect("the series format is stored").gradient.clone();
    let gradient = gradient.expect("the series takes a gradient");
    assert_eq!(gradient.stops.len(), 2);
    assert!(chart_format(&h, id).chart_area.gradient.is_none(), "the chart area keeps its own fill");
}

#[test]
fn text_fill_offers_gradient_on_the_text_role() {
    let (mut h, id) = open_pane();
    h.get_all_by_role_and_label(Role::Button, "Text Options").find(|node| node.rect().left() > 800.0).unwrap().click();
    h.run_steps(2);
    click_fill_radio(&mut h, "Gradient Fill");
    let gradient = chart_format(&h, id).text.get("chart").and_then(|text| text.gradient.clone());
    assert_eq!(gradient.expect("the text role takes a gradient").stops.len(), 2);
}

#[test]
fn choosing_pattern_fill_writes_the_preset_and_colours_in_one_chart_set() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Pattern Fill");
    let pattern = chart_format(&h, id).chart_area.pattern.expect("the chart area takes a pattern");
    assert_eq!(pattern.preset, "pct5", "Pattern Fill starts on Excel's first preset");
    assert_eq!(pattern.foreground, [0, 0, 0, 255], "the default pattern is black on white");
    assert_eq!(pattern.background, [255, 255, 255, 255]);
    assert!(chart_format(&h, id).chart_area.gradient.is_none(), "the gradient is gone");
    assert!(chart_format(&h, id).chart_area.fill.is_none(), "the solid colour is cleared");
    assert_eq!(chart_set_count(&h), sets + 1, "the choice is one chart.set");

    click_pane_button(&mut h, "horz");
    let pattern = chart_format(&h, id).chart_area.pattern.expect("the pattern stays");
    assert_eq!(pattern.preset, "horz", "the swatch writes its preset");
    assert_eq!(pattern.foreground, [0, 0, 0, 255]);
    assert_eq!(pattern.background, [255, 255, 255, 255]);
    assert_eq!(chart_set_count(&h), sets + 2, "the swatch is one chart.set");
}

#[test]
fn pattern_fill_lists_all_54_presets() {
    let (mut h, _) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Pattern Fill");
    for preset in gridcraft_engine::model::PATTERN_PRESETS {
        assert!(h.get_all_by_role_and_label(Role::Button, preset).any(|node| node.rect().left() > 800.0), "the pattern gallery offers {preset}");
    }
}

#[test]
fn changing_the_pattern_foreground_writes_it_in_one_chart_set() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Pattern Fill");
    click_pane_button(&mut h, "horz");
    click_pane_button(&mut h, "Foreground");
    let sets = chart_set_count(&h);
    h.get_by_role_and_label(Role::TextInput, "Foreground HEX").focus();
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in "#112233".chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    // Tab commits the field; Enter would be swallowed by the open colour palette.
    h.key_press(Key::Tab);
    h.run_steps(2);
    let pattern = chart_format(&h, id).chart_area.pattern.expect("the pattern stays");
    assert_eq!(pattern.foreground, [0x11, 0x22, 0x33, 255], "the HEX field writes the foreground");
    assert_eq!(pattern.preset, "horz", "the preset is untouched");
    assert_eq!(chart_set_count(&h), sets + 1, "the colour edit is one chart.set");
}

#[test]
fn switching_back_to_solid_clears_the_pattern() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Pattern Fill");
    click_pane_button(&mut h, "horz");
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Solid Fill");
    let format = chart_format(&h, id);
    assert!(format.chart_area.pattern.is_none(), "the pattern is gone");
    assert_eq!(format.chart_area.fill, Some([128, 128, 128, 255]), "a solid colour replaces it");
    assert_eq!(chart_set_count(&h), sets + 1, "the change is one chart.set");
}

fn png_bytes() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([0x11, 0x22, 0x33, 0xFF]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

/// A pane whose host only offers the browser's asynchronous picture picker.
fn browser_picture_harness(kind: &str) -> (Harness, u32, Arc<Mutex<Vec<Inbox>>>) {
    let requests: Arc<Mutex<Vec<Inbox>>> = Default::default();
    let send = requests.clone();
    let services = Services { pick_picture_async: Some(Box::new(move |inbox| send.lock().unwrap().push(inbox))), ..Default::default() };
    let (h, id) = open_pane_with_services(services, kind);
    (h, id, requests)
}

#[test]
fn the_browser_picture_picker_lands_on_the_original_chart_element() {
    let (mut h, id, requests) = browser_picture_harness("column");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Picture Fill");
    let sets = chart_set_count(&h);
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    assert_eq!(chart_set_count(&h), sets, "the fill waits for the picker result");
    select_element(&mut h, "Chart Area", "Series 1 — North");
    let bytes = png_bytes();
    inbox.lock().unwrap().push(("browser.png".into(), bytes.clone()));
    h.run_steps(3);
    let format = chart_format(&h, id);
    let picture = format.chart_area.picture.expect("the original chart area receives the picture");
    assert_eq!(picture.data.as_slice(), bytes.as_slice());
    assert_eq!(picture.mime, "image/png");
    assert!(format.series.get(&0).and_then(|series| series.picture.as_ref()).is_none(), "the newly selected series is not targeted");
    assert_eq!(chart_set_count(&h), sets + 1, "the arrived picture is one chart.set");
}

#[test]
fn the_browser_picture_picker_rejects_bytes_that_do_not_decode() {
    let (mut h, id, requests) = browser_picture_harness("line");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Picture Fill");
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    let sets = chart_set_count(&h);
    inbox.lock().unwrap().push(("broken.png".into(), b"\x89PNG\r\n\x1a\n".to_vec()));
    h.run_steps(3);
    assert!(chart_area_gradient(&h, id).is_none() && chart_format(&h, id).chart_area.picture.is_none(), "undecodable bytes are not stored");
    assert_eq!(chart_set_count(&h), sets, "a rejected picker result sends no chart.set");
    assert!(h.state().message.is_some(), "the failure is reported to the user");
}

#[test]
fn the_browser_picture_picker_rejects_a_replaced_chart_reusing_the_id() {
    let (mut h, id, requests) = browser_picture_harness("column");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Picture Fill");
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    let sets = chart_set_count(&h);
    h.state_mut().run("object.delete", json!({"kind": "chart", "id": id})).unwrap();
    h.run_steps(2);
    let inserted = h.state_mut().run("insert.chart", json!({"type": "column", "range": "A1:C4"})).unwrap();
    let new_id = inserted["chart"].as_u64().unwrap() as u32;
    assert_eq!(new_id, id, "the replacement reuses the deleted chart's id");
    h.run_steps(2);
    inbox.lock().unwrap().push(("browser.png".into(), png_bytes()));
    h.run_steps(3);
    assert!(chart_format(&h, new_id).chart_area.picture.is_none(), "the replacement chart keeps its own fill");
    assert_eq!(chart_set_count(&h), sets, "a picker result for the replaced chart is rejected");
}

#[test]
fn the_browser_picture_picker_rejects_a_replacement_inserted_by_recommended_charts() {
    let (mut h, id, requests) = browser_picture_harness("column");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Picture Fill");
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    let sets = chart_set_count(&h);
    // No frame runs between the delete and the insert, so the pending pick is still waiting when
    // the replacement arrives.
    h.state_mut().run("object.delete", json!({"kind": "chart", "id": id})).unwrap();
    let inserted = h.state_mut().run("insert.recommendedCharts", json!({"type": "column", "range": "A1:C4", "at": "E3"})).unwrap();
    let new_id = inserted["chart"].as_u64().unwrap() as u32;
    assert_eq!(new_id, id, "the replacement reuses the deleted chart's id");
    h.run_steps(2);
    inbox.lock().unwrap().push(("browser.png".into(), png_bytes()));
    h.run_steps(3);
    assert!(chart_format(&h, new_id).chart_area.picture.is_none(), "the Recommended Charts replacement keeps its own fill");
    assert_eq!(chart_set_count(&h), sets, "a picker result for the replaced chart is rejected");
}

#[test]
fn the_browser_picture_picker_rejects_a_chart_replaced_by_a_macro() {
    let (mut h, id, requests) = browser_picture_harness("column");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Picture Fill");
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    let sets = chart_set_count(&h);
    // One macro command deletes the chart and inserts a replacement that reuses its id, so the
    // pick never sees the chart missing between two frames.
    h.state_mut()
        .run(
            "macro.save",
            json!({"name": "Swap", "steps": [
                {"command": "chart.delete", "params": {"chart": id}},
                {"command": "insert.chart", "params": {"range": "A1:C4", "type": "column", "at": "E3"}},
            ]}),
        )
        .unwrap();
    h.state_mut().run("macro.run", json!({"name": "Swap", "overwrite": true})).unwrap();
    h.run_steps(2);
    let charts = &h.state().session.active().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1, "the macro leaves one chart");
    assert_eq!(charts[0].id, id, "the macro's replacement reuses the deleted chart's id");
    inbox.lock().unwrap().push(("browser.png".into(), png_bytes()));
    h.run_steps(3);
    assert!(chart_format(&h, id).chart_area.picture.is_none(), "the macro's replacement chart keeps its own fill");
    assert_eq!(chart_set_count(&h), sets, "a picker result for the replaced chart is rejected");
}

#[test]
fn the_browser_picture_picker_rejects_a_rebuilt_series() {
    let (mut h, id, requests) = browser_picture_harness("column");
    select_element(&mut h, "Chart Area", "Series 1 — North");
    click_fill_radio(&mut h, "Picture Fill");
    click_pane_button(&mut h, "Choose Image…");
    let inbox = requests.lock().unwrap().pop().expect("the browser picker starts an asynchronous request");
    let sets = chart_set_count(&h);
    // Deleting the picked series and rebuilding the same range recreates a series with the same
    // name and value range at the same index, but it is a different series.
    h.state_mut().run("chart.selectData", json!({"chart": id, "removeSeries": [0]})).unwrap();
    h.state_mut().run("chart.selectData", json!({"chart": id, "range": "A1:C4"})).unwrap();
    h.run_steps(2);
    inbox.lock().unwrap().push(("browser.png".into(), png_bytes()));
    h.run_steps(3);
    assert!(chart_format(&h, id).series.get(&0).and_then(|series| series.picture.as_ref()).is_none(), "the rebuilt series keeps its own fill");
    assert_eq!(chart_set_count(&h), sets, "a picker result for the rebuilt series is rejected");
}

/// A two-pixel PNG on disk and a pane harness whose picture picker returns it.
fn picture_harness(tag: &str, kind: &str) -> (Harness, u32, std::path::PathBuf, Vec<u8>) {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([0x11, 0x22, 0x33, 0xFF]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let bytes = png.into_inner();
    let path = std::env::temp_dir().join(format!("gridcraft-chart-picture-{}-{tag}.png", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let chosen = path.to_string_lossy().to_string();
    let services = Services { pick_picture: Some(Box::new(move || Some(chosen.clone()))), ..Default::default() };
    let (h, id) = open_pane_with_services(services, kind);
    (h, id, path, bytes)
}

/// Chooses Picture Fill and picks the harness's PNG.
fn pick_picture_fill(h: &mut Harness) {
    click_fill_radio(h, "Picture Fill");
    click_pane_button(h, "Choose Image…");
}

#[test]
fn choosing_a_picture_fill_writes_its_bytes_and_mime_in_one_chart_set() {
    let (mut h, id, path, bytes) = picture_harness("bytes", "line");
    open_fill_section(&mut h);
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Picture Fill");
    assert_eq!(chart_set_count(&h), sets, "Picture Fill waits for a file before writing");
    click_pane_button(&mut h, "Choose Image…");
    let format = chart_format(&h, id);
    let picture = format.chart_area.picture.expect("the chart area takes a picture");
    assert_eq!(picture.data.as_slice(), bytes.as_slice(), "the file's bytes are stored");
    assert_eq!(picture.mime, "image/png", "the MIME type comes from the file");
    assert!(format.chart_area.fill.is_none(), "the solid colour is cleared");
    assert!(format.chart_area.gradient.is_none(), "no gradient remains");
    assert!(format.chart_area.pattern.is_none(), "no pattern remains");
    assert_eq!(chart_set_count(&h), sets + 1, "the file choice is one chart.set");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn picture_transparency_writes_the_alpha_in_one_chart_set() {
    let (mut h, id, path, _) = picture_harness("alpha", "line");
    open_fill_section(&mut h);
    pick_picture_fill(&mut h);
    let sets = chart_set_count(&h);
    retype_focused(&mut h, "Transparency (%)", "40");
    let picture = chart_format(&h, id).chart_area.picture.expect("the picture stays");
    assert_eq!(picture.alpha, Some(60), "40% transparency is 60% opacity");
    assert_eq!(chart_set_count(&h), sets + 1, "the transparency is one chart.set");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn picture_tiling_toggles_the_tile_in_one_chart_set() {
    let (mut h, id, path, _) = picture_harness("tile", "line");
    open_fill_section(&mut h);
    pick_picture_fill(&mut h);
    let sets = chart_set_count(&h);
    h.get_by_label("Tile Picture").click_accesskit();
    h.run_steps(2);
    let picture = chart_format(&h, id).chart_area.picture.expect("the picture stays");
    let tile = picture.tile.expect("Tile Picture stores a tile");
    assert_eq!(tile.scale_x, Some(100.0), "tiling starts at full scale");
    assert_eq!(tile.align.as_deref(), Some("tl"), "tiling starts at the top-left alignment");
    assert_eq!(chart_set_count(&h), sets + 1, "the toggle is one chart.set");
    retype_focused(&mut h, "Offset X (pt)", "50");
    let tile = chart_format(&h, id).chart_area.picture.expect("the picture stays").tile.expect("the tile stays");
    assert_eq!(tile.offset_x, Some(50.0), "the tile offset is entered in points");
    h.get_by_label("Tile Picture").click_accesskit();
    h.run_steps(2);
    assert!(chart_format(&h, id).chart_area.picture.expect("the picture stays").tile.is_none(), "clearing the toggle drops the tiling");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn switching_to_solid_clears_the_picture_fill() {
    let (mut h, id, path, _) = picture_harness("solid", "line");
    open_fill_section(&mut h);
    pick_picture_fill(&mut h);
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Solid Fill");
    let format = chart_format(&h, id);
    assert!(format.chart_area.picture.is_none(), "the picture is gone");
    assert_eq!(format.chart_area.fill, Some([128, 128, 128, 255]), "a solid colour replaces it");
    assert_eq!(chart_set_count(&h), sets + 1, "the change is one chart.set");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_picture_fill_binds_the_selected_series() {
    let (mut h, id, path, bytes) = picture_harness("series", "column");
    select_element(&mut h, "Chart Area", "Series 1 — North");
    pick_picture_fill(&mut h);
    let format = chart_format(&h, id);
    let picture = format.series.get(&0).and_then(|series| series.picture.clone()).expect("the series takes a picture");
    assert_eq!(picture.data.as_slice(), bytes.as_slice());
    assert!(format.chart_area.picture.is_none(), "the chart area keeps its own fill");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_picture_fill_binds_the_text_role() {
    let (mut h, id, path, _) = picture_harness("text", "line");
    h.get_all_by_role_and_label(Role::Button, "Text Options").find(|node| node.rect().left() > 800.0).unwrap().click();
    h.run_steps(2);
    pick_picture_fill(&mut h);
    assert!(chart_format(&h, id).text.get("chart").and_then(|text| text.picture.clone()).is_some(), "the text role takes a picture");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn arrow_key_chart_selection_updates_a_focusable_accessible_chart_surface() {
    let (session, id) = chart_session("line");
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    let surface = h.get_by_role_and_label(Role::Image, "Chart: Chart Area");
    assert!(!surface.is_focused());
    h.key_press(Key::ArrowRight);
    h.run_steps(2);
    let surface = h.get_by_role_and_label(Role::Image, "Chart: Plot Area");
    assert!(surface.is_focused(), "arrow-key selection moves focus to the chart surface when the pane is closed");
}

/// Clicks a text field, replaces its text and presses Enter.
fn retype_focused(h: &mut Harness, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
}

/// Clicks a text field, replaces its text and presses Enter.
fn retype(h: &mut Harness, field: egui::Rect, text: &str) {
    let pos = field.center();
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.run_steps(1);
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
}

#[test]
fn legend_fill_and_border_bind_the_legend_surface() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Legend");
    click_pane_button(&mut h, "Fill & Line");
    open_fill_section(&mut h);
    let sets = chart_set_count(&h);
    click_fill_radio(&mut h, "Solid Fill");
    let format = chart_format(&h, id);
    assert_eq!(format.legend.fill, Some([128, 128, 128, 255]), "the legend takes the solid fill");
    assert!(format.chart_area.is_default(), "the chart area keeps its own fill");
    assert_eq!(chart_set_count(&h), sets + 1, "the fill choice is one chart.set");

    click_fill_radio(&mut h, "Gradient Fill");
    assert!(chart_format(&h, id).legend.gradient.is_some(), "the legend takes a gradient");
    assert!(chart_format(&h, id).chart_area.gradient.is_none(), "the chart area keeps its own gradient");
}

#[test]
fn axis_display_units_write_the_divisor_and_the_label() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Vertical Axis");
    let label = h.query_by_label("Display Units").expect("the axis page names Display Units").rect();
    let combo = h
        .get_all_by_role(Role::ComboBox)
        .find(|node| {
            node.rect().left() > 800.0 && node.value().as_deref() == Some("None") && (node.rect().center().y - label.center().y).abs() < 12.0
        })
        .expect("the axis page offers a display-units selector");
    combo.click_accesskit();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, "Thousands")
        .find(|node| node.rect().left() > 800.0)
        .expect("the display-units list offers Thousands")
        .click_accesskit();
    h.run_steps(3);
    let sets = chart_set_count(&h);
    assert_eq!(chart_format(&h, id).y_axis.display_unit, Some(1000.0), "Thousands divides the labels by 1000");
    assert!(!chart_format(&h, id).y_axis.display_unit_label, "the label stays off until checked");
    assert_eq!(sets, 1, "choosing units is one chart.set");

    h.get_by_role_and_label(Role::CheckBox, "Show display unit label").click();
    h.run_steps(2);
    assert!(chart_format(&h, id).y_axis.display_unit_label, "the checkbox writes the label flag");
    assert_eq!(chart_set_count(&h), sets + 1, "the checkbox is one chart.set");
}

#[test]
fn data_label_options_write_contents_separator_and_number_format() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    let sets = chart_set_count(&h);
    h.get_by_role_and_label(Role::CheckBox, "Series name").click();
    h.run_steps(2);
    let options = chart_format(&h, id).data_label_options.expect("the label options are stored");
    assert!(options.show_series_name, "the content checkbox writes the series-name flag");
    assert!(options.show_value, "the default value stays on");
    assert_eq!(chart_set_count(&h), sets + 1, "the checkbox is one chart.set");

    h.get_by_role_and_label(Role::CheckBox, "Legend key").click();
    h.run_steps(2);
    assert!(chart_format(&h, id).data_label_options.expect("the options stay").show_legend_key);

    let separator = h.get_by_role_and_label(Role::TextInput, "Separator").rect();
    retype(&mut h, separator, " / ");
    assert_eq!(
        chart_format(&h, id).data_label_options.expect("the options stay").separator.as_deref(),
        Some(" / "),
        "the separator field writes its text"
    );

    retype_focused(&mut h, "Number Format", "0.0%");
    assert_eq!(
        chart_format(&h, id).data_label_options.expect("the options stay").number_format.as_deref(),
        Some("0.0%"),
        "the number-format field writes its code"
    );
}

#[test]
fn unsupported_data_label_positions_are_disabled() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("Automatic"))
        .expect("the label page offers a Position selector")
        .click_accesskit();
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, "Inside Base").accesskit_node().is_disabled(), "a line chart cannot place labels inside a base");
    assert!(!h.get_by_role_and_label(Role::Button, "Above").accesskit_node().is_disabled(), "Above is a line-chart position");
    h.get_by_role_and_label(Role::Button, "Above").click_accesskit();
    h.run_steps(3);
    assert_eq!(
        chart_format(&h, id).data_label_options.expect("the options are stored").position.as_deref(),
        Some("above"),
        "a supported position writes its DrawingML value"
    );
}

#[test]
fn browsing_the_legend_and_label_pages_writes_nothing() {
    let (mut h, id) = open_pane();
    assert!(chart_format(&h, id).is_default(), "an inserted chart starts with default formatting");
    select_element(&mut h, "Chart Area", "Legend");
    click_pane_button(&mut h, "Fill & Line");
    open_fill_section(&mut h);
    assert_eq!(chart_set_count(&h), 0, "browsing the legend pages sends no chart.set");
    assert!(chart_format(&h, id).is_default(), "opening the legend pages leaves every option unset");

    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    assert_eq!(chart_set_count(&h), 0, "browsing the label page sends no chart.set");
    assert!(chart_format(&h, id).is_default(), "opening the label page leaves every option unset");
    assert!(chart_format(&h, id).data_label_options.is_none(), "no label options are stored until edited");
}

#[test]
fn data_labels_page_offers_a_point_selector() {
    let (mut h, _) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    assert!(h.query_by_label("Point").is_some(), "the label page names the point selector");
    pick_point(&mut h, "Point 2");
    assert!(
        h.get_all_by_role(Role::ComboBox).any(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("Point 2")),
        "the selector shows the chosen point"
    );
}

#[test]
fn selecting_a_data_label_point_sets_show_value_and_position() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    pick_point(&mut h, "Point 2");
    let sets = chart_set_count(&h);

    h.get_by_role_and_label(Role::CheckBox, "Value").click_accesskit();
    h.run_steps(2);
    let options = chart_format(&h, id).data_label_options.expect("the point override is stored");
    let point = options.points.get(&1).expect("point 2 has its own label options");
    assert_eq!(point.show_value, Some(false), "unchecking Value overrides the inherited on");
    assert_eq!(chart_set_count(&h), sets + 1, "the checkbox is one chart.set");

    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("Automatic"))
        .expect("the point page offers a Position selector")
        .click_accesskit();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, "Above")
        .find(|node| node.rect().left() > 800.0)
        .expect("the position list offers Above")
        .click_accesskit();
    h.run_steps(3);
    let options = chart_format(&h, id).data_label_options.expect("the point override stays");
    let point = options.points.get(&1).expect("point 2 keeps its label options");
    assert_eq!(point.position.as_deref(), Some("above"), "the point's position is written");
    assert_eq!(chart_set_count(&h), sets + 2, "the position is one chart.set");
}

#[test]
fn deleting_a_data_label_point_writes_delete_true() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    pick_point(&mut h, "Point 2");
    let sets = chart_set_count(&h);
    h.get_by_role_and_label(Role::CheckBox, "Delete label").click_accesskit();
    h.run_steps(2);
    let options = chart_format(&h, id).data_label_options.expect("the point override is stored");
    assert_eq!(options.points.get(&1).expect("point 2 has its own label options").delete, Some(true), "Delete label writes the delete flag");
    assert_eq!(chart_set_count(&h), sets + 1, "deleting is one chart.set");
}

#[test]
fn clearing_a_data_label_point_removes_its_override() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    pick_point(&mut h, "Point 2");
    h.get_by_role_and_label(Role::CheckBox, "Value").click_accesskit();
    h.run_steps(2);
    assert!(
        chart_format(&h, id).data_label_options.expect("the override is stored").points.contains_key(&1),
        "editing the point stores its override"
    );
    let sets = chart_set_count(&h);
    h.get_all_by_role_and_label(Role::Button, "Clear point label")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point page offers Clear point label")
        .click_accesskit();
    h.run_steps(2);
    let options = chart_format(&h, id).data_label_options.expect("the options remain");
    assert!(!options.points.contains_key(&1), "the point override is gone");
    assert_eq!(chart_set_count(&h), sets + 1, "clearing is one chart.set");
}

#[test]
fn committing_a_point_number_format_unlinks_it_from_the_source() {
    let (mut session, id) = chart_session("line");
    session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {
                "data_label_options": {"number_format": "0.0", "points": {"1": {"number_format_linked": true}}}
            }}),
        )
        .unwrap();
    let mut h = crate::support::harness(session, 4);
    open_pane_on(&mut h, id);
    select_element(&mut h, "Chart Area", "Data Labels");
    pick_point(&mut h, "Point 2");
    retype_focused(&mut h, "Number Format", "0.00");
    let point = chart_format(&h, id).data_label_options.expect("the point options stay").points.get(&1).cloned().expect("point 2 keeps its override");
    assert_eq!(point.number_format.as_deref(), Some("0.00"), "the explicit code is written");
    assert!(!point.number_format_linked, "committing an explicit format clears source linkage");
}

#[test]
fn point_label_edits_and_clears_remove_series_local_overrides() {
    let (mut session, id) = chart_session("line");
    session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {
                "data_label_options": {"show_value": true},
                "series": {
                    "0": {"label_points": {"1": {"show_value": false, "position": "above"}}},
                    "1": {"label_points": {"1": {"position": "above"}}}
                }
            }}),
        )
        .unwrap();
    let mut h = crate::support::harness(session, 4);
    open_pane_on(&mut h, id);
    select_element(&mut h, "Chart Area", "Data Labels");
    pick_point(&mut h, "Point 2");
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.rect().left() > 800.0 && node.value().as_deref() == Some("Automatic"))
        .expect("the point page offers a Position selector")
        .click_accesskit();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, "Above")
        .find(|node| node.rect().left() > 800.0)
        .expect("the position list offers Above")
        .click_accesskit();
    h.run_steps(3);
    let format = chart_format(&h, id);
    let options = format.data_label_options.expect("the point options stay");
    assert_eq!(options.points[&1].position.as_deref(), Some("above"), "the edited position is written");
    let series0 = format.series.get(&0).expect("series 0 keeps its untouched show flag");
    assert_eq!(series0.label_points[&1].position, None, "the edited position clears the stale series-local position");
    assert_eq!(series0.label_points[&1].show_value, Some(false), "untouched series-local fields stay isolated");
    assert!(!format.series.contains_key(&1), "a series override emptied by the edit disappears");

    let sets = chart_set_count(&h);
    h.get_all_by_role_and_label(Role::Button, "Clear point label")
        .find(|node| node.rect().left() > 800.0)
        .expect("the point page offers Clear point label")
        .click_accesskit();
    h.run_steps(2);
    let format = chart_format(&h, id);
    assert!(!format.data_label_options.expect("the options remain").points.contains_key(&1), "the chart-wide point override is gone");
    assert!(format.series.get(&0).is_none_or(|style| !style.label_points.contains_key(&1)), "clear drops the series-local override too");
    assert_eq!(chart_set_count(&h), sets + 1, "clearing is one chart.set");
}

#[test]
fn all_keeps_the_chart_wide_label_controls() {
    let (mut h, id) = open_pane();
    select_element(&mut h, "Chart Area", "Data Labels");
    let sets = chart_set_count(&h);
    assert!(chart_format(&h, id).data_label_options.is_none(), "no options are stored on browsing");
    h.get_by_role_and_label(Role::CheckBox, "Series name").click_accesskit();
    h.run_steps(2);
    let options = chart_format(&h, id).data_label_options.expect("the chart-wide options are stored");
    assert!(options.show_series_name, "All edits the chart's label options");
    assert!(options.points.is_empty(), "All writes no point override");
    assert_eq!(chart_set_count(&h), sets + 1, "the edit is one chart.set");
}
#[test]
fn picture_fill_keeps_the_gradient_until_the_file_is_loaded() {
    let (mut h, id, path, _) = picture_harness("seeded", "line");
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    assert!(chart_area_gradient(&h, id).is_some(), "the fixture starts with a real gradient");
    let sets = chart_set_count(&h);

    click_fill_radio(&mut h, "Picture Fill");
    assert!(chart_area_gradient(&h, id).is_some(), "the gradient stays while the picker is pending");
    assert_eq!(chart_set_count(&h), sets, "pending does not send a chart.set");

    click_pane_button(&mut h, "Choose Image…");
    let format = chart_format(&h, id);
    assert!(format.chart_area.gradient.is_none(), "a loaded picture replaces the gradient");
    assert!(format.chart_area.picture.is_some());
    assert_eq!(chart_set_count(&h), sets + 1, "the successful load is one chart.set");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn partial_stop_transparency_is_stored_once() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    h.state_mut()
        .session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {"chart_area": {"gradient": {"stops": [
                {"pos": 0, "color": [255, 0, 0, 128]},
                {"pos": 1000, "color": [0, 0, 255, 255]}
            ], "angle": 90.0}}}}),
        )
        .unwrap();
    h.run_steps(2);
    let field = h
        .get_all_by_role_and_label(Role::TextInput, "Transparency (%)")
        .find(|node| node.value().as_deref() == Some("50"))
        .expect("the stop's transparency reflects its colour alpha");
    let rect = field.rect();
    h.get_all_by_role_and_label(Role::TextInput, "Transparency (%)").find(|node| node.rect() == rect).unwrap().focus();
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in "40".chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
    let gradient = chart_area_gradient(&h, id).expect("the gradient stays");
    assert_eq!(gradient.stops[0].alpha, Some(60), "40% transparency is 60% opacity stored as the percentage");
    assert_eq!(gradient.stops[0].color[3], 255, "the colour channel stays opaque so opacity is not applied twice");
}

#[test]
fn stop_transparency_reads_the_color_alpha_and_normalizes_both_fields() {
    let (mut h, id) = open_pane();
    open_fill_section(&mut h);
    click_fill_radio(&mut h, "Gradient Fill");
    h.state_mut()
        .session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {"chart_area": {"gradient": {"stops": [
                    {"pos": 0, "color": [255, 0, 0, 128]},
                    {"pos": 1000, "color": [0, 0, 255, 255]}
                ], "angle": 90.0}}}}),
        )
        .unwrap();
    h.run_steps(2);
    let field = h
        .get_all_by_role_and_label(Role::TextInput, "Transparency (%)")
        .find(|node| node.value().as_deref() == Some("50"))
        .expect("the stop's transparency reflects its colour alpha");
    let rect = field.rect();
    h.get_all_by_role_and_label(Role::TextInput, "Transparency (%)").find(|node| node.rect() == rect).unwrap().focus();
    h.run_steps(1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in "0".chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
    let gradient = chart_area_gradient(&h, id).expect("the gradient stays");
    assert_eq!(gradient.stops[0].color, [255, 0, 0, 255], "the colour alpha is normalized");
    assert_eq!(gradient.stops[0].alpha, None, "the explicit alpha agrees");
}
