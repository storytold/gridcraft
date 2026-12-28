use super::{Json, Notice, NoticeKind, OpenWindow, SaveRequest, SheetApp, clean_error, json};

impl SheetApp {
    /// Opens `path`; false when the workbook did not become active (failure or a pending
    /// password dialog), so a caller's dependent work must not run against the old workbook.
    pub fn open_path(&mut self, path: &str) -> bool {
        let ok = match self.run("file.open", json!({"path": path})) {
            Ok(r) => {
                self.after_open(Some(path), &r);
                true
            }
            // A password-protected workbook: ask for the password; the dialog opens it.
            Err(e) if e.contains(gridcraft_engine::io::PASSWORD_REQUIRED) => {
                self.open_dialog("openPassword", json!({"path": path}));
                false
            }
            Err(e) if e.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED) => {
                self.open_dialog("openPassword", json!({"path": path, "modify": true}));
                false
            }
            Err(e) => {
                self.message = Some(("GridCraft".into(), clean_error(&e)));
                false
            }
        };
        self.after_engine();
        ok && self.session.active().is_some_and(|d| d.path.as_deref() == Some(path) || d.open_source.as_deref() == Some(path))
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
        // Assign the label to the opened workbook before the deferred continuation (a collab.join
        // can make another workbook active).
        if let Some((pending, label)) = self.pending_doc_label.as_ref()
            && path.is_some_and(|p| p == pending.as_str())
        {
            let label = label.clone();
            self.pending_doc_label = None;
            if let Some(d) = self.session.active() {
                let uid = d.uid;
                self.doc_labels.insert(uid, label);
            }
        }
        if let Some((plugin, r)) = crate::plugin_ui::take_pending_follow(&mut self.pending_plugin_follow, path) {
            crate::plugin_ui::follow_after_open(self, &plugin, &r);
        }
        self.show_open_warnings_named(r, path);
    }

    /// Prefixes an open warning with the file it describes, so a deferred continuation that
    /// activates another workbook cannot make the notice look like it belongs to that one.
    fn with_opened(opened: Option<&str>, text: String) -> String {
        match opened {
            Some(path) if !path.is_empty() => format!("{}: {text}", path.rsplit(['/', '\\']).next().unwrap_or(path)),
            _ => text,
        }
    }

    /// Turns the `warnings` a `file.open` result carries into an info-bar notice, choosing the
    /// most important one (a preserved VBA project outranks, say, a skipped optional part).
    /// Kept deliberately generic: any open-time warning can reach the user this way.
    pub fn show_open_warnings(&mut self, r: &Json) {
        self.show_open_warnings_named(r, None);
    }

    fn show_open_warnings_named(&mut self, r: &Json, opened: Option<&str>) {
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
            if !dropped && crate::developer_ui::visible() {
                // A macro add-in is loaded: its Enable Content wording is shown by developer_ui::notice.
                self.notice = None;
                return;
            }
            let text = if dropped {
                "This workbook's VBA macros could not be loaded and were dropped, so they will not be in the saved file. Keep the original file."
                    .to_string()
            } else {
                "This workbook contains VBA macros. GridCraft keeps them when you save as .xlsm, but does not run them.".to_string()
            };
            let text = Self::with_opened(opened, text);
            self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("What this means".into(), "macros".into())) });
        } else {
            let text = if msgs.len() == 1 {
                msgs[0].to_string()
            } else {
                format!("{} items in this file were handled differently. First: {}", msgs.len(), msgs[0])
            };
            let text = Self::with_opened(opened, text);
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
                    self.show_open_warnings_named(&r, Some(&name));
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
        let dirty_xlsx = self.session.active().is_some_and(|d| {
            d.is_dirty()
                && d.path.as_deref().is_some_and(|p| {
                    let l = p.to_ascii_lowercase();
                    l.ends_with(".xlsx") || l.ends_with(".xlsm")
                })
        });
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
            self.end_autosave_hold();
            self.store_view_state();
            // Changes an agent made are saved only inside its folders (an agent's edit to a workbook
            // the person opened elsewhere waits for the person's own Save).
            #[cfg(not(target_arch = "wasm32"))]
            {
                let roots = self.session.active().and_then(|d| self.agent_changed.get(&d.uid).cloned());
                let session = &mut self.session;
                let _ = gridcraft_engine::file_access::confine(roots.as_ref(), || session.run("file.save", json!({"autosave": true})));
            }
            #[cfg(target_arch = "wasm32")]
            let _ = self.session.run("file.save", json!({"autosave": true}));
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
        if self.held_losses.remove(&uid).is_some()
            && self.notice.as_ref().is_some_and(|n| n.action.as_ref().is_some_and(|(_, dialog)| dialog == "saveLoss"))
        {
            self.notice = None;
        }
    }

    /// Flip AutoSave (title-bar switch / Options ▸ Save). Persisted with the other UI
    /// preferences, so it stays as the user left it across restarts (#1901).
    pub fn toggle_autosave(&mut self) {
        self.ui.autosave = !self.ui.autosave;
    }
}
