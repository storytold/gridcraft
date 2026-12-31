//! Read-only inspection of stored chart configuration.

use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, anchor_mode_name, bad, cmd, has_doc, target_sheet};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "chart.inspect", "Inspect Chart Settings", [], None, "{sheet?, id?, preview?: bool} → stored chart settings and series references; preview reads bounded cached source values without evaluating formulas", has_doc, inspect),
    ]
}

fn inspect(s: &mut Session, p: &Json) -> Result<Json> {
    if let Some(target) = p.get("sheet").filter(|value| !value.is_null()) {
        match target {
            Json::Number(number) => {
                let index = number
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| bad("chart.inspect", "sheet index must be a nonnegative integer in range"))?;
                if index >= s.doc()?.wb.sheets.len() {
                    return Err(bad("chart.inspect", "no such sheet"));
                }
            }
            Json::String(_) => {}
            _ => return Err(bad("chart.inspect", "sheet must be a name or nonnegative integer index")),
        }
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    if sh.protection.is_some() || sh.visibility != gridcraft_model::Visibility::Visible {
        return Err(bad("chart.inspect", "charts are unavailable for a protected or hidden sheet"));
    }
    let id = match p.get("id") {
        None | Some(Json::Null) => None,
        Some(value) => Some(
            value.as_u64().and_then(|id| u32::try_from(id).ok()).ok_or_else(|| bad("chart.inspect", "id must be a nonnegative 32-bit integer"))?,
        ),
    };
    let preview = match p.get("preview") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(value)) => *value,
        _ => return Err(bad("chart.inspect", "preview must be a boolean")),
    };
    if preview && id.is_none() {
        return Err(bad("chart.inspect", "preview requires an explicit chart id"));
    }
    let mut preview_budget = 100usize;
    let charts: Vec<Json> = sh.charts.iter().filter(|chart| id.is_none_or(|id| chart.id == id)).map(|chart| {
        let anchor = json!({"cell":chart.anchor.cell.a1(),"dx":chart.anchor.dx,"dy":chart.anchor.dy,"width":chart.anchor.width,"height":chart.anchor.height,"mode":anchor_mode_name(chart.anchor.mode)});
        let kind = serde_json::to_value(chart.kind).map_err(|e| EngineError::Other(e.to_string()))?;
        let legend = serde_json::to_value(chart.legend).map_err(|e| EngineError::Other(e.to_string()))?;
        let series = chart.series.iter().map(|series| {
            let kind = series.kind.map(serde_json::to_value).transpose().map_err(|e| EngineError::Other(e.to_string()))?;
            let color = series.color.map(serde_json::to_value).transpose().map_err(|e| EngineError::Other(e.to_string()))?;
            let quartiles = serde_json::to_value(series.quartiles).map_err(|e| EngineError::Other(e.to_string()))?;
            let trendlines = series.trendlines.iter().map(|line| {
                Ok(json!({"kind":serde_json::to_value(line.kind).map_err(|e| EngineError::Other(e.to_string()))?,"name":line.name,"forward":line.forward,"backward":line.backward,"intercept":line.intercept,"displayEquation":line.display_equation,"displayRSquared":line.display_r_squared,"color":line.color.map(serde_json::to_value).transpose().map_err(|e| EngineError::Other(e.to_string()))?,"width":line.width,"dash":line.dash.map(serde_json::to_value).transpose().map_err(|e| EngineError::Other(e.to_string()))?}))
            }).collect::<Result<Vec<_>>>()?;
            let mut result = json!({"name":series.name,"categories":series.categories,"values":series.values,"bubbleSizes":series.bubble_sizes,"color":color,"secondary":series.secondary,"kind":kind,"smooth":series.smooth,"quartiles":quartiles,"trendlines":trendlines,"numberFormat":series.number_format,"innermostCategories":series.innermost_categories});
            if preview {
                result["preview"] = json!({"values":source_preview(&d.wb, sheet, series.values.as_str(), &mut preview_budget),"categories":series.categories.as_deref().map(|source| source_preview(&d.wb, sheet, source, &mut preview_budget)),"bubbleSizes":series.bubble_sizes.as_deref().map(|source| source_preview(&d.wb, sheet, source, &mut preview_budget))});
            }
            Ok(result)
        }).collect::<Result<Vec<_>>>()?;
        Ok(json!({"id":chart.id,"kind":kind,"title":chart.title,"legend":legend,"dataLabels":chart.data_labels,"dataTable":chart.data_table,"gridlines":chart.gridlines,"style":chart.style,"holeSize":chart.hole_size,"firstSliceAngle":chart.first_slice_angle,"xTitle":chart.x_title,"yTitle":chart.y_title,"source":chart.source,"byRows":chart.by_rows,"pivot":chart.pivot,"anchor":anchor,"series":series}))
    }).collect::<Result<Vec<_>>>()?;
    Ok(json!({"sheet":sh.name,"charts":charts}))
}

const PREVIEW_PER_SOURCE: usize = 20;
const PREVIEW_TEXT_CHARS: usize = 128;

fn source_preview(wb: &gridcraft_model::Workbook, home: usize, source: &str, budget: &mut usize) -> Json {
    if *budget == 0 {
        return json!({"status":"budget_exhausted"});
    }
    if source.len() > 4096 {
        return json!({"status":"unsupported_source"});
    }
    let (sheet_index, range) = match crate::chart_data::resolve_block(wb, home, source) {
        crate::chart_data::BlockResolution::Resolved(sheet, range) => (sheet, range),
        crate::chart_data::BlockResolution::MissingSheet => return json!({"status":"unavailable_sheet"}),
        crate::chart_data::BlockResolution::Unsupported => return json!({"status":"unsupported_source"}),
    };
    let Some(sheet) = wb.sheet(sheet_index) else { return json!({"status":"unavailable_sheet"}) };
    if sheet.protection.is_some() || sheet.visibility != gridcraft_model::Visibility::Visible {
        return json!({"status":"unavailable_sheet"});
    }
    let count = range.count();
    let take = count.min(PREVIEW_PER_SOURCE as u64).min(*budget as u64) as usize;
    let mut values = Vec::with_capacity(take);
    let mut text_truncated = false;
    for offset in 0..take {
        let col = range.start.col + (offset as u32 % range.width());
        let row = range.start.row + (offset as u32 / range.width());
        let cell = gridcraft_core::CellRef::new(row, col);
        let value = match sheet.value_ref(cell) {
            None | Some(gridcraft_core::Value::Empty) => Json::Null,
            Some(value @ (gridcraft_core::Value::Number(_) | gridcraft_core::Value::Bool(_) | gridcraft_core::Value::Error(_))) => {
                super::inspect::value_json(value)
            }
            Some(gridcraft_core::Value::Text(text)) => match text.char_indices().nth(PREVIEW_TEXT_CHARS) {
                Some((end, _)) => {
                    text_truncated = true;
                    Json::String(text[..end].to_owned())
                }
                None => Json::String(text.to_string()),
            },
            Some(gridcraft_core::Value::Array(_)) => json!({"omitted":"array_value"}),
        };
        values.push(value);
    }
    *budget = budget.saturating_sub(take);
    json!({"status":"available","range":range.a1(),"values":values,"truncated":count > take as u64,"textTruncated":text_truncated})
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::source_preview;
    use serde_json::json;

    #[test]
    fn chart_inspection_returns_stored_settings_and_reopens_without_evaluation() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range":"A1:B3","values":[["Month","Sales"],["Jan",10],["Feb",20]]})).unwrap();
        let long_text = "é".repeat(130);
        s.execute("cell.set", json!({"cell":"C1","input":long_text})).unwrap();
        s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
        s.execute("range.setValues", json!({"range":"A1:B3","values":[["Month","Sales"],["Mar",30],["Apr",40]]})).unwrap();
        s.execute("sheet.activate", json!({"sheet":"Sheet1"})).unwrap();
        let sheet = s.doc().unwrap().wb.active_sheet();
        let mut budget = 100;
        let bounded = source_preview(&s.doc().unwrap().wb, sheet, "Sheet1!$A$1:$A$25", &mut budget);
        assert_eq!(bounded["values"].as_array().unwrap().len(), 20);
        assert_eq!(bounded["truncated"], json!(true));
        assert_eq!(source_preview(&s.doc().unwrap().wb, sheet, "Sheet1!$A:$A", &mut budget)["status"], json!("unsupported_source"));
        assert_eq!(source_preview(&s.doc().unwrap().wb, sheet, "Missing!A1", &mut budget)["status"], json!("unavailable_sheet"));
        assert_eq!(source_preview(&s.doc().unwrap().wb, sheet, "Missing!A:A", &mut budget)["status"], json!("unsupported_source"));
        let long_preview = source_preview(&s.doc().unwrap().wb, sheet, "Sheet1!$C$1", &mut budget);
        assert_eq!(long_preview["values"][0].as_str().unwrap().chars().count(), 128);
        assert_eq!(long_preview["textTruncated"], json!(true));
        budget = 0;
        assert_eq!(source_preview(&s.doc().unwrap().wb, sheet, "not a reference", &mut budget)["status"], json!("budget_exhausted"));
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(sheet).unwrap().charts.push(gridcraft_model::Chart {
            id: 17,
            kind: gridcraft_model::ChartKind::Line,
            anchor: gridcraft_model::Anchor {
                cell: gridcraft_core::CellRef::parse("D2").unwrap(),
                dx: 1.0,
                dy: 2.0,
                width: 240.0,
                height: 160.0,
                mode: gridcraft_model::AnchorMode::MoveOnly,
            },
            title: Some("Sales".into()),
            series: vec![gridcraft_model::Series {
                name: Some("Revenue".into()),
                categories: Some("Other!$A$2:$A$3".into()),
                values: "Other!$B$2:$B$3".into(),
                ..Default::default()
            }],
            legend: gridcraft_model::LegendPos::Right,
            data_labels: true,
            data_table: None,
            gridlines: true,
            style: 3,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: Some("Month".into()),
            y_title: Some("Amount".into()),
            source: None,
            by_rows: false,
            pivot: None,
        });
        let wb = std::sync::Arc::clone(&s.doc().unwrap().wb);
        let selection = s.doc().unwrap().selection.clone();
        let history = s.execute("history.list", json!({})).unwrap();
        let result = s.execute("chart.inspect", json!({"sheet":0,"id":17,"preview":true})).unwrap();
        assert_eq!(result["charts"][0]["title"], json!("Sales"));
        assert_eq!(result["charts"][0]["anchor"]["cell"], json!("D2"));
        assert_eq!(result["charts"][0]["series"][0]["values"], json!("Other!$B$2:$B$3"));
        assert_eq!(result["charts"][0]["series"][0]["preview"]["values"]["values"], json!([30.0, 40.0]));
        assert_eq!(result["charts"][0]["series"][0]["preview"]["categories"]["values"], json!(["Mar", "Apr"]));
        assert!(s.execute("chart.inspect", json!({"preview":true})).is_err(), "preview requires an explicit chart id");
        let default = s.execute("chart.inspect", json!({"sheet":0,"id":17})).unwrap();
        assert!(default["charts"][0]["series"][0].get("preview").is_none());
        assert!(s.execute("chart.inspect", json!({"sheet":0,"id":17,"preview":"yes"})).is_err());
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb));
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        s.execute("sheet.hide", json!({"sheet":"Other"})).unwrap();
        let hidden_source = s.execute("chart.inspect", json!({"sheet":0,"id":17,"preview":true})).unwrap();
        assert_eq!(hidden_source["charts"][0]["series"][0]["preview"]["values"]["status"], json!("unavailable_sheet"));
        s.execute("sheet.unhide", json!({"sheet":"Other"})).unwrap();
        s.execute("sheet.activate", json!({"sheet":"Other"})).unwrap();
        s.execute("cell.set", json!({"cell":"C2","input":"3"})).unwrap();
        s.execute("cell.set", json!({"cell":"B2","input":"=C2*10"})).unwrap();
        s.execute("review.protectSheet", json!({})).unwrap();
        s.execute("sheet.activate", json!({"sheet":"Sheet1"})).unwrap();
        let protected_source = s.execute("chart.inspect", json!({"sheet":0,"id":17,"preview":true})).unwrap();
        assert_eq!(protected_source["charts"][0]["series"][0]["preview"]["values"]["status"], json!("unavailable_sheet"));
        s.execute("chart.set", json!({"type":"column"})).unwrap();
        let saved = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("file.open", json!({"name":"chart-inspection.xlsx","base64":saved["base64"]})).unwrap();
        let result = reopened.execute("chart.inspect", json!({"sheet":"Sheet1"})).unwrap();
        assert_eq!(result["charts"][0]["title"], json!("Sales"));
        assert_eq!(result["charts"][0]["kind"], json!("ColumnClustered"));
        assert_eq!(result["charts"][0]["series"][0]["values"], json!("Other!$B$2:$B$3"));

        // The reopened series still holds March's old result until we explicitly calculate.
        reopened.execute("sheet.activate", json!({"sheet":"Other"})).unwrap();
        reopened.execute("review.unprotectSheet", json!({})).unwrap();
        reopened.execute("formulas.calculationOptions", json!({"mode":"manual"})).unwrap();
        reopened.execute("cell.set", json!({"cell":"C2","input":"7"})).unwrap();
        let march = gridcraft_core::CellRef::parse("B2").unwrap();
        let wb = std::sync::Arc::clone(&reopened.doc().unwrap().wb);
        assert_eq!(wb.active().unwrap().value(march), gridcraft_core::Value::Number(30.0));
        let selection = reopened.doc().unwrap().selection.clone();
        let history = reopened.execute("history.list", json!({})).unwrap();
        let request = json!({"sheet":"Sheet1","id":result["charts"][0]["id"],"preview":true});
        let preview = reopened.execute("chart.inspect", request.clone()).unwrap();
        assert_eq!(preview["charts"][0]["series"][0]["preview"]["values"]["values"], json!([30.0, 40.0]));
        let doc = reopened.doc().unwrap();
        assert!(std::sync::Arc::ptr_eq(&doc.wb, &wb));
        assert_eq!(doc.wb.calc.mode, gridcraft_model::CalcMode::Manual);
        assert_eq!(doc.wb.active().unwrap().value(march), gridcraft_core::Value::Number(30.0));
        assert_eq!(doc.selection, selection);
        assert_eq!(reopened.execute("history.list", json!({})).unwrap(), history);

        reopened.execute("formulas.calculateNow", json!({})).unwrap();
        assert_eq!(reopened.doc().unwrap().wb.active().unwrap().value(march), gridcraft_core::Value::Number(70.0));
        let refreshed = reopened.execute("chart.inspect", request).unwrap();
        assert_eq!(refreshed["charts"][0]["series"][0]["preview"]["values"]["values"], json!([70.0, 40.0]));
    }

    #[test]
    fn chart_inspection_refuses_protected_and_hidden_sheets() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("review.protectSheet", json!({})).unwrap();
        assert!(s.execute("chart.inspect", json!({})).unwrap_err().to_string().contains("protected or hidden"));
        s.execute("review.unprotectSheet", json!({})).unwrap();
        s.execute("home.insertSheet", json!({"name":"HiddenTarget"})).unwrap();
        s.execute("sheet.hide", json!({"sheet":"HiddenTarget"})).unwrap();
        assert!(s.execute("chart.inspect", json!({"sheet":"HiddenTarget"})).unwrap_err().to_string().contains("protected or hidden"));
    }
}
