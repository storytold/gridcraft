//! Office add-ins' bridge (`office.sync`): one `context.sync()` of an add-in's task pane — a batch
//! of [`Action`]s on objects reached by paths from the workbook — run against the workbook. It
//! is one undoable step; if any action fails, the workbook goes back to how it was and the error
//! names the action. What an add-in may do is bounded by its manifest's permissions.
//!
//! The objects follow the Excel JavaScript API's public reference: `workbook`, `worksheets`,
//! `worksheet`, `range` (values, formulas, text, number formats), `range.format.font`/`fill`,
//! and the common API's selection (`document`) and settings. Writes go through GridCraft's own
//! commands (`range.setValues`, `home.bold`…), reads through `sheet.read` and `cell.get`.

use std::collections::HashMap;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_plugin::office::{Action, MAX_ACTIONS, Permission, Step};
use serde_json::{Value as Json, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::{EngineError, Result, Session};

mod colors;

/// Most cells one read or write may cover.
const MAX_CELLS: u64 = 1_000_000;
/// Most cells whose formats are read one by one (`numberFormat`).
const MAX_FORMAT_CELLS: u64 = 10_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "office.sync",
        "Office Add-in",
        [],
        None,
        "{addin, actions: [{op: load|set|call, path: [{p}|{m, a}], props?|prop+value|method+args?}]} → {results}. One context.sync() of an Office add-in, as one undoable step",
        always,
        sync
    )]
}

/// An object an action reaches.
#[derive(Clone, Debug, PartialEq)]
enum Obj {
    Root,
    Workbook,
    Worksheets,
    Worksheet(usize),
    Range(usize, RangeRef),
    Format(usize, RangeRef),
    Font(usize, RangeRef),
    Fill(usize, RangeRef),
    /// `workbook.names`: the workbook's defined names.
    Names,
    /// One defined name, by index in `workbook.names`.
    Name(usize),
    /// `worksheet.tables`: the worksheet's tables.
    Tables(usize),
    /// One table: worksheet index, table index in the worksheet.
    Table(usize, usize),
    /// The common API's `Office.context.document` (selection as text or a matrix).
    Document,
    /// `Office.context.document.settings`.
    Settings,
}

/// An Office.js error: its code (`ItemNotFound`, `InvalidArgument`, `AccessDenied`…) and message.
struct OfficeError(&'static str, String);

type R<T> = std::result::Result<T, OfficeError>;

fn invalid(msg: impl Into<String>) -> OfficeError {
    OfficeError("InvalidArgument", msg.into())
}

fn engine(e: EngineError) -> OfficeError {
    OfficeError("GeneralException", e.to_string())
}

/// Add-in settings, per open workbook and add-in, until they're saved in the file.
fn settings_store() -> &'static std::sync::Mutex<HashMap<(u64, String), Json>> {
    static S: std::sync::LazyLock<std::sync::Mutex<HashMap<(u64, String), Json>>> = std::sync::LazyLock::new(Default::default);
    &S
}

/// One add-in's saved settings for the active workbook, before an outer command that may roll
/// back (a plugin command or macro calling `host/sync` to save settings and then failing).
pub(crate) struct SettingsBackup {
    uid: u64,
    addin: String,
    value: Option<Json>,
}

pub(crate) fn backup_settings(s: &Session, addin: &str) -> SettingsBackup {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let value = {
        let store = match settings_store().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        store.get(&(uid, addin.to_string())).cloned()
    };
    SettingsBackup { uid, addin: addin.to_string(), value }
}

pub(crate) fn restore_settings(backup: &SettingsBackup) {
    let mut store = match settings_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    match &backup.value {
        Some(v) => {
            store.insert((backup.uid, backup.addin.clone()), v.clone());
        }
        None => {
            store.remove(&(backup.uid, backup.addin.clone()));
        }
    }
}

/// Worksheets added without a name, per open workbook: the library's token → (sheet uid, name).
type TokenEntry = (u64, String);
type TokenStore = HashMap<(u64, String), TokenEntry>;

fn added_store() -> &'static std::sync::Mutex<TokenStore> {
    static S: std::sync::LazyLock<std::sync::Mutex<TokenStore>> = std::sync::LazyLock::new(Default::default);
    &S
}

/// Releases the Office stores of a workbook that is closing.
pub(crate) fn release_workbook(uid: u64) {
    match added_store().lock() {
        Ok(mut store) => store.retain(|(u, _), _| *u != uid),
        Err(p) => p.into_inner().retain(|(u, _), _| *u != uid),
    }
    match settings_store().lock() {
        Ok(mut store) => store.retain(|(u, _), _| *u != uid),
        Err(p) => p.into_inner().retain(|(u, _), _| *u != uid),
    }
}

/// Most tokens kept (they are only needed while the add-in's proxy lives).
const MAX_ADDED: usize = 10_000;

/// The token store, for a macro call that must undo token renames when its whole call fails.
pub(crate) fn token_store_snapshot(s: &Session) -> (u64, TokenStore) {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let snapshot = match added_store().lock() {
        Ok(g) => g.iter().filter(|((u, _), _)| *u == uid).map(|(k, v)| (k.clone(), v.clone())).collect(),
        Err(p) => p.into_inner().iter().filter(|((u, _), _)| *u == uid).map(|(k, v)| (k.clone(), v.clone())).collect(),
    };
    (uid, snapshot)
}

/// Puts the token store back after a failed macro call, restoring only that workbook's aliases.
pub(crate) fn restore_token_store((uid, snapshot): (u64, TokenStore)) {
    match added_store().lock() {
        Ok(mut g) => {
            g.retain(|(u, _), _| *u != uid);
            g.extend(snapshot);
        }
        Err(p) => {
            let mut g = p.into_inner();
            g.retain(|(u, _), _| *u != uid);
            g.extend(snapshot);
        }
    }
}

/// A rename made in the current batch: `(action, (workbook, old_name), new_name, token)`.
type BatchRename = (u64, (u64, String), String, String);

thread_local! {
    /// The tokens the batch in progress added; [`run_actions`] drops them when the batch is
    /// rolled back, so the store keeps what the workbook actually shows.
    static ADDED_IN_BATCH: std::cell::RefCell<Vec<(u64, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Renames made in the current batch: reversed when the batch fails.
    static RENAMED_IN_BATCH: std::cell::RefCell<Vec<BatchRename>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Settings saved in the current batch: published only when every action succeeds.
    static SETTINGS_IN_BATCH: std::cell::RefCell<Option<HashMap<String, Json>>> = const { std::cell::RefCell::new(None) };
    /// Worksheet renames resolved by the engine in this batch, including proxies whose path
    /// has no worksheet name (`getActiveWorksheet`).
    static RENAMES_IN_SYNC: std::cell::RefCell<Vec<(String, String, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Per action, the active worksheet's name before it runs, when its path names the active
    /// worksheet (`getActiveWorksheet`); `None` otherwise. An add-in resolves active proxies from
    /// this without needing a workbook read permission.
    static ACTIVE_IN_SYNC: std::cell::RefCell<Vec<Option<String>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether a token can be registered without evicting another workbook's alias.
fn can_remember(s: &Session, token: &str) -> bool {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let key = token.chars().take(64).collect::<String>();
    let store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    store.len() < MAX_ADDED || store.contains_key(&(uid, key))
}

fn remember_added(s: &Session, token: &str, name: &str, sheet_uid: u64) {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let key = token.chars().take(64).collect::<String>();
    let mut store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    store.insert((uid, key.clone()), (sheet_uid, name.to_string()));
    ADDED_IN_BATCH.with(|b| b.borrow_mut().push((uid, key)));
}

/// Removes what the failed batch added, so the store matches the rolled-back workbook.
fn drop_added_in_batch() {
    let added: Vec<(u64, String)> = ADDED_IN_BATCH.with(|b| std::mem::take(&mut *b.borrow_mut()));
    if added.is_empty() {
        return;
    }
    let mut store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    for key in added {
        store.remove(&key);
    }
}
/// Clears the staged settings of a failed batch so no save is published.
fn drop_settings_in_batch() {
    SETTINGS_IN_BATCH.with(|b| *b.borrow_mut() = None);
}

/// Makes a settings save visible to later loads in the same batch, without publishing it.
fn stage_settings(addin: &str, all: Json) {
    SETTINGS_IN_BATCH.with(|b| {
        b.borrow_mut().get_or_insert_with(HashMap::new).insert(addin.to_string(), all);
    });
}

fn added_entry(s: &Session, token: &str) -> Option<TokenEntry> {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    store.get(&(uid, token.chars().take(64).collect())).cloned()
}

/// A worksheet renamed through the bridge: tokens that named it follow it.
fn renamed(s: &Session, old: &str, new: &str) {
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let mut store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let mut changed = Vec::new();
    for (key, value) in store.iter_mut() {
        if key.0 == uid && value.1 == old {
            value.1 = new.to_string();
            changed.push(key.clone());
        }
    }
    drop(store);
    RENAMED_IN_BATCH.with(|b| {
        let mut b = b.borrow_mut();
        for key in changed {
            b.push((uid, key, old.to_string(), new.to_string()));
        }
    });
}

/// Reverses token renames from a failed batch, newest first.
fn drop_renamed_in_batch(s: &Session) {
    let renames: Vec<(u64, (u64, String), String, String)> = RENAMED_IN_BATCH.with(|b| std::mem::take(&mut *b.borrow_mut()));
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let mut store = match added_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    for (u, key, old, new) in renames.into_iter().rev() {
        if u != uid {
            continue;
        }
        if let Some(value) = store.get_mut(&key)
            && value.1 == new
        {
            value.1 = old;
        }
    }
}

fn sync(s: &mut Session, p: &Json) -> Result<Json> {
    const ID: &str = "office.sync";
    let addin = str_param(p, "addin").ok_or_else(|| bad(ID, "missing `addin`"))?;
    let plugin = gridcraft_plugin::get(addin).ok_or_else(|| bad(ID, format!("no add-in `{addin}` is loaded")))?;
    let office = plugin.manifest.office.clone().ok_or_else(|| bad(ID, format!("{addin} isn't an Office add-in")))?;
    if !plugin.enabled() {
        return Err(bad(ID, format!("{addin} is turned off")));
    }
    if let Some(b) = plugin.blocked_by().first() {
        return Err(bad(ID, format!("{addin} is blocked: {}", b.message)));
    }
    let actions: Vec<Action> =
        serde_json::from_value(p.get("actions").cloned().unwrap_or(Json::Array(Vec::new()))).map_err(|e| bad(ID, format!("`actions`: {e}")))?;
    if actions.len() > MAX_ACTIONS {
        return Err(bad(ID, format!("at most {MAX_ACTIONS} actions in one sync")));
    }
    // One step: the commands' own undo and journal entries are dropped (this command's entry
    // covers them), and if one fails the workbook goes back to how it was.
    let before = s
        .active()
        .map(|d| (d.uid, d.wb.clone(), d.selection.clone(), d.sheet_selections.clone(), d.undo.len(), d.redo.clone(), d.wb.active_sheet.get()));
    let journal_len = s.journal.len();
    // The outer `office.sync` entry is pushed by `execute`; the child commands must not evict
    // older history before the batch knows whether it will be committed.
    let paused_before = s.journal_paused;
    s.journal_paused += 1;
    let (results, failure) = match run_actions(s, addin, office.permissions, &actions) {
        Ok(r) => (r, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    s.journal_paused = paused_before;
    s.journal.truncate(journal_len);
    if failure.is_none()
        && let Some((uid, _, _, _, undo_len, _, _)) = &before
        && let Some(d) = s.docs.iter_mut().find(|d| d.uid == *uid)
    {
        // The child commands' own steps collapse into this command's single step.
        d.undo.truncate(*undo_len);
    }
    if failure.is_some()
        && let Some((uid, wb, sel, selections, undo_len, redo, active)) = before
        && let Some(d) = s.docs.iter_mut().find(|d| d.uid == uid)
    {
        d.undo.truncate(undo_len);
        wb.active_sheet.set(active);
        d.wb = wb;
        d.selection = sel;
        d.sheet_selections = selections;
        d.calc.rebuild(&d.wb);
        d.redo = redo;
    }
    match failure {
        // A failed sync is an answer the task pane reads (the promise rejects), not a command error.
        Some(error) => Ok(json!({"error": error})),
        None => {
            let renames: Vec<Json> =
                RENAMES_IN_SYNC.with(|b| b.borrow().iter().map(|(old, new, active)| json!({"old": old, "new": new, "active": active})).collect());
            let active: Vec<Json> = ACTIVE_IN_SYNC.with(|b| b.borrow().iter().map(|n| n.as_ref().map_or(Json::Null, |s| json!(s))).collect());
            let mut out = json!({"results": results});
            if !renames.is_empty() {
                out["renames"] = json!(renames);
            }
            if active.iter().any(Json::is_string) {
                out["active"] = Json::Array(active);
            }
            Ok(out)
        }
    }
}

/// Runs `actions` in order for the add-in or plugin `addin`: their results, or the first failure
/// as `{code, message, action}`. The caller makes them one step (and takes them back on failure).
pub(crate) fn run_actions(s: &mut Session, addin: &str, perm: Permission, actions: &[Action]) -> std::result::Result<Vec<Json>, Json> {
    ADDED_IN_BATCH.with(|b| b.borrow_mut().clear());
    RENAMED_IN_BATCH.with(|b| b.borrow_mut().clear());
    SETTINGS_IN_BATCH.with(|b| *b.borrow_mut() = None);
    RENAMES_IN_SYNC.with(|b| b.borrow_mut().clear());
    ACTIVE_IN_SYNC.with(|b| b.borrow_mut().clear());
    let mut results = Vec::with_capacity(actions.len());
    for (i, a) in actions.iter().enumerate() {
        let active = if action_uses_active_worksheet(a) {
            s.active().and_then(|d| d.wb.sheets.get(d.wb.active_sheet.get()).map(|sh| sh.name.clone()))
        } else {
            None
        };
        ACTIVE_IN_SYNC.with(|b| b.borrow_mut().push(active));
        match run_action(s, addin, perm, a) {
            Ok(v) => results.push(v),
            Err(OfficeError(code, message)) => {
                // The caller takes the workbook back; the token store follows it.
                drop_added_in_batch();
                drop_renamed_in_batch(s);
                drop_settings_in_batch();
                return Err(json!({"code": code, "message": message, "action": i}));
            }
        }
    }
    let staged = SETTINGS_IN_BATCH.with(|b| b.borrow_mut().take());
    if let Some(staged) = staged {
        let uid = s.active().map(|d| d.uid).unwrap_or(0);
        let mut store = match settings_store().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        for (id, all) in staged {
            store.insert((uid, id), all);
        }
    }
    Ok(results)
}

/// Whether an action's path resolves the active worksheet (`worksheets.getActiveWorksheet()`).
fn action_uses_active_worksheet(a: &Action) -> bool {
    let path = match a {
        Action::Load { path, .. } | Action::Set { path, .. } | Action::Call { path, .. } => path,
    };
    path.iter().any(|step| matches!(step, Step::Method { m, .. } if m == "getActiveWorksheet"))
}

fn need_read(perm: Permission) -> R<()> {
    if perm.reads() { Ok(()) } else { Err(OfficeError("AccessDenied", "the add-in's manifest doesn't let it read the workbook".into())) }
}

fn need_write(perm: Permission) -> R<()> {
    if perm.writes() { Ok(()) } else { Err(OfficeError("AccessDenied", "the add-in's manifest doesn't let it change the workbook".into())) }
}

fn path_root(path: &[Step]) -> Option<&str> {
    match path.first() {
        Some(Step::Prop { p }) => Some(p.as_str()),
        _ => None,
    }
}

fn run_action(s: &mut Session, addin: &str, perm: Permission, a: &Action) -> R<Json> {
    match a {
        Action::Load { path, props } => {
            // Settings are the add-in's own; everything else is the workbook's content.
            if path_root(path) != Some("settings") {
                need_read(perm)?;
            }
            let obj = resolve(s, path)?;
            load(s, addin, &obj, props)
        }
        Action::Set { path, prop, value } => {
            // Refuse before resolving: a read-only add-in gets AccessDenied whatever the path
            // names, and no part of the workbook is consulted or touched.
            need_write(perm)?;
            let obj = resolve(s, path)?;
            let active = serde_json::to_value(path)
                .ok()
                .and_then(|p| p.as_array().and_then(|a| a.last()).cloned())
                .and_then(|s| s.get("m").and_then(Json::as_str).map(|m| m == "getActiveWorksheet"))
                .unwrap_or(false);
            set(s, &obj, prop, value, active).map(|_| Json::Null)
        }
        Action::Call { path, method, args } => {
            match (path_root(path), method.as_str()) {
                (Some("settings"), _) => {}
                (Some("document"), "getSelectedData") => need_read(perm)?,
                _ => need_write(perm)?,
            }
            let obj = resolve(s, path)?;
            call(s, addin, &obj, method, args)
        }
    }
}

// ---------------------------------------------------------------- paths

fn sheet_names(s: &Session) -> Vec<String> {
    s.active().map(|d| d.wb.sheets.iter().map(|sh| sh.name.clone()).collect()).unwrap_or_default()
}

fn active_sheet(s: &Session) -> usize {
    s.active().map(|d| d.wb.active_sheet.get()).unwrap_or(0)
}

fn arg_str(args: &[Json], i: usize) -> Option<&str> {
    args.get(i).and_then(Json::as_str)
}

fn arg_i64(args: &[Json], i: usize) -> R<i64> {
    args.get(i)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0).map(|f| f as i64)))
        .ok_or_else(|| invalid(format!("argument {} must be a whole number", i + 1)))
}

/// Splits `'Sales Data'!A1` / `'O''Brien'!B2` / `Sheet1!A1` into the decoded sheet name and the
/// address; `None` when there is no qualifier (or the quoted name is unterminated).
fn split_sheet_qualifier(addr: &str) -> Option<(String, &str)> {
    if let Some(rest) = addr.strip_prefix('\'') {
        let mut name = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                    name.push('\'');
                    continue;
                }
                return rest.get(i + 1..)?.strip_prefix('!').map(|r| (name, r));
            }
            name.push(c);
        }
        None
    } else {
        addr.rsplit_once('!').map(|(q, r)| (q.trim_matches('$').to_string(), r))
    }
}

/// `A1:B2`, `B3`, `C:D`, `2:4`. A sheet qualifier is accepted only when it names the receiver.
fn parse_range(addr: &str, sheet: Option<&str>) -> R<RangeRef> {
    let a = addr.trim().trim_start_matches('$');
    let (qualifier, rest) = match split_sheet_qualifier(a) {
        Some((q, r)) => (Some(q), r),
        None => (None, a),
    };
    if let (Some(q), Some(name)) = (&qualifier, sheet)
        && !q.eq_ignore_ascii_case(name)
    {
        return Err(invalid(format!("`{addr}` names sheet {q}, not {name}")));
    }
    let a = rest.replace('$', "");
    RangeRef::parse(&a).or_else(|| CellRef::parse(&a).map(RangeRef::cell)).ok_or_else(|| invalid(format!("`{addr}` isn't a range address")))
}

/// The bounding range of the cells holding content inside `r` (not merely the worksheet used
/// range intersected with `r`).
fn used_inside(s: &Session, sheet: usize, r: RangeRef) -> Option<RangeRef> {
    let sh = s.active().and_then(|d| d.wb.sheets.get(sheet))?;
    let mut lo = CellRef::new(u32::MAX, u32::MAX);
    let mut hi = CellRef::new(0, 0);
    let mut any = false;
    for (c, _) in sh.cells.iter() {
        if r.contains(c) {
            any = true;
            lo.row = lo.row.min(c.row);
            lo.col = lo.col.min(c.col);
            hi.row = hi.row.max(c.row);
            hi.col = hi.col.max(c.col);
        }
    }
    for range in sh.spill_ranges.values() {
        if let Some(ir) = range.intersection(&r) {
            any = true;
            lo.row = lo.row.min(ir.start.row);
            lo.col = lo.col.min(ir.start.col);
            hi.row = hi.row.max(ir.end.row);
            hi.col = hi.col.max(ir.end.col);
        }
    }
    any.then(|| RangeRef::new(lo, hi))
}

fn shifted(r: RangeRef, dr: i64, dc: i64, height: i64, width: i64) -> R<RangeRef> {
    if height < 1 || width < 1 {
        return Err(invalid("a range needs at least one row and one column"));
    }
    let start = r.start.offset(dr, dc).ok_or_else(|| invalid("the range would leave the sheet"))?;
    let end = start.offset(height - 1, width - 1).ok_or_else(|| invalid("the range would leave the sheet"))?;
    Ok(RangeRef::new(start, end))
}

/// A table's whole range, and whether it has header and totals rows.
fn table_range(s: &Session, sheet: usize, table: usize) -> R<(RangeRef, bool, bool)> {
    let t = s
        .active()
        .and_then(|d| d.wb.sheets.get(sheet))
        .and_then(|sh| sh.tables.get(table))
        .ok_or_else(|| OfficeError("ItemNotFound", "the table is gone".into()))?;
    Ok((t.range, t.header_row, t.totals_row))
}

/// The rows `first..=last` of `r`, keeping its columns; a single cell when the rows are empty.
fn rows_of(r: RangeRef, first: u32, last: u32) -> RangeRef {
    if first > last {
        return RangeRef::cell(r.start);
    }
    RangeRef::new(CellRef::new(first, r.start.col), CellRef::new(last, r.end.col))
}

#[allow(clippy::cognitive_complexity)] // One match table routes every property and method step; splitting it would scatter the path grammar.
fn resolve(s: &Session, path: &[Step]) -> R<Obj> {
    let mut obj = Obj::Root;
    for step in path {
        obj = match (&obj, step) {
            (Obj::Root, Step::Prop { p }) if p == "workbook" => Obj::Workbook,
            (Obj::Root, Step::Prop { p }) if p == "document" => Obj::Document,
            (Obj::Root, Step::Prop { p }) if p == "settings" => Obj::Settings,
            (Obj::Workbook, Step::Prop { p }) if p == "worksheets" => Obj::Worksheets,
            (Obj::Workbook, Step::Prop { p }) if p == "names" => Obj::Names,
            (Obj::Names, Step::Method { m, a }) if m == "getItem" || m == "getItemOrNullObject" => {
                let name = arg_str(a, 0).ok_or_else(|| invalid("getItem needs a name"))?;
                // `Workbook.names` holds only workbook-scoped definitions; a same-named sheet name
                // is `worksheet.names`, not this collection.
                let i = s
                    .active()
                    .and_then(|d| d.wb.names.iter().position(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(name)))
                    .ok_or_else(|| OfficeError("ItemNotFound", format!("no defined name `{name}`")))?;
                Obj::Name(i)
            }
            (Obj::Workbook, Step::Method { m, .. }) if m == "getSelectedRange" || m == "getActiveCell" => {
                let d = s.active().ok_or_else(|| OfficeError("GeneralException", "no workbook is open".into()))?;
                let r = if m == "getActiveCell" {
                    RangeRef::cell(d.selection.active)
                } else {
                    d.selection.ranges.last().copied().unwrap_or(RangeRef::cell(d.selection.active))
                };
                Obj::Range(d.wb.active_sheet.get(), r)
            }
            (Obj::Worksheets, Step::Method { m, .. }) if m == "getActiveWorksheet" => Obj::Worksheet(active_sheet(s)),
            (Obj::Worksheets, Step::Method { m, a }) if m == "getAdded" => {
                let token = arg_str(a, 0).ok_or_else(|| invalid("getAdded needs a token"))?;
                let (sheet_uid, name) = added_entry(s, token).ok_or_else(|| OfficeError("ItemNotFound", "the added worksheet is gone".into()))?;
                let i = s
                    .active()
                    .and_then(|d| d.wb.sheets.iter().position(|sh| sh.uid.get() == sheet_uid))
                    .ok_or_else(|| OfficeError("ItemNotFound", format!("no worksheet `{name}`")))?;
                Obj::Worksheet(i)
            }
            (Obj::Worksheets, Step::Method { m, a }) if m == "getItem" => {
                let name = arg_str(a, 0).ok_or_else(|| invalid("getItem needs a worksheet name"))?;
                let i = sheet_names(s)
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(name))
                    .ok_or_else(|| OfficeError("ItemNotFound", format!("no worksheet `{name}`")))?;
                Obj::Worksheet(i)
            }
            (Obj::Worksheet(i), Step::Prop { p }) if p == "tables" => Obj::Tables(*i),
            (Obj::Tables(i), Step::Method { m, a }) if m == "getItem" || m == "getItemAt" => {
                let key = a.first().cloned().unwrap_or(Json::Null);
                let sheet =
                    s.active().and_then(|d| d.wb.sheets.get(*i)).ok_or_else(|| OfficeError("ItemNotFound", "the worksheet is gone".into()))?;
                let index = match &key {
                    Json::String(name) => sheet.tables.iter().position(|t| t.name.eq_ignore_ascii_case(name)),
                    v => v.as_i64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n < sheet.tables.len()),
                }
                .ok_or_else(|| OfficeError("ItemNotFound", format!("no table `{key}`")))?;
                Obj::Table(*i, index)
            }
            (Obj::Table(i, t), Step::Method { m, .. }) if m == "getRange" => Obj::Range(*i, table_range(s, *i, *t)?.0),
            (Obj::Table(i, t), Step::Method { m, .. }) if m == "getHeaderRowRange" => {
                let (r, header, _) = table_range(s, *i, *t)?;
                if !header {
                    return Err(OfficeError("ItemNotFound", "the table has no header row".into()));
                }
                Obj::Range(*i, rows_of(r, r.start.row, r.start.row))
            }
            (Obj::Table(i, t), Step::Method { m, .. }) if m == "getDataBodyRange" => {
                let (r, header, totals) = table_range(s, *i, *t)?;
                let first = r.start.row + u32::from(header);
                let last =
                    r.end.row.checked_sub(u32::from(totals)).ok_or_else(|| OfficeError("ItemNotFound", "the table has no data rows yet".into()))?;
                // A header-only table has no data body: an empty answer, not the header cell
                // (a read would show the column names as data, a write would overwrite them).
                if first > last {
                    return Err(OfficeError("ItemNotFound", "the table has no data rows yet".into()));
                }
                Obj::Range(*i, RangeRef::new(CellRef::new(first, r.start.col), CellRef::new(last, r.end.col)))
            }
            (Obj::Table(i, t), Step::Method { m, .. }) if m == "getTotalRowRange" => {
                let (r, _, totals) = table_range(s, *i, *t)?;
                if !totals {
                    return Err(OfficeError("ItemNotFound", "the table has no totals row".into()));
                }
                Obj::Range(*i, rows_of(r, r.end.row, r.end.row))
            }
            (Obj::Table(i, _), Step::Prop { p }) if p == "worksheet" => Obj::Worksheet(*i),
            (Obj::Worksheet(i), Step::Method { m, a }) if m == "getRange" => {
                let r = match arg_str(a, 0) {
                    Some(addr) if !addr.trim().is_empty() => {
                        let sheet = s.active().and_then(|d| d.wb.sheets.get(*i)).map(|sh| sh.name.as_str());
                        parse_range(addr, sheet)?
                    }
                    _ => RangeRef::all(),
                };
                Obj::Range(*i, r)
            }
            (Obj::Worksheet(i), Step::Method { m, a }) if m == "getCell" => {
                Obj::Range(*i, shifted(RangeRef::cell(CellRef::new(0, 0)), arg_i64(a, 0)?, arg_i64(a, 1)?, 1, 1)?)
            }
            (Obj::Worksheet(i), Step::Method { m, .. }) if m == "getUsedRange" => {
                let used = s.active().and_then(|d| d.wb.sheets.get(*i)).and_then(|sh| sh.used_range()).unwrap_or(RangeRef::cell(CellRef::new(0, 0)));
                Obj::Range(*i, used)
            }
            (Obj::Range(i, r), Step::Method { m, a }) => {
                let (h, w) = (i64::from(r.height()), i64::from(r.width()));
                let r = *r;
                Obj::Range(
                    *i,
                    match m.as_str() {
                        "getCell" => shifted(r, arg_i64(a, 0)?, arg_i64(a, 1)?, 1, 1)?,
                        "getOffsetRange" => shifted(r, arg_i64(a, 0)?, arg_i64(a, 1)?, h, w)?,
                        "getResizedRange" => {
                            let height = h.checked_add(arg_i64(a, 0)?).ok_or_else(|| invalid("the range is too large"))?;
                            let width = w.checked_add(arg_i64(a, 1)?).ok_or_else(|| invalid("the range is too large"))?;
                            shifted(r, 0, 0, height, width)?
                        }
                        "getRow" => {
                            let idx = arg_i64(a, 0)?;
                            if idx < 0 || idx >= h {
                                return Err(invalid(format!("row {idx} isn't inside the range")));
                            }
                            shifted(r, idx, 0, 1, w)?
                        }
                        "getColumn" => {
                            let idx = arg_i64(a, 0)?;
                            if idx < 0 || idx >= w {
                                return Err(invalid(format!("column {idx} isn't inside the range")));
                            }
                            shifted(r, 0, idx, h, 1)?
                        }
                        "getEntireRow" => RangeRef::rows(r.start.row, r.end.row),
                        "getEntireColumn" => RangeRef::cols(r.start.col, r.end.col),
                        "getUsedRange" => used_inside(s, *i, r).unwrap_or(RangeRef::cell(r.start)),
                        "getUsedRangeOrNullObject" => {
                            used_inside(s, *i, r).ok_or_else(|| OfficeError("ItemNotFound", "the range has no used cells".into()))?
                        }
                        other => return Err(OfficeError("NotImplemented", format!("Range.{other}() isn't supported yet"))),
                    },
                )
            }
            (Obj::Range(i, r), Step::Prop { p }) if p == "format" => Obj::Format(*i, *r),
            (Obj::Range(i, _), Step::Prop { p }) if p == "worksheet" => Obj::Worksheet(*i),
            (Obj::Format(i, r), Step::Prop { p }) if p == "font" => Obj::Font(*i, *r),
            (Obj::Format(i, r), Step::Prop { p }) if p == "fill" => Obj::Fill(*i, *r),
            (o, step) => return Err(OfficeError("NotImplemented", format!("{o:?} has no {}", step_name(step)))),
        };
    }
    match obj {
        Obj::Worksheet(i) | Obj::Range(i, _) | Obj::Format(i, _) | Obj::Font(i, _) | Obj::Fill(i, _) | Obj::Tables(i) | Obj::Table(i, _)
            if i >= sheet_names(s).len() =>
        {
            return Err(OfficeError("ItemNotFound", "the worksheet is gone".into()));
        }
        Obj::Table(i, t) if s.active().and_then(|d| d.wb.sheets.get(i)).is_none_or(|sh| sh.tables.get(t).is_none()) => {
            return Err(OfficeError("ItemNotFound", "the table is gone".into()));
        }
        Obj::Name(i) if s.active().is_none_or(|d| d.wb.names.get(i).is_none()) => {
            return Err(OfficeError("ItemNotFound", "the defined name is gone".into()));
        }
        _ => {}
    }
    Ok(obj)
}

fn step_name(step: &Step) -> String {
    match step {
        Step::Prop { p } => format!("property `{p}`"),
        Step::Method { m, .. } => format!("method `{m}()`"),
    }
}

/// `Sheet1!A1:B2`, quoting the sheet's name when it needs it.
fn address(s: &Session, sheet: usize, r: RangeRef) -> String {
    let name = sheet_names(s).get(sheet).cloned().unwrap_or_default();
    let plain = name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
    let sheet = if plain { name } else { format!("'{}'", name.replace('\'', "''")) };
    let a = if r.is_single() { r.start.a1() } else { r.a1() };
    format!("{sheet}!{a}")
}

fn check_size(r: RangeRef) -> R<()> {
    if r.count() > MAX_CELLS { Err(invalid(format!("at most {MAX_CELLS} cells at a time"))) } else { Ok(()) }
}

// ---------------------------------------------------------------- reading

fn read_rows(s: &mut Session, sheet: usize, r: RangeRef, how: Json) -> R<Json> {
    check_size(r)?;
    let pad = if how.get("formatted").and_then(Json::as_bool) == Some(true) { Json::String(String::new()) } else { Json::Null };
    let mut params = json!({"range": address(s, sheet, r)});
    if let (Some(p), Json::Object(extra)) = (params.as_object_mut(), how) {
        p.extend(extra);
    }
    let out = s.execute("sheet.read", params).map_err(engine)?;
    let values = out.get("values").cloned().unwrap_or(Json::Array(Vec::new()));
    let got = out.get("range").and_then(Json::as_str).and_then(|a| {
        let (start, end) = a.split_once(':').map_or((a, a), |(st, en)| (st, en));
        Some(RangeRef::new(CellRef::parse(start.trim())?, CellRef::parse(end.trim())?))
    });
    if let (Some(g), Json::Array(data)) = (got, &values)
        && g != r
    {
        // `sheet.read` clips full rows/columns to the used range; Excel's Office.js returns the
        // requested grid with empty cells where nothing is stored.
        let mut full = vec![vec![pad.clone(); r.width() as usize]; r.height() as usize];
        for (ri, row) in data.iter().enumerate() {
            let Json::Array(cols) = row else { continue };
            for (ci, v) in cols.iter().enumerate() {
                let rr = g.start.row.saturating_add(ri as u32);
                let cc = g.start.col.saturating_add(ci as u32);
                if rr >= r.start.row && rr <= r.end.row && cc >= r.start.col && cc <= r.end.col {
                    full[(rr - r.start.row) as usize][(cc - r.start.col) as usize] = v.clone();
                }
            }
        }
        return Ok(Json::Array(full.into_iter().map(Json::Array).collect()));
    }
    Ok(values)
}

/// `cell.get` of the range's top-left cell: its style.
fn style(s: &mut Session, sheet: usize, r: RangeRef) -> R<Json> {
    let out = s.execute("cell.get", json!({"cell": address(s, sheet, RangeRef::cell(r.start))})).map_err(engine)?;
    Ok(out.get("style").cloned().unwrap_or(Json::Null))
}

/// Excel's `#RRGGBB` for a colour as GridCraft writes it (`Auto` is the default).
fn color(v: &Json, auto: &str) -> Json {
    // The model's own form: `{"Rgb": 0xRRGGBB}`.
    if let Some(n) = v.get("Rgb").and_then(Json::as_u64) {
        return json!(format!("#{:06X}", n & 0xFF_FFFF));
    }
    match v.as_str() {
        Some(c) if c.len() == 6 && c.chars().all(|x| x.is_ascii_hexdigit()) => json!(format!("#{}", c.to_ascii_uppercase())),
        Some(c) if c.starts_with('#') => json!(c.to_ascii_uppercase()),
        _ => json!(auto),
    }
}

/// GridCraft's horizontal alignment as Excel's `RangeFormat.horizontalAlignment` names it.
fn office_horizontal(h: &str) -> &'static str {
    match h {
        "Left" => "Left",
        "Center" => "Center",
        "Right" => "Right",
        "Fill" => "Fill",
        "Justify" => "Justify",
        "CenterAcross" => "CenterAcrossSelection",
        "Distributed" => "Distributed",
        _ => "General",
    }
}

/// Excel's name as the model's enum value (for a style patch).
fn model_horizontal(h: &str) -> Option<&'static str> {
    match h {
        "General" => Some("General"),
        "Left" => Some("Left"),
        "Center" => Some("Center"),
        "Right" => Some("Right"),
        "Fill" => Some("Fill"),
        "Justify" => Some("Justify"),
        "CenterAcrossSelection" => Some("CenterAcross"),
        "Distributed" => Some("Distributed"),
        _ => None,
    }
}

fn office_vertical(v: &str) -> &'static str {
    match v {
        "Top" => "Top",
        "Center" => "Center",
        "Justify" => "Justify",
        "Distributed" => "Distributed",
        _ => "Bottom",
    }
}

fn model_vertical(v: &str) -> Option<&'static str> {
    match v {
        "Top" => Some("Top"),
        "Center" => Some("Center"),
        "Bottom" => Some("Bottom"),
        "Justify" => Some("Justify"),
        "Distributed" => Some("Distributed"),
        _ => None,
    }
}

fn load(s: &mut Session, addin: &str, obj: &Obj, props: &[String]) -> R<Json> {
    let wanted = |all: &[&str]| -> Vec<String> { if props.is_empty() { all.iter().map(|p| p.to_string()).collect() } else { props.to_vec() } };
    let mut out = serde_json::Map::new();
    match obj {
        Obj::Range(i, r) => {
            let (i, r) = (*i, *r);
            for p in wanted(&["address", "values", "rowCount", "columnCount"]) {
                let v = match p.as_str() {
                    "address" | "addressLocal" => json!(address(s, i, r)),
                    "values" | "valuesAsJson" => read_rows(s, i, r, json!({}))?,
                    "formulas" | "formulasLocal" => read_rows(s, i, r, json!({"formulas": true}))?,
                    "text" => read_rows(s, i, r, json!({"formatted": true}))?,
                    "numberFormat" | "numberFormatLocal" => {
                        if r.count() > MAX_FORMAT_CELLS {
                            return Err(invalid(format!("numberFormat reads at most {MAX_FORMAT_CELLS} cells")));
                        }
                        let mut rows = Vec::new();
                        for row in r.start.row..=r.end.row {
                            let mut cells = Vec::new();
                            for col in r.start.col..=r.end.col {
                                let st = style(s, i, RangeRef::cell(CellRef::new(row, col)))?;
                                cells.push(st.get("num_fmt").cloned().unwrap_or(json!("General")));
                            }
                            rows.push(Json::Array(cells));
                        }
                        Json::Array(rows)
                    }
                    "rowCount" => json!(r.height()),
                    "columnCount" => json!(r.width()),
                    "cellCount" => json!(r.count()),
                    "rowIndex" => json!(r.start.row),
                    "columnIndex" => json!(r.start.col),
                    other => return Err(OfficeError("NotImplemented", format!("Range.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Font(i, r) => {
            let font = style(s, *i, *r)?.get("font").cloned().unwrap_or(Json::Null);
            for p in wanted(&["bold", "italic", "color", "name", "size", "underline", "strikethrough"]) {
                let v = match p.as_str() {
                    "bold" | "italic" | "name" | "size" => font.get(&p).cloned().unwrap_or(Json::Null),
                    "strikethrough" => font.get("strike").cloned().unwrap_or(Json::Null),
                    "color" => color(font.get("color").unwrap_or(&Json::Null), "#000000"),
                    "underline" => json!(match font.get("underline").and_then(Json::as_str).unwrap_or("None") {
                        "SingleAccounting" => "SingleAccountant",
                        "DoubleAccounting" => "DoubleAccountant",
                        other => other,
                    }),
                    other => return Err(OfficeError("NotImplemented", format!("RangeFont.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Fill(i, r) => {
            let fill = style(s, *i, *r)?.get("fill").cloned().unwrap_or(Json::Null);
            for p in wanted(&["color"]) {
                let v = match p.as_str() {
                    "color" => {
                        let none = fill.get("pattern").and_then(Json::as_str) == Some("None");
                        if none { json!("#FFFFFF") } else { color(fill.get("fg").unwrap_or(&Json::Null), "#FFFFFF") }
                    }
                    other => return Err(OfficeError("NotImplemented", format!("RangeFill.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Format(i, r) => {
            let st = style(s, *i, *r)?;
            let align = st.get("align").cloned().unwrap_or(Json::Null);
            for p in wanted(&["horizontalAlignment", "verticalAlignment", "wrapText", "indentLevel"]) {
                let v = match p.as_str() {
                    "horizontalAlignment" => json!(office_horizontal(align.get("h").and_then(Json::as_str).unwrap_or("General"))),
                    "verticalAlignment" => json!(office_vertical(align.get("v").and_then(Json::as_str).unwrap_or("Bottom"))),
                    "wrapText" => align.get("wrap").cloned().unwrap_or(json!(false)),
                    "indentLevel" => align.get("indent").cloned().unwrap_or(json!(0)),
                    other => return Err(OfficeError("NotImplemented", format!("RangeFormat.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Names => {
            let items: Vec<Json> = s
                .active()
                .map(|d| {
                    // Only the workbook's own definitions: a sheet-scoped name is
                    // `worksheet.names`, and both would build the same name-based path.
                    d.wb.names
                        .iter()
                        .filter(|n| n.scope.is_none())
                        .map(|n| {
                            json!({
                                "name": n.name,
                                "formula": format!("={}", n.formula),
                                "scope": if n.scope.is_some() { "Worksheet" } else { "Workbook" },
                                "scopeSheet": n.scope.and_then(|i| d.wb.sheets.get(i)).map(|sh| sh.name.clone()),
                                "visible": !n.hidden,
                                "comment": n.comment,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.insert("items".into(), Json::Array(items));
        }
        Obj::Name(i) => {
            let d = s.active().ok_or_else(|| OfficeError("GeneralException", "no workbook is open".into()))?;
            let n = d.wb.names.get(*i).cloned().ok_or_else(|| OfficeError("ItemNotFound", "the defined name is gone".into()))?;
            for p in wanted(&["name", "formula", "refersTo", "scope", "scopeSheet", "visible", "comment"]) {
                let v = match p.as_str() {
                    "name" => json!(n.name),
                    "formula" | "refersTo" => json!(format!("={}", n.formula)),
                    "scope" => json!(if n.scope.is_some() { "Worksheet" } else { "Workbook" }),
                    "scopeSheet" => json!(n.scope.and_then(|i| d.wb.sheets.get(i)).map(|sh| sh.name.clone())),
                    "visible" => json!(!n.hidden),
                    "comment" => json!(n.comment),
                    other => return Err(OfficeError("NotImplemented", format!("NamedItem.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Tables(i) => {
            let items: Vec<Json> = s
                .active()
                .and_then(|d| d.wb.sheets.get(*i))
                .map(|sh| {
                    sh.tables
                        .iter()
                        .enumerate()
                        .map(|(n, t)| {
                            json!({
                                "name": t.name,
                                "index": n,
                                "rangeAddress": address(s, *i, t.range),
                                "showHeaders": t.header_row,
                                "showTotals": t.totals_row,
                                "style": t.style,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.insert("items".into(), Json::Array(items));
        }
        Obj::Table(i, t) => {
            let table = s
                .active()
                .and_then(|d| d.wb.sheets.get(*i))
                .and_then(|sh| sh.tables.get(*t))
                .cloned()
                .ok_or_else(|| OfficeError("ItemNotFound", "the table is gone".into()))?;
            for p in wanted(&["name", "rangeAddress", "columns", "showHeaders", "showTotals", "style"]) {
                let v = match p.as_str() {
                    "name" => json!(table.name),
                    "rangeAddress" => json!(address(s, *i, table.range)),
                    "columns" => Json::Array(table.columns.iter().enumerate().map(|(n, c)| json!({"name": c.name, "index": n})).collect::<Vec<_>>()),
                    "showHeaders" => json!(table.header_row),
                    "showTotals" => json!(table.totals_row),
                    "style" => json!(table.style),
                    other => return Err(OfficeError("NotImplemented", format!("Table.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Worksheet(i) => {
            for p in wanted(&["name", "position", "id"]) {
                let v = match p.as_str() {
                    "name" | "id" => json!(sheet_names(s).get(*i).cloned().unwrap_or_default()),
                    "position" => json!(i),
                    other => return Err(OfficeError("NotImplemented", format!("Worksheet.{other} isn't supported yet"))),
                };
                out.insert(p, v);
            }
        }
        Obj::Worksheets => {
            let items: Vec<Json> = sheet_names(s).into_iter().enumerate().map(|(i, n)| json!({"name": n, "id": n, "position": i})).collect();
            out.insert("items".into(), Json::Array(items));
        }
        Obj::Workbook => {
            let name = s.active().map(|d| d.display_title()).unwrap_or_default();
            out.insert("name".into(), json!(name));
        }
        Obj::Settings => {
            let settings = settings_of(s, addin);
            // The workbook identity travels beside the user's settings object, not as a reserved
            // key in it: an add-in may store its own `workbookId` setting.
            if props.iter().any(|p| p == "__craftSettings") {
                let uid = s.active().map(|d| d.uid).unwrap_or(0);
                return Ok(json!({"settings": settings, "workbookId": uid}));
            }
            return Ok(settings);
        }
        Obj::Root | Obj::Document => return Err(invalid("nothing to load here")),
    }
    Ok(Json::Object(out))
}

fn settings_of(s: &Session, addin: &str) -> Json {
    if let Some(staged) = SETTINGS_IN_BATCH.with(|b| b.borrow().as_ref().and_then(|m| m.get(addin).cloned())) {
        return staged;
    }
    let uid = s.active().map(|d| d.uid).unwrap_or(0);
    let store = match settings_store().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    store.get(&(uid, addin.to_string())).cloned().unwrap_or_else(|| json!({}))
}

// ---------------------------------------------------------------- writing

/// `value` as rows the size of `r`: a single value fills the range, as in Excel.
fn grid(r: RangeRef, value: &Json) -> R<Json> {
    match value {
        Json::Array(rows) => {
            let ok = rows.len() == r.height() as usize && rows.iter().all(|row| row.as_array().is_some_and(|c| c.len() == r.width() as usize));
            if ok {
                Ok(value.clone())
            } else {
                Err(invalid(format!("the values are not {} rows of {} columns, the range's size", r.height(), r.width())))
            }
        }
        v => {
            check_size(r)?;
            // A single value is copied into every cell: bound the expanded payload before
            // allocating it, not after the JSON grid has been built.
            let each = v.to_string().len() as u64;
            let total = each.saturating_mul(u64::from(r.height())).saturating_mul(u64::from(r.width()));
            if total > 64 << 20 {
                return Err(invalid(format!("a scalar this large cannot fill {} cells", u64::from(r.height()) * u64::from(r.width()))));
            }
            let row = Json::Array(vec![v.clone(); r.width() as usize]);
            Ok(Json::Array(vec![row; r.height() as usize]))
        }
    }
}

/// A colour an add-in set: `#RRGGBB` (or `#RGB`) or a colour name (`"yellow"`, `"LightBlue"`), as
/// `#RRGGBB`. A fill may also be `"none"` (`fill.clear()`).
fn color_arg(value: &Json, fill: bool) -> R<String> {
    let text = value.as_str().ok_or_else(|| invalid("a colour is text: #RRGGBB or a colour name such as \"yellow\""))?;
    if fill && text.trim().eq_ignore_ascii_case("none") {
        return Ok("none".into());
    }
    colors::to_hex(text).ok_or_else(|| {
        let shown: String = text.chars().take(40).collect();
        invalid(format!("`{shown}` isn't a colour: use #RRGGBB or a colour name such as \"yellow\""))
    })
}

fn run(s: &mut Session, id: &str, params: Json) -> R<Json> {
    s.execute(id, params).map_err(engine)
}

fn set(s: &mut Session, obj: &Obj, prop: &str, value: &Json, active: bool) -> R<()> {
    match (obj, prop) {
        (Obj::Range(i, r), "values" | "formulas" | "formulasLocal" | "valuesAsJson") => {
            check_size(*r)?;
            let values = grid(*r, value)?;
            let at = address(s, *i, RangeRef::cell(r.start));
            run(s, "range.setValues", json!({"range": at, "values": values}))?;
        }
        (Obj::Range(i, r), "numberFormat" | "numberFormatLocal") => {
            check_size(*r)?;
            match value {
                Json::String(code) => {
                    run(s, "home.numberFormat", json!({"range": address(s, *i, *r), "format": code}))?;
                }
                Json::Array(_) => {
                    // One command for the whole grid: a per-cell command on a large range would
                    // issue up to a million commands (and undo entries) on one sync.
                    let codes = grid(*r, value)?;
                    if codes.as_array().is_some_and(|rows| rows.iter().filter_map(Json::as_array).flatten().any(|v| !v.is_string())) {
                        return Err(invalid("numberFormat grid elements are text"));
                    }
                    run(s, "home.numberFormat", json!({"range": address(s, *i, *r), "formats": codes}))?;
                }
                _ => return Err(invalid("numberFormat is text, or rows of text")),
            }
        }
        (Obj::Font(i, r), p) => {
            let range = address(s, *i, *r);
            let on = || value.as_bool().ok_or_else(|| invalid(format!("font.{p} is true or false")));
            match p {
                "bold" => run(s, "home.bold", json!({"range": range, "on": on()?}))?,
                "italic" => run(s, "home.italic", json!({"range": range, "on": on()?}))?,
                "strikethrough" => run(s, "home.strikethrough", json!({"range": range, "on": on()?}))?,
                "underline" => {
                    let style = value.as_str().unwrap_or("None");
                    let (on, style) = match style {
                        "None" => (false, "single"),
                        "Double" => (true, "double"),
                        "SingleAccountant" => (true, "singleAccounting"),
                        "DoubleAccountant" => (true, "doubleAccounting"),
                        _ => (true, "single"),
                    };
                    run(s, "home.underline", json!({"range": range, "on": on, "style": style}))?
                }
                "color" => run(s, "home.fontColor", json!({"range": range, "color": color_arg(value, false)?}))?,
                "size" => run(s, "home.fontSize", json!({"range": range, "size": value.as_f64().ok_or_else(|| invalid("font.size is a number"))?}))?,
                "name" => run(s, "home.fontName", json!({"range": range, "name": value.as_str().ok_or_else(|| invalid("font.name is text"))?}))?,
                other => return Err(OfficeError("NotImplemented", format!("RangeFont.{other} can't be set yet"))),
            };
        }
        (Obj::Fill(i, r), "color") => {
            let c = color_arg(value, true)?;
            run(s, "home.fillColor", json!({"range": address(s, *i, *r), "color": c}))?;
        }
        (Obj::Worksheet(i), "name") => {
            let name = value.as_str().ok_or_else(|| invalid("a worksheet's name is text"))?;
            let old = sheet_names(s).get(*i).cloned().unwrap_or_default();
            run(s, "sheet.rename", json!({"sheet": i, "name": name}))?;
            let committed = sheet_names(s).get(*i).cloned().unwrap_or_else(|| name.to_string());
            renamed(s, &old, &committed);
            if old != committed {
                RENAMES_IN_SYNC.with(|b| b.borrow_mut().push((old, committed, active)));
            }
        }
        (Obj::Name(i), "formula" | "refersTo") => {
            let d = s.active().ok_or_else(|| OfficeError("GeneralException", "no workbook is open".into()))?;
            let n = d.wb.names.get(*i).cloned().ok_or_else(|| OfficeError("ItemNotFound", "the defined name is gone".into()))?;
            let formula = value.as_str().ok_or_else(|| invalid("a defined name's formula is text"))?;
            let mut params =
                json!({"name": n.name, "oldName": n.name, "refersTo": formula, "comment": n.comment, "hidden": n.hidden, "relative": false});
            match n.scope {
                Some(scope) => {
                    let sheet = d.wb.sheets.get(scope).map(|sh| sh.name.clone()).ok_or_else(|| invalid("the name's worksheet is gone"))?;
                    params["scope"] = json!(sheet);
                    params["oldScope"] = json!(sheet);
                }
                None => {
                    params["scope"] = json!("Workbook");
                    params["oldScope"] = json!("Workbook");
                }
            }
            run(s, "formulas.defineName", params)?;
        }
        (Obj::Table(i, t), "name") => {
            let old = s
                .active()
                .and_then(|d| d.wb.sheets.get(*i))
                .and_then(|sh| sh.tables.get(*t))
                .map(|t| t.name.clone())
                .ok_or_else(|| OfficeError("ItemNotFound", "the table is gone".into()))?;
            let name = value.as_str().ok_or_else(|| invalid("a table's name is text"))?;
            run(s, "table.rename", json!({"table": old, "name": name}))?;
        }
        (Obj::Format(i, r), p @ ("horizontalAlignment" | "verticalAlignment" | "wrapText")) => {
            let style = match p {
                "horizontalAlignment" => {
                    let v = value.as_str().ok_or_else(|| invalid("horizontalAlignment is text"))?;
                    let h = model_horizontal(v).ok_or_else(|| invalid(format!("`{v}` isn't a horizontal alignment")))?;
                    json!({"align": {"h": h}})
                }
                "verticalAlignment" => {
                    let v = value.as_str().ok_or_else(|| invalid("verticalAlignment is text"))?;
                    let v = model_vertical(v).ok_or_else(|| invalid(format!("`{v}` isn't a vertical alignment")))?;
                    json!({"align": {"v": v}})
                }
                _ => {
                    let on = value.as_bool().ok_or_else(|| invalid("wrapText is true or false"))?;
                    json!({"align": {"wrap": on}})
                }
            };
            run(s, "home.formatCells", json!({"range": address(s, *i, *r), "style": style}))?;
        }
        (o, p) => return Err(OfficeError("NotImplemented", format!("{o:?}.{p} can't be set yet"))),
    }
    Ok(())
}

fn call(s: &mut Session, addin: &str, obj: &Obj, method: &str, args: &[Json]) -> R<Json> {
    match (obj, method) {
        (Obj::Range(i, r), "clear") => {
            // As in Office.js, a specific mode clears only that; only "All" (or no argument)
            // clears everything. An unknown mode is an error, not a clear-everything.
            let mode = match args.first() {
                None | Some(Json::Null) => "All",
                Some(Json::String(m)) => m.as_str(),
                Some(other) => return Err(invalid(format!("`{other}` isn't a clear mode (All, Formats, Contents, Hyperlinks, Comments)"))),
            };
            let id = match mode {
                "All" => "edit.clearAll",
                "Formats" => "edit.clearFormats",
                "Contents" => "edit.clearContents",
                "Hyperlinks" => "edit.clearHyperlinks",
                "Comments" => "edit.clearComments",
                other => return Err(invalid(format!("`{other}` isn't a clear mode (All, Formats, Contents, Hyperlinks, Comments)"))),
            };
            run(s, id, json!({"range": address(s, *i, *r)}))?;
            Ok(Json::Null)
        }
        (Obj::Range(i, r), "select") => {
            if *i != active_sheet(s) {
                run(s, "sheet.activate", json!({"sheet": i}))?;
            }
            let a = if r.is_single() { r.start.a1() } else { r.a1() };
            run(s, "selection.set", json!({"range": a}))?;
            Ok(Json::Null)
        }
        (Obj::Worksheet(i), "activate") => {
            run(s, "sheet.activate", json!({"sheet": i}))?;
            Ok(Json::Null)
        }
        (Obj::Worksheet(i), "delete") => {
            run(s, "home.deleteSheet", json!({"sheet": i}))?;
            Ok(Json::Null)
        }
        (Obj::Worksheets, "add") => {
            // Excel adds the worksheet at the end and leaves the active one as it was; without a
            // name it is the next "SheetN".
            let before = s.active().map(|d| (d.wb.active_sheet.get(), d.selection.clone()));
            let mut params = json!({"before": sheet_names(s).len()});
            if let Some(name) = arg_str(args, 0).filter(|n| !n.trim().is_empty()) {
                params["name"] = json!(name);
            }
            let out = run(s, "home.insertSheet", params)?;
            if let Some((active, selection)) = before {
                run(s, "sheet.activate", json!({"sheet": active}))?;
                if let Some(d) = s.active_mut() {
                    d.selection = selection;
                }
            }
            let name = out.get("name").and_then(Json::as_str).unwrap_or_default().to_string();
            let sheet_uid = out
                .get("index")
                .and_then(Json::as_u64)
                .and_then(|i| s.active().and_then(|d| d.wb.sheets.get(i as usize)).map(|sh| sh.uid.get()))
                .unwrap_or(0);
            // The library's proxy for an unnamed worksheet finds it by this token (`getAdded`).
            let token = args.get(1).and_then(|o| o.get("token")).and_then(Json::as_str);
            if let Some(token) = token
                && !can_remember(s, token)
            {
                return Err(OfficeError("GeneralException", "too many worksheet aliases are registered".into()));
            }
            if let Some(token) = token {
                remember_added(s, token, &name, sheet_uid);
            }
            Ok(json!({"name": name}))
        }
        (Obj::Document, "getSelectedData") => {
            let d = s.active().ok_or_else(|| OfficeError("GeneralException", "no workbook is open".into()))?;
            let (sheet, r) = (d.wb.active_sheet.get(), d.selection.ranges.last().copied().unwrap_or(RangeRef::cell(d.selection.active)));
            let rows = read_rows(s, sheet, r, json!({"formatted": true}))?;
            match arg_str(args, 0).unwrap_or("text") {
                "matrix" => read_rows(s, sheet, r, json!({})),
                _ => {
                    let lines: Vec<String> = rows
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| {
                            row.as_array()
                                .into_iter()
                                .flatten()
                                .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
                                .collect::<Vec<_>>()
                                .join("\t")
                        })
                        .collect();
                    Ok(json!(lines.join("\n")))
                }
            }
        }
        (Obj::Document, "setSelectedData") => {
            let at = s.active().map(|d| d.selection.ranges.last().map(|r| r.start).unwrap_or(d.selection.active)).unwrap_or_default();
            let data = args.first().cloned().unwrap_or(Json::Null);
            let values = match &data {
                Json::Array(rows) if rows.iter().all(Json::is_array) => data.clone(),
                Json::String(t) => Json::Array(t.split('\n').map(|l| Json::Array(l.split('\t').map(|c| json!(c)).collect())).collect()),
                v => json!([[v]]),
            };
            let (rows, cols) = match &values {
                Json::Array(rows) => (rows.len(), rows.iter().map(|r| r.as_array().map_or(1, Vec::len)).max().unwrap_or(0)),
                _ => (1, 1),
            };
            if u64::from(at.row) + rows as u64 > u64::from(gridcraft_core::MAX_ROWS)
                || u64::from(at.col) + cols as u64 > u64::from(gridcraft_core::MAX_COLS)
            {
                return Err(invalid("the values extend past the end of the worksheet"));
            }
            run(s, "range.setValues", json!({"range": at.a1(), "values": values}))?;
            Ok(Json::Null)
        }
        (Obj::Names, "add") => {
            let name = arg_str(args, 0).map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| invalid("names.add needs a name"))?;
            let formula = arg_str(args, 1).ok_or_else(|| invalid("names.add needs a formula"))?;
            let mut params = json!({"name": name, "refersTo": formula, "relative": false});
            if let Some(comment) = arg_str(args, 2).filter(|c| !c.is_empty()) {
                params["comment"] = json!(comment);
            }
            run(s, "formulas.defineName", params)?;
            Ok(json!({"name": name}))
        }
        (Obj::Name(i), "delete") => {
            let d = s.active().ok_or_else(|| OfficeError("GeneralException", "no workbook is open".into()))?;
            let n = d.wb.names.get(*i).cloned().ok_or_else(|| OfficeError("ItemNotFound", "the defined name is gone".into()))?;
            let mut params = json!({"name": n.name, "scope": "Workbook"});
            if let Some(scope) = n.scope {
                let sheet = d.wb.sheets.get(scope).map(|sh| sh.name.clone()).ok_or_else(|| invalid("the name's worksheet is gone"))?;
                params["scope"] = json!(sheet);
            }
            run(s, "formulas.deleteName", params)?;
            Ok(Json::Null)
        }
        (Obj::Settings, "save") => {
            let all = args.first().cloned().filter(Json::is_object).ok_or_else(|| invalid("settings are an object"))?;
            if all.to_string().len() > 2 << 20 {
                return Err(invalid("settings are limited to 2 MB"));
            }
            if let Some(expected) = args.get(1).and_then(|v| v.get("workbookId")) {
                let actual = s.active().map(|d| d.uid).unwrap_or(0);
                if expected.as_u64() != Some(actual) {
                    return Err(OfficeError("GeneralException", format!("the settings belong to workbook {expected}, not {actual}")));
                }
            }
            stage_settings(addin, all);
            Ok(Json::Null)
        }
        (o, m) => Err(OfficeError("NotImplemented", format!("{o:?}.{m}() isn't supported yet"))),
    }
}

#[cfg(test)]
mod tests;
