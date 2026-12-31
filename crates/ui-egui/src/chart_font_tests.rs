use super::*;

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
            app.chart_context = Some(ctx.clone());
            // The app publishes the workbook/window scope before any element selection is
            // written; follow the same order so the key written here is the key the reader uses.
            app.follow_active_window();
            chartview::select_element(&ctx, id, element);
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
    app.chart_context = Some(ctx.clone());
    // As above: publish the scope before selecting, as the app does each frame.
    app.follow_active_window();
    chartview::select_element(&ctx, id, chartview::ChartElement::Title);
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
fn home_font_edits_the_effective_data_label_style_and_keeps_point_overrides() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
    let result = session.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    // An imported chart: chart-wide label text at 18 pt, and point 2 with its own 30 pt override.
    session
        .execute(
            "chart.set",
            json!({"chart": id, "dataLabels": true, "format": {
                "data_label_options": {
                    "text": {"size": 18.0},
                    "points": {"1": {"text": {"size": 30.0}}}
                }
            }}),
        )
        .unwrap();
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    app.follow_active_window();
    chartview::select_element(&ctx, id, chartview::ChartElement::DataLabels);
    app.select_object_id(Some(id));
    assert_eq!(app.selected_chart_font().unwrap().size, Some(18.0), "Home shows the style the renderer applies");
    app.run("home.fontSize", json!({"size": 24})).unwrap();
    let doc = app.session.doc().unwrap();
    let chart = &doc.wb.active().unwrap().charts[0];
    let options = chart.format.data_label_options.as_ref().expect("label options stay");
    assert_eq!(options.text.size, Some(24.0), "the edit lands on the slot the renderer applies over the role");
    assert_eq!(options.points.get(&1).and_then(|point| point.text.size), Some(30.0), "the point override is preserved");
    assert_eq!(app.selected_chart_font().unwrap().size, Some(24.0));
    let data = gridcraft_chart::resolve(&doc.wb, 0, chart);
    let prims = gridcraft_chart::render(chart, &data, 640.0, 400.0, &gridcraft_chart::ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, gridcraft_chart::Prim::Text { role, size, .. } if role == "data_labels" && *size == 24.0)),
        "the renderer draws the chart-wide label size chosen in Home"
    );
    assert!(
        prims.iter().any(|p| matches!(p, gridcraft_chart::Prim::Text { role, size, .. } if role == "data_labels" && *size == 30.0)),
        "the point's own label size is still drawn"
    );
}

#[test]
fn home_font_color_auto_clears_the_chart_wide_data_label_role_colour() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
    let result = session.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    session
        .execute(
            "chart.set",
            json!({"chart": id, "dataLabels": true, "format": {
                "text": {"data_labels": {"color": [255, 0, 0, 255]}},
                "data_label_options": {"text": {"color": [0, 0, 255, 255]}, "points": {"1": {"text": {"color": [0, 255, 0, 255]}}}}
            }}),
        )
        .unwrap();
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    app.follow_active_window();
    chartview::select_element(&ctx, id, chartview::ChartElement::DataLabels);
    app.select_object_id(Some(id));
    app.run("home.fontColor", json!({"color": "auto"})).unwrap();
    let doc = app.session.doc().unwrap();
    let chart = &doc.wb.active().unwrap().charts[0];
    assert_eq!(chart.format.text.get("data_labels").and_then(|style| style.color), None, "the role colour is cleared");
    let options = chart.format.data_label_options.as_ref().expect("label options stay");
    assert_eq!(options.text.color, None, "the options colour is cleared");
    assert_eq!(options.points.get(&1).and_then(|point| point.text.color), Some([0, 255, 0, 255]), "a point override is preserved");
    assert_eq!(chart.format.data_label_style().color, None, "the effective label style is automatic again");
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

#[test]
fn an_invalidated_series_selection_rejects_chart_font_commands() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range":"A1", "values": [["Q", "A", "B"], ["Q1", 1, 2], ["Q2", 2, 1]]})).unwrap();
    let result = session.execute("insert.chart", json!({"range":"A1:C3", "type":"column"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.chart_context = Some(ctx.clone());
    app.follow_active_window();
    app.select_object_id(Some(id));
    let before_cells = serde_json::to_value(&app.session.active().unwrap().wb.active().unwrap().cells).unwrap();
    let before_format = app.session.active().unwrap().wb.active().unwrap().charts[0].format.clone();
    for element in [chartview::ChartElement::Series(usize::MAX), chartview::ChartElement::Series(9)] {
        chartview::select_element(&ctx, id, element);
        let error = app.run("home.bold", json!({"on": true})).expect_err("an invalidated series selection is refused");
        assert!(error.contains("series"), "{error}");
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        assert_eq!(sheet.charts[0].format, before_format, "the chart-wide labels are not changed via an invalid selection");
        assert_eq!(serde_json::to_value(&sheet.cells).unwrap(), before_cells, "the command does not fall through to cells");
    }
}
