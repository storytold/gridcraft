use egui::Modifiers;
use gridcraft_engine::model::Visibility;

use super::show::ok_cancel_with_button_priority;
use super::{Dialog, Json, Key, SheetApp, json};

/// Draws the Find/Replace form with case, whole-cell and workbook options, requests field focus once, and runs find/replace with the current parameters.
pub(super) fn find(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog) {
    // The dialog stays open over the sheet, so Undo and Redo reach the workbook (a Replace All
    // is undone without closing it first); inside a text box they edit the typed text instead.
    // A modal message blocks workbook shortcuts; otherwise use the grid's own shortcut table.
    if app.message.is_none() && !ui.ctx().text_edit_focused() {
        let pressed = ui.input_mut(|i| {
            [(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z), (Modifiers::COMMAND, Key::Z), (Modifiers::COMMAND, Key::Y)]
                .into_iter()
                .find(|&(m, key)| i.consume_key(m, key))
        });
        if let Some((m, key)) = pressed {
            crate::ribbon::shortcut(app, key, m);
        }
    }
    ui.horizontal(|ui| {
        for tab in ["Find", "Replace"] {
            if ui.selectable_label(d.tab == tab, tab).clicked() {
                d.tab = tab.into();
            }
        }
    });
    let mut what = d.values.get("what").and_then(Json::as_str).unwrap_or("").to_string();
    let mut with = d.values.get("with").and_then(Json::as_str).unwrap_or("").to_string();
    let what_id = ui.make_persistent_id("find.what");
    let with_id = ui.make_persistent_id("find.with");
    // Enter in a text box (or with nothing focused) runs Find Next. It is taken before the boxes
    // are drawn, so the box keeps the cursor and the "couldn't find" message opened by this press
    // stays up instead of being dismissed by it; a focused button still gets its own Enter.
    let focused = ui.ctx().memory(|m| m.focused());
    let enter_field = focused.filter(|&f| f == what_id || f == with_id);
    let consumed = (focused.is_none() || enter_field.is_some()) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let enter = consumed || ui.input(|i| i.key_pressed(Key::Enter));
    // A message over the dialog takes the cursor; once it is closed the cursor goes back to the box
    // Enter was pressed in, so a mistyped search can be corrected at once (#5412). Asked for while
    // no widget has focus, until the box holds it where it can stay (the closed message's layer
    // blocks the dialog one frame longer). Focus on any other widget (Tab, a click) ends the
    // request. Memory's focus, not `Response::has_focus`, which is also false while the window
    // itself is in the background.
    let mut refocus = if app.message.is_none() { d.values.get("refocus").and_then(Json::as_str).map(str::to_owned) } else { None };
    let refocus_id = match refocus.as_deref() {
        Some("what") => Some(what_id),
        Some("with") if d.tab == "Replace" => Some(with_id),
        // The Replace tab was left: there is no "Replace with" box to go back to.
        _ => None,
    };
    let layer = ui.layer_id();
    let done = refocus_id.is_none_or(|id| {
        ui.memory(|m| match m.focused() {
            Some(f) if f == id => m.allows_interaction(layer),
            Some(_) => true,
            None => false,
        })
    });
    if refocus.is_some() && done {
        d.values.remove("refocus");
        refocus = None;
    }
    // Noted after the check above, so it is first acted on in a later frame, after the Find Next
    // this press runs has had the chance to open a message.
    if consumed && let Some(f) = enter_field {
        d.values.insert("refocus".into(), json!(if f == with_id { "with" } else { "what" }));
    }
    ui.horizontal(|ui| {
        let label = ui.label("Find what:");
        let r = ui.add(egui::TextEdit::singleline(&mut what).id(what_id).desired_width(260.0)).labelled_by(label.id);
        // Like Excel, the cursor starts in "Find what" - asked for once, so clicking another field still works.
        if !d.values.contains_key("focused") || refocus.as_deref() == Some("what") {
            r.request_focus();
            d.values.insert("focused".into(), json!(true));
        }
    });
    if d.tab == "Replace" {
        ui.horizontal(|ui| {
            let label = ui.label("Replace with:");
            let r = ui.add(egui::TextEdit::singleline(&mut with).id(with_id).desired_width(244.0)).labelled_by(label.id);
            if refocus.as_deref() == Some("with") {
                r.request_focus();
            }
        });
    }
    let mut case = d.values.get("matchCase").and_then(Json::as_bool).unwrap_or(false);
    let mut whole = d.values.get("wholeCell").and_then(Json::as_bool).unwrap_or(false);
    let mut wb = d.values.get("within").and_then(Json::as_str) == Some("workbook");
    ui.horizontal(|ui| {
        ui.checkbox(&mut case, "Match case");
        ui.checkbox(&mut whole, "Match entire cell contents");
        ui.checkbox(&mut wb, "Within workbook");
    });
    d.values.insert("what".into(), json!(what));
    d.values.insert("with".into(), json!(with));
    d.values.insert("matchCase".into(), json!(case));
    d.values.insert("wholeCell".into(), json!(whole));
    d.values.insert("within".into(), json!(if wb { "workbook" } else { "sheet" }));
    // As in Excel, a selected range (more than one cell) limits the search on the sheet to it.
    // One selected cell, merged or not, searches the sheet, as in Excel.
    let range_selected = app.session.active().is_some_and(|doc| {
        let sel = &doc.selection;
        let one_merged = sel.ranges.len() == 1 && doc.wb.active().and_then(|sh| sh.merge_at(sel.current().start)).is_some_and(|m| m == sel.current());
        !sel.is_single_cell() && !one_merged
    });
    let within = if wb {
        "workbook"
    } else if range_selected {
        "selection"
    } else {
        "sheet"
    };
    let base = json!({"what": what, "matchCase": case, "wholeCell": whole, "within": within});
    ui.horizontal(|ui| {
        if d.tab == "Replace" {
            if ui.button("Replace All").clicked() {
                let mut p = base.clone();
                p["with"] = json!(with);
                p["all"] = json!(true);
                match app.run("edit.replace", p) {
                    Ok(r) => app.toast = Some((format!("All done. We made {} replacements.", r["replaced"]), crate::now_ms())),
                    Err(e) => app.message = Some(("Find and Replace".into(), crate::clean_error(&e))),
                }
            }
            if ui.button("Replace").clicked() {
                let mut p = base.clone();
                p["with"] = json!(with);
                p["all"] = json!(false);
                let _ = app.run("edit.replace", p);
                let _ = app.run("edit.find", base.clone());
            }
        }
        if ui.button("Find All").clicked() {
            let mut p = base.clone();
            p["all"] = json!(true);
            d.result = app.run("edit.find", p).ok();
        }
        if ui.button("Find Next").clicked() || enter {
            if let Err(e) = app.run("edit.find", base.clone()) {
                app.message = Some(("Find and Replace".into(), crate::clean_error(&e)));
            }
            app.grid.ensure_visible = true;
        }
    });
    if let Some(r) = &d.result
        && let Some(list) = r["results"].as_array()
    {
        ui.separator();
        ui.label(format!("{} cell(s) found", list.len()));
        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for item in list {
                let label = format!(
                    "{}  {}  {}",
                    item["sheet"].as_str().unwrap_or(""),
                    item["cell"].as_str().unwrap_or(""),
                    item["value"].as_str().unwrap_or("")
                );
                if ui.selectable_label(false, label).clicked() {
                    if let Some(s) = item["sheet"].as_str() {
                        let _ = app.run("sheet.activate", json!({"sheet": s}));
                    }
                    let _ = app.run("selection.set", json!({"cell": item["cell"]}));
                    app.grid.ensure_visible = true;
                }
            }
        });
    }
}

/// What the Go To dialog lists: the named ranges of every sheet, then the references gone to
/// before, newest first.
pub(super) fn go_to_entries(app: &SheetApp) -> Vec<String> {
    app.session
        .active()
        .map(|doc| {
            let mut v = gridcraft_engine::cmd::edit::go_to_names(&doc.wb, doc.wb.active_sheet());
            v.extend(doc.go_to_recent.iter().cloned());
            v
        })
        .unwrap_or_default()
}

/// Lists visible worksheets in workbook order. Keep the button and its action tied to the open
/// workbook and sheet, even if an automation command moves a sheet while the dialog is open.
fn go_to_sheets(app: &SheetApp, ui: &mut egui::Ui, row_height: f32) -> Option<(u64, u64)> {
    let doc = app.session.active()?;
    let sheets: Vec<_> = doc.wb.sheets.iter().filter(|sheet| sheet.visibility == Visibility::Visible).collect();
    ui.label(app.ui.language.tr("Visible sheets"));
    let mut target = None;
    egui::ScrollArea::vertical().id_salt("go-to-sheets").max_height(100.0).show_rows(ui, row_height, sheets.len(), |ui, rows| {
        for sheet in sheets.get(rows).unwrap_or_default() {
            let id = (doc.uid, sheet.uid.get());
            let scope = egui::UiBuilder::new().scope_id(ui.scope_id().with(id));
            if ui.scope_builder(scope, |ui| ui.button(&sheet.name)).inner.clicked() {
                target = Some(id);
            }
        }
    });
    target
}

/// Draws the workbook's sheets and its virtualized name/reference list, with the existing reference
/// field and Go To Special route.
pub(super) fn go_to(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool) {
    let lang = app.ui.language;
    let entries: Vec<String> =
        d.result.as_ref().and_then(Json::as_array).map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect()).unwrap_or_default();
    let current = d.values.get("reference").and_then(Json::as_str).unwrap_or("").to_string();
    // A workbook can hold thousands of names: only the rows in view are laid out.
    let row_height = ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
    if let Some((doc_id, sheet_id)) = go_to_sheets(app, ui, row_height) {
        // A sheet button owns Enter, even if committing the edit opens a validation alert.
        ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        if app.editor.as_ref().is_some_and(|edit| !edit.can_point()) && !app.commit_edit(0, 0, false, false) {
            return;
        }
        let sheet = app
            .session
            .active()
            .filter(|doc| doc.uid == doc_id)
            .and_then(|doc| doc.wb.sheets.iter().position(|sheet| sheet.uid.get() == sheet_id && sheet.visibility == Visibility::Visible));
        if let Some(sheet) = sheet {
            if let Err(error) = app.run("sheet.activate", json!({"sheet": sheet})) {
                app.message = Some((lang.tr("Go To").into(), crate::clean_error(&error)));
            } else {
                *confirm = true;
            }
        }
        return;
    }
    ui.label(lang.tr("Named ranges and recent references"));
    let mut refocus = false;
    egui::ScrollArea::vertical().id_salt("go-to-references").max_height(160.0).auto_shrink([false, true]).show_rows(
        ui,
        row_height,
        entries.len(),
        |ui, rows| {
            for n in entries.get(rows).unwrap_or_default() {
                let resp = ui.selectable_label(current == *n, n);
                if resp.clicked() || resp.double_clicked() {
                    d.values.insert("reference".into(), json!(n));
                    refocus = true;
                }
                if resp.double_clicked() {
                    *confirm = true;
                }
            }
        },
    );
    let mut r = d.values.get("reference").and_then(Json::as_str).unwrap_or("").to_string();
    ui.horizontal(|ui| {
        let label = ui.label(lang.tr("Reference:"));
        let response = ui.text_edit_singleline(&mut r).labelled_by(label.id);
        if refocus || !d.focus_initialized {
            d.focus_initialized = response.has_focus();
            response.request_focus();
        }
    });
    d.values.insert("reference".into(), json!(r.clone()));
    if ui.button("Special…").clicked() {
        app.open_dialog("goToSpecial", json!({}));
        return;
    }
    let mut open = true;
    ok_cancel_with_button_priority(ui, confirm, &mut open);
    if *confirm {
        app.run_or_alert("edit.goTo", json!({"reference": r, "record": true}));
        app.grid.ensure_visible = true;
    }
    if !open {
        *confirm = true;
    }
}
