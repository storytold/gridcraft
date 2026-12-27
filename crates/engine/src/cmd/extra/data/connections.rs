//! Saved query definitions travel with the workbook like the other GridCraft
//! hidden-name items. They never cause I/O at open, calculation or save time.
use super::{
    CellRef, EngineError, Json, MAX_IMPORT_CELLS, RangeRef, Result, Session, Source, Workbook, bad, doesnt_fit, json, paste_target, str_param,
};
use crate::cmd::{
    commit,
    pivot::{query_removed, report_sheets},
    stash,
};
use gridcraft_model::{Sheet, Visibility};
use std::sync::Arc;

const KEY: &str = "file_queries";
const OPTIONS: &[&str] = &["sourceSheet", "sourceTable", "sourceRange", "sourceColumns", "delimiter", "steps", "connectionOnly"];

fn problem(text: &str) -> EngineError {
    bad("data.getData", text)
}

pub(in crate::cmd) fn definitions(wb: &Workbook) -> Result<Vec<Json>> {
    let Some(text) = stash::get(wb, KEY) else { return Ok(Vec::new()) };
    let saved: Vec<Json> = serde_json::from_str(&text).map_err(|_| problem("Cannot read this workbook's queries."))?;
    if saved.len() > 256
        || saved.iter().any(|q| {
            str_param(q, "name").is_none()
                || !((str_param(q, "path").is_some() && q["remote"].is_null()) || (q["remote"].is_object() && str_param(q, "path").is_none()))
        })
    {
        return Err(problem("Invalid saved query definitions."));
    }
    Ok(saved)
}

/// A saved query reloads from the source it names, so the load must read that
/// source: a path alone, or a remote reference with the bytes the host fetched.
pub(super) fn check_one_source(p: &Json) -> Result<()> {
    if p["queryName"].is_null() && p["refreshQuery"].is_null() {
        return Ok(());
    }
    let [path, bytes, remote] = ["path", "bytes", "remote"].map(|key| !p[key].is_null());
    if path && (bytes || remote) {
        return Err(problem("A saved query needs exactly one source: a file path, or a remote source with its file bytes."));
    }
    Ok(())
}

/// A remote source reference: stable identifiers
/// only, never a download URL or credential. The host supplies fresh file
/// bytes on every load; the workbook stores where they came from.
fn remote_ref(p: &Json) -> Result<Option<Json>> {
    let Some(remote) = p.get("remote") else { return Ok(None) };
    let Some(remote) = remote.as_object() else { return Err(problem("The remote source must be an object.")) };
    let clean = |key: &str| {
        remote.get(key).and_then(Json::as_str).map(str::trim).filter(|v| !v.is_empty() && v.len() <= 255 && !v.chars().any(char::is_control))
    };
    let (Some(site), Some(drive), Some(item)) = (clean("site"), clean("drive"), clean("item")) else {
        return Err(problem("A remote source needs non-empty site, drive and item identifiers."));
    };
    let mut out = json!({"site": site, "drive": drive, "item": item});
    if let Some(label) = clean("label") {
        out["label"] = json!(label);
    }
    Ok(Some(out))
}

fn store(wb: &mut Workbook, queries: &[Json]) -> Result<()> {
    if queries.is_empty() {
        stash::remove(wb, KEY);
        return Ok(());
    }
    stash::set_json(wb, KEY, &json!(queries))
}

/// A query depends on another when an append or merge step reads the sheet
/// the other query loads into. Connection-only queries have no sheet.
fn depends_on(query: &Json, dependency: &Json) -> bool {
    let Some(sheet) = dependency["sheet"].as_str() else { return false };
    related_sheets(query).any(|n| n.eq_ignore_ascii_case(sheet))
}

/// The sheets a query's append and merge steps read.
fn related_sheets(query: &Json) -> impl Iterator<Item = &str> {
    let steps = query["steps"].as_array().into_iter().flatten();
    steps.filter(|step| matches!(step["op"].as_str(), Some("append" | "merge"))).filter_map(|step| step["sheet"].as_str())
}

/// Every query that query `i` reads, directly or through others; `i` itself is
/// among them only when it reads its own output.
fn dependencies(queries: &[Json], i: usize) -> Vec<usize> {
    let mut found = Vec::new();
    let mut next = vec![i];
    while let Some(at) = next.pop() {
        for (k, other) in queries.iter().enumerate() {
            if depends_on(&queries[at], other) && !found.contains(&k) {
                found.push(k);
                next.push(k);
            }
        }
    }
    found
}

/// Whether query `i`, or a query it reads, reads its own earlier output: such a
/// query can't refresh, since each refresh would add to the last, so every query
/// that reads it would load old values.
fn reads_a_cycle(queries: &[Json], i: usize) -> bool {
    std::iter::once(i).chain(dependencies(queries, i)).any(|k| dependencies(queries, k).contains(&k))
}

/// A renamed sheet keeps its queries, and the queries that read it.
pub(in crate::cmd) fn rename_sheet(wb: &mut Workbook, old: &str, new: &str) -> Result<()> {
    // Unreadable definitions stay as they are, and every query command reports them.
    let Ok(mut saved) = definitions(wb) else { return Ok(()) };
    let mut changed = false;
    let mut follow = |name: &mut Json| {
        if name.as_str().is_some_and(|n| n.eq_ignore_ascii_case(old)) {
            *name = json!(new);
            changed = true;
        }
    };
    for q in &mut saved {
        if let Some(name) = q.get_mut("sheet") {
            follow(name);
        }
        for step in q.get_mut("steps").and_then(Json::as_array_mut).into_iter().flatten() {
            if let Some(name) = step.get_mut("sheet") {
                follow(name);
            }
        }
    }
    if changed { store(wb, &saved) } else { Ok(()) }
}

/// A query whose sheet is deleted has no destination: it stays in the list, and
/// can't write to a later sheet of the same name.
pub(in crate::cmd) fn delete_sheet(wb: &mut Workbook, name: &str) -> Result<()> {
    let Ok(mut saved) = definitions(wb) else { return Ok(()) };
    let mut changed = false;
    for q in saved.iter_mut().filter(|q| q["sheet"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))) {
        for key in ["sheet", "range", "stamp"] {
            q[key] = Json::Null;
        }
        changed = true;
    }
    if changed { store(wb, &saved) } else { Ok(()) }
}

/// Dependencies first, stored order otherwise. A cycle keeps its stored
/// order here; [`resolve`] refuses to refresh its members
/// and the queries that read them.
fn ordered(mut queries: Vec<Json>) -> Vec<Json> {
    let mut emitted: Vec<Json> = Vec::new();
    while !queries.is_empty() {
        // Ready when every query it depends on has already been emitted.
        let ready = queries.iter().position(|q| {
            !queries.iter().any(|other| {
                !std::ptr::eq(other, q)
                    && depends_on(q, other)
                    && !emitted.iter().any(|e| e["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(other["name"].as_str().unwrap_or(""))))
            })
        });
        let next = queries.remove(ready.unwrap_or(0));
        emitted.push(next);
    }
    emitted
}

pub(in crate::cmd::extra) fn list(s: &mut Session, _: &Json) -> Result<Json> {
    let wb = &s.doc()?.wb;
    let mut queries = ordered(definitions(wb)?);
    let reports = report_sheets(wb);
    for q in &mut queries {
        // A step reads the whole sheet, so a report there counts even beside a query's results.
        let reads = related_sheets(q).any(|name| reports.iter().any(|n| n.eq_ignore_ascii_case(name)));
        if reads {
            // Refresh All rebuilds reports after the queries, so this query would load old values.
            q["readsReport"] = json!(true);
        }
    }
    Ok(json!({"queries":queries}))
}

fn find(queries: &[Json], name: &str) -> Option<usize> {
    queries.iter().position(|q| str_param(q, "name").is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

pub(in crate::cmd::extra) fn remove(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").ok_or_else(|| problem("Enter a query name."))?;
    let mut saved = definitions(&s.doc()?.wb)?;
    let i = find(&saved, name).ok_or_else(|| problem("Query not found."))?;
    saved.remove(i);
    commit(s.doc_mut()?, |cx| {
        store(&mut cx.wb, &saved)?;
        query_removed(&mut cx.wb, name)
    })?;
    Ok(json!({"removed":name}))
}

/// Require the exact path at the call boundary, where automation roots and
/// macro permissions apply. Never let metadata supply a second path.
pub(super) fn resolve(wb: &Workbook, p: &Json) -> Result<Option<Json>> {
    if p["refreshQuery"].is_null() {
        return Ok(None);
    }
    let name = str_param(p, "refreshQuery").ok_or_else(|| problem("Enter a saved query name."))?;
    let saved = definitions(wb)?;
    let i = find(&saved, name).ok_or_else(|| problem("Query not found."))?;
    // New steps replace the saved ones, so they can also break a cycle.
    let mut planned = saved.clone();
    if p["steps"].is_array() {
        planned[i]["steps"] = p["steps"].clone();
    }
    if reads_a_cycle(&planned, i) {
        return Err(problem("This query, or one it reads, reads its own results through its append or merge steps. Change the steps first."));
    }
    let q = &saved[i];
    let mut params = if q["remote"].is_object() {
        // A remote refresh is confirmed by matching identifiers; the host
        // supplies the file bytes afresh, so nothing stale can be reused.
        let remote = remote_ref(p)?.ok_or_else(|| problem("Confirm the saved remote source to refresh this query."))?;
        for key in ["site", "drive", "item"] {
            if remote[key] != q["remote"][key] {
                return Err(problem("Confirm the saved remote source to refresh this query."));
            }
        }
        if str_param(p, "bytes").is_none() {
            return Err(problem("A remote refresh needs fresh file bytes from the host."));
        }
        json!({"remote":q["remote"],"bytes":p["bytes"],"format":q["format"],"queryName":name,"refreshQuery":name,"preview":p["preview"]})
    } else {
        if str_param(p, "path").is_none() || p["path"] != q["path"] {
            return Err(problem("Confirm the saved source path to refresh this query."));
        }
        json!({"path":p["path"],"queryName":name,"refreshQuery":name,"preview":p["preview"]})
    };
    for key in OPTIONS {
        params[*key] = q[*key].clone();
    }
    if p["steps"].is_array() {
        params["steps"] = p["steps"].clone();
    }
    Ok(Some(params))
}

// Detect manual edits or movement between loads, including across an XLSX
// round trip. This is a consistency check, not permission to open a file.
pub(in crate::cmd) fn stamp(sh: &Sheet, r: RangeRef) -> Result<String> {
    let mut state = 0xcbf29ce484222325_u64;
    for c in r.iter() {
        if sh.cell(c).is_some_and(|cell| cell.formula.is_some() || cell.py.is_some()) {
            return Err(problem("A formula occupies the query destination."));
        }
        let text = serde_json::to_string(&sh.value(c)).map_err(|_| problem("Cannot record query cell."))?;
        for b in text.bytes().chain(std::iter::once(0xff)) {
            state = (state ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
    }
    Ok(format!("{state:016x}"))
}

fn check_area(sh: &Sheet, area: RangeRef, previous: Option<RangeRef>) -> Result<()> {
    if sh.visibility != Visibility::Visible || sh.is_protected() {
        return Err(problem("Choose a visible, unprotected query destination."));
    }
    if sh.tables.iter().any(|t| t.range.intersects(&area))
        || sh.merges.iter().chain(sh.spill_ranges.values()).any(|r| r.intersects(&area))
        || sh.cell_pictures.keys().any(|&c| area.contains(c))
        || sh.cells.iter_range(area).any(|(c, cell)| cell.has_content() && !previous.is_some_and(|r| r.contains(c)))
    {
        return Err(problem("The query would overwrite other cells, tables, pictures, merges or spilled values."));
    }
    Ok(())
}

pub(super) fn load(s: &mut Session, p: &Json, read: &Workbook, src: &Source) -> Result<Json> {
    let name = str_param(p, "queryName")
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 255 && !n.chars().any(char::is_control))
        .ok_or_else(|| problem("Choose a nonempty query name up to 255 bytes."))?;
    let remote = remote_ref(p)?;
    let path = if remote.is_some() {
        None
    } else {
        Some(
            str_param(p, "path")
                .filter(|path| std::path::Path::new(path).is_absolute())
                .ok_or_else(|| problem("Choose an absolute file path or a remote source for a saved query."))?,
        )
    };
    if !p["replaceRange"].is_null() {
        return Err(problem("Choose a new sheet or a blank destination cell for the saved query."));
    }
    let wb = &s.doc()?.wb;
    let mut saved = definitions(wb)?;
    let prior = find(&saved, name);
    if prior.is_some() != p["refreshQuery"].is_string() {
        return Err(problem("Choose a unique query name."));
    }
    if prior.is_none() && saved.len() >= 256 {
        return Err(problem("This workbook already has 256 queries."));
    }
    let mut q = json!({"name":name,"connectionOnly":false,"sheet":null,"range":null,"rows":src.range.height(),"cols":src.range.width(),"steps":[]});
    match (path, remote) {
        (Some(path), None) => {
            q["path"] = json!(path);
        }
        (None, Some(remote)) => {
            q["remote"] = remote;
            q["format"] = json!(str_param(p, "format").unwrap_or_default());
        }
        _ => return Err(problem("A saved query needs exactly one source: a path or a remote reference.")),
    }
    for key in OPTIONS {
        if !p[*key].is_null() {
            q[*key] = p[*key].clone();
        }
    }
    let only = q["connectionOnly"].as_bool().ok_or_else(|| problem("Expected a boolean for connectionOnly."))?;
    if only {
        if !p["at"].is_null() || !p["sheet"].is_null() {
            return Err(problem("A connection-only query has no destination."));
        }
        if let Some(i) = prior {
            saved[i] = q.clone();
        } else {
            saved.push(q.clone());
        }
        commit(s.doc_mut()?, |cx| store(&mut cx.wb, &saved))?;
        return Ok(q);
    }
    let mut previous = None;
    let (index, at, sheet_name) = if let Some(i) = prior {
        let old = &saved[i];
        let sheet = str_param(old, "sheet").and_then(|n| wb.sheet_index(n)).ok_or_else(|| problem("The query destination sheet is missing."))?;
        let r = str_param(old, "range")
            .and_then(RangeRef::parse)
            .filter(|r| r.count() <= MAX_IMPORT_CELLS)
            .ok_or_else(|| problem("Invalid query destination."))?;
        let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
        check_area(sh, r, Some(r))?;
        if old["stamp"] != stamp(sh, r)? {
            return Err(problem("The query output has changed. Restore it or load into a new area."));
        }
        previous = Some(r);
        (sheet, r.start, sh.name.clone())
    } else if let Some((sheet, at)) = paste_target(s, p)? {
        let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
        (sheet, at, sh.name.clone())
    } else {
        if wb.protected_structure {
            return Err(problem("The workbook structure is protected."));
        }
        let mut sheet_name = str_param(p, "sheet").unwrap_or(name).to_owned();
        if wb.check_sheet_name(&sheet_name, None).is_err() {
            sheet_name = wb.next_sheet_name();
        }
        (wb.sheets.len(), CellRef::new(0, 0), sheet_name)
    };
    let end = at.offset(i64::from(src.range.height()) - 1, i64::from(src.range.width()) - 1).ok_or_else(doesnt_fit)?;
    let area = RangeRef::new(at, end);
    if let Some(sh) = wb.sheet(index) {
        check_area(sh, area, previous)?;
    }
    let new_sheet = index == wb.sheets.len();
    // Pivots on the complete output of a pivot report query follow it as it resizes.
    // A user who selects a smaller range keeps that explicit selection.
    let linked = prior.map_or(p["pivotTable"] == true, |i| saved[i]["pivotTable"] == true);
    if linked {
        q["pivotTable"] = json!(true);
    }
    q["sheet"] = json!(sheet_name);
    q["range"] = json!(area.a1());
    if prior.is_none() && depends_on(&q, &q) {
        return Err(problem("Load the query outside the sheet its append or merge steps read."));
    }
    let from = read.sheet(src.sheet).ok_or(EngineError::NoDocument)?;
    commit(s.doc_mut()?, |cx| {
        if new_sheet {
            cx.wb.sheets.push(Arc::new(Sheet::new(sheet_name.clone())));
            cx.structural = true;
        }
        if let Some(old) = previous {
            if linked && old != area {
                // XLSX round trips normalize quotes and absolute references.
                let follows = |source: &str| {
                    let (name, address) = crate::cmd::split_sheet(source);
                    name.as_deref() == Some(sheet_name.as_str()) && RangeRef::parse(address) == Some(old)
                };
                let new_source = crate::pivot::range_text(&sheet_name, area);
                for sheet in &mut cx.wb.sheets {
                    if sheet.pivots.iter().any(|pt| follows(&pt.source)) {
                        for pt in Arc::make_mut(sheet).pivots.iter_mut().filter(|pt| follows(&pt.source)) {
                            pt.source.clone_from(&new_source);
                        }
                        cx.structural = true;
                    }
                }
            }
            for c in old.iter().filter(|&c| !area.contains(c)) {
                cx.sheet_mut(index)?.set_value(c, super::Value::Empty);
                cx.changed.push((index, c));
            }
        }
        for (c, dest) in src.range.iter().zip(area.iter()) {
            let value = from.value(c);
            let source_format = &read.styles.get(from.style_id(c)).num_fmt;
            let style = cx.sheet_mut(index)?.style_id(dest);
            let style = cx.wb.styles.derive(style, |st| st.num_fmt = source_format.clone());
            cx.sheet_mut(index)?.set_cell(dest, super::Cell { value, formula: None, py: None, style });
            cx.changed.push((index, dest));
        }
        // The stamp is of the values the commit keeps.
        crate::cmd::round_area_as_displayed(&mut cx.wb, index, area);
        q["stamp"] = json!(stamp(cx.sheet_mut(index)?, area)?);
        if let Some(i) = prior {
            saved[i] = q.clone();
        } else {
            saved.push(q.clone());
        }
        store(&mut cx.wb, &saved)
    })?;
    if new_sheet {
        s.doc_mut()?.sheet_selections.push(crate::Selection::default());
    }
    if prior.is_none() {
        super::pasted(s, index, area)?;
    }
    Ok(q)
}
