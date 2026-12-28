use super::*;

#[test]
fn used_fonts_include_the_data_label_formatting_blocks() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1","input":"1"})).unwrap();
    let id = session.execute("insert.chart", json!({"range":"A1","type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    session
        .execute(
            "chart.set",
            json!({"chart": id, "format": {
                "data_label_options": {"text": {"name": "Label Block Font"}, "points": {"0": {"text": {"name": "Label Point Font"}}}},
                "series": {"0": {"data_labels": {"text": {"name": "Series Label Font"}, "points": {"1": {"text": {"name": "Series Point Font"}}}}}}
            }}),
        )
        .unwrap();
    let app = SheetApp::new(session, Default::default());
    let fonts = app.used_fonts();
    for family in ["Label Block Font", "Label Point Font", "Series Label Font", "Series Point Font"] {
        assert!(fonts.contains(&family.to_string()), "{family} is missing from {fonts:?}");
    }
}

#[test]
fn chart_axis_title_font_steps_from_the_displayed_default_without_changing_cells() {
    for element in [chartview::ChartElement::XAxisTitle, chartview::ChartElement::YAxisTitle] {
        for (command, expected) in [("home.increaseFontSize", 11.0), ("home.decreaseFontSize", 9.0)] {
            let mut session = Session::new();
            session.new_workbook();
            session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
            let id = session.execute("insert.chart", json!({"range":"A1", "type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
            let mut app = SheetApp::new(session, Default::default());
            let ctx = egui::Context::default();
            chartview::select_element(&ctx, id, element);
            app.chart_context = Some(ctx);
            app.select_object_id(Some(id));
            let before = serde_json::to_value(&app.session.doc().unwrap().wb.active().unwrap().cells).unwrap();
            assert_eq!(app.selected_chart_font().unwrap().size, Some(10.0));
            app.run(command, json!({})).unwrap();
            assert_eq!(app.selected_chart_font().unwrap().size, Some(expected));
            assert_eq!(serde_json::to_value(&app.session.doc().unwrap().wb.active().unwrap().cells).unwrap(), before);
        }
    }
}

#[test]
fn chart_home_font_targets_text_without_touching_source_cells_and_supports_undo() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1","input":"1"})).unwrap();
    let result = session.execute("insert.chart", json!({"range":"A1","type":"column","title":"Sales"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
    app.chart_context = Some(ctx);
    app.select_object_id(Some(id));
    let cells = serde_json::to_value(&app.session.doc().unwrap().wb.active().unwrap().cells).unwrap();
    for (command, params) in [
        ("home.fontName", json!({"name":"DejaVu Sans"})),
        ("home.fontSize", json!({"size":24})),
        ("home.fontColor", json!({"color":"#123456"})),
        ("home.bold", json!({"on":true})),
    ] {
        app.run(command, params).unwrap();
    }
    let doc = app.session.doc().unwrap();
    assert_eq!(serde_json::to_value(&doc.wb.active().unwrap().cells).unwrap(), cells);
    let chart = &doc.wb.active().unwrap().charts[0];
    let data = gridcraft_chart::resolve(&doc.wb, 0, chart);
    let prims = gridcraft_chart::render(chart, &data, 640.0, 400.0, &gridcraft_chart::ApproxMeasure);
    assert!(prims.iter().any(|p|matches!(p,gridcraft_chart::Prim::Text {role,size,color,bold,format,..} if role=="title" && *size==24.0 && *color==[0x12,0x34,0x56,255] && *bold && format.name.as_deref()==Some("DejaVu Sans"))));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.selected_chart_font().unwrap().bold, None);
    assert!(app.run("home.fontSize", json!({"size":0})).is_err());
    assert!(app.run("home.fontSize", json!({"size":-2})).is_err());
    app.run("home.fontSize", json!({"size":1e300})).unwrap();
    assert_eq!(app.selected_chart_font().unwrap().size, Some(144.0));
    assert_eq!(serde_json::to_value(&app.session.doc().unwrap().wb.active().unwrap().cells).unwrap(), cells);
    app.selected_object = None;
    app.run("home.fontSize", json!({"size":18})).unwrap();
    assert_ne!(serde_json::to_value(&app.session.doc().unwrap().wb.active().unwrap().cells).unwrap(), cells);
}

#[test]
fn explicit_cell_font_target_stays_a_cell_command_when_chart_is_selected() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
    let result = session.execute("insert.chart", json!({"range":"A1", "type":"column", "title":"Sales"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    app.select_object_id(Some(id));
    let before_cells = serde_json::to_value(&app.session.active().unwrap().wb.active().unwrap().cells).unwrap();
    let before_format = app.session.active().unwrap().wb.active().unwrap().charts[0].format.clone();
    app.run("home.bold", json!({"range":"B2", "on":true})).unwrap();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    assert_ne!(serde_json::to_value(&sheet.cells).unwrap(), before_cells);
    assert_eq!(sheet.charts[0].format, before_format);
}

/// A chart id is workbook-local: selecting the same id in another workbook through the Selection
/// Pane must not bring the first workbook's element (and its Delete target) along.
#[test]
fn selecting_a_chart_with_the_same_id_in_another_workbook_clears_the_element() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
    let id = session.execute("insert.chart", json!({"range":"A1", "type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
    app.select_object_id(Some(id));
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::Title);

    app.session.new_workbook();
    app.follow_active_window();
    app.session.execute("cell.set", json!({"cell":"A1", "input":"2"})).unwrap();
    let other = app.session.execute("insert.chart", json!({"range":"A1", "type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    assert_eq!(other, id, "chart ids restart in a new workbook");
    app.select_object_id(Some(other));
    assert_eq!(chartview::selected_element(&ctx, other), chartview::ChartElement::ChartArea, "the other workbook has no stale title");
}

/// Rendering another window must not clear the chart-element selection of the window being drawn
/// again: each window keeps its own element in the shared egui context.
#[test]
fn chart_element_selection_survives_drawing_another_window() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
    let id = session.execute("insert.chart", json!({"range":"A1", "type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    app.select_object_id(Some(id));
    chartview::select_element(&ctx, id, chartview::ChartElement::Series(0));
    let drawing = app.session.active_window().unwrap();

    app.run("view.newWindow", json!({})).unwrap();
    let other = app.session.active_window().unwrap();
    assert_ne!(drawing, other);
    app.show_window(other);
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::ChartArea, "the new window has no element of its own");
    app.select_object_id(Some(id));
    chartview::select_element(&ctx, id, chartview::ChartElement::Legend);

    app.show_window(drawing);
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::Series(0), "switching back keeps the first window's element");
    app.show_window(other);
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::Legend, "switching back keeps the second window's element");
    app.show_window(drawing);
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::Series(0), "drawing the same window again keeps it");
}

/// The series-delete guard belongs to the window too: switching away and back without choosing
/// another element must not re-enable Delete on the series that shifted into the removed index.
#[test]
fn chart_series_delete_guard_survives_drawing_another_window() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
    let id = session.execute("insert.chart", json!({"range":"A1", "type":"column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    app.select_object_id(Some(id));
    chartview::select_element(&ctx, id, chartview::ChartElement::Series(0));
    chartview::restore_series_deleted(&ctx, id);
    let drawing = app.session.active_window().unwrap();

    app.run("view.newWindow", json!({})).unwrap();
    let other = app.session.active_window().unwrap();
    assert_ne!(drawing, other);
    app.show_window(other);
    assert!(!chartview::series_deleted(&ctx, id), "the new window has no delete guard of its own");

    app.show_window(drawing);
    assert_eq!(chartview::selected_element(&ctx, id), chartview::ChartElement::Series(0), "switching back keeps the element");
    assert!(chartview::series_deleted(&ctx, id), "and keeps the delete guard");
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
    assert!(!chartview::series_deleted(&ctx, id), "choosing another element clears the guard");
}

/// A font command addressed to another window must use that window's object selection, not the
/// chart selected in the window that happened to be in front when the request arrived.
#[test]
fn a_targeted_font_command_uses_the_target_windows_selection() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell":"A1", "input":"1"})).unwrap();
    let id = session.execute("insert.chart", json!({"range":"A1", "type":"column", "title":"Sales"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
    app.select_object_id(Some(id));
    let first = app.session.active_window().unwrap();
    app.run("view.newWindow", json!({})).unwrap();
    let second = app.session.active_window().unwrap();
    assert_ne!(first, second);
    assert!(app.selected_object.is_none(), "the new window has no chart selected");

    app.run("window.activate", json!({"window": first})).unwrap();
    assert_eq!(app.selected_chart(), Some(id));
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
    let format = app.session.active().unwrap().wb.active().unwrap().charts[0].format.clone();
    let cells = serde_json::to_value(&app.session.active().unwrap().wb.active().unwrap().cells).unwrap();
    app.run("home.bold", json!({"window": second, "on": true})).unwrap();

    assert_eq!(app.session.active_window(), Some(second), "the addressed window is active");
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().charts[0].format, format, "the first window's chart was not edited");
    assert_ne!(
        serde_json::to_value(&app.session.active().unwrap().wb.active().unwrap().cells).unwrap(),
        cells,
        "the command reached the target window's cell"
    );
}
