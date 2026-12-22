use super::range_query;
use super::{EngineError, Json, RangeRef, Result, Session, Target, bad, json, target};
pub(super) fn call(s: &mut Session, si: usize, r: RangeRef, method: &str, args: &Json) -> Result<Json> {
    let p = args
        .as_array()
        .and_then(|a| if a.len() == 1 { a.first() } else { None })
        .filter(|p| p.is_object())
        .ok_or_else(|| bad("host/sync", "invalid range arguments"))?;
    match method {
        "find" => range_query::find(s, si, r, p),
        "currentregion" => {
            if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.is_protected()) {
                return Err(bad("host/sync", "CurrentRegion cannot be used on a protected sheet"));
            }
            let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
            range_query::address(s, si, crate::selection::current_region(sh, r.start))
        }
        "specialcells" => range_query::special(s, si, r, p),
        "size" => {
            let rows = match p.get("property").and_then(Json::as_str) {
                Some("rowheight") => true,
                Some("columnwidth") => false,
                _ => return Err(bad("host/sync", "invalid size property")),
            };
            let v = p.get("value").and_then(Json::as_f64).filter(|n| n.is_finite()).ok_or_else(|| bad("host/sync", "invalid size"))?;
            let params = if rows {
                json!({"sheet":si,"rows":format!("{}:{}",r.start.row+1,r.end.row+1),"points":v})
            } else {
                json!({"sheet":si,"cols":r.a1(),"chars":v})
            };
            s.execute(if rows { "home.rowHeight" } else { "home.columnWidth" }, params)
        }
        "autofit" => {
            let rows = p.get("rows").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "invalid AutoFit axis"))?;
            s.execute(
                if rows { "home.autofitRowHeight" } else { "home.autofitColumnWidth" },
                if rows { json!({"sheet":si,"rows":r.a1()}) } else { json!({"sheet":si,"cols":r.a1()}) },
            )
        }
        "insert" | "delete" => {
            let shift = match (method, p.get("shift").and_then(Json::as_i64)) {
                (_, Some(0)) => "row",
                (_, Some(1)) => "column",
                ("insert", Some(-4121)) => "down",
                ("insert", Some(-4161)) => "right",
                ("delete", Some(-4162)) => "up",
                ("delete", Some(-4159)) => "left",
                _ => return Err(bad("host/sync", "invalid shift direction")),
            };
            s.execute(if method == "insert" { "home.insertCells" } else { "home.deleteCells" }, json!({"sheet":si,"range":r.a1(),"shift":shift}))
        }
        "copy" | "cut" => copy(s, si, r, method, p),
        "pastespecial" => {
            let what = match p.get("paste").and_then(Json::as_i64) {
                Some(-4104) => "all",
                Some(-4123) => "formulas",
                Some(-4163) => "values",
                Some(-4122) => "formats",
                Some(-4144) => "comments",
                Some(6) => "validation",
                Some(7) => "allExceptBorders",
                Some(8) => "columnWidths",
                Some(11) => "formulasAndNumberFormats",
                Some(12) => "valuesAndNumberFormats",
                _ => return Err(bad("host/sync", "unsupported paste mode")),
            };
            let operation = match p.get("operation").and_then(Json::as_i64) {
                Some(-4142) => "none",
                Some(2) => "add",
                Some(3) => "subtract",
                Some(4) => "multiply",
                Some(5) => "divide",
                _ => return Err(bad("host/sync", "invalid paste operation")),
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(clip) = s.clipboard.clone().filter(|c| c.cut && c.doc_uid != s.doc().map(|d| d.uid).unwrap_or(0)) {
                if what != "all" || operation != "none" || p.get("skipBlanks") == Some(&json!(true)) || p.get("transpose") == Some(&json!(true)) {
                    return Err(bad("host/sync", "cross-workbook Cut requires Paste All without options"));
                }
                let source = s.documents().iter().find(|d| d.uid == clip.doc_uid).ok_or_else(|| bad("host/sync", "Cut source closed"))?;
                if !std::sync::Arc::ptr_eq(&source.wb, &clip.wb) {
                    return Err(bad("host/sync", "Cut source changed"));
                }
                let sh = source.wb.sheet(clip.sheet).ok_or(EngineError::NoDocument)?;
                let name = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.name.clone();
                let id = s.doc()?.uid;
                let path = |name: &str, range: RangeRef| json!([{"p":"workbook"},{"p":"worksheets"},{"m":"getItem","a":[name]},{"m":"getRange","a":[range.a1()]}]);
                let input = json!({"source":{"book":clip.doc_uid.to_string(),"path":path(&sh.name,clip.range)},"destination":{"book":id.to_string(),"path":path(&name,r)},"skipDestinationEvent":true});
                super::transfers::cut(s, &input)?;
                s.clipboard = None;
                let end = r
                    .start
                    .offset(i64::from(clip.range.height()) - 1, i64::from(clip.range.width()) - 1)
                    .ok_or_else(|| bad("host/sync", "Cut outside worksheet"))?;
                return Ok(json!({"pasted":RangeRef::new(r.start,end).a1()}));
            }
            let selection = s.doc()?.selection.clone();
            // The command tiles a source block only when the destination selection is supplied.
            // Temporarily supply this Range without changing the user's selection or active sheet.
            s.doc_mut()?.selection = crate::Selection::range(r);
            let out = s.execute(
                "edit.pasteSpecial",
                json!({"sheet":si,"what":what,"operation":operation,"skipBlanks":p.get("skipBlanks"),"transpose":p.get("transpose")}),
            );
            s.doc_mut()?.selection = selection;
            out
        }
        "sort" => sort(s, si, r, p),
        "autofilter" => filter(s, si, r, p),
        _ => Err(bad("host/sync", "unsupported range operation")),
    }
}
fn copy(s: &mut Session, si: usize, r: RangeRef, method: &str, p: &Json) -> Result<Json> {
    if r.count() > 1_000_000 && !r.is_full_cols() && !r.is_full_rows() {
        return Err(bad("host/sync", "copy range exceeds one million cells"));
    }
    let dest = p.get("destination").filter(|v| !v.is_null()).map(|path| target(s, path)).transpose()?;
    let dest = match dest {
        Some(Target::Range(sheet, range)) => Some((sheet, range)),
        None => None,
        _ => return Err(bad("host/sync", "Destination must be a Range")),
    };
    if let Some((_, dest)) = dest {
        let end = dest.start.offset(i64::from(r.height()) - 1, i64::from(r.width()) - 1);
        if end.is_none() {
            return Err(bad("host/sync", "copy destination outside worksheet"));
        }
    }
    let old_clip = s.clipboard.clone();
    let old_selection = s.doc()?.selection.clone();
    let result = (|| {
        s.execute(if method == "cut" { "edit.cut" } else { "edit.copy" }, json!({"sheet":si,"range":r.a1()}))?;
        if let Some((sheet, at)) = dest {
            s.execute("edit.pasteSpecial", json!({"sheet":sheet,"at":at.start.a1(),"what":"all"}))
        } else {
            Ok(json!({}))
        }
    })();
    if dest.is_some() {
        s.clipboard = old_clip;
        s.doc_mut()?.selection = old_selection;
    }
    result
}
fn sort(s: &mut Session, si: usize, mut r: RangeRef, p: &Json) -> Result<Json> {
    if r.is_single() {
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        r = crate::selection::current_region(sh, r.start);
    }
    let orientation = p.get("orientation").and_then(Json::as_i64).unwrap_or(2);
    if !matches!(orientation, 1 | 2) {
        return Err(bad("host/sync", "invalid sort orientation"));
    }
    let mut keys = Vec::new();
    for k in p
        .get("keys")
        .and_then(Json::as_array)
        .filter(|k| !k.is_empty() && k.len() <= 3)
        .ok_or_else(|| bad("host/sync", "sort requires one to three keys"))?
    {
        let key = k.get("key").ok_or_else(|| bad("host/sync", "missing key"))?;
        let at = if let Some(path) = key.get("path") {
            match target(s, path)? {
                Target::Range(sheet, key) if sheet == si => key.start,
                _ => return Err(bad("host/sync", "key is on another sheet")),
            }
        } else {
            key.get("address")
                .and_then(Json::as_str)
                .and_then(RangeRef::parse)
                .map(|r| r.start)
                .ok_or_else(|| bad("host/sync", "invalid sort key"))?
        };
        if !r.contains(at) {
            return Err(bad("host/sync", "sort key outside range"));
        }
        let order = match k.get("order").and_then(Json::as_i64) {
            Some(1) => "asc",
            Some(2) => "desc",
            _ => return Err(bad("host/sync", "invalid sort order")),
        };
        keys.push(if orientation == 2 { json!({"column":at.col-r.start.col,"order":order}) } else { json!({"row":at.row+1,"order":order}) });
    }
    let mut params = json!({"sheet":si,"range":r.a1(),"keys":keys,"orientation":if orientation==2{"rows"}else{"columns"},"matchCase":p.get("matchCase").and_then(Json::as_bool).unwrap_or(false)});
    match p.get("header").and_then(Json::as_i64).unwrap_or(2) {
        1 => params["header"] = json!(true),
        2 => params["header"] = json!(false),
        0 => {}
        _ => return Err(bad("host/sync", "invalid header option")),
    }
    s.execute("data.sort", params)
}
fn criterion(v: &Json) -> (String, String) {
    let text = super::super::edit::json_to_input(v);
    for op in ["<>", ">=", "<=", "=", ">", "<"] {
        if let Some(value) = text.strip_prefix(op) {
            return (op.into(), value.into());
        }
    }
    ("=".into(), text)
}
fn filter(s: &mut Session, si: usize, mut r: RangeRef, p: &Json) -> Result<Json> {
    let field = p.get("field").and_then(Json::as_u64).ok_or_else(|| bad("host/sync", "invalid filter field"))?;
    if r.is_single() {
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        r = crate::selection::current_region(sh, r.start);
    }
    let table_uid = s.doc()?.wb.sheet(si).and_then(|sh| sh.tables.iter().find(|t| t.range == r)).map(|t| t.uid.get());
    if field == 0 {
        if let Some(uid) = table_uid {
            return super::tables::toggle(s, si, uid);
        }
        return s.execute("data.filter", json!({"sheet":si,"range":r.a1()}));
    }
    if field > u64::from(r.width()) {
        return Err(bad("host/sync", "filter field outside range"));
    }
    let c1 = p.get("criteria1").unwrap_or(&Json::Null);
    let c2 = p.get("criteria2").unwrap_or(&Json::Null);
    let op = p.get("operator").and_then(Json::as_i64).unwrap_or(0);
    if c2.is_array() {
        return Err(bad("host/sync", "date grouping array criteria are not supported"));
    }
    let mut params = json!({"sheet":si,"column":field-1});
    if c1.is_null() && c2.is_null() {
        params["clear"] = json!(true);
    } else if c1.is_array() || op == 7 {
        if op != 7 || !c2.is_null() {
            return Err(bad("host/sync", "array criteria require xlFilterValues"));
        }
        params["values"] = if c1.is_array() { c1.clone() } else { json!([c1]) };
        params["blanks"] = json!(c1.as_array().is_some_and(|a| a.iter().any(|v| v == "=" || v == "")));
    } else if matches!(op, 3..=6) {
        let count = super::super::edit::json_to_input(c1)
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0 && *n <= 1_000_000)
            .ok_or_else(|| bad("host/sync", "invalid top filter count"))?;
        params["top"] = json!({"count":count,"bottom":matches!(op,4|6),"percent":matches!(op,5|6)});
    } else {
        if !matches!(op, 0..=2) {
            return Err(bad("host/sync", "unsupported filter operator"));
        }
        let (cmp, value) = criterion(c1);
        params["custom"] = json!({"op":cmp,"value":value});
        if !c2.is_null() {
            let (cmp, value) = criterion(c2);
            params["custom"]["op2"] = json!(cmp);
            params["custom"]["value2"] = json!(value);
            params["custom"]["and"] = json!(op != 2);
        }
    }
    if let Some(uid) = table_uid {
        return s.grouped("VBA table filter", |s| super::tables::filter(s, si, uid, Some(params), false));
    }
    let existing = s.doc()?.wb.sheet(si).and_then(|sh| sh.autofilter.as_ref()).map(|a| a.range);
    if existing != Some(r) {
        if existing.is_some() {
            s.execute("data.filter", json!({"sheet":si,"range":r.a1()}))?;
        }
        s.execute("data.filter", json!({"sheet":si,"range":r.a1()}))?;
    }
    s.execute("data.filterBy", params)
}
