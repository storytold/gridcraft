//! Project navigation and per-module drafts. All workbook mutations use engine commands.
use crate::{SheetApp, i18n::Language};
use gridcraft_engine::vba;
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

mod chrome;
mod debugger;
mod design;
mod intelligence;
#[cfg(not(target_arch = "wasm32"))]
mod recovery;
#[cfg(test)]
mod tests;
mod view;

const MAX_TABS: usize = 32;
const MAX_MODULES: usize = 256;
const MAX_SOURCE: usize = 1 << 20;
const MAX_PROJECT_TEXT: usize = 8 << 20;
const HELLO: &str = "Option Explicit\n\nPublic Sub Hello()\n    Range(\"A1\").Value = 42\nEnd Sub\n";

#[derive(Default)]
pub(super) struct State {
    docs: BTreeMap<u64, Draft>,
    #[cfg(not(target_arch = "wasm32"))]
    archives: BTreeMap<String, recovery::Archive>,
    #[cfg(not(target_arch = "wasm32"))]
    store: Option<recovery::Store>,
    #[cfg(not(target_arch = "wasm32"))]
    recovery_error: Option<String>,
}

impl State {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn forget_recovery(&mut self, uid: u64, path: Option<&str>) {
        self.docs.remove(&uid);
        if let Some(key) = path.and_then(recovery::path) {
            self.archives.remove(&key);
        }
    }
    pub(super) fn has_unsaved(&self, uid: u64) -> bool {
        self.docs.get(&uid).is_some_and(|draft| {
            draft.designs.values().any(design::Draft::dirty)
                || draft.buffers.iter().any(|buffer| buffer.dirty() && !buffer.untouched_template())
                || !draft.designer.is_empty() && draft.designer_saved.as_deref() != Some(&draft.designer)
        })
    }
    pub(super) fn record(&mut self, uid: u64, command: &str, value: &str) {
        if let Some(draft) = self.docs.get_mut(&uid) {
            draft.record(command, value);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Standard,
    Class,
    Document,
}
impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Class => "class",
            Self::Document => "document",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        match value {
            "standard" => Some(Self::Standard),
            "class" => Some(Self::Class),
            "document" => Some(Self::Document),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct Module {
    name: String,
    source: String,
    kind: Kind,
    procedures: Vec<(String, u32)>,
    executable: Vec<u32>,
    symbols: Vec<intelligence::Symbol>,
    symbols_truncated: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Workbook,
    Sheet(gridcraft_engine::model::SheetUid),
}

struct Buffer {
    key: u64,
    name: String,
    kind: Kind,
    target: Option<Target>,
    source: String,
    saved: Option<String>,
    conflict: bool,
    caret: Option<usize>,
    position: (usize, usize),
    completion: intelligence::Completion,
}
impl Buffer {
    fn untouched_template(&self) -> bool {
        self.saved.is_none() && self.name == "Module1" && self.source == HELLO && self.kind == Kind::Standard && self.target.is_none()
    }
    fn dirty(&self) -> bool {
        self.saved.as_deref() != Some(&self.source)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Code,
    Design,
    Form,
    Import,
    Permissions,
    Help,
    Browser,
}

struct BreakpointOptions {
    condition: String,
    hit_count: u32,
    enabled: bool,
}
impl Default for BreakpointOptions {
    fn default() -> Self {
        Self { condition: String::new(), hit_count: 1, enabled: true }
    }
}
struct Draft {
    #[cfg(not(target_arch = "wasm32"))]
    pending_recovery: Option<recovery::Archive>,
    #[cfg(not(target_arch = "wasm32"))]
    recovery_checked: bool,
    browser: intelligence::Browser,
    breakpoints: BTreeSet<(String, u32)>,
    breakpoint_options: BTreeMap<(String, u32), BreakpointOptions>,
    watches: Vec<String>,
    watch_input: String,
    immediate_input: String,
    debug_panel: usize,
    break_on_error: String,
    debug_frame: usize,
    last_pause: Option<u64>,
    modules: Vec<Module>,
    forms: Vec<vba::Form>,
    designs: BTreeMap<String, design::Draft>,
    design_active: Option<String>,
    buffers: Vec<Buffer>,
    active: usize,
    next_tab: u64,
    seen: bool,
    project: Option<Arc<Vec<u8>>>,
    output: VecDeque<String>,
    macro_name: String,
    macros: Vec<String>,
    designer: String,
    designer_saved: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    import_frm: String,
    #[cfg(not(target_arch = "wasm32"))]
    import_frx: String,
    page: Page,
    maximized: bool,
    explorer: bool,
    properties: bool,
    console: bool,
    selected_control: Option<usize>,
    pending_close: Option<u64>,
    pending_reload: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    database: String,
    #[cfg(not(target_arch = "wasm32"))]
    file_path: String,
    #[cfg(not(target_arch = "wasm32"))]
    file_write: bool,
    #[cfg(not(target_arch = "wasm32"))]
    file_create: bool,
    #[cfg(not(target_arch = "wasm32"))]
    com_progids: String,
    #[cfg(not(target_arch = "wasm32"))]
    database_write: bool,
    #[cfg(not(target_arch = "wasm32"))]
    database_create: bool,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            pending_recovery: None,
            #[cfg(not(target_arch = "wasm32"))]
            recovery_checked: false,
            browser: Default::default(),
            breakpoints: BTreeSet::new(),
            breakpoint_options: BTreeMap::new(),
            watches: Vec::new(),
            watch_input: String::new(),
            immediate_input: String::new(),
            debug_panel: 0,
            break_on_error: "unhandled".into(),
            debug_frame: 0,
            last_pause: None,
            modules: Vec::new(),
            forms: Vec::new(),
            designs: BTreeMap::new(),
            design_active: None,
            buffers: vec![Buffer {
                key: 1,
                name: "Module1".into(),
                kind: Kind::Standard,
                target: None,
                source: HELLO.into(),
                saved: None,
                conflict: false,
                caret: None,
                position: (1, 1),
                completion: Default::default(),
            }],
            active: 0,
            next_tab: 2,
            seen: false,
            project: None,
            output: VecDeque::new(),
            macro_name: "Module1.Hello".into(),
            macros: Vec::new(),
            designer: String::new(),
            designer_saved: None,
            #[cfg(not(target_arch = "wasm32"))]
            import_frm: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            import_frx: String::new(),
            page: Page::Code,
            maximized: true,
            explorer: true,
            properties: true,
            console: true,
            selected_control: None,
            pending_close: None,
            pending_reload: None,
            #[cfg(not(target_arch = "wasm32"))]
            database: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            file_path: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            file_write: false,
            #[cfg(not(target_arch = "wasm32"))]
            file_create: false,
            #[cfg(not(target_arch = "wasm32"))]
            com_progids: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            database_write: false,
            #[cfg(not(target_arch = "wasm32"))]
            database_create: false,
        }
    }
}

impl Draft {
    fn saved_for_run(&self) -> bool {
        !self.designs.values().any(design::Draft::dirty) && self.buffers.iter().all(|buffer| !buffer.dirty() && !buffer.conflict)
    }
    fn record(&mut self, command: &str, value: &str) {
        // Bound both the number and size of entries; UTF-8 output may include provider errors.
        let mut end = value.len().min(4096);
        while !value.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        let suffix = if end < value.len() { " …" } else { "" };
        self.output.push_back(format!("{command}\n{}{suffix}", value.get(..end).unwrap_or_default()));
        while self.output.len() > 32 {
            self.output.pop_front();
        }
    }

    fn active(&self) -> Option<&Buffer> {
        self.buffers.get(self.active)
    }
    fn active_mut(&mut self) -> Option<&mut Buffer> {
        self.buffers.get_mut(self.active)
    }

    fn accept(&mut self, modules: Vec<Module>) {
        for buffer in &mut self.buffers {
            buffer.completion = Default::default();
            let fresh = modules.iter().find(|m| m.name.eq_ignore_ascii_case(&buffer.name));
            if buffer.dirty() {
                buffer.conflict = fresh.map(|m| (&m.source, m.kind)) != buffer.saved.as_ref().map(|s| (s, buffer.kind));
            } else if let Some(module) = fresh {
                buffer.source.clone_from(&module.source);
                buffer.saved = Some(module.source.clone());
                buffer.kind = module.kind;
                buffer.conflict = false;
            } else {
                buffer.conflict = true;
            }
        }
        self.breakpoints.retain(|(name, line)| {
            modules.iter().find(|m| m.name.eq_ignore_ascii_case(name)).is_some_and(|m| {
                self.modules.iter().find(|old| old.name.eq_ignore_ascii_case(name)).is_some_and(|old| old.source == m.source)
                    && m.executable.binary_search(line).is_ok()
            })
        });
        self.breakpoint_options.retain(|p, _| self.breakpoints.contains(p));
        self.modules = modules;
    }

    fn open(&mut self, name: &str, kind: Kind, target: Option<Target>) -> Result<(), String> {
        if let Some(index) = self.buffers.iter().position(|b| b.name.eq_ignore_ascii_case(name) && b.kind == kind && b.target == target) {
            self.active = index;
        } else {
            if self.buffers.len() >= MAX_TABS {
                return Err("Close a saved tab first (limit 32).".into());
            }
            let module = self.modules.iter().find(|m| m.name.eq_ignore_ascii_case(name));
            let saved = module.map(|m| m.source.clone());
            let key = self.next_tab;
            self.next_tab = self.next_tab.checked_add(1).ok_or("Tab identity limit reached")?;
            self.buffers.push(Buffer {
                key,
                name: name.into(),
                kind,
                target,
                source: saved.clone().unwrap_or_else(|| "Option Explicit\n".into()),
                saved,
                conflict: false,
                caret: None,
                position: (1, 1),
                completion: Default::default(),
            });
            self.active = self.buffers.len().saturating_sub(1);
        }
        self.selected_control = None;
        self.page = Page::Code;
        Ok(())
    }

    fn new_module(&mut self, kind: Kind) -> Result<(), String> {
        let prefix = if kind == Kind::Class { "Class" } else { "Module" };
        for i in 1..=1024 {
            let name = format!("{prefix}{i}");
            if self.modules.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) || self.buffers.iter().any(|b| b.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            return self.open(&name, kind, None);
        }
        Err("No unused module name is available.".into())
    }
}

#[derive(Clone)]
struct Object {
    name: String,
    label: String,
    target: Target,
}
struct Snapshot {
    uid: u64,
    title: String,
    documents: Vec<(u64, String)>,
    objects: Vec<Object>,
    busy: bool,
    enabled: bool,
    debug: Json,
    language: Language,
}

enum Action {
    #[cfg(not(target_arch = "wasm32"))]
    Recover,
    #[cfg(not(target_arch = "wasm32"))]
    DiscardRecovery,
    #[cfg(not(target_arch = "wasm32"))]
    ImportFiles,
    Refresh,
    NewForm,
    OpenDesign(String),
    SaveDesign,
    Save,
    Reload,
    Open(String, Kind, Option<Target>),
    New(Kind),
    Switch(u64),
    Command(&'static str, Json),
}

fn parse_modules(value: &Json) -> Result<Vec<Module>, String> {
    let rows = value.get("modules").and_then(Json::as_array).filter(|rows| rows.len() <= MAX_MODULES).ok_or("Invalid or oversized module list")?;
    let mut modules: Vec<Module> = Vec::new();
    let mut bytes = 0usize;
    let mut symbol_count = 0usize;
    for row in rows {
        let name = row.get("name").and_then(Json::as_str).filter(|s| valid_name(s)).ok_or("Invalid module name")?;
        let source = row.get("source").and_then(Json::as_str).filter(|s| s.len() <= MAX_SOURCE).ok_or("Module source exceeds 1 MiB")?;
        bytes = bytes.saturating_add(source.len());
        if bytes > MAX_PROJECT_TEXT || modules.iter().any(|m| m.name.eq_ignore_ascii_case(name)) {
            return Err("Duplicate modules or project text exceeds 8 MiB".into());
        }
        let kind = row.get("kind").and_then(Json::as_str).and_then(Kind::parse).ok_or("Invalid module kind")?;
        let metadata = |key: &str, max: usize| -> Result<Vec<Json>, String> {
            match row.get(key) {
                None => Ok(Vec::new()),
                Some(v) => v.as_array().filter(|v| v.len() <= max).cloned().ok_or_else(|| "Oversized debug metadata".into()),
            }
        };
        let procedures = metadata("procedures", 4096)?
            .iter()
            .map(|p| {
                let name = p["name"].as_str().filter(|n| n.len() <= 255).ok_or("Invalid procedure name")?;
                let line = p["line"].as_u64().filter(|n| *n > 0 && *n <= 1_048_576).ok_or("Invalid procedure line")?;
                Ok((name.into(), line as u32))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut executable = metadata("executableLines", 200_000)?
            .iter()
            .map(|p| p.as_u64().filter(|n| *n > 0 && *n <= 1_048_576).map(|n| n as u32).ok_or_else(|| "Invalid executable line".to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        executable.sort_unstable();
        executable.dedup();
        let symbols = metadata("symbols", 1024)?.iter().map(intelligence::Symbol::parse).collect::<Result<Vec<_>, _>>()?;
        symbol_count += symbols.len();
        if symbol_count > 2048 {
            return Err("Project symbol limit exceeded".into());
        }
        modules.push(Module {
            name: name.into(),
            source: source.into(),
            kind,
            procedures,
            executable,
            symbols,
            symbols_truncated: row["symbolsTruncated"] == true,
        });
    }
    Ok(modules)
}

fn valid_name(name: &str) -> bool {
    name.len() <= 31 && name.chars().next().is_some_and(char::is_alphabetic) && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn refresh(app: &mut SheetApp, draft: &mut Draft) -> Result<(), String> {
    let modules = if app.session.active().is_some_and(|d| d.wb.vba_project.is_some()) {
        parse_modules(&app.run("vba.modules", json!({}))?)?
    } else {
        Vec::new()
    };
    let untouched = !draft.seen && draft.buffers.len() == 1 && draft.active().is_some_and(|b| b.saved.is_none() && b.source == HELLO);
    draft.accept(modules);
    draft.macros = if app.session.active().is_some_and(|d| d.wb.vba_project.is_some()) {
        let value = app.run("vba.list", json!({}))?;
        let rows = value.get("macros").and_then(Json::as_array).filter(|rows| rows.len() <= 1024).ok_or("Invalid or oversized macro list")?;
        rows.iter()
            .map(|row| {
                row.get("name")
                    .and_then(Json::as_str)
                    .filter(|name| name.len() <= 256 && !name.chars().any(char::is_control))
                    .map(str::to_owned)
                    .ok_or_else(|| "Invalid macro name".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    draft.forms.clear();
    // Forms may include native binary designers. Query the engine once, not on every frame.
    app.run("vba.forms", json!({}))?;
    let uid = app.session.active().map(|d| d.uid).unwrap_or_default();
    draft.forms = app.session.vba.forms.iter().filter(|((doc, _), _)| *doc == uid).take(32).map(|(_, f)| f.initial.clone()).collect();
    if untouched && let Some(module) = draft.modules.first().cloned() {
        draft.buffers.clear();
        draft.open(&module.name, module.kind, document_target(app, &module.name))?;
    }
    if !draft.macros.iter().any(|name| name.eq_ignore_ascii_case(&draft.macro_name))
        && let Some(name) = draft.macros.first()
    {
        draft.macro_name.clone_from(name);
    }
    Ok(())
}

fn document_target(app: &SheetApp, name: &str) -> Option<Target> {
    let wb = &app.session.active()?.wb;
    if wb.code_name.as_deref().unwrap_or("ThisWorkbook").eq_ignore_ascii_case(name) {
        return Some(Target::Workbook);
    }
    wb.sheets.iter().find(|s| s.code_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))).map(|s| Target::Sheet(s.uid))
}

fn save(app: &mut SheetApp, draft: &mut Draft) -> Result<(), String> {
    let buffer = draft.active().ok_or("No module selected")?;
    if !valid_name(&buffer.name) || buffer.source.len() > MAX_SOURCE {
        return Err("Invalid module name or source exceeds 1 MiB".into());
    }
    // Re-read before a write: an event/control client may have edited this module since it was opened.
    let current = if app.session.active().is_some_and(|d| d.wb.vba_project.is_some()) {
        parse_modules(&app.run("vba.modules", json!({}))?)?
    } else {
        Vec::new()
    };
    let fresh = current.iter().find(|m| m.name.eq_ignore_ascii_case(&buffer.name));
    if fresh.map(|m| (&m.source, m.kind)) != buffer.saved.as_ref().map(|s| (s, buffer.kind)) {
        if let Some(buffer) = draft.active_mut() {
            buffer.conflict = true;
        }
        return Err("The module changed outside this tab. Copy your draft, then refresh/reopen before saving.".into());
    }
    let mut params = json!({"name":buffer.name,"source":buffer.source,"kind":buffer.kind.as_str()});
    if buffer.kind == Kind::Document {
        match buffer.target.as_ref().ok_or("This document module has no workbook/sheet binding")? {
            Target::Workbook => {}
            Target::Sheet(uid) => {
                let index =
                    app.session.active().and_then(|d| d.wb.sheets.iter().position(|s| s.uid == *uid)).ok_or("The target sheet was removed")?;
                params["sheet"] = json!(index);
            }
        }
    }
    let result = app.run("vba.saveModule", params)?;
    if result.get("compileError").is_some_and(|v| !v.is_null()) {
        // The v8 engine stores source even when compilation reports an error; retain its saved state.
        draft.record("compileError", &result.to_string());
    }
    if let Some(buffer) = draft.active_mut() {
        buffer.saved = Some(buffer.source.clone());
        buffer.conflict = false;
    }
    refresh(app, draft)?;
    Ok(())
}

pub(super) fn show(app: &mut SheetApp, ctx: &egui::Context) {
    if !app.vba_ui.open {
        return;
    }
    let Some(doc) = app.session.active() else {
        return;
    };
    let uid = doc.uid;
    let project = doc.wb.vba_project.clone();
    let mut objects =
        vec![Object { name: doc.wb.code_name.clone().unwrap_or_else(|| "ThisWorkbook".into()), label: doc.title.clone(), target: Target::Workbook }];
    objects.extend(doc.wb.sheets.iter().take(1024).enumerate().map(|(i, s)| Object {
        name: s.code_name.clone().unwrap_or_else(|| format!("Sheet{}", i + 1)),
        label: s.name.clone(),
        target: Target::Sheet(s.uid),
    }));
    let snap = Snapshot {
        uid,
        title: doc.title.clone(),
        documents: app.session.documents().iter().take(256).map(|d| (d.uid, d.title.clone())).collect(),
        objects,
        busy: app.session.vba.busy(),
        enabled: vba::enabled(&app.session),
        debug: vba::debug_state(&app.session),
        language: app.ui.language,
    };
    // Temporarily own the UI state, so actions never hold a draft borrow while calling the engine.
    let mut state = std::mem::take(&mut app.vba_ui.editor);
    state.docs.retain(|id, _| app.session.documents().iter().any(|d| d.uid == *id));
    #[cfg(not(target_arch = "wasm32"))]
    let recovery_key = app.session.active().and_then(|d| d.path.as_deref()).and_then(recovery::path);
    #[cfg(not(target_arch = "wasm32"))]
    let available = recovery_key.as_ref().and_then(|key| state.archives.get(key)).cloned();
    let draft = state.docs.entry(uid).or_default();
    #[cfg(not(target_arch = "wasm32"))]
    if !draft.recovery_checked {
        draft.pending_recovery = available;
        draft.recovery_checked = true;
    }
    let changed = match (&draft.project, &project) {
        (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
        (None, None) => false,
        _ => true,
    };
    if (!draft.seen || changed) && !snap.busy {
        if let Err(error) = refresh(app, draft) {
            draft.record("refresh", &error);
        }
        draft.seen = true;
        draft.project = project;
    }
    debugger::sync(draft, &snap);
    let mut open = true;
    let mut action = None;
    view::show(ctx, draft, &snap, &mut open, &mut action);
    if let Some(action) = action {
        let result = match action {
            #[cfg(not(target_arch = "wasm32"))]
            Action::Recover => recovery::restore(app, draft),
            #[cfg(not(target_arch = "wasm32"))]
            Action::DiscardRecovery => {
                draft.pending_recovery = None;
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::ImportFiles => import_files(app, draft),
            Action::NewForm => design::new_form(draft, &snap),
            Action::OpenDesign(name) => design::open(app, draft, &name),
            Action::SaveDesign => design::save(app, draft),
            Action::Open(name, kind, target) => draft.open(&name, kind, target),
            Action::New(kind) => draft.new_module(kind),
            Action::Refresh => refresh(app, draft),
            Action::Save => save(app, draft),
            Action::Reload => refresh(app, draft).and_then(|_| {
                if draft.pending_reload.take().is_none_or(|key| draft.active().is_none_or(|b| b.key != key)) {
                    return Err(snap.language.tr("Select the module again before reloading.").to_owned());
                }
                let name = draft.active().map(|b| b.name.clone()).ok_or("No module selected")?;
                let module = draft.modules.iter().find(|m| m.name.eq_ignore_ascii_case(&name)).cloned().ok_or("The module no longer exists")?;
                if let Some(buffer) = draft.active_mut() {
                    buffer.source.clone_from(&module.source);
                    buffer.saved = Some(module.source);
                    buffer.conflict = false;
                }
                Ok(())
            }),
            Action::Switch(doc) => app.run("window.activate", json!({"doc":doc})).map(|_| ()),
            Action::Command(command, params) => app.run(command, params).map(|value| {
                if command == "vba.importForm" {
                    draft.designer_saved = Some(draft.designer.clone());
                }
                draft.record(command, &value.to_string());
            }),
        };
        if let Err(error) = result {
            draft.record("Error", &error);
            draft.console = true;
        }
    }
    app.vba_ui.editor = state;
    app.vba_ui.open = open;
}

#[cfg(not(target_arch = "wasm32"))]
fn import_files(app: &mut SheetApp, draft: &mut Draft) -> Result<(), String> {
    use std::io::Read;
    fn read(path: &str, limit: u64) -> Result<Vec<u8>, String> {
        let file = gridcraft_engine::file_access::open_read(path.trim())?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > limit {
            return Err("Import requires a bounded regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > limit {
            return Err("Import file exceeds its size limit".into());
        }
        Ok(bytes)
    }
    // Both paths are supplied explicitly in the import page. An OleObjectBlob
    // reference in untrusted FRM text never opens a path or grants macro I/O.
    let bytes = read(&draft.import_frm, 1 << 20)?;
    let source = String::from_utf8(bytes).map_err(|_| "FRM must be UTF-8 (convert legacy code pages before importing)")?;
    let mut params = json!({"source":source});
    if !draft.import_frx.trim().is_empty() {
        params["frx"] = json!(gridcraft_engine::io::base64_encode(&read(&draft.import_frx, (8 << 20) + 64)?));
    }
    let result = app.run("vba.importForm", params)?;
    draft.record("vba.importForm", &result.to_string());
    refresh(app, draft)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn recovery_tick(app: &mut SheetApp, ctx: &egui::Context) {
    let result = app.vba_ui.editor.flush_recovery(&app.session, false);
    match result {
        Err(error) => {
            if app.vba_ui.editor.recovery_error.as_ref() != Some(&error) {
                app.message = Some(("VBA".into(), format!("Editor recovery: {error}")));
                app.vba_ui.editor.recovery_error = Some(error);
            }
        }
        Ok(()) => app.vba_ui.editor.recovery_error = None,
    }
    if app.vba_ui.editor.store.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    tests::runtime_cases(out);
    design::runtime_cases(out);
}
