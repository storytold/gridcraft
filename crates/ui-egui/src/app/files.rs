use super::{AfterSave, AutosaveHold, Json, Notice, NoticeKind, OpenWindow, SaveRequest, SheetApp, clean_error, json};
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
        #[cfg(not(target_arch = "wasm32"))]
        self.settle_agent_changes();
        let pending: Vec<_> = if self.ui.autosave {
            let due = self.session.documents().iter().filter(|d| d.is_dirty() && d.path.as_deref().is_some_and(is_xlsx));
            due.map(|d| (d.uid, d.unsaved_actions(), d.unsaved_run())).collect()
        } else {
            Vec::new()
        };
        // A batch goes once its workbook is saved or closed, or while AutoSave is off.
        self.autosave_batches.retain(|uid, _| pending.iter().any(|(u, ..)| u == uid));
        if !self.session.active().is_some_and(|d| pending.iter().any(|(u, ..)| *u == d.uid)) {
            self.end_autosave_hold();
        }
        let now = crate::monotonic_ms();
        let mut recheck: Option<f64> = None;
        for (uid, actions, run) in pending {
            let batch = self.autosave_batches.entry(uid).or_insert(AutosaveBatch { run, since: now });
            // One left from before a Save, or an Undo back to the saved workbook, covered changes
            // that are saved or gone now.
            if batch.run != run {
                *batch = AutosaveBatch { run, since: now };
                // Why the earlier ones waited may be over: it is looked at again for these.
                self.autosave_holds.remove(&uid);
            }
            let waited = now - batch.since;
            let due = actions >= AUTOSAVE_EDITS || waited >= AUTOSAVE_DELAY_MS;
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
        let waiting = self.try_autosave();
        self.show_window(back);
        // A failed save turned AutoSave off: it is said in the window in front, which shows the
        // switch off, rather than out of sight in the workbook's own window.
        self.say_autosave_failed(waiting)
    }

    /// Saves the active workbook's due batch. Returns whether it still waits for a cell or text
    /// box being edited, which is saved with the next batch once it is committed.
    pub(crate) fn autosave_active_batch(&mut self) -> bool {
        let waiting = self.try_autosave();
        self.say_autosave_failed(waiting)
    }

    fn say_autosave_failed(&mut self, waiting: Result<bool, String>) -> bool {
        waiting.unwrap_or_else(|failed| {
            self.add_message("AutoSave".into(), failed);
            false
        })
    }

    /// [`Self::autosave_active_batch`], leaving it to the caller to say why a save failed.
    fn try_autosave(&mut self) -> Result<bool, String> {
        // Also in another window of the workbook: saved without it, the workbook would close as
        // having nothing to lose.
        let elsewhere = self.session.active().is_some_and(|d| self.other_window_with_draft(d.uid).is_some());
        if self.editor.is_some() || self.text_box_editor.is_some() || elsewhere {
            return Ok(true);
        }
        // AutoSave never drops something on its own: it waits for a Save, which asks.
        if self.hold_autosave() {
            return Ok(false);
        }
        // Nor does it try a file the folders this pass runs confined to don't hold. That ends with
        // the pass, so it is checked again soon, also in an app left idle.
        if self.autosave_waits_for_pass() {
            return Ok(true);
        }
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            self.autosave_batches.remove(&uid);
        }
        self.autosave_save().map_err(|e| self.autosave_failed(&e))?;
        Ok(false)
    }

    /// Whether saving the active workbook waits for this pass to end: an agent's request or its
    /// queued input runs it confined to that agent's folders (also the pass that empties the
    /// queue), and they are known not to hold the file, or aren't those of the agent that changed
    /// the workbook, since a save runs within one of the two ([`Self::autosave_save`]). A file that
    /// can't be checked is tried, so a failure is said rather than waited on.
    fn autosave_waits_for_pass(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(d) = self.session.active()
            && let Some(path) = d.path.as_deref()
            && let Some(roots) = gridcraft_engine::file_access::current()
        {
            return roots.outside(path, gridcraft_engine::file_access::Access::Write)
                || self.agent_roots(d).is_some_and(|by| !std::sync::Arc::ptr_eq(by, &roots));
        }
        false
    }

    /// Whether AutoSave leaves the active workbook to the person's own Save, because saving it would
    /// drop something whose loss wasn't agreed to, write an agent's change outside that agent's
    /// folders, or replace what another open workbook saved to the same file. The hold is said once, in a notice whose button saves (and asks about losses).
    fn hold_autosave(&mut self) -> bool {
        let Some(hold) = self.autosave_hold() else {
            self.end_autosave_hold();
            return false;
        };
        let uid = self.session.active().map(|d| d.uid).unwrap_or_default();
        if self.autosave_holds.get(&uid) != Some(&hold) {
            let why = match &hold {
                AutosaveHold::Losses(losses) => losses.messages().join(" "),
                AutosaveHold::AgentFolders => "An agent changed it, and its file is outside the agent's folders.".into(),
                AutosaveHold::SharedFile => "Another workbook is saved to the same file, and saving one replaces the other.".into(),
            };
            let text = format!("AutoSave is on hold for this workbook. {why}");
            self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some(("Save…".into(), "saveLoss".into())) });
            self.autosave_holds.insert(uid, hold);
        }
        true
    }

    /// A workbook saved since an agent changed it is the person's again, unless something can still be
    /// redone: that may be the agent's change, undone before the save.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn settle_agent_changes(&mut self) {
        let session = &self.session;
        self.agent_changed.retain(|uid, by| {
            let Some(d) = session.documents().iter().find(|d| d.uid == *uid) else { return false };
            let unsaved = d.saves == by.saves || !d.redo.is_empty();
            by.saves = d.saves;
            unsaved
        });
    }

    /// The folders of the agent whose changes to `d` aren't saved yet, if an agent made any.
    #[cfg(not(target_arch = "wasm32"))]
    fn agent_roots(&self, d: &gridcraft_engine::DocState) -> Option<&crate::AgentRoots> {
        self.agent_changed.get(&d.uid).filter(|by| by.saves == d.saves).map(|by| &by.roots)
    }

    /// Notes the other open workbooks whose file workbook `uid` was just saved to, if it was: it
    /// had been saved `saves` times before.
    pub(super) fn note_replaced_files(&mut self, uid: u64, saves: u64) {
        let documents = self.session.documents();
        self.replaced_files.retain(|uid, saves| documents.iter().any(|d| d.uid == *uid && d.saves == *saves));
        let Some(path) = documents.iter().find(|d| d.uid == uid && d.saves != saves).and_then(|d| d.path.as_deref()) else { return };
        let others = documents.iter().filter(|o| o.uid != uid && o.path.as_deref().is_some_and(|other| same_file(path, other)));
        self.replaced_files.extend(others.map(|o| (o.uid, o.saves)));
    }

    fn autosave_hold(&self) -> Option<AutosaveHold> {
        let losses = self.save_losses_to_ask(&SaveRequest::Command { id: "file.save".into(), params: json!({}) });
        if !losses.is_empty() {
            return Some(AutosaveHold::Losses(losses));
        }
        let d = self.session.active()?;
        let path = d.path.as_deref()?;
        #[cfg(not(target_arch = "wasm32"))]
        if self.agent_roots(d).is_some_and(|roots| roots.outside(path, gridcraft_engine::file_access::Access::Write)) {
            return Some(AutosaveHold::AgentFolders);
        }
        if self.replaced_files.get(&d.uid) == Some(&d.saves) {
            return Some(AutosaveHold::SharedFile);
        }
        let mut others = self.session.documents().iter().filter(|o| o.uid != d.uid).filter_map(|o| o.path.as_deref());
        others.any(|other| same_file(path, other)).then_some(AutosaveHold::SharedFile)
    }

    /// Saves the active workbook for AutoSave. Changes an agent made are saved only inside its
    /// folders (an agent's edit to a workbook the person opened elsewhere waits for the person's
    /// own Save).
    fn autosave_save(&mut self) -> Result<(), String> {
        self.store_view_state();
        let requests = self.session.ui_requests.len();
        #[cfg(not(target_arch = "wasm32"))]
        let saved = {
            let roots = self.session.active().and_then(|d| self.agent_roots(d).cloned());
            let session = &mut self.session;
            gridcraft_engine::file_access::confine(roots.as_ref(), || session.run("file.save", json!({})))
        };
        #[cfg(target_arch = "wasm32")]
        let saved = self.session.run("file.save", json!({}));
        // What the save says is about this workbook: it is shown in its window, not in whichever
        // one runs the next command.
        for request in self.session.ui_requests.split_off(requests.min(self.session.ui_requests.len())) {
            match request {
                gridcraft_engine::UiRequest::Message(text) => self.add_message("GridCraft".into(), text),
                other => self.session.ui_requests.push(other),
            }
        }
        saved.map(|_| ())
    }

    /// AutoSave's hold on the active workbook lasts while AutoSave is on, the workbook has unsaved
    /// changes and the reason stands. When it ends, so does its notice (another notice stays),
    /// and a later hold is said again.
    fn end_autosave_hold(&mut self) {
        let Some(uid) = self.session.active().map(|d| d.uid) else { return };
        if self.autosave_holds.remove(&uid).is_some()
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
            self.turn_autosave_off();
            return;
        }
        if !self.active_has_xlsx_file() {
            if self.services.pick_save.is_none() {
                // The web build saves by downloading a copy: there is no file to keep saving to.
                self.message = Some(("AutoSave".into(), "AutoSave needs a workbook saved to a file on this computer.".into()));
                return;
            }
            self.after_save = Some(AfterSave { autosave: Some(self.autosave_offs), ..AfterSave::default() });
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

    fn turn_autosave_off(&mut self) {
        self.ui.autosave = false;
        self.autosave_offs = self.autosave_offs.wrapping_add(1);
    }

    /// What the title bar shows next to the AutoSave switch while it is on: "Saving…" while
    /// changes wait for their batch, "On hold until you save" while AutoSave leaves them to the
    /// person ([`Self::hold_autosave`]), "Saved" once the file has them all, and "Not saved to a
    /// file" for a workbook AutoSave cannot write to (one opened or created after AutoSave was
    /// turned on), so the switch never reads as saving work it isn't. `None` while it is off.
    pub fn autosave_status(&self) -> Option<&'static str> {
        if !self.ui.autosave {
            return None;
        }
        let d = self.session.active()?;
        Some(if !d.path.as_deref().is_some_and(is_xlsx) {
            "Not saved to a file"
        } else if self.replaced_files.get(&d.uid) == Some(&d.saves) || d.is_dirty() && self.autosave_holds.contains_key(&d.uid) {
            // Another workbook's version is in the file now, or AutoSave leaves the changes to them.
            "On hold until you save"
        } else if d.is_dirty() || self.other_window_with_draft(d.uid).is_some() || self.editor.is_some() || self.text_box_editor.is_some() {
            // What is still being typed isn't in the file either.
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
        // A draft just committed may be an agent's: its save stays within that agent's folders.
        #[cfg(not(target_arch = "wasm32"))]
        crate::control::attribute_agent_changes(self);
        // Closing takes the workbook's other windows along: a cell or text box still being edited in
        // one would be lost unsaid.
        if self.session.active().is_some_and(|d| self.other_window_with_draft(d.uid).is_some()) {
            return false;
        }
        // Input still queued was sent for this workbook, or to an app that is still open.
        if self.synthetic.len() > usize::from(self.applying_synthetic) {
            return false;
        }
        // What AutoSave's batches wait for is asked about.
        if self.autosave_hold().is_some() || self.autosave_waits_for_pass() {
            return false;
        }
        let saved = self.autosave_save();
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            self.autosave_batches.remove(&uid);
        }
        if let Err(e) = saved {
            let failed = self.autosave_failed(&e);
            self.add_message("AutoSave".into(), failed);
            return false;
        }
        self.session.active().is_some_and(|d| !d.is_dirty())
    }

    /// Turns AutoSave off after a failed save, instead of retrying silently: the switch would look
    /// on while nothing saves. Returns what to say about it.
    fn autosave_failed(&mut self, e: &str) -> String {
        self.turn_autosave_off();
        let title = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "the workbook".into());
        format!("AutoSave was turned off because {title} could not be saved: {}", clean_error(e))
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

/// Whether saving to both paths writes the same file, however they are spelled. A save replaces a
/// link itself, not the file it leads to.
fn same_file(a: &str, b: &str) -> bool {
    use std::path::Path;
    let entry = |p: &str| {
        // A bare name is in the current folder.
        let dir = Path::new(p).parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Some((std::fs::canonicalize(dir).ok()?, Path::new(p).file_name()?.to_owned()))
    };
    let is_link = |p: &str| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    if a == b || entry(a).is_some_and(|a| entry(b) == Some(a)) {
        return true;
    }
    // Also under another case, where names ignore it.
    !is_link(a) && !is_link(b) && std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// Whether `path` names an .xlsx file, whatever the case of its extension (`Book.XLSX`).
fn is_xlsx(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A save replaces a link rather than the file it leads to, so the two don't share a file.
    #[cfg(unix)]
    #[test]
    fn a_link_and_its_target_are_different_files_to_save() {
        let dir = std::env::temp_dir().join(format!("gridcraft-same-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        std::fs::write(at("book.xlsx"), b"").unwrap();
        std::os::unix::fs::symlink(at("book.xlsx"), at("link.xlsx")).unwrap();
        assert!(same_file(&at("./book.xlsx"), &at("book.xlsx")));
        assert!(same_file(&at("./new.xlsx"), &at("new.xlsx")), "also one not written yet");
        assert!(!same_file(&at("link.xlsx"), &at("book.xlsx")));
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
