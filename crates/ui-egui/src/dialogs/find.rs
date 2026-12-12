use egui::Modifiers;

use super::show::ok_cancel;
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
    ui.horizontal(|ui| {
        let label = ui.label("Find what:");
        let r = ui.add(egui::TextEdit::singleline(&mut what).desired_width(260.0)).labelled_by(label.id);
        // Like Excel, the cursor starts in "Find what" - asked for once, so clicking another field still works.
        if !d.values.contains_key("focused") {
            r.request_focus();
            d.values.insert("focused".into(), json!(true));
        }
    });
    if d.tab == "Replace" {
        ui.horizontal(|ui| {
            let label = ui.label("Replace with:");
            ui.add(egui::TextEdit::singleline(&mut with).desired_width(244.0)).labelled_by(label.id);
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
                if app.run("edit.find", base.clone()).is_ok() && within != "selection" {
                    clear_picked(d);
                }
            }
        }
        if ui.button("Find All").clicked() {
            let mut p = base.clone();
            p["all"] = json!(true);
            d.result = app.run("edit.find", p).ok();
            clear_picked(d);
        }
        // Enter on a focused result goes to that result (the row's own activation), not to the next hit.
        let on_result = d.values.get("resultFocused").and_then(Json::as_bool).unwrap_or(false);
        if ui.button("Find Next").clicked() || (!on_result && ui.input(|i| i.key_pressed(Key::Enter))) {
            match app.run("edit.find", base.clone()) {
                // Outside a selected range the selection moves to one cell: no listed result stays selected.
                Ok(_) if within != "selection" => clear_picked(d),
                Ok(_) => {}
                Err(e) => app.message = Some(("Find and Replace".into(), crate::clean_error(&e))),
            }
            app.grid.ensure_visible = true;
        }
    });
    let list = d.result.as_ref().and_then(|r| r["results"].as_array()).cloned();
    if let Some(list) = list {
        ui.separator();
        ui.label(format!("{} cell(s) found", list.len()));
        let picked: Vec<usize> = d
            .values
            .get("picked")
            .and_then(Json::as_array)
            .map(|a| a.iter().filter_map(Json::as_u64).map(|n| n as usize).collect())
            .unwrap_or_default();
        let anchor = d.values.get("anchor").and_then(Json::as_u64).map(|n| n as usize);
        // Built once, so a frame with every result selected checks each row in constant time.
        let picked_set: std::collections::HashSet<usize> = picked.iter().copied().collect();
        // A selection belongs to one sheet: only the results on the sheet of the row acted on.
        let on_sheet_of = |i: usize| {
            let list = &list;
            move |j: &usize| list.get(*j).map(|r| &r["sheet"]) == list.get(i).map(|r| &r["sheet"])
        };
        // The rows to select, the row acted on, and whether that row becomes the Shift+click anchor.
        let mut pick: Option<(Vec<usize>, usize, bool)> = None;
        let mut any_focused = false;
        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for (i, item) in list.iter().enumerate() {
                let label = format!(
                    "{}  {}  {}",
                    item["sheet"].as_str().unwrap_or(""),
                    item["cell"].as_str().unwrap_or(""),
                    item["value"].as_str().unwrap_or("")
                );
                let resp = ui.selectable_label(picked_set.contains(&i), label);
                any_focused |= resp.has_focus();
                // Ctrl+A (Cmd+A) in the list selects every result on the focused result's sheet, as in Excel.
                if resp.has_focus() && ui.input_mut(|inp| inp.consume_key(Modifiers::COMMAND, Key::A)) {
                    pick = Some(((0..list.len()).filter(on_sheet_of(i)).collect(), i, false));
                }
                if resp.clicked() {
                    // Focus stays in the list, so Ctrl+A and the keyboard work after a click.
                    resp.request_focus();
                    let m = ui.input(|inp| inp.modifiers);
                    let rows = if m.shift {
                        // Shift+click: the run from the row clicked last.
                        let a = anchor.unwrap_or(i);
                        (a.min(i)..=a.max(i)).filter(on_sheet_of(i)).collect()
                    } else if m.command {
                        // Ctrl+click (Cmd+click) adds the row, or takes it out. The last selected
                        // row stays: a sheet always has a selected cell, and the list shows it.
                        let mut v: Vec<usize> = picked.iter().copied().filter(on_sheet_of(i)).filter(|&j| j != i).collect();
                        if !picked_set.contains(&i) || v.is_empty() {
                            v.push(i);
                        }
                        v
                    } else {
                        vec![i]
                    };
                    pick = Some((rows, i, !m.shift));
                }
            }
        });
        d.values.insert("resultFocused".into(), json!(any_focused));
        if let Some((rows, focus, set_anchor)) = pick {
            // The list shows only what the grid selected: a refused selection (a protected sheet
            // that doesn't allow selecting the cell) keeps the old rows and says why.
            match select_results(app, &list, &rows, focus) {
                Ok(()) => {
                    d.values.insert("picked".into(), json!(rows));
                    if set_anchor {
                        d.values.insert("anchor".into(), json!(focus));
                    }
                }
                Err(e) => app.message = Some(("Find and Replace".into(), crate::clean_error(&e))),
            }
        }
        // A live region, so a screen reader hears how many cells Ctrl+A or a Shift+click selected.
        let n = d.values.get("picked").and_then(Json::as_array).map_or(0, Vec::len);
        if n > 0 {
            let status = ui.label(app.ui.language.tr_fill("{count} cell(s) selected", &[("count", &n.to_string())]));
            ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }
}

/// Forgets which Find All results are selected, after the grid selection moved elsewhere.
fn clear_picked(d: &mut Dialog) {
    d.values.remove("picked");
    d.values.remove("anchor");
}

/// Selects the cells of the Find All results `rows`, all on one sheet, through `selection.set`,
/// with the active cell on result `focus` when it is one of them.
fn select_results(app: &mut SheetApp, list: &[Json], rows: &[usize], focus: usize) -> Result<(), String> {
    let cells: Vec<&str> = rows.iter().filter_map(|&j| list.get(j)?["cell"].as_str()).collect();
    let Some(&last) = cells.last() else { return Err("No cells to select.".into()) };
    let active = if rows.contains(&focus) { list.get(focus).and_then(|r| r["cell"].as_str()).unwrap_or(last) } else { last };
    let before = app.session.active().map(|doc| doc.wb.active_sheet());
    if let Some(s) = list.get(focus).and_then(|r| r["sheet"].as_str()) {
        app.run("sheet.activate", json!({"sheet": s}))?;
    }
    if let Err(e) = app.run("selection.set", json!({"range": cells.join(","), "active": active})) {
        // A refused selection leaves the grid where it was, on the sheet the list's rows are on.
        if let Some(i) = before {
            let _ = app.run("sheet.activate", json!({"sheet": i}));
        }
        return Err(e);
    }
    app.grid.ensure_visible = true;
    Ok(())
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

/// Draws a virtualized name/reference list and editable reference field, links to Go To Special, and confirms with `edit.goTo`.
pub(super) fn go_to(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool) {
    let lang = app.ui.language;
    let entries: Vec<String> =
        d.result.as_ref().and_then(Json::as_array).map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect()).unwrap_or_default();
    let current = d.values.get("reference").and_then(Json::as_str).unwrap_or("").to_string();
    // A workbook can hold thousands of names: only the rows in view are laid out.
    let row_height = ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
    egui::ScrollArea::vertical().max_height(160.0).auto_shrink([false, true]).show_rows(ui, row_height, entries.len(), |ui, rows| {
        for n in entries.get(rows).unwrap_or_default() {
            let resp = ui.selectable_label(current == *n, n);
            if resp.clicked() || resp.double_clicked() {
                d.values.insert("reference".into(), json!(n));
            }
            if resp.double_clicked() {
                *confirm = true;
            }
        }
    });
    let mut r = d.values.get("reference").and_then(Json::as_str).unwrap_or("").to_string();
    ui.horizontal(|ui| {
        let label = ui.label(lang.tr("Reference:"));
        ui.text_edit_singleline(&mut r).labelled_by(label.id).request_focus();
    });
    d.values.insert("reference".into(), json!(r.clone()));
    if ui.button("Special…").clicked() {
        app.open_dialog("goToSpecial", json!({}));
        return;
    }
    let mut open = true;
    ok_cancel(ui, confirm, &mut open);
    if *confirm {
        app.run_or_alert("edit.goTo", json!({"reference": r, "record": true}));
        app.grid.ensure_visible = true;
    }
    if !open {
        *confirm = true;
    }
}
