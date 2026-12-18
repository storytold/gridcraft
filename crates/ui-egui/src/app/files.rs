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
    /// most important one (a preserved VBA project outranks, say, a skipped optional part).
    /// Kept deliberately generic: any open-time warning can reach the user this way.
    pub fn show_open_warnings(&mut self, r: &Json) {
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
        let vba: Vec<&str> = msgs.iter().copied().filter(|m| m.to_lowercase().contains("macro") || m.contains("VBA")).collect();
        if !vba.is_empty() {
            // The reader says "dropped" when the VBA project was missing or unreadable; never promise to keep it then.
            let dropped = vba.iter().any(|m| m.contains("dropped"));
            let text = if dropped {
                "This workbook's VBA macros could not be loaded and were dropped, so they will not be in the saved file. Keep the original file."
            } else {
                "This workbook contains VBA macros. GridCraft keeps them when you save as .xlsm, but does not run them."
            };
            self.notice = Some(Notice { text: text.into(), kind: NoticeKind::Warning, action: Some(("What this means".into(), "macros".into())) });
        } else {
            let text = if msgs.len() == 1 {
                msgs[0].to_string()
            } else {
                format!("{} items in this file were handled differently. First: {}", msgs.len(), msgs[0])
            };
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
        let dirty_xlsx = self.session.active().is_some_and(|d| d.is_dirty() && d.path.as_deref().is_some_and(|p| p.ends_with(".xlsx")));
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
                    let text = format!("AutoSave is on hold for this workbook. {}", losses.messages().join(" "));
                    self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("Save…".into(), "saveLoss".into())) });
                    self.held_losses.insert(uid, losses);
                }
                return;
            }
            // Ending the hold clears its notice; keep what a repeat failure needs to back off
            // and whether its warning was still on screen (not dismissed) before that.
            let previous = active
                .and_then(|(uid, revision)| self.held_save_errors.get(&uid).filter(|hold| hold.revision == revision).map(|hold| (uid, hold.clone())));
            let warning_was_shown = self.notice.as_ref().is_some_and(crate::is_save_loss_notice);
            self.end_autosave_hold();
            self.store_view_state();
            match self.session.run("file.save", json!({})) {
                Ok(_) => {}
                Err(e) => {
                    // AutoSave must not silently drop a refused save: say why it failed and
                    // offer the manual Save that shows the engine's full error.
                    let text = format!("AutoSave could not save this workbook. {}", clean_error(&e));
                    if let Some((uid, revision)) = active {
                        let repeated =
                            matches!(previous.as_ref(), Some((held_uid, hold)) if *held_uid == uid && hold.revision == revision && hold.text == text);
                        let attempts = match previous.as_ref() {
                            Some((held_uid, hold)) if *held_uid == uid && hold.revision == revision && hold.text == text => {
                                hold.attempts.saturating_add(1)
                            }
                            _ => 1,
                        };
                        let backoff_ms = (2000.0 * 2f64.powi(attempts.saturating_sub(1).min(5) as i32)).min(60_000.0);
                        self.held_save_errors
                            .insert(uid, crate::SaveErrorHold { revision, text: text.clone(), attempts, retry_at: now + backoff_ms });
                        // Wake at `retry_at` even when the window is idle: no input or event
                        // would otherwise run the logic pass that retries the save.
                        ctx.request_repaint_after(std::time::Duration::from_millis(backoff_ms as u64));
                        if !repeated || warning_was_shown {
                            self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("Save…".into(), "saveLoss".into())) });
                        }
                    }
                }
            }
        } else if self.ui.autosave && dirty_xlsx {
            // Keep checking even when no input arrives while the window is hidden.
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
    }

    /// AutoSave's hold on the active workbook lasts while AutoSave is on and the workbook has
    /// changes whose loss wasn't agreed to. When it ends, so does its notice (another notice stays),
    /// and a later hold is said again.
    fn end_autosave_hold(&mut self) {
        let Some(uid) = self.session.active().map(|d| d.uid) else { return };
        let held = self.held_losses.remove(&uid).is_some() | self.held_save_errors.remove(&uid).is_some();
        if held {
            // The hold belongs to the workbook, so its warning must clear in every window of
            // that workbook, including the ones parked behind this one.
            self.clear_save_loss_notices(uid);
        }
    }

    /// Flip AutoSave (title-bar switch / Options ▸ Save). Persisted with the other UI
    /// preferences, so it stays as the user left it across restarts (#1901).
    pub fn toggle_autosave(&mut self) {
        self.ui.autosave = !self.ui.autosave;
    }
}
