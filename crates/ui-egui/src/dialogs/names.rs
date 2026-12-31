use super::show::ok_cancel;
use super::{Dialog, Field, Json, Key, SheetApp, json};
use crate::controls::EditorUi as _;
use gridcraft_engine::core::{CellRef, Value};

pub(super) fn open_create_from_selection(app: &SheetApp) -> Option<Dialog> {
    let doc = app.session.active()?;
    let range = doc.selection.ranges.first().copied()?;
    let sheet = doc.wb.active()?;
    let value = |row, col| sheet.value(CellRef::new(row, col));
    // Prefer left labels when the first two rows start with text and the
    // first row's right-hand cell is data. Ambiguous layouts default to Top.
    let left = range.width() == 2
        && range.height() > 1
        && matches!(value(range.start.row, range.start.col), Value::Text(t) if !t.trim().is_empty())
        && matches!(value(range.start.row + 1, range.start.col), Value::Text(t) if !t.trim().is_empty())
        && !matches!(value(range.start.row, range.end.col), Value::Empty | Value::Text(_));
    let mut dialog = Dialog::form(
        "createFromSelection",
        "Create from Selection",
        "formulas.createFromSelection",
        vec![
            Field::Check { key: "top", label: "Top row" },
            Field::Check { key: "left", label: "Left column" },
            Field::Check { key: "bottom", label: "Bottom row" },
            Field::Check { key: "right", label: "Right column" },
        ],
        json!({"range": range.a1(), "top": !left, "left": left, "bottom": false, "right": false}),
    );
    dialog.name_selection_target = app.sheet_key();
    Some(dialog)
}

pub(super) fn name_manager(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let list = app.session.run("formulas.nameManager", json!({})).unwrap_or(Json::Null);
    let names = list.as_array().cloned().unwrap_or_default();
    let selected = names.get(d.list_index).cloned();
    let field = |n: &Json, k: &str| n.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    ui.horizontal(|ui| {
        if ui.action("New…").clicked() {
            app.open_dialog("defineName", json!({}));
        }
        if ui.add_enabled(selected.is_some(), crate::controls::Action::new("Edit…")).clicked()
            && let Some(n) = &selected
        {
            app.open_dialog(
                "defineName",
                json!({
                    "name": field(n, "name"), "scope": field(n, "scope"), "comment": field(n, "comment"),
                    "refersTo": field(n, "refersTo"), "oldName": field(n, "name"), "oldScope": field(n, "scope"),
                }),
            );
        }
        if ui.add_enabled(selected.is_some(), crate::controls::Action::new("Delete")).clicked()
            && let Some(n) = &selected
        {
            app.run_or_alert("formulas.deleteName", json!({"name": field(n, "name"), "scope": field(n, "scope")}));
        }
    });
    ui.add_space(4.0);
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        egui::Grid::new("names").striped(true).num_columns(4).show(ui, |ui| {
            ui.caption(egui::RichText::new("Name").strong());
            ui.caption(egui::RichText::new("Value").strong());
            ui.caption(egui::RichText::new("Refers To").strong());
            ui.caption(egui::RichText::new("Scope").strong());
            ui.end_row();
            if names.is_empty() {
                ui.caption(egui::RichText::new("No names defined").italics());
                ui.end_row();
            }
            for (i, n) in names.iter().enumerate() {
                if ui.choice(i == d.list_index, field(n, "name")).clicked() {
                    d.list_index = i;
                }
                ui.add(
                    egui::Label::new(n.get("value").map(|v| v.to_string()).unwrap_or_default().chars().take(30).collect::<String>()).selectable(true),
                );
                ui.add(egui::Label::new(field(n, "refersTo")).selectable(true));
                ui.caption(field(n, "scope"));
                ui.end_row();
            }
        });
    });
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.action(" Close ").clicked() {
            *open = false;
        }
    });
}

/// The names Paste Names offers in the active workbook.
pub(super) fn pasteable_names(app: &SheetApp) -> Vec<String> {
    app.session
        .active()
        .map(|doc| gridcraft_engine::cmd::formulas::pasteable_names(&doc.wb).into_iter().map(|(n, _)| n).collect())
        .unwrap_or_default()
}

/// Puts a defined name into the formula being edited, at the caret. Without an edit under way it
/// starts one in the active cell with `=` and the name.
pub(crate) fn insert_name(app: &mut SheetApp, name: &str) {
    match app.editor.as_mut() {
        Some(ed) => ed.insert_at_caret(name),
        None => app.begin_edit(Some(format!("={name}")), false),
    }
}

/// Paste Name (F3, Formulas › Use in Formula › Paste Names…): OK, or a double-click, inserts the
/// selected name (`formulas.pasteName` with `name`); Paste List writes every name and what it
/// refers to from the active cell.
pub(super) fn paste_name(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    use craft_behavior::{Selection, keyed};
    use craft_ui::contract::{Bind, CollectionEvent, LeadSource, Props as _, SelectMode, ShowCollection as _, Sizing};
    use craft_ui::list::{List, ListRow};
    use craft_ui::runtime::keys;

    let rows: Vec<_> = d.result.as_ref().and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).enumerate().collect();
    let label = app.ui.language.tr("Paste name");
    ui.caption(label);
    if rows.is_empty() {
        ui.caption(egui::RichText::new(app.ui.language.tr("No names defined")).italics());
    } else {
        let list_id = ui.make_persistent_id("paste_names");
        // Only a button in this dialog needs to lend its arrows to the list.
        let focused = craft_ui::runtime::focus::focused_rec(ui.ctx()).map(|rec| rec.stop.id);
        let button = focused.filter(|&id| ui.ctx().read_response(id).is_some_and(|r| r.layer_id == ui.layer_id()));
        let arrow = |key, craft_key| {
            if focused == Some(list_id) || app.message.is_some() {
                return false;
            }
            if let Some(id) = button {
                let chord = craft_keymap::Chord::plain(craft_key);
                keys::claim(ui.ctx(), id, chord);
                if keys::take_claimed(ui.ctx(), id, chord) {
                    return true;
                }
            }
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
        };
        let before = d.list_index;
        let last = rows.len() - 1;
        // The control channel can also set the selected name.
        let mut index =
            d.values.get("name").and_then(Json::as_str).and_then(|n| rows.iter().position(|&(_, name)| name == n)).unwrap_or(before.min(last));
        if arrow(Key::ArrowDown, craft_keymap::Key::Down) {
            index = (index + 1).min(last);
        }
        if arrow(Key::ArrowUp, craft_keymap::Key::Up) {
            index = index.saturating_sub(1);
        }
        let mut selected = Selection::single(index);
        let mut lead = Some(index);
        let mut list = List::new(label)
            .id(list_id)
            .listbox()
            .select(SelectMode::Single)
            .primary_picks(true)
            .sizing(Sizing::FillWidth)
            .max_rows(10)
            .selection(Bind::bound(&mut selected))
            .keyboard_lead(Bind::bound(&mut lead));
        if index != before {
            list = list.reveal(index);
        }
        let source = keyed(&rows, |&(i, _)| i);
        let out = ui.push_id("paste-names-list", |ui| list.show_items(ui, &source, &mut |i, _| ListRow::new(rows[*i].1.to_owned()).option())).inner;
        d.list_index = selected.lead.unwrap_or(index);
        for event in out.events {
            match event {
                CollectionEvent::LeadMoved { key, by: LeadSource::Keys } | CollectionEvent::Picked { key, .. } => d.list_index = key,
                CollectionEvent::Activate(i) => {
                    d.list_index = i;
                    *confirm = true;
                }
                _ => {}
            }
        }
        d.values.insert("name".into(), json!(rows[d.list_index].1));
    }
    ui.add_space(4.0);
    // Paste List is disabled while a cell is being edited.
    if ui.add_enabled(!rows.is_empty() && app.editor.is_none(), crate::controls::Action::new(app.ui.language.tr("Paste List"))).clicked() {
        app.run_or_alert("formulas.pasteName", json!({"list": true}));
        *open = false;
        return;
    }
    ok_cancel(ui, confirm, open);
}
