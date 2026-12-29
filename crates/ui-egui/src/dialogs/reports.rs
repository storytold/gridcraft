//! Dialogs for ribbon controls whose command only reports data, asks for its input, or drives the
//! window list (#1797): Add-ins, Queries & Connections, Thesaurus, Custom Views and PivotChart.
//! Each shows what its command returned instead of throwing it away.

use super::show::ok_cancel;
use super::{Dialog, Json, Key, SheetApp, json};
use crate::theme;

/// The word the Thesaurus looks up: the active cell's text, as Excel looks up the selected text.
pub(super) fn selected_word(app: &SheetApp) -> String {
    app.session.active().and_then(|d| d.wb.active().map(|sh| sh.value(d.selection.active).display())).unwrap_or_default()
}

pub(super) fn thesaurus_result(app: &mut SheetApp, word: &str) -> Json {
    app.session.run("review.thesaurus", json!({"word": word})).unwrap_or_else(|e| json!({"error": e}))
}

/// A result row's name: its `name` or `title`, or the value itself for a plain string.
fn row_label(row: &Json) -> String {
    for key in ["name", "title"] {
        if let Some(text) = row.get(key).and_then(Json::as_str) {
            return text.to_string();
        }
    }
    detail(row)
}

fn detail(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Draws a query result the way Excel's lists do: a line per row (its name), the row's other
/// fields as a smaller second line, and "(None)" when the list is empty.
pub(super) fn result_rows(app: &SheetApp, ui: &mut egui::Ui, result: Option<&Json>) {
    let r = result.cloned().unwrap_or(Json::Null);
    if let Some(e) = r.get("error").and_then(Json::as_str) {
        ui.label(app.ui.language.tr_error(e));
        return;
    }
    let rows = match r {
        Json::Array(a) => a,
        Json::Null => vec![],
        other => vec![other],
    };
    if rows.is_empty() {
        ui.label(egui::RichText::new(app.ui.language.tr("(None)")).italics());
        return;
    }
    let dim = theme::Tokens::get(ui.ctx()).text_dim;
    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
        for row in &rows {
            ui.label(row_label(row));
            let rest: Vec<String> = row
                .as_object()
                .map(|m| m.iter().filter(|(k, _)| !matches!(k.as_str(), "name" | "title")).map(|(k, v)| format!("{k}: {}", detail(v))).collect())
                .unwrap_or_default();
            if !rest.is_empty() {
                ui.label(egui::RichText::new(rest.join(" · ")).small().color(dim));
            }
        }
    });
}

/// Home › Add-ins: GridCraft has none, and says where its extensions live instead.
pub(super) fn add_ins(app: &SheetApp, ui: &mut egui::Ui, d: &Dialog) {
    let r = d.result.clone().unwrap_or(Json::Null);
    if let Some(e) = r.get("error").and_then(Json::as_str) {
        ui.label(app.ui.language.tr_error(e));
        return;
    }
    let list = r.get("addIns").and_then(Json::as_array).cloned().unwrap_or_default();
    if list.is_empty() {
        ui.label(app.ui.language.tr("No add-ins are installed."));
    } else {
        for item in &list {
            ui.label(row_label(item));
        }
    }
    if let Some(hint) = r.get("hint").and_then(Json::as_str) {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(app.ui.language.tr(hint)).small());
    }
}

/// Review › Thesaurus: look a word up and list the related words the dictionary knows.
pub(super) fn thesaurus(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let lang = app.ui.language;
    let mut word = d.values.get("word").and_then(Json::as_str).unwrap_or("").to_string();
    let label = ui.label(lang.tr("Insert word or phrase:"));
    let field = ui.add(egui::TextEdit::singleline(&mut word).desired_width(300.0));
    // The visible label names the field for assistive technology.
    let field = field.labelled_by(label.id);
    d.values.insert("word".into(), json!(word));
    let mut look_up = ui.button(lang.tr("Look Up")).clicked();
    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        look_up = true;
    }
    if look_up {
        d.result = Some(thesaurus_result(app, d.values.get("word").and_then(Json::as_str).unwrap_or("").trim()));
    }
    ui.separator();
    let r = d.result.clone().unwrap_or(Json::Null);
    if let Some(e) = r.get("error").and_then(Json::as_str) {
        ui.label(app.ui.language.tr_error(e));
    } else {
        let words: Vec<String> = r.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if words.is_empty() {
            ui.label(egui::RichText::new(lang.tr("No related words found.")).italics());
        } else {
            ui.label(egui::RichText::new(lang.tr("Related words")).strong());
            egui::ScrollArea::vertical().max_height(200.0).id_salt("thesaurus_words").show(ui, |ui| {
                for w in &words {
                    ui.label(w);
                }
            });
        }
    }
    if ui.button(lang.tr("Close")).clicked() {
        *open = false;
    }
}

/// View › Custom Views: the saved views, with Show and Delete, and the current view saved under
/// a name — Excel's Custom Views dialog.
pub(super) fn custom_views(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let r = d.result.clone().unwrap_or(Json::Null);
    if let Some(e) = r.get("error").and_then(Json::as_str) {
        ui.label(app.ui.language.tr_error(e));
        return;
    }
    let names: Vec<String> = r.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let lang = app.ui.language;
    ui.label(egui::RichText::new(lang.tr("Views")).strong());
    egui::ScrollArea::vertical().max_height(180.0).id_salt("custom_views").show(ui, |ui| {
        for (i, name) in names.iter().enumerate() {
            if ui.selectable_label(d.list_index == i, name).clicked() {
                d.list_index = i;
            }
        }
        if names.is_empty() {
            ui.label(egui::RichText::new(lang.tr("(No views saved)")).italics());
        }
    });
    let picked = names.get(d.list_index).cloned();
    let mut refresh = false;
    ui.horizontal(|ui| {
        if ui.add_enabled(picked.is_some(), egui::Button::new(lang.tr("Show"))).clicked()
            && let Some(name) = &picked
        {
            app.run_or_alert("view.customViews", json!({"show": name}));
            *open = false;
        }
        if ui.add_enabled(picked.is_some(), egui::Button::new(lang.tr("Delete"))).clicked()
            && let Some(name) = &picked
        {
            if let Err(e) = app.session.run("view.customViews", json!({"delete": name})) {
                app.message = Some((d.title.clone(), crate::clean_error(&e)));
            }
            d.list_index = 0;
            refresh = true;
        }
    });
    ui.separator();
    let label = ui.label(lang.tr("Add the current view:"));
    let mut name = d.values.get("name").and_then(Json::as_str).unwrap_or("").to_string();
    let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(240.0)).labelled_by(label.id);
    if field.changed() {
        d.values.insert("name".into(), json!(name));
    }
    let blank = d.values.get("name").and_then(Json::as_str).is_none_or(|n| n.trim().is_empty());
    if ui.add_enabled(!blank, egui::Button::new(lang.tr("Add"))).clicked() {
        let typed = d.values.get("name").and_then(Json::as_str).unwrap_or("").trim().to_string();
        if let Err(e) = app.session.run("view.customViews", json!({"save": typed})) {
            app.message = Some((d.title.clone(), crate::clean_error(&e)));
        }
        d.values.insert("name".into(), json!(""));
        refresh = true;
    }
    if refresh {
        d.result = Some(app.session.run("view.customViews", json!({})).unwrap_or_else(|e| json!({"error": e})));
        // The refreshed list can reorder or grow (a new view may sort before the selected one), so
        // select the row by name; Show keeps targeting the view that was selected.
        let after: Vec<String> = d.result.as_ref().and_then(Json::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        d.list_index = picked.as_ref().and_then(|name| after.iter().position(|n| n == name)).unwrap_or(0);
    }
}

/// Insert › PivotChart without a PivotTable at the active cell: pick the report to chart, as
/// Excel's Create PivotChart asks. With no PivotTable in the workbook it says so instead of
/// failing when the chart is asked for.
pub(super) fn pivot_chart(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let r = d.result.clone().unwrap_or(Json::Null);
    if let Some(e) = r.get("error").and_then(Json::as_str) {
        ui.label(app.ui.language.tr_error(e));
        return;
    }
    let pivots = r.as_array().cloned().unwrap_or_default();
    let lang = app.ui.language;
    if pivots.is_empty() {
        ui.label(lang.tr("This workbook has no PivotTable to chart."));
        ui.label(egui::RichText::new(lang.tr("Insert › PivotTable builds one from the selected data; PivotChart then charts that report.")).small());
        if ui.button(lang.tr("Close")).clicked() {
            *open = false;
        }
        return;
    }
    ui.label(lang.tr("PivotTable:"));
    // The report at the active cell is preselected; otherwise the first one, so OK always targets
    // one. The selection is submitted as the row's `id`: the engine reads a string `pivot` as a
    // name or a cell, so a report named `A1` would be taken for a cell reference. A control that
    // explicitly cleared the selection (`pivot: null`) stays cleared until a radio is picked, and
    // a field holding another value (an unknown id) is left for confirmation to reject instead of
    // being replaced by a report the caller did not choose.
    let stored = d.values.get("pivot").cloned();
    let mut picked = match &stored {
        None => pivots.first().and_then(|p| p.get("id").cloned()),
        Some(v) if v.is_null() => None,
        Some(v) => pivots
            .iter()
            .find(|p| v.as_str().is_some_and(|name| p.get("name").and_then(Json::as_str) == Some(name)) || p.get("id").is_some_and(|id| id == v))
            .and_then(|p| p.get("id").cloned()),
    };
    egui::ScrollArea::vertical().max_height(220.0).id_salt("pivot_chart_reports").show(ui, |ui| {
        for p in &pivots {
            let name = p.get("name").and_then(Json::as_str).unwrap_or("");
            let sheet = p.get("sheet").and_then(Json::as_str).unwrap_or("");
            let anchor = p.get("anchor").and_then(Json::as_str).unwrap_or("");
            if ui.radio(picked.as_ref() == p.get("id"), format!("{name} ({sheet}!{anchor})")).clicked() {
                picked = p.get("id").cloned();
            }
        }
    });
    if let Some(id) = picked {
        d.values.insert("pivot".into(), id);
    }
    ui.horizontal(|ui| {
        let label = ui.label(lang.tr("Chart type:"));
        let mut kind = d.values.get("type").and_then(Json::as_str).unwrap_or("column").to_string();
        egui::ComboBox::from_id_salt("pivot_chart_type")
            .selected_text(kind.clone())
            .width(140.0)
            .show_ui(ui, |ui| {
                for k in ["column", "bar", "line", "pie", "area", "scatter"] {
                    if ui.selectable_label(kind == k, k).clicked() {
                        kind = k.to_string();
                    }
                }
            })
            .response
            .labelled_by(label.id);
        d.values.insert("type".into(), json!(kind));
    });
    ok_cancel(ui, confirm, open);
}

/// Insert › Recommended PivotTables: the suggestions the engine found for the selected data, picked
/// by index. OK applies the pick (`{"apply": i}`, plus the `source` the list came from), which
/// builds that PivotTable.
pub(super) fn recommended_pivot_tables(lang: crate::i18n::Language, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let suggestions = d.result.as_ref().and_then(|r| r.get("suggestions")).and_then(Json::as_array).cloned().unwrap_or_default();
    if suggestions.is_empty() {
        ui.label(lang.tr("No PivotTable suggestion for the selected data."));
        ui.label(
            egui::RichText::new(
                lang.tr("Select a range with a header row and at least one category or number column; Excel's suggestions use them."),
            )
            .small(),
        );
        if ui.button(lang.tr("Close")).clicked() {
            *open = false;
        }
        return;
    }
    ui.label(lang.tr("PivotTable suggestions for the selected data:"));
    let title = |s: &Json| s.get("title").and_then(Json::as_str).unwrap_or(lang.tr("PivotTable")).to_string();
    egui::ScrollArea::vertical().max_height(220.0).id_salt("recommended_pivots").show(ui, |ui| {
        for (i, s) in suggestions.iter().enumerate() {
            if ui.selectable_label(d.list_index == i, title(s)).clicked() {
                // The pick is the suggestion shown, not only its index: OK applies what was clicked.
                d.list_index = i;
                d.values.insert("apply".into(), json!(i));
                d.values.insert("suggestion".into(), s.clone());
            }
        }
    });
    ok_cancel(ui, confirm, open);
}
