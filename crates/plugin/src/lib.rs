//! GridCraft's plugin host.
//!
//! A plugin is a separate program, written in any language, described by a `plugin.json`
//! manifest. GridCraft starts it on first use and talks JSON-RPC 2.0 with it over its standard
//! input and output, one message per line. A plugin contributes:
//! - **functions** that formulas call by name (`=ACME.PRICE("X")`), registered with
//!   [`gridcraft_calc::external`];
//! - **commands** run through `plugins.run`: the plugin answers with engine commands, which the
//!   engine executes as one undoable step.
//!
//! A plugin runs in its own process, so a crash, a hang or a bad answer from it costs a cell an
//! error value, never the workbook. Calls time out; a plugin that keeps failing is stopped.
//! The protocol is documented in `docs/plugins.md`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]
// The plugin process and its deadlines are native only; wasm has no plugin processes.
#![cfg_attr(not(target_arch = "wasm32"), allow(clippy::disallowed_methods))]

pub mod dialog;
pub mod events;
pub mod install;
pub mod office;
mod process;
pub mod push;
pub mod requires;
pub mod values;
pub mod version;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use gridcraft_core::{CellError, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

pub use process::{Connection, HostError, HostHandler, Notifier, RequestError};

/// Process-wide, so reinstalling an add-in cannot reuse a generation and let a stale exit
/// notice shut down its replacement.
pub(crate) fn next_connection_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// The protocol version this host speaks (sent in `initialize`).
pub const PROTOCOL_VERSION: u32 = 1;
/// The plugin protocol this host speaks, as manifests' `requires.protocol` is checked against
/// (`initialize`'s `host.protocol`): protocol 2 (the push channel), with manifests 1.3, and the
/// additions of 2.2.
pub const PROTOCOL: &str = "2.2";
/// What this host does beyond protocol 1.1 (`initialize`'s `host.features`): host drawn dialogs
/// and opening files from a command's result, document events, and `context.document`
/// (protocol 1.2); the push channel and co-editing (protocol 2); the calling workbook in
/// `functions/call`, `documentOpened` before the opening recalculation, multi-line form fields,
/// blank results, literal text in `range.setValues` and `host/functions/invalidate` (2.2).
pub const FEATURES: &[&str] = &[
    "dialogs",
    "open",
    "events",
    "document",
    "push",
    "collab",
    "functionDocument",
    "openedBeforeCalc",
    "multiline",
    "emptyResult",
    "literalValues",
    "invalidate",
];
/// This app's id in a manifest's `apps` and `uiFor`, and in `initialize`'s `host.id`. The
/// manifest and protocol are shared with the other craft apps (WordCraft), so one plugin can
/// serve several.
pub const HOST_ID: &str = "gridcraft";
/// The manifest's file name inside a plugin folder.
pub const MANIFEST: &str = "plugin.json";
/// Environment variable listing extra plugin folders (the platform's path-list separator).
pub const PATH_ENV: &str = "GRIDCRAFT_PLUGIN_PATH";

const MAX_MANIFEST_BYTES: u64 = 1 << 20;
const MAX_DECLARATIONS: usize = 1_000;
/// Default and largest time a function call may take.
const DEFAULT_TIMEOUT_MS: u64 = 2_000;
const MAX_TIMEOUT_MS: u64 = 30_000;
/// Commands get longer: they are run on request, not during recalculation.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// A plugin that crashes or times out this many times is not started again until reloaded.
const MAX_FAILURES: u32 = 3;
/// Results remembered per plugin for non-volatile functions.
const CACHE_LIMIT: usize = 10_000;
/// The bytes the remembered results of one plugin may take. A result that doesn't fit this
/// budget is returned to the caller without being remembered.
const CACHE_BYTES_LIMIT: usize = 64 * 1024 * 1024;

/// The results a plugin's non-volatile functions returned, kept until they are invalidated.
///
/// Bounded twice: by the number of entries and by the bytes they take (the keys and the
/// results counted). The oldest entry goes when either bound is reached, so a plugin that
/// answers with large results cannot fill the app's memory.
struct ResultCache {
    entries: HashMap<String, (Value, bool)>,
    /// The keys in the order they were kept, so the oldest is the first to go.
    order: VecDeque<String>,
    /// The bytes the kept entries take.
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl ResultCache {
    fn new() -> ResultCache {
        ResultCache::with_limits(CACHE_LIMIT, CACHE_BYTES_LIMIT)
    }

    fn with_limits(max_entries: usize, max_bytes: usize) -> ResultCache {
        ResultCache { entries: HashMap::new(), order: VecDeque::new(), bytes: 0, max_entries, max_bytes }
    }

    fn get(&self, key: &str) -> Option<&(Value, bool)> {
        self.entries.get(key)
    }

    /// Keeps a result. `false` when it doesn't fit the budget: the caller still gets it, but it
    /// isn't remembered.
    fn insert(&mut self, key: String, value: &Value, blanks: bool) -> bool {
        let size = entry_bytes(&key, value);
        if size > self.max_bytes {
            return false;
        }
        if let Some((old, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(entry_bytes(&key, &old));
            self.order.retain(|k| k != &key);
        }
        while self.entries.len() >= self.max_entries || self.bytes.saturating_add(size) > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some((old, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(entry_bytes(&oldest, &old));
            }
        }
        self.entries.insert(key.clone(), (value.clone(), blanks));
        self.order.push_back(key);
        self.bytes = self.bytes.saturating_add(size);
        true
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Keeps the entries `keep` accepts; the rest go, with their bytes.
    fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let ResultCache { entries, order, bytes, .. } = self;
        entries.retain(|k, _| keep(k));
        order.retain(|k| entries.contains_key(k));
        *bytes = entries.iter().map(|(k, (v, _))| entry_bytes(k, v)).sum();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    /// The bytes the kept entries take.
    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The bytes a kept result takes: both copies of its key (`entries` and `order` each own one),
/// the entry itself and the result's own storage.
fn entry_bytes(key: &str, value: &Value) -> usize {
    key.len().saturating_mul(2).saturating_add(std::mem::size_of::<(Value, bool)>()).saturating_add(value_bytes(value))
}

/// The bytes a value's own storage takes.
fn value_bytes(value: &Value) -> usize {
    match value {
        Value::Empty | Value::Number(_) | Value::Bool(_) | Value::Error(_) => 0,
        Value::Text(t) => t.len(),
        Value::Array(a) => a.data.iter().map(|v| std::mem::size_of::<Value>().saturating_add(value_bytes(v))).sum(),
    }
}

// ---------------------------------------------------------------- manifest

/// `plugin.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// Unique id, e.g. `org.example.finance` (letters, digits, `.`, `-`, `_`).
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// The plugin's web page (documentation, support): an `https://` or `http://` URL.
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub author: String,
    /// The apps the plugin is made for (`gridcraft`, `wordcraft`, …); empty: any.
    #[serde(default)]
    pub apps: Vec<String>,
    /// The program to start; empty for an Office add-in, whose commands open its task pane.
    #[serde(default)]
    pub run: RunSpec,
    #[serde(default)]
    pub functions: Vec<FunctionDecl>,
    #[serde(default)]
    pub commands: Vec<CommandDecl>,
    /// Ribbon groups and menu items that run the plugin's commands: `uiFor.gridcraft` when the
    /// manifest has one, else `ui`.
    #[serde(default)]
    pub ui: UiDecl,
    /// Per-app ribbon groups and menu items (`{"gridcraft": {…}, "wordcraft": {…}}`), as written.
    #[serde(default)]
    pub ui_for: std::collections::BTreeMap<String, Json>,
    /// A scripting language the plugin runs macros in (protocol 1.1: `macros/*`), e.g. VBA.
    #[serde(default)]
    pub macros: Option<MacrosDecl>,
    /// The document events the plugin wants (protocol 1.2): `documentOpened`, `documentSaved`,
    /// `documentClosed`. Names this host doesn't know are ignored.
    #[serde(default)]
    pub events: Vec<String>,
    /// A co-editing transport (protocol 2): `{"transport": "mqtt", "label": "Live (MQTT)"}`.
    /// Only such a plugin may join rooms.
    #[serde(default)]
    pub collab: Option<CollabDecl>,
    /// What the add-in needs (manifest 1.3): app versions, protocol, host features, other add-ins.
    #[serde(default, skip_serializing_if = "requires::Requires::is_empty")]
    pub requires: requires::Requires,
    /// An Office add-in (read from its `manifest.xml`): its task panes and permissions.
    #[serde(skip)]
    pub office: Option<office::OfficeInfo>,
}

/// A transport plugin's declaration (protocol 2).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CollabDecl {
    /// The kind of transport (`mqtt`, `loopback`, `y-websocket`…).
    pub transport: String,
    /// What the Share menus call it.
    #[serde(default)]
    pub label: String,
}

/// A plugin that runs macros (`"macros": {"language": "VBA"}`): the Developer tab's Macros and
/// Visual Basic use it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MacrosDecl {
    pub language: String,
}

/// How to start the plugin. A `command` containing a path separator is relative to the plugin
/// folder; a bare name is looked up on `PATH`. The plugin runs in its folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionDecl {
    /// The name formulas use, e.g. `ACME.PRICE`. Must not be a built-in function.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Shown in the function list, e.g. `ACME.PRICE(ticker, [date])`.
    #[serde(default)]
    pub signature: String,
    #[serde(default)]
    pub min_args: usize,
    #[serde(default = "max_args_default")]
    pub max_args: usize,
    /// Recalculated on every recalculation (results are not cached).
    #[serde(default)]
    pub volatile: bool,
    /// How long a call may take (default 2 s, at most 30 s).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn max_args_default() -> usize {
    255
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandDecl {
    /// Unique within the plugin.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// Params documentation, like the engine's commands.
    #[serde(default)]
    pub params: String,
}

/// Where the plugin's commands appear in the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiDecl {
    /// Groups of buttons on a ribbon tab: an existing tab (`Home`, `Data`, …) or a new one.
    #[serde(default)]
    pub ribbon: Vec<RibbonGroupDecl>,
    /// Items added to a right-click menu.
    #[serde(default)]
    pub menus: Vec<MenuItemDecl>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RibbonGroupDecl {
    /// A built-in tab's name (English, as in [`RIBBON_TABS`]) adds the group at the end of that
    /// tab; any other name makes a new tab after Automate.
    pub tab: String,
    pub group: String,
    pub buttons: Vec<ButtonDecl>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ButtonDecl {
    /// One of the plugin's `commands[].id`.
    pub command: String,
    /// Default: the command's label.
    #[serde(default)]
    pub label: Option<String>,
    /// Default: the command's description.
    #[serde(default)]
    pub tooltip: Option<String>,
    /// An icon name from the app's icon set (see `docs/plugins.md`); unknown names get a default.
    #[serde(default)]
    pub icon: Option<String>,
    /// `large` (default) or `small` (stacked three high).
    #[serde(default)]
    pub size: ButtonSize,
    /// Passed to the command.
    #[serde(default)]
    pub params: Json,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonSize {
    #[default]
    Large,
    Small,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuItemDecl {
    /// Which right-click menu: `cell` (default), `row` or `column` (the headers), `sheetTab`.
    #[serde(default)]
    pub menu: MenuKind,
    pub command: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub params: Json,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MenuKind {
    #[default]
    Cell,
    Row,
    Column,
    SheetTab,
}

/// The built-in ribbon tabs a plugin can add groups to.
pub const RIBBON_TABS: &[&str] = &["Home", "Insert", "Draw", "Page Layout", "Formulas", "Data", "Review", "View", "Automate"];
/// Longest tab, group and label text.
const MAX_LABEL: usize = 64;

fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= MAX_LABEL
}

pub(crate) fn valid_id(s: &str) -> bool {
    // Starts with a letter or digit: an id is also the folder an installed plugin goes in.
    s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.len() <= 128
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn valid_function_name(s: &str) -> bool {
    s.len() <= 255
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
        && !s.ends_with('.')
}

impl Manifest {
    /// Parses and validates a manifest.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        Manifest::parse_with(text, false)
    }

    /// [`Manifest::parse`]; an Office add-in (`office`) has no program to run.
    pub(crate) fn parse_with(text: &str, office: bool) -> Result<Manifest, String> {
        let mut raw: Json = serde_json::from_str(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
        // This app's own ribbon and menus replace `ui`; another app's `ui` (WordCraft's text menu)
        // would mean nothing here.
        if let Some(obj) = raw.as_object_mut()
            && let Some(own) = obj.get("uiFor").and_then(|u| u.get(HOST_ID)).cloned()
        {
            obj.insert("ui".into(), own);
        }
        let mut m: Manifest = serde_json::from_value(raw).map_err(|e| format!("{MANIFEST}: {e}"))?;
        if !m.for_this_app() {
            return Err(format!("{MANIFEST}: plugin {} is made for {}, not GridCraft", m.id, m.apps.join(", ")));
        }
        m.validate(office)?;
        for f in &mut m.functions {
            f.name = f.name.to_ascii_uppercase();
        }
        Ok(m)
    }

    /// Whether `apps` names this app (or nothing).
    pub fn for_this_app(&self) -> bool {
        self.apps.is_empty() || self.apps.iter().any(|a| a.eq_ignore_ascii_case(HOST_ID))
    }

    fn validate(&self, office: bool) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err(format!("{MANIFEST}: id `{}` must be 1–128 letters, digits, `.`, `-` or `_`", self.id));
        }
        if self.name.trim().is_empty() {
            return Err(format!("{MANIFEST}: `name` is empty"));
        }
        let homepage = self.homepage.trim();
        if !homepage.is_empty()
            && (!(homepage.starts_with("https://") || homepage.starts_with("http://"))
                || homepage.len() > 2048
                || homepage.contains(char::is_whitespace))
        {
            return Err(format!("{MANIFEST}: `homepage` must be an http(s) URL"));
        }
        if !office && self.run.command.trim().is_empty() {
            return Err(format!("{MANIFEST}: `run.command` is empty"));
        }
        if let Some(c) = &self.collab
            && (c.transport.trim().is_empty() || c.transport.len() > 64 || c.label.chars().count() > MAX_LABEL)
        {
            return Err(format!("{MANIFEST}: `collab.transport` needs 1–64 characters and `collab.label` at most {MAX_LABEL}"));
        }
        self.requires.validate(&self.id)?;
        if self.events.len() > MAX_DECLARATIONS {
            return Err(format!("{MANIFEST}: at most {MAX_DECLARATIONS} events"));
        }
        if self.functions.len() > MAX_DECLARATIONS || self.commands.len() > MAX_DECLARATIONS {
            return Err(format!("{MANIFEST}: at most {MAX_DECLARATIONS} functions and {MAX_DECLARATIONS} commands"));
        }
        let mut seen = std::collections::HashSet::new();
        for f in &self.functions {
            if !valid_function_name(&f.name) {
                return Err(format!("{MANIFEST}: function name `{}` must start with a letter and hold letters, digits, `.` or `_`", f.name));
            }
            if !seen.insert(f.name.to_ascii_uppercase()) {
                return Err(format!("{MANIFEST}: function `{}` is declared twice", f.name));
            }
            if f.min_args > f.max_args || f.max_args > 255 {
                return Err(format!("{MANIFEST}: function `{}` needs minArgs ≤ maxArgs ≤ 255", f.name));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.commands {
            if !valid_id(&c.id) {
                return Err(format!("{MANIFEST}: command id `{}` must be letters, digits, `.`, `-` or `_`", c.id));
            }
            if !seen.insert(c.id.as_str()) {
                return Err(format!("{MANIFEST}: command `{}` is declared twice", c.id));
            }
        }
        let buttons: usize = self.ui.ribbon.iter().map(|g| g.buttons.len()).sum();
        if self.ui.ribbon.len() > MAX_DECLARATIONS || buttons > MAX_DECLARATIONS || self.ui.menus.len() > MAX_DECLARATIONS {
            return Err(format!("{MANIFEST}: at most {MAX_DECLARATIONS} ribbon groups, buttons and menu items"));
        }
        let known = |id: &str, what: &str| {
            if seen.contains(id) { Ok(()) } else { Err(format!("{MANIFEST}: {what} runs `{id}`, which isn't one of the plugin's commands")) }
        };
        for g in &self.ui.ribbon {
            if !valid_label(&g.tab) || !valid_label(&g.group) {
                return Err(format!("{MANIFEST}: ribbon `tab` and `group` need 1–{MAX_LABEL} characters"));
            }
            if g.buttons.is_empty() {
                return Err(format!("{MANIFEST}: ribbon group `{}` has no buttons", g.group));
            }
            for b in &g.buttons {
                known(&b.command, &format!("a button in ribbon group `{}`", g.group))?;
                if b.label.as_deref().is_some_and(|l| !valid_label(l)) {
                    return Err(format!("{MANIFEST}: button labels need 1–{MAX_LABEL} characters"));
                }
            }
        }
        for item in &self.ui.menus {
            known(&item.command, "a menu item")?;
            if item.label.as_deref().is_some_and(|l| !valid_label(l)) {
                return Err(format!("{MANIFEST}: menu item labels need 1–{MAX_LABEL} characters"));
            }
        }
        Ok(())
    }

    /// The command a button or menu item runs.
    pub fn command(&self, id: &str) -> Option<&CommandDecl> {
        self.commands.iter().find(|c| c.id == id)
    }
}

// ---------------------------------------------------------------- plugins

/// A running process. Its connection is locked only for a request or a shutdown, never together
/// with the plugin's state lock: `status()` and `stop()` don't wait for the plugin's answer.
struct Running {
    conn: Mutex<Connection>,
    /// Set when the plugin is stopped; a waiting request gives up instead of timing out.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

enum State {
    /// Not started yet, or stopped after a failure (started again on the next call).
    Idle,
    Running(Arc<Running>),
    /// Failed too often; not started again until the plugin is reloaded.
    Failed(String),
}

/// A loaded plugin.
pub struct Plugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    state: Mutex<(State, u32)>,
    /// Serializes process starts, so two callers can't launch two processes.
    starting: Mutex<()>,
    /// Cancellation of the initialize wait in flight, so `stop()` can end it before publication.
    starting_cancel: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
    /// Results of non-volatile functions by name, arguments and calling workbook: the value, and
    /// whether it holds explicit blanks.
    cache: Mutex<ResultCache>,
    /// Incremented whenever an invalidation clears this plugin's cache, so a reply computed
    /// before it is not stored afterwards.
    invalidated: std::sync::atomic::AtomicU64,
    /// The newest connection generation this plugin ever started (0 before the first). Kept
    /// while idle too, so pushes from a superseded or replaced process are told apart.
    latest_generation: std::sync::atomic::AtomicU64,
    /// The connection generation whose failure was already counted, so its queued exit notice
    /// does not count it again.
    counted_failure_generation: std::sync::atomic::AtomicU64,
    /// Off: listed, but its functions, commands and ribbon and menu items are gone.
    enabled: std::sync::atomic::AtomicBool,
    /// Where it was installed from (`.craft-source.json`), for plugins installed from GitHub.
    pub source: Option<Json>,
    /// Sends to the running process without its lock (protocol 2's notifications).
    notifier: Mutex<Option<Notifier>>,
    /// Why it can't run (manifest 1.3): empty unless blocked. Set by [`refresh`].
    blocked: Mutex<Vec<requires::Blocker>>,
    /// The function names it registered with the calculation engine; `None` while it's inactive.
    registered: Mutex<Option<Vec<String>>>,
    /// Stopped after failing too often (mirrors `State::Failed`, readable without the state lock).
    failed: std::sync::atomic::AtomicBool,
    /// Unloaded: a start already in flight must not publish a connection afterwards.
    retired: std::sync::atomic::AtomicBool,
}

thread_local! {
    /// Plugins this thread is waiting for (see [`Plugin::request_with`]).
    static BUSY: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Locks a running plugin's connection without waiting past `deadline`: `None` when the budget
/// runs out because another request (a slow event) still holds it.
#[cfg(not(target_arch = "wasm32"))]
fn lock_connection<'a>(running: &'a Running, deadline: std::time::Instant) -> Option<MutexGuard<'a, Connection>> {
    loop {
        match running.conn.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                let left = deadline.checked_duration_since(std::time::Instant::now())?;
                if left.is_zero() {
                    return None;
                }
                std::thread::sleep(left.min(Duration::from_millis(5)));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn lock_connection<'a>(running: &'a Running, _deadline: std::time::Instant) -> Option<MutexGuard<'a, Connection>> {
    match running.conn.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// Takes the start lock, waiting at most until `deadline` when one is given.
fn lock_starting_until<'a>(m: &'a Mutex<()>, deadline: Option<std::time::Instant>) -> Option<MutexGuard<'a, ()>> {
    let Some(deadline) = deadline else { return Some(lock(m)) };
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                let left = deadline.checked_duration_since(std::time::Instant::now())?;
                if left.is_zero() {
                    return None;
                }
                #[cfg(not(target_arch = "wasm32"))]
                std::thread::sleep(left.min(Duration::from_millis(5)));
                #[cfg(target_arch = "wasm32")]
                return None;
            }
        }
    }
}

struct StartingCancel<'a> {
    plugin: &'a Plugin,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for StartingCancel<'_> {
    fn drop(&mut self) {
        let mut slot = lock(&self.plugin.starting_cancel);
        if slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, &self.cancel)) {
            *slot = None;
        }
    }
}

/// The key a call's result is remembered under: the function, the workbook it ran in and the
/// arguments it was given.
fn cache_key(decl: &FunctionDecl, document: &Json, args_json: &[Json]) -> String {
    format!("{}\u{0}{}\u{0}{}\u{0}{}", decl.name, document["id"], document["path"], Json::Array(args_json.to_vec()))
}

impl Plugin {
    fn new(manifest: Manifest, dir: PathBuf) -> Plugin {
        Plugin {
            manifest,
            state: Mutex::new((State::Idle, 0)),
            starting: Mutex::new(()),
            starting_cancel: Mutex::new(None),
            cache: Mutex::new(ResultCache::new()),
            invalidated: std::sync::atomic::AtomicU64::new(0),
            latest_generation: std::sync::atomic::AtomicU64::new(0),
            counted_failure_generation: std::sync::atomic::AtomicU64::new(0),
            enabled: std::sync::atomic::AtomicBool::new(true),
            source: install::read_source(&dir),
            dir,
            notifier: Mutex::new(None),
            blocked: Mutex::new(Vec::new()),
            registered: Mutex::new(None),
            failed: std::sync::atomic::AtomicBool::new(false),
            retired: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Records that the plugin failed too often (its state is `Failed`).
    fn mark_failed(&self) {
        self.failed.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stopped after failing too often, until reloaded or turned off and on.
    pub fn failed(&self) -> bool {
        self.failed.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Why it's blocked (manifest 1.3); empty when it isn't.
    pub fn blocked_by(&self) -> Vec<requires::Blocker> {
        lock(&self.blocked).clone()
    }

    pub fn is_blocked(&self) -> bool {
        !lock(&self.blocked).is_empty()
    }

    /// Turned on and not blocked: its functions, commands, ribbon and menu items are there.
    pub fn active(&self) -> bool {
        self.enabled() && !self.is_blocked()
    }

    /// Refuses a blocked plugin, naming the first reason.
    fn check_blocked(&self) -> Result<(), String> {
        match lock(&self.blocked).first() {
            Some(b) => Err(format!("plugin {} is blocked: {}", self.manifest.id, b.message)),
            None => Ok(()),
        }
    }

    /// Starts the required add-ins that aren't running yet, before this one starts (they start
    /// first). Nothing to do when this one is already running or busy. With a deadline, their
    /// startup counts against the caller's budget.
    fn start_requirements(&self, deadline: Option<std::time::Instant>) -> Result<(), String> {
        if self.manifest.requires.addins.is_empty() || !self.enabled() {
            return Ok(());
        }
        let idle = match self.state.try_lock() {
            Ok(g) => !matches!(g.0, State::Running(_)),
            Err(std::sync::TryLockError::Poisoned(g)) => !matches!(g.into_inner().0, State::Running(_)),
            Err(std::sync::TryLockError::WouldBlock) => false,
        };
        if !idle {
            return Ok(());
        }
        for r in self.manifest.requires.required() {
            if deadline.is_some_and(|d| d.checked_duration_since(std::time::Instant::now()).is_none_or(|left| left.is_zero())) {
                return Err(format!("{} ran out of time starting its required add-ins", self.manifest.id));
            }
            let Some(dep) = get(&r.id) else { continue };
            if dep.manifest.office.is_some() || BUSY.with(|b| b.borrow().contains(&dep.manifest.id)) {
                continue;
            }
            let started = match deadline {
                Some(deadline) => dep.connection_until(Some(deadline)).map(|_| ()),
                None => dep.ensure_running(),
            };
            started.map_err(|e| format!("{} needs {}, which couldn't start: {e}", self.manifest.id, dep.manifest.name))?;
        }
        Ok(())
    }

    /// Sends a request and waits for its result, starting the plugin when needed.
    fn request(&self, method: &str, params: Json, timeout: Duration) -> Result<Json, String> {
        self.request_with(method, params, timeout, &mut |_, _| Err(HostError::unknown()))
    }

    /// [`Plugin::request`], answering the plugin's `host/…` requests with `host` meanwhile.
    fn request_with(&self, method: &str, params: Json, timeout: Duration, host: &mut HostHandler<'_>) -> Result<Json, String> {
        // The deadline starts here, before a blocked or busy connection can delay acquisition.
        let deadline = std::time::Instant::now() + timeout;
        self.request_until(method, params, timeout, deadline, host)
    }

    /// [`Plugin::request_with`] with an absolute deadline shared with the caller: queue waiting,
    /// connection-mutex acquisition and delivery all use one budget (document events).
    pub(crate) fn request_until(
        &self,
        method: &str,
        params: Json,
        timeout: Duration,
        deadline: std::time::Instant,
        host: &mut HostHandler<'_>,
    ) -> Result<Json, String> {
        // A host request of this plugin's (a macro writing cells) can recalculate a formula that
        // calls the plugin again: that waits for nobody, it fails (the cell shows #VALUE!).
        if BUSY.with(|b| b.borrow().contains(&self.manifest.id)) {
            return Err(format!("plugin {} is busy", self.manifest.id));
        }
        self.check_blocked()?;
        let expired = || format!("{method} took longer than {} ms", timeout.as_millis());
        if deadline.checked_duration_since(std::time::Instant::now()).is_none_or(|left| left.is_zero()) {
            return Err(expired());
        }
        self.start_requirements(Some(deadline))
            .map_err(|e| if deadline.checked_duration_since(std::time::Instant::now()).is_none_or(|left| left.is_zero()) { expired() } else { e })?;
        let was_failed = self.failed();
        BUSY.with(|b| b.borrow_mut().push(self.manifest.id.clone()));
        let r = self.request_inner(method, params, timeout, deadline, host);
        BUSY.with(|b| {
            let mut b = b.borrow_mut();
            if let Some(i) = b.iter().rposition(|x| *x == self.manifest.id) {
                b.remove(i);
            }
        });
        // Failing for good blocks the add-ins that need this one.
        if self.failed() != was_failed {
            refresh();
        }
        r
    }

    fn request_inner(
        &self,
        method: &str,
        params: Json,
        timeout: Duration,
        deadline: std::time::Instant,
        host: &mut HostHandler<'_>,
    ) -> Result<Json, String> {
        let expired = || format!("{method} took longer than {} ms", timeout.as_millis());
        let left = || deadline.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero());
        let _ = left().ok_or_else(expired)?;
        let running = self.connection_until(Some(deadline)).map_err(|e| if left().is_none() { expired() } else { e })?;
        let _ = left().ok_or_else(expired)?;
        let Some(mut conn) = lock_connection(&running, deadline) else {
            // Nothing was sent: another request holding the connection is not a plugin failure
            // and must not count towards stopping it.
            return Err(expired());
        };
        let left = left().ok_or_else(expired)?;
        let result = conn.request_with(method, params, left, host);
        drop(conn);
        self.finish_request(&running, result)
    }

    /// Records a request's outcome. A fatal failure stops the process; no state lock is held while
    /// the request itself ran.
    fn finish_request(&self, running: &Arc<Running>, result: Result<Json, RequestError>) -> Result<Json, String> {
        let e = match result {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        if !e.fatal {
            return Err(e.message);
        }
        let was_failed = self.failed();
        {
            let mut guard = lock(&self.state);
            let (state, failures) = &mut *guard;
            // Only this process's outcome counts: a stop, unload or replacement moved the state on.
            if matches!(state, State::Running(cur) if Arc::ptr_eq(cur, running)) {
                *failures += 1;
                self.counted_failure_generation
                    .store(self.latest_generation.load(std::sync::atomic::Ordering::SeqCst), std::sync::atomic::Ordering::SeqCst);
                log::warn!("plugin {}: {} (failure {failures} of {MAX_FAILURES})", self.manifest.id, e.message);
                *state = if *failures >= MAX_FAILURES {
                    self.mark_failed();
                    State::Failed(format!("stopped after {failures} failures: {}", e.message))
                } else {
                    State::Idle
                };
                *lock(&self.notifier) = None;
            }
        }
        shutdown_running_soon(running.clone());
        if self.failed() != was_failed {
            refresh();
        }
        Err(e.message)
    }

    /// The running process, starting it (and the ones it requires) when needed. Neither the state
    /// lock nor the start lock is held across the `initialize` request.
    fn connection(&self) -> Result<Arc<Running>, String> {
        self.connection_until(None)
    }

    /// [`Plugin::connection`], with startup (required add-ins, the start lock and `initialize`)
    /// bounded by `deadline` when one is given.
    fn connection_until(&self, deadline: Option<std::time::Instant>) -> Result<Arc<Running>, String> {
        if self.retired.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(format!("plugin {} was removed", self.manifest.id));
        }
        if self.manifest.office.is_some() {
            return Err(format!("{} is an Office add-in: it runs in its task pane", self.manifest.id));
        }
        self.check_blocked()?;
        if let Some(r) = self.current_running() {
            return Ok(r);
        }
        self.start_requirements(deadline)?;
        let Some(_starting) = lock_starting_until(&self.starting, deadline) else {
            return Err(format!("plugin {} couldn't start in time", self.manifest.id));
        };
        if let Some(r) = self.current_running() {
            return Ok(r);
        }
        {
            let guard = lock(&self.state);
            // Checked under the lock: turning off stores the flag, then stops the process under it.
            if !self.enabled() {
                return Err(format!("plugin {} is turned off", self.manifest.id));
            }
            if let State::Failed(why) = &guard.0 {
                return Err(why.clone());
            }
        }
        let generation = next_connection_generation();
        {
            // Published under the state lock: a flood from the old generation either sees the old
            // generation and fails first, or sees G+1 atomically and cannot fail the restart.
            // A failure that won the race against the earlier check is honored here too.
            let guard = lock(&self.state);
            if let State::Failed(why) = &guard.0 {
                return Err(why.clone());
            }
            self.latest_generation.store(generation, std::sync::atomic::Ordering::SeqCst);
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        *lock(&self.starting_cancel) = Some(cancel.clone());
        // Recheck after publishing: a disable between the first check and here must cancel
        // this start instead of leaving it uncancellable.
        if !self.enabled() {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(format!("plugin {} is turned off", self.manifest.id));
        }
        let _starting = StartingCancel { plugin: self, cancel: cancel.clone() };
        let mut conn = match Connection::start(&self.manifest, &self.dir, generation, cancel.clone()) {
            Ok(conn) => conn,
            Err(e) => {
                self.count_failure(&e);
                return Err(e);
            }
        };
        let mut host_info =
            json!({"id": HOST_ID, "name": "GridCraft", "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL, "features": FEATURES});
        let language = host_language();
        if !language.is_empty() {
            host_info["language"] = json!(language);
        }
        host_info["collab"] = json!({
            "formats": [gridcraft_collab::FORMAT],
            "app": gridcraft_collab::APP,
            "schema": gridcraft_collab::SCHEMA,
            "encryption": ["aes-256-gcm"],
        });
        let init = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "host": host_info,
            "plugin": {"id": self.manifest.id, "dir": self.dir.display().to_string()},
            // Manifest 1.3: every installed add-in, so this one can adapt to optional ones.
            "addins": list().iter().map(|p| json!({
                "id": p.manifest.id, "version": p.manifest.version, "enabled": p.active() && !p.failed(),
            })).collect::<Vec<_>>(),
        });
        let init_timeout = match deadline {
            Some(deadline) => match deadline.checked_duration_since(std::time::Instant::now()).filter(|left| !left.is_zero()) {
                Some(left) => left.min(INIT_TIMEOUT),
                None => return Err(format!("plugin {} couldn't start in time", self.manifest.id)),
            },
            None => INIT_TIMEOUT,
        };
        if let Err(e) = conn.request("initialize", init, init_timeout) {
            let was_failed = self.failed();
            {
                let mut guard = lock(&self.state);
                let (state, failures) = &mut *guard;
                let generation = self.latest_generation.load(std::sync::atomic::Ordering::SeqCst);
                if generation == 0 || self.counted_failure_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                    *failures += 1;
                    if generation > 0 {
                        self.counted_failure_generation.store(generation, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                if *failures >= MAX_FAILURES {
                    *state = State::Failed(format!("stopped after {failures} failures: {}", e.message));
                    self.mark_failed();
                }
            }
            if self.failed() != was_failed {
                refresh();
            }
            return Err(e.message);
        }
        let notifier = conn.sender();
        let running = Arc::new(Running { conn: Mutex::new(conn), cancel });
        {
            let mut guard = lock(&self.state);
            if !self.enabled() || self.retired.load(std::sync::atomic::Ordering::Relaxed) || self.is_blocked() || matches!(guard.0, State::Failed(_))
            {
                drop(guard);
                shutdown_running(&running);
                return Err(format!("plugin {} was stopped while starting", self.manifest.id));
            }
            *lock(&self.notifier) = notifier;
            guard.0 = State::Running(running.clone());
        }
        Ok(running)
    }

    /// The process, when one is running.
    fn current_running(&self) -> Option<Arc<Running>> {
        match &lock(&self.state).0 {
            State::Running(r) => Some(r.clone()),
            _ => None,
        }
    }

    /// Starts the process when it isn't running (protocol 2: a transport runs while it's in a
    /// room, not only during calls).
    pub fn ensure_running(&self) -> Result<(), String> {
        self.connection().map(|_| ())
    }

    /// Sends a notification (protocol 2), without waiting for a request in progress.
    pub fn notify(&self, method: &str, params: Json) -> Result<(), String> {
        let n = lock(&self.notifier).clone().ok_or_else(|| format!("plugin {} isn't running", self.manifest.id))?;
        n.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Answers one of the plugin's own requests (protocol 2's *anytime* requests).
    pub fn respond(&self, id: &Json, answer: Result<Json, HostError>) -> Result<(), String> {
        let n = lock(&self.notifier).clone().ok_or_else(|| format!("plugin {} isn't running", self.manifest.id))?;
        let msg = match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": e.code, "message": e.message, "data": e.data}}),
        };
        n.send(&msg)
    }

    /// Records a failure that happened outside a request (the process exited, a message was too
    /// long). The next use starts it again, until it failed too often.
    pub fn count_failure(&self, why: &str) {
        self.count_failure_generation(why, 0);
    }

    /// Records an out-of-request failure for a connection generation. A stale generation (a
    /// process a replacement already replaced) says nothing about the current one, and an exit
    /// notice for a generation whose failed request was already counted does not count twice.
    pub fn count_failure_generation(&self, why: &str, generation: u64) {
        let was_failed = self.failed();
        self.count_failure_inner(why, generation);
        if self.failed() != was_failed {
            refresh();
        }
    }

    fn count_failure_inner(&self, why: &str, generation: u64) {
        let mut stopped = None;
        {
            let mut guard = lock(&self.state);
            let (state, failures) = &mut *guard;
            if generation > 0 {
                let latest = self.latest_generation.load(std::sync::atomic::Ordering::SeqCst);
                if latest != generation || self.counted_failure_generation.load(std::sync::atomic::Ordering::SeqCst) == generation {
                    return;
                }
                self.counted_failure_generation.store(generation, std::sync::atomic::Ordering::SeqCst);
            }
            *failures += 1;
            log::warn!("plugin {}: {why} (failure {failures} of {MAX_FAILURES})", self.manifest.id);
            if *failures >= MAX_FAILURES {
                self.mark_failed();
                if let State::Running(r) = std::mem::replace(state, State::Failed(format!("stopped after {failures} failures: {why}"))) {
                    stopped = Some(r);
                }
                *lock(&self.notifier) = None;
            }
        }
        if let Some(r) = stopped {
            shutdown_running(&r);
        }
    }

    /// The newest connection generation this plugin started (0 before any): a push or exit
    /// event from a superseded or replaced process is told apart by it, even while idle.
    pub fn latest_generation(&self) -> u64 {
        self.latest_generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The process exited on its own: it's started again on next use. An exit notice from a
    /// superseded generation is ignored under the state lock so a replacement stays running.
    pub fn exited(&self, generation: u64) {
        let old = {
            let mut guard = lock(&self.state);
            if generation > 0 && self.latest_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                return;
            }
            *lock(&self.notifier) = None;
            if matches!(guard.0, State::Running(_)) { std::mem::replace(&mut guard.0, State::Idle) } else { State::Idle }
        };
        if let State::Running(r) = old {
            shutdown_running(&r);
        }
    }

    /// Fails the plugin only if the given connection generation is still current, checked and
    /// changed under the state lock so a concurrent restart to a newer generation wins.
    pub(crate) fn fail_if_generation(&self, generation: u64, why: &str) -> bool {
        let was_failed = self.failed();
        let old = {
            let mut guard = lock(&self.state);
            if self.latest_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                return false;
            }
            let old = std::mem::replace(&mut guard.0, State::Failed(why.to_string()));
            self.mark_failed();
            *lock(&self.notifier) = None;
            old
        };
        if let State::Running(r) = old {
            shutdown_running(&r);
        }
        log::warn!("plugin {}: {why}", self.manifest.id);
        if !was_failed {
            refresh();
        }
        true
    }

    /// Stops the plugin and marks it failed (it flooded the app, say) until it is reloaded.
    pub fn fail(&self, why: &str) {
        let was_failed = self.failed();
        let old = {
            let mut guard = lock(&self.state);
            let old = std::mem::replace(&mut guard.0, State::Failed(why.to_string()));
            self.mark_failed();
            *lock(&self.notifier) = None;
            old
        };
        if let State::Running(r) = old {
            shutdown_running(&r);
        }
        log::warn!("plugin {}: {why}", self.manifest.id);
        if !was_failed {
            refresh();
        }
    }

    /// A co-editing transport (its manifest has `collab`).
    pub fn is_transport(&self) -> bool {
        self.manifest.collab.is_some() && self.manifest.office.is_none()
    }

    /// Calls one of the plugin's functions. Errors become `#VALUE!` (logged).
    fn call_function(&self, decl: &FunctionDecl, args: &[Value]) -> Value {
        if values::cell_count(args) > values::MAX_CELLS || !values::within_arg_limit(args) {
            return Value::Error(CellError::Value);
        }
        // A plugin that failed too often answers with an error, even for arguments whose result
        // is still cached: the cache outlives the failure, and the call must not succeed.
        if self.failed() {
            return Value::Error(CellError::Value);
        }
        let args_json: Vec<Json> = args.iter().map(values::to_json).collect();
        // Protocol 2.2: the workbook whose formula calls it. A result is kept per workbook (and
        // per file: saving under a new name asks again), since it may depend on which one it is.
        let document = gridcraft_calc::external::document().map(|d| json!({"path": d.path, "name": d.name, "id": d.id})).unwrap_or(Json::Null);
        let key = (!decl.volatile).then(|| cache_key(&decl, &document, &args_json));
        if let Some(k) = &key
            && let Some((v, blanks)) = lock(&self.cache).get(k)
        {
            if *blanks {
                gridcraft_calc::external::note_blanks_from(&decl.name);
            }
            return v.clone();
        }
        let generation = self.invalidated.load(std::sync::atomic::Ordering::SeqCst);
        let timeout = Duration::from_millis(decl.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(1, MAX_TIMEOUT_MS));
        match self.request("functions/call", json!({"name": decl.name, "args": args_json, "document": document}), timeout) {
            Ok(result) => {
                let Some(value) = result.get("value") else {
                    log::warn!("plugin {}: {}: the reply has no `value`", self.manifest.id, decl.name);
                    return Value::Error(CellError::Value);
                };
                let (v, blanks) = values::from_json_result(value);
                if blanks {
                    gridcraft_calc::external::note_blanks_from(&decl.name);
                }
                if let Some(k) = key {
                    let mut cache = lock(&self.cache);
                    if self.invalidated.load(std::sync::atomic::Ordering::SeqCst) == generation {
                        // A result too big to keep is returned to this recalculation only.
                        cache.insert(k, &v, blanks);
                    }
                }
                v
            }
            Err(e) => {
                log::warn!("plugin {}: {}: {e}", self.manifest.id, decl.name);
                Value::Error(CellError::Value)
            }
        }
    }

    /// `ready` (not started), `running`, or `failed: …`.
    /// False once turned off with [`set_enabled`].
    pub fn enabled(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn status(&self) -> String {
        if !self.enabled() {
            return "off".into();
        }
        if let Some(b) = lock(&self.blocked).first() {
            return format!("blocked: {}", b.message);
        }
        match &lock(&self.state).0 {
            State::Idle => "ready".into(),
            State::Running(_) => "running".into(),
            State::Failed(why) => format!("failed: {why}"),
        }
    }

    /// `disabled` (turned off), `blocked` (manifest 1.3), `failed`, `running` or `loaded` (not
    /// started yet).
    pub fn state(&self) -> &'static str {
        if !self.enabled() {
            "disabled"
        } else if self.is_blocked() {
            "blocked"
        } else if self.failed() {
            "failed"
        } else {
            match self.state.try_lock() {
                Ok(g) if !matches!(g.0, State::Running(_)) => "loaded",
                Err(std::sync::TryLockError::Poisoned(g)) if !matches!(g.get_ref().0, State::Running(_)) => "loaded",
                _ => "running",
            }
        }
    }

    /// The plugin as `plugins.list` reports it.
    pub fn info(&self) -> Json {
        let m = &self.manifest;
        json!({
            "state": self.state(),
            "blockedBy": self.blocked_by(),
            "requires": m.requires,
            "requiredBy": required_by(&m.id),
            "id": m.id,
            "name": m.name,
            "version": m.version,
            "description": m.description,
            "homepage": m.homepage,
            "author": m.author,
            "apps": m.apps,
            "enabled": self.enabled(),
            "dir": self.dir.display().to_string(),
            "source": self.source.clone().unwrap_or(Json::Null),
            "status": self.status(),
            "functions": m.functions.iter().map(|f| json!({
                "name": f.name, "signature": f.signature, "description": f.description, "volatile": f.volatile,
            })).collect::<Vec<_>>(),
            "commands": m.commands.iter().map(|c| json!({
                "id": c.id, "label": c.label, "description": c.description, "params": c.params,
            })).collect::<Vec<_>>(),
            "ui": m.ui,
            "kind": if m.office.is_some() { "office" } else { "native" },
            "collab": m.collab,
            "office": m.office.as_ref().map(|o| json!({
                "id": o.office_id, "permissions": o.permissions, "sourceLocation": o.source_location,
                "requirements": o.requirements, "iconUrl": o.icon_url,
            })),
        })
    }

    fn stop(&self) {
        if let Some(cancel) = lock(&self.starting_cancel).as_ref() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let old = {
            let mut guard = lock(&self.state);
            *lock(&self.notifier) = None;
            // Blocking a failed add-in stops its process but must not erase the permanent failure:
            // only turning the add-in itself back on gives it a fresh start.
            if matches!(guard.0, State::Failed(_)) {
                return;
            }
            std::mem::replace(&mut guard.0, State::Idle)
        };
        if let State::Running(r) = old {
            shutdown_running(&r);
        }
    }
}

#[cfg(test)]
pub(crate) fn remaining_timeout(started: std::time::Instant, timeout: Duration) -> Option<Duration> {
    timeout.checked_sub(started.elapsed()).filter(|left| !left.is_zero())
}

/// Stops a running process without making the caller wait for its `shutdown` handshake.
fn shutdown_running_soon(running: Arc<Running>) {
    running.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = std::thread::Builder::new().name("plugin-shutdown".into()).spawn(move || {
        if let Ok(mut conn) = running.conn.lock() {
            conn.shutdown();
        }
    });
    #[cfg(target_arch = "wasm32")]
    if let Ok(mut conn) = running.conn.try_lock() {
        conn.shutdown();
    }
}

/// Stops a running process: an in-flight request gives up at once instead of waiting for its
/// timeout. Never called while the state lock is held.
fn shutdown_running(running: &Running) {
    running.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut conn) = running.conn.try_lock() {
        conn.shutdown();
    }
}

/// A plugin function as the calculation engine sees it.
struct PluginFunction {
    plugin: Arc<Plugin>,
    decl: FunctionDecl,
}

impl gridcraft_calc::external::ExternalFunction for PluginFunction {
    fn call(&self, args: &[Value]) -> Value {
        self.plugin.call_function(&self.decl, args)
    }
    fn volatile(&self) -> bool {
        self.decl.volatile
    }
    fn min_args(&self) -> usize {
        self.decl.min_args
    }
    fn max_args(&self) -> usize {
        self.decl.max_args
    }
}

// ---------------------------------------------------------------- the registry

fn language_slot() -> &'static Mutex<String> {
    static LANGUAGE: OnceLock<Mutex<String>> = OnceLock::new();
    LANGUAGE.get_or_init(|| Mutex::new(String::new()))
}

/// Sets the UI language plugins are told about (`initialize`'s `host.language`, a BCP 47 tag
/// such as `it`). Plugins started from now on get it; empty leaves it out.
pub fn set_host_language(tag: &str) {
    let tag: String = tag.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(35).collect();
    *lock(language_slot()) = tag;
}

/// The UI language plugins are told about (empty: none).
pub fn host_language() -> String {
    lock(language_slot()).clone()
}

/// Plugins are application-wide, like Excel's add-ins: one set per process.
fn loaded() -> &'static Mutex<Vec<Arc<Plugin>>> {
    static LOADED: OnceLock<Mutex<Vec<Arc<Plugin>>>> = OnceLock::new();
    LOADED.get_or_init(|| Mutex::new(Vec::new()))
}

/// The plugin with this id.
pub fn get(id: &str) -> Option<Arc<Plugin>> {
    lock(loaded()).iter().find(|p| p.manifest.id == id).cloned()
}

/// Every loaded plugin, in load order.
pub fn list() -> Vec<Arc<Plugin>> {
    lock(loaded()).clone()
}

/// Loads the plugin in `path` (a folder holding `plugin.json`, or the manifest itself). A plugin
/// with the same id is unloaded first. The process starts on first use.
pub fn load(path: &Path) -> Result<Arc<Plugin>, String> {
    let (manifest, dir) = read_manifest(path)?;
    install(manifest, dir)
}

/// Reads the manifest in `path` (a folder holding `plugin.json` or `manifest.xml`, or the
/// manifest itself) without loading it. Returns it and the plugin's folder.
pub fn read_manifest(path: &Path) -> Result<(Manifest, PathBuf), String> {
    let (dir, file) = if path.is_dir() {
        // An Office add-in's folder holds `manifest.xml` instead of `plugin.json`.
        let office = path.join(office::MANIFEST_FILE);
        let file = if !path.join(MANIFEST).is_file() && office.is_file() { office } else { path.join(MANIFEST) };
        (path.to_path_buf(), file)
    } else {
        (path.parent().unwrap_or(Path::new(".")).to_path_buf(), path.to_path_buf())
    };
    let len = std::fs::metadata(&file).map_err(|e| format!("{}: {e}", file.display()))?.len();
    if len > MAX_MANIFEST_BYTES {
        return Err(format!("{}: manifest larger than 1 MiB", file.display()));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let is_office = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    let manifest = if is_office { office::parse_manifest(&text, HOST_ID)? } else { Manifest::parse(&text)? };
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    Ok((manifest, dir))
}

/// Installs a parsed manifest (tests and [`load`]).
pub fn install(manifest: Manifest, dir: PathBuf) -> Result<Arc<Plugin>, String> {
    let _one = lock(&REFRESH_LOCK);
    let previous = get(&manifest.id);
    for f in &manifest.functions {
        let ours = previous.as_ref().is_some_and(|p| p.manifest.functions.iter().any(|g| g.name == f.name));
        let taken = list().into_iter().find(|p| p.manifest.id != manifest.id && p.enabled() && p.manifest.functions.iter().any(|g| g.name == f.name));
        if let Some(p) = taken {
            return Err(format!("function {} is already provided by plugin {}", f.name, p.manifest.id));
        }
        if !ours && gridcraft_calc::is_known_function(&f.name) {
            return Err(format!("function {} is a built-in function", f.name));
        }
    }
    if previous.is_some() {
        remove_unlocked(&manifest.id);
    }
    let plugin = Arc::new(Plugin::new(manifest, dir));
    lock(loaded()).push(plugin.clone());
    log::info!("plugin {} {} loaded from {}", plugin.manifest.id, plugin.manifest.version, plugin.dir.display());
    // Its requirements, and those of the add-ins that need it, are resolved again; that registers
    // its functions unless it's blocked.
    refresh_locked();
    Ok(plugin)
}

/// Registers or unregisters the plugin's functions to match whether it's active. A name another
/// plugin took meanwhile stays with that plugin.
fn sync_functions(plugin: &Arc<Plugin>) {
    let want = plugin.active();
    let mut registered = lock(&plugin.registered);
    match (want, registered.is_some()) {
        (true, false) => {
            let mut names = Vec::new();
            for f in &plugin.manifest.functions {
                if gridcraft_calc::is_known_function(&f.name) {
                    log::warn!("plugin {}: function {} is now provided by something else", plugin.manifest.id, f.name);
                    continue;
                }
                gridcraft_calc::external::register(&f.name, Arc::new(PluginFunction { plugin: plugin.clone(), decl: f.clone() }));
                names.push(f.name.clone());
            }
            *registered = Some(names);
        }
        (false, true) => {
            for name in registered.take().unwrap_or_default() {
                gridcraft_calc::external::unregister(&name);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- requirements (manifest 1.3)

fn resolution() -> &'static Mutex<requires::Resolution> {
    static RESOLUTION: OnceLock<Mutex<requires::Resolution>> = OnceLock::new();
    RESOLUTION.get_or_init(|| Mutex::new(requires::Resolution::default()))
}

/// This app as requirements see it: its version, protocol, features and the Office.js API sets.
pub fn host_info() -> requires::HostInfo {
    requires::HostInfo {
        id: HOST_ID.into(),
        name: "GridCraft".into(),
        version: version::Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(version::Version::new(0, 0, 0)),
        protocol: version::Version::parse(PROTOCOL).unwrap_or(version::Version::new(1, 0, 0)),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        api_sets: office::API_SETS.iter().map(|(n, (major, minor))| (n.to_string(), version::Version::new(*major, *minor, 0))).collect(),
        methods: office::API_METHODS.iter().map(|m| m.to_string()).collect(),
    }
}

/// The loaded plugins as [`requires::resolve`] sees them.
pub fn nodes() -> Vec<requires::Node> {
    list().iter().map(|p| node_of(p)).collect()
}

fn node_of(p: &Plugin) -> requires::Node {
    requires::Node {
        id: p.manifest.id.clone(),
        name: p.manifest.name.clone(),
        version: p.manifest.version.clone(),
        enabled: p.enabled(),
        failed: p.failed(),
        requires: p.manifest.requires.clone(),
        office: p.manifest.office.as_ref().map(|o| requires::OfficeNeeds { sets: o.requirements.clone(), methods: o.methods.clone() }),
    }
}

/// Resolves every loaded plugin's requirements together and applies the outcome: blocked
/// plugins lose their functions (and their process stops), unblocked ones get them back. Runs
/// whenever plugins arrive, leave or turn on or off, and when one fails for good.
static REFRESH_LOCK: Mutex<()> = Mutex::new(());

pub fn refresh() -> requires::Resolution {
    let _one = lock(&REFRESH_LOCK);
    refresh_locked()
}

/// One resolution at a time, from snapshot to applying it, serialized with install/remove.
fn refresh_locked() -> requires::Resolution {
    let plugins = list();
    let nodes: Vec<requires::Node> = plugins.iter().map(|p| node_of(p)).collect();
    let r = requires::resolve(&nodes, &host_info());
    for p in &plugins {
        let now = r.blocked.get(&p.manifest.id).cloned().unwrap_or_default();
        let was_blocked = {
            let mut b = lock(&p.blocked);
            let was = !b.is_empty();
            *b = now;
            was
        };
        let blocked = p.is_blocked();
        if blocked && !was_blocked {
            log::info!("plugin {} is blocked: {}", p.manifest.id, p.blocked_by().first().map(|b| b.message.as_str()).unwrap_or(""));
        }
        sync_functions(p);
        if blocked {
            // A reply already in flight must not write a result after this clear.
            p.invalidated.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            lock(&p.cache).clear();
            // Not while it's answering (this may run from inside one of its requests).
            let old = match p.state.try_lock() {
                Ok(mut guard) => {
                    *lock(&p.notifier) = None;
                    // Blocking a failed plugin stops its process but must not erase the permanent
                    // failure: only turning the plugin off and on (or reloading it) does that.
                    if matches!(guard.0, State::Failed(_)) { None } else { Some(std::mem::replace(&mut guard.0, State::Idle)) }
                }
                Err(_) => None,
            };
            if let Some(State::Running(r)) = old {
                shutdown_running(&r);
            }
        }
    }
    *lock(resolution()) = r.clone();
    r
}

/// The loaded plugins that require `id` (not optionally).
pub fn required_by(id: &str) -> Vec<String> {
    lock(resolution()).required_by.get(id).cloned().unwrap_or_default()
}

/// The plugins in start order: required ones before those that need them.
pub fn start_order() -> Vec<String> {
    lock(resolution()).order.clone()
}

/// The turned-on plugins that need `id`, directly or through others (what turning it off or
/// removing it would block), in start order.
pub fn dependents(id: &str) -> Vec<String> {
    let r = lock(resolution()).clone();
    let mut out: Vec<String> = Vec::new();
    let mut todo = vec![id.to_string()];
    while let Some(x) = todo.pop() {
        for u in r.required_by.get(&x).into_iter().flatten() {
            if u != id && !out.contains(u) && get(u).is_some_and(|p| p.enabled()) {
                out.push(u.clone());
                todo.push(u.clone());
            }
        }
        if out.len() > 10_000 {
            break;
        }
    }
    out.sort_by_key(|x| r.order.iter().position(|o| o == x));
    out
}

/// Installing `manifest` would put it out of range for these turned-on plugins that require it.
pub fn conflicts(manifest: &Manifest) -> Vec<requires::Conflict> {
    requires::conflicts(&nodes(), &manifest.id, &manifest.name, &manifest.version)
}

/// `id`'s requirements that are missing or out of range (optional ones too).
pub fn missing(id: &str) -> Vec<requires::Missing> {
    let all = nodes();
    all.iter().find(|n| n.id == id).map(|n| requires::missing(n, &all)).unwrap_or_default()
}

/// `plugins.requirements`: whether `id`'s requirements are met, and the tree of the add-ins it
/// needs (`{id, need, have, state, optional, children}`, `state` `missing` for one that isn't
/// installed). Bounded by [`requires::MAX_DEPTH`] and cycles.
pub fn requirements(id: &str) -> Result<Json, String> {
    let p = get(id).ok_or_else(|| format!("no plugin `{id}` is loaded"))?;
    // A wide graph (eight add-ins per layer, eight layers) has millions of leaves even though
    // depth and cycles are bounded, so the reply keeps a shared node budget; a branch cut off by
    // it is marked `truncated`.
    const MAX_NODES: usize = 4_000;
    fn tree(p: &Plugin, seen: &mut Vec<String>, depth: usize, budget: &Cell<usize>) -> Vec<Json> {
        p.manifest
            .requires
            .addins
            .iter()
            .map(|r| {
                if budget.get() == 0 {
                    return json!({"id": r.id, "truncated": true, "children": []});
                }
                budget.set(budget.get() - 1);
                let dep = get(&r.id);
                let has_children = dep.as_ref().is_some_and(|d| !d.manifest.requires.addins.is_empty());
                let mut node = json!({
                    "id": r.id, "name": dep.as_ref().map(|d| d.manifest.name.clone()).unwrap_or_else(|| r.label()),
                    "need": r.need(), "have": dep.as_ref().map(|d| d.manifest.version.clone()),
                    "state": dep.as_ref().map_or("missing", |d| d.state()), "optional": r.optional, "why": r.why,
                    "github": r.github, "children": [],
                });
                if let Some(d) = dep
                    && depth < requires::MAX_DEPTH
                    && !seen.contains(&r.id)
                    && budget.get() > 0
                {
                    seen.push(r.id.clone());
                    node["children"] = Json::Array(tree(&d, seen, depth + 1, budget));
                    seen.pop();
                } else if has_children && budget.get() == 0 {
                    node["truncated"] = json!(true);
                }
                node
            })
            .collect()
    }

    let budget = Cell::new(MAX_NODES);
    let mut seen = vec![id.to_string()];
    Ok(json!({
        "id": id,
        "satisfied": !p.is_blocked(),
        "blockedBy": p.blocked_by(),
        "tree": tree(&p, &mut seen, 0, &budget),
    }))
}

/// Turns a loaded plugin off or back on. Off, it stays listed but its functions are gone
/// (formulas show `#NAME?` after the next recalculation), its commands are refused and its process
/// is stopped. Turning it on fails when another plugin has taken one of its function names since.
/// Returns whether anything changed.
pub fn set_enabled(id: &str, on: bool) -> Result<bool, String> {
    let _one = lock(&REFRESH_LOCK);
    let plugin = get(id).ok_or_else(|| format!("no plugin `{id}` is loaded"))?;
    if plugin.enabled() == on {
        return Ok(false);
    }
    if on {
        if let Some((f, owner)) = plugin.manifest.functions.iter().find_map(|f| {
            let taken = list().into_iter().find(|p| p.manifest.id != id && p.enabled() && p.manifest.functions.iter().any(|g| g.name == f.name));
            taken.map(|p| (f, p))
        }) {
            return Err(format!("can't turn {id} on: function {} is now provided by plugin {}", f.name, owner.manifest.id));
        }
        if let Some(f) = plugin.manifest.functions.iter().find(|f| gridcraft_calc::is_known_function(&f.name)) {
            return Err(format!("can't turn {id} on: function {} is now provided by something else", f.name));
        }
        // A plugin that failed too often gets a fresh start.
        let old = std::mem::replace(&mut *lock(&plugin.state), (State::Idle, 0));
        plugin.failed.store(false, std::sync::atomic::Ordering::Relaxed);
        plugin.enabled.store(true, std::sync::atomic::Ordering::Relaxed);
        if let State::Running(r) = old.0 {
            shutdown_running(&r);
        }
    } else {
        plugin.enabled.store(false, std::sync::atomic::Ordering::Relaxed);
        plugin.stop();
        plugin.invalidated.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        lock(&plugin.cache).clear();
    }
    log::info!("plugin {id} turned {}", if on { "on" } else { "off" });
    // Registers or unregisters its functions, and blocks or unblocks the plugins that need it.
    refresh_locked();
    Ok(true)
}

/// Unloads a plugin: its functions disappear (formulas using them show `#NAME?` after the next
/// recalculation) and its process is asked to exit. True when it was loaded.
pub fn unload(id: &str) -> bool {
    let _one = lock(&REFRESH_LOCK);
    let removed = remove_unlocked(id);
    if removed {
        // The plugins that needed it are blocked now.
        refresh_locked();
    }
    removed
}

/// Takes a plugin out of the list, unregisters its functions and stops it (no resolution).
fn remove_unlocked(id: &str) -> bool {
    let plugin = {
        let mut all = lock(loaded());
        let Some(i) = all.iter().position(|p| p.manifest.id == id) else { return false };
        all.remove(i)
    };
    // Only the names it registered: one that's off or blocked owns none.
    for name in lock(&plugin.registered).take().unwrap_or_default() {
        gridcraft_calc::external::unregister(&name);
    }
    // Set before stopping: a start in flight either publishes first (and stop shuts it down) or
    // sees the flag and refuses to publish (connection's check under the state lock).
    plugin.retired.store(true, std::sync::atomic::Ordering::SeqCst);
    plugin.stop();

    true
}

/// Whether `p` is an installable plugin folder, not an installer's hidden staging/backup copy
/// (`.installing-…`, `.replaced-…`).
fn discoverable_plugin(p: &Path) -> bool {
    if p.file_name().and_then(std::ffi::OsStr::to_str).is_some_and(|n| n.starts_with('.')) {
        return false;
    }
    p.join(MANIFEST).is_file() || p.join(office::MANIFEST_FILE).is_file()
}

/// Plugin folders to load at startup: each folder in [`PATH_ENV`], then `extra`. A folder holding
/// `plugin.json` is one plugin; otherwise each of its subfolders holding one is.
/// Whether `root` itself or one of its immediate children holds a plugin manifest.
pub fn yields_plugins(root: &Path) -> bool {
    if discoverable_plugin(root) {
        return true;
    }
    std::fs::read_dir(root).ok().is_some_and(|mut it| {
        it.any(|e| {
            e.ok().is_some_and(|e| {
                let p = e.path();
                discoverable_plugin(&p)
                    || p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".replaced-"))
                        && (p.join(MANIFEST).is_file() || p.join(office::MANIFEST_FILE).is_file())
            })
        })
    })
}

/// The lock an install holds while it moves the predecessor aside and publishes the replacement.
pub(crate) fn install_lock(root: &Path, id: &str) -> std::io::Result<std::fs::File> {
    let path = root.join(format!(".install-{id}.lock"));
    let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)?;
    file.try_lock()?;
    Ok(file)
}

type InstallLeaseKey = (std::path::PathBuf, String);

fn install_leases() -> &'static Mutex<HashMap<InstallLeaseKey, std::fs::File>> {
    static LEASES: std::sync::LazyLock<Mutex<HashMap<InstallLeaseKey, std::fs::File>>> = std::sync::LazyLock::new(Default::default);
    &LEASES
}

fn install_lease_key(root: &Path, id: &str) -> InstallLeaseKey {
    (std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()), id.to_string())
}

pub(crate) fn hold_install_lease(root: &Path, id: &str, file: std::fs::File) {
    lock(install_leases()).insert(install_lease_key(root, id), file);
}

/// Whether this process already holds the install lease for `(root, id)`.
pub(crate) fn holds_install_lease(root: &Path, id: &str) -> bool {
    lock(install_leases()).contains_key(&install_lease_key(root, id))
}

pub(crate) fn release_install_lease(root: &Path, id: &str) {
    lock(install_leases()).remove(&install_lease_key(root, id));
}

fn install_is_live(root: &Path, id: &str) -> bool {
    let path = root.join(format!(".install-{id}.lock"));
    let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(path) else { return false };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => false,
    }
}

/// Restores `.replaced-<id>-<pid>` only when no install of that id is live. The install lock is
/// held across the move/publish window; a crash releases it with the process.
fn recover_replaced(root: &Path, entries: &[PathBuf]) {
    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(rest) = name.strip_prefix(".replaced-") else { continue };
        let Some((id, _pid)) = rest.rsplit_once('-') else { continue };
        if !id.is_empty() && !root.join(id).exists() && !install_is_live(root, id) {
            // Hold the install lock through the restore: a competing installer must not observe
            // the missing target and start publishing between the check and the rename.
            let Ok(_lock) = install_lock(root, id) else { continue };
            if root.join(id).exists() {
                continue;
            }
            let _ = std::fs::rename(path, root.join(id));
        }
    }
}

/// Scans `roots` (and only `roots`) for plugin folders.
pub fn discover_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        if discoverable_plugin(root) {
            out.push(root.clone());
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        let entries: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        recover_replaced(root, &entries);
        // Recovery may have renamed a restored backup into the canonical folder; read the root
        // again so the restored directory is included in this scan.
        let entries: Vec<PathBuf> = std::fs::read_dir(root).ok().into_iter().flat_map(|e| e.filter_map(|e| e.ok()).map(|e| e.path())).collect();
        let mut dirs: Vec<PathBuf> = entries.iter().filter(|p| discoverable_plugin(p)).cloned().collect();
        dirs.sort();
        out.extend(dirs);
    }
    out
}

/// Scans `GRIDCRAFT_PLUGIN_PATH` plus `extra`.
pub fn discover(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = std::env::var_os(PATH_ENV).map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    roots.extend(extra.iter().cloned());
    discover_roots(&roots)
}

/// Loads every plugin [`discover`] finds; failures are returned (and logged), not fatal.
pub fn autoload(extra: &[PathBuf]) -> Vec<(PathBuf, Result<String, String>)> {
    autoload_disabled(extra, &[])
}

/// [`autoload`] with the add-ins the user turned off before this process started: they load, but
/// their functions are unregistered before the next add-in is considered.
fn manifest_id(dir: &Path) -> Option<String> {
    let office = dir.join(office::MANIFEST_FILE);
    let (file, is_office) = if !dir.join(MANIFEST).is_file() && office.is_file() { (office, true) } else { (dir.join(MANIFEST), false) };
    let meta = std::fs::metadata(&file).ok()?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(file).ok()?;
    if is_office { office::parse_manifest(&text, HOST_ID).ok().map(|m| m.id) } else { Manifest::parse(&text).ok().map(|m| m.id) }
}

pub fn autoload_disabled(extra: &[PathBuf], disabled: &[String]) -> Vec<(PathBuf, Result<String, String>)> {
    autoload_disabled_in(&discover(extra), disabled)
}

/// Loads only the plugins under `roots` (no `GRIDCRAFT_PLUGIN_PATH` discovery).
fn autoload_disabled_in(roots: &[PathBuf], disabled: &[String]) -> Vec<(PathBuf, Result<String, String>)> {
    let mut dirs = roots.to_vec();
    // A plugin the user turned off must be loaded (and turned off) before an enabled plugin
    // claiming the same function names, or install would reject it as a duplicate.
    dirs.sort_by_key(|dir| {
        let off = manifest_id(dir).is_some_and(|id| disabled.iter().any(|d| d.eq_ignore_ascii_case(&id)));
        !off
    });
    dirs.into_iter()
        .map(|dir| {
            let r = load(&dir).map(|p| {
                let id = p.manifest.id.clone();
                if disabled.iter().any(|d| d.eq_ignore_ascii_case(&id)) {
                    let _ = set_enabled(&id, false);
                }
                id
            });
            if let Err(e) = &r {
                log::warn!("plugin {}: {e}", dir.display());
            }
            (dir, r)
        })
        .collect()
}

// ---------------------------------------------------------------- invalidation (protocol 2.2)

fn invalidated() -> &'static Mutex<Vec<String>> {
    static PENDING: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

/// Most function names one `host/functions/invalidate` may name.
pub const MAX_INVALIDATE_NAMES: usize = 1_000;

/// `host/functions/invalidate {names?}`: forgets the kept results of the plugin's functions
/// `names` (all of them when `None`; names that aren't the plugin's are ignored) and asks the app
/// to recalculate the formulas that call them ([`take_invalidated`]). Returns the names
/// invalidated. Safe from any thread: the recalculation happens in the app's own time.
pub fn invalidate(plugin_id: &str, names: Option<&[String]>) -> Result<Vec<String>, String> {
    let plugin = get(plugin_id).ok_or_else(|| format!("no plugin `{plugin_id}` is loaded"))?;
    let all = || plugin.manifest.functions.iter().map(|f| f.name.clone());
    let names: Vec<String> = match names {
        None => all().collect(),
        Some(list) => {
            if list.len() > MAX_INVALIDATE_NAMES {
                return Err(format!("at most {MAX_INVALIDATE_NAMES} names"));
            }
            let want: Vec<String> = list.iter().map(|n| n.trim().to_ascii_uppercase()).collect();
            all().filter(|n| want.contains(n)).collect()
        }
    };
    if names.is_empty() {
        return Ok(names);
    }
    {
        let mut cache = lock(&plugin.cache);
        plugin.invalidated.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let prefixes: Vec<String> = names.iter().map(|n| format!("{n}\u{0}")).collect();
        cache.retain(|k| !prefixes.iter().any(|p| k.starts_with(p.as_str())));
    }
    let mut pending = lock(invalidated());
    for n in &names {
        if !pending.contains(n) && pending.len() < 100_000 {
            pending.push(n.clone());
        }
    }
    log::info!("plugin {plugin_id}: invalidated {}", names.join(", "));
    Ok(names)
}

/// The function names invalidated since the last call, for the app to recalculate the formulas
/// that call them.
pub fn take_invalidated() -> Vec<String> {
    std::mem::take(&mut *lock(invalidated()))
}

/// Whether invalidated functions wait for a recalculation.
pub fn invalidation_pending() -> bool {
    !lock(invalidated()).is_empty()
}

/// Reads `host/functions/invalidate`'s params and invalidates: `{"functions": [names]}`.
pub fn invalidate_request(plugin_id: &str, params: &Json) -> Result<Json, HostError> {
    let fail = |message: String| HostError { code: -32602, message, data: Json::Null };
    let names: Option<Vec<String>> = match params.get("names") {
        None | Some(Json::Null) => None,
        Some(Json::Array(a)) => Some(
            a.iter()
                .take(MAX_INVALIDATE_NAMES + 1)
                .map(|n| n.as_str().map(str::to_string).ok_or_else(|| fail("`names` must be function names".into())))
                .collect::<Result<_, _>>()?,
        ),
        Some(_) => return Err(fail("`names` must be an array of function names".into())),
    };
    let done = invalidate(plugin_id, names.as_deref()).map_err(|e| HostError { code: -32000, message: e, data: Json::Null })?;
    Ok(json!({"functions": done}))
}

// ---------------------------------------------------------------- commands

/// What a plugin command asks the engine to do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandReply {
    /// Engine commands to run, in order: `(id, params)`.
    pub commands: Vec<(String, Json)>,
    /// A message to show the user.
    pub message: Option<String>,
    /// Anything else the plugin returned (handed back to the caller).
    pub result: Json,
    /// An Office add-in's command: what the app opens or calls (no process is involved).
    pub office: Option<office::OfficeCommand>,
    /// A local file to open after the step (protocol 1.2).
    pub open: Option<dialog::OpenRequest>,
    /// A dialog to show after the step (protocol 1.2).
    pub dialog: Option<dialog::Dialog>,
    /// `collab.join`: a room to join or start (protocol 2), as the plugin gave it.
    pub collab_join: Option<Json>,
}

/// Most engine commands one plugin command may run.
pub const MAX_REPLY_COMMANDS: usize = 10_000;

/// Runs one of a plugin's commands. `context` describes the workbook (sheet, selection, values).
pub fn run_command(plugin_id: &str, command: &str, params: Json, context: Json) -> Result<CommandReply, String> {
    run_command_with(plugin_id, command, params, context, &mut |_, _| Err(HostError::unknown()))
}

/// [`run_command`], answering the plugin's `host/…` requests with `host` while it runs.
pub fn run_command_with(plugin_id: &str, command: &str, params: Json, context: Json, host: &mut HostHandler<'_>) -> Result<CommandReply, String> {
    let plugin = get(plugin_id).ok_or_else(|| format!("no plugin `{plugin_id}` is loaded"))?;
    if !plugin.enabled() {
        return Err(format!("plugin {plugin_id} is turned off (File › Options › Add-ins)"));
    }
    plugin.check_blocked()?;
    if !plugin.manifest.commands.iter().any(|c| c.id == command) {
        return Err(format!("plugin {plugin_id} has no command `{command}`"));
    }
    if let Some(o) = &plugin.manifest.office {
        let what = o.commands.get(command).cloned().ok_or_else(|| format!("plugin {plugin_id} has no command `{command}`"))?;
        return Ok(CommandReply { office: Some(what), ..Default::default() });
    }
    let r = plugin.request_with("commands/run", json!({"command": command, "params": params, "context": context}), COMMAND_TIMEOUT, host)?;
    let reply = parse_reply(r)?;
    // A dialog's buttons run the plugin's own commands, nothing else.
    if let Some(d) = &reply.dialog
        && let Some(c) = d.commands().find(|c| plugin.manifest.command(c).is_none())
    {
        return Err(format!("the dialog runs `{c}`, which isn't one of plugin {plugin_id}'s commands"));
    }
    Ok(reply)
}

/// Sends a macro plugin one of its `macros/…` requests (protocol 1.1), answering its `host/…`
/// requests with `host` meanwhile.
pub fn call_macros(plugin_id: &str, method: &str, params: Json, host: &mut HostHandler<'_>) -> Result<Json, String> {
    let plugin = get(plugin_id).ok_or_else(|| format!("no plugin `{plugin_id}` is loaded"))?;
    if !plugin.enabled() {
        return Err(format!("plugin {plugin_id} is turned off (File › Options › Add-ins)"));
    }
    plugin.check_blocked()?;
    if plugin.manifest.macros.is_none() || !method.starts_with("macros/") {
        return Err(format!("plugin {plugin_id} doesn't run macros"));
    }
    plugin.request_with(method, params, COMMAND_TIMEOUT, host)
}

/// The enabled co-editing transports (protocol 2), in load order.
pub fn transports() -> Vec<Arc<Plugin>> {
    list().into_iter().filter(|p| p.active() && p.is_transport()).collect()
}

/// The active plugins that run macros, with their language.
pub fn macro_plugins() -> Vec<(String, String)> {
    list()
        .into_iter()
        .filter(|p| p.active())
        .filter_map(|p| p.manifest.macros.as_ref().map(|m| (p.manifest.id.clone(), m.language.clone())))
        .collect()
}

fn parse_reply(r: Json) -> Result<CommandReply, String> {
    let mut reply = CommandReply {
        message: r.get("message").and_then(Json::as_str).map(str::to_string),
        result: r.get("result").cloned().unwrap_or(Json::Null),
        ..Default::default()
    };
    if let Some(list) = r.get("commands") {
        let list = list.as_array().ok_or("`commands` must be an array")?;
        if list.len() > MAX_REPLY_COMMANDS {
            return Err(format!("a plugin command may run at most {MAX_REPLY_COMMANDS} commands"));
        }
        for c in list {
            let id = c.get("command").and_then(Json::as_str).ok_or("each entry of `commands` needs a `command` id")?;
            reply.commands.push((id.to_string(), c.get("params").cloned().unwrap_or(Json::Null)));
        }
    }
    if let Some(o) = r.get("open").filter(|o| !o.is_null()) {
        reply.open = Some(dialog::OpenRequest::parse(o)?);
    }
    if let Some(d) = r.get("dialog").filter(|d| !d.is_null()) {
        reply.dialog = Some(dialog::Dialog::parse(d)?);
    }
    if let Some(j) = r.get("collab").and_then(|c| c.get("join")).filter(|j| !j.is_null()) {
        if !j.is_object() {
            return Err("`collab.join` must be an object".into());
        }
        reply.collab_join = Some(j.clone());
    }
    Ok(reply)
}

#[cfg(test)]
mod tests;
