use super::about::about;
use super::analysis::{analysis_toolpak, cancel_solver_options, goal_seek, in_solver_options, solver, solver_results};
use super::charts::{recommended_charts, select_data};
use super::command_search::command_search;
use super::cond_format_rules::manage_rules;
use super::data::{advanced_filter_form, data_validation_form, sort};
use super::find::{find, go_to};
use super::format_cells::format_cells;
use super::function_arguments::function_arguments;
use super::insert_function::insert_function;
use super::names::{name_manager, paste_name};
use super::paste::{paste_special, paste_special_shortcuts};
use super::ref_edit::{RefLabel, SHEET_DELETED, end_pick, home_sheet_deleted, place_window, ref_edit, window_shown};
use super::spelling::spelling;
use super::zoom::zoom;
use super::{Dialog, Field, Json, Key, Map, RefPick, SheetApp, json, vec2};
use gridcraft_engine::model::PageOrder;

/// Builds the command params from form values for dialogs that need translation.
/// The parameters OK sends to the dialog's command: its field values, reshaped per dialog.
/// Unchanged hyperlink display text is omitted so its number or formula stays intact.
pub(crate) fn build_params(d: &Dialog) -> Json {
    let mut v = Json::Object(d.values.clone());
    match d.name.as_str() {
        "insertLink" => {
            if d.original_link_text.as_deref().is_some_and(|text| d.values.get("text").and_then(Json::as_str) == Some(text))
                && let Some(m) = v.as_object_mut()
            {
                m.remove("text");
            }
        }
        "advancedFilter" => {
            if let Some(m) = v.as_object_mut() {
                m.remove("action");
                if d.values.get("action").and_then(Json::as_str) != Some("copy") {
                    m.remove("copyTo");
                }
                if m.get("criteria").and_then(Json::as_str).is_some_and(|s| s.trim().is_empty()) {
                    m.remove("criteria");
                }
            }
        }
        "dataValidation" => {
            let kind = d.values.get("type").and_then(Json::as_str).unwrap_or("any");
            let operator = d.values.get("operator").and_then(Json::as_str).unwrap_or("between");
            if let Some(m) = v.as_object_mut() {
                if !matches!(operator, "between" | "notBetween") || matches!(kind, "any" | "list" | "custom") {
                    m.remove("formula2");
                }
                if matches!(kind, "any" | "list" | "custom") {
                    m.remove("operator");
                }
                if kind == "any" {
                    m.remove("formula1");
                }
                if kind != "list" {
                    m.remove("dropdown");
                }
            }
        }
        "fromClipboard" => {
            let delimiter = match d.values.get("separator").and_then(Json::as_str) {
                Some("semicolon") => ";",
                Some("tab") => "\t",
                Some("space") => " ",
                Some("other") => d.values.get("other").and_then(Json::as_str).unwrap_or_default(),
                _ => ",",
            };
            v = json!({ "text": d.values.get("text"), "delimiter": delimiter, "at": d.values.get("at") });
        }
        "textToColumns" => {
            let mut delims = Vec::new();
            for (k, c) in [("tab", "\t"), ("semicolon", ";"), ("comma", ","), ("space", " ")] {
                if d.values.get(k).and_then(Json::as_bool) == Some(true) {
                    delims.push(json!(c));
                }
            }
            v["delimiters"] = Json::Array(delims);
        }
        "removeDuplicates" | "subtotal" => {
            if let Some(t) = d.values.get("columnsText").and_then(Json::as_str).filter(|t| !t.trim().is_empty()) {
                v["columns"] = Json::Array(t.split(',').map(|c| json!(c.trim().to_ascii_uppercase())).collect());
            }
        }
        "allowEditRanges" => {
            if let Some(m) = v.as_object_mut() {
                // Blank fields mean "unchanged"; the check box clears a password.
                m.retain(|_, x| x.as_str().is_none_or(|s| !s.trim().is_empty()));
                if m.remove("removePassword").and_then(|x| x.as_bool()) == Some(true) {
                    m.insert("password".into(), json!(""));
                }
            }
        }
        "cfQuick" => {
            let mut rule = Map::new();
            for (k, val) in &d.values {
                rule.insert(k.clone(), val.clone());
            }
            v = json!({"rule": Json::Object(rule)});
            if let Some(pick) = d.pick.as_ref().filter(|pick| !pick.applies_to.is_empty() && !pick.sheet.is_empty()) {
                v["sheet"] = json!(pick.sheet.as_str());
                v["range"] = json!(pick.applies_to);
            }
        }
        "newFormattingRule" => v = super::cond_format_rules::rule_params(d),
        "series" => {
            if let Some(s) = d.values.get("stop").and_then(Json::as_str).and_then(|s| s.parse::<f64>().ok()) {
                v["stop"] = json!(s);
            } else if let Some(m) = v.as_object_mut() {
                m.remove("stop");
            }
        }
        "defineName" => {
            if let Some(m) = v.as_object_mut() {
                for key in ["scope", "oldScope"] {
                    if m.get(key).and_then(Json::as_str) == Some("Workbook") {
                        m.remove(key);
                    }
                }
            }
        }
        "pageSetup" => {
            // A margin dragged below zero is zero, as the Margins command makes it (Page Setup
            // refuses negative margins from other callers).
            for key in ["left", "right", "top", "bottom", "header", "footer"] {
                if let Some(inches) = d.values.get(key).and_then(Json::as_f64) {
                    v[key] = json!(inches.max(0.0));
                }
            }
        }
        _ => {}
    }
    v
}

fn command_error(app: &mut SheetApp, d: &mut Dialog, e: String) {
    if d.name == "analysisToolPak" && e.contains(gridcraft_engine::cmd::analysis::OVERWRITE_ERROR) {
        // Data Analysis asks before replacing data in its output range.
        d.values.insert("askOverwrite".into(), json!(true));
    } else if d.name == "openPassword" && e.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED) {
        // The decryption password opened an encrypted, reserved workbook; ask for the modify password.
        let mut params = Json::Object(d.values.clone());
        params["modify"] = json!(true);
        if let Some(next) = Dialog::open(app, "openPassword", params) {
            *d = Dialog { back: d.back.take(), ..next };
        }
    } else if d.name == "openPassword" {
        // A wrong password: say so, clear the field and stay open for another try.
        let field = if d.values.contains_key("modifyPassword") { "modifyPassword" } else { "password" };
        d.values.insert(field.into(), json!(""));
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    } else {
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
}

/// Takes and draws the active dialog, dispatches its body by name, consumes picture-inbox results, runs OK/confirm commands, handles Esc/close and restores the back-dialog stack.
pub fn show(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut d) = app.dialog.take() else { return };
    let home = app.ui_window();
    // The macro step editor is a large resizable window of its own.
    if d.name == "macroEditor" {
        let mut open = true;
        crate::macro_editor::window(app, ctx, &mut d, &mut open);
        if !open {
            app.macros.editor = None;
            app.grid.macro_overlay = None;
        } else if app.ui_window() != home {
            // Something run from the editor switched windows: the editor stays in its own.
            app.return_dialog(home, d);
        } else {
            app.dialog = Some(d);
        }
        return;
    }
    if d.name == "pasteSpecial" {
        paste_special_shortcuts(&mut d, ctx);
    }
    let mut open = true;
    let mut win_open = true;
    let mut confirm = false;
    let width = match d.name.as_str() {
        "formatCells" => 560.0,
        "about" => 820.0,
        "insertFunction" | "functionArguments" | "commandSearch" | "nameManager" | "manageRules" | "newFormattingRule" | "journal" | "agents"
        | "equation" => 520.0,
        "macros" => 480.0,
        "recommendedCharts" => 600.0,
        "checkPerformance" => 560.0,
        "analysisToolPak" => 420.0,
        "solver" => 460.0,
        "assignAction" => 440.0,
        "zoom" => 220.0,
        "pasteSpecial" => 480.0,
        _ => 380.0,
    };
    let window_id = egui::Id::unique("dialog").with(&d.name);
    let window = egui::Window::new(app.ui.language.tr(&d.title))
        .id(window_id)
        .collapsible(false)
        .resizable(false)
        .default_width(width)
        // A default position, not an anchor: egui anchors can't be dragged, and dialogs move by their title bar.
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center() + vec2(0.0, -40.0))
        .open(&mut win_open);
    let window = match d.name.as_str() {
        "insertPicture" => window.default_height(240.0),
        "advancedFilter" => window.default_height(0.0),
        _ => window,
    };
    let window = super::sort_dialog::window(window, &d.name, ctx, app.ui.language);
    let (window, collapsed) = place_window(app, ctx, &mut d, window, window_id);
    let shown = window.show(ctx, |ui| {
            if let Some(key) = &collapsed {
                let title = d.title.clone();
                ref_edit(app, ui, &mut d, key, RefLabel::Named(&title), (width - 40.0).min(380.0));
                return;
            }
            ui.set_min_width(width - 20.0);
            match d.name.as_str() {
                "formatCells" => format_cells(app, ui, &mut d, &mut confirm),
                "dataValidation" => data_validation_form(app, ui, &mut d, &mut confirm, &mut open),
                "advancedFilter" => advanced_filter_form(app, ui, &mut d, &mut confirm, &mut open),
                "insertFunction" => insert_function(app, ui, &mut d, &mut confirm),
                "functionArguments" => function_arguments(app, ui, &mut d, &mut confirm, &mut open),
                "find" => find(app, ui, &mut d),
                "goTo" => go_to(app, ui, &mut d, &mut confirm),
                "zoom" => zoom(ui, &mut d, &mut confirm, &mut open),
                "sort" => sort(app, ui, &mut d, &mut confirm),
                "nameManager" => name_manager(app, ui, &mut d, &mut open),
                "pasteName" => paste_name(app, ui, &mut d, &mut confirm, &mut open),
                "manageRules" => manage_rules(app, ui),
                "newFormattingRule" => super::cond_format_rules::new_formatting_rule(ui, &mut d, &mut confirm, &mut open),
                "recommendedCharts" => recommended_charts(app, ui, &mut d, &mut confirm, &mut open),
                "selectData" => select_data(app, ui, &mut d, &mut confirm, &mut open),
                "commandSearch" => command_search(app, ui, &mut d, &mut confirm),
                "goalSeek" => goal_seek(app, ui, &mut d, &mut confirm, &mut open),
                "equation" => crate::equation::editor(app, ui, &mut d, &mut confirm, &mut open),
                "pasteSpecial" => paste_special(app, ui, &mut d, &mut confirm, &mut open),
                "analysisToolPak" => analysis_toolpak(app, ui, &mut d, &mut confirm, &mut open),
                "solver" => solver(app, ui, &mut d, &mut confirm, &mut open),
                "solverResults" => solver_results(app, ui, &mut d, &mut open),
                "spelling" => spelling(app, ui, &mut d, &mut open),
                "assignAction" => crate::control_ui::assign_dialog(app, ui, &mut d, &mut open),
                "formatControl" => crate::control_ui::format_dialog(app, ui, &mut d, &mut open),
                "controlQuestion" => crate::control_ui::question_dialog(app, ui, &mut d, &mut open),
                "agents" => {
                    ui.label("GridCraft is fully drivable by agents. Every menu item, button and gesture is a command:");
                    ui.add_space(4.0);
                    ui.monospace("gridcraft --control 7979        # JSON-lines control channel\ngridcraft-cli mcp --connect 7979   # MCP bridged to this window\ngridcraft-cli mcp                   # headless MCP server");
                    ui.add_space(4.0);
                    ui.label(format!("{} engine commands are available. See docs/mcp.md and docs/control-protocol.md.", gridcraft_engine::command_specs().len()));
                }
                "about" => about(ui, &mut d),
                "journal" => {
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        for (id, p) in app.session.journal.iter().rev().take(500) {
                            ui.monospace(format!("{id} {p}"));
                        }
                    });
                }
                "macros" => crate::macro_ui::macros_dialog(app, ui, &mut d, &mut open),
                "recordMacro" => crate::macro_ui::record_dialog(app, ui, &mut d, &mut open),
                "checkPerformance" => check_performance(app, ui, &mut d, &mut open),
                "statistics" | "accessibility" | "errorChecking" | "evaluateFormula" | "comments" => {
                    let r = if d.name == "comments" {
                        app.session.active().and_then(|doc| doc.wb.active().map(|s| json!(s.comments.iter().map(|(c, m)| json!({"cell": c.a1(), "author": m.author, "text": m.text})).collect::<Vec<_>>())))
                    } else {
                        d.result.clone()
                    };
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        ui.monospace(serde_json::to_string_pretty(&r.unwrap_or(Json::Null)).unwrap_or_default());
                    });
                }
                "insertPicture" => {
                    // A private inbox dies with this dialog; late browser results
                    // cannot affect a later picture choice or another workbook.
                    let arrived = d.picture_inbox.as_ref().and_then(|inbox| {
                        inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop()
                    });
                    if let Some((name, bytes)) = arrived {
                        d.picture_inbox = None;
                        if bytes.len() > 16 * 1024 * 1024 {
                            app.message = Some((d.title.clone(), "Choose a PNG or JPEG no larger than 16 MB.".into()));
                        } else {
                            d.values.remove("path");
                            d.values.insert("alt".into(), json!(name));
                            d.values.insert("base64".into(), json!(gridcraft_engine::io::base64_encode(&bytes)));
                        }
                    }
                    if app.services.pick_picture_async.is_some() {
                        let name = d.values.get("alt").and_then(Json::as_str).unwrap_or("No picture selected");
                        ui.label(name);
                    } else {
                        ui.label("Picture file path (PNG or JPEG):");
                        let mut path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                        if ui.text_edit_singleline(&mut path).changed() {
                            d.values.remove("base64");
                            d.values.insert("path".into(), json!(path));
                        }
                    }
                    if (app.services.pick_picture.is_some() || app.services.pick_picture_async.is_some()) && ui.button("Browse…").clicked() {
                        if let Some(start) = &app.services.pick_picture_async {
                            let inbox = crate::Inbox::default();
                            start(inbox.clone());
                            d.picture_inbox = Some(inbox);
                        } else if let Some(pick) = &app.services.pick_picture
                            && let Some(path) = pick()
                        {
                            d.values.remove("base64");
                            let alt = std::path::Path::new(&path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("");
                            d.values.insert("alt".into(), json!(alt));
                            d.values.insert("path".into(), json!(path));
                        }
                    }
                    ui.label("Description (optional):");
                    let mut alt = d.values.get("alt").and_then(Json::as_str).unwrap_or("").to_string();
                    if ui.text_edit_singleline(&mut alt).changed() {
                        d.values.insert("alt".into(), json!(alt));
                    }
                    if d.values.get("placement").and_then(Json::as_str) == Some("cell") {
                        ui.label(egui::RichText::new("Fits inside the selected cell and moves with its content.").small());
                    }
                    ok_cancel(ui, &mut confirm, &mut open);
                }
                "pickList" => {
                    let items: Vec<String> = app
                        .session
                        .active()
                        .and_then(|doc| {
                            let sh = doc.wb.active()?;
                            let a = doc.selection.active;
                            let mut seen = std::collections::BTreeSet::new();
                            let mut r = a.row;
                            while r > 0 && !sh.value(gridcraft_engine::core::CellRef::new(r - 1, a.col)).is_empty() {
                                r -= 1;
                                seen.insert(sh.value(gridcraft_engine::core::CellRef::new(r, a.col)).display());
                            }
                            Some(seen.into_iter().collect())
                        })
                        .unwrap_or_default();
                    for it in items {
                        if ui.button(&it).clicked() {
                            app.run_or_alert("cell.set", json!({"input": it}));
                            open = false;
                        }
                    }
                }
                "saveCopy" => {
                    let fmt = d.values.get("format").and_then(Json::as_str).unwrap_or("xlsx").to_string();
                    ui.label(format!("Save a copy as .{fmt}"));
                    let mut path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                    ui.text_edit_singleline(&mut path);
                    d.values.insert("path".into(), json!(path.clone()));
                    ok_cancel(ui, &mut confirm, &mut open);
                    if confirm {
                        // A bare name has no folder: written as typed it would land in the
                        // process's working directory (`/` from the Finder, the install folder on
                        // Windows), never where the user looks. The picker chooses the folder.
                        let pick = app.services.pick_save.as_ref();
                        let target = if path.is_empty() {
                            pick.and_then(|f| f(&format!("Copy.{fmt}")))
                        } else if let Some(f) = pick.filter(|_| std::path::Path::new(&path).is_relative()) {
                            f(&if path.ends_with(&format!(".{fmt}")) { path } else { format!("{path}.{fmt}") })
                        } else {
                            Some(path)
                        };
                        if let Some(t) = target {
                            let id = match fmt.as_str() {
                                "csv" => "file.exportCsv",
                                "html" => "file.exportHtml",
                                _ => "file.saveAs",
                            };
                            app.run_or_alert(id, json!({"path": t}));
                        }
                    }
                }
                "saveChanges" => {
                    ui.label(format!("Do you want to save the changes you made to {}?", d.values.get("title").and_then(Json::as_str).unwrap_or("this workbook")));
                    let quitting = d.values.get("quit").and_then(Json::as_bool) == Some(true);
                    ui.horizontal(|ui| {
                        for (label, answer) in
                            [("Don't Save", crate::SaveAnswer::DontSave), ("Cancel", crate::SaveAnswer::Cancel), ("Save", crate::SaveAnswer::Save)]
                        {
                            if ui.button(label).clicked() && app.answer_save_changes(answer, quitting, ui.ctx()) {
                                open = false;
                            }
                        }
                    });
                }
                "saveLoss" => {
                    let lang = app.ui.language;
                    let pending = d.pending_save();
                    for loss in pending.iter().flat_map(|p| p.losses.messages()) {
                        ui.add(egui::Label::new(loss).wrap());
                    }
                    ui.horizontal(|ui| {
                        for (label, answer) in [
                            ("Cancel", crate::SaveLossAnswer::Cancel),
                            ("Save Anyway", crate::SaveLossAnswer::Anyway),
                            ("Save as GridCraft Workbook…", crate::SaveLossAnswer::Json),
                        ] {
                            if ui.button(lang.tr(label)).clicked() && pending.clone().is_none_or(|p| app.answer_save_loss(answer, p, ui.ctx())) {
                                open = false;
                            }
                        }
                    });
                }
                "start" => {
                    ui.heading("Start a new workbook");
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Blank workbook").clicked() {
                            app.run_or_alert("file.new", json!({}));
                            open = false;
                        }
                        for (n, t) in gridcraft_engine::sample::SAMPLES {
                            if ui.button(*t).clicked() {
                                app.run_or_alert("file.new", json!({"sample": n}));
                                open = false;
                            }
                        }
                    });
                    ui.separator();
                    ui.label(egui::RichText::new("Recent").strong());
                    for path in app.ui.recent.clone() {
                        if ui.link(&path).clicked() {
                            app.open_path(&path);
                            open = false;
                        }
                    }
                    if ui.button("Open…").clicked() {
                        app.open_dialog("open", json!({}));
                        open = false;
                    }
                }
                _ => form(app, ui, &mut d, &mut confirm, &mut open),
            }
        });
    window_shown(ctx, &mut d, collapsed.is_some(), shown.map(|r| r.response.rect));
    // Hyperlinks inside dialogs (About ▸ Contributors) open through the host's `open_url`, since
    // the native shell has no browser integration of its own.
    if let Some(open_url) = &app.services.open_url {
        let urls: Vec<String> = ctx.output_mut(|o| {
            let mut urls = vec![];
            o.commands.retain(|c| match c {
                egui::OutputCommand::OpenUrl(u) => {
                    urls.push(u.url.clone());
                    false
                }
                _ => true,
            });
            urls
        });
        for u in urls {
            open_url(&u);
        }
    }
    if crate::framework::escape_pressed(ctx) || !win_open {
        // In Solver Options, Escape (or closing the window) cancels the options only.
        if in_solver_options(&d) {
            cancel_solver_options(&mut d);
        } else {
            open = false;
            super::function_arguments::closed(app, &d);
        }
    }
    if confirm && d.name == "insertPicture" && d.picture_target != app.view_key() {
        app.message = Some((d.title.clone(), "Return to the original worksheet to insert this picture, or cancel and choose another cell.".into()));
        confirm = false;
    }
    if confirm && d.name == "openLink" {
        confirm = false;
        if confirm_open_link(app, &d) {
            open = false;
        }
    }
    if confirm && d.command.is_some() && home_sheet_deleted(app, &mut d) {
        // References without a sheet name would land on whichever sheet is shown now.
        app.message = Some((d.title.clone(), SHEET_DELETED.into()));
        confirm = false;
    }
    if confirm && let Err(e) = end_pick(app, &mut d) {
        // References without a sheet name mean the sheet the dialog was opened on: when it can't
        // be shown again (a text-box draft on the picked sheet could not be saved), the command
        // would read them against the wrong sheet, so it doesn't run and the dialog stays.
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
        confirm = false;
    }
    if confirm && let Some(cmd) = d.command {
        let params = build_params(&d);
        match app.run(cmd, params) {
            Ok(r) => {
                open = false;
                if d.name == "solver" {
                    app.open_dialog("solverResults", r);
                } else if d.name == "openPassword" {
                    let path = d.values.get("path").and_then(Json::as_str).map(str::to_string);
                    app.after_open(path.as_deref(), &r);
                }
            }
            Err(e) => command_error(app, &mut d, e),
        }
    } else if confirm {
        open = false;
    }
    if !open
        && !confirm
        && let Err(e) = end_pick(app, &mut d)
    {
        // Cancelled or closed: back to the sheet and selection from before picking. A confirmed
        // OK went back before its command ran, and stays where the command left things (Data
        // Analysis shows the report sheet it added). When the dialog's sheet can't be shown
        // again (a text-box draft on the picked sheet could not be saved), Cancel still closes
        // the dialog, since there is no command left to protect: the reason is shown, and the
        // draft and the selection stay where they are for the person to deal with. A script's
        // `ui.dialog.cancel` gets the error instead and keeps the dialog, so it can act on it.
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
    if app.ui_window() != home {
        // A command run from the dialog switched windows: whatever it opened shows in the new
        // window, and this dialog (or the one it returns to) stays in its own.
        let keep = if open { Some(d) } else { d.back.take().map(|b| *b) };
        if let Some(keep) = keep {
            app.return_dialog(home, keep);
        }
        return;
    }
    if let Some(child) = app.dialog.as_mut() {
        // The body opened another dialog (Name Manager › New…). It takes over; this one waits
        // behind it and comes back when it closes, as Excel returns to the Name Manager. Go To
        // hands over to Go To Special for good, as in Excel.
        if open && d.name != "goTo" {
            child.back = Some(Box::new(d));
        } else if child.back.is_none() {
            child.back = d.back.take();
        }
        return;
    }
    if open {
        app.dialog = Some(d);
    } else if let Some(back) = d.back.take() {
        app.dialog = Some(*back);
    }
}

/// OK in Open Hyperlink; returns whether the prompt closes. A pass that carries control-channel
/// input (`ui.key`, `ui.click`, `ui.drag`) can't say yes for the user (#2181): the link stays
/// unopened and the prompt open, with a message. Real input in that same pass is refused too, so
/// the user just presses OK again.
pub(super) fn confirm_open_link(app: &mut SheetApp, d: &Dialog) -> bool {
    if app.synthetic_pending {
        app.message = Some((d.title.clone(), SYNTHETIC_LINK_CONFIRM.into()));
        return false;
    }
    if let Err(e) = open_confirmed_link(app, d) {
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
    true
}

/// Why Open Hyperlink ignored an OK that arrived with synthetic control-channel input.
pub(super) const SYNTHETIC_LINK_CONFIRM: &str = "Synthetic input from the control channel can't open a link: press OK yourself to open it.";

/// The user pressed OK in Open Hyperlink: opens the address the prompt showed (`d.link`), never
/// one a caller edited into its values afterwards.
pub(super) fn open_confirmed_link(app: &mut SheetApp, d: &Dialog) -> Result<(), String> {
    let url = d.link.as_deref().unwrap_or_default();
    let r = app.session.open_confirmed_link(url).map(|_| ()).map_err(|e| e.to_string());
    app.after_engine();
    r
}

/// Draws the standard OK and Cancel button row, consuming unmodified Enter on confirmation (#2189).
pub(super) fn ok_cancel(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool) {
    ok_cancel_enabled(ui, confirm, open, true);
}

/// Like [`ok_cancel`], but OK (and Enter) do nothing while `enabled` is false.
pub(super) fn ok_cancel_enabled(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool, enabled: bool) {
    ui.add_space(8.0);
    // A row as tall as the buttons: a right-to-left layout straight in the window takes all the
    // height it is offered, which stretched every form dialog to the screen's height.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let lang = crate::i18n::current(ui.ctx());
            let t = crate::theme::Tokens::get(ui.ctx());
            let ok =
                ui.add_enabled(enabled, egui::Button::new(egui::RichText::new(format!("   {}   ", lang.tr("OK"))).color(t.on_accent)).fill(t.accent));
            // Consume Enter so a newly opened error message cannot dismiss itself (#2189).
            let enter = enabled && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
            if enabled && (ok.clicked() || enter) {
                *confirm = true;
            }
            if ui.button(format!(" {} ", lang.tr("Cancel"))).clicked() {
                *open = false;
            }
        });
    });
}

fn form(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    form_fields(app, ui, d);
    ok_cancel(ui, confirm, open);
}

/// The fixed height the performance cell list gives every virtualized row: tall enough for the
/// Go To button, which is at least the theme's minimum interaction height. Without the floor,
/// `show_rows` would position rows with a height shorter than the button and rows would clip.
fn performance_row_height(ui: &egui::Ui) -> f32 {
    (ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y).max(ui.spacing().interact_size.y)
}

/// The width `text` needs in `style`, laid out unwrapped, so a row can reserve room for what has
/// to stay on it (a button) and share the rest between the labels that may have to truncate.
fn text_width(ui: &egui::Ui, text: impl Into<egui::WidgetText>, style: egui::TextStyle) -> f32 {
    text.into().into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, style).size().x
}

/// Whether the sheet each pane row was drawn for has changed since the report was made. Every row
/// sends the name it was drawn for, so after a rename — or two sheets trading names — that name
/// resolves to another sheet and Optimize or Go To would act on the wrong one. Names alone cannot
/// tell a swap from a reorder: both leave the same set of names, but only a swap changes which
/// sheet holds a name. The report is kept with each sheet's runtime identity, so a reorder keeps
/// every pair and the pane keeps its rows, while a rename or a swap rebuilds the report. A report
/// made before identities were recorded has none, and is rebuilt.
fn performance_report_is_stale(app: &SheetApp, d: &Dialog) -> bool {
    // The dialog is parked with the window it was opened in, and that window's workbook is the
    // active one while the pane is drawn.
    let Some(doc) = app.session.active() else { return false };
    let mut current: Vec<(&str, u64)> = doc.wb.sheets.iter().map(|sheet| (sheet.name.as_str(), sheet.uid.get())).collect();
    current.sort_unstable();
    let mut reported: Vec<(&str, u64)> = d.performance_sheets.iter().map(|(name, uid)| (name.as_str(), *uid)).collect();
    reported.sort_unstable();
    current != reported
}

/// Rebuilds the pane's report and records the name and runtime identity of every sheet it
/// describes, which is what [`performance_report_is_stale`] compares on later frames.
pub(super) fn refresh_performance(app: &mut SheetApp, d: &mut Dialog) {
    d.result = Some(app.run("review.checkPerformance", json!({})).unwrap_or_else(|e| json!({"error": crate::clean_error(&e)})));
    d.performance_sheets = app.session.active().map(|doc| doc.wb.sheets.iter().map(|s| (s.name.clone(), s.uid.get())).collect()).unwrap_or_default();
}

/// Review › Check Performance: Excel's Workbook Performance pane. It reports cells used and how
/// many blank formatted cells can be optimized, per sheet, with Optimize all / Optimize sheet and
/// a bounded list of the optimizable cells. Calculation auditing is a separate, opt-in command
/// and deliberately absent here.
fn check_performance(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    // One scan per rename, the same work opening the pane does, so no row ever sends a name that
    // now belongs to a different sheet.
    if performance_report_is_stale(app, d) {
        refresh_performance(app, d);
    }
    let report = d.result.clone().unwrap_or(Json::Null);
    if let Some(error) = report.get("error").and_then(Json::as_str) {
        ui.label(error);
        if ui.button(lang.tr("Close")).clicked() {
            *open = false;
        }
        return;
    }
    let used = report.get("usedCells").and_then(Json::as_u64).unwrap_or(0);
    let optimizable = report.get("optimizableCells").and_then(Json::as_u64).unwrap_or(0);
    ui.label(
        lang.tr("{used} cells used · {optimizable} can be optimized")
            .replace("{used}", &used.to_string())
            .replace("{optimizable}", &optimizable.to_string()),
    );
    let sheets = report.get("sheets").and_then(Json::as_array).cloned().unwrap_or_default();
    let mut optimize_all = false;
    let mut optimize_sheet = None;
    let mut go_to = None;
    let actionable = sheets
        .iter()
        .filter(|s| s.get("protected").and_then(Json::as_bool) != Some(true))
        .any(|s| s.get("optimizableCells").and_then(Json::as_u64).unwrap_or(0) > 0);
    if actionable {
        // Excel's page warns about formatted blank cells too: Optimize removes deliberate fills,
        // borders and number formats, not just leftovers.
        ui.label(
            egui::RichText::new(lang.tr("Optimize also clears formatting you set on blank cells, such as fills, borders and number formats."))
                .small(),
        );
        optimize_all = ui.button(lang.tr("Optimize all")).clicked();
    }
    ui.separator();
    // A workbook can hold many sheets: the rows scroll so every Optimize sheet button stays
    // reachable in a window that is neither resizable nor height-limited. The two lists get their
    // own scroll state and a translated name for their scrollbar, so scrolling one cannot move the
    // other and a screen reader can tell them apart.
    egui::ScrollArea::vertical()
        .max_height(240.0)
        .auto_shrink([false, true])
        .id_salt("performance_sheets")
        .vertical_scroll_bar_label(lang.tr("Sheets"))
        .show(ui, |ui| {
            for sheet in &sheets {
                let name = sheet.get("name").and_then(Json::as_str).unwrap_or("");
                let sheet_used = sheet.get("usedCells").and_then(Json::as_u64).unwrap_or(0);
                let sheet_optimizable = sheet.get("optimizableCells").and_then(Json::as_u64).unwrap_or(0);
                let protected = sheet.get("protected").and_then(Json::as_bool).unwrap_or(false);
                // Wrapped: a long sheet name and its counts move the button to a second line rather
                // than pushing it past the pane's right edge, where the vertical scroll cannot reach.
                ui.horizontal_wrapped(|ui| {
                    let label = if protected { format!("{name} {}", lang.tr("(protected)")) } else { name.to_string() };
                    ui.label(egui::RichText::new(label).strong());
                    ui.label(
                        lang.tr("{used} used · {optimizable} optimizable")
                            .replace("{used}", &sheet_used.to_string())
                            .replace("{optimizable}", &sheet_optimizable.to_string()),
                    );
                    if sheet_optimizable > 0 && !protected && ui.button(lang.tr("Optimize sheet")).clicked() {
                        // The name identifies the sheet the row was drawn for, so reordering sheets
                        // while the pane is open cannot retarget the button to another sheet.
                        optimize_sheet = Some(json!(name));
                    }
                });
            }
        });
    if optimizable == 0 {
        ui.add_space(6.0);
        ui.label(egui::RichText::new(lang.tr("No performance issues found.")).strong());
    } else {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(lang.tr("Cells to optimize")).strong());
        // A workbook can list thousands of optimizable cells: only the rows in view are laid out.
        let cells: &[Json] = report.get("cells").and_then(Json::as_array).map_or(&[], Vec::as_slice);
        let row_height = performance_row_height(ui);
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .auto_shrink([false, true])
            .id_salt("performance_cells")
            .vertical_scroll_bar_label(lang.tr("Cells to optimize"))
            .show_rows(ui, row_height, cells.len(), |ui, rows| {
                for cell in cells.get(rows).unwrap_or_default() {
                    ui.horizontal(|ui| {
                        let sheet = cell.get("sheet").and_then(Json::as_str).unwrap_or("");
                        let at = cell.get("cell").and_then(Json::as_str).unwrap_or("");
                        // A sheet name may contain a newline; keep every row one line tall so the
                        // fixed row height `show_rows` uses cannot clip or jump.
                        let sheet_label = format!("{}!{at}", sheet.replace(['\n', '\r'], " "));
                        // The engine reports the reason in English; the interface translates it, so
                        // the row reads in the user's language.
                        let reason = cell.get("reason").and_then(Json::as_str).map(|text| lang.tr(text).to_string());
                        // This row does not wrap and its scroll area scrolls only vertically, so a
                        // long sheet name or reason must not push Go To past the pane's right edge,
                        // where it can no longer be clicked. Go To keeps its full width and the two
                        // labels share what is left, each truncating to its share of it.
                        let go_to_width = text_width(ui, lang.tr("Go To"), egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.x;
                        // Two item spacings: one between each pair of the row's three widgets.
                        let room = (ui.available_width() - go_to_width - 2.0 * ui.spacing().item_spacing.x).max(0.0);
                        let name_width = text_width(ui, &sheet_label, egui::TextStyle::Body);
                        let reason_width = reason.as_ref().map_or(0.0, |text| text_width(ui, text, egui::TextStyle::Small));
                        let (name_width, reason_width) = match name_width + reason_width {
                            natural if natural <= room => (name_width, reason_width),
                            natural => (room * name_width / natural, room * reason_width / natural),
                        };
                        ui.allocate_ui_with_layout(egui::vec2(name_width, row_height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(&sheet_label).truncate());
                        });
                        if let Some(reason) = reason {
                            ui.allocate_ui_with_layout(
                                egui::vec2(reason_width, row_height),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(reason).small()).truncate());
                                },
                            );
                        }
                        if ui.button(lang.tr("Go To")).clicked() {
                            go_to = cell.get("goto").and_then(Json::as_str).map(str::to_string);
                        }
                    });
                }
            });
        if report.get("truncated").and_then(Json::as_bool) == Some(true) {
            let shown = report.get("shown").and_then(Json::as_u64).unwrap_or(0);
            ui.label(
                lang.tr("Showing the first {shown} of {total} cells.")
                    .replace("{shown}", &shown.to_string())
                    .replace("{total}", &optimizable.to_string()),
            );
        }
    }
    if optimize_all {
        match app.run("review.optimizePerformance", json!({})) {
            Ok(result) => {
                let count = result["optimized"].as_u64().unwrap_or(0);
                let message = lang.tr("Optimized {count} cells.").replace("{count}", &count.to_string());
                app.toast = Some((message, crate::now_ms()));
            }
            Err(e) => app.message = Some(("Workbook Performance".into(), crate::clean_error(&e))),
        }
        refresh_performance(app, d);
        return;
    }
    if let Some(sheet) = optimize_sheet {
        match app.run("review.optimizePerformance", json!({"sheet": sheet})) {
            Ok(result) => {
                let count = result["optimized"].as_u64().unwrap_or(0);
                let message = lang.tr("Optimized {count} cells.").replace("{count}", &count.to_string());
                app.toast = Some((message, crate::now_ms()));
            }
            Err(e) => app.message = Some(("Workbook Performance".into(), crate::clean_error(&e))),
        }
        refresh_performance(app, d);
        return;
    }
    if let Some(reference) = go_to {
        app.run_or_alert("edit.goTo", json!({"reference": reference}));
        app.grid.ensure_visible = true;
    }
    ui.add_space(4.0);
    if ui.button(lang.tr("Close")).clicked() {
        *open = false;
    }
}

/// Gives keyboard focus to the first text or number field the first time a form is drawn. A
/// focused number field is in typing mode with its value selected, so Alt+H, O, W then 12 and
/// Enter sets the width, as in Excel.
/// Keeps asking until the field really has focus: a new window's first frame is an invisible
/// sizing pass where a focus request is ignored.
pub(super) fn take_first_focus(d: &mut Dialog, r: &egui::Response) {
    if !d.focus_first_field {
        return;
    }
    if !r.has_focus() {
        r.request_focus();
        return;
    }
    // Focus has landed, and the field is now a text box: select its whole value so typing
    // replaces it (the field's own select-on-focus fired before it was a text box).
    let mut state = egui::text_edit::TextEditState::load(&r.ctx, r.id).unwrap_or_default();
    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(usize::MAX / 2));
    state.cursor.set_char_range(Some(all));
    state.store(&r.ctx, r.id);
    d.focus_first_field = false;
}

/// Keeps a picking formula box's caret, and gives it the keyboard back after a grid click put a
/// reference in it (the click took the focus), its caret after the reference.
pub(super) fn track_pick(pick: &mut RefPick, r: &egui::Response, typed: bool) {
    if typed {
        pick.point = None;
    }
    if pick.refocus {
        let mut state = egui::text_edit::TextEditState::load(&r.ctx, r.id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pick.caret))));
        state.store(&r.ctx, r.id);
        r.request_focus();
        pick.refocus = false;
    } else if r.has_focus()
        && let Some(range) = egui::text_edit::TextEditState::load(&r.ctx, r.id).and_then(|state| state.cursor.char_range())
    {
        pick.caret = range.primary.index.into();
    }
}

/// Draws a dialog's `fields`, editing its values.
pub(super) fn form_fields(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog) {
    // Field labels, choices and notes are English source strings, translated as they are drawn.
    let lang = crate::i18n::current(ui.ctx());
    egui::Grid::new("form").num_columns(1).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
        for f in d.fields.clone() {
            match f {
                Field::Text { key, label } => {
                    ui.vertical(|ui| {
                        let label = ui.label(lang.tr(label));
                        let mut s = d
                            .values
                            .get(key)
                            .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }))
                            .unwrap_or_default();
                        let multiline = key == "text";
                        let r = if multiline {
                            ui.add(egui::TextEdit::multiline(&mut s).desired_rows(4).desired_width(320.0)).labelled_by(label.id)
                        } else {
                            ui.add(egui::TextEdit::singleline(&mut s).desired_width(320.0)).labelled_by(label.id)
                        };
                        take_first_focus(d, &r);
                        if r.changed() {
                            d.set_value(key, json!(s));
                        }
                        if let Some(pick) = d.pick.as_mut().filter(|pick| pick.key == key) {
                            track_pick(pick, &r, r.changed());
                        }
                    });
                }
                Field::Ref { key, label } => {
                    ui.vertical(|ui| {
                        let l = ui.label(lang.tr(label));
                        ref_edit(app, ui, d, key, RefLabel::By(l.id), 320.0);
                    });
                }
                Field::Password { key, label } => {
                    // Masked as typed (Excel shows dots); "Show password" reveals it on purpose.
                    ui.vertical(|ui| {
                        let label = ui.label(lang.tr(label));
                        let mut s = d.values.get(key).and_then(Json::as_str).unwrap_or_default().to_string();
                        if ui.add(egui::TextEdit::singleline(&mut s).password(!d.show_password).desired_width(320.0)).labelled_by(label.id).changed()
                        {
                            d.values.insert(key.into(), json!(s));
                        }
                        ui.checkbox(&mut d.show_password, lang.tr("Show password"));
                    });
                }
                Field::Number { key, label } => {
                    ui.horizontal(|ui| {
                        let label = ui.label(lang.tr(label));
                        let mut n = d.values.get(key).and_then(Json::as_f64).unwrap_or(0.0);
                        // Typed values count straight away: otherwise Enter or OK in the same frame
                        // confirms the old value, because a number field only commits when it loses focus.
                        let r = ui.add(egui::DragValue::new(&mut n).speed(0.5).update_while_editing(true)).labelled_by(label.id);
                        take_first_focus(d, &r);
                        if r.changed() {
                            d.values.insert(key.into(), json!(n));
                        }
                    });
                }
                Field::Choice { key, label, options } => {
                    ui.vertical(|ui| {
                        let field_label = ui.label(egui::RichText::new(lang.tr(label)).strong());
                        let cur = d.values.get(key).and_then(Json::as_str).unwrap_or("").to_string();
                        if d.name == "dataValidation" {
                            let selected = options.iter().find(|(val, _)| *val == cur).map(|(_, text)| lang.tr(text)).unwrap_or("");
                            egui::ComboBox::from_id_salt(("dataValidation", key))
                                .selected_text(selected)
                                .width(300.0)
                                .show_ui(ui, |ui| {
                                    for (val, text) in options {
                                        if ui.selectable_label(cur == val, lang.tr(text)).clicked() {
                                            d.set_value(key, json!(val));
                                        }
                                    }
                                })
                                .response
                                .labelled_by(field_label.id);
                        } else {
                            let radios = |ui: &mut egui::Ui, d: &mut Dialog| {
                                for (val, text) in &options {
                                    if ui.radio(cur == *val, lang.tr(text)).clicked() {
                                        d.set_value(key, json!(val));
                                    }
                                }
                            };
                            if key == "pageOrder" {
                                // Page Setup pictures the order beside its choices.
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| radios(ui, d));
                                    ui.add_space(24.0);
                                    page_order_preview(ui, PageOrder::parse(&cur).unwrap_or_default());
                                });
                            } else {
                                radios(ui, d);
                            }
                        }
                    });
                }
                Field::Check { key, label } => {
                    let mut b = d.values.get(key).and_then(Json::as_bool).unwrap_or(false);
                    if ui.checkbox(&mut b, lang.tr(label)).changed() {
                        d.values.insert(key.into(), json!(b));
                    }
                }
                Field::Note(t) => {
                    // A note can carry user data (a URL, a file or sheet name); `tr` reads a `|` as a
                    // context separator, so such a note is shown as it is.
                    let text = if t.contains('|') { t.as_str() } else { lang.tr(&t) };
                    ui.label(egui::RichText::new(text).small());
                }
            }
            ui.end_row();
        }
    });
}

/// Page Setup's picture of a page order: four pages, two tall and two wide, numbered in the
/// order they print, with a line through them from the first to the last.
fn page_order_preview(ui: &mut egui::Ui, order: PageOrder) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let (page, gap) = (vec2(22.0, 28.0), 8.0);
    let (rect, _) = ui.allocate_exact_size(vec2(page.x * 2.0 + gap, page.y * 2.0 + gap), egui::Sense::hover());
    let p = ui.painter();
    let mut path = [egui::Pos2::ZERO; 4];
    for (row, col) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let r = egui::Rect::from_min_size(rect.min + vec2(col as f32 * (page.x + gap), row as f32 * (page.y + gap)), page);
        p.rect_filled(r, 1.0, t.paper);
        p.rect_stroke(r, 1.0, egui::Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
        let n = order.index(row, col, 2, 2);
        p.text(r.left_top() + vec2(4.0, 2.0), egui::Align2::LEFT_TOP, (n + 1).to_string(), crate::theme::ui_font(9.0), t.text);
        if let Some(at) = path.get_mut(n) {
            *at = r.center() + vec2(2.0, 3.0);
        }
    }
    let stroke = egui::Stroke::new(1.5, t.accent);
    p.add(egui::Shape::line(path.to_vec(), stroke));
    // An arrowhead on the last page.
    let (from, to) = (path[2], path[3]);
    let d = (to - from).normalized();
    let n = vec2(-d.y, d.x);
    p.add(egui::Shape::convex_polygon(vec![to, to - d * 6.0 + n * 3.5, to - d * 6.0 - n * 3.5], t.accent, egui::Stroke::NONE));
}

#[cfg(test)]
mod performance_row_tests {
    use super::performance_row_height;

    #[test]
    fn rows_fit_the_go_to_button() {
        // The virtualized list positions rows by a fixed height: if it is shorter than the
        // Go To button, buttons overlap and rows clip. The theme's minimum interaction
        // height (22 px) exceeds plain button text plus padding, so it must be the floor.
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::theme::apply(ui.ctx(), false);
            egui::CentralPanel::default().show(ui, |ui| {
                let height = performance_row_height(ui);
                assert!(height >= ui.spacing().interact_size.y, "row {height} clips the Go To button");
            });
        });
        out.textures_delta.clear();
    }
}
