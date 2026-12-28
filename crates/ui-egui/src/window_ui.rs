//! The interface state each window keeps for itself.
//!
//! [`SheetApp`]'s per-window fields (the cell draft, dialog, Backstage view, grid gestures…) hold
//! the state of one window: the engine's active window. Every other window's state is parked in a
//! [`WindowUi`] and swapped in when that window is activated or drawn, the way the engine swaps a
//! window's selection and sheet into its workbook. So a draft, a dialog or a message stays in the
//! window it belongs to.

use gridcraft_engine::core::CellRef;

use crate::{Notice, NoticeKind, SheetApp, backstage, dialogs, editor, grid, keytips, printing, text_box};

/// One window's parked interface state (see the module docs).
#[derive(Default)]
pub struct WindowUi {
    editor: Option<editor::EditState>,
    text_box_editor: Option<text_box::EditState>,
    dialog: Option<dialogs::Dialog>,
    backstage: Option<backstage::Backstage>,
    /// File › Print's page range: each window prints its own workbook's pages.
    print_pages: printing::PageRange,
    message: Option<(String, String)>,
    toast: Option<(String, f64)>,
    notice: Option<Notice>,
    /// Whether this window's AutoSave save-error warning was dismissed (see [`SheetApp`]).
    save_warning_dismissed: bool,
    grid: grid::GridState,
    name_box: Option<String>,
    keytips: keytips::KeyTips,
    selected_object: Option<gridcraft_engine::model::ObjRef>,
    tab_run: Option<(u64, usize, u32, CellRef)>,
    open_switch_windows: bool,
    /// The ribbon tab this window shows. A contextual tab depends on this window's selection, so
    /// another window's frame must not reset it.
    ribbon_tab: String,
    /// The status bar's Ready/Enter/Edit, which follows the window's cell draft.
    mode: gridcraft_engine::Mode,
    /// A key tip's control request waiting for the frame that draws this window's ribbon.
    keytip_invoke_next: Option<&'static str>,
}

impl WindowUi {
    /// A new window's state. The last border, fill and font colour picked carry over, as they are
    /// the user's recent choices rather than the window's; so does the ribbon tab.
    fn fresh(like: &grid::GridState, ribbon_tab: &str) -> WindowUi {
        WindowUi {
            ribbon_tab: ribbon_tab.to_string(),
            grid: grid::GridState {
                last_border: like.last_border.clone(),
                last_fill: like.last_fill.clone(),
                last_font_color: like.last_font_color.clone(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

impl SheetApp {
    /// Clears path-derived recent metadata from every window while the shared history is cleared.
    pub(crate) fn clear_recent_backstage_metadata(&mut self) {
        if let Some(backstage) = self.backstage.as_mut() {
            backstage.clear_recent_metadata();
        }
        for window in self.parked.values_mut() {
            if let Some(backstage) = window.backstage.as_mut() {
                backstage.clear_recent_metadata();
            }
        }
    }

    /// Exchanges the per-window fields with `w`. Destructured in full, so a field added to
    /// [`WindowUi`] can't be left out of the swap.
    fn swap_window_ui(&mut self, w: &mut WindowUi) {
        let WindowUi {
            editor,
            text_box_editor,
            dialog,
            backstage,
            print_pages,
            message,
            toast,
            notice,
            save_warning_dismissed,
            grid,
            name_box,
            keytips,
            selected_object,
            tab_run,
            open_switch_windows,
            ribbon_tab,
            mode,
            keytip_invoke_next,
        } = w;
        std::mem::swap(&mut self.editor, editor);
        std::mem::swap(&mut self.text_box_editor, text_box_editor);
        std::mem::swap(&mut self.dialog, dialog);
        std::mem::swap(&mut self.backstage, backstage);
        std::mem::swap(&mut self.print_pages, print_pages);
        std::mem::swap(&mut self.message, message);
        std::mem::swap(&mut self.toast, toast);
        std::mem::swap(&mut self.notice, notice);
        std::mem::swap(&mut self.save_warning_dismissed, save_warning_dismissed);
        std::mem::swap(&mut self.grid, grid);
        std::mem::swap(&mut self.name_box, name_box);
        std::mem::swap(&mut self.keytips, keytips);
        std::mem::swap(&mut self.selected_object, selected_object);
        std::mem::swap(&mut self.tab_run, tab_run);
        std::mem::swap(&mut self.open_switch_windows, open_switch_windows);
        std::mem::swap(&mut self.ui.ribbon_tab, ribbon_tab);
        std::mem::swap(&mut self.session.mode, mode);
        std::mem::swap(&mut self.ui.keytip_invoke_next, keytip_invoke_next);
    }

    /// The window whose interface state is in the per-window fields.
    pub fn ui_window(&self) -> Option<u64> {
        self.ui_window
    }

    /// Brings the per-window fields in line with the engine's active window, after a command (or
    /// a script) switched windows: the previous window's state is parked, the active one's swapped
    /// in (a window never seen before starts fresh). A closed window's state is dropped.
    pub fn follow_active_window(&mut self) {
        self.sync_active_window(true);
    }

    /// The same field swap without restoring a held AutoSave warning: the per-frame swap back to
    /// the window that was already focused is not an activation, so a dismissed warning stays gone.
    fn follow_active_window_quiet(&mut self) {
        self.sync_active_window(false);
    }

    fn sync_active_window(&mut self, restore_warning: bool) {
        let active = self.session.active_window();
        // A window hidden while parked (from another window's View › Hide) isn't drawn either:
        // its waiting key tip request goes, as it does for a window hidden as it is left.
        let session = &self.session;
        for (id, parked) in &mut self.parked {
            if session.window(*id).is_some_and(|w| w.hidden) {
                parked.keytip_invoke_next = None;
            }
        }
        if active == self.ui_window {
            return;
        }
        let Some(previous) = self.ui_window else {
            // The first window: the fields are already its state.
            self.ui_window = active;
            if restore_warning {
                self.save_warning_dismissed = false;
                self.show_held_save_error();
            }
            return;
        };
        let mut outgoing = WindowUi::fresh(&self.grid, &self.ui.ribbon_tab);
        self.swap_window_ui(&mut outgoing);
        if let Some(window) = self.session.window(previous) {
            // A hidden window isn't drawn: a key tip request waiting for its next frame would
            // fire whenever it is shown again, so it goes.
            if window.hidden {
                outgoing.keytip_invoke_next = None;
            }
            self.parked.insert(previous, outgoing);
        }
        if let Some(mut incoming) = active.and_then(|w| self.parked.remove(&w)) {
            self.swap_window_ui(&mut incoming);
        }
        self.ui_window = active;
        let session = &self.session;
        self.parked.retain(|w, _| session.window(*w).is_some());
        // A new window, or the window left after closing the one that showed the warning, still
        // has to show AutoSave's refused save for this workbook and revision.
        if restore_warning {
            self.save_warning_dismissed = false;
            self.show_held_save_error();
        }
    }

    /// The workbook whose notice the current window's fields hold.
    fn current_window_doc(&self) -> Option<u64> {
        self.ui_window.and_then(|w| self.session.window(w)).map(|w| w.doc_uid).or_else(|| self.session.active().map(|d| d.uid))
    }

    /// Clears AutoSave's save-loss/save-error warning in every window of `doc`; notices about
    /// anything else stay where they are.
    pub(crate) fn clear_save_loss_notices(&mut self, doc: u64) {
        if self.current_window_doc() == Some(doc) && self.notice.as_ref().is_some_and(crate::is_save_loss_notice) {
            self.notice = None;
        }
        for (id, ui) in &mut self.parked {
            if self.session.window(*id).is_some_and(|w| w.doc_uid == doc) && ui.notice.as_ref().is_some_and(crate::is_save_loss_notice) {
                ui.notice = None;
            }
        }
    }

    /// The notice for AutoSave's save-loss/save-error warning, with its translated action label.
    pub(crate) fn save_loss_notice(&self, text: String) -> Notice {
        Notice { text, kind: NoticeKind::Warning, action: Some((self.ui.language.tr("Save…").to_string(), "saveLoss".into())) }
    }

    /// Dismisses the current window's notice. Dismissing an AutoSave warning keeps a repeated
    /// failure silent; dismissing an unrelated notice reveals the held AutoSave warning once.
    pub(crate) fn dismiss_notice(&mut self) {
        let was_save_loss = self.notice.as_ref().is_some_and(crate::is_save_loss_notice);
        self.notice = None;
        if was_save_loss {
            self.save_warning_dismissed = true;
        } else {
            self.show_held_save_error();
        }
    }

    /// Shows the held AutoSave save error in the window that just came forward, unless that
    /// window is showing a notice about something else or dismissed the warning this activation.
    fn show_held_save_error(&mut self) {
        if self.save_warning_dismissed {
            return;
        }
        let Some((uid, revision)) = self.session.active().map(|d| (d.uid, d.revision)) else { return };
        let text = if let Some(hold) = self.held_save_errors.get(&uid).filter(|hold| hold.revision == revision) {
            hold.text.clone()
        } else if let Some(losses) = self.held_losses.get(&uid) {
            let details = losses.messages().join(" ");
            self.ui.language.tr_fill("AutoSave is on hold for this workbook. {details}", &[("details", &details)])
        } else {
            return;
        };
        if self.notice.as_ref().is_some_and(|n| !crate::is_save_loss_notice(n)) {
            return;
        }
        self.notice = Some(self.save_loss_notice(text));
    }

    /// Updates the text of AutoSave save-error warnings already on screen in `doc`'s windows
    /// (current and parked) without touching another notice or re-showing a dismissed one.
    pub(crate) fn refresh_save_error_notices(&mut self, doc: u64, text: &str) {
        if self.current_window_doc() == Some(doc)
            && let Some(notice) = self.notice.as_mut()
            && crate::is_save_loss_notice(notice)
        {
            notice.text = text.to_string();
        }
        for (id, ui) in &mut self.parked {
            if self.session.window(*id).is_some_and(|w| w.doc_uid == doc)
                && let Some(notice) = ui.notice.as_mut()
                && crate::is_save_loss_notice(notice)
            {
                notice.text = text.to_string();
            }
        }
    }

    /// Activates window `id` (it becomes the most recently active) with its interface state.
    pub fn enter_window(&mut self, id: u64) {
        self.session.activate_window(id);
        self.follow_active_window();
    }

    /// Activates `id` for the per-frame draw pass without treating it as a real activation: the
    /// window fields swap, but a held AutoSave warning is not re-shown.
    pub fn enter_window_quiet(&mut self, id: u64) {
        self.session.activate_window(id);
        self.follow_active_window_quiet();
    }

    /// Makes window `id` and its interface state current while it is drawn, without changing
    /// which window counts as most recently active.
    pub fn show_window(&mut self, id: u64) {
        self.session.show_window(id);
        self.follow_active_window_quiet();
    }

    /// Puts back a dialog that was taken out of window `home`'s fields while it ran. A command
    /// run from the dialog may have switched windows meanwhile; the dialog stays in the window it
    /// was opened in (dropped if that window closed).
    pub(crate) fn return_dialog(&mut self, home: Option<u64>, d: dialogs::Dialog) {
        if home == self.ui_window {
            self.dialog = Some(d);
        } else if let Some(w) = home.and_then(|h| self.parked.get_mut(&h))
            && w.dialog.is_none()
        {
            w.dialog = Some(d);
        }
    }

    /// The window that shows the dialog `name`: the current one or a parked one. A window that has
    /// closed shows nothing, even while its parked state is still kept.
    pub(crate) fn window_with_dialog(&self, name: &str) -> Option<u64> {
        if self.dialog.as_ref().is_some_and(|d| d.name == name) {
            return self.ui_window;
        }
        self.parked
            .iter()
            .filter(|(id, w)| w.dialog.as_ref().is_some_and(|d| d.name == name) && self.session.window(**id).is_some())
            .map(|(id, _)| *id)
            .min()
    }

    /// Whether a window other than the current one has a cell or text-box draft open.
    pub fn parked_window_with_draft(&self) -> Option<u64> {
        self.parked.iter().filter(|(_, w)| w.editor.is_some() || w.text_box_editor.is_some()).map(|(id, _)| *id).min()
    }

    /// Puts an already-built conditional-format cache back into the window whose grid produced
    /// it, even when a form interaction switched windows and swapped `GridState` meanwhile.
    pub(crate) fn restore_cf_cache(
        &mut self,
        window: Option<u64>,
        cf: gridcraft_engine::cf::CfCache,
        built_from: Option<std::sync::Weak<gridcraft_engine::model::Sheet>>,
    ) {
        let cache = built_from.map(|sheet| (sheet, cf));
        match window {
            Some(w) if self.ui_window == Some(w) => self.grid.cf = cache,
            Some(w) => {
                if let Some(ui) = self.parked.get_mut(&w) {
                    ui.grid.cf = cache;
                }
            }
            None => self.grid.cf = cache,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cf_cache_returns_to_the_window_that_built_it() {
        use gridcraft_engine::cf::CfCache;
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.follow_active_window();
        app.run("view.newWindow", serde_json::json!({})).unwrap();
        let active = app.session.active_window().unwrap();
        let other = app.session.windows().iter().map(|w| w.id).find(|id| *id != active).unwrap();
        app.grid.cf = None;
        let wb = app.session.active().unwrap().wb.clone();
        let sheet = std::sync::Arc::downgrade(wb.sheets.first().unwrap());
        app.restore_cf_cache(Some(other), CfCache::new(), Some(sheet));
        assert!(app.grid.cf.is_none(), "the incoming window keeps its own cache slot");
        assert!(app.parked.get(&other).is_some_and(|ui| ui.grid.cf.is_some()), "the outgoing window gets its cache back");
    }
}
