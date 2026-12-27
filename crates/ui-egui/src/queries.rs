//! Saved queries task pane. Saved queries live in the workbook (see
//! `engine::cmd::extra::data::connections`); this pane only lists them and
//! runs the same `data.getData` / `data.removeQuery` commands as automation.
//! The workbook names the files its queries read, so the user approves each file before the first
//! read. The approval is for the open workbook and is never saved in it.

use crate::{SheetApp, dialogs::Dialog};
use egui::Ui;
use serde_json::{Value as Json, json};
use std::collections::HashSet;

#[derive(Default)]
pub struct State {
    // A pane can stay open across workbook switches, imports and undo.
    workbook: Option<(u64, u64)>,
    queries: Option<Json>,
    /// The files the user picked or approved, by workbook (`DocState::uid`).
    approved: HashSet<(u64, String)>,
}

pub(crate) fn open(app: &mut SheetApp, refresh: bool) {
    app.grid.pane = Some("queries".into());
    app.query_pane.queries = None;
    if refresh {
        refresh_all(app);
    }
}

/// Notes that the user, not the workbook, named this file for the active workbook.
pub(crate) fn approve(app: &mut SheetApp, path: String) {
    if let Some(doc) = app.session.active().map(|d| d.uid) {
        app.query_pane.approved.insert((doc, path));
    }
}

fn saved_queries(app: &mut SheetApp) -> Option<Vec<Json>> {
    app.run("data.queries", json!({})).ok()?.get("queries")?.as_array().cloned()
}

/// Whether the user has approved every file these queries read. If not, asks, and the answer
/// starts `action` again.
fn approved(app: &mut SheetApp, queries: &[Json], action: Json) -> bool {
    let Some(doc) = app.session.active().map(|d| d.uid) else { return false };
    let mut paths: Vec<&str> = queries.iter().filter_map(|q| q["path"].as_str()).collect();
    paths.retain(|path| !app.query_pane.approved.contains(&(doc, (*path).to_owned())));
    paths.sort_unstable();
    paths.dedup();
    if paths.is_empty() {
        return true;
    }
    let values = json!({"doc": doc, "paths": paths, "action": action});
    app.replace_dialog(|_| Some(Dialog::custom("querySources", "Read files for this workbook?", values)));
    false
}

/// A path as text that can't pass for another: control and direction characters show as codes.
fn shown_path(path: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    path.chars().map(|c| if hidden(c) { c.escape_unicode().to_string() } else { c.to_string() }).collect()
}

/// The prompt [`approved`] opens. It approves only the files it lists.
pub(crate) fn sources_dialog(app: &mut SheetApp, ui: &mut Ui, d: &Dialog, open: &mut bool) {
    let lang = app.ui.language;
    let paths: Vec<&str> = d.values.get("paths").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).collect();
    ui.label(lang.tr("This workbook's saved queries read these files from your computer. Their data can be copied into the workbook. Continue only if you expect these files."));
    ui.add_space(6.0);
    egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
        for path in &paths {
            ui.add(egui::Label::new(egui::RichText::new(shown_path(path)).monospace()).wrap());
        }
    });
    ui.add_space(8.0);
    let mut read = false;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(format!(" {} ", lang.tr("Cancel"))).clicked() {
            *open = false;
        }
        read = ui.button(format!(" {} ", lang.tr("Read files"))).clicked();
    });
    if !read {
        return;
    }
    *open = false;
    if app.session.active().map(|d| d.uid) != d.values.get("doc").and_then(Json::as_u64) {
        app.message = Some((d.title.clone(), lang.tr("Another workbook is active now, so nothing was read.").into()));
        return;
    }
    for path in paths {
        approve(app, path.to_owned());
    }
    let Some(action) = d.values.get("action") else { return };
    // The queries are read again: a file that changed since is asked about.
    let Some(name) = action["query"].as_str() else { return refresh_all(app) };
    let Some(query) = saved_queries(app).and_then(|all| all.into_iter().find(|q| q["name"] == name)) else { return };
    if action["edit"] == true { edit(app, &query) } else { refresh_one(app, &query) }
}

fn edit(app: &mut SheetApp, query: &Json) {
    // The editor previews the file.
    if approved(app, std::slice::from_ref(query), json!({"query": query["name"], "edit": true})) {
        app.edit_data_query(query);
    }
}

/// Refresh every saved query, then every pivot report, and report the outcome.
fn refresh_all(app: &mut SheetApp) {
    if !app.commit_edit(0, 0, false, false) {
        return;
    }
    let Some(queries) = saved_queries(app) else {
        app.alert("Could not read this workbook's saved queries.".into());
        return;
    };
    if !approved(app, &queries, json!({})) {
        return;
    }
    let lang = app.ui.language;
    let mut ok = 0u64;
    let mut remote = 0u64;
    let mut failed: Vec<String> = Vec::new();
    let mut stale = Vec::<String>::new();
    for query in &queries {
        let Some(name) = query.get("name").and_then(Json::as_str) else { continue };
        let sheet = query["sheet"].as_str().map(str::to_owned);
        let blocked = query["steps"].as_array().into_iter().flatten().find_map(|step| {
            let related = step["sheet"].as_str()?;
            stale.iter().find(|name| name.eq_ignore_ascii_case(related))
        });
        if let Some(source) = blocked {
            failed.push(format!("{name}: {} {source}", lang.tr("Skipped because a source did not refresh.")));
            stale.extend(sheet);
            continue;
        }
        if query["readsReport"] == true {
            let why = lang.tr("Skipped because it reads a report, which refreshes after the queries. Refresh it from the list afterwards.");
            failed.push(format!("{name}: {why}"));
            stale.extend(sheet);
            continue;
        }
        if query["remote"].is_object() && query.get("path").and_then(Json::as_str).is_none() {
            // A remote refresh needs fresh bytes from the desktop host;
            // the engine refuses it until then, so don't count it failed.
            stale.extend(sheet);
            remote += 1;
            continue;
        }
        let Some(path) = query.get("path").and_then(Json::as_str) else { continue };
        match app.run("data.getData", json!({"path": path, "refreshQuery": name})) {
            Ok(_) => ok += 1,
            Err(e) => {
                stale.extend(sheet);
                failed.push(format!("{name}: {e}"));
            }
        }
    }
    // Avoid rebuilding reports from a mixture of old and fresh values.
    let pivots = app.run("data.refreshAll", json!({"staleSheets": stale}));
    let count = |one: &str, many: &str, n: u64| lang.tr_fill(if n == 1 { one } else { many }, &[("count", &n.to_string())]);
    let mut summary = count("Refreshed {count} query", "Refreshed {count} queries", ok);
    if remote > 0 {
        summary.push_str(&count(" ({count} remote query needs the desktop host)", " ({count} remote queries need the desktop host)", remote));
    }
    if let Ok(r) = &pivots {
        if let Some(n) = r.get("refreshed").and_then(Json::as_u64) {
            summary.push_str(&count(" and {count} pivot report", " and {count} pivot reports", n));
        }
        if let Some(errors) = r.get("errors").and_then(Json::as_array) {
            for error in errors {
                failed.push(format!("Pivot: {}", error.get("error").and_then(Json::as_str).unwrap_or("unknown error")));
            }
        }
    } else if let Err(e) = &pivots {
        failed.push(format!("Pivot reports: {e}"));
    }
    app.query_pane.queries = None;
    if failed.is_empty() {
        app.message = Some(("Refresh All".into(), summary));
    } else {
        app.message =
            Some(("Refresh All".into(), lang.tr_fill("{summary}. Failed: {errors}", &[("summary", &summary), ("errors", &failed.join("; "))])));
    }
}

fn refresh_one(app: &mut SheetApp, query: &Json) {
    let (Some(name), Some(path)) = (query["name"].as_str(), query["path"].as_str()) else { return };
    // The refresh may read the cell being edited.
    if !app.commit_edit(0, 0, false, false) || !approved(app, std::slice::from_ref(query), json!({"query": name})) {
        return;
    }
    match app.run("data.getData", json!({"path": path, "refreshQuery": name})) {
        Ok(_) => app.message = Some(("Refresh".into(), format!("Refreshed {name}."))),
        Err(e) => app.alert(e),
    }
    app.query_pane.queries = None;
}

/// A remote refresh needs fresh bytes from the desktop host. Until the
/// host supplies them, the engine refuses with a message naming what is
/// missing; surface that instead of pretending the refresh ran.
fn refresh_remote(app: &mut SheetApp, query: &Json) {
    if !app.commit_edit(0, 0, false, false) {
        return;
    }
    let Some(name) = query.get("name").and_then(Json::as_str).map(str::to_owned) else { return };
    match app.run("data.getData", json!({"remote": query["remote"], "format": query["format"], "refreshQuery": name})) {
        Ok(_) => app.message = Some(("Refresh".into(), format!("Refreshed {name}."))),
        Err(e) => app.alert(e),
    }
    app.query_pane.queries = None;
}

pub fn show(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    ui.horizontal(|ui| {
        if ui.button(lang.tr("Refresh All")).clicked() {
            refresh_all(app);
        }
        ui.label(lang.tr("Refreshes saved queries and pivot reports."));
    });
    ui.add_space(6.0);
    let workbook = app.session.active().map(|doc| (doc.uid, doc.revision));
    if app.query_pane.queries.is_none() || app.query_pane.workbook != workbook {
        app.query_pane.workbook = workbook;
        app.query_pane.queries = app.run("data.queries", json!({})).ok();
    }
    let Some(saved) = app.query_pane.queries.as_ref().and_then(|r| r.get("queries").cloned()) else {
        ui.label(lang.tr("Could not read this workbook's saved queries."));
        return;
    };
    let Some(queries) = saved.as_array() else { return };
    if queries.is_empty() {
        ui.label(lang.tr("No saved queries yet. Import a file and keep it for refresh."));
        return;
    }
    for query in queries {
        let Some(name) = query.get("name").and_then(Json::as_str).map(str::to_owned) else { continue };
        let path = query.get("path").and_then(Json::as_str).map(str::to_owned);
        ui.separator();
        ui.strong(&name);
        if let Some(path) = &path {
            ui.small(shown_path(path));
        } else if let Some(remote) = query.get("remote") {
            let label = remote.get("label").and_then(Json::as_str).unwrap_or_default();
            let where_ = remote.get("site").and_then(Json::as_str).unwrap_or_default();
            let item = remote.get("item").and_then(Json::as_str).unwrap_or_default();
            ui.small(if label.is_empty() { format!("{where_} · {item} (remote)") } else { format!("{label} · {where_} (remote)") });
        }
        if query.get("connectionOnly").and_then(Json::as_bool) == Some(true) {
            ui.small(lang.tr("Connection only — no worksheet destination."));
        } else if let (Some(sheet), Some(range)) = (query.get("sheet").and_then(Json::as_str), query.get("range").and_then(Json::as_str)) {
            ui.small(format!("{sheet}!{range}"));
        }
        if let (Some(rows), Some(cols)) = (query.get("rows").and_then(Json::as_u64), query.get("cols").and_then(Json::as_u64)) {
            ui.small(format!("{rows} × {cols}"));
        }
        if let Some(steps) = query.get("steps").and_then(Json::as_array).filter(|s| !s.is_empty()) {
            ui.small(format!("{} {}", steps.len(), lang.tr("transformation steps")));
        }
        ui.horizontal(|ui| {
            if ui.button(lang.tr("Refresh")).clicked() {
                if path.is_some() { refresh_one(app, query) } else { refresh_remote(app, query) }
            }
            if path.is_some() && ui.button(lang.tr("Edit import steps")).clicked() {
                edit(app, query);
            }
            if ui.button(lang.tr("Remove")).clicked() {
                match app.run("data.removeQuery", json!({"name": name})) {
                    Ok(_) => app.query_pane.queries = None,
                    Err(e) => app.alert(e),
                }
            }
        });
    }
}
