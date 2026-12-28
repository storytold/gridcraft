//! VBA object collections over the same workbook and commands as the UI.
use super::{EngineError, Json, Result, Session, bad, json, quote_sheet};
use gridcraft_model::{DefinedName, FilterCriterion};
fn name_json(s: &Session, n: &DefinedName) -> Result<Json> {
    Ok(
        json!({"name":n.name,"sheet":n.scope.and_then(|i|s.doc().ok()?.wb.sheet(i)).map(|sh|sh.name.as_str()),"refersTo":format!("={}",n.formula),"visible":!n.hidden,"comment":n.comment}),
    )
}
fn user_name(n: &DefinedName) -> bool {
    // Internal names carry runtime/form settings; exposing them would let macros replace their own host state.
    super::super::stash::item_key(&n.name).is_none()
}
fn scope(s: &Session, p: &Json) -> Result<Option<usize>> {
    match p.get("sheet") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(name)) => s.doc()?.wb.sheet_index(name).map(Some).ok_or_else(|| bad("host/sync", "no such name scope")),
        _ => Err(bad("host/sync", "invalid name scope")),
    }
}
pub(super) fn names(s: &mut Session, method: &str, args: &Json) -> Result<Json> {
    let args = args.as_array().ok_or_else(|| bad("host/sync", "invalid name arguments"))?;
    if method == "namesList" {
        if !args.is_empty() {
            return Err(bad("host/sync", "unexpected name arguments"));
        }
        let names = &s.doc()?.wb.names;
        if names.len() > 65_536 {
            return Err(bad("host/sync", "too many defined names"));
        }
        let mut budget = 8usize << 20;
        let mut out = Vec::new();
        for n in names.iter().filter(|n| user_name(n)) {
            let cost = n.name.len().saturating_add(n.formula.len()).saturating_add(n.comment.len()).saturating_mul(6).saturating_add(256);
            budget = budget.checked_sub(cost).ok_or_else(|| bad("host/sync", "names response exceeds 8 MiB"))?;
            out.push(name_json(s, n)?);
        }
        return Ok(json!(out));
    }
    let p = args.first().filter(|_| args.len() == 1).ok_or_else(|| bad("host/sync", "expected one name argument"))?;
    let raw =
        p.get("name").and_then(Json::as_str).filter(|n| !n.is_empty() && n.len() <= 1024).ok_or_else(|| bad("host/sync", "invalid defined name"))?;
    let (sc, name) = if method == "nameResolve" {
        if let Some((sheet, name)) = raw.rsplit_once('!') {
            let sheet = sheet.trim_matches('\'').replace("''", "'");
            (Some(s.doc()?.wb.sheet_index(&sheet).ok_or_else(|| bad("host/sync", "no such sheet"))?), name)
        } else {
            (scope(s, p)?, raw)
        }
    } else {
        (scope(s, p)?, raw)
    };
    if super::super::stash::item_key(name).is_some() {
        return Err(bad("host/sync", "reserved host name"));
    }
    if method == "nameResolve" {
        let wb = &s.doc()?.wb;
        let n = wb
            .names
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name) && n.scope == sc)
            .or_else(|| if raw.contains('!') { None } else { wb.names.iter().find(|n| n.name.eq_ignore_ascii_case(name) && n.scope.is_none()) })
            .ok_or_else(|| bad("host/sync", "defined name does not exist"))?;
        return name_json(s, n);
    }
    let scope_name = sc.and_then(|i| s.doc().ok()?.wb.sheet(i)).map(|sh| sh.name.clone()).unwrap_or_else(|| "Workbook".into());
    match method {
        "namePut" => {
            if s.doc()?.wb.names.len() >= 65_536 && !s.doc()?.wb.names.iter().any(|n| n.name.eq_ignore_ascii_case(name) && n.scope == sc) {
                return Err(bad("host/sync", "too many defined names"));
            }
            let refers = p
                .get("refersTo")
                .and_then(Json::as_str)
                .filter(|s| s.len() <= 65_536 && s.starts_with('='))
                .ok_or_else(|| bad("host/sync", "RefersTo must be a formula of at most 65536 bytes"))?;
            let comment =
                p.get("comment").and_then(Json::as_str).filter(|s| s.len() <= 65_536).ok_or_else(|| bad("host/sync", "invalid name comment"))?;
            let visible = p.get("visible").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "invalid name visibility"))?;
            s.execute(
                "formulas.defineName",
                json!({"name":name,"scope":scope_name,"sheetScope":sc.is_some(),"refersTo":refers,"comment":comment,"hidden":!visible}),
            )?;
            let n = s.doc()?.wb.names.iter().find(|n| n.name.eq_ignore_ascii_case(name) && n.scope == sc).ok_or(EngineError::NoDocument)?;
            name_json(s, n)
        }
        "nameDelete" => s.execute("formulas.deleteName", json!({"name":name,"scope":scope_name,"sheetScope":sc.is_some()})),
        _ => Err(bad("host/sync", "unknown names operation")),
    }
}
pub(super) fn filter_json(c: Option<&FilterCriterion>) -> Json {
    match c {
        None => json!({"on":false,"operator":0}),
        Some(FilterCriterion::Values { values, blanks, .. }) => {
            let mut values = values.clone();
            if *blanks {
                values.push("=".into());
            }
            json!({"on":true,"operator":7,"criteria1":values})
        }
        Some(FilterCriterion::Custom { a, b, and }) => {
            json!({"on":true,"operator":if b.is_none(){0}else if *and{1}else{2},"criteria1":format!("{}{}",a.0,a.1),"criteria2":b.as_ref().map(|b|format!("{}{}",b.0,b.1))})
        }
        Some(FilterCriterion::Top10 { bottom, percent, count }) => {
            json!({"on":true,"operator":match(bottom,percent){(false,false)=>3,(false,true)=>5,(true,false)=>4,(true,true)=>6},"criteria1":count.to_string()})
        }
        Some(FilterCriterion::FillColor(_)) => json!({"on":true,"operator":8}),
        Some(FilterCriterion::FontColor(_)) => json!({"on":true,"operator":9}),
        Some(FilterCriterion::Icon { .. }) => json!({"on":true,"operator":10}),
        Some(FilterCriterion::AboveAverage(_)) => json!({"on":true,"operator":11}),
    }
}
pub(super) fn filters(s: &mut Session, si: usize, method: &str, args: &Json) -> Result<Json> {
    if args.as_array().is_none_or(|a| !a.is_empty()) {
        return Err(bad("host/sync", "unexpected filter arguments"));
    }
    let af = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.autofilter.clone();
    if method == "filterInfo" {
        let Some(af) = af else { return Ok(Json::Null) };
        let mut budget = (8usize << 20)
            .checked_sub((af.range.width() as usize).saturating_mul(128))
            .ok_or_else(|| bad("host/sync", "filter response exceeds 8 MiB"))?;
        for (_, criterion) in &af.criteria {
            let text = match criterion {
                FilterCriterion::Values { values, .. } => values
                    .iter()
                    .try_fold(0usize, |n, s| n.checked_add(s.len().saturating_mul(6).saturating_add(32)))
                    .ok_or_else(|| bad("host/sync", "filter response exceeds 8 MiB"))?,
                FilterCriterion::Custom { a, b, .. } => {
                    a.0.len()
                        .saturating_add(a.1.len())
                        .saturating_add(b.as_ref().map_or(0, |b| b.0.len().saturating_add(b.1.len())))
                        .saturating_mul(6)
                }
                _ => 128,
            };
            budget = budget.checked_sub(text).ok_or_else(|| bad("host/sync", "filter response exceeds 8 MiB"))?;
        }
        let sheet = &s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.name;
        return Ok(
            json!({"range":format!("{}!{}",quote_sheet(sheet),af.range.a1()),"filterMode":!af.criteria.is_empty(),"filters":(0..af.range.width()).map(|col|filter_json(af.criteria.iter().find(|(i,_)|*i==col).map(|(_,c)|c))).collect::<Vec<_>>()}),
        );
    }
    if method == "removeautofilter" && af.is_none() {
        return Ok(Json::Null);
    }
    let af = af.ok_or_else(|| bad("host/sync", "worksheet has no AutoFilter"))?;
    if method == "showalldata" && af.criteria.is_empty() {
        return Err(bad("host/sync", "no active filter to clear"));
    }
    match method {
        "showalldata" => s.execute("data.clearFilter", json!({"sheet":si})),
        "reapplyfilter" => s.execute("data.reapply", json!({"sheet":si})),
        "removeautofilter" => {
            crate::cmd::refuse_unless_allowed(s, si, "Filtering", |p| p.autofilter)?;
            super::super::edit(s, |cx| {
                let sh = cx.sheet_mut(si)?;
                let rows: Vec<_> = sh.rows.keys().copied().filter(|r| sh.is_row_filtered(*r)).collect();
                sh.autofilter = None;
                for row in rows {
                    if let Some(info) = sh.rows.get_mut(&row) {
                        info.hidden = false;
                    }
                }
                cx.structural = true;
                Ok(Json::Null)
            })
        }
        _ => Err(bad("host/sync", "unknown filter operation")),
    }
}
