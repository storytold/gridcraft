use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, control};
use serde_json::{Value as Json, json};

#[test]
fn insert_slicer_from_the_menu_asks_for_the_fields() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", 3], ["West", 5]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "name": "Sales"})).unwrap();
    s.execute("selection.set", json!({"cell": "A2"})).unwrap();
    let mut app = SheetApp::new(s, Default::default());
    let ctx = egui::Context::default();

    app.run_or_alert("insert.slicer", json!({}));
    assert_eq!(app.dialog.as_ref().map(|d| d.name.as_str()), Some("insertSlicer"));
    assert!(app.session.doc().unwrap().wb.active().unwrap().slicers.is_empty());

    control::handle(&mut app, &ctx, "ui.dialog.set", &json!({"field": "fields", "value": ["Qty"]}));
    control::handle(&mut app, &ctx, "ui.dialog.confirm", &Json::Null);
    let columns: Vec<_> = app.session.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.column.clone()).collect();
    assert_eq!(columns, ["Qty"]);
    assert!(app.selected_object.is_some(), "the new slicer is selected, which shows its tab");
}

#[test]
fn the_slicer_tab_steps_sizes_and_aligns_the_inserted_slicers() {
    use egui_kittest::kittest::Queryable;

    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", 3], ["West", 5]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "name": "Sales"})).unwrap();
    s.execute("selection.set", json!({"cell": "A2"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1500.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(2);
    h.state_mut().run_or_alert("insert.slicer", json!({"fields": ["Region", "Qty"]}));
    h.state_mut().ui.ribbon_tab = "Slicer".into();
    h.run_steps(3);
    let slicers = |h: &egui_kittest::Harness<'_, SheetApp>| h.state().session.active().unwrap().wb.active().unwrap().slicers.clone();

    h.get_by_label("Increase Columns").click();
    h.run_steps(3);
    assert!(slicers(&h).iter().all(|x| x.columns == 2), "both inserted slicers are selected");

    let width = slicers(&h)[0].anchor.width;
    h.get_by_label("Increase Button Width").click();
    h.run_steps(3);
    assert!(slicers(&h).iter().all(|x| x.anchor.width > width));

    h.get_by_label("Align").click();
    h.run_steps(3);
    h.get_by_label("Align Left").click();
    h.run_steps(3);
    let sh = h.state().session.active().unwrap().wb.active().unwrap().clone();
    let lefts: Vec<f64> = sh.slicers.iter().map(|x| sh.col_left(x.anchor.cell.col) + f64::from(x.anchor.dx)).collect();
    assert!((lefts[0] - lefts[1]).abs() < 0.5, "{lefts:?}");
}
