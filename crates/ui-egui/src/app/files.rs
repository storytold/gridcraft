use super::{Json, Notice, NoticeKind, OpenWindow, SaveRequest, SheetApp, clean_error, json};

impl SheetApp {
    pub fn open_path(&mut self, path: &str) {
        match self.run("file.open", json!({"path": path})) {
            Ok(r) => self.after_open(Some(path), &r),
            // A password-protected workbook: ask for the password; the dialog opens it.
            Err(e) if e.contains(gridcraft_engine::io::PASSWORD_REQUIRED) => self.open_dialog("openPassword", json!({"path": path})),
            Err(e) if e.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED) => {
                self.open_dialog("openPassword", json!({"path": path, "modify": true}))
            }
            Err(e) => self.message = Some(("GridCraft".into(), clean_error(&e))),
        }
        self.after_engine();
    }

    /// What follows a successful `file.open`: the workbook shows (not the Backstage), the Recent
    /// list (for a file on disk) and the open warnings notice. Shared by File › Open, the
    /// password dialog and the control channel.
    pub fn after_open(&mut self, path: Option<&str>, r: &Json) {
        self.backstage = None;
        if let Some(path) = path {
            self.ui.recent.retain(|p| p != path);
            self.ui.recent.insert(0, path.to_string());
            self.ui.recent.truncate(20);
        }
        self.show_open_warnings(r);
    }

    /// Turns the `warnings` a `file.open` result carries into an info-bar notice, choosing the
    /// most important one. The Sheets fallback advisory stays visible alongside other warnings.
    pub fn show_open_warnings(&mut self, r: &Json) {
        use gridcraft_engine::io::GOOGLE_SHEETS_ADVISORY_PREFIX as SHEETS_ADVISORY_PREFIX;
        // The opened workbook's window shows them, however it was opened (a script may have run
        // `file.open` on the session directly).
        self.follow_active_window();
        let Some(list) = r.get("warnings").and_then(Json::as_array) else {
            self.notice = None;
            return;
        };
        let msgs: Vec<&str> = list.iter().filter_map(Json::as_str).collect();
        if msgs.is_empty() {
            // A clean open clears any notice left over from the previous document.
            self.notice = None;
            return;
        }
        let sheets = msgs.iter().copied().find(|m| m.starts_with(SHEETS_ADVISORY_PREFIX));
        let vba: Vec<&str> = msgs
            .iter()
            .copied()
            .filter(|m| {
                // The Sheets advisory can include a worksheet or function name containing these words.
                !m.starts_with(SHEETS_ADVISORY_PREFIX) && (m.to_lowercase().contains("macro") || m.contains("VBA"))
            })
            .collect();
        if !vba.is_empty() {
            // The reader says "dropped" when the VBA project was missing or unreadable; never promise to keep it then.
            let dropped = vba.iter().any(|m| m.contains("dropped"));
            let text = if dropped {
                "This workbook's VBA macros could not be loaded and were dropped, so they will not be in the saved file. Keep the original file."
            } else {
                "This workbook contains VBA macros. GridCraft keeps them when you save as .xlsm, but does not run them."
            };
            let mut text = text.to_owned();
            if let Some(sheets) = sheets {
                text.push('\n');
                text.push_str(sheets);
            }
            self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("What this means".into(), "macros".into())) });
        } else {
            let mut text = if msgs.len() == 1 {
                msgs[0].to_string()
            } else {
                format!("{} items in this file were handled differently. First: {}", msgs.len(), msgs[0])
            };
            if let Some(sheets) = sheets.filter(|warning| *warning != msgs[0]) {
                text.push('\n');
                text.push_str(sheets);
            }
            self.notice = Some(Notice { text, kind: NoticeKind::Info, action: None });
        }
    }

    /// The open windows in order, for the Switch Windows lists.
    pub fn open_windows(&self) -> Vec<OpenWindow> {
        let active = self.session.active_window();
        self.session
            .windows()
            .iter()
            .filter_map(|w| {
                let d = self.session.documents().iter().find(|d| d.uid == w.doc_uid)?;
                let title = self.session.window_title(w.id)?;
                Some(OpenWindow { window: w.id, doc: d.uid, title, dirty: d.is_dirty(), active: active == Some(w.id) })
            })
            .collect()
    }

    /// Opens files that arrived asynchronously (web file picker, dropped files).
    pub(super) fn poll_async_opens(&mut self) {
        let arrived: Vec<(String, Vec<u8>)> = self
            .services
            .inbox
            .as_ref()
            .map(|i| std::mem::take(&mut *i.lock().unwrap_or_else(std::sync::PoisonError::into_inner)))
            .unwrap_or_default();
        for (name, bytes) in arrived {
            let b64 = gridcraft_engine::io::base64_encode(&bytes);
            match self.run("file.open", json!({"name": &name, "base64": &b64})) {
                // A file picked from File › Open (web) arrives here: show it, not the Backstage.
                Ok(r) => {
                    self.backstage = None;
                    self.show_open_warnings(&r);
                }
                Err(e) if e.contains(gridcraft_engine::io::PASSWORD_REQUIRED) => {
                    self.backstage = None;
                    self.open_dialog("openPassword", json!({"name": name, "base64": b64}));
                }
                Err(e) if e.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED) => {
                    self.backstage = None;
                    self.open_dialog("openPassword", json!({"name": name, "base64": b64, "modify": true}));
                }
                Err(e) => self.message = Some(("GridCraft".into(), clean_error(&e))),
            }
            self.after_engine();
        }
    }

    /// AutoSave: save workbooks that have a file shortly after they change. This decision lives in
    /// `logic` so a hidden or logic-only frame still saves; the monotonic timestamp check keeps a
    /// forced hidden UI pass from saving the same change twice.
    pub(super) fn autosave(&mut self, ctx: &egui::Context) {
        // A targeted command can leave the engine on window A while the UI fields still hold B;
        // synchronise first so a failed save's notice lands in the window that owns the workbook.
        self.follow_active_window();
        let dirty_xlsx = self.session.active().is_some_and(|d| d.is_dirty() && d.path.as_deref().is_some_and(|p| p.ends_with(".xlsx")));
        // A workbook saved since an agent changed it is the person's again.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let session = &self.session;
            self.agent_changed.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid && d.is_dirty()));
        }
        if !(self.ui.autosave && dirty_xlsx) {
            self.end_autosave_hold();
        }
        let now = crate::monotonic_ms();
        let autosave_due =
            self.ui.autosave && self.editor.is_none() && self.text_box_editor.is_none() && now - self.grid.last_autosave > 2000.0 && dirty_xlsx;
        if autosave_due {
            self.grid.last_autosave = now;
            // A failed save is retried with a backoff (2 s, 4 s, … capped at 60 s) for the
            // revision it failed on: a transient write error recovers without an edit, while an
            // unchanged workbook is not re-encoded every tick.
            let active = self.session.active().map(|d| (d.uid, d.revision));
            if let Some((uid, revision)) = active
                && let Some(hold) = self.held_save_errors.get(&uid)
                && hold.revision == revision
                && now < hold.retry_at
            {
                ctx.request_repaint_after(std::time::Duration::from_millis((hold.retry_at - now).max(1.0).ceil() as u64));
                return;
            }
            // AutoSave never drops something on its own: it waits for a Save, which asks.
            let losses = self.save_losses_to_ask(&SaveRequest::Command { id: "file.save".into(), params: json!({}) });
            if !losses.is_empty() {
                let uid = self.session.active().map(|d| d.uid).unwrap_or_default();
                if self.held_losses.get(&uid) != Some(&losses) {
                    let details = losses.messages().join(" ");
                    let text = self.ui.language.tr_fill("AutoSave is on hold for this workbook. {details}", &[("details", &details)]);
                    self.notice = Some(self.save_loss_notice(text));
                    self.held_losses.insert(uid, losses);
                }
                return;
            }
            // A loss hold is over; keep what a repeat failure needs to back off and whether the
            // window's warning is blocked by another notice. Do not clear any warning before the
            // save attempt: a failed retry must keep every other window's warning and dismissal.
            let previous = active
                .and_then(|(uid, revision)| self.held_save_errors.get(&uid).filter(|hold| hold.revision == revision).map(|hold| (uid, hold.clone())));
            let blocked_by_notice = self.notice.as_ref().is_some_and(|n| !crate::is_save_loss_notice(n));
            self.store_view_state();
            // Changes an agent made are saved only inside its folders (an agent's edit to a workbook
            // the person opened elsewhere waits for the person's own Save).
            #[cfg(not(target_arch = "wasm32"))]
            let saved = {
                let roots = self.session.active().and_then(|d| self.agent_changed.get(&d.uid).cloned());
                let session = &mut self.session;
                gridcraft_engine::file_access::confine(roots.as_ref(), || session.run("file.save", json!({})))
            };
            #[cfg(target_arch = "wasm32")]
            let saved = self.session.run("file.save", json!({}));
            match saved {
                Ok(_) => {
                    // Clear the hold and every window's save-error warning only once the save
                    // succeeded; a failed retry must keep the warnings other windows still show.
                    self.end_autosave_hold();
                }
                Err(e) => {
                    // AutoSave must not silently drop a refused save: say why it failed and
                    // offer the manual Save that shows the engine's full error.
                    let error = clean_error(&e);
                    let text = self.ui.language.tr_fill("AutoSave could not save this workbook. {error}", &[("error", &error)]);
                    if let Some((uid, revision)) = active {
                        // The loss hold, if any, is replaced by this save-error hold below.
                        self.held_losses.remove(&uid);
                        let repeated =
                            matches!(previous.as_ref(), Some((held_uid, hold)) if *held_uid == uid && hold.revision == revision && hold.text == text);
                        let attempts = match previous.as_ref() {
                            Some((held_uid, hold)) if *held_uid == uid && hold.revision == revision && hold.text == text => {
                                hold.attempts.saturating_add(1)
                            }
                            _ => 1,
                        };
                        let permanent = Self::save_error_is_permanent(&error);
                        let backoff_ms = (2000.0 * 2f64.powi(attempts.saturating_sub(1).min(5) as i32)).min(60_000.0);
                        // Start the backoff when the save *finished*, not when it started: a slow
                        // encode must not let the next input-driven tick retry at once. A budget
                        // refusal of the unchanged workbook is deterministic: keep the hold until
                        // an edit changes the revision, without re-encoding on a timer.
                        let failed_at = crate::monotonic_ms();
                        let retry_at = if permanent { f64::INFINITY } else { failed_at + backoff_ms };
                        self.held_save_errors.insert(uid, crate::SaveErrorHold { revision, text: text.clone(), attempts, retry_at });
                        if !permanent {
                            // Wake at `retry_at` even when the window is idle: no input or event
                            // would otherwise run the logic pass that retries the save.
                            ctx.request_repaint_after(std::time::Duration::from_millis(backoff_ms as u64));
                        }
                        if !repeated {
                            // A changed failure announces itself again, even in a window that
                            // dismissed the previous warning.
                            self.save_warning_dismissed = false;
                        }
                        // Never replace another notice: the held warning is shown when it closes.
                        // A repeated failure in a window that dismissed the warning stays silent;
                        // one whose warning was only pending is shown.
                        if !blocked_by_notice && !(repeated && self.save_warning_dismissed) {
                            self.notice = Some(self.save_loss_notice(text.clone()));
                        }
                        self.refresh_save_error_notices(uid, &text);
                    }
                }
            }
        } else if self.ui.autosave && dirty_xlsx {
            // Keep checking even when no input arrives while the window is hidden.
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
    }

    /// A save error that depends on the workbook representation (XLSX node budget or a dropped
    /// part) cannot succeed on the same revision; retrying needs a workbook or format change.
    /// Match only the engine's message prefixes, never the destination path a filesystem error
    /// carries (a directory named like one of these phrases is still a retryable write error).
    fn save_error_is_permanent(message: &str) -> bool {
        message.starts_with("the file is too large:")
            || (message.starts_with("the workbook's data model ") && message.contains("so saving is refused"))
    }

    /// Clears `uid`'s AutoSave holds and save-loss warnings after a successful save (including a
    /// targeted save of a background workbook), keeping unrelated notices.
    pub(super) fn clear_autosave_hold_for(&mut self, uid: u64) {
        let held = self.held_losses.remove(&uid).is_some() | self.held_save_errors.remove(&uid).is_some();
        if held {
            self.clear_save_loss_notices(uid);
        }
        if self.session.active().is_some_and(|d| d.uid == uid) {
            self.save_warning_dismissed = false;
        }
    }

    /// AutoSave's hold on the active workbook lasts while AutoSave is on and the workbook has
    /// changes whose loss wasn't agreed to. When it ends, so does its notice (another notice stays),
    /// and a later hold is said again.
    fn end_autosave_hold(&mut self) {
        let Some(uid) = self.session.active().map(|d| d.uid) else { return };
        self.clear_autosave_hold_for(uid);
        self.save_warning_dismissed = false;
    }

    /// Flip AutoSave (title-bar switch / Options ▸ Save). Persisted with the other UI
    /// preferences, so it stays as the user left it across restarts (#1901).
    pub fn toggle_autosave(&mut self) {
        self.ui.autosave = !self.ui.autosave;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_successful_manual_save_clears_the_autosave_hold_and_warning() {
        let ctx = egui::Context::default();
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-manual-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocked = dir.join("blocked.xlsx");
        std::fs::create_dir_all(&blocked).unwrap();
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
        app.ui.autosave = true;
        app.session.active_mut().unwrap().path = Some(blocked.to_string_lossy().into_owned());
        app.grid.last_autosave = crate::monotonic_ms() - 3000.0;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let uid = app.session.active().unwrap().uid;
        assert!(app.held_save_errors.contains_key(&uid));
        let copy = dir.join("copy.csv");
        app.run("file.saveAs", serde_json::json!({"path": copy.to_string_lossy()})).unwrap();
        assert!(copy.is_file());
        assert!(app.held_save_errors.contains_key(&uid), "a copy-only export keeps the hold");
        std::fs::remove_dir(&blocked).unwrap();
        app.run("file.save", serde_json::json!({})).unwrap();
        assert!(!app.held_save_errors.contains_key(&uid), "a successful manual save clears the stale autosave hold");
        assert!(app.notice.as_ref().is_none_or(|n| !n.text.contains("AutoSave could not save")), "and its save-error warning: {:?}", app.notice);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xlsx_budget_refusals_are_not_retried_without_an_edit() {
        assert!(SheetApp::save_error_is_permanent("the file is too large: sheet \"Sheet1\" would hold more than 1000000 XML nodes"));
        assert!(SheetApp::save_error_is_permanent("the workbook's data model part could not be kept (x), so saving is refused"));
        assert!(!SheetApp::save_error_is_permanent("Permission denied (os error 13)"));
        assert!(!SheetApp::save_error_is_permanent("Is a directory (os error 21)"));
        assert!(!SheetApp::save_error_is_permanent("/tmp/so saving is refused.xlsx: Is a directory (os error 21)"));
    }

    #[test]
    fn a_write_error_for_a_path_naming_a_permanent_phrase_still_retries() {
        let ctx = egui::Context::default();
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-phrase-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocked = dir.join("so saving is refused.xlsx");
        std::fs::create_dir_all(&blocked).unwrap();
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
        app.ui.autosave = true;
        app.session.active_mut().unwrap().path = Some(blocked.to_string_lossy().into_owned());
        app.grid.last_autosave = crate::monotonic_ms() - 3000.0;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let uid = app.session.active().unwrap().uid;
        assert!(
            app.held_save_errors.get(&uid).is_some_and(|hold| hold.retry_at.is_finite()),
            "the path phrase does not make the write error permanent"
        );
        std::fs::remove_dir(&blocked).unwrap();
        app.held_save_errors.get_mut(&uid).unwrap().retry_at = crate::monotonic_ms() - 1.0;
        app.grid.last_autosave = crate::monotonic_ms() - 3000.0;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(blocked.is_file(), "the transient write error retries once the path becomes writable");
        assert!(!app.session.active().unwrap().is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn google_sheets_warning_uses_the_regular_file_open_notice() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        let warning: &str = &format!(
            "{}could not be restored and may keep returning saved fallback values when inputs change. Affected cells (1 total): 'VBA macros'!A1.",
            gridcraft_engine::io::GOOGLE_SHEETS_ADVISORY_PREFIX
        );
        app.show_open_warnings(&json!({"warnings": [warning]}));
        let notice = app.notice.as_ref().unwrap();
        assert_eq!(notice.text, warning);
        assert_eq!(notice.kind, NoticeKind::Info);
        assert!(notice.action.is_none());

        let kept = "macros (VBA project) were kept but not executed";
        let dropped = "macros (VBA project) reference a missing part and were dropped";
        let other = "links to external workbooks are not supported";
        for (warnings, macro_text) in
            [(vec![warning, kept, other], "keeps them when you save as .xlsm"), (vec![dropped, warning], "could not be loaded and were dropped")]
        {
            app.show_open_warnings(&json!({"warnings": warnings}));
            let notice = app.notice.as_ref().unwrap();
            assert!(notice.text.contains(warning), "missing Sheets advisory in {:?}", notice.text);
            assert!(notice.text.contains(macro_text), "missing macro summary in {:?}", notice.text);
            assert!(!notice.text.contains(other), "unexpected warning in {:?}", notice.text);
            assert_eq!(notice.kind, NoticeKind::Warning);
            assert_eq!(notice.action.as_ref().map(|(_, action)| action.as_str()), Some("macros"));
        }
    }
}
