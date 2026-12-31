//! Read-only commands for agents: inspect the workbook, read ranges, cell details.

use gridcraft_core::{CellRef, RangeRef, Value};
use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, always, bad, bool_param, cell_param_on, cmd, has_doc, str_param, target_range, target_sheet};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "document.inspect", "Inspect Workbook", [], None, "{} → sheets, selection, names, tables, charts, dirty, trust (local|fromFile), history", has_doc, inspect),
        cmd!(query "sheet.read", "Read Range", [], None, "{range?: \"A1:D10\" (default: used range), sheet?, formulas?: bool, formatted?: bool} → rows of values", has_doc, read),
        cmd!(query "cell.get", "Get Cell", [], None, "{cell?, sheet?} → value, formula, display text, style, comment, link, python {code, output, typeName, preview, stale}", has_doc, cell_get),
        cmd!(query "selection.stats", "Selection Statistics", [], None, "{} → count, sum, average, min, max", has_doc, sel_stats),
        cmd!(query "history.list", "Undo History", [], None, "{} → undo/redo labels, grouping (an undo group is open)", has_doc, history),
        cmd!(query "app.commands", "List Commands", [], None, "{search?} → ids, labels, params", always, list_commands),
        cmd!(query "data.validationRules", "Inspect Data Validation Rules", [], None, "{sheet?, cell?} → stored validation rules, optionally the first rule applying to cell; protected or hidden sheets are refused", has_doc, validation_rules),
    ]
}

pub fn value_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        Value::Number(n) => json!(n),
        Value::Text(t) => json!(t.as_ref()),
        Value::Bool(b) => json!(b),
        Value::Error(e) => json!({"error": e.as_str()}),
        Value::Array(a) => {
            let rows: Vec<Json> =
                (0..a.rows).map(|r| Json::Array((0..a.cols).map(|c| value_json(&a.get(r, c).cloned().unwrap_or_default())).collect())).collect();
            Json::Array(rows)
        }
    }
}

fn inspect(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let wb = &d.wb;
    let sheets: Vec<Json> = wb
        .sheets
        .iter()
        .map(|sh| {
            json!({
                "name": sh.name,
                "visibility": format!("{:?}", sh.visibility),
                "usedRange": sh.used_range().map(|r| r.a1()),
                "cells": sh.cells.len(),
                "freeze": sh.freeze,
                "merges": sh.merges.iter().map(|m| m.a1()).collect::<Vec<_>>(),
                "tables": sh.tables.iter().map(|t| json!({"name": t.name, "range": t.range.a1(), "style": t.style, "totals": t.totals_row, "columns": t.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()})).collect::<Vec<_>>(),
                "charts": sh.charts.iter().map(|c| json!({"id": c.id, "kind": format!("{:?}", c.kind), "title": c.title, "at": c.anchor.cell.a1(), "series": c.series.len(), "dataTable": c.data_table.as_ref().map(|t| json!({"showKeys": t.show_keys, "horizontalBorder": t.horizontal_border, "verticalBorder": t.vertical_border, "outline": t.outline})), "trendlines": c.series.iter().flat_map(|s| s.trendlines.iter().map(|t| format!("{:?}", t.kind))).collect::<Vec<_>>()})).collect::<Vec<_>>(),
                "images": sh.images.len(),
                "shapes": sh.shapes.len(),
                "conditionalFormats": sh.cond_formats.len(),
                "validations": sh.validations.len(),
                "comments": sh.comments.len(),
                "autofilter": sh.autofilter.as_ref().map(|a| a.range.a1()),
                "protected": sh.protection.is_some(),
                "tabColor": sh.tab_color.and_then(|c| c.hex(&wb.theme)),
                "zoom": sh.zoom,
            })
        })
        .collect();
    Ok(json!({
        "title": d.display_title(),
        "path": d.path,
        "dirty": d.is_dirty(),
        "trust": d.trust,
        "activeSheet": wb.active_sheet(),
        "sheets": sheets,
        "selection": d.selection.a1(),
        "activeCell": d.selection.active.a1(),
        "names": wb.names.iter().map(|n| json!({"name": n.name, "refersTo": format!("={}", n.formula), "scope": n.scope})).collect::<Vec<_>>(),
        "calcMode": format!("{:?}", wb.calc.mode),
        "undo": d.undo.iter().rev().take(20).map(|e| e.label.clone()).collect::<Vec<_>>(),
        "redo": d.redo.iter().rev().take(20).map(|e| e.label.clone()).collect::<Vec<_>>(),
        "theme": wb.theme.name,
        "mode": format!("{:?}", s.mode),
    }))
}

fn read(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let r = match str_param(p, "range") {
        Some(_) => target_range(s, p)?,
        None => match sh.used_range() {
            Some(r) => r,
            None => return Ok(json!({"range": null, "values": []})),
        },
    };
    let r = match sh.used_range() {
        Some(u) if r.is_full_cols() || r.is_full_rows() => r.intersection(&u).unwrap_or(RangeRef::cell(r.start)),
        _ => r,
    };
    if r.count() > 1_000_000 {
        return Err(bad("sheet.read", "range larger than 1,000,000 cells; read it in parts"));
    }
    let formulas = bool_param(p, "formulas").unwrap_or(false);
    let formatted = bool_param(p, "formatted").unwrap_or(false);
    let mut rows = Vec::with_capacity(r.height() as usize);
    for row in r.start.row..=r.end.row {
        let mut cols = Vec::with_capacity(r.width() as usize);
        for col in r.start.col..=r.end.col {
            let c = CellRef::new(row, col);
            let v = if formulas && let Some(f) = sh.cell(c).and_then(|x| x.formula.as_ref()) {
                json!(format!("={}", f.text))
            } else if formatted {
                json!(crate::display::cell_text(&d.wb, sh, c))
            } else {
                value_json(&sh.value(c))
            };
            cols.push(v);
        }
        rows.push(Json::Array(cols));
    }
    Ok(json!({"range": r.a1(), "sheet": sh.name, "values": rows}))
}

fn cell_get(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let c = cell_param_on(s, p, "cell", sheet)?.unwrap_or(d.selection.active);
    let cell = sh.cell(c);
    let style = d.wb.styles.get(sh.style_id(c));
    Ok(json!({
        "cell": c.a1(),
        "value": value_json(&sh.value(c)),
        "type": if sh.cell_pictures.contains_key(&c) { "picture" } else { match sh.value(c) { Value::Empty => "empty", Value::Number(_) => "number", Value::Text(_) => "text", Value::Bool(_) => "boolean", Value::Error(_) => "error", Value::Array(_) => "array" } },
        "formula": cell.and_then(|x| x.formula.as_ref()).map(|f| format!("={}", f.text)),
        "text": crate::display::cell_text(&d.wb, sh, c),
        "input": sh.input_text(c),
        "picture": sh.cell_pictures.get(&c).map(|picture| json!({"mime": picture.mime, "alt": picture.alt, "bytes": picture.data.len()})),
        "spilledFrom": sh.spill_anchor(c).map(|a| a.a1()),
        "spill": sh.spill_ranges.get(&c).map(|r| r.a1()),
        "style": super::format::format_cells_style_json(style).map_err(|e| EngineError::Other(e.to_string()))?,
        "merge": sh.merge_at(c).map(|m| m.a1()),
        "comment": sh.comments.get(&c),
        "hyperlink": crate::links::cell_link(&d.wb, sheet, c),
        "python": cell.and_then(|x| x.py.as_deref()).map(|py| json!({
            "code": py.code,
            "output": if py.object { "object" } else { "value" },
            "typeName": py.output.as_ref().map(|o| o.type_name.as_str()),
            "preview": py.output.as_ref().map(|o| o.preview.as_str()),
            "stale": py.stale,
        })),
    }))
}

fn sel_stats(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let st = crate::display::stats(sh, &d.selection.ranges);
    serde_json::to_value(st).map_err(|e| EngineError::Other(e.to_string()))
}

fn history(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    Ok(json!({
        "undo": d.undo.iter().rev().map(|e| e.label.clone()).collect::<Vec<_>>(),
        "redo": d.redo.iter().rev().map(|e| e.label.clone()).collect::<Vec<_>>(),
        "grouping": s.in_group(d.uid),
    }))
}

fn list_commands(s: &mut Session, p: &Json) -> Result<Json> {
    let q = str_param(p, "search").map(str::to_ascii_lowercase);
    let v: Vec<Json> = s
        .commands()
        .into_iter()
        .filter(|c| q.as_ref().is_none_or(|q| c.id.to_ascii_lowercase().contains(q.as_str()) || c.label.to_ascii_lowercase().contains(q.as_str())))
        .map(|c| serde_json::to_value(c).unwrap_or_default())
        .collect();
    Ok(Json::Array(v))
}

fn validation_rules(s: &mut Session, p: &Json) -> Result<Json> {
    if let Some(target) = p.get("sheet").filter(|value| !value.is_null()) {
        match target {
            Json::Number(number) => {
                let index = number
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or_else(|| bad("sheet", "sheet index must be a nonnegative integer in range"))?;
                if index >= s.doc()?.wb.sheets.len() {
                    return Err(bad("sheet", "no such sheet"));
                }
            }
            Json::String(_) => {}
            _ => return Err(bad("sheet", "sheet must be a name or nonnegative integer index")),
        }
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    // The ordinary validation dialog does not gate reads on protection. This query does so
    // deliberately because it returns configured formulas, which can disclose hidden logic.
    if sh.protection.is_some() {
        return Err(bad("data.validationRules", "validation rules are unavailable for a protected sheet"));
    }
    if sh.visibility != gridcraft_model::Visibility::Visible {
        return Err(bad("data.validationRules", "validation rules are unavailable for a hidden sheet"));
    }
    let cell = cell_param_on(s, p, "cell", sheet)?;
    let project = |rule: &gridcraft_model::Validation| {
        json!({
            "ranges": rule.ranges.iter().map(|range| range.a1()).collect::<Vec<_>>(),
            "kind": match rule.kind { gridcraft_model::ValidationKind::Any => "any", gridcraft_model::ValidationKind::Whole => "whole", gridcraft_model::ValidationKind::Decimal => "decimal", gridcraft_model::ValidationKind::List => "list", gridcraft_model::ValidationKind::Date => "date", gridcraft_model::ValidationKind::Time => "time", gridcraft_model::ValidationKind::TextLength => "textLength", gridcraft_model::ValidationKind::Custom => "custom" },
            "operator": match rule.op { gridcraft_model::CfOperator::Between => "between", gridcraft_model::CfOperator::NotBetween => "notBetween", gridcraft_model::CfOperator::Equal => "equal", gridcraft_model::CfOperator::NotEqual => "notEqual", gridcraft_model::CfOperator::Greater => "greater", gridcraft_model::CfOperator::Less => "less", gridcraft_model::CfOperator::GreaterOrEqual => "greaterOrEqual", gridcraft_model::CfOperator::LessOrEqual => "lessOrEqual" },
            "formula1": rule.f1,
            "formula2": rule.f2,
            "ignoreBlank": rule.allow_blank,
            "inCellDropdown": rule.in_cell_dropdown,
            "showInput": rule.show_input,
            "inputTitle": rule.input_title,
            "inputMessage": rule.input_message,
            "showError": rule.show_error,
            "errorTitle": rule.error_title,
            "errorMessage": rule.error_message,
            "errorStyle": match rule.error_style { gridcraft_model::ErrorStyle::Stop => "stop", gridcraft_model::ErrorStyle::Warning => "warning", gridcraft_model::ErrorStyle::Information => "information" },
        })
    };
    let rules: Vec<Json> = match cell {
        Some(cell) => sh.validations.iter().find(|rule| rule.ranges.iter().any(|range| range.contains(cell))).map(project).into_iter().collect(),
        None => sh.validations.iter().map(project).collect(),
    };
    Ok(json!({"sheet": sh.name, "cell": cell.map(|c| c.a1()), "rules": rules}))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use serde_json::json;

    #[test]
    fn validation_rules_are_read_only_and_can_filter_by_cell() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("data.validation", json!({"range":"A1:A3", "type":"whole", "operator":"greater", "formula1":"2", "ignoreBlank":false})).unwrap();
        s.execute(
            "data.validation",
            json!({"range":"B1:B3", "type":"list", "formula1":"=\"red,blue\"", "inputTitle":"Pick", "inputMessage":"Choose one"}),
        )
        .unwrap();
        s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
        s.execute("data.validation", json!({"sheet":"Other", "range":"B2", "type":"whole", "formula1":"5"})).unwrap();
        s.execute("sheet.activate", json!({"sheet":"Other"})).unwrap();
        let selection_before = s.doc().unwrap().selection.clone();
        let workbook_before = std::sync::Arc::clone(&s.doc().unwrap().wb);
        let history_before = s.execute("history.list", json!({})).unwrap();

        let all = s.execute("data.validationRules", json!({"sheet":"Sheet1"})).unwrap();
        assert_eq!(s.execute("data.validationRules", json!({"sheet":0})).unwrap(), all);
        assert_eq!(all["rules"].as_array().unwrap().len(), 2);
        assert_eq!(all["rules"][0]["ranges"], json!(["A1:A3"]));
        assert_eq!(all["rules"][0]["kind"], json!("whole"));
        assert_eq!(all["rules"][0]["formula1"], json!("2"));
        assert_eq!(all["rules"][0]["ignoreBlank"], json!(false));

        let one = s.execute("data.validationRules", json!({"sheet":"Sheet1", "cell":"B2"})).unwrap();
        assert_eq!(one["rules"].as_array().unwrap().len(), 1);
        assert_eq!(one["rules"][0]["kind"], json!("list"));
        assert_eq!(one["rules"][0]["formula1"], json!("\"red,blue\""));
        let other = s.execute("data.validationRules", json!({"sheet":"Other", "cell":"B2"})).unwrap();
        assert_eq!(other["sheet"], json!("Other"));
        assert_eq!(other["rules"][0]["formula1"], json!("5"));
        assert_eq!(s.doc().unwrap().selection, selection_before);
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &workbook_before));
        assert_eq!(s.execute("history.list", json!({})).unwrap(), history_before);
        for invalid_sheet in [json!(-1), json!(1.5), json!(true), json!([]), json!(99)] {
            assert!(s.execute("data.validationRules", json!({"sheet":invalid_sheet})).is_err());
        }
        let bytes = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("file.open", json!({"name":"validation-rules.xlsx", "base64":bytes["base64"]})).unwrap();
        assert_eq!(reopened.execute("data.validationRules", json!({"sheet":"Sheet1", "cell":"A2"})).unwrap()["rules"][0]["formula1"], json!("2"));
        let reopened_list = reopened.execute("data.validationRules", json!({"sheet":"Sheet1", "cell":"B2"})).unwrap();
        assert_eq!(reopened_list["rules"][0]["formula1"], json!("\"red,blue\""));
        assert_eq!(reopened_list["rules"][0]["inputTitle"], json!("Pick"));
        let none = s.execute("data.validationRules", json!({"cell":"C1"})).unwrap();
        assert_eq!(none["rules"], json!([]));
    }

    #[test]
    fn validation_rules_refuse_protected_sheet_configuration() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("data.validation", json!({"range":"A1", "type":"list", "formula1":"=Secret!$A$1:$A$2"})).unwrap();
        s.execute("review.protectSheet", json!({})).unwrap();
        let err = s.execute("data.validationRules", json!({})).unwrap_err();
        assert!(err.to_string().contains("protected sheet"), "{err}");
    }

    #[test]
    fn validation_rules_refuse_hidden_and_very_hidden_sheets() {
        use gridcraft_model::Visibility;

        let mut s = Session::new();
        s.new_workbook();
        s.execute("data.validation", json!({"range":"A1", "type":"list", "formula1":"=\"red,blue\"", "inputMessage":"Choose one"})).unwrap();
        s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
        s.execute("sheet.activate", json!({"sheet":"Other"})).unwrap();
        let named = json!({"sheet":"Sheet1"});
        let filtered = json!({"sheet":0, "cell":"A1"});
        let visible = s.execute("data.validationRules", named.clone()).unwrap();
        assert_eq!(visible["rules"][0]["inputMessage"], json!("Choose one"));
        assert_eq!(s.execute("data.validationRules", filtered.clone()).unwrap()["rules"], visible["rules"]);

        for visibility in [Visibility::Hidden, Visibility::VeryHidden] {
            let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
            wb.sheet_mut(0).unwrap().visibility = visibility;
            for target in [named.clone(), filtered.clone()] {
                let err = s.execute("data.validationRules", target).unwrap_err();
                assert!(err.to_string().contains("hidden sheet"), "{err}");
            }
        }
    }
}
