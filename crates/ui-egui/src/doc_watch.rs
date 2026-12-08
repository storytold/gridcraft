//! Open workbooks whose own file another program changes. The desktop app watches each open
//! workbook's file with craft's [`FileWatch`], off the UI thread: a workbook without unsaved
//! changes is read again in place (`file.reload`: same window and workbook id, one step Undo
//! takes back) and a toast says so; one with unsaved changes asks first, and Cancel keeps the
//! changes until the file changes again.
//!
//! - **GridCraft's own reads and writes** (open, save, a reload) are recorded with the watcher,
//!   so they never count as a change: the engine counts them for each workbook
//!   (`DocState::file_io`), and a count or a path other than the frame before's is one of them.
//!   A Save to another file or format, and a changed view, are not.
//! - **Only the workbook in front** is reloaded or asked about; a change to another open
//!   workbook's file waits until that workbook is in front.
//! - **A version that is no longer the file's** when its turn comes (a newer one was written, or
//!   the workbook was saved to another file) is dropped; the watcher reports the newer one.
//! - **A half-written file** that can't be read leaves the workbook as it is and says why; the
//!   writer's finished version is read in its turn.
//! - **Not while busy:** nothing is applied while a dialog, a message or the Backstage is open,
//!   a cell or text box is being edited, or a pointer button is down or was let go this frame.
//! - **AutoSave waits** while a change is waiting or being asked about (in any of the
//!   workbook's windows), so it doesn't write over the version the question offers.
//! - **A workbook an agent opened** is read again with that agent's folders in force
//!   ([`DocWatch::agent_opened`]), as its open was: a file that now leads outside them is not
//!   read, and the notice says why.
//! - **A path that is not a full one** is not watched.
//!
//! The web build has no files, so this module is desktop only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use craft_host::Wake;
use craft_platform::watch::{Changed, FileStamp, FileWatch};
use gridcraft_engine::file_access::{self, AutomationRoots};
use serde_json::{Value as Json, json};

use crate::{Notice, NoticeKind, SheetApp};

/// The name of the question's dialog.
pub(crate) const DIALOG: &str = "fileChanged";

/// What the app keeps for its open workbooks' files.
pub(crate) struct DocWatch {
    /// The window's context once a frame has run: the watcher's [`Wake`] repaints it.
    ctx: Arc<OnceLock<egui::Context>>,
    watch: FileWatch<u64>,
    /// Each open workbook with a full path: the path and the engine's count of its reads and
    /// writes of that file (`DocState::file_io`) it was last seen with. Another path or count
    /// means GridCraft read or wrote the file since.
    seen: HashMap<u64, (String, u64)>,
    /// Those of them whose path names a file on disk, as handed to the watcher. Looked up again
    /// when `seen` changes and while one is missing (a writer that replaces the file removes it
    /// for a moment).
    files: Vec<(u64, PathBuf)>,
    /// The watcher's thread has not been told of `seen` as it is now.
    untold: bool,
    /// New versions waiting for their workbook to be in front and the app not to be busy.
    waiting: HashMap<u64, Changed<u64>>,
    /// The workbooks an agent opened, each with that agent's folders.
    agents: HashMap<u64, Arc<AutomationRoots>>,
}

impl Default for DocWatch {
    fn default() -> Self {
        let ctx: Arc<OnceLock<egui::Context>> = Arc::default();
        let woken = Arc::clone(&ctx);
        let wake = Wake::new(move || {
            if let Some(ctx) = woken.get() {
                ctx.request_repaint();
            }
        });
        Self {
            ctx,
            watch: FileWatch::new(wake),
            seen: HashMap::new(),
            files: Vec::new(),
            untold: false,
            waiting: HashMap::new(),
            agents: HashMap::new(),
        }
    }
}

impl DocWatch {
    /// An agent whose folders are `roots` opened workbook `uid`: its file is only ever read
    /// again with those folders in force.
    pub(crate) fn agent_opened(&mut self, uid: u64, roots: Arc<AutomationRoots>) {
        self.agents.insert(uid, roots);
    }

    /// Tests: the watcher looks at the files on the caller's thread, once each frame.
    #[cfg(test)]
    pub(crate) fn inline(&mut self) {
        self.watch = FileWatch::new(Wake::none()).inline();
        self.seen.clear();
        self.files.clear();
    }
}

impl SheetApp {
    /// Each frame: tells the watcher which files to watch and acts on the versions it found.
    pub(crate) fn tick_doc_watch(&mut self, ctx: &egui::Context) {
        let w = &mut self.doc_watch;
        let _ = w.ctx.get_or_init(|| ctx.clone());
        let docs = self.session.documents();
        w.agents.retain(|uid, _| docs.iter().any(|d| d.uid == *uid));
        // A full path only: a relative one names no file of the desktop's.
        let watched = |uid: u64| docs.iter().any(|d| d.uid == uid && d.path.as_deref().is_some_and(|p| Path::new(p).is_absolute()));
        let gone: Vec<u64> = w.seen.keys().copied().filter(|uid| !watched(*uid)).collect();
        for uid in gone {
            w.seen.remove(&uid);
            w.waiting.remove(&uid);
            w.watch.forget(&uid);
            w.untold = true;
        }
        for d in docs {
            let Some(path) = d.path.as_deref().filter(|p| Path::new(p).is_absolute()) else { continue };
            if w.seen.get(&d.uid).is_some_and(|(seen, count)| seen == path && *count == d.file_io) {
                continue;
            }
            // Opened, saved or reloaded since the last frame: the file as it is now is the
            // workbook's own version, and one found before it is older than the workbook.
            w.watch.known_now(d.uid, Path::new(path));
            w.waiting.remove(&d.uid);
            w.seen.insert(d.uid, (path.to_owned(), d.file_io));
            w.untold = true;
        }
        if w.untold || w.files.len() != w.seen.len() {
            // A path that names no file on disk now is looked up again each frame until it does.
            let mut files: Vec<(u64, PathBuf)> =
                w.seen.iter().filter(|(_, (path, _))| Path::new(path).is_file()).map(|(uid, (path, _))| (*uid, path.into())).collect();
            files.sort();
            if std::mem::take(&mut w.untold) || files != w.files {
                w.watch.set(files.iter().cloned());
                w.files = files;
            }
        }
        w.watch.tick();
        for change in w.watch.take_changes() {
            w.waiting.insert(change.key, change);
        }
        // Not while a dialog may be working on the workbook, while a cell or a text box is
        // edited, or during a drag; the versions wait.
        if self.dialog.is_some()
            || self.message.is_some()
            || self.backstage.is_some()
            || self.editor.is_some()
            || self.text_box_editor.is_some()
            || ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
        {
            return;
        }
        self.file_changed();
    }

    /// The workbook in front has a new version of its file waiting: reload it, or ask first when
    /// it has unsaved changes.
    fn file_changed(&mut self) {
        let Some(d) = self.session.active() else { return };
        let (uid, dirty, title) = (d.uid, d.is_dirty(), d.display_title());
        // Asked about already, in another of its windows: the newer version waits for the answer.
        if self.asking_about_file(uid) {
            return;
        }
        let Some(change) = self.doc_watch.waiting.remove(&uid) else { return };
        // No longer the file's version: the workbook was saved elsewhere, or the file was written
        // again (the watcher reports that version next).
        if d.path.as_deref().map(Path::new) != Some(change.path.as_path()) || FileStamp::at(&change.path) != Some(change.stamp) {
            return;
        }
        if !dirty {
            let _ = self.reload_changed_file(false);
            return;
        }
        self.open_dialog(DIALOG, json!({"title": title, "doc": uid}));
        // The question could not open (a text-box draft that can't be saved): it waits.
        if !self.asking_about_file(uid) {
            self.doc_watch.waiting.insert(uid, change);
        }
    }

    /// Whether the File Changed question about workbook `uid` is open, in the window in front or
    /// in another one.
    fn asking_about_file(&self, uid: u64) -> bool {
        self.dialogs_named(DIALOG).any(|d| d.values.get("doc").and_then(Json::as_u64) == Some(uid))
    }

    /// Whether AutoSave waits for workbook `uid`: another program wrote its file, and that
    /// version is waiting or being asked about. Saving now would write over it.
    pub(crate) fn autosave_waits_for_file(&self, uid: u64) -> bool {
        self.doc_watch.waiting.contains_key(&uid) || self.asking_about_file(uid)
    }

    /// Reads the file of the workbook in front again and says so; the result is `file.reload`'s.
    /// `force` discards its unsaved changes (the question's Reload). A file that can't be read
    /// leaves the workbook as it is and says why.
    pub(crate) fn reload_changed_file(&mut self, force: bool) -> Result<Json, String> {
        let Some((uid, name, path)) = self.session.active().map(|d| (d.uid, d.display_title(), d.path.clone())) else {
            return Err("no workbook open".into());
        };
        let lang = self.ui.language;
        // The file's version before it is read: one written during the read is found as a change.
        let before = path.as_deref().map(Path::new).filter(|p| p.is_absolute()).map(|p| (p.to_path_buf(), FileStamp::at(p)));
        // A workbook an agent opened is read inside that agent's folders, as it was opened.
        let roots = self.doc_watch.agents.get(&uid).cloned();
        let result = file_access::confine(roots.as_ref(), || self.run("file.reload", json!({"force": force})));
        match &result {
            Ok(r) => {
                if let (Some((path, stamp)), Some(d)) = (before, self.session.documents().iter().find(|d| d.uid == uid)) {
                    let w = &mut self.doc_watch;
                    w.watch.known_as(uid, &path, stamp);
                    w.waiting.remove(&uid);
                    w.seen.insert(uid, (path.to_string_lossy().into_owned(), d.file_io));
                    w.untold = true;
                }
                // The new version's open warnings replace the old one's.
                self.show_open_warnings(r);
                self.toast = Some((lang.tr_fill("Reloaded {name}: it changed on disk", &[("name", name.as_str())]), crate::now_ms()));
            }
            Err(e) => {
                let error = crate::clean_error(e);
                let text = lang.tr_fill("{name} changed on disk and can't be read: {error}", &[("name", name.as_str()), ("error", error.as_str())]);
                self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: None });
            }
        }
        self.after_engine();
        result
    }
}

#[cfg(test)]
mod tests;
