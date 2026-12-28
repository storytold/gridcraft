use super::{
    CellRef, EngineError, Json, Result, Session, SheetViewMode, VIEWS_NAME, WATCH_NAME, Workbook, bad, bool_param, edit, json, ok, split_sheet,
    stash_get, stash_map, stash_set, str_param, target_sheet, u32_param,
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

/// Carries the current Watch Window list into a restored workbook and returns the rewrite of its
/// name there (`None` when it already held the list). The list isn't an edit (Excel
/// doesn't undo it): undo and redo keep the current list when they swap in another snapshot of the
/// workbook, and recalculate the formulas reading the list's name from the returned rewrite: those
/// depend on the name statically, so nothing else would. In manual mode the graph is rebuilt at
/// once and their values wait for the next calculation (F9, Shift+F9, or leaving manual mode).
pub(crate) fn keep_watch_list(from: &Workbook, to: &mut std::sync::Arc<Workbook>) -> Option<crate::cmd::name_readers::Rewrite> {
    let find = |wb: &Workbook| wb.names.iter().find(|n| n.name == WATCH_NAME).cloned();
    let keep = find(from);
    if keep == find(to) {
        return None;
    }
    let wb = std::sync::Arc::make_mut(to);
    let rewrite = crate::cmd::name_readers::Rewrite::before(&wb.names, WATCH_NAME);
    let mut names = wb.names_mut();
    names.retain(|n| n.name != WATCH_NAME);
    names.extend(keep);
    drop(names);
    Some(rewrite)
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
        views[name] = json!({
            "sheet": d.wb.active_sheet(),
            "sheetName": sh.name.clone(),
            "selection": d.selection.a1(),
            "zoom": sh.zoom,
            "freeze": sh.freeze
        });
        let v = views.clone();
        edit(s, |cx| {
            stash_set(&mut cx.wb, VIEWS_NAME, &v);
            Ok(())
        })?;
    } else if let Some(name) = str_param(p, "show") {
        let v = views.get(name).cloned().ok_or_else(|| bad("view.customViews", "no such view"))?;
        // A saved view names its worksheet by its persistent sheet name; existing index-based
        // views still work. The name is updated by sheet.rename and survives saving/reopening.
        let sheet = if let Some(name) = v.get("sheetName").and_then(Json::as_str) {
            Some(
                s.doc()?
                    .wb
                    .sheets
                    .iter()
                    .position(|sh| sh.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| bad("view.customViews", "the worksheet saved with that view is no longer in the workbook"))?,
            )
        } else if let Some(uid) = v.get("sheetUid").and_then(Json::as_u64) {
            // Compatibility for views written before persistent sheet names.
            s.doc()?.wb.sheets.iter().position(|sh| sh.uid.get() == uid).or_else(|| v["sheet"].as_u64().map(|si| si as usize))
        } else {
            v["sheet"].as_u64().map(|si| si as usize)
        };
        if let Some(si) = sheet {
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
        let doc = s.window(id).map(|w| w.doc_uid).unwrap_or_default();
        s.ensure_recording_workbook(doc)?;
        s.unhide_window(id);
        s.journal_recording_context();
    }
    ok()
}

pub(super) fn switch_windows(s: &mut Session, p: &Json) -> Result<Json> {
    if p.get("window").is_some_and(|v| !v.is_null()) || p.get("doc").is_some_and(|v| !v.is_null()) {
        let id = window_param(s, "view.switchWindows", p)?;
        let doc = s.window(id).map(|w| w.doc_uid).unwrap_or_default();
        s.ensure_recording_workbook(doc)?;
        s.unhide_window(id);
        s.journal_recording_context();
    }
    Ok(s.window_list())
}

/// Removes saved views for a deleted worksheet, so a later sheet taking its name is not mistaken
/// for the deleted subject.
pub(crate) fn delete_sheet_views(wb: &mut Workbook, name: &str) {
    let mut views = stash_map(wb, VIEWS_NAME);
    let mut changed = false;
    if let Some(map) = views.as_object_mut() {
        let before = map.len();
        map.retain(|_, v| v.get("sheetName").and_then(Json::as_str).is_none_or(|n| !n.eq_ignore_ascii_case(name)));
        changed = map.len() != before;
    }
    if changed {
        stash_set(wb, VIEWS_NAME, &views);
    }
}

/// Keeps saved custom views pointing at a renamed sheet by its persistent name.
pub(crate) fn rename_sheet_in_views(wb: &mut Workbook, old: &str, new: &str) {
    let mut views = stash_map(wb, VIEWS_NAME);
    let mut changed = false;
    if let Some(map) = views.as_object_mut() {
        for v in map.values_mut() {
            if v.get("sheetName").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(old))
                && let Some(o) = v.as_object_mut()
            {
                o.insert("sheetName".into(), json!(new));
                changed = true;
            }
        }
    }
    if changed {
        stash_set(wb, VIEWS_NAME, &views);
    }
}

pub(super) fn watch_window(s: &mut Session, p: &Json) -> Result<Json> {
    let mut list: Vec<String> =
        stash_get(&s.doc()?.wb, WATCH_NAME).as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let mut changed = false;
    if let Some(a) = str_param(p, "add") {
        if !list.iter().any(|x| x == a) {
            list.push(a.to_string());
        }
        changed = true;
    }
    if let Some(r) = str_param(p, "remove") {
        list.retain(|x| x != r);
        changed = true;
    }
    if changed {
        let v = json!(list.clone());
        let d = s.doc_mut()?;
        // The watch list is view state: don't add an undo step. A formula that reads the name
        // is recalculated all the same (the list is stored as a defined name), and when that
        // evaluated a formula the revision moves, as undo and redo move it, so caches keyed on it
        // show the new values. In manual mode the readers wait for the next calculation, and the
        // revision stays.
        let wb = std::sync::Arc::make_mut(&mut d.wb);
        let rewrite = crate::cmd::name_readers::Rewrite::before(&wb.names, WATCH_NAME);
        stash_set(wb, WATCH_NAME, &v);
        if crate::cmd::name_readers::recalc_after_rewrite(&mut d.calc, wb, rewrite) {
            d.revision += 1;
        }
    }
    let d = s.doc()?;
    let rows: Vec<Json> = list
        .iter()
        .map(|w| {
            let (sheet, body) = split_sheet(w);
            let si = sheet.and_then(|n| d.wb.sheet_index(&n)).unwrap_or(d.wb.active_sheet());
            let c = CellRef::parse(body).unwrap_or_default();
            let sh = d.wb.sheet(si);
            json!({"cell": w, "value": sh.map(|s| s.value(c).display()), "formula": sh.and_then(|s| s.cell(c)).and_then(|x| x.formula.as_ref()).map(|f| format!("={}", f.text))})
        })
        .collect();
    Ok(Json::Array(rows))
}
