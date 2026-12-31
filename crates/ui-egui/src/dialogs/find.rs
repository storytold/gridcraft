use crate::controls::EditorUi as _;
use egui::Modifiers;
use gridcraft_engine::model::Visibility;

use super::show::ok_cancel_with_button_priority;
use super::{Dialog, Json, Key, SheetApp, json};

type RegexFeedback = (String, bool, bool, Option<String>);

/// Revalidate only when the pattern or its options change.
fn regex_feedback(cache: &mut Option<RegexFeedback>, what: &str, case: bool, whole: bool) -> Option<String> {
    if cache.as_ref().is_none_or(|(pattern, c, w, _)| pattern != what || *c != case || *w != whole) {
        let error = if what.is_empty() { None } else { gridcraft_engine::cmd::edit::validate_find_regex(what, case, whole).err() };
        *cache = Some((what.into(), case, whole, error));
    }
    cache.as_ref().and_then(|(_, _, _, error)| error.clone())
}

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
            if ui.choice(d.tab == tab, tab).clicked() {
                d.tab = tab.into();
            }
        }
    });
    let mut what = d.values.get("what").and_then(Json::as_str).unwrap_or("").to_string();
    let mut with = d.values.get("with").and_then(Json::as_str).unwrap_or("").to_string();
    ui.horizontal(|ui| {
        let label = ui.caption("Find what:");
        let r = ui.add(egui::TextEdit::singleline(&mut what).desired_width(260.0)).labelled_by(label.id);
        // Like Excel, the cursor starts in "Find what" - asked for once, so clicking another field still works.
        if !d.values.contains_key("focused") {
            r.request_focus();
            d.values.insert("focused".into(), json!(true));
        }
    });
    if d.tab == "Replace" {
        ui.horizontal(|ui| {
            let label = ui.caption("Replace with:");
            ui.add(crate::controls::Input::new(&mut with).desired_width(244.0)).labelled_by(label.id);
        });
    }
    let mut case = d.values.get("matchCase").and_then(Json::as_bool).unwrap_or(false);
    let mut whole = d.values.get("wholeCell").and_then(Json::as_bool).unwrap_or(false);
    let mut wb = d.values.get("within").and_then(Json::as_str) == Some("workbook");
    let mut regex = d.values.get("regex").and_then(Json::as_bool).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.check(&mut case, "Match case");
        ui.check(&mut whole, "Match entire cell contents");
        ui.check(&mut wb, "Within workbook");
    });
    ui.checkbox(&mut regex, app.ui.language.tr("Use regular expression"));
    let mut invalid_regex = false;
    if regex {
        let id = ui.scope_id().with("find-regex-feedback");
        let mut cache = ui.ctx().data(|data| data.get_temp::<Option<RegexFeedback>>(id)).unwrap_or_default();
        let error = regex_feedback(&mut cache, &what, case, whole);
        ui.ctx().data_mut(|data| data.insert_temp(id, cache));
        if let Some(error) = error {
            invalid_regex = true;
            // Text labels expose the error to assistive technology without relying on color.
            let detail = error.strip_prefix("Invalid regular expression: ").unwrap_or(&error);
            ui.label(format!("{}: {detail}", app.ui.language.tr("Invalid regular expression")));
        }
    }
    d.values.insert("what".into(), json!(what));
    d.values.insert("with".into(), json!(with));
    d.values.insert("matchCase".into(), json!(case));
    d.values.insert("wholeCell".into(), json!(whole));
    d.values.insert("regex".into(), json!(regex));
    d.values.insert("within".into(), json!(if wb { "workbook" } else { "sheet" }));
    // Do not reach action handlers that can commit a pending cell edit.
    if invalid_regex {
        return;
    }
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
    let base = json!({"what": what, "matchCase": case, "wholeCell": whole, "regex": regex, "within": within});
    ui.horizontal(|ui| {
        if d.tab == "Replace" {
            if ui.action("Replace All").clicked() {
                let mut p = base.clone();
                p["with"] = json!(with);
                p["all"] = json!(true);
                match app.run("edit.replace", p) {
                    Ok(r) => app.toast = Some((format!("All done. We made {} replacements.", r["replaced"]), crate::now_ms())),
                    Err(e) => app.message = Some(("Find and Replace".into(), crate::clean_error(&e))),
                }
            }
            if ui.action("Replace").clicked() {
                let mut p = base.clone();
                p["with"] = json!(with);
                p["all"] = json!(false);
                let _ = app.run("edit.replace", p);
                let _ = app.run("edit.find", base.clone());
            }
        }
        if ui.action("Find All").clicked() {
            let mut p = base.clone();
            p["all"] = json!(true);
            d.result = app.run("edit.find", p).ok();
        }
        if ui.action("Find Next").clicked() || (!crate::controls::any_popup_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Enter))) {
            if let Err(e) = app.run("edit.find", base.clone()) {
                app.message = Some(("Find and Replace".into(), crate::clean_error(&e)));
            }
            app.grid.ensure_visible = true;
        }
    });
    if let Some(r) = &d.result
        && let Some(list) = r["results"].as_array()
    {
        ui.rule();
        ui.caption(format!("{} cell(s) found", list.len()));
        let row_height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y);
        let row_step = row_height + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().id_salt("find-all-results").max_height(180.0).show_rows(ui, row_height, list.len(), |ui, rows| {
            let row_width = ui.available_width();
            for (index, item) in rows.clone().zip(list.get(rows).unwrap_or_default()) {
                let sheet = item["sheet"].as_str().unwrap_or("");
                let cell = item["cell"].as_str().unwrap_or("");
                let raw_value = item["value"].as_str().unwrap_or("");
                let preview = single_line_value(raw_value);
                let label = format!("{sheet}  {cell}  {preview}");
                let mut row = crate::controls::Action::new(label).frame(false).truncate().min_size(egui::vec2(row_width, row_height));
                if !raw_value.is_empty() {
                    row = row.tooltip(raw_value);
                }
                let response = ui.push_id(index, |ui| ui.add(row)).inner;
                if response.gained_focus() {
                    // Reveal one neighbor above and below so virtualized `show_rows` draws the
                    // next/previous row before the next Tab or Shift+Tab press.
                    ui.scroll_to_rect(response.rect.expand2(egui::vec2(0.0, row_step)), None);
                }
                if response.clicked() {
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

/// Collapses line breaks into single spaces so virtualized Find All rows stay one line tall.
fn single_line_value(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.contains(['\n', '\r']) {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut out = String::with_capacity(value.len());
    let mut prev_break = false;
    for ch in value.chars() {
        if matches!(ch, '\n' | '\r') {
            if !prev_break {
                out.push(' ');
                prev_break = true;
            }
        } else {
            out.push(ch);
            prev_break = false;
        }
    }
    std::borrow::Cow::Owned(out)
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
    ui.caption(app.ui.language.tr("Visible sheets"));
    let row_step = row_height + ui.spacing().item_spacing.y;
    let mut target = None;
    egui::ScrollArea::vertical().id_salt("go-to-sheets").max_height(100.0).show_rows(ui, row_height, sheets.len(), |ui, rows| {
        for sheet in sheets.get(rows).unwrap_or_default() {
            let id = (doc.uid, sheet.uid.get());
            let scope = egui::UiBuilder::new().scope_id(ui.scope_id().with(id));
            let resp = ui.scope_builder(scope, |ui| ui.action(&sheet.name)).inner;
            if resp.gained_focus() {
                ui.scroll_to_rect(resp.rect.expand2(egui::vec2(0.0, row_step)), None);
            }
            if resp.clicked() {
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
    let row_height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y);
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
    let list_label = lang.tr("Named ranges and recent references");
    ui.caption(list_label);
    let prev_ref_id = ui.make_persistent_id("go-to-prev-reference");
    let prev_ref = if d.focus_initialized { ui.data(|data| data.get_temp::<String>(prev_ref_id)) } else { None };
    let mut focus_reference = false;
    if !entries.is_empty() {
        use craft_behavior::{Selection, keyed};
        use craft_ui::contract::{Bind, Props as _, SelectMode, ShowCollection as _, Sizing};
        use craft_ui::list::{List, ListRow};

        let current_idx = entries.iter().position(|n| *n == current);
        let mut reveal = None;
        if prev_ref.as_deref() != Some(current.as_str())
            && let Some(i) = current_idx
        {
            d.list_index = i;
            reveal = Some(i);
        }
        let mut selected = current_idx.map_or_else(Selection::default, Selection::single);
        let mut lead = Some(d.list_index.min(entries.len() - 1));
        let rows: Vec<usize> = (0..entries.len()).collect();
        let source = keyed(&rows, |&i| i);
        let out = ui
            .push_id("go-to-references-list", |ui| {
                let mut list = List::new(list_label)
                    .id(ui.make_persistent_id("go-to-references"))
                    .listbox()
                    .select(SelectMode::Single)
                    .primary_picks(true)
                    .sizing(Sizing::FillWidth)
                    .max_rows(7)
                    .selection(Bind::bound(&mut selected))
                    .keyboard_lead(Bind::bound(&mut lead));
                if let Some(i) = reveal {
                    list = list.reveal(i);
                }
                list.show_items(ui, &source, &mut |&i, _| ListRow::new(entries[i].clone()).option())
            })
            .inner;
        let list = crate::controls::resolve_dialog_list(ui.ctx(), &selected, out, true);
        if let Some(i) = list.keyboard_lead {
            d.list_index = i;
        }
        if let Some(i) = list.chosen {
            d.list_index = i;
            d.values.insert("reference".into(), json!(entries[i]));
        }
        if list.confirm {
            *confirm = true;
        }
        focus_reference = list.completed_primary_click && !*confirm;
    }
    let mut r = d.values.get("reference").and_then(Json::as_str).unwrap_or("").to_string();
    ui.data_mut(|data| data.insert_temp(prev_ref_id, r.clone()));
    let mut reference_edited = false;
    ui.horizontal(|ui| {
        let label = ui.caption(lang.tr("Reference:"));
        let response = ui.add(egui::TextEdit::singleline(&mut r).id_salt("go-to-reference")).labelled_by(label.id);
        reference_edited = response.changed();
        if focus_reference {
            let mut state = egui::text_edit::TextEditState::load(&response.ctx, response.id).unwrap_or_default();
            let end = egui::text::CCursor::new(r.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(&response.ctx, response.id);
            response.request_focus();
        } else if !d.focus_initialized {
            d.focus_initialized = response.has_focus();
            response.request_focus();
        }
    });
    if reference_edited && let Some(i) = entries.iter().position(|n| *n == r) {
        d.list_index = i;
    }
    d.values.insert("reference".into(), json!(r.clone()));
    if ui.action("Special…").clicked() {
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

#[cfg(test)]
mod regex_tests {
    use super::regex_feedback;

    #[test]
    fn regex_feedback_tracks_invalid_and_corrected_patterns() {
        let mut cache = None;
        assert!(regex_feedback(&mut cache, "[", false, false).is_some());
        assert!(regex_feedback(&mut cache, "[", false, false).is_some());
        assert!(regex_feedback(&mut cache, "(word)", false, true).is_none());
        assert!(regex_feedback(&mut cache, "", false, true).is_none());
    }
}
