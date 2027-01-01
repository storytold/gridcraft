//! Get & Transform: the `query.*` commands, which create, change, load and refresh the queries a
//! workbook keeps. Refresh All (`data.refreshAll`) refreshes them before the PivotTables.
//!
//! A query is evaluated outside the edit and written in one undoable step; one that fails changes
//! nothing. The queries of a workbook opened from a file read files only once the user allows it
//! (`query.allow`): a file someone else made could otherwise pull in any file the user can open.

use gridcraft_core::CellRef;
use gridcraft_model::query::{LoadTo, MAX_NAME, MAX_QUERIES, MAX_STEPS, Query, QuerySource, QueryStatus, QueryStep, StepOp};
use serde_json::{Value as Json, json};

use super::{CommandSpec, Ctx, EngineError, Result, Session, Workbook, bad, bool_param, cmd, edit, has_doc, str_param};
use crate::query::{EvalCx, MAX_QUERY_DEPTH, QResult, QTable, load, sources};

/// Rows a preview returns unless asked for another number.
const PREVIEW_ROWS: usize = 1_000;
const MAX_PREVIEW_ROWS: usize = 100_000;

const NOT_ALLOWED: &str = "This workbook came from a file and its queries read other files, which is turned off until you allow it (`query.allow`; `query.list` shows the files).";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "query.list", "List Queries", [], None, "{} → [{name, source, file, steps, load, rows, blocked}]", has_doc, list),
        cmd!(query "query.get", "Get Query", [], None, "{name} → the query's definition: {name, source, steps, load, …}", has_doc, get),
        cmd!(
            query "query.items",
            "Query Source Items",
            [],
            None,
            "{source: {kind: workbook, path} | {kind: currentWorkbook}} → {items: [{name, kind, detail}]} the source offers (sheets, tables, names)",
            has_doc,
            items
        ),
        cmd!(
            query "query.preview",
            "Preview Query",
            [],
            None,
            "{name? | source, steps?, step?: how many steps to apply (0 = the source alone), rows?: 1000} → {columns, types, rows, rowCount}",
            has_doc,
            preview
        ),
        cmd!(
            "query.create",
            "Create Query",
            [],
            None,
            "{source: {kind: csv, path, delimiter?, encoding?} | {kind: folder, path, extension?: csv, headers?: true, delimiter?, encoding?, sheet?: for workbooks} (every such file in it, one under the other) | {kind: text, text, delimiter?} | {kind: workbook, path, item, item_kind?: sheet|table|definedName} | {kind: currentWorkbook, name} | {kind: query, name} | {kind: blank}, steps?: [{op, …}] (default: headers and types as found), name?, load?: table|connectionOnly, sheet? (default: a new one), cell?} → {query, rows, cols, table, sheet, range}",
            has_doc,
            create
        ),
        cmd!(
            "query.edit",
            "Edit Query",
            [],
            None,
            "{name, source?, steps?: [{op, …}], newName?, description?, inRefreshAll?, refresh?: bool (default: when the source or the steps change)} → {query, …}",
            has_doc,
            change
        ),
        cmd!(
            "query.delete",
            "Delete Query",
            [],
            None,
            "{name, deleteTable?: bool (default: the loaded table stays, as plain data)}",
            has_doc,
            delete
        ),
        cmd!(
            "query.load",
            "Load Query To…",
            [],
            None,
            "{name, to?: table|connectionOnly, sheet?: existing sheet (else a new one), cell?: \"A1\"} moves the loaded table there → {query, …}",
            has_doc,
            load_to
        ),
        cmd!(
            "query.refresh",
            "Refresh Query",
            [],
            None,
            "{name?} (default: the query that loaded the table at the active cell) → {query, rows, errors?: values that couldn't be read, left empty, …}",
            has_doc,
            refresh
        ),
        cmd!(noundo "query.allow", "Allow Queries to Read Files", [], None, "{allowed?: bool} for this workbook, until it is closed → {allowed}", has_doc, allow),
    ]
}

// ---------------------------------------------------------------- finding and checking

fn query_index(d: &crate::DocState, name: &str) -> Result<usize> {
    d.wb.queries.iter().position(|q| q.name.eq_ignore_ascii_case(name)).ok_or_else(|| bad("query", format!("no query named `{name}`")))
}

/// The query `name` names, and its index.
fn named(s: &Session, p: &Json, id: &str) -> Result<(usize, Query)> {
    let name = str_param(p, "name").ok_or_else(|| bad(id, "missing `name`"))?;
    let d = s.doc()?;
    let qi = query_index(d, name)?;
    let q = d.wb.queries.get(qi).cloned().ok_or_else(|| bad(id, "the query is gone"))?;
    Ok((qi, q))
}

/// The query whose loaded table holds the active cell.
fn active_query(d: &crate::DocState) -> Option<usize> {
    let t = d.wb.active()?.tables.iter().find(|t| t.range.contains(d.selection.active))?;
    d.wb.queries.iter().position(|q| loads_into(q, &t.name))
}

fn loads_into(q: &Query, table: &str) -> bool {
    q.load.to == LoadTo::Table && q.load.table.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(table))
}

/// A query name trimmed and checked: not empty, not too long, no control characters.
fn checked_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > MAX_NAME || n.chars().any(char::is_control) {
        return Err(EngineError::Other(format!("A query name needs 1 to {MAX_NAME} characters and no control characters.")));
    }
    Ok(n.to_string())
}

/// `base`, or `base (2)`, `base (3)`… when a query has that name already.
fn unique_query_name(wb: &Workbook, base: &str) -> String {
    let taken = |n: &str| wb.queries.iter().any(|q| q.name.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_string();
    }
    let stem: String = base.chars().take(MAX_NAME - 6).collect();
    (2..).map(|k| format!("{stem} ({k})")).find(|n| !taken(n)).unwrap_or(stem)
}

/// The `steps` parameter, each step named: as given, else after its operation (`Removed Columns`,
/// `Removed Columns1`).
fn steps_param(p: &Json) -> Result<Option<Vec<QueryStep>>> {
    let Some(v) = p.get("steps") else { return Ok(None) };
    let mut steps: Vec<QueryStep> = serde_json::from_value(v.clone()).map_err(|e| bad("steps", e.to_string()))?;
    if steps.len() > MAX_STEPS {
        return Err(bad("steps", format!("a query can have at most {MAX_STEPS} steps")));
    }
    let mut used: std::collections::HashSet<String> = std::iter::once("source".to_string()).collect();
    for given in [true, false] {
        for st in &mut steps {
            if st.name.trim().is_empty() == given {
                continue;
            }
            let base = if given { checked_name(&st.name)? } else { st.op.default_name().to_string() };
            let mut name = base.clone();
            let mut k = 1;
            while !used.insert(name.to_lowercase()) {
                name = format!("{base}{k}");
                k += 1;
            }
            st.name = name;
        }
    }
    Ok(Some(steps))
}

/// The `source` parameter. A file is kept by its full path, so a refresh finds it from anywhere.
fn source_param(p: &Json) -> Result<Option<QuerySource>> {
    let Some(v) = p.get("source") else { return Ok(None) };
    let mut v = v.clone();
    // Listing what a workbook offers comes before knowing what to pick.
    if let Some(o) = v.as_object_mut() {
        let missing = match o.get("kind").and_then(Json::as_str) {
            Some("workbook") => Some("item"),
            Some("currentWorkbook") => Some("name"),
            _ => None,
        };
        if let Some(k) = missing {
            o.entry(k).or_insert(json!(""));
        }
    }
    let mut src: QuerySource = serde_json::from_value(v).map_err(|e| bad("source", e.to_string()))?;
    if let QuerySource::Csv { path, .. } | QuerySource::Workbook { path, .. } | QuerySource::Folder { path, .. } = &mut src
        && let Ok(full) = std::path::absolute(&*path)
        && let Some(full) = full.to_str()
    {
        *path = full.to_string();
    }
    Ok(Some(src))
}

/// Applies `load` (or `to`), `sheet` and `cell` to where the query loads.
fn load_params(s: &Session, p: &Json, q: &mut Query) -> Result<()> {
    q.load.to = match str_param(p, "load").or_else(|| str_param(p, "to")) {
        None | Some("table") => LoadTo::Table,
        Some("connectionOnly") => LoadTo::ConnectionOnly,
        Some(other) => return Err(bad("load", format!("`{other}` isn't table or connectionOnly"))),
    };
    q.load.sheet = str_param(p, "sheet").map(str::to_string);
    q.load.cell = str_param(p, "cell").map(str::to_string);
    if let Some(sheet) = &q.load.sheet
        && s.doc()?.wb.sheet_index(sheet).is_none()
    {
        return Err(bad("sheet", format!("no sheet named `{sheet}`")));
    }
    if let Some(cell) = &q.load.cell {
        if q.load.sheet.is_none() {
            return Err(bad("cell", "`cell` needs the `sheet` it is on"));
        }
        CellRef::parse(&cell.replace('$', "")).ok_or_else(|| bad("cell", format!("`{cell}` isn't a cell")))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- what a query reads

/// Calls `f` with `q` and every query it reads, directly or through others.
fn with_references<'a>(wb: &'a Workbook, q: &'a Query, f: &mut impl FnMut(&'a Query)) {
    let mut seen: Vec<&str> = vec![&q.name];
    let mut next = vec![q];
    // Deeper chains than a query may have fail when they are evaluated.
    for _ in 0..=MAX_QUERY_DEPTH {
        let mut names: Vec<&str> = Vec::new();
        for q in std::mem::take(&mut next) {
            f(q);
            names.extend(q.steps.iter().flat_map(|st| st.op.referenced_queries()));
            if let QuerySource::Query { name } = &q.source {
                names.push(name);
            }
        }
        for n in names {
            if !seen.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                seen.push(n);
                next.extend(wb.queries.iter().find(|q| q.name.eq_ignore_ascii_case(n)));
            }
        }
    }
}

/// Whether evaluating `q` reads a file.
fn reads_files(wb: &Workbook, q: &Query) -> bool {
    let mut yes = false;
    with_references(wb, q, &mut |q| yes |= q.source.is_external());
    yes
}

/// Whether evaluating `q` reads the table that `other` loads.
fn reads_table_of(wb: &Workbook, q: &Query, other: &Query) -> bool {
    let mut yes = false;
    with_references(wb, q, &mut |q| yes |= matches!(&q.source, QuerySource::CurrentWorkbook { name } if loads_into(other, name)));
    yes
}

/// Whether a workbook's queries read files, for the consent a workbook opened from a file needs.
pub(crate) fn has_file_queries(wb: &Workbook) -> bool {
    wb.queries.iter().any(|q| q.source.is_external())
}

fn files_allowed(d: &crate::DocState) -> std::result::Result<(), String> {
    if d.queries_allowed { Ok(()) } else { Err(NOT_ALLOWED.into()) }
}

// ---------------------------------------------------------------- evaluating and storing

fn evaluate(d: &crate::DocState, draft: Option<&Query>, q: &Query) -> QResult<std::sync::Arc<QTable>> {
    let mut cx = EvalCx::new(&d.wb, files_allowed(d));
    cx.draft = draft;
    cx.evaluate(q, None)
}

/// Loads the result `t` of query `qi`; a sheet this added goes to `new_sheet`.
fn store(cx: &mut Ctx<'_>, qi: usize, t: &QTable, new_sheet: &mut Option<usize>) -> QResult<Json> {
    let q = cx.wb.queries.get(qi).ok_or("The query is missing.")?;
    let mut j = json!({"query": q.name, "rows": t.rows.len(), "cols": t.columns.len()});
    if q.load.to == LoadTo::Table {
        let errors = t.rows.iter().flatten().filter(|v| matches!(v, gridcraft_core::Value::Error(_) | gridcraft_core::Value::Array(_))).count();
        if errors > 0 {
            j["errors"] = json!(errors);
        }
        let l = load::write(cx, qi, t)?;
        *new_sheet = l.new_sheet;
        j["table"] = json!(l.table);
        j["range"] = json!(l.range.a1());
        j["sheet"] = json!(cx.wb.sheet(l.sheet).map(|sh| sh.name.clone()));
    }
    if let Some(q) = cx.wb.queries.get_mut(qi) {
        q.status = QueryStatus { rows: Some(t.rows.len() as u64), columns: Some(t.columns.len() as u64) };
    }
    Ok(j)
}

/// Commits an edit that may add a sheet, keeping the per-sheet selections in step.
fn edit_and_load<R>(s: &mut Session, f: impl FnOnce(&mut Ctx<'_>, &mut Option<usize>) -> Result<R>) -> Result<R> {
    let mut new_sheet = None;
    let r = edit(s, |cx| f(cx, &mut new_sheet))?;
    if let Some(at) = new_sheet {
        let d = s.doc_mut()?;
        d.sheet_selections.insert(at.min(d.sheet_selections.len()), crate::Selection::default());
    }
    Ok(r)
}

/// References to query `old` in other queries, renamed to `new`.
fn rename_references(queries: &mut [Query], old: &str, new: &str) {
    let rename = |n: &mut String| {
        if n.eq_ignore_ascii_case(old) {
            *n = new.to_string();
        }
    };
    for q in queries.iter_mut() {
        if let QuerySource::Query { name } = &mut q.source {
            rename(name);
        }
        for st in &mut q.steps {
            match &mut st.op {
                StepOp::MergeQueries { query, .. } => rename(query),
                StepOp::AppendQueries { queries } => queries.iter_mut().for_each(rename),
                _ => {}
            }
        }
    }
}

/// Stores `q` as query `at` (a new one without it) and, with `run`, evaluates and loads it, all in
/// one step: when the query can't be read or loaded, nothing changes.
fn save(s: &mut Session, at: Option<usize>, q: Query, run: bool) -> Result<Json> {
    let result = run.then(|| evaluate(s.doc()?, Some(&q), &q).map_err(EngineError::Other)).transpose()?;
    edit_and_load(s, |cx, new_sheet| {
        let name = q.name.clone();
        let qi = at.unwrap_or(cx.wb.queries.len());
        // Loading somewhere else leaves the table it had behind.
        let left = match cx.wb.queries.get(qi) {
            Some(old) if old.load.table != q.load.table => old.load.table.clone(),
            _ => None,
        };
        if let Some(t) = left {
            load::remove_table(cx, &t).map_err(EngineError::Other)?;
        }
        match cx.wb.queries.get_mut(qi) {
            Some(slot) => {
                let old = std::mem::replace(slot, q);
                rename_references(&mut cx.wb.queries, &old.name, &name);
            }
            None => cx.wb.queries.push(q),
        }
        match &result {
            Some(t) => store(cx, qi, t, new_sheet).map_err(EngineError::Other),
            None => Ok(json!({"query": name})),
        }
    })
}

/// Refreshes the queries at `idx`, each on its own: one that fails keeps its last data and is
/// reported. A query that reads a table another of them loads waits for it, and for the formulas
/// in that table to calculate.
fn refresh_queries(s: &mut Session, idx: Vec<usize>) -> Result<Vec<Json>> {
    let mut out = Vec::with_capacity(idx.len());
    let mut pending = idx;
    while !pending.is_empty() {
        let d = s.doc()?;
        let get = |i: usize| d.wb.queries.get(i);
        let waits = |i: usize| get(i).is_some_and(|q| pending.iter().any(|&o| o != i && get(o).is_some_and(|other| reads_table_of(&d.wb, q, other))));
        let (later, mut now): (Vec<usize>, Vec<usize>) = pending.iter().copied().partition(|&i| waits(i));
        // Queries that feed each other in a circle can't all go last.
        pending = if now.is_empty() {
            now = later;
            vec![]
        } else {
            later
        };
        let mut cx = EvalCx::new(&d.wb, files_allowed(d));
        let results: Vec<(usize, String, QResult<std::sync::Arc<QTable>>)> =
            now.into_iter().filter_map(|i| get(i).map(|q| (i, q.name.clone(), cx.evaluate(q, None)))).collect();
        for (qi, name, r) in results {
            // One edit each, so a load that fails takes back only its own changes.
            let done = r.map_err(EngineError::Other).and_then(|t| edit_and_load(s, |cx, new| store(cx, qi, &t, new).map_err(EngineError::Other)));
            out.push(done.unwrap_or_else(|e| json!({"query": name, "error": e.to_string()})));
        }
    }
    Ok(out)
}

/// Refreshes every query that takes part in Refresh All.
pub(super) fn refresh_all(s: &mut Session) -> Result<Vec<Json>> {
    let idx = s.doc()?.wb.queries.iter().enumerate().filter(|(_, q)| q.refresh.in_refresh_all).map(|(i, _)| i).collect();
    refresh_queries(s, idx)
}

// ---------------------------------------------------------------- commands

fn list(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let one = |q: &Query| {
        json!({
            "name": q.name,
            "description": q.description,
            "source": serde_json::to_value(&q.source).ok().and_then(|v| v.get("kind").cloned()),
            "file": q.source.location(),
            "steps": q.steps.len(),
            "load": q.load,
            "rows": q.status.rows,
            "blocked": !d.queries_allowed && reads_files(&d.wb, q),
        })
    };
    Ok(Json::Array(d.wb.queries.iter().map(one).collect()))
}

fn get(s: &mut Session, p: &Json) -> Result<Json> {
    let (_, q) = named(s, p, "query.get")?;
    serde_json::to_value(q).map_err(|e| EngineError::Other(e.to_string()))
}

fn items(s: &mut Session, p: &Json) -> Result<Json> {
    let src = source_param(p)?.ok_or_else(|| bad("query.items", "missing `source`"))?;
    let d = s.doc()?;
    let items = sources::items(&mut EvalCx::new(&d.wb, files_allowed(d)), &src).map_err(EngineError::Other)?;
    Ok(json!({"items": items}))
}

fn preview(s: &mut Session, p: &Json) -> Result<Json> {
    let mut q = match str_param(p, "name") {
        Some(_) => named(s, p, "query.preview")?.1,
        None => Query::new("", QuerySource::Blank),
    };
    match source_param(p)? {
        Some(src) => q.source = src,
        None if q.name.is_empty() => return Err(bad("query.preview", "missing `name` or `source`")),
        None => {}
    }
    if let Some(steps) = steps_param(p)? {
        q.steps = steps;
    }
    let count = |k: &str| p.get(k).and_then(Json::as_u64).map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let d = s.doc()?;
    let mut cx = EvalCx::new(&d.wb, files_allowed(d));
    cx.draft = Some(&q);
    let t = cx.evaluate(&q, count("step")).map_err(EngineError::Other)?;
    let rows = count("rows").unwrap_or(PREVIEW_ROWS).min(MAX_PREVIEW_ROWS);
    Ok(json!({
        "columns": t.columns,
        "types": t.types,
        "rows": t.rows.iter().take(rows).map(|r| r.iter().map(value_json).collect()).collect::<Vec<Json>>(),
        "rowCount": t.rows.len(),
    }))
}

fn value_json(v: &gridcraft_core::Value) -> Json {
    use gridcraft_core::Value;
    match v {
        Value::Empty => Json::Null,
        Value::Number(n) => json!(n),
        Value::Bool(b) => json!(b),
        Value::Text(t) => json!(t.as_ref()),
        Value::Error(e) => json!({"error": e.as_str()}),
        Value::Array(_) => json!({"error": "#VALUE!"}),
    }
}

/// The name a new query takes from its source: the file's, the sheet's, the table's.
fn default_name(src: &QuerySource) -> String {
    let name = match src {
        QuerySource::Csv { path, .. } | QuerySource::Folder { path, .. } => {
            std::path::Path::new(path).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or_default()
        }
        QuerySource::Workbook { item: name, .. } | QuerySource::CurrentWorkbook { name } | QuerySource::Query { name } => name,
        QuerySource::Text { .. } | QuerySource::Blank => "",
    };
    let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    if name.trim().is_empty() { "Query1".into() } else { name.trim().to_string() }
}

fn create(s: &mut Session, p: &Json) -> Result<Json> {
    let src = source_param(p)?.ok_or_else(|| bad("query.create", "missing `source`"))?;
    let name = str_param(p, "name").map_or_else(|| Ok(default_name(&src)), checked_name)?;
    let d = s.doc()?;
    if d.wb.queries.len() >= MAX_QUERIES {
        return Err(EngineError::Other(format!("A workbook can hold at most {MAX_QUERIES} queries.")));
    }
    let mut q = Query::new(unique_query_name(&d.wb, &name), src);
    q.steps = match steps_param(p)? {
        Some(steps) => steps,
        None => {
            let raw = sources::table(&mut EvalCx::new(&d.wb, files_allowed(d)), &q.source).map_err(EngineError::Other)?;
            sources::auto_steps(&q.source, &raw, d.wb.region, d.wb.date_system)
        }
    };
    load_params(s, p, &mut q)?;
    save(s, None, q, true)
}

fn change(s: &mut Session, p: &Json) -> Result<Json> {
    let (qi, old) = named(s, p, "query.edit")?;
    let mut q = old.clone();
    if let Some(src) = source_param(p)? {
        q.source = src;
    }
    if let Some(steps) = steps_param(p)? {
        q.steps = steps;
    }
    if let Some(n) = str_param(p, "newName") {
        q.name = checked_name(n)?;
        if s.doc()?.wb.queries.iter().enumerate().any(|(i, x)| i != qi && x.name.eq_ignore_ascii_case(&q.name)) {
            return Err(EngineError::Other(format!("A query named '{}' already exists.", q.name)));
        }
    }
    if let Some(d) = str_param(p, "description") {
        q.description = d.chars().take(4096).collect();
    }
    if let Some(b) = bool_param(p, "inRefreshAll") {
        q.refresh.in_refresh_all = b;
    }
    let run = bool_param(p, "refresh").unwrap_or(q.source != old.source || q.steps != old.steps);
    save(s, Some(qi), q, run)
}

fn delete(s: &mut Session, p: &Json) -> Result<Json> {
    let (qi, q) = named(s, p, "query.delete")?;
    let table = q.load.table.filter(|_| bool_param(p, "deleteTable").unwrap_or(false));
    edit(s, |cx| {
        if qi < cx.wb.queries.len() {
            cx.wb.queries.remove(qi);
        }
        if let Some(t) = table {
            load::remove_table(cx, &t).map_err(EngineError::Other)?;
        }
        Ok(json!({"deleted": q.name}))
    })
}

fn load_to(s: &mut Session, p: &Json) -> Result<Json> {
    let (qi, mut q) = named(s, p, "query.load")?;
    q.load = Default::default();
    load_params(s, p, &mut q)?;
    save(s, Some(qi), q, true)
}

fn refresh(s: &mut Session, p: &Json) -> Result<Json> {
    let d = s.doc()?;
    let qi = match str_param(p, "name") {
        Some(n) => query_index(d, n)?,
        None => active_query(d).ok_or_else(|| EngineError::Other("Select a cell in a table that a query loaded, or name the query.".into()))?,
    };
    let q = d.wb.queries.get(qi).ok_or_else(|| bad("query.refresh", "the query is gone"))?;
    let t = evaluate(d, None, q).map_err(EngineError::Other)?;
    edit_and_load(s, |cx, new| store(cx, qi, &t, new).map_err(EngineError::Other))
}

fn allow(s: &mut Session, p: &Json) -> Result<Json> {
    // Only a missing `allowed` means yes; `"false"`, `0` or `null` are mistakes, not consent.
    let allowed = match p.get("allowed") {
        None => true,
        Some(Json::Bool(b)) => *b,
        Some(_) => return Err(bad("query.allow", "`allowed` must be true or false")),
    };
    s.doc_mut()?.queries_allowed = allowed;
    Ok(json!({"allowed": allowed}))
}
