//! The Format Chart Area pane's chart type and gridline controls.

use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT, Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::model::ChartKind;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A two-series chart made with `insert.chart`'s `type` `t` and `subtype` `sub`, with Format Chart Area open on its Chart Type section.
fn open_chart_type(t: &str, sub: &str) -> (Harness, u32) {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": t, "subtype": sub, "at": "E3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(2);
    h.get_by_role_and_label(Role::DisclosureTriangle, "Chart Type").click();
    h.run_steps(2);
    (h, id)
}

fn kind(h: &Harness, id: u32) -> ChartKind {
    h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().kind
}

/// Whether the pane's `label` button is drawn as the chart's current type. The pane sits on the
/// right, past the Chart Type header's left edge; the ribbon's buttons are elsewhere.
fn marked(h: &Harness, label: &str) -> bool {
    let left = h.get_by_role_and_label(Role::DisclosureTriangle, "Chart Type").rect().left();
    let button = h.get_all_by_role_and_label(Role::Button, label).find(|n| n.rect().left() >= left - 1.0).unwrap();
    button.accesskit_node().toggled() == Some(Toggled::True)
}

fn click(h: &mut Harness, label: &str) {
    let left = h.get_by_role_and_label(Role::DisclosureTriangle, "Chart Type").rect().left();
    h.get_all_by_role_and_label(Role::Button, label).find(|n| n.rect().left() >= left - 1.0).unwrap().click();
    h.run_steps(2);
}

#[test]
fn chart_type_offers_the_stacked_and_hundred_percent_stacked_types() {
    let (mut h, id) = open_chart_type("column", "");
    for (label, want) in [
        ("Stacked Column", ChartKind::ColumnStacked),
        ("100% Stacked Column", ChartKind::ColumnStacked100),
        ("Stacked Bar", ChartKind::BarStacked),
        ("100% Stacked Bar", ChartKind::BarStacked100),
        ("Stacked Line", ChartKind::LineStacked),
        ("Stacked Area", ChartKind::AreaStacked),
        ("100% Stacked Area", ChartKind::AreaStacked100),
        ("Column", ChartKind::ColumnClustered),
    ] {
        click(&mut h, label);
        assert_eq!(kind(&h, id), want, "{label} changes the chart's type");
    }
}

#[test]
fn chart_type_marks_the_chart_s_current_type() {
    for (t, sub, label) in
        [("bar", "stacked100", "100% Stacked Bar"), ("area", "stacked", "Stacked Area"), ("column", "", "Column"), ("line", "markers", "Line")]
    {
        let (h, _) = open_chart_type(t, sub);
        for other in [
            "Column",
            "Stacked Column",
            "100% Stacked Column",
            "Bar",
            "Stacked Bar",
            "100% Stacked Bar",
            "Line",
            "Stacked Line",
            "Area",
            "Stacked Area",
            "100% Stacked Area",
            "Pie",
            "Doughnut",
            "Scatter",
            "Radar",
        ] {
            assert_eq!(marked(&h, other), other == label, "{other} on a {t} {sub} chart");
        }
    }
}

#[test]
fn chart_type_offers_and_marks_the_hundred_percent_stacked_line_types() {
    let (mut h, id) = open_chart_type("line", "stacked100Markers");
    assert!(marked(&h, "100% Stacked Line with Markers"));
    assert!(!marked(&h, "100% Stacked Line"));
    click(&mut h, "100% Stacked Line");
    assert_eq!(kind(&h, id), ChartKind::LineStacked100);
    click(&mut h, "100% Stacked Line with Markers");
    assert_eq!(kind(&h, id), ChartKind::LineStacked100Markers);
}

#[test]
fn minor_gridline_controls_restore_each_axis_with_keyboard() {
    let (mut h, id) = open_chart_type("column", "");
    h.get_by_role_and_label(Role::DisclosureTriangle, "Chart Type").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::DisclosureTriangle, "Elements").click();
    h.run_steps(2);
    h.state_mut().session.execute("chart.set", json!({"chart": id, "minorGridlines": true, "minorCategoryGridlines": true})).unwrap();
    h.run_steps(2);
    let gridlines = |h: &Harness| {
        let c = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap();
        (c.gridlines, c.minor_gridlines, c.minor_category_gridlines)
    };

    h.get_by_role_and_label(Role::CheckBox, "Gridlines").click();
    h.run_steps(2);
    assert_eq!(gridlines(&h), (false, false, false));
    h.get_by_role_and_label(Role::CheckBox, "Gridlines").click();
    h.run_steps(2);
    assert_eq!(gridlines(&h), (true, false, false));

    h.get_by_role_and_label(Role::CheckBox, "Minor Value Gridlines").focus();
    h.run_steps(2);
    for (label, expected) in [("Minor Value Gridlines", (true, true, false)), ("Minor Category Gridlines", (true, true, true))] {
        assert!(h.get_by_role_and_label(Role::CheckBox, label).is_focused());
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert_eq!(gridlines(&h), expected);
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::True));
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
    }
    assert!(!h.get_by_role_and_label(Role::CheckBox, "Minor Category Gridlines").is_focused());
}
