use gridcraft_core::{CellError, Value, quote_sheet};
use gridcraft_formula::Expr;
use gridcraft_model::{WatchChange, WatchChanges};

use super::{
    CellRef, EngineError, Json, Result, Session, SheetViewMode, VIEWS_NAME, WATCH_NAME, Workbook, bad, bool_param, edit, json, ok, split_sheet,
    stash_get, stash_map, stash_set, stashed, str_param, target_sheet, u32_param,
};

/// Switches a sheet's view. Like zoom, the view is saved with the file but is not an edit: it
/// neither records an undo step nor marks a clean workbook as changed. Page Break Preview also
/// turns on the sheet's page breaks, which Normal view then keeps showing (as in Excel).
pub(super) fn set_view(s: &mut Session, p: &Json, mode: SheetViewMode) -> Result<Json> {
    let si = target_sheet(s, p)?;
    let d = s.doc_mut()?;
    let dirty = d.is_dirty();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    if let Some(sh) = wb.sheet_mut(si) {
        if sh.view != mode
            && sh.view_zooms.is_independent()
            && let Some(zoom) = sh.view_zooms.get(mode)
        {
            sh.zoom = zoom;
        }
        sh.view = mode;
        if mode == SheetViewMode::PageBreakPreview {
            sh.show_page_breaks = true;
        }
    }
    if !dirty {
        d.saved = d.wb.clone();
    }
    Ok(json!({"view": mode.as_str()}))
}

pub(super) fn ruler(s: &mut Session, p: &Json) -> Result<Json> {
    let on = bool_param(p, "on").unwrap_or(s.hide_ruler);
    s.hide_ruler = !on;
    Ok(json!({"on": on}))
}

/// An entry of the Watch Window list: the places of its additions in the log (see [`WatchChanges`]),
/// and its cell, as `Sheet1!B5`.
type Watch = (Vec<usize>, String);

/// The entries of the Watch Window list, or `None` without a list.
fn watches(wb: &Workbook) -> Option<Vec<Watch>> {
    let stash = stash_get(wb, WATCH_NAME);
    let cells: Vec<&str> = stash.as_array()?.iter().filter_map(Json::as_str).collect();
    // The list of a file has no log before its first change.
    let entries = Some(&wb.watch_changes.entries).filter(|entries| entries.len() == cells.len());
    let entry = |i: usize| entries.and_then(|entries| entries.get(i)).cloned().unwrap_or_else(|| vec![i]);
    Some(cells.iter().enumerate().map(|(i, cell)| (entry(i), (*cell).to_string())).collect())
}

fn set_watches(wb: &mut Workbook, list: Vec<Watch>) {
    let (entries, cells): (_, Vec<String>) = list.into_iter().unzip();
    stash_set(wb, WATCH_NAME, &json!(cells));
    wb.watch_changes.entries = entries;
}

/// The log of the changes to `list`, for the next one.
fn watch_log<'a>(wb: &'a mut Workbook, list: &[Watch]) -> &'a mut Vec<WatchChange> {
    let log = std::sync::Arc::make_mut(&mut wb.watch_changes.log);
    if log.is_empty() {
        log.extend(list.iter().map(|(_, cell)| WatchChange::Added(cell.clone())));
    }
    log
}

/// Puts `cell` on the list. One entry stands for all the watches of a cell.
fn add_watch(list: &mut Vec<Watch>, places: Vec<usize>, cell: &str) {
    match list.iter_mut().find(|(_, x)| x == cell) {
        Some((had, _)) => had.extend(places),
        None => list.push((places, cell.to_string())),
    }
}

/// Carries the current Watch Window list into the workbook that `d` restored and returns the rewrite
/// of its name there (`None` when it already held the list). The list isn't an edit: undo and redo keep
/// what was added to and taken off it when they swap in another snapshot of the workbook, whose own
/// list has the other cells where they were (see [`move_watches`]). They recalculate the formulas
/// reading the list's name from the returned rewrite: those depend on the name statically, so
/// nothing else would. In manual mode the graph is rebuilt at once and their values wait for the
/// next calculation (F9, Shift+F9, or leaving manual mode).
pub(crate) fn keep_watch_list(d: &mut crate::DocState, from: &Workbook) -> Option<crate::cmd::name_readers::Rewrite> {
    let find = |wb: &Workbook| wb.names.iter().find(|n| n.name == WATCH_NAME).cloned();
    let (log, known) = (&from.watch_changes.log, d.wb.watch_changes.log.len());
    let since = log.get(known..).unwrap_or_default();
    let mut entries = Vec::new();
    let keep = if watches(from).is_some() {
        let mut list = watches(&d.wb).unwrap_or_default();
        for (place, change) in (known..).zip(since) {
            match change {
                WatchChange::Added(cell) => add_watch(&mut list, vec![place], cell),
                WatchChange::TakenOff(watch) => list.retain_mut(|(places, _)| {
                    places.retain(|x| x != watch);
                    !places.is_empty()
                }),
            }
        }
        entries.extend(list.iter().map(|(places, _)| places.clone()));
        Some(stashed(WATCH_NAME, &list.into_iter().map(|(_, cell)| cell).collect()))
    } else {
        find(from)
    };
    let same = keep == find(&d.wb);
    if since.is_empty() && same {
        return None;
    }
    let dirty = d.is_dirty();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    wb.watch_changes = WatchChanges { log: log.clone(), entries };
    if same {
        if !dirty {
            d.saved = d.wb.clone();
        }
        return None;
    }
    let rewrite = crate::cmd::name_readers::Rewrite::before(&wb.names, WATCH_NAME);
    let mut names = wb.names_mut();
    names.retain(|n| n.name != WATCH_NAME);
    names.extend(keep);
    drop(names);
    Some(rewrite)
}

/// Moves the cells on the Watch Window list as `f` moves a formula's references (see
/// `rewrite_python_refs`), and takes off those it deletes.
pub(crate) fn move_watches(wb: &mut Workbook, f: &impl Fn(&str, Expr) -> Expr) {
    let Some(list) = watches(wb) else { return };
    let mut moved = Vec::new();
    for (places, w) in &list {
        match gridcraft_formula::parse(w).map(|cell| f("", cell)) {
            Ok(Expr::Error(_)) => {}
            Ok(cell) => add_watch(&mut moved, places.clone(), &gridcraft_formula::print(&cell)),
            Err(_) => add_watch(&mut moved, places.clone(), w),
        }
    }
    if moved != list {
        watch_log(wb, &list);
        set_watches(wb, moved);
    }
}

/// Show page breaks is a view setting: keep it on each surviving sheet across undo and redo.
/// Sheet identities persist through renames and moves; a restored sheet with no current identity
/// keeps its own snapshot value. A kept setting does not make a saved workbook dirty.
pub(crate) fn keep_page_breaks(d: &mut crate::DocState, from: &Workbook) {
    let changed: Vec<_> =
        d.wb.sheets
            .iter()
            .enumerate()
            .filter_map(|(i, sh)| {
                let on = from.sheets.iter().find(|f| f.uid.get() == sh.uid.get()).map_or(sh.show_page_breaks, |f| f.show_page_breaks);
                (sh.show_page_breaks != on).then_some((i, on))
            })
            .collect();
    if changed.is_empty() {
        return;
    }
    let dirty = d.is_dirty();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    // Only the sheets that differ are copied (`sheet_mut` unshares the sheet).
    for (i, on) in changed {
        if let Some(sh) = wb.sheet_mut(i) {
            sh.show_page_breaks = on;
        }
    }
    if !dirty {
        d.saved = d.wb.clone();
    }
}

/// Normal, Page Layout and Page Break Preview belong to the window, not to the edits: Excel doesn't
/// undo a switch between them, and `set_view` is no undo step. So undo and redo keep each sheet's
/// current view when they swap in another snapshot of the workbook, and a view kept this way
/// doesn't make a saved workbook dirty.
pub(crate) fn keep_view_modes(d: &mut crate::DocState, now: &Workbook) {
    // Sheets have no stable id. A name missing from `now` is a rename being undone or redone, which
    // keeps the sheet count and position: the sheet is the one at the same index, under a name the
    // restored snapshot doesn't have.
    let renamed = |i: usize| {
        (now.sheets.len() == d.wb.sheets.len()).then(|| now.sheets.get(i)).flatten().filter(|sh| !d.wb.sheets.iter().any(|s| s.name == sh.name))
    };
    let current = |i: usize, name: &str| now.sheets.iter().find(|sh| sh.name == name).or_else(|| renamed(i)).map(|sh| sh.view);
    let changed: Vec<(usize, SheetViewMode)> =
        d.wb.sheets.iter().enumerate().filter_map(|(i, sh)| current(i, &sh.name).filter(|v| *v != sh.view).map(|v| (i, v))).collect();
    if changed.is_empty() {
        return;
    }
    let dirty = d.is_dirty();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    for (i, v) in changed {
        if let Some(sh) = wb.sheet_mut(i) {
            sh.view = v;
        }
    }
    if !dirty {
        d.saved = d.wb.clone();
    }
}

pub(super) fn custom_views(s: &mut Session, p: &Json) -> Result<Json> {
    let d = s.doc()?;
    let mut views = stash_map(&d.wb, VIEWS_NAME);
    if let Some(name) = str_param(p, "save") {
        let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
        views[name] = json!({"sheet": d.wb.active_sheet(), "selection": d.selection.a1(), "zoom": sh.zoom, "freeze": sh.freeze});
        let v = views.clone();
        edit(s, |cx| {
            stash_set(&mut cx.wb, VIEWS_NAME, &v);
            Ok(())
        })?;
    } else if let Some(name) = str_param(p, "show") {
        let v = views.get(name).cloned().ok_or_else(|| bad("view.customViews", "no such view"))?;
        if let Some(si) = v["sheet"].as_u64() {
            s.execute("sheet.activate", json!({"sheet": si}))?;
        }
        if let Some(sel) = v["selection"].as_str() {
            s.execute("selection.set", json!({"range": sel}))?;
        }
        if let Some(z) = v["zoom"].as_u64() {
            s.execute("view.zoom", json!({"percent": z}))?;
        }
        if let Some(f) = v.get("freeze") {
            let freeze = match (f[0].as_u64(), f[1].as_u64()) {
                (Some(r), Some(c)) => u32::try_from(r).ok().zip(u32::try_from(c).ok()),
                _ => None,
            };
            edit(s, |cx| {
                let si = cx.sheet_index();
                let sheet = cx.sheet_mut(si)?;
                if sheet.freeze != freeze {
                    sheet.set_frozen_panes(freeze);
                }
                Ok(())
            })?;
        }
    } else if let Some(name) = str_param(p, "delete") {
        if let Some(o) = views.as_object_mut() {
            o.remove(name);
        }
        let v = views.clone();
        edit(s, |cx| {
            stash_set(&mut cx.wb, VIEWS_NAME, &v);
            Ok(())
        })?;
    }
    Ok(stash_get(&s.doc()?.wb, VIEWS_NAME))
}

pub(super) fn split(s: &mut Session, _: &Json) -> Result<Json> {
    let has = s.doc()?.wb.active().is_some_and(|sh| sh.freeze.is_some());
    if has { s.execute("view.unfreezePanes", json!({})) } else { s.execute("view.freezePanes", json!({})) }
}

pub(super) fn new_window(s: &mut Session, _: &Json) -> Result<Json> {
    let id = s.new_window()?;
    let doc = s.window(id).map(|w| w.doc_uid);
    Ok(json!({"window": id, "doc": doc, "title": s.window_title(id)}))
}

/// The window a window command names: `window` (an id), else `doc` (a workbook id: its most
/// recent window), else the active window.
pub(crate) fn window_param(s: &Session, cmd: &str, p: &Json) -> Result<u64> {
    let t = crate::Target::from_json(p).map_err(|e| bad(cmd, e.to_string()))?;
    s.target_window(t).map_err(|e| bad(cmd, e.to_string()))
}

/// View › Arrange All. The engine has no window geometry: it picks the windows and the layout,
/// and the interface moves its native windows ([`Session::window_list`] order, active first).
pub(super) fn arrange_all(s: &mut Session, p: &Json) -> Result<Json> {
    let arrange = match str_param(p, "arrange").unwrap_or("tiled") {
        a @ ("tiled" | "horizontal" | "vertical" | "cascade") => a,
        other => return Err(bad("view.arrangeAll", format!("`arrange` must be tiled, horizontal, vertical or cascade, not `{other}`"))),
    };
    let active = s.active_window();
    let doc = active.and_then(|w| s.window(w)).map(|w| w.doc_uid);
    let only_active = p.get("activeWorkbook").and_then(Json::as_bool).unwrap_or(false);
    let mut windows: Vec<u64> = s.windows().iter().filter(|w| !w.hidden && (!only_active || Some(w.doc_uid) == doc)).map(|w| w.id).collect();
    if let Some(at) = windows.iter().position(|w| Some(*w) == active)
        && let Some(first) = windows.get_mut(..=at)
    {
        first.rotate_right(1);
    }
    Ok(json!({"arrange": arrange, "windows": windows}))
}

pub(super) fn hide_window(s: &mut Session, p: &Json) -> Result<Json> {
    let id = window_param(s, "view.hideWindow", p)?;
    s.hide_window(id);
    ok()
}

pub(super) fn unhide_window(s: &mut Session, p: &Json) -> Result<Json> {
    let id = if p.get("window").is_some_and(|v| !v.is_null()) || p.get("doc").is_some_and(|v| !v.is_null()) {
        Some(window_param(s, "view.unhideWindow", p)?)
    } else if let Some(i) = u32_param(p, "index") {
        // A workbook's position in the document list.
        let uid = s.documents().get(i as usize).map(|d| d.uid).ok_or_else(|| bad("view.unhideWindow", "no such window"))?;
        s.windows().iter().filter(|w| w.doc_uid == uid && w.hidden).map(|w| w.id).next_back().or_else(|| s.doc_window(uid))
    } else {
        s.last_hidden_window()
    };
    if let Some(id) = id {
        s.unhide_window(id);
    }
    ok()
}

pub(super) fn switch_windows(s: &mut Session, p: &Json) -> Result<Json> {
    if p.get("window").is_some_and(|v| !v.is_null()) || p.get("doc").is_some_and(|v| !v.is_null()) {
        let id = window_param(s, "view.switchWindows", p)?;
        s.unhide_window(id);
    }
    Ok(s.window_list())
}

pub(super) fn watch_window(s: &mut Session, p: &Json) -> Result<Json> {
    let wb = &s.doc()?.wb;
    let mut list = watches(wb).unwrap_or_default();
    // A cell without a sheet is one of the sheet shown now. Listed like that, as in older files, it
    // would be another sheet's cell when that one is shown, and wouldn't follow its own. The address is
    // written as `move_watches` writes it, so `'Sheet1'!B4` finds its entry after an edit too.
    let named = |cell: &str| {
        let cell = match (split_sheet(cell), wb.active()) {
            ((None, body), Some(sh)) => format!("{}!{body}", quote_sheet(&sh.name)),
            _ => cell.to_string(),
        };
        gridcraft_formula::parse(&cell).map_or(cell, |x| gridcraft_formula::print(&x))
    };
    let mut changes = Vec::new();
    if let Some(cell) = str_param(p, "add") {
        // An entry of an older file, as it is written there, gives way to the new one.
        if named(cell) != cell {
            changes.push((cell.to_string(), false));
        }
        changes.push((named(cell), true));
    }
    if let Some(cell) = str_param(p, "remove") {
        // (The addition can have taken off the entry of an older file.)
        let listed = list.iter().any(|(_, x)| x == cell) && !changes.iter().any(|(x, _)| x == cell);
        changes.push((if listed { cell.to_string() } else { named(cell) }, false));
    }
    if !changes.is_empty() {
        let d = s.doc_mut()?;
        // The watch list is view state: don't add an undo step. A formula that reads the name
        // is recalculated all the same (the list is stored as a defined name), and when that
        // evaluated a formula the revision moves, as undo and redo move it, so caches keyed on it
        // show the new values. In manual mode the readers wait for the next calculation, and the
        // revision stays.
        let wb = std::sync::Arc::make_mut(&mut d.wb);
        let rewrite = crate::cmd::name_readers::Rewrite::before(&wb.names, WATCH_NAME);
        let log = watch_log(wb, &list);
        for (cell, on) in changes {
            match (list.iter().position(|(_, x)| *x == cell), on) {
                (None, true) => {
                    list.push((vec![log.len()], cell.clone()));
                    log.push(WatchChange::Added(cell));
                }
                (Some(i), false) => log.extend(list.remove(i).0.into_iter().map(WatchChange::TakenOff)),
                _ => {}
            }
        }
        set_watches(wb, list.clone());
        if crate::cmd::name_readers::recalc_after_rewrite(&mut d.calc, wb, rewrite) {
            d.revision += 1;
        }
    }
    let d = s.doc()?;
    let rows: Vec<Json> = list
        .iter()
        .map(|(_, w)| {
            let (sheet, body) = split_sheet(w);
            let si = sheet.map_or(Some(d.wb.active_sheet()), |n| d.wb.sheet_index(&n));
            // An entry that is no cell of the workbook (its sheet is gone) must not show another one.
            let Some((sh, c)) = si.and_then(|si| d.wb.sheet(si)).zip(CellRef::parse(body)) else {
                return json!({"cell": w, "value": Value::Error(CellError::Ref).display(), "formula": null});
            };
            json!({"cell": w, "value": sh.value(c).display(), "formula": sh.cell(c).and_then(|x| x.formula.as_ref()).map(|f| format!("={}", f.text))})
        })
        .collect();
    Ok(Json::Array(rows))
}
