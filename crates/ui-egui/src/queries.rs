//! Saved queries task pane. Saved queries live in the workbook (see
//! `engine::cmd::extra::data::connections`); this pane only lists them and
//! runs the same `data.getData` / `data.removeQuery` commands as automation.
//! A Refresh click is the user's confirmation of the saved source path.

use crate::SheetApp;
use egui::Ui;
use serde_json::{Value as Json, json};

#[derive(Default)]
pub struct State {
    // A pane can stay open across workbook switches, imports and undo.
    workbook: Option<(u64, u64)>,
    queries: Option<Json>,
}

pub(crate) fn open(app: &mut SheetApp, refresh: bool) {
    app.grid.pane = Some("queries".into());
    app.query_pane.queries = None;
    if refresh {
        refresh_all(app);
    }
}

/// Refresh every saved query, then every pivot report, and report the outcome.
fn refresh_all(app: &mut SheetApp) {
    if !app.commit_edit(0, 0, false, false) {
        return;
    }
    let Some(queries) = app.run("data.queries", json!({})).ok().and_then(|r| r.get("queries").cloned()) else {
        app.alert("Could not read this workbook's saved queries.".into());
        return;
    };
    let mut ok = 0usize;
    let mut remote = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut stale = Vec::<String>::new();
    for query in queries.as_array().into_iter().flatten() {
        let Some(name) = query.get("name").and_then(Json::as_str) else { continue };
        let sheet = query["sheet"].as_str().map(str::to_owned);
        let blocked = query["steps"].as_array().into_iter().flatten().find_map(|step| {
            let related = step["sheet"].as_str()?;
            stale.iter().find(|name| name.eq_ignore_ascii_case(related))
        });
        if let Some(source) = blocked {
            failed.push(format!("{name}: {} {source}", app.ui.language.tr("Skipped because a source did not refresh.")));
            stale.extend(sheet);
            continue;
        }
        if query["readsReport"] == true {
            let why =
                app.ui.language.tr("Skipped because it reads a report, which refreshes after the queries. Refresh it from the list afterwards.");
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
    let mut summary = format!("Refreshed {ok} quer{}", if ok == 1 { "y" } else { "ies" });
    if remote > 0 {
        summary.push_str(&format!(" ({} remote quer{} need the desktop host)", remote, if remote == 1 { "y" } else { "ies" }));
    }
    if let Ok(r) = &pivots {
        if let Some(n) = r.get("refreshed").and_then(Json::as_u64) {
            summary.push_str(&format!(" and {n} pivot report{}", if n == 1 { "" } else { "s" }));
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
        app.message = Some(("Refresh All".into(), format!("{summary}. Failed: {}", failed.join("; "))));
    }
}

fn refresh_one(app: &mut SheetApp, name: &str, path: &str) {
    // The refresh may read the cell being edited.
    if !app.commit_edit(0, 0, false, false) {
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
            ui.small(path);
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
                match &path {
                    Some(path) => refresh_one(app, &name, path),
                    None => refresh_remote(app, query),
                }
            }
            if path.is_some() && ui.button(lang.tr("Edit import steps")).clicked() {
                app.edit_data_query(query);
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
