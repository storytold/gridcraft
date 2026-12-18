//! Read-only inspection of stored chart configuration.

use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, anchor_mode_name, bad, cmd, has_doc, target_sheet};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "chart.inspect", "Inspect Chart Settings", [], None, "{sheet?, id?} → stored chart settings and series references without evaluating them", has_doc, inspect),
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
            Ok(json!({"name":series.name,"categories":series.categories,"values":series.values,"bubbleSizes":series.bubble_sizes,"color":color,"secondary":series.secondary,"kind":kind,"smooth":series.smooth,"quartiles":quartiles,"trendlines":trendlines,"numberFormat":series.number_format,"innermostCategories":series.innermost_categories}))
        }).collect::<Result<Vec<_>>>()?;
        Ok(json!({"id":chart.id,"kind":kind,"title":chart.title,"legend":legend,"dataLabels":chart.data_labels,"dataTable":chart.data_table,"gridlines":chart.gridlines,"style":chart.style,"holeSize":chart.hole_size,"firstSliceAngle":chart.first_slice_angle,"xTitle":chart.x_title,"yTitle":chart.y_title,"source":chart.source,"byRows":chart.by_rows,"pivot":chart.pivot,"anchor":anchor,"series":series}))
    }).collect::<Result<Vec<_>>>()?;
    Ok(json!({"sheet":sh.name,"charts":charts}))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use serde_json::json;

    #[test]
    fn chart_inspection_returns_stored_settings_and_reopens_without_evaluation() {
        let mut s = Session::new();
        s.new_workbook();
        let sheet = s.doc().unwrap().wb.active_sheet();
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
                categories: Some("Sheet1!$A$2:$A$4".into()),
                values: "Sheet1!$B$2:$B$4".into(),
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
        let result = s.execute("chart.inspect", json!({"sheet":0,"id":17})).unwrap();
        assert_eq!(result["charts"][0]["title"], json!("Sales"));
        assert_eq!(result["charts"][0]["anchor"]["cell"], json!("D2"));
        assert_eq!(result["charts"][0]["series"][0]["values"], json!("Sheet1!$B$2:$B$4"));
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb));
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        s.execute("chart.set", json!({"type":"column"})).unwrap();
        let saved = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("file.open", json!({"name":"chart-inspection.xlsx","base64":saved["base64"]})).unwrap();
        let result = reopened.execute("chart.inspect", json!({"sheet":"Sheet1"})).unwrap();
        assert_eq!(result["charts"][0]["title"], json!("Sales"));
        assert_eq!(result["charts"][0]["kind"], json!("ColumnClustered"));
        assert_eq!(result["charts"][0]["series"][0]["values"], json!("Sheet1!$B$2:$B$4"));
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
