//! Local source recovery only: never restores consent, VM state, handles or execution.
use super::{
    Action, BTreeMap, BTreeSet, BreakpointOptions, Buffer, Draft, Kind, MAX_MODULES, MAX_SOURCE, MAX_TABS, Page, SheetApp, Snapshot, State, design,
    document_target, valid_name,
};
use gridcraft_engine::Session;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const LIMIT: usize = 8 << 20;
const MAX_DOCUMENTS: usize = 8;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tab {
    name: String,
    kind: String,
    source: String,
    saved: Option<String>,
    caret: Option<usize>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    module: String,
    line: u32,
    condition: String,
    hit_count: u32,
    enabled: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Archive {
    path: String,
    tabs: Vec<Tab>,
    active: usize,
    bases: BTreeMap<String, String>,
    points: Vec<Point>,
    watches: Vec<String>,
    break_on_error: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    documents: Vec<Archive>,
}
pub(super) struct Store {
    path: PathBuf,
    last_attempt: f64,
    written: Option<Vec<u8>>,
}

fn error() -> String {
    "Invalid or oversized VBA editor recovery file".into()
}
pub(super) fn path(path: &str) -> Option<String> {
    if path.len() > 4096 || path.contains('\0') {
        return None;
    }
    let p = Path::new(path).canonicalize().ok()?;
    if !p.is_file() {
        return None;
    }
    let s = p.to_str()?.to_owned();
    if s.len() > 4096 {
        return None;
    }
    Some(if cfg!(windows) { s.to_lowercase() } else { s })
}
impl Archive {
    fn validate(&self) -> Result<(), String> {
        if self.path.is_empty()
            || self.path.len() > 4096
            || self.path.contains('\0')
            || !Path::new(&self.path).is_absolute()
            || self.tabs.len() > MAX_TABS
            || self.active >= self.tabs.len().max(1)
            || self.bases.len() > MAX_MODULES
            || self.points.len() > 256
            || self.watches.len() > 64
            || !matches!(self.break_on_error.as_str(), "none" | "all" | "unhandled")
        {
            return Err(error());
        }
        let mut names = BTreeSet::new();
        for t in &self.tabs {
            if !valid_name(&t.name)
                || Kind::parse(&t.kind).is_none()
                || t.source.len() > MAX_SOURCE
                || t.saved.as_ref().is_some_and(|s| s.len() > MAX_SOURCE)
                || !names.insert(t.name.to_lowercase())
                || t.caret.is_some_and(|c| c > t.source.chars().count())
            {
                return Err(error());
            }
        }
        if self.bases.iter().any(|(name, source)| !valid_name(name) || source.len() > MAX_SOURCE) {
            return Err(error());
        }
        let mut points = BTreeSet::new();
        if self.points.iter().any(|p| {
            !valid_name(&p.module)
                || p.line == 0
                || p.line > 1_048_576
                || p.hit_count == 0
                || p.hit_count > 1_000_000
                || p.condition.len() > 1024
                || p.condition.contains(['\r', '\n', '\0'])
                || !self.bases.contains_key(&p.module)
                || !points.insert((p.module.to_lowercase(), p.line))
        }) {
            return Err(error());
        }
        if self.watches.iter().any(|w| w.is_empty() || w.len() > 1024 || w.contains(['\r', '\n', '\0'])) {
            return Err(error());
        }
        Ok(())
    }
    fn capture(path: String, draft: &Draft) -> Result<Self, String> {
        // Reject oversized source before cloning it. An editor may have many
        // workbooks open; the backup's file cap must also bound temporary memory.
        let text =
            draft.buffers.iter().fold(path.len(), |n, b| n.saturating_add(b.source.len()).saturating_add(b.saved.as_ref().map_or(0, String::len)));
        if draft.buffers.len() > MAX_TABS
            || text > LIMIT
            || draft.breakpoints.len() > 256
            || draft.watches.len() > 64
            || draft.watches.iter().any(|w| w.len() > 1024)
        {
            return Err(error());
        }
        let tabs = draft
            .buffers
            .iter()
            .map(|b| Tab {
                name: b.name.clone(),
                kind: b.kind.as_str().into(),
                source: b.source.clone(),
                saved: b.saved.clone(),
                caret: Some(b.caret.unwrap_or_else(|| {
                    let start = super::debugger::line_start(&b.source, b.position.0);
                    start + b.source.chars().skip(start).take_while(|c| *c != '\n').take(b.position.1.saturating_sub(1)).count()
                })),
            })
            .collect();
        let mut a = Self {
            path,
            tabs,
            active: draft.active,
            bases: BTreeMap::new(),
            points: Vec::new(),
            watches: draft.watches.clone(),
            break_on_error: draft.break_on_error.clone(),
        };
        for (name, line) in draft.breakpoints.iter().take(257) {
            let Some(m) = draft.modules.iter().find(|m| m.name.eq_ignore_ascii_case(name)) else { continue };
            if !a.bases.contains_key(name) && a.text_size().saturating_add(m.source.len()) > LIMIT {
                return Err(error());
            }
            a.bases.insert(name.clone(), m.source.clone());
            let options = draft.breakpoint_options.get(&(name.clone(), *line));
            a.points.push(Point {
                module: name.clone(),
                line: *line,
                condition: options.map(|o| o.condition.clone()).unwrap_or_default(),
                hit_count: options.map(|o| o.hit_count).unwrap_or(1),
                enabled: options.is_none_or(|o| o.enabled),
            });
        }
        a.validate()?;
        if a.text_size() > LIMIT {
            return Err(error());
        }
        Ok(a)
    }
    fn text_size(&self) -> usize {
        let mut n =
            self.tabs.iter().fold(self.path.len(), |n, t| n.saturating_add(t.source.len()).saturating_add(t.saved.as_ref().map_or(0, String::len)));
        for s in self.bases.values().chain(self.watches.iter()).chain(self.points.iter().map(|p| &p.condition)) {
            n = n.saturating_add(s.len());
        }
        n
    }
}

impl State {
    pub(super) fn load_recovery(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > LIMIT {
            return Err(error());
        }
        let file: File = serde_json::from_slice(bytes).map_err(|_| error())?;
        if file.version != 1 || file.documents.len() > MAX_DOCUMENTS {
            return Err(error());
        }
        let mut archives = BTreeMap::new();
        for a in file.documents {
            a.validate()?;
            if archives.insert(a.path.clone(), a).is_some() {
                return Err(error());
            }
        }
        self.archives = archives;
        Ok(())
    }
    pub(in crate::vba_ui) fn configure_recovery(&mut self, path: PathBuf) -> Result<(), String> {
        // On failure leave the store disabled so an unreadable backup is not overwritten.
        self.store = None;
        let file = match std::fs::File::open(&path) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        if let Some(file) = file {
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || meta.len() > LIMIT as u64 {
                return Err(error());
            }
            let mut bytes = Vec::new();
            file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            self.load_recovery(&bytes)?;
        }
        self.store = Some(Store { path, last_attempt: f64::NEG_INFINITY, written: None });
        Ok(())
    }
    pub(super) fn recovery_bytes(&mut self, session: &Session) -> Result<Vec<u8>, String> {
        let mut archives = self.archives.clone();

        for doc in session.documents() {
            let Some(draft) = self.docs.get(&doc.uid) else { continue };
            // Untitled workbooks need a separate recovery chooser; never bind by title or uid.
            let Some(key) = doc.path.as_deref().and_then(path) else { continue };
            if draft.pending_recovery.is_some() {
                continue;
            }

            if draft.buffers.iter().all(Buffer::untouched_template) && draft.breakpoints.is_empty() && draft.watches.is_empty() {
                archives.remove(&key);
                continue;
            }
            if !archives.contains_key(&key) && archives.len() >= MAX_DOCUMENTS {
                return Err("VBA recovery supports eight saved workbooks; the previous backup was kept".into());
            }
            let archive = Archive::capture(key.clone(), draft)?;
            archives.insert(key, archive);
            if archives.values().fold(0usize, |n, a| n.saturating_add(a.text_size())) > LIMIT {
                return Err("VBA recovery exceeds 8 MiB; the previous backup was kept".into());
            }
        }
        if archives.len() > MAX_DOCUMENTS {
            return Err("VBA recovery supports eight saved workbooks; the previous backup was kept".into());
        }
        let selected: Vec<Archive> = archives.into_values().collect();
        let bytes = serde_json::to_vec(&File { version: 1, documents: selected.clone() }).map_err(|e| e.to_string())?;
        if bytes.len() > LIMIT {
            return Err("VBA recovery exceeds 8 MiB; the previous backup was kept".into());
        }
        self.archives = selected.into_iter().map(|a| (a.path.clone(), a)).collect();
        Ok(bytes)
    }
    pub(in crate::vba_ui) fn flush_recovery(&mut self, session: &Session, force: bool) -> Result<(), String> {
        let Some(store) = &mut self.store else { return Ok(()) };
        let now = crate::monotonic_ms();
        if !force && now - store.last_attempt < 2000. {
            return Ok(());
        }
        store.last_attempt = now;
        let destination = store.path.clone();
        let bytes = self.recovery_bytes(session)?;
        if self.store.as_ref().and_then(|s| s.written.as_deref()) == Some(bytes.as_slice()) {
            return Ok(());
        }
        write_atomic(&destination, &bytes)?;
        if let Some(store) = &mut self.store {
            store.written = Some(bytes);
        }
        Ok(())
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("Recovery path has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })()
    .map_err(|e: std::io::Error| e.to_string());
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

pub(super) fn restore(app: &SheetApp, draft: &mut Draft) -> Result<(), String> {
    if draft.buffers.iter().any(|b| b.dirty() && !b.untouched_template())
        || draft.designs.values().any(design::Draft::dirty)
        || !draft.designer.is_empty() && draft.designer_saved.as_deref() != Some(&draft.designer)
    {
        return Err("Save or discard current editor drafts before recovering another session".into());
    }
    let archive = draft.pending_recovery.as_ref().ok_or("No editor recovery is available")?;
    archive.validate()?;
    let mut buffers = Vec::new();
    for (i, t) in archive.tabs.iter().enumerate() {
        let kind = Kind::parse(&t.kind).ok_or_else(error)?;
        let target = if kind == Kind::Document { document_target(app, &t.name) } else { None };
        let fresh = draft.modules.iter().find(|m| m.name.eq_ignore_ascii_case(&t.name));
        let conflict = fresh.map(|m| (&m.source, m.kind)) != t.saved.as_ref().map(|s| (s, kind)) || kind == Kind::Document && target.is_none();
        buffers.push(Buffer {
            key: (i + 1) as u64,
            name: t.name.clone(),
            kind,
            target,
            source: t.source.clone(),
            saved: t.saved.clone(),
            conflict,
            caret: t.caret,
            position: (1, 1),
            completion: Default::default(),
        });
    }
    draft.breakpoints.clear();
    draft.breakpoint_options.clear();
    for p in &archive.points {
        let unchanged = draft
            .modules
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(&p.module))
            .is_some_and(|m| archive.bases.get(&p.module) == Some(&m.source) && m.executable.binary_search(&p.line).is_ok());
        if unchanged {
            let key = (p.module.clone(), p.line);
            draft.breakpoints.insert(key.clone());
            draft.breakpoint_options.insert(key, BreakpointOptions { condition: p.condition.clone(), hit_count: p.hit_count, enabled: p.enabled });
        }
    }
    draft.active = archive.active;
    draft.buffers = buffers;
    draft.next_tab = draft.buffers.len() as u64 + 1;
    draft.watches = archive.watches.clone();
    draft.break_on_error = archive.break_on_error.clone();
    draft.page = Page::Code;
    draft.pending_recovery = None;
    draft.record("Recovery", "Editor source recovered. Review conflicts and save modules explicitly; macros remain subject to workbook consent.");
    Ok(())
}

pub(super) fn banner(ui: &mut egui::Ui, draft: &Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let Some(a) = &draft.pending_recovery else { return };
    let t = crate::theme::Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.notice_warn_bg).inner_margin(6.).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} ({})", snap.language.tr("Saved editor session available"), a.tabs.len()));
            if ui.add_enabled(!snap.busy, egui::Button::new(snap.language.tr("Recover editor session"))).clicked() {
                *action = Some(Action::Recover);
            }
            if ui.add_enabled(!snap.busy, egui::Button::new(snap.language.tr("Discard recovery"))).clicked() {
                *action = Some(Action::DiscardRecovery);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vba_ui::editor::Module;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    pub(super) struct Temp(PathBuf);
    impl Temp {
        pub(super) fn new() -> Self {
            let p = std::env::temp_dir().join(format!("gridcraft-v25-recovery-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn draft() -> Draft {
        let source = "Sub Main()\nRange(\"A1\").Value=1\nEnd Sub";
        let m = Module {
            name: "Entry".into(),
            kind: Kind::Standard,
            source: source.into(),
            procedures: vec![],
            executable: vec![2],
            symbols: vec![],
            symbols_truncated: false,
        };
        let mut d = Draft { modules: vec![m], ..Default::default() };
        d.buffers.clear();
        d.open("Entry", Kind::Standard, None).unwrap();
        d.breakpoints.insert(("Entry".into(), 2));
        d.watches = vec!["total".into()];
        d
    }
    fn archive() -> Archive {
        Archive::capture(std::env::temp_dir().join("recovery-book.xlsm").to_str().unwrap().into(), &draft()).unwrap()
    }
    fn bytes(a: Archive) -> Vec<u8> {
        serde_json::to_vec(&File { version: 1, documents: vec![a] }).unwrap()
    }
    #[test]
    fn closing_the_last_tab_preserves_watches_and_breakpoints() {
        let mut d = draft();
        d.buffers.clear();
        let mut a = Archive::capture(archive().path, &d).unwrap();
        assert!(a.tabs.is_empty());
        assert_eq!(a.watches, d.watches);
        assert_eq!(a.points.len(), 1);
        assert!(State::default().load_recovery(&bytes(a.clone())).is_ok());
        a.active = 1;
        assert!(State::default().load_recovery(&bytes(a)).is_err());
    }
    #[test]
    fn recovery_schema_is_bounded_and_rejected_load_is_atomic() {
        let mut large = draft();
        for i in 0..10 {
            large.open(&format!("Extra{i}"), Kind::Standard, None).unwrap();
            large.active_mut().unwrap().source = "x".repeat(MAX_SOURCE);
        }
        assert!(Archive::capture(std::env::temp_dir().join("large.xlsm").to_str().unwrap().into(), &large).is_err());
        let good = bytes(archive());
        let mut state = State::default();
        state.load_recovery(&good).unwrap();
        let before = serde_json::to_value(state.archives.values().collect::<Vec<_>>()).unwrap();
        let mut malformed = Vec::new();
        let mut a = archive();
        a.tabs[0].source = "x".repeat(MAX_SOURCE + 1);
        malformed.push(bytes(a));
        let mut a = archive();
        a.tabs.push(a.tabs[0].clone());
        malformed.push(bytes(a));
        let mut a = archive();
        a.tabs[0].caret = Some(usize::MAX);
        malformed.push(bytes(a));
        let mut a = archive();
        a.points[0].line = 0;
        malformed.push(bytes(a));
        let mut a = archive();
        a.watches = vec!["x".repeat(1025)];
        malformed.push(bytes(a));
        let mut a = archive();
        a.path = "relative.xlsm".into();
        malformed.push(bytes(a));
        malformed.extend([
            vec![b'x'; LIMIT + 1],
            b"{\"version\":2,\"documents\":[]}".to_vec(),
            b"{\"version\":1,\"documents\":[],\"execute\":true}".to_vec(),
        ]);
        for bad in malformed {
            assert!(state.load_recovery(&bad).is_err());
            assert_eq!(serde_json::to_value(state.archives.values().collect::<Vec<_>>()).unwrap(), before);
        }
    }
    #[test]
    fn restore_keeps_unsaved_source_and_marks_changed_or_deleted_bases() {
        let mut app = SheetApp::new(Session::new(), Default::default());
        app.session.new_workbook();
        let mut a = archive();
        a.tabs[0].source.push_str("\n' rascunho ç");
        a.tabs[0].caret = Some(4);
        let mut d = draft();
        d.pending_recovery = Some(a.clone());
        restore(&app, &mut d).unwrap();
        assert!(d.active().unwrap().dirty());
        assert!(!d.active().unwrap().conflict);
        assert_eq!(d.active().unwrap().source, a.tabs[0].source);
        assert_eq!(d.active().unwrap().caret, Some(4));
        assert!(d.breakpoints.contains(&("Entry".into(), 2)));
        assert_eq!(d.watches, vec!["total"]);
        for changed in [true, false] {
            let mut d = draft();
            if changed {
                d.modules[0].source.push_str("\n' external");
            } else {
                d.modules.clear();
            }
            d.pending_recovery = Some(a.clone());
            restore(&app, &mut d).unwrap();
            assert!(d.active().unwrap().conflict);
            assert!(d.breakpoints.is_empty());
        }
        assert!(app.session.active().unwrap().wb.vba_project.is_none());
        assert!(app.session.vba.runtime.is_empty());
    }
    #[test]
    fn restore_does_not_overwrite_current_dirty_source() {
        let mut app = SheetApp::new(Session::new(), Default::default());
        app.session.new_workbook();
        let mut d = draft();
        d.active_mut().unwrap().source.push_str("\n' current");
        let before = d.active().unwrap().source.clone();
        d.pending_recovery = Some(archive());
        assert!(restore(&app, &mut d).is_err());
        assert_eq!(d.active().unwrap().source, before);
        assert!(d.pending_recovery.is_some());
    }
    #[test]
    fn disk_recovery_roundtrips_without_uid_reuse_and_bad_file_is_kept() {
        let temp = Temp::new();
        let book = temp.0.join("book.xlsm");
        std::fs::write(&book, b"synthetic identity").unwrap();
        let file = temp.0.join("editor.json");
        let mut session = Session::new();
        session.new_workbook();
        let uid = session.active().unwrap().uid;
        session.active_mut().unwrap().path = Some(book.to_str().unwrap().into());
        let mut state = State::default();
        let mut d = draft();
        d.active_mut().unwrap().source.push_str("\n' local");
        d.active_mut().unwrap().position = (2, 3);
        state.docs.insert(uid, d);
        state.configure_recovery(file.clone()).unwrap();
        state.flush_recovery(&session, true).unwrap();
        let saved = std::fs::read(&file).unwrap();
        let mut restarted = State::default();
        restarted.configure_recovery(file.clone()).unwrap();
        let key = path(book.to_str().unwrap()).unwrap();
        let a = restarted.archives.get(&key).unwrap();
        assert!(a.tabs[0].source.ends_with("' local"));
        assert!(a.tabs[0].caret.unwrap() > 0);
        // Pending archives survive a session containing unrelated / untitled workbooks.
        let other = Session::new();
        restarted.flush_recovery(&other, true).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), saved);
        std::fs::write(&file, b"broken original").unwrap();
        assert!(restarted.configure_recovery(file.clone()).is_err());
        restarted.flush_recovery(&session, true).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"broken original");
    }
    #[test]
    fn failed_atomic_write_retains_previous_bytes() {
        let temp = Temp::new();
        let destination = temp.0.join("recovery.json");
        write_atomic(&destination, b"old").unwrap();
        let pending = destination.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&pending, b"incomplete").unwrap();
        assert!(write_atomic(&destination, b"new").is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"old");
        assert_eq!(std::fs::read(&pending).unwrap(), b"incomplete");
        std::fs::remove_file(pending).unwrap();
        write_atomic(&destination, b"new").unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
    }
    #[test]
    fn recovery_never_contains_permissions_vm_state_or_provider_paths() {
        let a = archive();
        let text = String::from_utf8(bytes(a)).unwrap();
        for key in ["runtime", "enabledMacros", "database", "com_progids", "immediate_input", "file_write", "handles"] {
            assert!(!text.contains(key));
        }
        let mut a = archive();
        a.tabs = vec![a.tabs[0].clone(); MAX_TABS + 1];
        assert!(a.validate().is_err());
        let mut a = archive();
        a.points[0].condition = "x\nRunCode".into();
        assert!(a.validate().is_err());
    }
}
