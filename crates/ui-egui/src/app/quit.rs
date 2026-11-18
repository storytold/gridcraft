use craft_ui::shell::embed::CloseDecision;

use super::{SaveAnswer, SheetApp, json};

impl SheetApp {
    /// The root window was asked to close (the close button, Alt+F4, the OS quitting the app): whether it closes
    /// now. A running print job holds it. With a native window per workbook the close is that window's
    /// ([`crate::doc_windows`]) unless the app is quitting. Otherwise unsaved changes hold it while they are asked
    /// about.
    pub fn close_decision(&mut self, ctx: &egui::Context) -> CloseDecision {
        if self.printing.busy() {
            return CloseDecision::Hold;
        }
        if self.allow_close {
            return CloseDecision::Close;
        }
        if self.native_windows {
            return CloseDecision::Hold;
        }
        // A cell still being edited is part of the workbook, as for File › Close.
        if !self.commit_edit(0, 0, false, false) {
            return CloseDecision::Hold;
        }
        // The macro step editor asks about its own unsaved steps and debug run first; once it has
        // closed, the window close goes on.
        if self.dialog.as_ref().is_some_and(|d| d.name == "macroEditor") {
            crate::macro_editor::request_close(self, true);
            return CloseDecision::Hold;
        }
        if !self.session.documents().iter().any(|d| d.is_dirty()) {
            return CloseDecision::Close;
        }
        match self.dialog.as_mut() {
            // Already asking about a workbook (File › Close): answering it now goes on to quit.
            Some(d) if d.name() == "saveChanges" => {
                d.values.insert("quit".into(), json!(true));
            }
            _ => self.continue_quit(ctx),
        }
        CloseDecision::Hold
    }

    /// Asks about the next unsaved workbook before quitting, in its window, or closes the app
    /// once none is left.
    pub(crate) fn continue_quit(&mut self, ctx: &egui::Context) {
        let dirty = self.session.documents().iter().find(|d| d.is_dirty()).map(|d| d.uid);
        match dirty.and_then(|uid| self.session.doc_window(uid)) {
            Some(window) => {
                // Its window comes forward (the native window too: see `doc_windows`).
                self.enter_window(window);
                let title = self.session.active().map(|d| d.display_title()).unwrap_or_default();
                self.open_dialog("saveChanges", json!({"title": title, "quit": true}));
                self.bring_forward = true;
            }
            None => {
                self.allow_close = true;
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
        }
    }

    /// Answers the Save Changes question about the active workbook (its buttons). While quitting,
    /// the next unsaved workbook is asked about once this one is answered; Cancel stops the quit.
    /// Returns whether the question is settled: Save keeps it open when the cell being edited
    /// can't be entered.
    pub fn answer_save_changes(&mut self, answer: SaveAnswer, quitting: bool, ctx: &egui::Context) -> bool {
        match answer {
            SaveAnswer::Cancel => {}
            SaveAnswer::DontSave => {
                self.run_or_alert("file.close", json!({"force": true, "document": true}));
                if quitting {
                    self.continue_quit(ctx);
                }
            }
            SaveAnswer::Save => {
                // File operations include the cell still being edited, as File › Save does.
                if !self.commit_edit(0, 0, false, false) {
                    return false;
                }
                self.run_or_alert("file.save", json!({}));
                let after = self.session.active().map(|d| (d.uid, d.is_dirty()));
                match after {
                    Some((_, false)) => {
                        self.run_or_alert("file.close", json!({"force": true, "document": true}));
                        if quitting {
                            self.continue_quit(ctx);
                        }
                    }
                    // Still dirty, with a cloud transfer in flight: a cloud save is
                    // asynchronous, so nothing has cleared the flag yet. Closing and
                    // continuing the quit wait for `poll_quit_after_save`, once
                    // `cloud::pump` sees that transfer finish, rather than happening here
                    // (where it would not) or never happening at all.
                    Some((uid, true)) if self.cloud.busy.is_some() => {
                        self.quit_after_save = Some((uid, quitting));
                    }
                    // Still dirty with nothing in flight: the save failed synchronously.
                    // Neither closing nor continuing the quit, as a failed local save
                    // already did not before this change.
                    _ => {}
                }
            }
        }
        true
    }

    /// Finishes a quit (or a lone File › Close) that `answer_save_changes` deferred because
    /// Save started a cloud transfer rather than finishing one. Called once a frame, after
    /// `cloud::pump`, so the wait ends on whichever frame that transfer stops being busy.
    pub(super) fn poll_quit_after_save(&mut self, ctx: &egui::Context) {
        let Some((uid, quitting)) = self.quit_after_save else { return };
        if self.cloud.busy.is_some() {
            // Still on the wire.
            return;
        }
        self.quit_after_save = None;
        let Some(index) = self.session.document_index(uid) else {
            // Closed, or replaced by a reload, some other way while this was waiting.
            if quitting {
                self.continue_quit(ctx);
            }
            return;
        };
        if self.session.documents()[index].is_dirty() {
            // The save was refused (a conflict, a session that expired): `cloud::pump`
            // already put the reason to the user. The document stays open with its edits,
            // and the quit does not continue, exactly as a failed local save leaves it.
            return;
        }
        // Saved. Its window becomes the active one first, the same as `continue_quit` does
        // before asking about a document, since `file.close` acts on whichever window that is
        // and the user may have switched away from this one while the transfer was running.
        if let Some(window) = self.session.doc_window(uid) {
            self.enter_window(window);
        }
        self.run_or_alert("file.close", json!({"force": true, "document": true}));
        if quitting {
            self.continue_quit(ctx);
        }
    }

    /// Quit (the macOS app menu, ⌘Q): commits every window's cell draft as Enter would, lets the
    /// macro step editor ask about its unsaved steps, then asks about each unsaved workbook in its
    /// window; Cancel on any of them stops the quit. A draft its
    /// workbook refuses stops the quit too, with its window in front and the reason shown.
    pub fn request_quit(&mut self, ctx: &egui::Context) {
        while let Some(window) = self.parked_window_with_draft() {
            self.enter_window(window);
            if self.settle_drafts().is_err() {
                return;
            }
        }
        if self.settle_drafts().is_err() {
            return;
        }
        // The macro step editor asks about its own unsaved steps and debug run first, as for the
        // window's close button, in the window it is shown in; once it has closed, the quit goes
        // on, and Cancel stops it.
        if let Some(window) = self.window_with_dialog("macroEditor") {
            if self.ui_window() != Some(window) {
                self.enter_window(window);
            }
            crate::macro_editor::request_close(self, true);
            return;
        }
        if let Some(d) = self.dialog.as_mut().filter(|d| d.name() == "saveChanges") {
            // Already asking about a workbook (File › Close): answering it goes on to quit.
            d.values.insert("quit".into(), json!(true));
            return;
        }
        self.continue_quit(ctx);
    }
}
