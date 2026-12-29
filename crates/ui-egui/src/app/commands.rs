use super::{
    INTERFACE_SCALE_MAX, INTERFACE_SCALE_MIN, Json, Notice, NoticeKind, SaveRequest, SheetApp, UiRequest, backstage, clamp_interface_scale,
    clean_error, dialogs, formula_locale, i18n, json, now_ms, printing,
};

impl SheetApp {
    /// Runs an engine command (or a UI command) and handles UI requests it makes.
    pub fn run(&mut self, id: &str, params: Json) -> Result<Json, String> {
        self.run_result(id, params).map_err(CommandError::into_message)
    }

    fn run_result(&mut self, id: &str, params: Json) -> Result<Json, CommandError> {
        let r = self.run_command_typed(id, params);
        // This copy leaves the system clipboard alone: note what it holds, so Paste can tell
        // that GridCraft's copy is newer while that text is still there.
        if matches!(id, "edit.copy" | "edit.cut") && r.is_ok() {
            self.clipboard_text_at_copy = self.system_clipboard_text();
            self.cut_text = if id == "edit.cut" { self.clipboard_text_at_copy.clone() } else { None };
        }
        r
    }

    pub(super) fn run_command(&mut self, id: &str, params: Json) -> Result<Json, String> {
        self.run_command_typed(id, params).map_err(CommandError::into_message)
    }

    fn run_command_typed(&mut self, id: &str, params: Json) -> Result<Json, CommandError> {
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
            return Err(refused.into());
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
            return r.map_err(CommandError::from);
        }
        // The macro editor's unsaved draft is part of its workbook: closing the workbook asks
        // about it first, and goes on once the editor has closed. A close asked while it is
        // asking waits for the answer, or is refused when it asks for a different close.
        if matches!(id, "file.close" | "window.close")
            && let Some(r) = crate::macro_editor::ask_before_closing(self, id, &params)
        {
            return r.map_err(CommandError::from);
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
        let r = match self.session.execute(id, params) {
            Ok(result) => Ok(result),
            Err(error) => Err(command_error(error)),
        };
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
        if id == "insert.chart"
            && let Ok(r) = &r
            && let Some(chart) = r.get("chart").and_then(Json::as_u64).and_then(|id| u32::try_from(id).ok())
        {
            self.selected_object = Some(gridcraft_engine::model::ObjRef::new(gridcraft_engine::model::ObjKind::Chart, chart));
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
        r
    }

    pub fn run_or_alert(&mut self, id: &str, params: Json) {
        // A menu/shortcut opens the settings first; the Print page's button submits explicitly.
        if id == "file.print" {
            if self.services.print_native.is_some() {
                self.open_backstage(backstage::Page::Print);
                return;
            }
            return self.print_now(params);
        }
        // Ink to Math from a menu, keytip or command search supplies the selected stroke, and is
        // refused without one; programmatic callers of `run` keep the engine's last-stroke fallback.
        let mut params = params;
        if id == "draw.inkToMath" && ["id", "points"].iter().all(|k| params.get(*k).is_none_or(Json::is_null)) {
            let Some(ink) = self.selected_ink() else {
                self.alert(self.ui.language.tr("Select an ink stroke to convert to an equation.").to_string());
                return;
            };
            if !params.is_object() {
                params = json!({});
            }
            if let Some(map) = params.as_object_mut() {
                map.insert("id".into(), json!(ink));
            }
        }
        // Desktop Ink to Math runs recognition on a worker so the window keeps repainting; the
        // prepared target is rechecked on the UI thread when the result arrives.
        #[cfg(not(target_arch = "wasm32"))]
        if id == "draw.inkToMath"
            && params.get("id").is_some_and(|v| !v.is_null())
            && params.get("points").is_none_or(Json::is_null)
            && self.session.math_recognizer().is_some()
        {
            if self.math_pending.is_some() {
                self.alert(self.ui.language.tr("Ink to Math is already running.").to_string());
                return;
            }
            let Some(recognizer) = self.session.math_recognizer().cloned() else { return };
            match self.session.prepare_ink_math(&params) {
                Ok(job) => {
                    let raster = job.raster().clone();
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let result = {
                            let status = recognizer.status();
                            if status.ready {
                                recognizer.recognize_within(&raster, None)
                            } else {
                                Err(gridcraft_engine::ink_math::MathRecognizeError::ModelNotReady {
                                    folder: status.folder_display(),
                                    problem: status.problem_text(),
                                })
                            }
                        };
                        let _ = tx.send(result);
                    });
                    #[cfg(not(target_arch = "wasm32"))]
                    let agent_roots = self.agent_input.clone();
                    self.math_pending = Some(crate::MathPending { job, rx, selected_ink: self.selected_ink(), agent_roots });
                    return;
                }
                Err(error) => {
                    self.show_command_error(id, command_error(error));
                    return;
                }
            }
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
        // Switch Windows with no window named (key tip, command search) opens the View tab's
        // list to choose from; programmatic callers of `run` get the list back.
        if id == "view.switchWindows" && ["window", "doc"].iter().all(|k| params.get(*k).is_none_or(Json::is_null)) {
            self.ui.ribbon_tab = "View".into();
            self.ui.ribbon_collapsed = false;
            self.open_switch_windows = true;
            return;
        }
        // A menu-style save that would lose something asks first; programmatic callers of `run`
        // get `warnings` in the result instead.
        if matches!(id, "file.save" | "file.saveAs") && self.hold_save(SaveRequest::Command { id: id.into(), params: params.clone() }) {
            return;
        }
        match self.run_result(id, params) {
            Ok(_) => {}
            Err(e) => self.show_command_error(id, e),
        }
    }

    fn show_command_error(&mut self, id: &str, e: CommandError) {
        // A refused cell draft already shows its own message (with the rule's title).
        if self.message.as_ref().is_some_and(|(_, m)| *m == e.message) {
            return;
        }
        // Only a menu-style call opens the Ink to Math model panel; programmatic `run` keeps
        // the typed error without changing the active dialog.
        if id == "draw.inkToMath" && e.math_panel.is_some() {
            if let Some(panel) = e.math_panel {
                self.open_dialog("inkMathModel", panel);
            }
            return;
        }
        self.alert(e.message);
    }

    /// Polls a background Ink to Math recognition. Completion runs on the UI thread and the
    /// engine rechecks the prepared workbook, sheet, selection and ink target before editing.
    pub(crate) fn poll_math_pending(&mut self) {
        let result = match self.math_pending.as_ref().map(|pending| pending.rx.try_recv()) {
            None => return,
            Some(Ok(result)) => result,
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.math_pending = None;
                self.alert(self.ui.language.tr("Ink to Math failed: the recognition worker stopped unexpectedly.").to_string());
                return;
            }
        };
        let Some(pending) = self.math_pending.take() else { return };
        self.finish_math_pending(pending, result);
    }

    /// A person's Ink to Math edit must not look like an agent's change: advance the agent
    /// baselines for the converted workbook - the queued-input snapshot and any open agent
    /// draft's snapshot - while keeping the draft's owners. An edit the agent itself triggered
    /// keeps its attribution.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn refresh_agent_snapshot_after_human_edit(
        &mut self,
        agent_roots: Option<&std::sync::Arc<gridcraft_engine::file_access::AutomationRoots>>,
    ) {
        if agent_roots.is_some() {
            return;
        }
        let Some((doc, workbook)) = self.session.active().map(|d| (d.uid, d.wb.clone())) else { return };
        let advance = |snapshot: &mut crate::WorkbookSnapshot| match snapshot.iter_mut().find(|(uid, _)| *uid == doc) {
            Some(entry) => entry.1 = workbook.clone(),
            None => snapshot.push((doc, workbook.clone())),
        };
        if self.agent_input.is_some() {
            advance(&mut self.agent_seen);
        }
        if let Some((_, before)) = self.agent_draft.as_mut() {
            advance(before);
        }
    }

    fn finish_math_pending(&mut self, pending: crate::MathPending, result: Result<String, gridcraft_engine::ink_math::MathRecognizeError>) {
        use gridcraft_engine::ink_math::MathRecognizeError;
        match result {
            Ok(latex) => {
                if pending.selected_ink.is_some() && self.selected_ink() != pending.selected_ink {
                    self.alert("Ink to Math was cancelled because the selection changed".into());
                    return;
                }
                // An agent's click keeps its write restrictions: the edit runs inside the agent's
                // folders and stays the agent's change for AutoSave.
                #[cfg(not(target_arch = "wasm32"))]
                let applied = match pending.agent_roots.clone() {
                    Some(roots) => gridcraft_engine::file_access::confine(Some(&roots), || self.session.apply_ink_math(&pending.job, &latex)),
                    None => self.session.apply_ink_math(&pending.job, &latex),
                };
                #[cfg(target_arch = "wasm32")]
                let applied = self.session.apply_ink_math(&pending.job, &latex);
                match applied {
                    Ok(_) => {
                        self.after_engine();
                        #[cfg(not(target_arch = "wasm32"))]
                        self.refresh_agent_snapshot_after_human_edit(pending.agent_roots.as_ref());
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(roots) = pending.agent_roots.clone()
                            && let Some(doc) = self.session.active().map(|d| d.uid)
                        {
                            self.agent_changed.insert(doc, roots);
                        }
                    }
                    Err(error) => self.show_command_error("draw.inkToMath", command_error(error)),
                }
            }
            Err(MathRecognizeError::ModelNotReady { folder, problem }) => {
                if !self.session.ink_math_target_is_active(&pending.job) {
                    self.alert(format!("Ink to Math could not run for the workbook it started in: {problem}"));
                    return;
                }
                match self.dialog.as_ref().map(|d| d.name()) {
                    None | Some("inkMathModel") => {
                        self.open_dialog("inkMathModel", json!({"folder": folder, "reason": problem}));
                    }
                    Some(_) => self.alert(format!("Ink to Math could not run: {problem}")),
                }
            }
            Err(MathRecognizeError::Unavailable(message)) => {
                self.alert(format!("the handwriting math recognizer is unavailable: {message}"));
            }
            Err(MathRecognizeError::Refused(message)) => {
                self.alert(format!("the handwriting math model couldn't read the ink: {message}"));
            }
        }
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
            "ui.printSettings" => printing::settings(&mut self.printing, p, self.services.printers.as_ref()),
            "ui.printSubmit" => self.submit_print(p.clone()),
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
            "options.autoComplete" => {
                self.ui.autocomplete = p.get("on").and_then(Json::as_bool).unwrap_or(!self.ui.autocomplete);
                Ok(json!({"on": self.ui.autocomplete}))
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
            "saveAs" => {
                let suggested = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "Book1".into());
                if let Some(pick) = &self.services.pick_save {
                    if let Some(path) = pick(&suggested) {
                        let path = if std::path::Path::new(&path).extension().is_none() { format!("{path}.xlsx") } else { path };
                        self.run_or_alert("file.save", json!({"path": path}));
                    }
                } else if self.services.download.is_some() && !self.hold_save(SaveRequest::Download) {
                    self.download_workbook("xlsx");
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
            Some(b) => b.page = page,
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

/// A command failure for the UI: the message to show, plus the model-panel parameters when
/// Ink to Math failed with a typed model-readiness error.
struct CommandError {
    message: String,
    math_panel: Option<Json>,
}

fn command_error(error: gridcraft_engine::EngineError) -> CommandError {
    let math_panel = match &error {
        gridcraft_engine::EngineError::MathModelMissing { folder, problem } => Some(json!({"folder": folder, "reason": problem})),
        gridcraft_engine::EngineError::MathRecognizerUnavailable { folder } => Some(json!({
            "folder": folder,
            "reason": "This host has no local handwriting math recognizer installed, so Ink to Math can't convert ink here."
        })),
        _ => None,
    };
    CommandError { message: error.to_string(), math_panel }
}

impl CommandError {
    fn into_message(self) -> String {
        self.message
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self { message, math_panel: None }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Blocking {
        entered: std::sync::mpsc::Sender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl gridcraft_engine::ink_math::MathRecognizer for Blocking {
        fn model_name(&self) -> String {
            "Blocking".into()
        }
        fn status(&self) -> gridcraft_engine::ink_math::MathModelStatus {
            gridcraft_engine::ink_math::MathModelStatus::ready("Blocking", None)
        }
        fn recognize(&self, _ink: &gridcraft_engine::ink_math::InkRaster) -> Result<String, gridcraft_engine::ink_math::MathRecognizeError> {
            let _ = self.entered.send(());
            self.release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv()
                .map_err(|_| gridcraft_engine::ink_math::MathRecognizeError::Refused("released".into()))?;
            Ok("x + y".into())
        }
    }

    #[test]
    fn a_human_worker_edit_landing_during_queued_agent_input_refreshes_the_agent_snapshot() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let services = crate::services::Services {
            math_recognizer: Some(std::sync::Arc::new(Blocking { entered: entered_tx, release: std::sync::Mutex::new(release_rx) })),
            ..Default::default()
        };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));
        let doc = app.session.active().unwrap().uid;
        let before_wb = app.session.active().unwrap().wb.clone();
        let draft_roots = gridcraft_engine::file_access::AutomationRoots::none();
        app.agent_seen = vec![(doc, before_wb.clone())];
        app.agent_draft = Some((draft_roots.clone(), vec![(doc, before_wb)]));

        // A person starts the conversion (no agent input yet).
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        entered_rx.recv_timeout(std::time::Duration::from_secs(2)).expect("worker entered recognition");

        // Agent input is queued while the worker is still running.
        app.agent_input = Some(gridcraft_engine::file_access::AutomationRoots::none());
        release_tx.send(()).unwrap();
        for _ in 0..600 {
            app.poll_math_pending();
            if app.math_pending.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.math_pending.is_none(), "worker finished");
        let after_wb = app.session.active().unwrap().wb.clone();
        assert!(Arc::ptr_eq(&app.agent_seen[0].1, &after_wb), "the person's worker edit is baselined, not the agent's");
        let (roots, before) = app.agent_draft.as_ref().expect("the open draft stays");
        assert!(Arc::ptr_eq(roots, &draft_roots), "the draft keeps its owner");
        assert!(Arc::ptr_eq(&before[0].1, &after_wb), "the draft baseline advances past the person's edit");
        assert!(!app.agent_changed.contains_key(&doc), "AutoSave does not confine the person's edit to agent folders");
    }

    #[test]
    fn a_persons_ink_to_math_edit_refreshes_the_agent_snapshot() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, crate::services::Services::default());
        let doc = app.session.active().unwrap().uid;
        let stale_wb = app.session.active().unwrap().wb.clone();
        app.session.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
        let fresh_wb = app.session.active().unwrap().wb.clone();
        assert!(!Arc::ptr_eq(&stale_wb, &fresh_wb));

        let roots = gridcraft_engine::file_access::AutomationRoots::none();
        app.agent_seen = vec![(doc, stale_wb.clone())];
        app.agent_draft = Some((roots.clone(), vec![(doc, stale_wb.clone())]));

        // No queued agent input: agent_seen stays, the open draft's baseline advances and keeps
        // its owner.
        app.refresh_agent_snapshot_after_human_edit(None);
        assert!(Arc::ptr_eq(&app.agent_seen[0].1, &stale_wb), "agent_seen is only for queued input");
        let (draft_roots, draft_before) = app.agent_draft.as_ref().expect("the draft stays");
        assert!(Arc::ptr_eq(draft_roots, &roots), "the draft keeps its owner");
        assert!(Arc::ptr_eq(&draft_before[0].1, &fresh_wb), "the draft baseline advances");

        // Queued agent input: the snapshot advances too.
        app.agent_input = Some(roots.clone());
        app.refresh_agent_snapshot_after_human_edit(None);
        assert!(Arc::ptr_eq(&app.agent_seen[0].1, &fresh_wb), "the queued-input baseline advances");

        // An edit the agent itself triggered keeps its attribution and leaves baselines alone.
        app.agent_seen = vec![(doc, stale_wb.clone())];
        app.agent_draft = Some((roots.clone(), vec![(doc, stale_wb.clone())]));
        app.refresh_agent_snapshot_after_human_edit(Some(&roots));
        assert!(Arc::ptr_eq(&app.agent_seen[0].1, &stale_wb), "an agent's own edit stays attributed");
        assert!(Arc::ptr_eq(&app.agent_draft.as_ref().unwrap().1[0].1, &stale_wb), "the agent's draft baseline stays");
    }
}
