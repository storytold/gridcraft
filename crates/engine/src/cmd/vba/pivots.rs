//! VBA PivotCaches, PivotTables, PivotFields and PivotItems over the native PivotTable model
//! and ordinary undo groups.
use super::{EngineError, Json, Result, Session, Target, bad, json, target};
use crate::pivot as pv;
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{PivotField, PivotFilter, PivotFunc, PivotLayout, PivotShowAs, PivotSort, PivotTable, PivotValue};

const MAX_PIVOTS_PER_SHEET: usize = 256;
const MAX_TEXT: usize = 65_536;
const MAX_ITEMS: usize = 100_000;

fn fail(msg: impl Into<String>) -> EngineError {
    bad("host/sync", msg)
}

fn packet(args: &Json) -> Result<&Json> {
    args.as_array().and_then(|a| if a.len() == 1 { a.first() } else { None }).filter(|v| v.is_object()).ok_or_else(|| fail("invalid pivot arguments"))
}

fn text_arg(p: &Json, key: &str) -> Result<String> {
    p.get(key)
        .and_then(Json::as_str)
        .filter(|s| s.len() <= MAX_TEXT && !s.contains('\0'))
        .map(str::to_owned)
        .ok_or_else(|| fail(format!("invalid pivot {key}")))
}

fn pivot_id(p: &Json) -> Result<u32> {
    p.get("id").and_then(Json::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).ok_or_else(|| fail("invalid pivot identity"))
}

fn find_on_sheet(s: &Session, si: usize, id: u32) -> Result<usize> {
    s.doc()?.wb.sheet(si).and_then(|sh| sh.pivots.iter().position(|pt| pt.id == id)).ok_or_else(|| fail("PivotTable reference has expired"))
}

fn ensure_unprotected(s: &Session, si: usize) -> Result<()> {
    if s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.is_protected() {
        return Err(fail("sheet is protected"));
    }
    Ok(())
}

fn func_from_excel(n: i64) -> Result<PivotFunc> {
    Ok(match n {
        -4157 => PivotFunc::Sum,
        -4112 => PivotFunc::Count,
        -4106 => PivotFunc::Average,
        -4136 => PivotFunc::Max,
        -4139 => PivotFunc::Min,
        -4149 => PivotFunc::Product,
        -4113 => PivotFunc::CountNumbers,
        -4155 => PivotFunc::StdDev,
        -4156 => PivotFunc::StdDevP,
        -4164 => PivotFunc::Var,
        -4165 => PivotFunc::VarP,
        _ => return Err(fail("unsupported Excel consolidation function")),
    })
}

fn func_to_excel(f: PivotFunc) -> i32 {
    match f {
        PivotFunc::Sum => -4157,
        PivotFunc::Count | PivotFunc::DistinctCount => -4112,
        PivotFunc::Average => -4106,
        PivotFunc::Max => -4136,
        PivotFunc::Min => -4139,
        PivotFunc::Product => -4149,
        PivotFunc::CountNumbers => -4113,
        PivotFunc::StdDev => -4155,
        PivotFunc::StdDevP => -4156,
        PivotFunc::Var => -4164,
        PivotFunc::VarP => -4165,
    }
}

fn show_as_from_excel(n: i64) -> Result<PivotShowAs> {
    Ok(match n {
        -4143 => PivotShowAs::Normal,
        8 => PivotShowAs::PercentOfGrandTotal,
        7 => PivotShowAs::PercentOfColumnTotal,
        6 => PivotShowAs::PercentOfRowTotal,
        5 => PivotShowAs::RunningTotal,
        15 => PivotShowAs::Rank,
        _ => return Err(fail("unsupported Excel PivotField calculation")),
    })
}

fn show_as_to_excel(s: PivotShowAs) -> i32 {
    match s {
        PivotShowAs::Normal => -4143,
        PivotShowAs::PercentOfGrandTotal => 8,
        PivotShowAs::PercentOfColumnTotal => 7,
        PivotShowAs::PercentOfRowTotal => 6,
        PivotShowAs::RunningTotal => 5,
        PivotShowAs::Rank => 15,
    }
}

fn layout_from_excel(n: i64) -> Result<PivotLayout> {
    Ok(match n {
        0 => PivotLayout::Compact,
        1 => PivotLayout::Tabular,
        2 => PivotLayout::Outline,
        _ => return Err(fail("unsupported PivotTable row axis layout")),
    })
}

fn layout_to_excel(l: PivotLayout) -> i32 {
    match l {
        PivotLayout::Compact => 0,
        PivotLayout::Tabular => 1,
        PivotLayout::Outline => 2,
    }
}

fn sort_to_excel(s: PivotSort) -> i32 {
    match s {
        PivotSort::Asc => 1,
        PivotSort::Desc => 2,
        PivotSort::None => -4135,
    }
}

fn sort_from_excel(n: i64) -> Result<PivotSort> {
    Ok(match n {
        1 => PivotSort::Asc,
        2 => PivotSort::Desc,
        -4135 => PivotSort::None,
        _ => return Err(fail("unsupported PivotField sort order")),
    })
}

fn range_address(sheet_name: &str, r: RangeRef) -> Json {
    Json::String(format!("{}!{}", gridcraft_formula::quote_sheet(sheet_name), r.a1()))
}

fn cell_address(sheet_name: &str, c: CellRef) -> Json {
    Json::String(format!("{}!{}", gridcraft_formula::quote_sheet(sheet_name), c.a1()))
}

fn resolve_source_arg(s: &Session, v: &Json) -> Result<String> {
    if let Some(range_path) = v.get("range") {
        let Target::Range(si, r) = target(s, range_path)? else {
            return Err(fail("PivotCache source range is invalid"));
        };
        if r.count() > pv::MAX_SOURCE_CELLS {
            return Err(fail("PivotCache source exceeds cell limit"));
        }
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        return Ok(pv::range_text(&sh.name, r));
    }
    let raw = v
        .as_str()
        .or_else(|| v.get("text").and_then(Json::as_str))
        .filter(|t| !t.trim().is_empty() && t.len() <= MAX_TEXT && !t.contains('\0'))
        .ok_or_else(|| fail("PivotCache requires a valid SourceData range or name"))?;
    let trimmed = raw.trim().trim_start_matches('=');
    let d = s.doc()?;
    if !trimmed.contains('!')
        && let Some(r) = RangeRef::parse(trimmed)
        && let Some(sh) = d.wb.active()
    {
        return Ok(pv::range_text(&sh.name, r));
    }
    Ok(trimmed.to_owned())
}

fn resolve_dest_arg(s: &Session, v: Option<&Json>) -> Result<(String, Option<usize>)> {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Ok(("new".into(), None));
    };
    if let Some(range_path) = v.get("range") {
        let Target::Range(si, r) = target(s, range_path)? else {
            return Err(fail("TableDestination must be a worksheet range"));
        };
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        return Ok((format!("{}!{}", gridcraft_formula::quote_sheet(&sh.name), r.start.a1()), Some(si)));
    }
    if let Some(raw) = v.as_str() {
        let t = raw.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("new") {
            return Ok(("new".into(), None));
        }
        if t.len() > MAX_TEXT || t.contains('\0') {
            return Err(fail("invalid TableDestination"));
        }
        let d = s.doc()?;
        let (sh, body) = crate::cmd::split_sheet(t);
        let si = match sh {
            Some(n) => d.wb.sheet_index(&n).ok_or_else(|| fail(format!("no worksheet named `{n}`")))?,
            None => d.wb.active_sheet(),
        };
        if RangeRef::parse(body).is_none() {
            return Err(fail("invalid TableDestination address"));
        }
        return Ok((t.to_owned(), Some(si)));
    }
    Err(fail("TableDestination must be a range or address string"))
}

fn unique_value_name(pt: &PivotTable, base: &str, except: Option<usize>) -> String {
    let taken = |n: &str| pt.values.iter().enumerate().any(|(i, v)| Some(i) != except && v.name.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_owned();
    }
    (2..10_000).map(|k| format!("{base}{k}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_owned())
}

fn auto_value_name(f: PivotFunc, field: &str) -> String {
    format!("{} of {field}", pv::func_caption(f))
}

fn in_axes(pt: &PivotTable, field: &str) -> bool {
    pt.rows.iter().chain(pt.columns.iter()).any(|f| f.source_col.eq_ignore_ascii_case(field))
}

fn remove_from_axes(pt: &mut PivotTable, field: &str) -> Option<PivotField> {
    let mut found = None;
    for list in [&mut pt.rows, &mut pt.columns] {
        while let Some(i) = list.iter().position(|f| f.source_col.eq_ignore_ascii_case(field)) {
            let f = list.remove(i);
            found.get_or_insert(f);
        }
    }
    found
}

fn canonical_source_field(src: &pv::Source, field: &str) -> Result<String> {
    src.col(field).and_then(|c| src.headers.get(c).cloned()).ok_or_else(|| fail(format!("no PivotField named `{field}`")))
}

fn table_meta(s: &Session, si: usize, pt: &PivotTable) -> Result<Json> {
    let d = s.doc()?;
    let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let src = pv::read_source(&d.wb, &pt.source, si).ok();
    let table_range = pt.last_range.map(|r| range_address(&sh.name, r)).unwrap_or(Json::Null);

    let mut fields = Vec::new();
    let headers: Vec<String> = match &src {
        Some(sc) => sc.headers.clone(),
        None => {
            let mut seen = Vec::new();
            for n in pt
                .rows
                .iter()
                .map(|f| &f.source_col)
                .chain(pt.columns.iter().map(|f| &f.source_col))
                .chain(pt.filters.iter().map(|f| &f.source_col))
                .chain(pt.values.iter().map(|v| &v.source_col))
            {
                if !seen.iter().any(|x: &String| x.eq_ignore_ascii_case(n)) {
                    seen.push(n.clone());
                }
            }
            seen
        }
    };

    for h in &headers {
        let row_pos = pt.rows.iter().position(|f| f.source_col.eq_ignore_ascii_case(h));
        let col_pos = pt.columns.iter().position(|f| f.source_col.eq_ignore_ascii_case(h));
        let filt_pos = pt.filters.iter().position(|f| f.source_col.eq_ignore_ascii_case(h));
        let val_pos = pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(h));
        let (orientation, position, axis_field) = if let Some(i) = row_pos {
            (1, i + 1, pt.rows.get(i))
        } else if let Some(i) = col_pos {
            (2, i + 1, pt.columns.get(i))
        } else if let Some(i) = filt_pos {
            (3, i + 1, None)
        } else if let Some(i) = val_pos {
            (4, i + 1, None)
        } else {
            (0, 0, None)
        };
        let filter_entry = filt_pos.and_then(|i| pt.filters.get(i));
        let current_page = match filter_entry.and_then(|f| f.selected.as_ref()) {
            None => "(All)".to_owned(),
            Some(sel) if sel.len() == 1 => sel.first().cloned().unwrap_or_else(|| "(All)".to_owned()),
            Some(_) => "(Multiple Items)".to_owned(),
        };
        let caption = axis_field.and_then(|f| f.caption.clone()).unwrap_or_else(|| h.clone());
        let sort_order = axis_field.map(|f| sort_to_excel(f.sort)).unwrap_or(1);
        let sort_field = axis_field.and_then(|f| f.sort_by.clone()).unwrap_or_else(|| h.clone());
        let subtotal = axis_field.and_then(|f| f.subtotal).unwrap_or(pt.subtotals);
        let repeat_labels = if axis_field.is_some_and(|f| f.repeat_labels) { 2 } else { 1 };
        let number_format = axis_field.and_then(|f| f.number_format.clone()).unwrap_or_else(|| "General".to_owned());
        fields.push(json!({
            "name": h,
            "sourceName": h,
            "caption": caption,
            "orientation": orientation,
            "position": position,
            "sortOrder": sort_order,
            "sortField": sort_field,
            "subtotal": subtotal,
            "repeatLabels": repeat_labels,
            "currentPage": current_page,
            "numberFormat": number_format,
            "isCalc": false,
            "formula": "",
        }));
    }

    for cf in &pt.calculated_fields {
        let val_pos = pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(&cf.name));
        fields.push(json!({
            "name": cf.name,
            "sourceName": cf.name,
            "caption": cf.name,
            "orientation": if val_pos.is_some() { 4 } else { 0 },
            "position": val_pos.map(|i| i + 1).unwrap_or(0),
            "sortOrder": 1,
            "sortField": cf.name,
            "subtotal": false,
            "repeatLabels": 1,
            "currentPage": "(All)",
            "numberFormat": "General",
            "isCalc": true,
            "formula": cf.formula,
        }));
    }

    let row_fields: Vec<&str> = pt.rows.iter().map(|f| f.source_col.as_str()).collect();
    let col_fields: Vec<&str> = pt.columns.iter().map(|f| f.source_col.as_str()).collect();
    let page_fields: Vec<&str> = pt.filters.iter().filter(|f| !in_axes(pt, &f.source_col)).map(|f| f.source_col.as_str()).collect();
    let data_fields: Vec<Json> = pt
        .values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            json!({
                "name": v.name,
                "sourceName": v.source_col,
                "caption": v.name,
                "orientation": 4,
                "position": i + 1,
                "function": func_to_excel(v.func),
                "calculation": show_as_to_excel(v.show_as),
                "numberFormat": v.number_format.as_deref().unwrap_or("General"),
            })
        })
        .collect();

    Ok(json!({
        "id": pt.id,
        "name": pt.name,
        "sheet": sh.name,
        "source": pt.source,
        "records": src.as_ref().map(|s| s.rows.len()).unwrap_or(0),
        "tableRange1": table_range,
        "tableRange2": table_range,
        "rowGrand": pt.grand_totals_rows,
        "columnGrand": pt.grand_totals_cols,
        "enableDrilldown": pt.enable_show_details,
        "tableStyle": pt.style,
        "layout": layout_to_excel(pt.layout),
        "rowHeaderCaption": pt.row_header_caption.as_deref().unwrap_or("Row Labels"),
        "colHeaderCaption": pt.col_header_caption.as_deref().unwrap_or("Column Labels"),
        "nullString": pt.empty_caption.as_deref().unwrap_or(""),
        "fields": fields,
        "rowFields": row_fields,
        "columnFields": col_fields,
        "pageFields": page_fields,
        "dataFields": data_fields,
        "calculatedFields": pt.calculated_fields.iter().map(|c| json!({"name": c.name, "formula": c.formula})).collect::<Vec<_>>(),
    }))
}

pub(super) fn workbook_call(s: &mut Session, args: &Json) -> Result<Json> {
    let p = packet(args)?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| fail("missing pivot workbook op"))?;
    match op {
        "cacheSource" => {
            let id = pivot_id(p)?;
            let d = s.doc()?;
            let pt = d.wb.sheets.iter().flat_map(|sh| &sh.pivots).find(|pt| pt.id == id).ok_or_else(|| fail("PivotCache reference has expired"))?;
            Ok(json!({"source": pt.source}))
        }
        "listCaches" => {
            let d = s.doc()?;
            let mut caches = Vec::new();
            for (si, sh) in d.wb.sheets.iter().enumerate() {
                for pt in &sh.pivots {
                    let records = pv::read_source(&d.wb, &pt.source, si).map(|sc| sc.rows.len()).unwrap_or(0);
                    caches.push(json!({
                        "id": pt.id,
                        "source": pt.source,
                        "records": records,
                        "index": caches.len() + 1,
                    }));
                }
            }
            Ok(Json::Array(caches))
        }
        "validateSource" => {
            let src_val = p.get("source").ok_or_else(|| fail("missing SourceData"))?;
            let source = resolve_source_arg(s, src_val)?;
            let d = s.doc()?;
            let data = pv::read_source(&d.wb, &source, d.wb.active_sheet()).map_err(fail)?;
            Ok(json!({"source": source, "records": data.rows.len()}))
        }
        "createTable" => {
            let src_val = p.get("source").ok_or_else(|| fail("missing SourceData"))?;
            let source = resolve_source_arg(s, src_val)?;
            let (dest, dest_sheet) = resolve_dest_arg(s, p.get("destination"))?;
            if let Some(si) = dest_sheet {
                ensure_unprotected(s, si)?;
                if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.pivots.len() >= MAX_PIVOTS_PER_SHEET) {
                    return Err(fail("worksheet pivot table limit exceeded"));
                }
            }
            let mut cmd_params = json!({"source": source, "destination": dest});
            if let Some(name) = p.get("name").and_then(Json::as_str).filter(|n| !n.trim().is_empty()) {
                if name.len() > 255 || name.contains('\0') {
                    return Err(fail("invalid PivotTable name"));
                }
                cmd_params["name"] = json!(name);
            }
            let out = s.execute("insert.pivotTable", cmd_params)?;
            let id = out.get("id").and_then(Json::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| fail("PivotTable creation failed"))?;
            let d = s.doc()?;
            for (si, sh) in d.wb.sheets.iter().enumerate() {
                if let Some(pt) = sh.pivots.iter().find(|pt| pt.id == id) {
                    return table_meta(s, si, pt);
                }
            }
            Err(fail("created PivotTable not found"))
        }
        "refreshCache" => {
            let target_id = p.get("id").and_then(Json::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            let target_src = p.get("source").and_then(Json::as_str).unwrap_or("").to_owned();
            let matches_pt = |pt: &PivotTable| {
                if target_id > 0 {
                    pt.id == target_id || (!target_src.is_empty() && pt.source.eq_ignore_ascii_case(&target_src))
                } else {
                    !target_src.is_empty() && pt.source.eq_ignore_ascii_case(&target_src)
                }
            };
            {
                let d = s.doc()?;
                for sh in &d.wb.sheets {
                    if sh.is_protected() && sh.pivots.iter().any(matches_pt) {
                        return Err(fail("sheet is protected"));
                    }
                }
            }
            super::super::edit(s, |cx| {
                let mut refreshed = 0usize;
                for si in 0..cx.wb.sheets.len() {
                    let count = cx.wb.sheet(si).map(|sh| sh.pivots.len()).unwrap_or(0);
                    for pi in 0..count {
                        let hit = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).is_some_and(matches_pt);
                        if hit {
                            pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                            refreshed += 1;
                        }
                    }
                }
                cx.structural = refreshed > 0;
                Ok(json!({"refreshed": refreshed}))
            })
        }
        "changeCacheSource" => {
            let target_id = p.get("id").and_then(Json::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            let new_source = resolve_source_arg(s, p.get("source").ok_or_else(|| fail("missing SourceData"))?)?;
            let d = s.doc()?;
            let _ = pv::read_source(&d.wb, &new_source, d.wb.active_sheet()).map_err(fail)?;
            if target_id > 0 {
                let target_sheet = d.wb.sheets.iter().enumerate().find_map(|(si, sh)| sh.pivots.iter().any(|pt| pt.id == target_id).then_some(si));
                let si = target_sheet.ok_or_else(|| fail("PivotCache reference has expired"))?;
                ensure_unprotected(s, si)?;
                s.execute("pivot.changeSource", json!({"pivot": target_id, "source": new_source}))?;
            }
            Ok(json!({"source": new_source}))
        }
        "refreshAll" => {
            {
                let d = s.doc()?;
                for sh in &d.wb.sheets {
                    if sh.is_protected() && !sh.pivots.is_empty() {
                        return Err(fail("sheet is protected"));
                    }
                }
            }
            s.execute("data.refreshAll", json!({}))
        }
        _ => Err(fail("unknown pivot workbook operation")),
    }
}

pub(super) fn sheet_call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p = packet(args)?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| fail("missing pivot sheet op"))?;
    match op {
        "list" => {
            let d = s.doc()?;
            let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
            let list: Vec<Json> =
                sh.pivots.iter().enumerate().map(|(i, pt)| json!({"id": pt.id, "name": pt.name, "source": pt.source, "index": i + 1})).collect();
            Ok(Json::Array(list))
        }
        "containing" => {
            let range_path = p.get("range").ok_or_else(|| fail("missing range"))?;
            let Target::Range(rsi, r) = target(s, range_path)? else {
                return Err(fail("invalid range for PivotTable lookup"));
            };
            if rsi != si {
                return Ok(Json::Null);
            }
            let d = s.doc()?;
            let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
            let Some(pt) = sh.pivots.iter().find(|pt| pt.last_range.is_some_and(|lr| lr.contains(r.start))) else {
                return Ok(Json::Null);
            };
            table_meta(s, si, pt)
        }
        "get" => {
            let id = pivot_id(p)?;
            let pi = find_on_sheet(s, si, id)?;
            let pt = s.doc()?.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).cloned().ok_or_else(|| fail("PivotTable expired"))?;
            table_meta(s, si, &pt)
        }
        "refresh" => {
            ensure_unprotected(s, si)?;
            let id = pivot_id(p)?;
            let pi = find_on_sheet(s, si, id)?;
            super::super::edit(s, |cx| {
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({"refreshed": true}))
            })
        }
        "clear" => {
            ensure_unprotected(s, si)?;
            let id = pivot_id(p)?;
            let pi = find_on_sheet(s, si, id)?;
            super::super::edit(s, |cx| {
                pv::clear_output(&mut cx.wb, si, pi);
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    pt.rows.clear();
                    pt.columns.clear();
                    pt.values.clear();
                    pt.filters.clear();
                    pt.last_range = None;
                }
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({}))
            })
        }
        "setTable" => set_table(s, si, p),
        "addDataField" => add_data_field(s, si, p),
        "addFields" => add_fields(s, si, p),
        "addCalcField" => {
            ensure_unprotected(s, si)?;
            let id = pivot_id(p)?;
            let _ = find_on_sheet(s, si, id)?;
            let name = text_arg(p, "name")?;
            let formula = text_arg(p, "formula")?;
            s.execute("pivot.calculatedField", json!({"pivot": id, "name": name, "formula": formula, "values": false}))
        }
        "getPivotData" => get_pivot_data(s, si, p),
        "setField" => set_field(s, si, p),
        "listItems" => list_items(s, si, p),
        "setItem" => set_item(s, si, p),
        _ => Err(fail("unknown pivot sheet operation")),
    }
}

fn set_table(s: &mut Session, si: usize, p: &Json) -> Result<Json> {
    ensure_unprotected(s, si)?;
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let prop = text_arg(p, "property")?;
    let val = p.get("value").ok_or_else(|| fail("missing PivotTable property value"))?;
    match prop.as_str() {
        "name" => {
            let new_name = val
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty() && n.len() <= 255 && !n.contains('\0'))
                .ok_or_else(|| fail("invalid PivotTable name"))?
                .to_owned();
            let dup = s.doc()?.wb.sheets.iter().any(|sh| sh.pivots.iter().any(|pt| pt.id != id && pt.name.eq_ignore_ascii_case(&new_name)));
            if dup {
                return Err(fail("a PivotTable with that name already exists"));
            }
            super::super::edit(s, |cx| {
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    pt.name = new_name;
                }
                Ok(json!({}))
            })
        }
        "rowGrand" | "columnGrand" | "enableDrilldown" => {
            let b = val.as_bool().ok_or_else(|| fail("boolean PivotTable property required"))?;
            super::super::edit(s, |cx| {
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    match prop.as_str() {
                        "rowGrand" => pt.grand_totals_rows = b,
                        "columnGrand" => pt.grand_totals_cols = b,
                        _ => pt.enable_show_details = b,
                    }
                }
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({}))
            })
        }
        "tableStyle" => {
            let style = val.as_str().filter(|st| st.len() <= 64 && !st.contains('\0')).ok_or_else(|| fail("invalid TableStyle2"))?.to_owned();
            super::super::edit(s, |cx| {
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    pt.style = style;
                }
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({}))
            })
        }
        "rowAxisLayout" => {
            let code = val.as_i64().ok_or_else(|| fail("integer RowAxisLayout required"))?;
            let lay = layout_from_excel(code)?;
            super::super::edit(s, |cx| {
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    pt.layout = lay;
                    if lay == PivotLayout::Tabular {
                        pt.subtotals_top = false;
                    }
                }
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({}))
            })
        }
        "rowHeaderCaption" | "colHeaderCaption" | "nullString" => {
            let t = val.as_str().filter(|t| t.len() <= 255 && !t.contains('\0')).ok_or_else(|| fail("invalid PivotTable caption"))?.to_owned();
            super::super::edit(s, |cx| {
                if let Some(pt) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
                    match prop.as_str() {
                        "rowHeaderCaption" => pt.row_header_caption = (!t.is_empty()).then_some(t),
                        "colHeaderCaption" => pt.col_header_caption = (!t.is_empty()).then_some(t),
                        _ => pt.empty_caption = (!t.is_empty()).then_some(t),
                    }
                }
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                Ok(json!({}))
            })
        }
        "sourceData" => {
            let new_source = resolve_source_arg(s, val)?;
            s.execute("pivot.changeSource", json!({"pivot": id, "source": new_source}))
        }
        _ => Err(fail("unsupported PivotTable property")),
    }
}

fn add_data_field(s: &mut Session, si: usize, p: &Json) -> Result<Json> {
    ensure_unprotected(s, si)?;
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let field = text_arg(p, "field")?;
    let caption = p.get("caption").and_then(Json::as_str).filter(|c| !c.is_empty()).map(str::to_owned);
    if caption.as_ref().is_some_and(|c| c.len() > 255 || c.contains('\0')) {
        return Err(fail("invalid DataField caption"));
    }
    let func_code = p.get("function").and_then(Json::as_i64);
    let func = func_code.map(func_from_excel).transpose()?;

    super::super::edit(s, |cx| {
        let src_str = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).map(|pt| pt.source.clone()).ok_or_else(|| fail("PivotTable expired"))?;
        let src = pv::read_source(&cx.wb, &src_str, si).map_err(fail)?;
        let pt = cx.sheet_mut(si)?.pivots.get_mut(pi).ok_or_else(|| fail("PivotTable expired"))?;
        if pt.values.len() >= pv::MAX_VALUE_FIELDS {
            return Err(fail("too many PivotTable value fields"));
        }
        let is_calc = src.col(&field).is_none() && pt.calculated_fields.iter().any(|c| c.name.eq_ignore_ascii_case(field.trim()));
        let canonical = if is_calc {
            pt.calculated_fields
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(field.trim()))
                .map(|c| c.name.clone())
                .ok_or_else(|| fail("no PivotField"))?
        } else {
            canonical_source_field(&src, &field)?
        };
        let chosen_func = func.unwrap_or_else(|| {
            if is_calc || src.col(&canonical).is_some_and(|c| src.numeric.get(c).copied().unwrap_or(false)) {
                PivotFunc::Sum
            } else {
                PivotFunc::Count
            }
        });
        let base_name = caption.unwrap_or_else(|| auto_value_name(chosen_func, &canonical));
        let final_name = unique_value_name(pt, &base_name, None);
        pt.values.push(PivotValue {
            source_col: canonical,
            func: chosen_func,
            name: final_name.clone(),
            show_as: PivotShowAs::Normal,
            number_format: None,
        });
        pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
        cx.structural = true;
        Ok(json!({"name": final_name}))
    })
}

fn add_fields(s: &mut Session, si: usize, p: &Json) -> Result<Json> {
    ensure_unprotected(s, si)?;
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let add_to_table = p.get("addToTable").and_then(Json::as_bool).unwrap_or(false);
    let parse_names = |key: &str| -> Result<Option<Vec<String>>> {
        let Some(v) = p.get(key).filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let arr = v.as_array().ok_or_else(|| fail("field list must be an array"))?;
        if arr.len() > pv::MAX_AXIS_FIELDS {
            return Err(fail("too many PivotFields"));
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item.as_str().filter(|t| !t.is_empty() && t.len() <= 255).ok_or_else(|| fail("invalid PivotField name"))?;
            out.push(s.to_owned());
        }
        Ok(Some(out))
    };
    let rows = parse_names("rows")?;
    let cols = parse_names("columns")?;
    let pages = parse_names("pages")?;

    super::super::edit(s, |cx| {
        let src_str = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).map(|pt| pt.source.clone()).ok_or_else(|| fail("PivotTable expired"))?;
        let src = pv::read_source(&cx.wb, &src_str, si).map_err(fail)?;
        let pt = cx.sheet_mut(si)?.pivots.get_mut(pi).ok_or_else(|| fail("PivotTable expired"))?;
        if let Some(list) = rows {
            if !add_to_table {
                pt.rows.clear();
            }
            for f in list {
                let name = canonical_source_field(&src, &f)?;
                let existing = remove_from_axes(pt, &name).unwrap_or_else(|| PivotField { source_col: name.clone(), ..Default::default() });
                pt.rows.push(existing);
            }
        }
        if let Some(list) = cols {
            if !add_to_table {
                pt.columns.clear();
            }
            for f in list {
                let name = canonical_source_field(&src, &f)?;
                let existing = remove_from_axes(pt, &name).unwrap_or_else(|| PivotField { source_col: name.clone(), ..Default::default() });
                pt.columns.push(existing);
            }
        }
        if let Some(list) = pages {
            if !add_to_table {
                let rows = &pt.rows;
                let cols = &pt.columns;
                pt.filters.retain(|f| rows.iter().chain(cols.iter()).any(|a| a.source_col.eq_ignore_ascii_case(&f.source_col)));
            }
            for f in list {
                let name = canonical_source_field(&src, &f)?;
                remove_from_axes(pt, &name);
                if !pt.filters.iter().any(|x| x.source_col.eq_ignore_ascii_case(&name)) {
                    pt.filters.push(PivotFilter { source_col: name, selected: None });
                }
            }
        }
        if pt.rows.len() + pt.columns.len() > pv::MAX_AXIS_FIELDS {
            return Err(fail("too many row and column PivotFields"));
        }
        pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
        cx.structural = true;
        Ok(json!({}))
    })
}

fn get_pivot_data(s: &Session, si: usize, p: &Json) -> Result<Json> {
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let pt = sh.pivots.get(pi).ok_or_else(|| fail("PivotTable expired"))?;
    let range = pt.last_range.ok_or_else(|| fail("PivotTable has no rendered report"))?;
    if pt.data_index.cells().is_none() {
        let cells = pv::index_cells(&d.wb, si, pt).map_err(fail)?;
        if !cells.is_empty() {
            pt.data_index.set_cells(cells);
        }
    }
    let df = match p.get("dataField").and_then(Json::as_str).filter(|s| !s.is_empty()) {
        Some(n) => n.to_owned(),
        None => pt.values.first().map(|v| v.name.clone()).ok_or_else(|| fail("PivotTable has no data fields"))?,
    };
    let raw_pairs = p.get("pairs").and_then(Json::as_array).cloned().unwrap_or_default();
    let mut owned_pairs: Vec<(String, String, bool)> = Vec::with_capacity(raw_pairs.len());
    for pair in raw_pairs {
        let arr = pair.as_array().filter(|a| a.len() == 2).ok_or_else(|| fail("invalid GetPivotData pair"))?;
        let f = arr.first().and_then(Json::as_str).ok_or_else(|| fail("invalid GetPivotData field"))?.to_owned();
        let (label, is_bool) = match arr.get(1) {
            Some(Json::Bool(b)) => (if *b { "TRUE" } else { "FALSE" }.to_owned(), true),
            Some(Json::String(st)) => (st.clone(), false),
            Some(Json::Number(n)) => (n.to_string(), false),
            _ => return Err(fail("invalid GetPivotData item")),
        };
        owned_pairs.push((f, label, is_bool));
    }
    let refs: Vec<(&str, &str, bool)> = owned_pairs.iter().map(|(f, l, b)| (f.as_str(), l.as_str(), *b)).collect();
    let cell = pt.data_index.find(&df, &refs).ok_or_else(|| fail("GetPivotData did not match any cell"))?;
    Ok(cell_address(&sh.name, CellRef::new(range.start.row + cell.row, range.start.col + cell.col)))
}

fn set_field(s: &mut Session, si: usize, p: &Json) -> Result<Json> {
    ensure_unprotected(s, si)?;
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let field = text_arg(p, "field")?;
    let is_data = p.get("isData").and_then(Json::as_bool).unwrap_or(false);
    let prop = text_arg(p, "property")?;
    let val = p.get("value").cloned().unwrap_or(Json::Null);

    super::super::edit(s, |cx| {
        let src_str = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).map(|pt| pt.source.clone()).ok_or_else(|| fail("PivotTable expired"))?;
        let src = pv::read_source(&cx.wb, &src_str, si).map_err(fail)?;
        let pre_page = if prop == "currentPage" {
            let page = val.as_str().filter(|t| t.len() <= MAX_TEXT && !t.contains('\0')).ok_or_else(|| fail("invalid CurrentPage"))?.to_owned();
            let canonical = canonical_source_field(&src, &field)?;
            if page.eq_ignore_ascii_case("(All)") || page.is_empty() {
                Some((canonical, None))
            } else {
                let col = src.col(&canonical).ok_or_else(|| fail("field missing in source"))?;
                let labels = pv::distinct_labels(&cx.wb, &src, col, Default::default(), MAX_ITEMS);
                let matched = labels
                    .iter()
                    .find(|l| l.eq_ignore_ascii_case(&page))
                    .cloned()
                    .ok_or_else(|| fail(format!("item `{page}` not found in field `{canonical}`")))?;
                Some((canonical, Some(matched)))
            }
        } else {
            None
        };
        let pt = cx.sheet_mut(si)?.pivots.get_mut(pi).ok_or_else(|| fail("PivotTable expired"))?;

        match prop.as_str() {
            "orientation" => {
                let orient = val.as_i64().ok_or_else(|| fail("integer Orientation required"))?;
                if is_data {
                    if orient == 0 {
                        let idx =
                            pt.values.iter().position(|v| v.name.eq_ignore_ascii_case(&field)).ok_or_else(|| fail("DataField no longer exists"))?;
                        pt.values.remove(idx);
                    } else if orient != 4 {
                        return Err(fail("cannot move a DataField directly to a row/column/page orientation"));
                    }
                } else {
                    let is_calc = src.col(&field).is_none() && pt.calculated_fields.iter().any(|c| c.name.eq_ignore_ascii_case(field.trim()));
                    let canonical = if is_calc {
                        pt.calculated_fields
                            .iter()
                            .find(|c| c.name.eq_ignore_ascii_case(field.trim()))
                            .map(|c| c.name.clone())
                            .ok_or_else(|| fail("no PivotField"))?
                    } else {
                        canonical_source_field(&src, &field)?
                    };
                    match orient {
                        0 => {
                            remove_from_axes(pt, &canonical);
                            pt.filters.retain(|f| !f.source_col.eq_ignore_ascii_case(&canonical));
                            pt.values.retain(|v| !v.source_col.eq_ignore_ascii_case(&canonical));
                        }
                        1 | 2 => {
                            if is_calc {
                                return Err(fail("calculated fields can only be placed in the Values area"));
                            }
                            if pt.rows.len() + pt.columns.len() >= pv::MAX_AXIS_FIELDS && !in_axes(pt, &canonical) {
                                return Err(fail("too many row and column PivotFields"));
                            }
                            let existing = remove_from_axes(pt, &canonical)
                                .unwrap_or_else(|| PivotField { source_col: canonical.clone(), ..Default::default() });
                            if orient == 1 {
                                pt.rows.push(existing);
                            } else {
                                pt.columns.push(existing);
                            }
                            // Drop unfiltered page-filter entry when moving to an axis.
                            pt.filters.retain(|f| !(f.source_col.eq_ignore_ascii_case(&canonical) && f.selected.is_none()));
                        }
                        3 => {
                            if is_calc {
                                return Err(fail("calculated fields can only be placed in the Values area"));
                            }
                            remove_from_axes(pt, &canonical);
                            if !pt.filters.iter().any(|f| f.source_col.eq_ignore_ascii_case(&canonical)) {
                                pt.filters.push(PivotFilter { source_col: canonical, selected: None });
                            }
                        }
                        4 => {
                            if pt.values.len() >= pv::MAX_VALUE_FIELDS {
                                return Err(fail("too many PivotTable value fields"));
                            }
                            let func = if is_calc || src.col(&canonical).is_some_and(|c| src.numeric.get(c).copied().unwrap_or(false)) {
                                PivotFunc::Sum
                            } else {
                                PivotFunc::Count
                            };
                            let name = unique_value_name(pt, &auto_value_name(func, &canonical), None);
                            pt.values.push(PivotValue { source_col: canonical, func, name, show_as: PivotShowAs::Normal, number_format: None });
                        }
                        _ => return Err(fail("invalid PivotField Orientation")),
                    }
                }
            }
            "position" => {
                let pos = val.as_i64().and_then(|n| usize::try_from(n.checked_sub(1)?).ok()).ok_or_else(|| fail("invalid PivotField Position"))?;
                if is_data {
                    let cur = pt.values.iter().position(|v| v.name.eq_ignore_ascii_case(&field)).ok_or_else(|| fail("DataField not found"))?;
                    let item = pt.values.remove(cur);
                    let at = pos.min(pt.values.len());
                    pt.values.insert(at, item);
                } else if let Some(cur) = pt.rows.iter().position(|f| f.source_col.eq_ignore_ascii_case(&field)) {
                    let item = pt.rows.remove(cur);
                    let at = pos.min(pt.rows.len());
                    pt.rows.insert(at, item);
                } else if let Some(cur) = pt.columns.iter().position(|f| f.source_col.eq_ignore_ascii_case(&field)) {
                    let item = pt.columns.remove(cur);
                    let at = pos.min(pt.columns.len());
                    pt.columns.insert(at, item);
                } else if let Some(cur) = pt.filters.iter().position(|f| f.source_col.eq_ignore_ascii_case(&field)) {
                    let item = pt.filters.remove(cur);
                    let at = pos.min(pt.filters.len());
                    pt.filters.insert(at, item);
                } else {
                    return Err(fail("PivotField is hidden and has no position"));
                }
            }
            "caption" => {
                let cap = val
                    .as_str()
                    .filter(|t| !t.trim().is_empty() && t.len() <= 255 && !t.contains('\0'))
                    .ok_or_else(|| fail("invalid PivotField Caption"))?
                    .to_owned();
                if is_data {
                    let cur = pt.values.iter().position(|v| v.name.eq_ignore_ascii_case(&field)).ok_or_else(|| fail("DataField not found"))?;
                    let new_name = unique_value_name(pt, &cap, Some(cur));
                    if let Some(v) = pt.values.get_mut(cur) {
                        v.name = new_name.clone();
                    }
                    pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                    cx.structural = true;
                    return Ok(json!({"name": new_name}));
                } else if let Some(f) = pt.rows.iter_mut().chain(pt.columns.iter_mut()).find(|f| f.source_col.eq_ignore_ascii_case(&field)) {
                    f.caption = Some(cap);
                } else {
                    return Err(fail("Caption can only be set on an active Row, Column, or Data PivotField"));
                }
            }
            "function" => {
                let func = func_from_excel(val.as_i64().ok_or_else(|| fail("integer Function required"))?)?;
                let cur = if is_data {
                    pt.values.iter().position(|v| v.name.eq_ignore_ascii_case(&field))
                } else {
                    pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(&field))
                }
                .ok_or_else(|| fail("Function applies only to a DataField"))?;
                let was_auto = pt.values.get(cur).is_some_and(|v| v.name.eq_ignore_ascii_case(&auto_value_name(v.func, &v.source_col)));
                let src_col = pt.values.get(cur).map(|v| v.source_col.clone()).unwrap_or_default();
                let new_name = if was_auto { Some(unique_value_name(pt, &auto_value_name(func, &src_col), Some(cur))) } else { None };
                let final_name = if let Some(v) = pt.values.get_mut(cur) {
                    v.func = func;
                    if let Some(n) = new_name {
                        v.name = n;
                    }
                    v.name.clone()
                } else {
                    field.clone()
                };
                pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
                cx.structural = true;
                return Ok(json!({"name": final_name}));
            }
            "calculation" => {
                let show_as = show_as_from_excel(val.as_i64().ok_or_else(|| fail("integer Calculation required"))?)?;
                let cur = if is_data {
                    pt.values.iter().position(|v| v.name.eq_ignore_ascii_case(&field))
                } else {
                    pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(&field))
                }
                .ok_or_else(|| fail("Calculation applies only to a DataField"))?;
                if let Some(v) = pt.values.get_mut(cur) {
                    v.show_as = show_as;
                }
            }
            "numberFormat" => {
                let nf = val.as_str().filter(|t| t.len() <= 255 && !t.contains('\0')).ok_or_else(|| fail("invalid NumberFormat"))?.to_owned();
                let nf_opt = (!nf.is_empty() && !nf.eq_ignore_ascii_case("General")).then_some(nf);
                if is_data {
                    let v = pt.values.iter_mut().find(|v| v.name.eq_ignore_ascii_case(&field)).ok_or_else(|| fail("DataField not found"))?;
                    v.number_format = nf_opt;
                } else if let Some(v) = pt.values.iter_mut().find(|v| v.source_col.eq_ignore_ascii_case(&field)) {
                    v.number_format = nf_opt;
                } else if let Some(f) = pt.rows.iter_mut().chain(pt.columns.iter_mut()).find(|f| f.source_col.eq_ignore_ascii_case(&field)) {
                    f.number_format = nf_opt;
                } else {
                    return Err(fail("NumberFormat requires an active PivotField"));
                }
            }
            "currentPage" => {
                if let Some((canonical, matched)) = pre_page {
                    if let Some(matched) = matched {
                        if let Some(f) = pt.filters.iter_mut().find(|f| f.source_col.eq_ignore_ascii_case(&canonical)) {
                            f.selected = Some(vec![matched]);
                        } else {
                            pt.filters.push(PivotFilter { source_col: canonical, selected: Some(vec![matched]) });
                        }
                    } else if let Some(f) = pt.filters.iter_mut().find(|f| f.source_col.eq_ignore_ascii_case(&canonical)) {
                        f.selected = None;
                    }
                }
            }
            "clearFilters" => {
                let canonical = canonical_source_field(&src, &field)?;
                if let Some(i) = pt.filters.iter().position(|f| f.source_col.eq_ignore_ascii_case(&canonical)) {
                    if in_axes(pt, &canonical) {
                        pt.filters.remove(i);
                    } else if let Some(f) = pt.filters.get_mut(i) {
                        f.selected = None;
                    }
                }
            }
            "subtotal" => {
                let b = val.as_bool().ok_or_else(|| fail("boolean subtotal required"))?;
                let f = pt
                    .rows
                    .iter_mut()
                    .chain(pt.columns.iter_mut())
                    .find(|f| f.source_col.eq_ignore_ascii_case(&field))
                    .ok_or_else(|| fail("Subtotals require a Row or Column PivotField"))?;
                f.subtotal = Some(b);
            }
            "repeatLabels" => {
                let code = val.as_i64().ok_or_else(|| fail("integer RepeatLabels required"))?;
                let repeat = match code {
                    2 => true,
                    1 => false,
                    _ => return Err(fail("RepeatLabels must be xlRepeatLabels (2) or xlDoNotRepeatLabels (1)")),
                };
                let f = pt
                    .rows
                    .iter_mut()
                    .chain(pt.columns.iter_mut())
                    .find(|f| f.source_col.eq_ignore_ascii_case(&field))
                    .ok_or_else(|| fail("RepeatLabels requires a Row or Column PivotField"))?;
                f.repeat_labels = repeat;
            }
            "autoSort" => {
                let order = sort_from_excel(val.get("order").and_then(Json::as_i64).ok_or_else(|| fail("invalid AutoSort order"))?)?;
                let by_raw = val.get("by").and_then(Json::as_str).unwrap_or("");
                let sort_by = if by_raw.is_empty() || by_raw.eq_ignore_ascii_case(&field) {
                    None
                } else {
                    Some(
                        pt.values
                            .iter()
                            .find(|v| v.name.eq_ignore_ascii_case(by_raw) || v.source_col.eq_ignore_ascii_case(by_raw))
                            .map(|v| v.name.clone())
                            .ok_or_else(|| fail(format!("AutoSort field `{by_raw}` is not in Values")))?,
                    )
                };
                let f = pt
                    .rows
                    .iter_mut()
                    .chain(pt.columns.iter_mut())
                    .find(|f| f.source_col.eq_ignore_ascii_case(&field))
                    .ok_or_else(|| fail("AutoSort requires a Row or Column PivotField"))?;
                f.sort = order;
                f.sort_by = sort_by;
                f.sort_scope.clear();
            }
            _ => return Err(fail("unsupported PivotField property")),
        }

        pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
        cx.structural = true;
        Ok(json!({}))
    })
}

fn list_items(s: &Session, si: usize, p: &Json) -> Result<Json> {
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let field = text_arg(p, "field")?;
    let d = s.doc()?;
    let pt = d.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).ok_or_else(|| fail("PivotTable expired"))?;
    let src = pv::read_source(&d.wb, &pt.source, si).map_err(fail)?;
    let canonical = canonical_source_field(&src, &field)?;
    let col = src.col(&canonical).ok_or_else(|| fail("field missing in source"))?;
    let axis = pt.rows.iter().chain(pt.columns.iter()).find(|f| f.source_col.eq_ignore_ascii_case(&canonical));
    let date_group = axis.map(|f| f.date_group).unwrap_or_default();
    let labels = pv::distinct_labels(&d.wb, &src, col, date_group, MAX_ITEMS);
    let filter_sel = pt.filters.iter().find(|f| f.source_col.eq_ignore_ascii_case(&canonical)).and_then(|f| f.selected.as_ref());

    let mut out = Vec::with_capacity(labels.len());
    for (idx, label) in labels.iter().enumerate() {
        let visible = filter_sel.is_none_or(|sel| sel.iter().any(|x| x.eq_ignore_ascii_case(label)));
        let show_detail = axis.is_none_or(|f| !f.collapsed_items.iter().any(|x| x.eq_ignore_ascii_case(label)));
        let caption =
            axis.and_then(|f| f.item_captions.iter().find(|(k, _)| k.eq_ignore_ascii_case(label)).map(|(_, c)| c.as_str())).unwrap_or(label.as_str());
        out.push(json!({
            "name": label,
            "caption": caption,
            "visible": visible,
            "showDetail": show_detail,
            "position": idx + 1,
        }));
    }
    Ok(Json::Array(out))
}

fn set_item(s: &mut Session, si: usize, p: &Json) -> Result<Json> {
    ensure_unprotected(s, si)?;
    let id = pivot_id(p)?;
    let pi = find_on_sheet(s, si, id)?;
    let field = text_arg(p, "field")?;
    let item = text_arg(p, "item")?;
    let prop = text_arg(p, "property")?;
    let val = p.get("value").ok_or_else(|| fail("missing PivotItem property value"))?;

    super::super::edit(s, |cx| {
        let src_str = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).map(|pt| pt.source.clone()).ok_or_else(|| fail("PivotTable expired"))?;
        let src = pv::read_source(&cx.wb, &src_str, si).map_err(fail)?;
        let canonical = canonical_source_field(&src, &field)?;
        let col = src.col(&canonical).ok_or_else(|| fail("field missing in source"))?;
        let date_group = cx
            .wb
            .sheet(si)
            .and_then(|sh| sh.pivots.get(pi))
            .and_then(|pt| pt.rows.iter().chain(pt.columns.iter()).find(|f| f.source_col.eq_ignore_ascii_case(&canonical)))
            .map(|f| f.date_group)
            .unwrap_or_default();
        let all_labels = pv::distinct_labels(&cx.wb, &src, col, date_group, MAX_ITEMS);
        let matched =
            all_labels.iter().find(|l| l.eq_ignore_ascii_case(&item)).cloned().ok_or_else(|| fail(format!("PivotItem `{item}` not found")))?;

        let pt = cx.sheet_mut(si)?.pivots.get_mut(pi).ok_or_else(|| fail("PivotTable expired"))?;
        match prop.as_str() {
            "visible" => {
                let want = val.as_bool().ok_or_else(|| fail("boolean Visible required"))?;
                let fi = pt.filters.iter().position(|f| f.source_col.eq_ignore_ascii_case(&canonical));
                let mut selected: Vec<String> = match fi.and_then(|i| pt.filters.get(i)).and_then(|f| f.selected.as_ref()) {
                    Some(sel) => sel.clone(),
                    None => all_labels.clone(),
                };
                if want {
                    if !selected.iter().any(|x| x.eq_ignore_ascii_case(&matched)) {
                        selected.push(matched);
                    }
                } else {
                    selected.retain(|x| !x.eq_ignore_ascii_case(&matched));
                    if selected.is_empty() {
                        return Err(fail("Unable to set the Visible property of the PivotItem class (at least one item must remain visible)"));
                    }
                }
                let all_selected = all_labels.iter().all(|l| selected.iter().any(|s| s.eq_ignore_ascii_case(l)));
                match (fi, all_selected) {
                    (Some(i), true) => {
                        if in_axes(pt, &canonical) {
                            pt.filters.remove(i);
                        } else if let Some(f) = pt.filters.get_mut(i) {
                            f.selected = None;
                        }
                    }
                    (Some(i), false) => {
                        if let Some(f) = pt.filters.get_mut(i) {
                            f.selected = Some(selected);
                        }
                    }
                    (None, false) => pt.filters.push(PivotFilter { source_col: canonical, selected: Some(selected) }),
                    (None, true) => {}
                }
            }
            "showDetail" => {
                let expand = val.as_bool().ok_or_else(|| fail("boolean ShowDetail required"))?;
                let f = pt
                    .rows
                    .iter_mut()
                    .chain(pt.columns.iter_mut())
                    .find(|f| f.source_col.eq_ignore_ascii_case(&canonical))
                    .ok_or_else(|| fail("ShowDetail requires a Row or Column PivotField"))?;
                if expand {
                    f.collapsed_items.retain(|x| !x.eq_ignore_ascii_case(&matched));
                } else if !f.collapsed_items.iter().any(|x| x.eq_ignore_ascii_case(&matched)) {
                    f.collapsed_items.push(matched);
                }
            }
            "caption" => {
                let cap = val
                    .as_str()
                    .filter(|t| !t.trim().is_empty() && t.len() <= 255 && !t.contains('\0'))
                    .ok_or_else(|| fail("invalid PivotItem Caption"))?
                    .to_owned();
                let f = pt
                    .rows
                    .iter_mut()
                    .chain(pt.columns.iter_mut())
                    .find(|f| f.source_col.eq_ignore_ascii_case(&canonical))
                    .ok_or_else(|| fail("Caption requires a Row or Column PivotField"))?;
                if let Some(slot) = f.item_captions.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&matched)) {
                    slot.1 = cap;
                } else {
                    f.item_captions.push((matched, cap));
                }
            }
            _ => return Err(fail("unsupported PivotItem property")),
        }

        pv::refresh(&mut cx.wb, si, pi, false).map_err(fail)?;
        cx.structural = true;
        Ok(json!({}))
    })
}
