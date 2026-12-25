use super::{
    INTERFACE_SCALE_MAX, INTERFACE_SCALE_MIN, Json, Notice, NoticeKind, SaveRequest, SheetApp, UiRequest, backstage, clamp_interface_scale,
    clean_error, dialogs, formula_locale, i18n, json, now_ms, printing,
};

/// Whether a command parameter is absent or blank (`null`, `""` or `[]`), as a dialog or a keytip
/// sends a field it left empty. A blank name means the same as no name at all.
fn blank_param(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => true,
        Some(Json::String(s)) => s.trim().is_empty(),
        Some(Json::Array(a)) => a.is_empty(),
        _ => false,
    }
}

impl SheetApp {
    /// Runs an engine command (or a UI command) and handles UI requests it makes.
    pub fn run(&mut self, id: &str, params: Json) -> Result<Json, String> {
        // All UI entry points share this boundary: remember a border preset only
        // after the engine accepts it. Without a preset, the engine uses "bottom".
        let border_preset =
            if id == "home.borders" { Some(params.get("preset").and_then(Json::as_str).unwrap_or("bottom").to_owned()) } else { None };
        let r = self.run_command(id, params);
        if r.is_ok()
            && let Some(preset) = border_preset
        {
            self.grid.last_border = preset;
        }
        // This copy leaves the system clipboard alone: note what it holds, so Paste can tell
        // that GridCraft's copy is newer while that text is still there.
        if matches!(id, "edit.copy" | "edit.cut") && r.is_ok() {
            self.clipboard_text_at_copy = self.system_clipboard_text();
            self.cut_text = if id == "edit.cut" { self.clipboard_text_at_copy.clone() } else { None };
        }
        r
    }

    pub(super) fn run_command(&mut self, id: &str, params: Json) -> Result<Json, String> {
        let switches_window = id.starts_with("window.")
            || matches!(id, "view.newWindow" | "view.hideWindow" | "view.unhideWindow")
            || (id == "view.switchWindows" && ["window", "doc"].iter().any(|k| params.get(*k).is_some_and(|d| !d.is_null())));
        if id.starts_with("file.") || switches_window {
            self.settle_drafts()?;
        }
        if matches!(id, "file.save" | "file.saveAs" | "file.saveBytes") {
            self.store_view_state();
        }
        if let Some(refused) = dialogs::refuse_sheet_change(self, id) {
            return Err(refused);
        }
        if matches!(
            id,
            "sheet.activate"
                | "sheet.next"
                | "sheet.previous"
                | "sheet.move"
                | "sheet.hide"
                | "sheet.unhide"
                | "home.insertSheet"
                | "home.deleteSheet"
                | "edit.undo"
                | "edit.redo"
                | "object.delete"
                | "object.move"
        ) {
            self.commit_text_box_edit()?;
        }
        if let Some(r) = self.run_ui_command(id, &params) {
            return r;
        }
        // The macro editor's unsaved draft is part of its workbook: closing the workbook asks
        // about it first, and goes on once the editor has closed. A close asked while it is
        // asking waits for the answer, or is refused when it asks for a different close.
        if matches!(id, "file.close" | "window.close")
            && let Some(r) = crate::macro_editor::ask_before_closing(self, id, &params)
        {
            return r;
        }
        let before = self.session.active_window();
        let zoom_from = matches!(id, "view.zoom" | "view.zoom100" | "view.zoomToSelection").then(|| crate::grid::Trace::key(self));
        let mut params = params;
        if id == "view.zoomToSelection"
            && crate::grid::DISPLAY_SCALE > crate::grid::COMPACT_DISPLAY_SCALE
            && params.get("fitZoomMultiplier").is_none()
        {
            // Fitting is about how big the selection looks, not the percentage on the status bar.
            // Keep the historical fitted screen scale without changing a manually chosen zoom.
            if !params.is_object() {
                params = json!({});
            }
            params["fitZoomMultiplier"] = json!(f64::from(crate::grid::COMPACT_DISPLAY_SCALE) / f64::from(crate::grid::DISPLAY_SCALE));
        }
        let r = self.session.run(id, params);
        if let Some(from) = zoom_from {
            crate::grid::Trace::keep_through_zoom(self, from);
        }
        if id.starts_with("file.") && self.session.active_window() != before {
            // File › New or Open from the Backstage view: the window it was in goes back to its sheet.
            self.backstage = None;
        }
        // Requests the command made (a dialog, a draft) belong to the window it left active.
        self.follow_active_window();
        self.after_engine();
        if id == "formulas.autoSum"
            && let Some(ed) = self.editor.as_mut()
            && ed.text.starts_with('=')
            && ed.text.ends_with("()")
        {
            ed.caret = ed.text.chars().count().saturating_sub(1);
            ed.anchor = ed.caret;
            ed.sync_caret = true;
        }
        if id == "view.arrangeAll"
            && self.native_windows
            && let Ok(r) = &r
        {
            let arrange = r.get("arrange").and_then(Json::as_str).unwrap_or("tiled").to_string();
            let windows = r.get("windows").and_then(Json::as_array).map(|a| a.iter().filter_map(Json::as_u64).collect()).unwrap_or_default();
            self.arrange_windows = Some((arrange, windows));
        }
        // The new chart is selected, as after inserting any object, so Delete removes it, not its data.
        if (id == "insert.chart" || id == "insert.pivotChart")
            && let Ok(r) = &r
            && let Some(chart) = r.get("chart").and_then(Json::as_u64).and_then(|id| u32::try_from(id).ok())
        {
            // A PivotChart can go to the worksheet that holds the report, which need not be the
            // active one: select only an object the active sheet shows, so Delete and the
            // selection handles never point at an object that is not on screen.
            let obj = gridcraft_engine::model::ObjRef::new(gridcraft_engine::model::ObjKind::Chart, chart);
            if self.session.active().and_then(|d| d.wb.active()).is_some_and(|sh| sh.has_object(obj)) {
                self.selected_object = Some(obj);
            }
        }
        if id == "file.exportPdf"
            && let Ok(r) = &r
        {
            self.deliver_pdf(r);
        }
        // The scan stopped at its cell allowance: say that some cells were not checked.
        if id == "data.circleInvalid"
            && let Ok(r) = &r
            && r.get("truncated").and_then(Json::as_bool) == Some(true)
        {
            let scan = "The scan stopped after 100,000 cell visits; some validated cells were not checked for invalid data.";
            // An open-time warning that is still shown keeps its text and action; the scan note joins it.
            match self.notice.as_mut() {
                Some(n) => {
                    n.text = format!("{} {scan}", n.text);
                    n.kind = NoticeKind::Warning;
                }
                None => self.notice = Some(Notice { text: scan.into(), kind: NoticeKind::Warning, action: None }),
            }
        }
        // Formatting that is kept but not drawn would otherwise look like it did nothing.
        if id == "home.formatCells"
            && let Ok(r) = &r
            && let Some(warning) = r.get("warnings").and_then(|w| w.get(0)).and_then(Json::as_str)
        {
            let text = self.ui.language.tr(warning).to_string();
            match self.notice.as_mut() {
                Some(n) if n.text.contains(&text) => {}
                Some(n) => {
                    n.text = format!("{} {text}", n.text);
                    n.kind = NoticeKind::Warning;
                }
                None => self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: None }),
            }
        }
        r
    }

    pub fn run_or_alert(&mut self, id: &str, mut params: Json) {
        // An unfilled field reaches here as `""` or `[]`; for these two commands blank is the same
        // as absent, so drop it and the branch below opens the dialog (or uses the active cell)
        // instead of the command failing on an empty name.
        let blank_key = match id {
            "insert.pivotChart" => Some("pivot"),
            "data.consolidate" => Some("sources"),
            _ => None,
        };
        if let Some(key) = blank_key
            && let Some(map) = params.as_object_mut()
            && blank_param(map.get(key))
        {
            map.remove(key);
        }
        // A menu/shortcut opens the settings first; the Print page's button submits explicitly.
        if id == "file.print" {
            if self.services.print_native.is_some() {
                self.open_backstage(backstage::Page::Print);
                return;
            }
            return self.print_now(params);
        }
        // Menu-style Export as PDF with no file named: ask where to save, like Save As does.
        // Programmatic callers use `run` and keep getting the PDF bytes back.
        if id == "file.exportPdf" && self.services.pick_save.is_some() && params.get("path").and_then(Json::as_str).is_none_or(str::is_empty) {
            return self.export_pdf_with_picker(params);
        }
        // Menu-style AutoSum on one cell proposes its formula in the editor with the range
        // pointed and selected, so a click, drag, arrow key or typing replaces it, as in Excel.
        // Programmatic callers use `run` and get the total entered.
        if id == "formulas.autoSum"
            && params.get("range").and_then(Json::as_str).is_none()
            && self.session.active().is_some_and(|d| d.selection.current().is_single())
        {
            return self.auto_sum_in_editor(params);
        }
        // Recommended Charts with no chart type named (ribbon button, keytip, command search) asks
        // which chart to insert; programmatic callers of `run` still get the first recommendation.
        if id == "insert.recommendedCharts" && params.get("type").is_none() {
            return self.open_dialog("recommendedCharts", json!({}));
        }
        // Recommended PivotTables with no suggestion applied (ribbon menu, keytip, command search)
        // lists its suggestions to choose from; programmatic callers of `run` still get the list.
        if id == "insert.recommendedPivotTables" && params.get("apply").is_none() {
            return self.open_dialog("recommendedPivotTables", json!({}));
        }
        // The Insert tab's PivotChart: with no PivotTable at the active cell the report has to be
        // chosen first (Excel's Create PivotChart); the command alone needs one to be named.
        if id == "insert.pivotChart" && params.get("pivot").is_none() && crate::pivot_pane::active_pivot(self).is_none() {
            return self.open_dialog("pivotChart", json!({}));
        }
        // Data › Consolidate opens its dialog: the command needs source ranges, so it refuses a
        // programmatic call without them.
        if id == "data.consolidate" && params.get("sources").is_none() {
            return self.open_dialog("consolidate", json!({}));
        }
        // Commands that only report data (Add-ins, Queries & Connections, Thesaurus, Custom Views)
        // show what they returned in a dialog rather than throwing it away.
        let result_dialog = match id {
            "home.addIns" => Some("addIns"),
            "data.queriesConnections" => Some("queriesConnections"),
            "review.thesaurus" => Some("thesaurus"),
            "view.customViews" => Some("customViews"),
            "automate.allScripts" => Some("allScripts"),
            // Command search runs Error Checking with no parameters: the dialog lists where the
            // errors are, instead of the generic message that only names the error codes.
            "formulas.errorChecking" => Some("errorChecking"),
            _ => None,
        };
        if let Some(name) = result_dialog.filter(|_| params.as_object().is_none_or(|m| m.is_empty())) {
            return self.open_dialog(name, json!({}));
        }
        // Switch Windows with no window named (key tip, command search) opens the View tab's
        // list to choose from; programmatic callers of `run` get the list back.
        if id == "view.switchWindows" && ["window", "doc"].iter().all(|k| params.get(*k).is_none_or(Json::is_null)) {
            self.ui.ribbon_tab = "View".into();
            self.ui.ribbon_collapsed = false;
            self.open_switch_windows = true;
            return;
        }
        // Default Zoom for New Workbooks with no percent (command search) opens the Options page,
        // where it is chosen; programmatic callers of `run` get the current value back.
        if id == "view.defaultZoom" && params.get("percent").is_none() {
            self.open_backstage(backstage::Page::Options);
            return;
        }
        // A menu-style save that would lose something asks first; programmatic callers of `run`
        // get `warnings` in the result instead.
        if matches!(id, "file.save" | "file.saveAs") && self.hold_save(SaveRequest::Command { id: id.into(), params: params.clone() }) {
            return;
        }
        match self.run(id, params) {
            // A refused cell draft already shows its own message (with the rule's title).
            Err(e) if self.message.as_ref().is_some_and(|(_, m)| *m == e) => {}
            Err(e) => self.alert(e),
            // A command that reports failures in its result (Refresh All's PivotTables) keeps what
            // worked and says what did not: the report stays stale where the refresh failed.
            Ok(result) => self.report_result_errors(id, &result),
        }
    }

    /// Shows the failures a command reported in its result. Refresh All refreshes the
    /// PivotTables it can and names the ones it could not.
    fn report_result_errors(&mut self, id: &str, result: &Json) {
        let Some(errors) = result.get("errors").and_then(Json::as_array).filter(|e| !e.is_empty()) else { return };
        let text = errors
            .iter()
            .map(|e| {
                let what = e.get("pivot").and_then(Json::as_str).unwrap_or_default();
                let why = e.get("error").and_then(Json::as_str).unwrap_or_default();
                match (what.is_empty(), why.is_empty()) {
                    (true, _) => why.to_string(),
                    (false, true) => what.to_string(),
                    (false, false) => format!("{what}: {why}"),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let title = gridcraft_engine::find_command(id).map(|c| c.label.to_string()).unwrap_or_else(|| id.to_string());
        self.follow_active_window();
        self.message = Some((title, text));
    }

    /// Runs AutoSum on the active cell without entering it (`enter: false`) and points the
    /// proposed range in the editor that opens.
    fn auto_sum_in_editor(&mut self, params: Json) {
        let mut params = if params.is_object() { params } else { json!({}) };
        if let Some(map) = params.as_object_mut() {
            map.insert("enter".into(), Json::Bool(false));
        }
        if let Err(e) = self.run("formulas.autoSum", params) {
            return self.alert(e);
        }
        if let Some(ed) = self.editor.as_mut() {
            ed.point_last_argument();
            if ed.can_point() {
                self.session.mode = gridcraft_engine::Mode::Point;
            }
        }
    }

    /// Shows a command error: a toast for an unavailable command, else a message box.
    pub(crate) fn alert(&mut self, e: String) {
        // Shown in the window the user ends up in, also after a command that switched windows.
        self.follow_active_window();
        if e.contains("is not available right now") {
            self.toast = Some((e, now_ms()));
        } else {
            self.message = Some(("GridCraft".into(), clean_error(&e)));
        }
    }

    /// UI-only commands (dialogs, view toggles that aren't saved in the file).
    fn run_ui_command(&mut self, id: &str, p: &Json) -> Option<Result<Json, String>> {
        let r = match id {
            "ui.window.minimize" => {
                self.viewport_commands.push(egui::ViewportCommand::Minimized(true));
                Ok(Json::Null)
            }
            "ui.window.maximize" => {
                let on = p.get("on").and_then(Json::as_bool).unwrap_or(true);
                self.viewport_commands.push(egui::ViewportCommand::Maximized(on));
                Ok(Json::Null)
            }
            "ui.window.close" => {
                self.viewport_commands.push(egui::ViewportCommand::Close);
                Ok(Json::Null)
            }
            "ui.window.beginResize" => {
                let Some(direction) = p.get("direction").and_then(Json::as_str).and_then(crate::parse_resize_direction) else {
                    return Some(Err("direction must be north, south, east, west, northeast, northwest, southeast, or southwest".into()));
                };
                self.viewport_commands.push(egui::ViewportCommand::BeginResize(direction));
                Ok(Json::Null)
            }
            "app.checkForUpdates" | "help.checkForUpdates" => {
                self.check_for_updates();
                Ok(Json::Null)
            }
            "data.fromClipboard" => self.import_clipboard_text(p),
            "ui.printSettings" => printing::settings(&mut self.printing, &mut self.print_pages, p, self.services.printers.as_ref()),
            "ui.printSubmit" => {
                // The Print view's page range applies unless the call names its own.
                let mut params = p.clone();
                self.print_pages.apply(&mut params);
                self.submit_print(params)
            }
            "ui.ribbonTab" => {
                self.ui.ribbon_tab = p.get("tab").and_then(Json::as_str).unwrap_or("Home").to_string();
                Ok(Json::Null)
            }
            "view.collapseRibbon" => {
                self.ui.ribbon_collapsed = !self.ui.ribbon_collapsed;
                Ok(Json::Null)
            }
            "view.expandFormulaBar" => {
                // `lines` is where a drag of the bar's bottom edge left it: one line collapses it,
                // more expands it to that height, which expanding returns to afterwards.
                if let Some(lines) = p.get("lines").and_then(Json::as_u64) {
                    let lines = usize::try_from(lines).unwrap_or(usize::MAX).clamp(1, crate::formula_bar::MAX_DRAG_LINES);
                    self.ui.formula_bar_expanded = lines > 1;
                    if lines > 1 {
                        self.ui.formula_bar_lines = lines;
                    }
                    Ok(json!({"on": self.ui.formula_bar_expanded, "lines": self.ui.formula_bar_lines}))
                } else {
                    self.ui.formula_bar_expanded = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.formula_bar_expanded);
                    Ok(json!({"on": self.ui.formula_bar_expanded}))
                }
            }
            "view.darkMode" => {
                let current = if self.ui.system_theme { self.effective_dark } else { self.ui.dark };
                self.ui.dark = p.get("on").and_then(Json::as_bool).unwrap_or(!current);
                self.ui.system_theme = false;
                Ok(json!({"on": self.ui.dark}))
            }
            "view.theme" => {
                match p.get("mode").and_then(Json::as_str) {
                    Some("system") => self.ui.system_theme = true,
                    Some(mode @ ("light" | "dark")) => {
                        self.ui.dark = mode == "dark";
                        self.ui.system_theme = false;
                    }
                    _ => return Some(Err("theme mode must be system, light, or dark".into())),
                }
                Ok(json!({"mode": self.ui.theme_mode()}))
            }
            "view.animations" => {
                self.ui.animations = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.animations);
                Ok(json!({"on": self.ui.animations}))
            }
            "view.selectionPane" => {
                // Page Layout › Arrange › Selection Pane. Which pane is open is view state, so it
                // is a UI command; `arrange.selectionPane` only lists the sheet's objects.
                let shown = self.grid.pane.as_deref() == Some("selection");
                let on = p.get("on").and_then(Json::as_bool).unwrap_or(!shown);
                if on {
                    self.grid.pane = Some("selection".to_string());
                } else if shown {
                    // Only the Selection Pane closes: another pane (Watch, Format Chart) stays open.
                    self.grid.pane = None;
                }
                Ok(json!({"on": on}))
            }
            "options.autoComplete" => {
                self.ui.autocomplete = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.autocomplete);
                Ok(json!({"on": self.ui.autocomplete}))
            }
            "options.editDirectlyInCells" => {
                self.ui.edit_directly_in_cells = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.edit_directly_in_cells);
                Ok(json!({"on": self.ui.edit_directly_in_cells}))
            }
            "options.agents" => self.agents_option(p),
            "options.highlightActiveRow" => {
                self.ui.highlight_active_row = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.highlight_active_row);
                Ok(json!({"on": self.ui.highlight_active_row}))
            }
            "view.interfaceScale" => {
                // `{"percent": 125}` or `{"percent": "auto"}`; out-of-range values are clamped.
                let percent = match p.get("percent") {
                    Some(Json::String(s)) if s.eq_ignore_ascii_case("auto") => Some(100),
                    Some(v) => v.as_f64().and_then(clamp_interface_scale),
                    None => None,
                };
                match percent {
                    Some(v) => {
                        self.ui.interface_scale = v;
                        Ok(json!({"percent": v}))
                    }
                    None => Err(format!("missing `percent` ({INTERFACE_SCALE_MIN}–{INTERFACE_SCALE_MAX}, or \"auto\")")),
                }
            }
            "app.language.set" => {
                // `{"language": "ja"}`; `code` is accepted as an alias.
                let code = p.get("language").or_else(|| p.get("code")).and_then(Json::as_str).unwrap_or("");
                match i18n::Language::parse(code) {
                    Some(l) => {
                        self.ui.language = l;
                        // Chart text is translated: cached primitives hold the old language.
                        self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
                        Ok(json!({"language": l}))
                    }
                    None => Err(format!("unknown language {code:?} (use one of {})", i18n::Language::code_list(", "))),
                }
            }
            "app.language.english" => {
                self.ui.language = i18n::Language::En;
                self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
                Ok(json!({"language": i18n::Language::En}))
            }
            "app.language.japanese" => {
                self.ui.language = i18n::Language::Ja;
                self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
                Ok(json!({"language": i18n::Language::Ja}))
            }
            "ui.quickAnalysis" => crate::quick_analysis::toggle(self, p.get("open").and_then(Json::as_bool)),
            "ui.backstage" => {
                // `{"page": "info"}` opens File › Info; `{"page": "close"}` returns to the sheet.
                match p.get("page").and_then(Json::as_str).map(str::trim) {
                    Some("close" | "none" | "") => self.backstage = None,
                    Some(id) => match backstage::Page::parse(id) {
                        Some(page) => self.open_backstage(page),
                        None => {
                            return Some(Err(format!(
                                "unknown File page {id:?} (use home, new, open, info, saveAs, print, export, options or close)"
                            )));
                        }
                    },
                    None => self.open_backstage(backstage::Page::Home),
                }
                Ok(json!({"page": self.backstage.as_ref().map(|b| b.page.id())}))
            }
            "ui.clearRecentFiles" => {
                self.ui.recent.clear();
                self.clear_recent_backstage_metadata();
                Ok(Json::Null)
            }
            "ui.dialog" => {
                let name = p.get("name").and_then(Json::as_str).unwrap_or("");
                self.open_dialog(name, p.clone());
                Ok(json!({"dialog": self.dialog.as_ref().map(|d| d.name())}))
            }
            "ui.selectionMode" => {
                // `{"mode": "extend"}` (F8), `"add"` (Shift+F8) or `"off"`; `{}` reports the mode.
                match p.get("mode").and_then(Json::as_str) {
                    Some(id) => match crate::grid::SelectionMode::parse(id) {
                        Some(mode) => self.grid.set_selection_mode(mode),
                        None => return Some(Err(format!("unknown selection mode {id:?} (use \"extend\", \"add\" or \"off\")"))),
                    },
                    None if p.get("mode").is_some_and(|v| !v.is_null()) => return Some(Err("`mode` must be \"extend\", \"add\" or \"off\"".into())),
                    None => {}
                }
                Ok(json!({"mode": self.grid.selection_mode.id()}))
            }
            "ui.pythonMode" => {
                // `{"on": true}` starts Python mode on the active cell (or switches the edit in
                // progress to it), `{"on": false}` leaves it; without `on` it switches. A start
                // that is refused (a locked cell, a cell inside a spill, hidden code) is an error
                // with the reason, not `{"on": false}`.
                let on = self.editor.as_ref().is_some_and(|e| e.python);
                let want = p.get("on").and_then(Json::as_bool).unwrap_or(!on);
                if want != on {
                    self.toggle_python_mode();
                    if want && !self.editor.as_ref().is_some_and(|e| e.python) {
                        return Some(Err(self.python_mode_refused()));
                    }
                }
                Ok(json!({"on": self.editor.as_ref().is_some_and(|e| e.python)}))
            }
            "ui.message.dismiss" => {
                self.message = None;
                Ok(Json::Null)
            }
            "ui.notice" => Ok(match &self.notice {
                Some(n) => json!({
                    "text": n.text,
                    "kind": match n.kind { NoticeKind::Warning => "warning", NoticeKind::Info => "info" },
                    "action": n.action,
                }),
                None => Json::Null,
            }),
            "ui.notice.dismiss" => {
                self.notice = None;
                Ok(Json::Null)
            }
            _ => return None,
        };
        Some(r)
    }

    /// Picks up requests commands made (dialogs, edit mode…).
    pub fn after_engine(&mut self) {
        // The requests belong to the window the command left active.
        self.follow_active_window();
        self.prune_selected_object();
        self.prune_views();
        for req in self.session.take_ui_requests() {
            match req {
                UiRequest::Dialog(name, params) => self.open_dialog(&name, params),
                UiRequest::Message(m) => self.message = Some(("GridCraft".into(), m)),
                UiRequest::EditCell(text) => {
                    let text = text.map(|text| {
                        self.session
                            .active()
                            .map(|d| formula_locale::display_template(&text, self.ui.language.formula_locale(), &d.wb, d.wb.active_sheet()))
                            .unwrap_or(text)
                    });
                    self.begin_edit(text, false);
                }
                UiRequest::InsertName(name) => dialogs::insert_name(self, &name),
                UiRequest::OpenUrl(u) => {
                    if let Some(f) = &self.services.open_url {
                        f(&u);
                    }
                }
            }
        }
        self.follow_open_draft();
    }

    /// Whether the active sheet of the active document is protected (drives the Protect/Unprotect
    /// Sheet labels and actions). While a dialog with reference boxes is open, it is the dialog's
    /// own sheet: Protect Sheet ends the pick and acts on that sheet, so the label says so too.
    pub fn active_sheet_protected(&self) -> bool {
        if let Some(protected) = self.dialog.as_ref().and_then(|d| d.home_sheet_protected(self)) {
            return protected;
        }
        self.session.active().and_then(|d| d.wb.active().map(|s| s.is_protected())).unwrap_or(false)
    }

    pub fn open_dialog(&mut self, name: &str, params: Json) {
        if let Err(e) = self.commit_text_box_edit() {
            self.message = Some(("Text Box".into(), clean_error(&e)));
            return;
        }
        // A protection action taken while a reference box picks on another sheet is for the
        // dialog's sheet: the pick ends, showing that sheet again, before the action is chosen.
        if matches!(name, "protectSheet" | "unprotectSheet")
            && let Some(mut d) = self.dialog.take()
        {
            let error =
                if d.home_sheet_deleted(self) { Some(dialogs::SHEET_DELETED.into()) } else { d.end_pick(self).err().map(|e| clean_error(&e)) };
            if let Some(error) = error {
                self.message = Some((d.title.clone(), error));
                self.dialog = Some(d);
                return;
            }
            self.dialog = Some(d);
        }
        // Every Protect Sheet entry point (ribbon menus, keytips, tab menu) becomes Unprotect Sheet
        // on a protected sheet. A sheet without a password is unprotected straight away.
        let name = if name == "protectSheet" && self.active_sheet_protected() { "unprotectSheet" } else { name };
        if name == "unprotectSheet"
            && self
                .session
                .active()
                .and_then(|d| d.wb.active())
                .and_then(|s| s.protection.as_ref())
                .is_some_and(|p| p.password.is_none() && p.legacy_password_hash.is_none())
        {
            self.run_or_alert("review.unprotectSheet", json!({}));
            return;
        }
        match name {
            "open" => {
                if let Some(start) = &self.services.open_async {
                    start();
                } else if let Some(pick) = &self.services.pick_open
                    && let Some(path) = pick()
                {
                    self.open_path(&path);
                }
            }
            // Data › Get Data: pick a text file and import it into a new sheet of the open workbook
            // (`file.open` would replace the workbook). Without a native picker, fall back to Open.
            "getData" => {
                if self.services.pick_text.is_some() {
                    if !self.commit_edit(0, 0, false, false) {
                        return;
                    }
                    if let Some(path) = self.services.pick_text.as_ref().and_then(|pick| pick()) {
                        // Keep the caller's import options (delimiter, sheet) and add the picked file.
                        let mut import = params;
                        match import.as_object_mut() {
                            Some(o) => {
                                o.insert("path".into(), json!(path));
                            }
                            None => import = json!({"path": path}),
                        }
                        self.run_or_alert("data.getData", import);
                    }
                } else {
                    self.open_dialog("open", json!({}));
                }
            }
            "saveAs" => {
                let suggested = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "Book1".into());
                if let Some(pick) = &self.services.pick_save {
                    if let Some(path) = pick(&suggested) {
                        let path = if std::path::Path::new(&path).extension().is_none() { format!("{path}.xlsx") } else { path };
                        self.run_or_alert("file.save", json!({"path": path}));
                    }
                } else if self.services.download.is_some() {
                    let save_as = params.get("saveAs").and_then(Json::as_bool).unwrap_or(true);
                    if !self.hold_save(SaveRequest::Download { save_as }) {
                        self.download_workbook("xlsx", save_as);
                    }
                }
            }
            // The notice AutoSave holds back with: Save asks what the notice says.
            "saveLoss" => self.run_or_alert("file.save", json!({})),
            // File › Options (`file.options`) and the File tab itself open the Backstage view.
            "options" => self.open_backstage(backstage::Page::Options),
            "backstage" => {
                let page = params.get("page").and_then(Json::as_str).and_then(backstage::Page::parse).unwrap_or(backstage::Page::Home);
                self.open_backstage(page);
            }
            other => self.replace_dialog(|app| dialogs::Dialog::open(app, other, params)),
        }
    }

    /// Shows the dialog `make` builds in place of the one that is open.
    pub(super) fn replace_dialog(&mut self, make: impl FnOnce(&mut SheetApp) -> Option<dialogs::Dialog>) {
        // The macro step editor stays until it closes itself (its draft, overlays and debug
        // run go with it), so another dialog can't replace it.
        if self.dialog.as_ref().is_some_and(|d| d.name == "macroEditor") {
            self.message = Some((
                "Macro".into(),
                "Close the macro step editor first: it keeps its window until it closes itself, so its steps and debug run are not lost.".into(),
            ));
            return;
        }
        // A dialog replaced while one of its reference boxes picks (a ribbon command opening
        // another dialog) first puts the sheet and selection from before picking back, as closing
        // it does.
        if let Some(mut old) = self.dialog.take() {
            // The draft was committed by the caller, so the sheet can be shown again.
            let _ = old.end_pick(self);
        }
        self.dialog = make(self);
    }

    /// Opens the File tab's Backstage view on `page`, committing a cell still being edited first
    /// (File actions work on the whole workbook). A draft that can't be committed keeps the sheet.
    pub fn open_backstage(&mut self, page: backstage::Page) {
        if !self.chrome.file_tab {
            return;
        }
        if !self.commit_edit(0, 0, false, false) {
            return;
        }
        match &mut self.backstage {
            Some(b) => b.select_page(page, true),
            None => self.backstage = Some(backstage::Backstage::new(page)),
        }
    }
}

impl SheetApp {
    /// `options.agents`: the agent settings of File › Options, the agents link's status and the
    /// launcher's switch. `{controlPort?, readRoot?, writeRoot?, whenAppClosed?}` changes and saves
    /// those settings first. Agents can't change them: their requests run confined to the agent
    /// folders, and widening those is the person's choice.
    fn agents_option(&mut self, p: &Json) -> Result<Json, String> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = p;
            Err("agents in the open window need the desktop app".into())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            const KEYS: [&str; 4] = ["controlPort", "readRoot", "writeRoot", "whenAppClosed"];
            let Some(agents) = self.agents.as_mut() else {
                return Err("agents can't use this window: it has no settings folder, or it is a nightly".into());
            };
            if let Some(unknown) = p.as_object().and_then(|o| o.keys().find(|k| !KEYS.contains(&k.as_str()))) {
                return Err(format!("unknown agent setting `{unknown}` ({})", KEYS.join(", ")));
            }
            if p.as_object().is_some_and(|o| !o.is_empty()) {
                if gridcraft_engine::file_access::current().is_some() {
                    return Err("agents can't change the agent settings: the person sets them in File › Options".into());
                }
                let mut next = serde_json::to_value(agents.settings()).map_err(|e| e.to_string())?;
                if let (Some(next), Some(given)) = (next.as_object_mut(), p.as_object()) {
                    next.extend(given.clone());
                }
                let next = serde_json::from_value(next).map_err(|e| format!("bad agent setting: {e}"))?;
                agents.set(next)?;
            }
            Ok(json!({"settings": agents.settings(), "status": agents.status(), "allowed": agents.allowed(), "mcpFlag": agents.mcp_flag()}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test app with a new workbook and default services.
    fn app() -> SheetApp {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        SheetApp::new(session, crate::Services::default())
    }

    /// Refresh All keeps the PivotTables it can refresh and names the ones it could not: a
    /// report that stays stale must not pass unnoticed.
    #[test]
    fn a_command_that_reports_failures_shows_them() {
        let mut app = app();
        app.report_result_errors("data.refreshAll", &json!({"refreshed": 1, "errors": [{"pivot": "PivotTable1", "error": "it does not fit"}]}));
        let (title, text) = app.message.clone().expect("the failure is shown");
        assert_eq!(title, "Refresh All");
        assert_eq!(text, "PivotTable1: it does not fit");
    }

    /// A command that reports no failure leaves the window quiet.
    #[test]
    fn a_command_that_reports_no_failures_says_nothing() {
        let mut app = app();
        app.report_result_errors("data.refreshAll", &json!({"refreshed": 2, "errors": []}));
        assert!(app.message.is_none(), "{:?}", app.message);
    }
}
