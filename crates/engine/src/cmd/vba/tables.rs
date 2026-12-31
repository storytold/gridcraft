//! ListObject bridge over the native table model and checked editing commands.
use super::{EngineError, Json, RangeRef, Result, Session, Target, bad, json, quote_sheet, target};
use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS};
use gridcraft_model::{AutoFilter, Table, TableColumn, TotalsFn};
const MAX_CELLS: u64 = 100_000;
fn id(p: &Json) -> Result<u64> {
    p.get("uid")
        .and_then(Json::as_str)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| bad("host/sync", "invalid table identity"))
}
fn find(s: &Session, si: usize, uid: u64) -> Result<usize> {
    s.doc()?
        .wb
        .sheet(si)
        .and_then(|sh| sh.tables.iter().position(|t| t.uid.get() == uid))
        .ok_or_else(|| bad("host/sync", "table reference is no longer valid"))
}
fn table(s: &Session, si: usize, uid: u64) -> Result<Table> {
    let ti = find(s, si, uid)?;
    s.doc()?.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).cloned().ok_or(EngineError::NoDocument)
}
fn limit(r: RangeRef) -> Result<()> {
    if r.count() > MAX_CELLS { Err(bad("host/sync", "table operations are limited to 100000 cells")) } else { Ok(()) }
}
fn checked_style(v: &Json) -> Result<String> {
    let name = v.as_str().ok_or_else(|| bad("host/sync", "expected a table style name"))?;
    for (family, count) in [("Light", 21), ("Medium", 28), ("Dark", 11)] {
        for n in 1..=count {
            let canonical = format!("TableStyle{family}{n}");
            if canonical.eq_ignore_ascii_case(name) {
                return Ok(canonical);
            }
        }
    }
    Err(bad("host/sync", "only built-in table styles are supported"))
}
fn unprotected(s: &Session, si: usize) -> Result<()> {
    if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.is_protected()) { Err(EngineError::Other(crate::cmd::PROTECTED.into())) } else { Ok(()) }
}
fn addr(s: &Session, si: usize, r: Option<RangeRef>) -> Result<Json> {
    let name = &s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.name;
    Ok(r.map(|r| json!(format!("{}!{}", quote_sheet(name), r.a1()))).unwrap_or(Json::Null))
}
fn filter_range(t: &Table) -> RangeRef {
    RangeRef::new(t.range.start, CellRef::new(t.range.end.row.saturating_sub(u32::from(t.totals_row)), t.range.end.col))
}
fn criteria(s: &Session, si: usize, t: &Table) -> Result<Vec<(u32, gridcraft_model::FilterCriterion)>> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    Ok(sh
        .autofilter
        .as_ref()
        .filter(|af| af.range == filter_range(t) || af.range == t.range)
        .map(|af| af.criteria.clone())
        .unwrap_or_else(|| t.filter.clone()))
}
fn totals_value(t: TotalsFn) -> i32 {
    match t {
        TotalsFn::None => 0,
        TotalsFn::Average => 1,
        TotalsFn::Count => 2,
        TotalsFn::CountNums => 3,
        TotalsFn::Max => 4,
        TotalsFn::Min => 5,
        TotalsFn::Sum => 6,
        TotalsFn::StdDev => 7,
        TotalsFn::Var => 8,
        TotalsFn::Custom => 9,
    }
}
fn meta(s: &Session, si: usize, uid: u64) -> Result<Json> {
    let ti = find(s, si, uid)?;
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let t = sh.tables.get(ti).ok_or(EngineError::NoDocument)?;
    let mut budget = 8usize << 20;
    for c in &t.columns {
        budget =
            budget.checked_sub(c.name.len().saturating_mul(6).saturating_add(256)).ok_or_else(|| bad("host/sync", "table metadata exceeds 8 MiB"))?;
    }
    let filters = criteria(s, si, t)?;
    for (_, c) in &filters {
        let cost = match c {
            gridcraft_model::FilterCriterion::Values { values, .. } => {
                values.iter().map(|s| s.len().saturating_mul(6).saturating_add(32)).fold(0usize, usize::saturating_add)
            }
            gridcraft_model::FilterCriterion::Custom { a, b, .. } => {
                a.0.len().saturating_add(a.1.len()).saturating_add(b.as_ref().map_or(0, |b| b.0.len().saturating_add(b.1.len()))).saturating_mul(6)
            }
            _ => 128,
        };
        budget = budget.checked_sub(cost).ok_or_else(|| bad("host/sync", "filter metadata exceeds 8 MiB"))?;
    }
    Ok(
        json!({"uid":uid.to_string(),"shape":t.shape_uid.get().to_string(),"columnShape":t.columns_uid.get().to_string(),"name":t.name,"index":ti+1,"range":addr(s,si,Some(t.range))?,"databodyrange":addr(s,si,t.data_range())?,"headerrowrange":addr(s,si,t.header_range())?,"totalsrowrange":addr(s,si,t.totals_range())?,"sourcetype":if t.table_type.as_deref()==Some("xml"){2}else if t.connection_id.is_some() || t.table_type.as_deref()==Some("queryTable"){3}else{1},"autofilterrange":addr(s,si,Some(filter_range(t)))?,"rows":t.data_range().map_or(0,|r|r.height()),"columns":t.columns.iter().map(|c|json!({"name":c.name,"totals":totals_value(c.totals)})).collect::<Vec<_>>(),"tablestyle":t.style,"showtotals":t.totals_row,"showheaders":t.header_row,"showautofilter":t.filter_button,"showtablestylerowstripes":t.banded_rows,"showtablestylecolumnstripes":t.banded_cols,"showtablestylefirstcolumn":t.first_col,"showtablestylelastcolumn":t.last_col,"filtermode":!filters.is_empty(),"filters":(0..t.columns.len()).map(|i|super::objects_v31::filter_json(filters.iter().find(|(col,_)|*col==i as u32).map(|(_,c)|c))).collect::<Vec<_>>()}),
    )
}
fn result(s: &Session, si: usize, uid: u64, changed: &[RangeRef]) -> Result<Json> {
    let mut v = meta(s, si, uid)?;
    v.as_object_mut().ok_or(EngineError::NoDocument)?.insert("changed".into(), json!(changed.iter().map(RangeRef::a1).collect::<Vec<_>>()));
    Ok(v)
}
fn lease(t: &Table, p: &Json) -> Result<()> {
    if let Some(v) = p.get("lease").filter(|v| !v.is_null())
        && v.as_str() != Some(if p.get("columnLease") == Some(&json!(true)) { t.columns_uid.get() } else { t.shape_uid.get() }.to_string().as_str())
    {
        return Err(bad("host/sync", "table structure changed; obtain the row or column again"));
    }
    Ok(())
}
fn index(p: &Json, max: usize, add: bool) -> Result<usize> {
    p.get("index")
        .and_then(Json::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|i| *i < max + usize::from(add))
        .ok_or_else(|| bad("host/sync", "table member index outside collection"))
}
fn reference(s: &Session, si: usize, v: &Json) -> Result<RangeRef> {
    match target(s, v)? {
        Target::Range(sheet, r) if sheet == si => Ok(r),
        _ => Err(bad("host/sync", "table range belongs to another worksheet")),
    }
}
fn ensure_region(s: &Session, si: usize, r: RangeRef, except: Option<u64>) -> Result<()> {
    limit(r)?;
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if sh.merges.iter().any(|m| m.intersects(&r)) || sh.tables.iter().any(|t| Some(t.uid.get()) != except && t.range.intersects(&r)) {
        return Err(bad("host/sync", "table cannot overlap a merged range or another table"));
    }
    Ok(())
}
fn restore_filter_visibility(s: &mut Session, si: usize, before: &gridcraft_model::Workbook) -> Result<()> {
    let rows = crate::cmd::data::released_filter_rows(before, &s.doc()?.wb, si);
    if rows.is_empty() {
        return Ok(());
    }
    super::super::edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        for row in rows {
            if let Some(info) = sh.rows.get_mut(&row) {
                info.hidden = false;
            }
        }
        cx.structural = true;
        Ok(())
    })
}
pub(super) fn call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p = args
        .as_array()
        .filter(|a| a.len() == 1)
        .and_then(|a| a.first())
        .filter(|v| v.is_object())
        .ok_or_else(|| bad("host/sync", "invalid table arguments"))?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| bad("host/sync", "missing table operation"))?;
    if op == "list" {
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        if sh.tables.len() > 4096 {
            return Err(bad("host/sync", "too many tables"));
        }
        let mut budget = 8usize << 20;
        let mut out = Vec::new();
        for (i, t) in sh.tables.iter().enumerate() {
            budget = budget
                .checked_sub(t.name.len().saturating_mul(6).saturating_add(128))
                .ok_or_else(|| bad("host/sync", "table collection exceeds 8 MiB"))?;
            out.push(json!({"uid":t.uid.get().to_string(),"shape":t.shape_uid.get().to_string(),"columnShape":t.columns_uid.get().to_string(),"name":t.name,"index":i+1}));
        }
        return Ok(json!(out));
    }
    if op == "containing" {
        let r = reference(s, si, p.get("range").unwrap_or(&Json::Null))?;
        let uid = s.doc()?.wb.sheet(si).and_then(|sh| sh.tables.iter().find(|t| t.range.contains_range(&r))).map(|t| t.uid.get());
        return uid.map(|u| meta(s, si, u)).transpose().map(|v| v.unwrap_or(Json::Null));
    }
    if op == "get" || op == "memberRange" {
        let uid = id(p)?;
        let t = table(s, si, uid)?;
        lease(&t, p)?;
        if op == "get" {
            return meta(s, si, uid);
        }
        let row = p.get("row").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "invalid table axis"))?;
        let n = if row { t.data_range().map_or(0, |r| r.height() as usize) } else { t.columns.len() };
        let i = index(p, n, false)? as u32;
        let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
        if row {
            if prop != "range" {
                return Err(bad("host/sync", "unsupported ListRow property"));
            }
            let data = t.data_range().ok_or_else(|| bad("host/sync", "empty table"))?;
            return addr(
                s,
                si,
                Some(RangeRef::new(CellRef::new(data.start.row + i, data.start.col), CellRef::new(data.start.row + i, data.end.col))),
            );
        }
        let r = match prop {
            "range" => Some(t.range),
            "databodyrange" => t.data_range(),
            "totalsrowrange" => t.totals_range(),
            _ => return Err(bad("host/sync", "unsupported ListColumn property")),
        };
        return addr(s, si, r.map(|r| RangeRef::new(CellRef::new(r.start.row, r.start.col + i), CellRef::new(r.end.row, r.start.col + i))));
    }
    unprotected(s, si)?;
    s.grouped("VBA table operation", |s| mutate(s, si, op, p))
}
fn mutate(s: &mut Session, si: usize, op: &str, p: &Json) -> Result<Json> {
    if op == "add" {
        let r = if let Some(path) = p.get("source").filter(|v| !v.is_null()) {
            reference(s, si, path)?
        } else {
            let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
            let at = if s.doc()?.wb.active_sheet() == si { s.doc()?.selection.active } else { CellRef::new(0, 0) };
            crate::selection::current_region(sh, at)
        };
        ensure_region(s, si, r, None)?;
        let header = p.get("header").and_then(Json::as_i64).unwrap_or(0);
        if !matches!(header, 0..=2) {
            return Err(bad("host/sync", "invalid header option"));
        }
        let has_header = match header {
            1 => true,
            2 => false,
            _ => s
                .doc()?
                .wb
                .sheet(si)
                .is_some_and(|sh| (r.start.col..=r.end.col).all(|c| sh.value(CellRef::new(r.start.row, c)).is_text()) && r.height() > 1),
        };
        if !has_header && r.end.row == MAX_ROWS - 1 {
            return Err(bad("host/sync", "no room for a header row"));
        }
        let before: Vec<_> =
            (r.start.col..=r.end.col).map(|c| s.doc().ok().and_then(|d| d.wb.sheet(si)).map(|sh| sh.value(CellRef::new(r.start.row, c)))).collect();
        let mut params = json!({"sheet":si,"range":r.a1(),"header":has_header});
        if let Some(style) = p.get("style").filter(|v| !v.is_null()) {
            params["style"] = json!(checked_style(style)?);
        }
        let answer = s.execute("insert.table", params)?;
        let name = answer.get("table").and_then(Json::as_str).ok_or_else(|| bad("host/sync", "table was not created"))?;
        let uid =
            s.doc()?.wb.sheet(si).and_then(|sh| sh.tables.iter().find(|t| t.name == name)).map(|t| t.uid.get()).ok_or(EngineError::NoDocument)?;
        let t = table(s, si, uid)?;
        let after: Vec<_> = (t.range.start.col..=t.range.end.col)
            .map(|c| s.doc().ok().and_then(|d| d.wb.sheet(si)).map(|sh| sh.value(CellRef::new(t.range.start.row, c))))
            .collect();
        let changed = if !has_header {
            vec![t.range]
        } else if before != after {
            t.header_range().into_iter().collect()
        } else {
            vec![]
        };
        return result(s, si, uid, &changed);
    }
    let uid = id(p)?;
    let mut t = table(s, si, uid)?;
    lease(&t, p)?;
    if t.connection_id.is_some() || t.table_type.as_deref().is_some_and(|k| k != "worksheet") {
        return Err(bad("host/sync", "editing connected or XML tables is not supported"));
    }
    limit(t.range)?;
    t.filter = criteria(s, si, &t)?;
    match op {
        "resize" => {
            let r = reference(s, si, p.get("range").unwrap_or(&Json::Null))?;
            if t.totals_row && r != t.range {
                return Err(bad("host/sync", "hide the totals row before resizing the table"));
            }
            ensure_region(s, si, r, Some(uid))?;
            if r.start != t.range.start || r.height() < u32::from(t.header_row) + u32::from(t.totals_row) {
                return Err(bad("host/sync", "Resize must keep the top-left cell and room for header/totals"));
            }
            let mut cols = t.columns.clone();
            cols.truncate(r.width() as usize);
            let mut used: std::collections::BTreeSet<_> = cols.iter().map(|c| c.name.to_ascii_lowercase()).collect();
            let mut serial = 1usize;
            while cols.len() < r.width() as usize {
                if used.insert(format!("column{serial}")) {
                    cols.push(named_column(format!("Column{serial}")));
                }
                serial += 1;
            }
            let ti = find(s, si, uid)?;
            let header = t.header_row.then(|| RangeRef::new(r.start, CellRef::new(r.start.row, r.end.col)));
            let before: Vec<_> =
                header.iter().flat_map(|h| h.iter()).map(|at| s.doc().ok().and_then(|d| d.wb.sheet(si)).map(|sh| sh.value(at))).collect();
            let visibility = s.doc()?.wb.clone();
            super::super::edit(s, |cx| {
                let sh = cx.sheet_mut(si)?;
                let v = sh.tables.get_mut(ti).ok_or(EngineError::NoDocument)?;
                if r != v.range {
                    v.shape_uid = Default::default();
                }
                if r.width() != v.range.width() {
                    v.columns_uid = Default::default();
                }
                v.range = r;
                v.columns = cols.clone();
                v.filter = t.filter.iter().filter(|(i, _)| *i < r.width()).cloned().collect();
                if let Some(af) = &mut sh.autofilter
                    && (af.range == filter_range(&t) || af.range == t.range)
                {
                    af.range = filter_range(v);
                    af.criteria.clone_from(&v.filter);
                }
                cx.structural = true;
                Ok(Json::Null)
            })?;
            fill_headers(s, si, uid)?;
            let after: Vec<_> = header
                .as_ref()
                .into_iter()
                .flat_map(|h| h.iter())
                .map(|at| s.doc().ok().and_then(|d| d.wb.sheet(si)).map(|sh| sh.value(at)))
                .collect();
            sync_filter(s, si, &t, uid)?;
            restore_filter_visibility(s, si, &visibility)?;
            result(s, si, uid, &if before != after { header.into_iter().collect() } else { vec![] })
        }
        "rowAdd" | "rowDelete" => row(s, si, t, op, p),
        "columnAdd" | "columnDelete" => column(s, si, t, op, p),
        "unlist" | "delete" => {
            if !t.filter.is_empty() {
                filter(s, si, uid, None, true)?;
            }
            s.execute("table.convertToRange", json!({"table":t.name}))?;
            super::super::edit(s, |cx| {
                let sh = cx.sheet_mut(si)?;
                if sh.autofilter.as_ref().is_some_and(|a| a.range == filter_range(&t) || a.range == t.range) {
                    sh.autofilter = None;
                }
                cx.structural = true;
                Ok(Json::Null)
            })?;
            if op == "delete" {
                s.execute("edit.clearAll", json!({"sheet":si,"range":t.range.a1()}))?;
            }
            Ok(json!({"changed":if op=="delete"{vec![t.range.a1()]}else{vec![]}}))
        }
        "showalldata" | "applyfilter" => filter(s, si, uid, None, op == "showalldata"),
        "set" => set(s, si, t, p),
        _ => Err(bad("host/sync", "unsupported table operation")),
    }
}
fn new_column(columns: &[TableColumn]) -> TableColumn {
    let name = (1..=columns.len() + 1)
        .map(|i| format!("Column{i}"))
        .find(|n| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
        .unwrap_or_else(|| "Column".into());
    named_column(name)
}
fn named_column(name: String) -> TableColumn {
    TableColumn { name, totals: TotalsFn::None, totals_label: None, formula: None, unique_name: None, query_field_id: None, xml: None }
}
fn fill_headers(s: &mut Session, si: usize, uid: u64) -> Result<()> {
    let t = table(s, si, uid)?;
    if !t.header_row {
        return Ok(());
    }
    // Existing headers can rename columns during sync; only fill blank new headers.
    for (i, col) in t.columns.iter().enumerate() {
        let at = CellRef::new(t.range.start.row, t.range.start.col + i as u32);
        if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.value(at).is_empty()) {
            s.execute("cell.set", json!({"sheet":si,"cell":at.a1(),"input":format!("'{}",col.name)}))?;
        }
    }
    Ok(())
}
fn row(s: &mut Session, si: usize, t: Table, op: &str, p: &Json) -> Result<Json> {
    let visibility = s.doc()?.wb.clone();
    let owns_filter =
        visibility.sheet(si).and_then(|sh| sh.autofilter.as_ref()).is_some_and(|af| af.range == filter_range(&t) || af.range == t.range);
    let n = t.data_range().map_or(0, |r| r.height() as usize);
    let add = op == "rowAdd";
    let i = index(p, n, add)? as u32;
    if !add && t.range.height() == 1 {
        return Err(bad("host/sync", "cannot remove the last row of a table without headers; delete the table instead"));
    }
    let at = t.range.start.row + u32::from(t.header_row) + i;
    if add && t.range.end.row == MAX_ROWS - 1 {
        return Err(bad("host/sync", "no room for another table row"));
    }
    let r = RangeRef::new(CellRef::new(at, t.range.start.col), CellRef::new(at, t.range.end.col));
    if add {
        ensure_region(s, si, RangeRef::new(t.range.start, CellRef::new(t.range.end.row + 1, t.range.end.col)), Some(t.uid.get()))?;
    }
    let original_index = find(s, si, t.uid.get())?;
    // Temporarily remove only the target metadata. Native cell shifts still validate all other
    // tables; restoring it within this nested undo group avoids losing an empty one-cell table.
    super::super::edit(s, |cx| {
        cx.sheet_mut(si)?.tables.remove(original_index);
        cx.structural = true;
        Ok(Json::Null)
    })?;
    if add {
        limit(RangeRef::new(t.range.start, CellRef::new(t.range.end.row + 1, t.range.end.col)))?;
        let occupied = s.doc()?.wb.sheet(si).is_some_and(|sh| {
            sh.cells.iter_range(r).any(|(_, c)| c.has_content())
                || sh.comments.keys().any(|c| r.contains(*c))
                || sh.hyperlinks.keys().any(|c| r.contains(*c))
                || sh.merges.iter().any(|m| m.intersects(&r))
        });
        let always = p.get("alwaysInsert").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "invalid AlwaysInsert"))?;
        if always || i < n as u32 || t.totals_row || occupied {
            s.execute("home.insertCells", json!({"sheet":si,"range":r.a1(),"shift":"down"}))?;
        }
    } else {
        s.execute("home.deleteCells", json!({"sheet":si,"range":r.a1(),"shift":"up"}))?;
    }
    super::super::edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let mut v = t.clone();
        v.range = RangeRef::new(t.range.start, CellRef::new(if add { t.range.end.row + 1 } else { t.range.end.row - 1 }, t.range.end.col));
        v.filter = t.filter.clone();
        v.shape_uid = Default::default();
        if owns_filter {
            sh.autofilter = Some(AutoFilter { range: filter_range(&v), criteria: v.filter.clone() });
        }
        let at = original_index.min(sh.tables.len());
        sh.tables.insert(at, v);
        cx.structural = true;
        Ok(Json::Null)
    })?;
    sync_filter(s, si, &t, t.uid.get())?;
    restore_filter_visibility(s, si, &visibility)?;
    result(s, si, t.uid.get(), &[r])
}
fn column(s: &mut Session, si: usize, t: Table, op: &str, p: &Json) -> Result<Json> {
    let add = op == "columnAdd";
    let i = index(p, t.columns.len(), add)?;
    if !add && t.columns.len() == 1 {
        return Err(bad("host/sync", "cannot delete the last table column; delete the table"));
    }
    if add && t.range.end.col == MAX_COLS - 1 {
        return Err(bad("host/sync", "no room for another column"));
    }
    let end = if add { t.range.end.col + 1 } else { t.range.end.col - 1 };
    limit(RangeRef::new(t.range.start, CellRef::new(t.range.end.row, end)))?;
    let at = t.range.start.col + i as u32;
    let r = RangeRef::new(CellRef::new(t.range.start.row, at), CellRef::new(t.range.end.row, at));
    let mut columns = t.columns.clone();
    if add {
        let new = new_column(&columns);
        columns.insert(i, new);
    } else {
        columns.remove(i);
    }
    // A reopened table can own its only criterion without a sheet AutoFilter.
    // Deleting that column leaves nothing for sync_filter to reapply.
    let visibility = if !add && t.filter.iter().any(|(col, _)| *col == i as u32) { Some(s.doc()?.wb.clone()) } else { None };
    let original_index = find(s, si, t.uid.get())?;
    super::super::edit(s, |cx| {
        cx.sheet_mut(si)?.tables.remove(original_index);
        cx.structural = true;
        Ok(Json::Null)
    })?;
    s.execute(if add { "home.insertCells" } else { "home.deleteCells" }, json!({"sheet":si,"range":r.a1(),"shift":if add{"right"}else{"left"}}))?;
    super::super::edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let mut v = t.clone();
        v.range = RangeRef::new(t.range.start, CellRef::new(t.range.end.row, end));
        v.columns = columns.clone();
        v.shape_uid = Default::default();
        v.columns_uid = Default::default();
        v.filter = t
            .filter
            .iter()
            .filter_map(|(col, c)| {
                if !add && *col == i as u32 {
                    None
                } else {
                    Some((if *col >= i as u32 { if add { col + 1 } else { col - 1 } } else { *col }, c.clone()))
                }
            })
            .collect();
        if let Some(af) = &mut sh.autofilter
            && (af.range == filter_range(&t) || af.range == t.range || af.range == filter_range(&v) || af.range == v.range)
        {
            af.range = filter_range(&v);
            af.criteria.clone_from(&v.filter);
        }
        sh.tables.insert(original_index.min(sh.tables.len()), v);
        cx.structural = true;
        Ok(Json::Null)
    })?;
    fill_headers(s, si, t.uid.get())?;
    sync_filter(s, si, &t, t.uid.get())?;
    if let Some(before) = visibility {
        restore_filter_visibility(s, si, &before)?;
    }
    result(s, si, t.uid.get(), &[r])
}
fn set(s: &mut Session, si: usize, t: Table, p: &Json) -> Result<Json> {
    let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
    let value = p.get("value").ok_or_else(|| bad("host/sync", "missing value"))?;
    if let Some(col) = p.get("column").filter(|v| !v.is_null()) {
        let i = col
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|i| *i < t.columns.len())
            .ok_or_else(|| bad("host/sync", "invalid table column"))?;
        let c = t.columns.get(i).ok_or(EngineError::NoDocument)?;
        if prop == "name" {
            if !t.header_row {
                return Err(bad("host/sync", "renaming columns without a visible header is not supported"));
            }
            let name = value
                .as_str()
                .filter(|n| !n.is_empty() && n.chars().count() <= 255 && n.len() <= 1020)
                .ok_or_else(|| bad("host/sync", "invalid column name"))?;
            if t.columns.iter().enumerate().any(|(k, c)| k != i && c.name.eq_ignore_ascii_case(name)) {
                return Err(bad("host/sync", "duplicate column name"));
            }
            let at = CellRef::new(t.range.start.row, t.range.start.col + i as u32);
            s.execute("cell.set", json!({"sheet":si,"cell":at.a1(),"input":format!("'{name}")}))?;
            return result(s, si, t.uid.get(), &[RangeRef::cell(at)]);
        }
        if prop == "totalscalculation" {
            let f = match value.as_i64() {
                Some(0) => "none",
                Some(1) => "average",
                Some(2) => "count",
                Some(3) => "countNums",
                Some(4) => "max",
                Some(5) => "min",
                Some(6) => "sum",
                Some(7) => "stdDev",
                Some(8) => "var",
                _ => return Err(bad("host/sync", "unsupported totals calculation")),
            };
            s.execute("table.totalFunction", json!({"table":t.name,"column":c.name,"function":f}))?;
            return result(s, si, t.uid.get(), &t.totals_range().into_iter().collect::<Vec<_>>());
        }
        return Err(bad("host/sync", "unsupported column property"));
    }
    if matches!(prop, "name" | "displayname" | "tablestyle") {
        let checked = if prop == "tablestyle" { Some(checked_style(value)?) } else { None };
        let value = checked
            .as_deref()
            .or_else(|| value.as_str())
            .filter(|s| !s.is_empty() && s.len() <= 1020)
            .ok_or_else(|| bad("host/sync", "invalid table text property"))?;
        s.execute(
            if prop == "tablestyle" { "table.style" } else { "table.rename" },
            if prop == "tablestyle" { json!({"table":t.name,"style":value}) } else { json!({"table":t.name,"name":value}) },
        )?;
        return result(s, si, t.uid.get(), &[]);
    }
    let on = value.as_bool().ok_or_else(|| bad("host/sync", "expected boolean"))?;
    if prop == "showheaders" {
        if on != t.header_row {
            return Err(bad("host/sync", "changing header visibility is not supported"));
        }
        return result(s, si, t.uid.get(), &[]);
    }
    let command = match prop {
        "showtotals" => "table.totalRow",
        "showautofilter" => "table.headerRow",
        "showtablestylerowstripes" => "table.bandedRows",
        "showtablestylecolumnstripes" => "table.bandedColumns",
        "showtablestylefirstcolumn" => "table.firstColumn",
        "showtablestylelastcolumn" => "table.lastColumn",
        _ => return Err(bad("host/sync", "unsupported table property")),
    };
    if prop == "showtotals" && on && !t.totals_row {
        let at = t.range.end.row.checked_add(1).filter(|r| *r < MAX_ROWS).ok_or_else(|| bad("host/sync", "no room for totals"))?;
        limit(RangeRef::new(t.range.start, CellRef::new(at, t.range.end.col)))?;
        s.execute(
            "home.insertCells",
            json!({"sheet":si,"range":RangeRef::new(CellRef::new(at,t.range.start.col),CellRef::new(at,t.range.end.col)).a1(),"shift":"down"}),
        )?;
    }
    if prop == "showautofilter" && !on && !t.filter.is_empty() {
        filter(s, si, t.uid.get(), None, true)?;
    }
    s.execute(command, json!({"table":t.name,"on":on}))?;
    if prop == "showautofilter" && !on {
        let ti = find(s, si, t.uid.get())?;
        super::super::edit(s, |cx| {
            let sh = cx.sheet_mut(si)?;
            sh.tables.get_mut(ti).ok_or(EngineError::NoDocument)?.filter.clear();
            if sh.autofilter.as_ref().is_some_and(|a| a.range == filter_range(&t) || a.range == t.range) {
                sh.autofilter = None;
            }
            cx.structural = true;
            Ok(Json::Null)
        })?;
        return result(s, si, t.uid.get(), &[]);
    }
    sync_filter(s, si, &t, t.uid.get())?;
    let changed =
        if prop == "showtotals" && on != t.totals_row { if on { table(s, si, t.uid.get())?.totals_range() } else { t.totals_range() } } else { None };
    result(s, si, t.uid.get(), &changed.into_iter().collect::<Vec<_>>())
}
fn sync_filter(s: &mut Session, si: usize, old: &Table, uid: u64) -> Result<()> {
    let active = s.doc()?.wb.sheet(si).and_then(|sh| sh.autofilter.as_ref()).is_some_and(|a| a.range == filter_range(old) || a.range == old.range);
    let t = table(s, si, uid)?;
    let active =
        active || s.doc()?.wb.sheet(si).and_then(|sh| sh.autofilter.as_ref()).is_some_and(|a| a.range == filter_range(&t) || a.range == t.range);
    if active || !t.filter.is_empty() {
        filter(s, si, uid, None, false)?;
    }
    Ok(())
}
pub(super) fn filter(s: &mut Session, si: usize, uid: u64, params: Option<Json>, clear: bool) -> Result<Json> {
    unprotected(s, si)?;
    let t = table(s, si, uid)?;
    limit(t.range)?;
    if !t.header_row {
        return Err(bad("host/sync", "filtering tables without a header is not supported"));
    }
    let r = filter_range(&t);
    if let Some(a) = s.doc()?.wb.sheet(si).and_then(|sh| sh.autofilter.as_ref())
        && !a.criteria.is_empty()
        && a.range != r
        && a.range != t.range
    {
        return Err(bad("host/sync", "the host supports one active filtered region per worksheet"));
    }
    let crit = criteria(s, si, &t)?;
    if clear && crit.is_empty() {
        return Err(bad("host/sync", "no active table filter to clear"));
    }
    super::super::edit(s, |cx| {
        cx.sheet_mut(si)?.autofilter = Some(AutoFilter { range: r, criteria: crit.clone() });
        cx.structural = true;
        Ok(Json::Null)
    })?;
    if let Some(mut p) = params {
        p.as_object_mut().ok_or(EngineError::NoDocument)?.insert("sheet".into(), json!(si));
        s.execute("data.filterBy", p)?;
    } else {
        s.execute(if clear { "data.clearFilter" } else { "data.reapply" }, json!({"sheet":si}))?;
    }
    let crit = s.doc()?.wb.sheet(si).and_then(|sh| sh.autofilter.as_ref()).map(|a| a.criteria.clone()).unwrap_or_default();
    let ti = find(s, si, uid)?;
    super::super::edit(s, |cx| {
        let v = cx.sheet_mut(si)?.tables.get_mut(ti).ok_or(EngineError::NoDocument)?;
        v.filter = crit.clone();
        v.filter_button = t.filter_button;
        // The sheet command just applied this table alone. Rows are shared with
        // neighboring tables, so restore their exclusions without revealing any rows.
        if cx.wb.sheet(si).is_some_and(|sh| sh.tables.iter().any(|other| other.uid.get() != uid && !other.filter.is_empty())) {
            let hidden = crate::cmd::data::rows_hidden_by_filters(&cx.wb, si);
            let sh = cx.sheet_mut(si)?;
            for row in hidden {
                sh.rows.entry(row).or_default().hidden = true;
            }
        }
        cx.structural = true;
        Ok(Json::Null)
    })?;
    meta(s, si, uid)
}
pub(super) fn toggle(s: &mut Session, si: usize, uid: u64) -> Result<Json> {
    let t = table(s, si, uid)?;
    call(s, si, &json!([{"op":"set","uid":uid.to_string(),"property":"showautofilter","value":!t.filter_button}]))
}
