use super::{AfterSave, Json, Notice, NoticeKind, OpenWindow, SaveRequest, SheetApp, clean_error, json};
use crate::grid::AutosaveBatch;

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

    /// AutoSave: save workbooks that have an .xlsx file in batches of changes rather than after
    /// each one. A batch is saved once [`AUTOSAVE_EDITS`] changes have piled up since the last
    /// save, or [`AUTOSAVE_DELAY_MS`] after its first change, whichever comes first, so a burst of
    /// edits is saved soon and a single edit is not left unsaved for long. Every open workbook is
    /// saved at its own deadline, also one that isn't in front. This decision lives in `logic` so
    /// a hidden or logic-only frame still saves; the batch is forgotten once saved, so a forced
    /// hidden UI pass does not save the same change twice.
    pub(super) fn autosave(&mut self, ctx: &egui::Context) {
        // A workbook saved since an agent changed it is the person's again.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let session = &self.session;
            self.agent_changed.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid && d.is_dirty()));
        }
        let pending: Vec<(u64, u64)> = if self.ui.autosave {
            self.session.documents().iter().filter(|d| d.is_dirty() && d.path.as_deref().is_some_and(is_xlsx)).map(|d| (d.uid, d.revision)).collect()
        } else {
            Vec::new()
        };
        // A batch goes once its workbook is saved or closed, or while AutoSave is off.
        self.autosave_batches.retain(|uid, _| pending.iter().any(|(u, _)| u == uid));
        if !self.session.active().is_some_and(|d| pending.iter().any(|(u, _)| *u == d.uid)) {
            self.end_autosave_hold();
        }
        let now = crate::monotonic_ms();
        let mut recheck: Option<f64> = None;
        for (uid, revision) in pending {
            // A batch starts at the first unsaved change seen: that change is already in `revision`.
            let batch = *self.autosave_batches.entry(uid).or_insert(AutosaveBatch { base_revision: revision.saturating_sub(1), since: now });
            let waited = now - batch.since;
            let due = revision.saturating_sub(batch.base_revision) >= AUTOSAVE_EDITS || waited >= AUTOSAVE_DELAY_MS;
            // A failed save turns AutoSave off: the other workbooks are not tried.
            let wait = if !due {
                Some(AUTOSAVE_DELAY_MS - waited)
            } else if self.ui.autosave && self.autosave_in_window(uid) {
                Some(AUTOSAVE_RECHECK_MS)
            } else {
                None
            };
            if let Some(w) = wait {
                recheck = Some(recheck.map_or(w, |r| r.min(w)));
            }
        }
        // Keep checking even when no input arrives while the window is hidden.
        if let Some(left) = recheck {
            ctx.request_repaint_after(std::time::Duration::from_millis(left.max(AUTOSAVE_RECHECK_MS) as u64));
        }
    }

    /// Saves workbook `uid`'s due batch in its window, so a draft, notice or message is that
    /// window's, then goes back to the window that was current, without bringing either forward.
    /// Returns whether the batch still waits for a cell or text box being edited there.
    fn autosave_in_window(&mut self, uid: u64) -> bool {
        if self.session.active().is_some_and(|d| d.uid == uid) {
            return self.autosave_active_batch();
        }
        let (Some(back), Some(window)) = (self.session.active_window(), self.session.doc_window(uid)) else { return true };
        self.show_window(window);
        let shown = self.message.take();
        let waiting = self.autosave_active_batch();
        // A failed save turned AutoSave off: it is said in the window in front, which shows the
        // switch off, rather than out of sight in the workbook's own window.
        let failed = std::mem::replace(&mut self.message, shown);
        self.show_window(back);
        if let Some((title, text)) = failed {
            self.add_message(title, text);
        }
        waiting
    }

    /// Saves the active workbook's due batch. Returns whether it still waits for a cell or text
    /// box being edited, which is saved with the next batch once it is committed.
    pub(crate) fn autosave_active_batch(&mut self) -> bool {
        if self.editor.is_some() || self.text_box_editor.is_some() {
            return true;
        }
        // AutoSave never drops something on its own: it waits for a Save, which asks.
        if self.hold_autosave_for_losses() {
            return false;
        }
        // Nor does it try a file the folders it would save within don't hold. An agent's change
        // waits for the person's Save; a hold by this pass's confinement ends with the pass, so
        // it is checked again soon, also in an app left idle.
        if self.autosave_waits_for_scope() {
            #[cfg(not(target_arch = "wasm32"))]
            return !self.session.active().is_some_and(|d| self.agent_changed.contains_key(&d.uid));
            #[cfg(target_arch = "wasm32")]
            return false;
        }
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            self.autosave_batches.remove(&uid);
        }
        if let Err(e) = self.autosave_save() {
            self.autosave_failed(&e);
        }
        false
    }

    /// Whether saving the active workbook waits because the folders the save would run within are
    /// known not to hold its file: those of the agent that changed it (see [`Self::autosave_save`]),
    /// which wait for the person's Save, else those this pass runs confined to (an agent's queued
    /// input, until the pass ends, also the one that empties the queue), which wait for a pass
    /// without them. A file that can't be checked is tried, so a failure is said rather than
    /// waited on.
    fn autosave_waits_for_scope(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(d) = self.session.active()
            && let Some(path) = d.path.as_deref()
            && let Some(roots) = self.agent_changed.get(&d.uid).cloned().or_else(gridcraft_engine::file_access::current)
        {
            return roots.outside(path, gridcraft_engine::file_access::Access::Write);
        }
        false
    }

    /// Whether AutoSave holds the active workbook because saving it would drop something whose loss
    /// wasn't agreed to. The hold is said once, in a notice whose button asks about it.
    fn hold_autosave_for_losses(&mut self) -> bool {
        let losses = self.save_losses_to_ask(&SaveRequest::Command { id: "file.save".into(), params: json!({}) });
        if losses.is_empty() {
            self.end_autosave_hold();
            return false;
        }
        let uid = self.session.active().map(|d| d.uid).unwrap_or_default();
        if self.held_losses.get(&uid) != Some(&losses) {
            let text = format!("AutoSave is on hold for this workbook. {}", losses.messages().join(" "));
            self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("Save…".into(), "saveLoss".into())) });
            self.held_losses.insert(uid, losses);
        }
        true
    }

    /// Saves the active workbook for AutoSave. Changes an agent made are saved only inside its
    /// folders (an agent's edit to a workbook the person opened elsewhere waits for the person's
    /// own Save).
    fn autosave_save(&mut self) -> Result<Json, String> {
        self.store_view_state();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let roots = self.session.active().and_then(|d| self.agent_changed.get(&d.uid).cloned());
            let session = &mut self.session;
            gridcraft_engine::file_access::confine(roots.as_ref(), || session.run("file.save", json!({})))
        }
        #[cfg(target_arch = "wasm32")]
        self.session.run("file.save", json!({}))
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
    ///
    /// AutoSave saves only a workbook that already has an .xlsx file. Turning it on for one that
    /// has none (a new workbook, or a CSV or other format) first asks where to save it as .xlsx;
    /// AutoSave turns on only once that save succeeded (also when the save first asks what it
    /// would lose, and the answer saves it), and stays off when it is cancelled, so the
    /// switch never shows on for a workbook it cannot save. The switch shows
    /// [`Self::autosave_active`], so with the preference on, a workbook without a file shows it
    /// off, and clicking it asks where to save that workbook instead of turning AutoSave off.
    pub fn toggle_autosave(&mut self) {
        if self.autosave_active() {
            self.ui.autosave = false;
            return;
        }
        if !self.active_has_xlsx_file() {
            if self.services.pick_save.is_none() {
                // The web build saves by downloading a copy: there is no file to keep saving to.
                self.message = Some(("AutoSave".into(), "AutoSave needs a workbook saved to a file on this computer.".into()));
                return;
            }
            self.after_save = Some(AfterSave { autosave: true, ..AfterSave::default() });
            self.open_dialog("saveAs", json!({}));
            // A save held to ask what it would lose took the request along: its answer turns
            // AutoSave on (`save_then`).
            let asked = self.after_save.take().is_none();
            if asked || !self.active_has_xlsx_file() {
                return;
            }
        }
        self.ui.autosave = true;
    }

    /// What the title bar shows next to the AutoSave switch while it is on: "Saving…" while
    /// changes wait for their batch, "Saved" once the file has them all, and "Not saved to a
    /// file" for a workbook AutoSave cannot write to (one opened or created after AutoSave was
    /// turned on), so the switch never reads as saving work it isn't. `None` while it is off.
    pub fn autosave_status(&self) -> Option<&'static str> {
        if !self.ui.autosave {
            return None;
        }
        let d = self.session.active()?;
        Some(if !d.path.as_deref().is_some_and(is_xlsx) {
            "Not saved to a file"
        } else if d.is_dirty() {
            "Saving…"
        } else {
            "Saved"
        })
    }

    /// Whether AutoSave is saving the active workbook: the preference is on and the workbook has
    /// an .xlsx file to save to. What the AutoSave switch and the Options checkbox show.
    pub fn autosave_active(&self) -> bool {
        self.ui.autosave && self.active_has_xlsx_file()
    }

    /// Closing or quitting with AutoSave on: saves the active workbook to its .xlsx file instead
    /// of asking about its changes, as AutoSave would have a moment later. Returns whether the
    /// workbook no longer has unsaved changes; otherwise the caller asks as before. A cell or text
    /// box still being edited is committed first, so the save has it; one that can't be committed
    /// holds the close. A failed save turns AutoSave off and says why, as a failed batch does.
    pub(crate) fn autosave_before_close(&mut self) -> bool {
        if !self.autosave_active() || self.settle_drafts().is_err() {
            return false;
        }
        // Something a save would drop is asked about, as AutoSave's batches wait for it.
        if !self.save_losses_to_ask(&SaveRequest::Command { id: "file.save".into(), params: json!({}) }).is_empty() || self.autosave_waits_for_scope()
        {
            return false;
        }
        let saved = self.autosave_save();
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            self.autosave_batches.remove(&uid);
        }
        if let Err(e) = saved {
            self.autosave_failed(&e);
            return false;
        }
        self.session.active().is_some_and(|d| !d.is_dirty())
    }

    /// A batch starts at the first unsaved change, even one made before the next logic tick, so
    /// a burst of changes counts in full (see [`Self::autosave`]). Called after each command with
    /// the active workbook as it was before it. A change to a clean workbook always starts a new
    /// batch: one left from before a Save (in the same burst of commands) counted changes that
    /// are saved now.
    pub(super) fn note_autosave_change(&mut self, before: Option<(u64, u64, bool)>) {
        let Some((uid, revision, false)) = before else { return };
        if self.session.active().is_some_and(|d| d.uid == uid && d.is_dirty()) {
            self.autosave_batches.insert(uid, AutosaveBatch { base_revision: revision, since: crate::monotonic_ms() });
        }
    }

    /// Says AutoSave could not save instead of retrying silently: the switch would look on while
    /// nothing saves.
    fn autosave_failed(&mut self, e: &str) {
        self.ui.autosave = false;
        let title = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "the workbook".into());
        self.add_message("AutoSave".into(), format!("AutoSave was turned off because {title} could not be saved: {}", clean_error(e)));
    }

    /// Shows a message without dropping one still on screen: the new text goes below it.
    fn add_message(&mut self, title: String, text: String) {
        self.message = Some(match self.message.take() {
            Some((shown, before)) => (shown, format!("{before}\n\n{text}")),
            None => (title, text),
        });
    }

    /// Whether the active workbook has an .xlsx file AutoSave can write to.
    pub(super) fn active_has_xlsx_file(&self) -> bool {
        self.session.active().is_some_and(|d| d.path.as_deref().is_some_and(is_xlsx))
    }
}

/// Changes since the last save after which AutoSave saves without waiting for the delay.
pub(crate) const AUTOSAVE_EDITS: u64 = 10;
/// How long AutoSave lets the first unsaved change wait before it saves.
pub(crate) const AUTOSAVE_DELAY_MS: f64 = 30_000.0;
/// The shortest wait between AutoSave checks while a batch is pending.
const AUTOSAVE_RECHECK_MS: f64 = 1_000.0;

/// Whether `path` names an .xlsx file, whatever the case of its extension (`Book.XLSX`).
fn is_xlsx(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
