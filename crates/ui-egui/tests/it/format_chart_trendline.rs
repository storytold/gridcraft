//! The Format Chart Area pane's Trendline section adds trendlines to a series and removes them.

use egui::accesskit::Role;
use egui::{Event, Key};
use egui_kittest::kittest::{NodeT, Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::model::{Trendline, TrendlineKind};
use gridcraft_ui_egui::i18n::Language;
use serde_json::json;

use crate::common::Harness;

/// Opens a new workbook holding a two-series chart and returns the chart's id.
fn new_workbook_with_chart(session: &mut Session, t: &str, sub: &str) -> u32 {
    session.new_workbook();
    let rows = json!([["Month", "North", "South"], ["Jan", 10, 30], ["Feb", 14, 27], ["Mar", 21, 25], ["Apr", 24, 19]]);
    session.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    session.execute("selection.set", json!({"range": "A1:C5"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": t, "subtype": sub, "at": "E3"})).unwrap();
    chart["chart"].as_u64().unwrap() as u32
}

/// A two-series chart made with `insert.chart`'s `type` `t` and `subtype` `sub`, with Format Chart Area open.
fn open_pane(t: &str, sub: &str) -> Harness {
    let mut session = Session::new();
    let chart = new_workbook_with_chart(&mut session, t, sub);
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(chart));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(2);
    let series = h.state().session.active().unwrap().wb.active().unwrap().charts[0].series.len();
    assert_eq!(series, 2, "North and South, with the months as categories");
    h
}

/// [`open_pane`] with the Trendline section expanded.
fn open_trendline(t: &str) -> Harness {
    let mut h = open_pane(t, "");
    click(&mut h, Role::DisclosureTriangle, "Trendline");
    h
}

fn click(h: &mut Harness, role: Role, label: &str) {
    h.get_by_role_and_label(role, label).click();
    h.run_steps(3);
}

fn pick(h: &mut Harness, list: &str, option: &str) {
    click(h, Role::ComboBox, list);
    click(h, Role::ListBoxOption, option);
}

fn type_number(h: &mut Harness, label: &str, value: &str) {
    click(h, Role::SpinButton, label);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    h.input_mut().events.push(Event::Text(value.into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
}

fn trendlines(h: &Harness, series: usize) -> Vec<Trendline> {
    h.state().session.active().unwrap().wb.active().unwrap().charts[0].series[series].trendlines.clone()
}

#[test]
fn a_trendline_is_added_with_its_forecast_equation_and_r_squared() {
    let mut h = open_trendline("scatter");
    type_number(&mut h, "Forecast forward", "2");
    type_number(&mut h, "Forecast backward", "0.5");
    click(&mut h, Role::CheckBox, "Show equation");
    click(&mut h, Role::CheckBox, "Show R²");
    assert!(trendlines(&h, 0).is_empty(), "nothing is added before the button is pressed");
    click(&mut h, Role::Button, "Add Trendline");
    let want = Trendline { forward: 2.0, backward: 0.5, display_equation: true, display_r_squared: true, ..Trendline::default() };
    assert_eq!(trendlines(&h, 0), [want]);
    assert!(trendlines(&h, 1).is_empty(), "the other series is left alone");
}

#[test]
fn every_type_can_be_added() {
    let mut h = open_trendline("scatter");
    for (label, kind) in [
        ("Exponential", TrendlineKind::Exponential),
        ("Logarithmic", TrendlineKind::Logarithmic),
        ("Power", TrendlineKind::Power),
        ("Polynomial", TrendlineKind::Polynomial(2)),
        ("Moving Average", TrendlineKind::MovingAverage(2)),
        ("Linear", TrendlineKind::Linear),
    ] {
        pick(&mut h, "Trendline type", label);
        click(&mut h, Role::Button, "Add Trendline");
        assert_eq!(trendlines(&h, 0).last().map(|t| t.kind), Some(kind), "{label}");
    }
}

#[test]
fn a_polynomial_takes_its_order() {
    let mut h = open_trendline("scatter");
    assert!(h.query_by_role_and_label(Role::SpinButton, "Polynomial order").is_none(), "a straight line has no order");
    pick(&mut h, "Trendline type", "Polynomial");
    type_number(&mut h, "Polynomial order", "3");
    click(&mut h, Role::Button, "Add Trendline");
    assert_eq!(trendlines(&h, 0)[0].kind, TrendlineKind::Polynomial(3));
}

#[test]
fn a_forecast_takes_the_interface_language_s_decimal_separator() {
    let mut h = open_pane("scatter", "");
    h.state_mut().run("app.language.set", json!({"language": "de"})).unwrap();
    h.run_steps(2);
    let de = |label| Language::De.tr(label);
    click(&mut h, Role::DisclosureTriangle, de("Trendline"));
    type_number(&mut h, de("Forecast forward"), "1,5");
    assert_eq!(h.get_by_role_and_label(Role::SpinButton, de("Forecast forward")).value().as_deref(), Some("1,5"));
    click(&mut h, Role::Button, de("Add Trendline"));
    assert_eq!(trendlines(&h, 0)[0].forward, 1.5);
    type_number(&mut h, de("Forecast forward"), "2.5");
    click(&mut h, Role::Button, de("Add Trendline"));
    assert_eq!(trendlines(&h, 0)[1].forward, 2.5, "a point is read as well");
}

/// A moving average has no curve to extend and no equation, so choices made for another type are
/// neither shown nor stored with it.
#[test]
fn a_moving_average_takes_only_its_period() {
    let mut h = open_trendline("scatter");
    type_number(&mut h, "Forecast forward", "2");
    click(&mut h, Role::CheckBox, "Show equation");
    pick(&mut h, "Trendline type", "Moving Average");
    assert!(h.query_by_role_and_label(Role::SpinButton, "Forecast forward").is_none());
    assert!(h.query_by_role_and_label(Role::CheckBox, "Show equation").is_none());
    type_number(&mut h, "Moving average period", "3");
    click(&mut h, Role::Button, "Add Trendline");
    assert_eq!(trendlines(&h, 0), [Trendline { kind: TrendlineKind::MovingAverage(3), ..Trendline::default() }]);
}

#[test]
fn the_same_trendline_is_not_added_twice() {
    let mut h = open_trendline("column");
    click(&mut h, Role::Button, "Add Trendline");
    assert!(h.get_by_role_and_label(Role::Button, "Add Trendline").accesskit_node().is_disabled());
    click(&mut h, Role::Button, "Add Trendline");
    assert_eq!(trendlines(&h, 0).len(), 1);
    click(&mut h, Role::CheckBox, "Show equation");
    assert!(!h.get_by_role_and_label(Role::Button, "Add Trendline").accesskit_node().is_disabled(), "a different one can be added");
}

/// Chart ids start over in every workbook.
#[test]
fn choices_stay_with_their_workbook() {
    let mut h = open_trendline("scatter");
    let first = h.state().session.active().unwrap().wb.active().unwrap().charts[0].id;
    type_number(&mut h, "Forecast forward", "2");
    let second = new_workbook_with_chart(&mut h.state_mut().session, "scatter", "");
    assert_eq!(first, second, "the two charts share an id");
    h.run_steps(2);
    h.state_mut().select_object_id(Some(second));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::SpinButton, "Forecast forward").value().as_deref(), Some("0"));
}

#[test]
fn removing_trendlines_clears_the_chosen_series_only() {
    let mut h = open_trendline("line");
    assert!(h.get_by_role_and_label(Role::Button, "Remove Trendlines").accesskit_node().is_disabled(), "there is nothing to remove yet");
    click(&mut h, Role::Button, "Add Trendline");
    pick(&mut h, "Trendline series", "South");
    click(&mut h, Role::Button, "Add Trendline");
    assert_eq!((trendlines(&h, 0).len(), trendlines(&h, 1).len()), (1, 1));
    click(&mut h, Role::Button, "Remove Trendlines");
    assert_eq!((trendlines(&h, 0).len(), trendlines(&h, 1).len()), (1, 0));
}

#[test]
fn the_section_is_offered_only_where_a_trendline_can_be_drawn() {
    for (t, sub, offered) in [
        ("column", "", true),
        ("bar", "", true),
        ("area", "", true),
        ("column", "stacked", false),
        ("line", "stacked", false),
        ("area", "stacked100", false),
        ("pie", "", false),
        ("radar", "", false),
    ] {
        let h = open_pane(t, sub);
        assert_eq!(h.query_by_role_and_label(Role::DisclosureTriangle, "Trendline").is_some(), offered, "{t} {sub}");
    }
}
