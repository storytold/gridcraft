//! What a `RequestContext` keeps between syncs, independent of JavaScript: the queued actions,
//! where each load's result goes, and the properties known so far, keyed by object path. Proxies
//! are a context and a path, so `range.format.font` reached twice is the same object.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as Json, json};

/// A path from a root (`workbook`, `document`, `settings`) to an object: the steps of
/// `gridcraft_plugin::office::Step` as JSON (`{"p": "worksheets"}`, `{"m": "getItem", "a": ["S"]}`).
/// A table name a proxy was found under, when it is one: `…tables.getItem("Sales")` → `Sales`.
fn renamed_worksheet(path: &[Json]) -> Option<String> {
    let last = path.last()?;
    let parent = path.len().checked_sub(2).and_then(|i| path.get(i))?;
    if last.get("m").and_then(Json::as_str) != Some("getItem") || parent.get("p").and_then(Json::as_str) != Some("worksheets") {
        return None;
    }
    last.get("a")?.get(0)?.as_str().map(str::to_string)
}

fn renamed_table(path: &[Json]) -> Option<String> {
    let last = path.last()?;
    let parent = path.len().checked_sub(2).and_then(|i| path.get(i))?;
    if last.get("m").and_then(Json::as_str) != Some("getItem") || parent.get("p").and_then(Json::as_str) != Some("tables") {
        return None;
    }
    last.get("a")?.get(0)?.as_str().map(str::to_string)
}
pub type Path = Vec<Json>;

/// A property step.
pub fn prop(name: &str) -> Json {
    json!({"p": name})
}

/// A method step.
pub fn method(name: &str, args: Vec<Json>) -> Json {
    json!({"m": name, "a": args})
}

/// `path` with `step` after it.
pub fn child(path: &[Json], step: Json) -> Path {
    let mut p = path.to_vec();
    p.push(step);
    p
}

/// Strips library-only bookkeeping fields (`epoch`, `proxy`) from a wire path: the host only
/// sees the public step shape.
fn wire_path(path: &[Json]) -> Path {
    path.iter()
        .map(|step| {
            let mut step = step.clone();
            if let Some(obj) = step.as_object_mut() {
                obj.remove("epoch");
                obj.remove("proxy");
            }
            step
        })
        .collect()
}

/// The step of `path` that resolves an active worksheet through a retained proxy:
/// `(index in path, proxy id)`.
fn active_proxy_step(path: &[Json]) -> Option<(usize, u64)> {
    for (i, step) in path.iter().enumerate() {
        if i == 0 || path[i - 1].get("p").and_then(Json::as_str) != Some("worksheets") {
            continue;
        }
        if step.get("m").and_then(Json::as_str) == Some("getActiveWorksheet")
            && let Some(proxy) = step.get("proxy").and_then(Json::as_u64)
        {
            return Some((i, proxy));
        }
    }
    None
}

/// Whether `path` ends at the active worksheet (`worksheets.getActiveWorksheet()`).
fn renames_active_worksheet(path: &[Json]) -> bool {
    let (Some(last), Some(parent)) = (path.last(), path.len().checked_sub(2).and_then(|i| path.get(i))) else {
        return false;
    };
    last.get("m").and_then(Json::as_str) == Some("getActiveWorksheet") && parent.get("p").and_then(Json::as_str) == Some("worksheets")
}

fn key(path: &[Json]) -> String {
    // The engine treats `getItem("Sales")` and `getItem("sales")` as the same table. Cache them
    // under the same key so a rename through one spelling keeps the other proxy's loaded values.
    let normalized: Vec<Json> = path
        .iter()
        .enumerate()
        .map(|(i, step)| {
            let named = i > 0
                && matches!(path[i - 1].get("p").and_then(Json::as_str), Some("tables" | "worksheets"))
                && step.get("m").and_then(Json::as_str) == Some("getItem");
            if !named {
                return step.clone();
            }
            let mut step = step.clone();
            if let Some(name) = step.get_mut("a").and_then(Json::as_array_mut).and_then(|a| a.get_mut(0)).and_then(|v| v.as_str()) {
                let lower = name.to_ascii_lowercase();
                if let Some(a) = step.get_mut("a").and_then(Json::as_array_mut) {
                    a[0] = json!(lower);
                }
            }
            step
        })
        .collect();
    serde_json::to_string(&normalized).unwrap_or_default()
}

/// An Office.js error (`OfficeExtension.Error`): its code, message and which action failed.
#[derive(Clone, Debug, PartialEq)]
pub struct OfficeError {
    pub code: String,
    pub message: String,
    pub action: Option<u64>,
}

impl OfficeError {
    pub fn new(code: &str, message: impl Into<String>) -> OfficeError {
        OfficeError { code: code.into(), message: message.into(), action: None }
    }
    pub fn not_loaded(prop: &str) -> OfficeError {
        OfficeError::new(
            "PropertyNotLoaded",
            format!(
                "The property '{prop}' is not available. Before reading the property's value, call the load method on the containing object and call \"context.sync()\" on the associated request context."
            ),
        )
    }
    pub fn not_implemented(what: &str) -> OfficeError {
        OfficeError::new("NotImplemented", format!("{what} isn't supported by GridCraft yet"))
    }
}

/// One table rename operation. Replaying the operations the host has not rejected rebuilds the
/// mappings, so an earlier rejection rebases any later rename that chained from it.
struct RenameOp {
    id: u64,
    /// The proxy's own table name before any speculative rename was applied.
    base: String,
    from: String,
    to: String,
    rejected: bool,
}

/// A rename made in one batch, with the cache entry it moved, reversed if that batch fails.
struct SpeculativeRename {
    op: u64,
    old_path: Path,
    new_path: Path,
    moved: Map<String, Json>,
    /// Cache generation of each moved property after the speculative move. A later successful
    /// load changes it; rollback then must leave that property alone.
    moved_gen: std::collections::HashMap<String, u64>,
    /// What the destination path held before the speculative move, restored on rejection.
    previous: Map<String, Json>,
    /// Cache generation of each destination property before the speculative move.
    previous_gen: HashMap<String, u64>,
    /// Descendant cache keys moved with the table, old key to new key (`getRange`, `format`…).
    descendants: Vec<(String, String)>,
    /// What the destination's descendant keys held before the move, restored on rejection.
    destination: HashMap<String, Map<String, Json>>,
    /// Cache generations of those destination properties.
    destination_gen: HashMap<String, HashMap<String, u64>>,
    /// Cache generations of each moved descendant property (destination key -> property -> gen).
    descendant_gen: HashMap<String, HashMap<String, u64>>,
}

/// Applies one rename to a mapping list, chaining a rename of a name already renamed.
fn apply_rename(mapping: &mut Vec<(String, String)>, from: &str, to: &str) {
    if let Some(entry) = mapping.iter_mut().rev().find(|(_, current)| current == from) {
        entry.1 = to.to_string();
    } else {
        if mapping.len() >= 1_000 {
            mapping.remove(0);
        }
        mapping.push((from.to_string(), to.to_string()));
    }
}

/// Renames a table step in a queued path from a rejected name back to the host's name.
fn rebase_path(path: &mut Path, to: &str, from: &str) {
    for i in 0..path.len() {
        if i == 0 || path[i - 1].get("p").and_then(Json::as_str) != Some("tables") {
            continue;
        }
        if path[i].get("m").and_then(Json::as_str) == Some("getItem")
            && let Some(args) = path[i].get_mut("a").and_then(Json::as_array_mut)
            && args.first().and_then(Json::as_str) == Some(to)
        {
            args[0] = json!(from);
        }
    }
}

/// Loads waiting for a sync's answer: the action's index, the object's path — and the
/// assignments the batch queued (with their action index), for what a later load may
/// overwrite and what a rejection takes back. `write_gen` is the generation when the batch
/// left the context: later writes must not be mistaken for this batch's own.
pub struct Pending {
    loads: Vec<(usize, Path, Option<u64>)>,
    sets: Vec<(usize, Path, String, u64, Json)>,
    /// The pre-normalization path of each set, keyed by queue index.
    set_raw: HashMap<usize, Path>,
    /// The raw path (with library bookkeeping) of each action, and the rename epoch it was
    /// queued at: binding an active proxy from the host's `active` answer follows only renames
    /// queued after its action.
    action_paths: Vec<(Path, u64)>,
    /// How many actions the batch carried; the host answers one result per action.
    actions: usize,
    /// The context's write generation when the batch was taken. A write queued afterwards is
    /// newer than this batch's loads even if its own sync has already finished.
    write_gen: u64,
    /// Table renames made in this batch, so a rejection can reverse them.
    renames: Vec<SpeculativeRename>,
    /// Every table rename operation id queued in this batch (including case-only renames).
    table_ops: Vec<u64>,
    /// Worksheet renames made in this batch, so a rejection can remove their mappings.
    sheet_renames: Vec<u64>,
    /// Active-worksheet renames queued in this batch: `(queue-time id, proxy, new name)`. The
    /// id keeps their queue-time epoch boundary until the host reports the resolved rename.
    active_renames: Vec<(u64, Option<u64>, String)>,
}

struct SheetMove {
    owned: Vec<(String, String, String, u64)>,
    previous: HashMap<String, Map<String, Json>>,
    epochs: Vec<(String, String, u64)>,
}

/// A property a load cached under a speculative worksheet rename's destination while the request
/// itself named the source worksheet. A rejected rename moves the value back to its source
/// unless a newer load or assignment owns the destination property.
struct DelayedSheetLoad {
    source_key: String,
    dest_key: String,
    prop: String,
    generation: u64,
}

/// A collection load's captured rename epoch cached under a speculative worksheet destination
/// while the request itself named the source worksheet.
struct DelayedSheetEpoch {
    source_key: String,
    dest_key: String,
    epoch: u64,
    previous_dest: Option<u64>,
}

#[derive(Default)]
pub struct Ctx {
    queue: Vec<Json>,
    loads: Vec<(usize, Path, Option<u64>)>,
    sets: Vec<(usize, Path, String, u64, Json)>,
    /// The pre-normalization path of each queued set, keyed by queue index.
    set_raw: HashMap<usize, Path>,
    /// Active-worksheet renames resolved by the host: `(old name, new name, rename id)`, in order.
    /// A proxy created before later renames keeps the name its own active sheet followed.
    active_sheet_renames: Vec<(String, String, u64)>,
    /// Resolved worksheet identity for `getActiveWorksheet` proxies, keyed by the proxy id JS
    /// stamped at creation: `(the name the host reported, the rename epoch the report was
    /// captured at)`. The name the proxy sees now is that name with the renames queued since
    /// replayed onto it, so a rename the host refuses later leaves the proxy on the worksheet
    /// it was observed on. A proxy follows only renames of that worksheet, never the next
    /// active rename of another sheet.
    active_proxy_names: HashMap<u64, (String, u64)>,
    /// Next id for an active-worksheet proxy.
    next_sheet_proxy: u64,
    /// Rename epoch captured when a collection's `items` were loaded.
    collection_epochs: HashMap<String, u64>,
    /// Worksheet cache moves made in the current batch, for rollback.
    sheet_moves: HashMap<u64, SheetMove>,
    /// Properties cached at a speculative worksheet destination by loads whose own path named
    /// the source; moved back when the rename is rejected.
    sheet_delayed_loads: Vec<DelayedSheetLoad>,
    /// Collection snapshots loaded at a speculative worksheet destination from the source; their
    /// captured epoch moves back with them when the rename is rejected.
    sheet_delayed_epochs: Vec<DelayedSheetEpoch>,
    /// Per-property write generation counter, retained across syncs so an older load
    /// cannot overwrite a newer assignment taken by another sync.
    write_gen: u64,
    latest_write: HashMap<String, u64>,
    /// Table renames queued in the batch being built; moved to `Pending` on `take()`.
    batch_renames: Vec<SpeculativeRename>,
    /// Every table rename operation id queued in the current batch.
    batch_table_renames: Vec<u64>,
    /// Renames still in flight, so their log entries cannot be folded into the baseline yet.
    rename_log: Vec<RenameOp>,
    outstanding_renames: HashSet<u64>,
    /// Ids whose result has been applied: only these may be folded into the baseline.
    settled_renames: HashSet<u64>,
    /// Settled renames with their ids, so a proxy can follow only later ones.
    rename_history: Vec<RenameOp>,
    /// Mappings from renames whose batches have settled; replay only starts from here.
    rename_baseline: Vec<(String, String)>,
    /// Per destination property cache generation, used to tell a speculative value from one a
    /// later load refreshed.
    cache_gen: HashMap<String, u64>,
    next_cache_gen: u64,
    /// Next id for a rename operation; ids stay stable while the log is compacted.
    next_rename_id: u64,
    /// Table names a proxy follows after a rename.
    renames: Vec<(String, String)>,
    /// Worksheet names a proxy follows after a rename (worksheet identity is the shared id, but
    /// the bridge paths carry the written name).
    sheet_renames: Vec<(String, String, u64)>,
    /// Worksheet renames made in the current batch, for rollback.
    batch_sheet_renames: Vec<u64>,
    /// Active-worksheet renames queued in the current batch (moved to `Pending` on `take()`).
    batch_active_renames: Vec<(u64, Option<u64>, String)>,
    /// Active proxies for which this batch already queued a load of the worksheet's name.
    batch_proxy_loads: HashSet<u64>,
    cache: HashMap<String, Map<String, Json>>,
}

/// The name a worksheet had once the renames queued at or after `captured` are replayed
/// onto `name`. `skip` leaves out one rename (the one being applied), so the name before
/// that rename is what remains.
fn replayed_name(renames: &[(String, String, u64)], name: &str, captured: u64, skip: Option<u64>, skip_ids: Option<&HashSet<u64>>) -> String {
    let mut current = name.to_string();
    for (from, to, id) in renames {
        if Some(*id) == skip || skip_ids.is_some_and(|ids| ids.contains(id)) {
            continue;
        }
        if *id >= captured && from.eq_ignore_ascii_case(&current) {
            current = to.clone();
        }
    }
    current
}

/// A canonical worksheet cache key with `renames` replayed onto its sheet steps.
fn remap_sheet_key(source_key: &str, renames: &[(String, String, u64)]) -> String {
    let Ok(mut path) = serde_json::from_str::<Path>(source_key) else { return source_key.to_string() };
    for i in 1..path.len() {
        if path[i - 1].get("p").and_then(Json::as_str) != Some("worksheets") || path[i].get("m").and_then(Json::as_str) != Some("getItem") {
            continue;
        }
        let Some(name) = path[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).map(str::to_string) else { continue };
        let mut current = name;
        for (from, to, _) in renames {
            if from.eq_ignore_ascii_case(&current) {
                current = to.clone();
            }
        }
        if let Some(args) = path[i].get_mut("a").and_then(|a| a.as_array_mut()) {
            args[0] = json!(current);
        }
        break;
    }
    key(&path)
}

impl Ctx {
    pub fn new() -> Ctx {
        Ctx::default()
    }

    /// Whether actions are waiting for a sync.
    pub fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Queues a load of the name of the worksheet an unresolved active proxy resolves to, in the
    /// same batch as its first load: the host resolves the proxy while it runs the batch, and its
    /// reply tells the library which worksheet it was, pinning the proxy to it so later requests
    /// through the proxy still identify that worksheet after the active worksheet changes.
    /// Writes and calls need no name load: the host reports each action's resolved active
    /// worksheet in its reply, so a write-only add-in (`WriteDocument`) can write through an
    /// active proxy without an unauthorized workbook read.
    fn pin_active_proxy(&mut self, path: &[Json]) {
        let Some((i, proxy)) = active_proxy_step(path) else { return };
        if self.active_proxy_names.contains_key(&proxy) || !self.batch_proxy_loads.insert(proxy) {
            return;
        }
        let ws = path.get(..=i).unwrap_or(path).to_vec();
        self.load_into(&ws, &["name".to_string()]);
    }

    /// Queues loading `props` of the object at `path`, after pinning an unresolved active proxy
    /// the path uses (unless the load is the worksheet's own name, which pins it already).
    pub fn load(&mut self, path: &[Json], props: &[String]) {
        let loads_name = active_proxy_step(path).is_some_and(|(i, _)| i + 1 == path.len()) && props.iter().any(|p| p.trim() == "name");
        if !loads_name {
            self.pin_active_proxy(path);
        }
        self.load_into(path, props);
    }

    /// Queues loading `props` of the object at `path`: the action itself, without pinning.
    fn load_into(&mut self, path: &[Json], props: &[String]) {
        let mut own = Vec::new();
        let mut nested: Vec<(Path, Vec<String>)> = Vec::new();
        for p in props.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            // A collection's `items/name`: its items, with their properties.
            if p == "items" || p.starts_with("items/") {
                if !own.iter().any(|o: &String| o == "items") {
                    own.push("items".to_string());
                }
                continue;
            }
            let parts: Vec<&str> = p.split('/').map(str::trim).collect();
            match parts.split_last() {
                Some((last, [])) => own.push(last.to_string()),
                Some((last, steps)) => {
                    let mut sub = path.to_vec();
                    sub.extend(steps.iter().map(|s| prop(s)));
                    match nested.iter_mut().find(|(q, _)| *q == sub) {
                        Some((_, list)) => list.push(last.to_string()),
                        None => nested.push((sub, vec![last.to_string()])),
                    }
                }
                None => {}
            }
        }
        let items_epoch = own.iter().any(|p| p == "items").then(|| self.rename_epoch());
        let queue_epoch = self.next_rename_id;
        if !own.is_empty() || nested.is_empty() {
            self.loads.push((self.queue.len(), self.pending_path(path), items_epoch));
            self.queue.push(
                json!({"op": "load", "path": wire_path(&self.with_current_names(path)), "props": own, "_path_raw": path, "_path_epoch": queue_epoch}),
            );
        }
        for (sub, list) in nested {
            self.loads.push((self.queue.len(), self.pending_path(&sub), None));
            self.queue
                .push(json!({"op": "load", "path": wire_path(&self.with_current_names(&sub)), "props": list, "_path_raw": &sub, "_path_epoch": queue_epoch}));
        }
    }

    /// The pending load path keeps the proxy's table-lookup epoch, so applying the reply never
    /// replays renames that predate the lookup. A path without an epoch is stamped with the
    /// current one: the wire request already carries its current names.
    fn pending_path(&self, path: &[Json]) -> Path {
        let epoch = self.next_rename_id;
        let mut p = path.to_vec();
        for i in 0..p.len() {
            // The active proxy resolves against the host's active worksheet when the load runs;
            // the host's answered name already includes renames completed before the load, so the
            // reply's cache replay starts at the epoch this load was queued at, not at the
            // proxy's creation epoch.
            if i > 0
                && p[i - 1].get("p").and_then(Json::as_str) == Some("worksheets")
                && p[i].get("m").and_then(Json::as_str) == Some("getActiveWorksheet")
            {
                if let Some(obj) = p[i].as_object_mut() {
                    obj.insert("epoch".into(), json!(epoch));
                }
                continue;
            }
            if i > 0 && p[i - 1].get("p").and_then(Json::as_str) == Some("worksheets") && p[i].get("m").and_then(Json::as_str) == Some("getItem") {
                if let Some(name) = p[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).map(str::to_string) {
                    let proxy_epoch = p[i].get("epoch").and_then(Json::as_u64).unwrap_or(0);
                    let mut current = name.clone();
                    for (from, to, id) in &self.sheet_renames {
                        if *id >= proxy_epoch && from.eq_ignore_ascii_case(&current) {
                            current = to.clone();
                        }
                    }
                    if current != name
                        && let Some(args) = p[i].get_mut("a").and_then(|a| a.as_array_mut())
                    {
                        args[0] = json!(current);
                    }
                }
                // The reply may still need renames made after this load was queued, not the
                // ones already applied to the wire path: start the cache replay at this epoch.
                if let Some(obj) = p[i].as_object_mut() {
                    obj.insert("epoch".into(), json!(epoch));
                }
                continue;
            }
            if i == 0 || p[i - 1].get("p").and_then(Json::as_str) != Some("tables") {
                continue;
            }
            if p[i].get("m").and_then(Json::as_str) != Some("getItem") {
                continue;
            }
            if p[i].get("epoch").is_none()
                && let Some(obj) = p[i].as_object_mut()
            {
                obj.insert("epoch".into(), json!(epoch));
            }
        }
        p
    }

    /// Queues setting a property; the new value is known at once.
    pub fn set(&mut self, path: &[Json], prop: &str, value: Json) {
        let queue_epoch = self.next_rename_id;
        let base = renamed_table(path);
        let raw_path = path.to_vec();
        let path = self.with_current_names(path);
        let path = path.as_slice();
        let at = self.queue.len();
        let value = match value {
            Json::String(v) if prop == "name" => json!(v.trim()),
            v => v,
        };
        let mut renamed_to = None;
        let mut table_rename = None;
        let mut recorded_rename = None;
        let mut worksheet_rename = None;
        let mut worksheet_new = None;
        if prop == "name"
            && let Some(old) = renamed_worksheet(path)
            && let Some(new) = value.as_str().filter(|n| !n.is_empty())
        {
            let id = self.next_rename_id;
            self.next_rename_id = self.next_rename_id.wrapping_add(1);
            self.sheet_renames.push((old, new.to_string(), id));
            self.batch_sheet_renames.push(id);
            worksheet_rename = Some(id);
            let old_key = key(path);
            let old_prefix = old_key.strip_suffix(']').unwrap_or(&old_key).to_string();
            let mut next = path.to_vec();
            if let Some(args) = next.last_mut().and_then(|last| last.get_mut("a")).and_then(Json::as_array_mut)
                && let Some(first) = args.get_mut(0)
            {
                *first = json!(new);
            }
            let new_key = key(&next);
            let new_prefix = new_key.strip_suffix(']').unwrap_or(&new_key).to_string();
            if old_key != new_key {
                if let Some(args) = next.last_mut().and_then(|last| last.get_mut("a")).and_then(Json::as_array_mut)
                    && let Some(first) = args.get_mut(0)
                {
                    *first = json!(new);
                }
                let moved: Vec<(String, String)> = self
                    .cache
                    .keys()
                    .filter(|k| **k == old_key || k.starts_with(&format!("{old_prefix},")))
                    .map(|k| {
                        let to = if *k == old_key { new_key.clone() } else { format!("{new_prefix}{}", &k[old_prefix.len()..]) };
                        (k.clone(), to)
                    })
                    .collect();
                let previous: HashMap<String, Map<String, Json>> = self
                    .cache
                    .iter()
                    .filter(|(k, _)| **k == new_key || k.starts_with(&format!("{new_prefix},")))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let mut owned = Vec::new();
                for (from, to) in &moved {
                    if let Some(entry) = self.cache.remove(from) {
                        for prop in entry.keys() {
                            let fk = format!("{from}::{prop}");
                            owned.push((from.clone(), to.clone(), prop.clone(), self.cache_gen.get(&fk).copied().unwrap_or(0)));
                            if let Some(g) = self.cache_gen.remove(&fk) {
                                self.cache_gen.insert(format!("{to}::{prop}"), g);
                            }
                            if let Some(w) = self.latest_write.remove(&fk) {
                                self.latest_write.insert(format!("{to}::{prop}"), w);
                            }
                        }
                        self.cache.entry(to.clone()).or_default().extend(entry);
                    }
                }
                let epochs: Vec<(String, String, u64)> = self
                    .collection_epochs
                    .iter()
                    .filter(|(k, _)| **k == old_key || k.starts_with(&format!("{old_prefix},")))
                    .map(|(k, v)| {
                        let to = if *k == old_key { new_key.clone() } else { format!("{new_prefix}{}", &k[old_prefix.len()..]) };
                        (k.clone(), to, *v)
                    })
                    .collect();
                for (from, to, val) in &epochs {
                    self.collection_epochs.remove(from);
                    self.collection_epochs.insert(to.clone(), *val);
                }
                self.sheet_moves.insert(id, SheetMove { owned, previous, epochs });
            }
            worksheet_new = Some(next);
        } else if prop == "name"
            && renames_active_worksheet(path)
            && let Some(new) = value.as_str().filter(|n| !n.is_empty())
        {
            // An unresolved active-worksheet rename has no old name yet, so it gets its
            // queue-time id now and is recorded once the host reports the resolved rename.
            let id = self.next_rename_id;
            self.next_rename_id = self.next_rename_id.wrapping_add(1);
            self.batch_sheet_renames.push(id);
            let proxy = path.last().and_then(|s| s.get("proxy")).and_then(Json::as_u64);
            self.batch_active_renames.push((id, proxy, new.to_string()));
            worksheet_rename = Some(id);
        }
        if prop == "name"
            && let Some(old) = renamed_table(path)
            && let Some(new) = value.as_str().filter(|n| !n.is_empty())
        {
            let op = self.next_rename_id;
            self.next_rename_id = self.next_rename_id.wrapping_add(1);
            table_rename = Some(op);
            self.batch_table_renames.push(op);
            let base = base.clone().unwrap_or_else(|| old.clone());
            self.rename_log.push(RenameOp { id: op, base, from: old, to: new.to_string(), rejected: false });
            self.rebuild_renames();
            // The object is known by its new name from now on: move the properties loaded under
            // the old one, so a proxy obtained before the rename keeps reading them.
            let mut new_path = path.to_vec();
            if let Some(args) = new_path.last_mut().and_then(|last| last.get_mut("a")).and_then(Json::as_array_mut)
                && let Some(first) = args.get_mut(0)
            {
                *first = json!(new);
            }
            let old_key = key(path);
            let new_key = key(&new_path);
            if old_key == new_key {
                renamed_to = Some(new_path);
            } else {
                let previous = self.cache.get(&new_key).cloned().unwrap_or_default();
                let previous_gen: HashMap<String, u64> = previous
                    .keys()
                    .map(|prop_name| {
                        let generation = self.cache_gen.get(&format!("{new_key}::{prop_name}")).copied().unwrap_or(0);
                        (prop_name.clone(), generation)
                    })
                    .collect();
                // Move the table's cached properties and those of its descendants (`getRange()`,
                // `getCell()`, `format`…): their keys share the table's JSON-path prefix.
                let old_prefix = old_key.strip_suffix(']').unwrap_or(&old_key).to_string();
                let new_prefix = new_key.strip_suffix(']').unwrap_or(&new_key).to_string();
                let subtree: Vec<String> =
                    self.cache.keys().filter(|k| **k == old_key || k.starts_with(&format!("{old_prefix},"))).cloned().collect();
                let descendants: Vec<(String, String)> =
                    subtree.iter().filter(|k| **k != old_key).map(|k| (k.clone(), format!("{new_prefix}{}", &k[old_prefix.len()..]))).collect();
                let destination_keys: Vec<String> =
                    self.cache.keys().filter(|k| **k == new_key || k.starts_with(&format!("{new_prefix},"))).cloned().collect();
                let destination: HashMap<String, Map<String, Json>> = destination_keys.iter().map(|k| (k.clone(), self.cache[k].clone())).collect();
                let destination_gen: HashMap<String, HashMap<String, u64>> = destination_keys
                    .iter()
                    .map(|k| {
                        let gens = self.cache[k]
                            .keys()
                            .map(|prop| (prop.clone(), self.cache_gen.get(&format!("{k}::{prop}")).copied().unwrap_or(0)))
                            .collect();
                        (k.clone(), gens)
                    })
                    .collect();
                let moved = self.cache.remove(&old_key).unwrap_or_default();
                let mut moved_gen = HashMap::new();
                let mut descendant_gens: HashMap<String, HashMap<String, u64>> = HashMap::new();
                for k in subtree {
                    let to = if k == old_key { new_key.clone() } else { format!("{new_prefix}{}", &k[old_prefix.len()..]) };
                    let entry = self.cache.remove(&k).unwrap_or_default();
                    for prop in entry.keys() {
                        let from_gen = format!("{k}::{prop}");
                        if let Some(g) = self.cache_gen.remove(&from_gen) {
                            self.cache_gen.insert(format!("{to}::{prop}"), g);
                        }
                        let from_write = format!("{k}::{prop}");
                        if let Some(w) = self.latest_write.remove(&from_write) {
                            self.latest_write.insert(format!("{to}::{prop}"), w);
                        }
                    }
                    if k != old_key {
                        let gens =
                            entry.keys().map(|prop| (prop.clone(), self.cache_gen.get(&format!("{to}::{prop}")).copied().unwrap_or(0))).collect();
                        descendant_gens.insert(to.clone(), gens);
                    }
                    self.cache.entry(to).or_default().extend(entry);
                }
                self.cache.entry(new_key.clone()).or_default().extend(moved.clone());
                for moved_prop in moved.keys() {
                    let generation = self.touch_cache(&new_path, moved_prop);
                    moved_gen.insert(moved_prop.clone(), generation);
                }
                self.batch_renames.push(SpeculativeRename {
                    op,
                    old_path: path.to_vec(),
                    new_path: new_path.clone(),
                    moved,
                    moved_gen,
                    previous,
                    previous_gen,
                    descendants,
                    destination,
                    destination_gen,
                    descendant_gen: descendant_gens,
                });
                recorded_rename = Some(op);
                renamed_to = Some(new_path);
            }
        }
        let cache_path = renamed_to.as_deref().or(worksheet_new.as_deref()).unwrap_or(path);
        self.write_gen = self.write_gen.saturating_add(1);
        let generation = self.write_gen;
        let mut action =
            json!({"op": "set", "path": wire_path(path), "prop": prop, "value": value.clone(), "_path_raw": raw_path, "_path_epoch": queue_epoch});
        if let Some(id) = worksheet_rename.or(table_rename) {
            action["_rename"] = json!(id);
        }
        self.queue.push(action);
        self.sets.push((at, cache_path.to_vec(), prop.to_string(), generation, value.clone()));
        self.set_raw.insert(at, raw_path.clone());
        self.latest_write.insert(format!("{}::{}", key(cache_path), prop), generation);
        self.cache.entry(key(cache_path)).or_default().insert(prop.to_string(), value);
        let cache_generation = self.touch_cache(cache_path, prop);
        if let Some(op) = recorded_rename
            && let Some(rename) = self.batch_renames.iter_mut().find(|r| r.op == op)
        {
            rename.moved_gen.insert(prop.to_string(), cache_generation);
        }
    }

    /// Rebuilds the name mappings from settled history and the still-live rename log.
    fn rebuild_renames(&mut self) {
        let mut renames = self.rename_baseline.clone();
        for op in self.rename_history.iter().chain(self.rename_log.iter()).filter(|o| !o.rejected) {
            apply_rename(&mut renames, &op.from, &op.to);
        }
        self.renames = renames;
    }

    /// Folds the settled prefix of the log into the baseline, so replay cannot grow with the
    /// number of renames a long-lived context has already finished. An in-flight batch keeps
    /// every later entry in the log: its outcome can rebase the ones chained from it.
    /// Folds only renames whose own batch settled. A queued-but-unsent rename stays in the log so
    /// its later rejection can still undo it.
    fn compact_renames(&mut self) {
        let mut settled = 0;
        for op in &self.rename_log {
            if !self.settled_renames.contains(&op.id) {
                break;
            }
            settled += 1;
        }
        for op in self.rename_log.drain(..settled) {
            self.settled_renames.remove(&op.id);
            if !op.rejected {
                self.rename_history.push(op);
            }
        }
        self.rebuild_renames();
    }

    /// Records this batch's outcome on its rename operations, then releases the settled prefix.
    fn finish_renames(&mut self, ids: &[u64], rejected: bool) {
        if rejected {
            for id in ids {
                if let Some(op) = self.rename_log.iter_mut().find(|o| o.id == *id) {
                    op.rejected = true;
                }
            }
        }
        for id in ids {
            self.outstanding_renames.remove(id);
            self.settled_renames.insert(*id);
        }
        self.compact_renames();
    }

    /// Marks a cached property as freshly written and returns its generation.
    fn touch_cache(&mut self, path: &[Json], prop: &str) -> u64 {
        self.next_cache_gen = self.next_cache_gen.saturating_add(1);
        let generation = self.next_cache_gen;
        self.cache_gen.insert(format!("{}::{}", key(path), prop), generation);
        generation
    }

    /// Moves cached worksheet properties from `old` to `new` when the host resolves a rename the
    /// client did not move speculatively.
    fn move_sheet_cache(&mut self, old: &str, new: &str, active: bool, renaming_proxy: Option<u64>, rename_id: u64) {
        let new_lower = new.to_ascii_lowercase();
        let active_proxy_names = &self.active_proxy_names;
        let sheet_renames = &self.sheet_renames;
        let rewrite = |k: &str| -> Option<String> {
            let mut path: Vec<Json> = serde_json::from_str(k).ok()?;
            let mut changed = false;
            for i in 1..path.len() {
                if path[i - 1].get("p").and_then(Json::as_str) != Some("worksheets") {
                    continue;
                }
                match path[i].get("m").and_then(Json::as_str) {
                    Some("getActiveWorksheet") if active => {
                        // The proxy that renamed this worksheet, a proxy bound to its old name,
                        // and an unresolved active proxy created at or before this rename follow
                        // it; a proxy bound to another worksheet or created after the rename keeps
                        // its per-proxy cache under the active path.
                        let owner = path[i].get("proxy").and_then(Json::as_u64);
                        let follows = match owner {
                            None => true,
                            Some(owner) if Some(owner) == renaming_proxy => true,
                            Some(owner) => match active_proxy_names.get(&owner) {
                                // The proxy follows the rename when it was on that worksheet
                                // before it: the name it had, with the renames after its own
                                // observation replayed onto it.
                                Some((known, captured)) => {
                                    replayed_name(sheet_renames, known, *captured, Some(rename_id), None).eq_ignore_ascii_case(old)
                                        && rename_id >= *captured
                                }
                                None => rename_id >= path[i].get("epoch").and_then(Json::as_u64).unwrap_or(0),
                            },
                        };
                        if !follows {
                            continue;
                        }
                        path[i] = method("getItem", vec![json!(new_lower)]);
                        changed = true;
                    }
                    Some("getItem")
                        if path[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(old)) =>
                    {
                        if let Some(a) = path[i].get_mut("a").and_then(Json::as_array_mut) {
                            a[0] = json!(new_lower);
                        }
                        changed = true;
                    }
                    _ => {}
                }
            }
            if !changed {
                return None;
            }
            let new_key = key(&path);
            (new_key != k).then_some(new_key)
        };
        let moved_epochs: Vec<(String, String, u64)> =
            self.collection_epochs.iter().filter_map(|(k, v)| rewrite(k).map(|nk| (k.clone(), nk, *v))).collect();
        for (old_key, new_key, val) in moved_epochs {
            self.collection_epochs.remove(&old_key);
            self.collection_epochs.insert(new_key, val);
        }
        let moved: Vec<(String, String)> = self.cache.keys().filter_map(|k| rewrite(k).map(|nk| (k.clone(), nk))).collect();
        for (old_key, new_key) in moved {
            if let Some(entry) = self.cache.remove(&old_key) {
                for prop in entry.keys() {
                    let fk = format!("{old_key}::{prop}");
                    let tk = format!("{new_key}::{prop}");
                    if let Some(g) = self.cache_gen.remove(&fk) {
                        self.cache_gen.insert(tk.clone(), g);
                    }
                    if let Some(w) = self.latest_write.remove(&fk) {
                        self.latest_write.insert(tk, w);
                    }
                }
                self.cache.entry(new_key).or_default().extend(entry);
            }
        }
    }

    /// Recomputes still-queued action paths from their pre-rename paths after a rejection, so a
    /// load queued through a rejected proxy doesn't fetch the rejected destination table.
    fn rebase_queued_paths(&mut self) {
        let updates: Vec<(usize, Path, Path)> = self
            .queue
            .iter()
            .enumerate()
            .filter_map(|(i, action)| {
                let raw = action.get("_path_raw").and_then(Json::as_array)?;
                if let Some(id) = action.get("_rename").and_then(Json::as_u64) {
                    if renamed_worksheet(raw).is_some() {
                        let path = self.with_current_names_before(raw, id);
                        return Some((i, path.clone(), path));
                    }
                    return None;
                }
                Some((i, self.with_current_names(raw), self.pending_path(raw)))
            })
            .collect();
        for (i, path, _) in &updates {
            self.queue[*i]["path"] = json!(path);
        }
        for (i, path, _) in &mut self.loads {
            if let Some((_, _, pending)) = updates.iter().find(|(j, _, _)| j == i) {
                *path = pending.clone();
            }
        }
        let mut set_moves = Vec::new();
        for (i, path, prop, _, _) in &mut self.sets {
            if let Some((_, wire, _)) = updates.iter().find(|(j, _, _)| j == i)
                && *path != *wire
            {
                set_moves.push((key(path), key(wire), prop.clone()));
                *path = wire.clone();
            }
        }
        for (old, new, prop) in set_moves {
            let mut emptied = false;
            let value = self.cache.get_mut(&old).and_then(|entry| {
                let value = entry.remove(&prop);
                emptied = entry.is_empty();
                value
            });
            if let Some(value) = value {
                self.cache.entry(new.clone()).or_default().insert(prop.clone(), value);
            }
            if emptied {
                self.cache.remove(&old);
            }
            if let Some(g) = self.cache_gen.remove(&format!("{old}::{prop}")) {
                self.cache_gen.insert(format!("{new}::{prop}"), g);
            }
            if let Some(w) = self.latest_write.remove(&format!("{old}::{prop}")) {
                self.latest_write.insert(format!("{new}::{prop}"), w);
            }
        }
    }

    /// Puts the properties a refused rename moved back under the original table, without
    /// taking back anything written under the new name after this batch.
    fn restore_moved(&mut self, rename: &SpeculativeRename, failed_sets: &[(usize, Path, String, u64, Json)]) {
        let new_key = key(&rename.new_path);
        // Only properties still owned by the speculative move are rolled back; a later successful
        // load has a newer cache generation even if it wrote the same value.
        let owned: Vec<String> = rename
            .moved_gen
            .iter()
            .filter(|(prop, generation)| self.cache_gen.get(&format!("{}::{prop}", key(&rename.new_path))) == Some(*generation))
            .map(|(prop, _)| prop.clone())
            .collect();
        let mut restored = Vec::new();
        for prop in &owned {
            if let Some(entry) = self.cache.get_mut(&new_key) {
                entry.remove(prop);
                if let Some(old) = rename.previous.get(prop) {
                    entry.insert(prop.clone(), old.clone());
                    restored.push(prop.clone());
                }
                if entry.is_empty() {
                    self.cache.remove(&new_key);
                }
            }
            if !self.cache.contains_key(&new_key)
                && let Some(old) = rename.previous.get(prop)
            {
                let mut entry = Map::new();
                entry.insert(prop.clone(), old.clone());
                self.cache.insert(new_key.clone(), entry);
                restored.push(prop.clone());
            }
        }
        for prop in restored {
            // An earlier rename in the same batch keeps the generation it saw, so it can still
            // undo its own move; do not pretend this rollback value is a fresh load.
            if let Some(generation) = rename.previous_gen.get(&prop).copied().filter(|g| *g > 0) {
                self.cache_gen.insert(format!("{}::{prop}", key(&rename.new_path)), generation);
            } else {
                self.cache_gen.remove(&format!("{}::{prop}", key(&rename.new_path)));
            }
        }
        for (old, new) in &rename.descendants {
            let gens = rename.descendant_gen.get(new);
            let owned: Vec<String> = self
                .cache
                .get(new)
                .into_iter()
                .flat_map(|entry| entry.keys())
                .filter(|prop| {
                    let current = self.cache_gen.get(&format!("{new}::{prop}")).copied().unwrap_or(0);
                    gens.and_then(|g| g.get(*prop)).copied() == Some(current)
                })
                .cloned()
                .collect();
            for prop in owned {
                if let Some(value) = self.cache.get_mut(new).and_then(|entry| entry.remove(&prop))
                    && let Some(g) = gens.and_then(|g| g.get(&prop)).copied()
                {
                    let old_key = format!("{old}::{prop}");
                    self.cache.entry(old.clone()).or_default().insert(prop.clone(), value);
                    if g > 0 {
                        self.cache_gen.insert(old_key.clone(), g);
                    } else {
                        self.cache_gen.remove(&old_key);
                    }
                    let new_key = format!("{new}::{prop}");
                    self.cache_gen.remove(&new_key);
                    if let Some(w) = self.latest_write.remove(&new_key) {
                        self.latest_write.insert(old_key, w);
                    }
                }
            }
            if self.cache.get(new).is_some_and(Map::is_empty) {
                self.cache.remove(new);
            }
        }
        for (k, entry) in &rename.destination {
            let gens = rename.destination_gen.get(k);
            let mut restored = Map::new();
            for (prop, value) in entry {
                let current = self.cache_gen.get(&format!("{k}::{prop}")).copied().unwrap_or(0);
                let saved = gens.and_then(|g| g.get(prop)).copied().unwrap_or(0);
                let present = self.cache.get(k).is_some_and(|m| m.contains_key(prop));
                if current == saved || !present {
                    restored.insert(prop.clone(), value.clone());
                }
            }
            if !restored.is_empty() {
                self.cache.entry(k.clone()).or_default().extend(restored);
            }
        }
        let old_entry = self.cache.entry(key(&rename.old_path)).or_default();
        for (prop, value) in &rename.moved {
            // A property this failed batch assigned is not a confirmed value of the old table.
            let from_failed_batch = failed_sets.iter().any(|(_, path, p, _, v)| p == prop && path == &rename.old_path && v == value);
            if !from_failed_batch {
                old_entry.entry(prop.clone()).or_insert_with(|| value.clone());
            }
        }
    }

    /// A table lookup bound to the renames already known when the proxy was obtained. A fresh
    /// `getItem("Sales")` after a new table took that name must not follow the old table's rename,
    /// while a proxy obtained before the rename still must.
    pub fn freeze_get_item(&self, path: &[Json], name: Json) -> Path {
        self.freeze_get_item_at(path, name, self.next_rename_id)
    }

    /// A lookup bound to a specific rename epoch (a collection load's epoch).
    pub fn freeze_get_item_at(&self, path: &[Json], name: Json, epoch: u64) -> Path {
        let mut step = method("getItem", vec![name]);
        if let Some(obj) = step.as_object_mut() {
            obj.insert("epoch".into(), json!(epoch));
        }
        child(path, step)
    }

    /// The rename epoch captured when this collection loaded its items.
    pub fn collection_epoch(&self, path: &[Json]) -> u64 {
        self.collection_epochs.get(&key(&self.with_current_names(path))).copied().unwrap_or(self.next_rename_id)
    }

    /// The id a proxy created now should use as its rename boundary.
    pub fn rename_epoch(&self) -> u64 {
        self.next_rename_id
    }

    /// A fresh id for one `getActiveWorksheet` proxy, so its resolved worksheet identity can be
    /// told apart from another active proxy created in the same rename epoch.
    pub fn allocate_sheet_proxy(&mut self) -> u64 {
        self.next_sheet_proxy = self.next_sheet_proxy.wrapping_add(1);
        self.next_sheet_proxy
    }

    /// Binds a worksheet proxy to the worksheet whose name the host reported, and moves the
    /// values cached under the active-worksheet path to that worksheet's path. `captured` is the
    /// rename epoch the observation was queued at: the reported name already includes renames
    /// completed before it, and renames queued after it (id >= captured) are replayed to the
    /// worksheet's final name. Later renames are followed from that final name.
    ///
    /// The binding keeps the *reported* name and the epoch it was captured at, not the name
    /// those renames lead to: a rename the host refuses later must leave the proxy on the
    /// worksheet it was actually observed on. The name they lead to is only the destination
    /// the cached values move to.
    fn bind_proxy_name(&mut self, proxy: u64, name: &str, captured: u64) {
        let reported = name.to_string();
        let mut current = reported.clone();
        for (from, to, id) in &self.sheet_renames {
            if *id >= captured && from.eq_ignore_ascii_case(&current) {
                current = to.clone();
            }
        }
        // A proxy already bound to this name keeps its binding: its cached values are already
        // where they belong, and the renames must not be replayed a second time.
        if let Some((known, known_captured)) = self.active_proxy_names.get(&proxy)
            && self.replayed_name(known, *known_captured, None).eq_ignore_ascii_case(&current)
        {
            return;
        }
        self.active_proxy_names.insert(proxy, (reported, captured));
        let lower = current.to_ascii_lowercase();
        // The values cached under the active-worksheet path belong to the worksheet it names.
        let rewrite = |k: &str| -> Option<String> {
            let mut path: Vec<Json> = serde_json::from_str(k).ok()?;
            let mut changed = false;
            for step in path.iter_mut() {
                if step.get("m").and_then(Json::as_str) != Some("getActiveWorksheet") {
                    continue;
                }
                // Move only cache entries owned by the proxy being bound: another active
                // proxy's cached values belong to its own worksheet.
                if step.get("proxy").and_then(Json::as_u64) != Some(proxy) {
                    continue;
                }
                *step = method("getItem", vec![json!(lower.clone())]);
                changed = true;
            }
            if !changed {
                return None;
            }
            let new_key = key(&path);
            (new_key != k).then_some(new_key)
        };
        let moved_epochs: Vec<(String, String, u64)> =
            self.collection_epochs.iter().filter_map(|(k, v)| rewrite(k).map(|nk| (k.clone(), nk, *v))).collect();
        for (old_key, new_key, val) in moved_epochs {
            self.collection_epochs.remove(&old_key);
            self.collection_epochs.insert(new_key, val);
        }
        let moved: Vec<(String, String)> = self.cache.keys().filter_map(|k| rewrite(k).map(|nk| (k.clone(), nk))).collect();
        for (old_key, new_key) in moved {
            let Some(entry) = self.cache.remove(&old_key) else { continue };
            for (prop, value) in entry {
                let fk = format!("{old_key}::{prop}");
                let tk = format!("{new_key}::{prop}");
                let (src_cache, src_write) = (self.cache_gen.get(&fk).copied().unwrap_or(0), self.latest_write.get(&fk).copied().unwrap_or(0));
                let dest_has = self.cache.get(&new_key).is_some_and(|m| m.contains_key(&prop));
                let (dest_cache, dest_write) = (self.cache_gen.get(&tk).copied().unwrap_or(0), self.latest_write.get(&tk).copied().unwrap_or(0));
                self.cache_gen.remove(&fk);
                self.latest_write.remove(&fk);
                // A newer value already cached under the worksheet's name (a named-proxy write
                // or load) is kept, with its ownership metadata.
                if dest_has && dest_cache >= src_cache && dest_write >= src_write {
                    continue;
                }
                self.cache.entry(new_key.clone()).or_default().insert(prop, value);
                self.cache_gen.insert(tk.clone(), dest_cache.max(src_cache));
                self.latest_write.insert(tk, dest_write.max(src_write));
            }
        }
    }

    /// Binds unresolved active proxies from the host's per-action `active` answer (the worksheet
    /// name each action's path resolved before it ran). Runs after the host's renames are
    /// recorded so a rename queued after the action moves the binding to its final name.
    fn bind_active_from_reply(&mut self, pending: &Pending, reply: &Json) {
        let Some(active) = reply.get("active").and_then(Json::as_array) else { return };
        for (i, (raw_path, epoch)) in pending.action_paths.iter().enumerate() {
            let Some(name) = active.get(i).and_then(Json::as_str) else { continue };
            let Some((_, proxy)) = active_proxy_step(raw_path) else { continue };
            if self.active_proxy_names.contains_key(&proxy) {
                continue;
            }
            self.bind_proxy_name(proxy, name, *epoch);
        }
    }

    /// The worksheet name an active-worksheet proxy at `(proxy, epoch)` should see now: a proxy
    /// whose name was resolved follows only renames of that same sheet; otherwise fall back to
    /// the first active rename at or after the proxy's epoch.
    fn active_proxy_name(&self, proxy: Option<u64>, epoch: u64) -> Option<String> {
        if let Some((name, captured)) = proxy.and_then(|id| self.active_proxy_names.get(&id)) {
            // The proxy's own worksheet: only its renames move it.
            return Some(self.replayed_name(name, *captured, None));
        }
        self.active_name_at(epoch)
    }

    fn replayed_name(&self, name: &str, captured: u64, skip: Option<u64>) -> String {
        replayed_name(&self.sheet_renames, name, captured, skip, None)
    }

    /// Rewrites a lookup only for renames that happened after the proxy was obtained.
    pub fn with_current_names(&self, path: &[Json]) -> Path {
        self.rewrite_names(path, true, None)
    }

    /// Rewrites a path as if the still-speculative worksheet renames had not been queued: the
    /// worksheet identity a delayed load actually observed.
    fn with_source_names(&self, path: &[Json]) -> Path {
        let skip: HashSet<u64> = self.sheet_moves.keys().copied().collect();
        self.rewrite_names(path, true, Some(&skip))
    }

    /// A worksheet action's wire path after renames older than its own rename only.
    fn with_current_names_before(&self, path: &[Json], bound: u64) -> Path {
        let mut p = path.to_vec();
        for i in 0..p.len() {
            if i > 0
                && p[i - 1].get("p").and_then(Json::as_str) == Some("worksheets")
                && p[i].get("m").and_then(Json::as_str) == Some("getItem")
                && let Some(name) = p[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).map(str::to_string)
            {
                let proxy_epoch = p[i].get("epoch").and_then(Json::as_u64).unwrap_or(0);
                let mut current = name.clone();
                for (from, to, id) in &self.sheet_renames {
                    if *id >= proxy_epoch && *id < bound && from.eq_ignore_ascii_case(&current) {
                        current = to.clone();
                    }
                }
                if current != name
                    && let Some(args) = p[i].get_mut("a").and_then(|a| a.as_array_mut())
                {
                    args[0] = json!(current);
                }
                if let Some(obj) = p[i].as_object_mut() {
                    obj.remove("epoch");
                }
            }
        }
        p
    }

    /// The active worksheet's name as a proxy created at `epoch` should see it: the first active
    /// rename at or after the proxy's epoch, followed through chained renames of that sheet only.
    fn active_name_at(&self, epoch: u64) -> Option<String> {
        let mut it = self.active_sheet_renames.iter().filter(|(_, _, id)| *id >= epoch);
        let (_, to, _) = it.next()?;
        let mut current = to.clone();
        for (from, to, _) in it {
            if from.eq_ignore_ascii_case(&current) {
                current = to.clone();
            }
        }
        Some(current)
    }

    fn rewrite_names(&self, path: &[Json], worksheets: bool, skip_ids: Option<&HashSet<u64>>) -> Path {
        let mut p = path.to_vec();
        let renamed = !self.rename_history.is_empty() || !self.rename_log.is_empty();
        for i in 0..p.len() {
            if p[i].get("m").and_then(Json::as_str) == Some("getActiveWorksheet") {
                let epoch = p[i].get("epoch").and_then(Json::as_u64).unwrap_or(0);
                let proxy = p[i].get("proxy").and_then(Json::as_u64);
                let resolved = match (skip_ids, proxy.and_then(|id| self.active_proxy_names.get(&id))) {
                    (Some(skip), Some((name, captured))) => Some(replayed_name(&self.sheet_renames, name, *captured, None, Some(skip))),
                    _ => self.active_proxy_name(proxy, epoch),
                };
                if let Some(name) = resolved {
                    // The resolved name already followed every rename of that worksheet; the
                    // generic worksheet replay below must not apply them a second time.
                    p[i] = method("getItem", vec![json!(name)]);
                    continue;
                } else {
                    // No name resolved yet: the host resolves the active worksheet itself. Keep
                    // the proxy id and epoch on the in-memory path (per-proxy cache ownership and
                    // rename boundary); wire_path strips both before the request reaches the host.
                    continue;
                }
            }
            if worksheets
                && i > 0
                && p[i - 1].get("p").and_then(Json::as_str) == Some("worksheets")
                && p[i].get("m").and_then(Json::as_str) == Some("getItem")
            {
                if let Some(name) = p[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).map(str::to_string) {
                    let epoch = p[i].get("epoch").and_then(Json::as_u64).unwrap_or(0);
                    let mut current = name.clone();
                    for (from, to, id) in &self.sheet_renames {
                        if skip_ids.is_some_and(|ids| ids.contains(id)) {
                            continue;
                        }
                        if *id >= epoch && from.eq_ignore_ascii_case(&current) {
                            current = to.clone();
                        }
                    }
                    if current != name
                        && let Some(args) = p[i].get_mut("a").and_then(|a| a.as_array_mut())
                    {
                        args[0] = json!(current);
                    }
                }
                if let Some(obj) = p[i].as_object_mut() {
                    obj.remove("epoch");
                    obj.remove("proxy");
                }
                continue;
            }
            if !worksheets
                && i > 0
                && p[i - 1].get("p").and_then(Json::as_str) == Some("worksheets")
                && p[i].get("m").and_then(Json::as_str) == Some("getItem")
            {
                if let Some(obj) = p[i].as_object_mut() {
                    obj.remove("epoch");
                }
                continue;
            }
            if i == 0 || p[i - 1].get("p").and_then(Json::as_str) != Some("tables") {
                continue;
            }
            if p[i].get("m").and_then(Json::as_str) != Some("getItem") {
                continue;
            }
            // The epoch is library bookkeeping, never a host path step or part of a cache key;
            // strip it even while no rename exists, so the key doesn't change when one happens.
            let epoch = p[i].get("epoch").and_then(Json::as_u64).unwrap_or(0);
            if renamed && let Some(name) = p[i].get("a").and_then(|a| a.get(0)).and_then(Json::as_str).map(str::to_string) {
                let mut current = name.clone();
                for op in self.rename_history.iter().chain(self.rename_log.iter()).filter(|o| !o.rejected && o.id >= epoch) {
                    if op.from.eq_ignore_ascii_case(&current) {
                        current = op.to.clone();
                    }
                }
                if current != name
                    && let Some(args) = p[i].get_mut("a").and_then(|a| a.as_array_mut())
                {
                    args[0] = json!(current);
                }
            }
            if let Some(obj) = p[i].as_object_mut() {
                obj.remove("epoch");
            }
        }
        p
    }

    /// Queues a method called for its effect.
    pub fn call(&mut self, path: &[Json], method: &str, args: Vec<Json>) {
        let queue_epoch = self.next_rename_id;
        self.queue.push(json!({
            "op": "call",
            "path": wire_path(&self.with_current_names(path)),
            "method": method,
            "args": args,
            "_path_raw": path,
            "_path_epoch": queue_epoch,
        }));
    }

    /// A property known so far (loaded, or set since).
    pub fn get(&self, path: &[Json], prop: &str) -> Option<&Json> {
        self.cache.get(&key(path)).and_then(|m| m.get(prop))
    }

    /// The queued actions, taken for one sync, and the loads waiting for its answer.
    pub fn take(&mut self) -> (Vec<Json>, Pending) {
        let actions = self.queue.len();
        self.batch_proxy_loads.clear();
        let renames = std::mem::take(&mut self.batch_renames);
        for rename in &renames {
            self.outstanding_renames.insert(rename.op);
        }
        let mut queue = std::mem::take(&mut self.queue);
        let action_paths: Vec<(Path, u64)> = queue
            .iter()
            .map(|action| {
                let raw = action.get("_path_raw").and_then(|v| serde_json::from_value::<Path>(v.clone()).ok()).unwrap_or_default();
                let epoch = action.get("_path_epoch").and_then(Json::as_u64).unwrap_or(0);
                (raw, epoch)
            })
            .collect();
        for action in &mut queue {
            if let Some(o) = action.as_object_mut() {
                o.remove("_rename");
                o.remove("_path_raw");
                o.remove("_path_epoch");
            }
        }
        (
            queue,
            Pending {
                loads: std::mem::take(&mut self.loads),
                sets: std::mem::take(&mut self.sets),
                set_raw: std::mem::take(&mut self.set_raw),
                action_paths,
                actions,
                write_gen: self.write_gen,
                renames,
                table_ops: std::mem::take(&mut self.batch_table_renames),
                sheet_renames: std::mem::take(&mut self.batch_sheet_renames),
                active_renames: std::mem::take(&mut self.batch_active_renames),
            },
        )
    }

    /// Reads a sync's answer: `{"results": [...]}` fills the loaded objects; `{"error": …}` is the
    /// error the sync rejects with. An answer that doesn't carry one result per action is refused
    /// rather than leaving loaded properties unset.
    pub fn apply(&mut self, mut pending: Pending, reply: &Json) -> Result<Json, OfficeError> {
        enum Answer<'a> {
            Results(&'a [Json]),
            Failed(OfficeError),
        }
        let rename_ids = pending.table_ops.clone();
        let sheet_ids = pending.sheet_renames.clone();
        let answer = match results(reply) {
            Ok(r) if r.len() == pending.actions => Answer::Results(r),
            Ok(r) => {
                // The host may have committed the batch and returned a malformed count. Settle
                // the renames as unknown rather than undoing a change the host kept.
                let message = format!("the host answered {} results for {} actions", r.len(), pending.actions);
                self.finish_renames(&rename_ids, false);
                for id in &sheet_ids {
                    self.sheet_moves.remove(id);
                }
                self.accept_delayed_sheet_loads(&sheet_ids);
                self.accept_delayed_sheet_epochs(&sheet_ids);
                return Err(OfficeError::new("GeneralException", message));
            }
            Err(e) if reply.get("error").is_some() => Answer::Failed(e),
            Err(e) => {
                // No `results` array and no host error: the batch's fate is unknown, not a
                // confirmed rejection.
                self.finish_renames(&rename_ids, false);
                for id in &sheet_ids {
                    self.sheet_moves.remove(id);
                }
                self.accept_delayed_sheet_loads(&sheet_ids);
                self.accept_delayed_sheet_epochs(&sheet_ids);
                return Err(e);
            }
        };
        let results = match answer {
            Answer::Results(r) => {
                for id in &sheet_ids {
                    self.sheet_moves.remove(id);
                }
                self.record_host_renames(reply, &sheet_ids, &pending.active_renames);
                self.bind_active_from_reply(&pending, reply);
                self.accept_delayed_sheet_loads(&sheet_ids);
                self.accept_delayed_sheet_epochs(&sheet_ids);
                r
            }
            Answer::Failed(e) => {
                // The host rolled the batch back: what the assignments queued speculatively (and
                // what earlier loads had confirmed) is no longer what the workbook holds. Newer
                // queued writes are not affected; they apply (or roll back) with their own sync.
                // Only this batch's renames were refused. Replaying the rest keeps a later
                // rename that chained from them without restoring an intermediate name.
                // Rebase renames queued while this batch was in flight: a later rename of the
                // same proxy must keep the name the host still has after the rejection.
                for id in &pending.sheet_renames {
                    if let Some((from, to, _)) = self.sheet_renames.iter().find(|(_, _, rid)| rid == id).cloned() {
                        for (f, _, rid) in &mut self.sheet_renames {
                            if *rid > *id && f.eq_ignore_ascii_case(&to) {
                                *f = from.clone();
                            }
                        }
                    }
                }
                self.sheet_renames.retain(|(_, _, id)| !pending.sheet_renames.contains(id));
                self.rollback_delayed_sheet_loads(&pending.sheet_renames);
                self.rollback_delayed_sheet_epochs(&pending.sheet_renames);
                let rejected: Vec<u64> = pending.table_ops.iter().copied().filter(|id| self.rename_log.iter().any(|o| o.id == *id)).collect();
                for id in rejected {
                    let Some((base, to, from)) = self.rename_log.iter().find(|o| o.id == id).map(|o| (o.base.clone(), o.to.clone(), o.from.clone()))
                    else {
                        continue;
                    };
                    let mut rebased = std::collections::HashSet::new();
                    for op in
                        self.rename_log.iter_mut().filter(|o| !o.rejected && o.base.eq_ignore_ascii_case(&base) && o.from.eq_ignore_ascii_case(&to))
                    {
                        op.from = from.clone();
                        rebased.insert(op.id);
                    }
                    for rename in self.batch_renames.iter_mut().filter(|r| rebased.contains(&r.op)) {
                        rebase_path(&mut rename.old_path, &to, &from);
                    }
                    for action in &mut self.queue {
                        if action.get("_rename").and_then(Json::as_u64).is_some_and(|id| rebased.contains(&id))
                            && let Some(path) = action.get_mut("path").and_then(Json::as_array_mut)
                        {
                            rebase_path(path, &to, &from);
                        }
                    }
                }
                self.finish_renames(&rename_ids, true);
                self.rebase_queued_paths();
                for (_, path, prop, set_gen, _) in &pending.sets {
                    // A later set to the same path and property (queued while this sync was in
                    // flight) owns the cached value now.
                    if self.latest_write.get(&format!("{}::{}", key(path), prop)).copied().unwrap_or(0) > *set_gen
                        || self.sets.iter().any(|(_, p, pr, g, _)| p == path && pr == prop && *g > *set_gen)
                    {
                        continue;
                    }
                    let k = key(path);
                    let empty = self.cache.get_mut(&k).is_some_and(|m| {
                        m.remove(prop);
                        m.is_empty()
                    });
                    if empty {
                        self.cache.remove(&k);
                    }
                }
                let rejected: HashSet<(String, String)> = pending.sets.iter().map(|(_, p, prop, _, _)| (key(p), prop.clone())).collect();
                // Undo worksheet and table moves together, newest first: a worksheet rename and a
                // table rename in one batch may have moved the same cached descendant keys.
                let mut rollback: Vec<(u64, Option<usize>)> = pending.renames.iter().enumerate().map(|(i, r)| (r.op, Some(i))).collect();
                rollback.extend(sheet_ids.iter().map(|id| (*id, None)));
                rollback.sort_by_key(|a| std::cmp::Reverse(a.0));
                for (id, table) in rollback {
                    if let Some(i) = table {
                        self.restore_moved(&pending.renames[i], &pending.sets);
                        continue;
                    }
                    let Some(m) = self.sheet_moves.remove(&id) else { continue };
                    for (old, new, prop, g) in m.owned.iter().rev() {
                        let current = self.cache_gen.get(&format!("{new}::{prop}")).copied().unwrap_or(0);
                        if current != *g {
                            continue;
                        }
                        let value = self.cache.get_mut(new).and_then(|entry| entry.remove(prop));
                        // A rejected assignment is removed from the destination but never
                        // restored to the source.
                        if rejected.contains(&(old.clone(), prop.clone())) {
                            continue;
                        }
                        if let Some(value) = value {
                            self.cache.entry(old.clone()).or_default().insert(prop.clone(), value);
                        }
                    }
                    for (k, entry) in m.previous {
                        let dest = self.cache.entry(k).or_default();
                        for (prop, value) in entry {
                            dest.entry(prop).or_insert(value);
                        }
                    }
                    for (old_k, new_k, val) in m.epochs {
                        if self.collection_epochs.get(&new_k) == Some(&val) {
                            self.collection_epochs.remove(&new_k);
                            self.collection_epochs.insert(old_k, val);
                        }
                    }
                }
                return Err(e);
            }
        };
        let loads = std::mem::take(&mut pending.loads);
        self.apply_loads(&pending, loads, results)?;
        self.finish_renames(&rename_ids, false);
        Ok(Json::Array(results.to_vec()))
    }

    /// Records host-resolved worksheet renames, moving their cached properties and active identity.
    fn record_host_renames(&mut self, reply: &Json, pending_sheet_renames: &[u64], pending_active: &[(u64, Option<u64>, String)]) {
        let Some(list) = reply.get("renames").and_then(Json::as_array) else { return };
        let mut active = Vec::new();
        let mut host_order: Vec<u64> = Vec::new();
        let mut matched: Vec<u64> = Vec::new();
        let mut pending_active: Vec<(u64, Option<u64>, String)> = pending_active.to_vec();
        for pair in list {
            if let (Some(old), Some(new)) = (pair.get("old").and_then(Json::as_str), pair.get("new").and_then(Json::as_str)) {
                let is_active = pair.get("active").and_then(Json::as_bool) == Some(true);
                let id = if is_active && let Some(pos) = pending_active.iter().position(|(_, _, n)| n.eq_ignore_ascii_case(new)) {
                    // An active-worksheet rename queued without an old name keeps its queue-time
                    // id (the epoch boundary later proxies compare against) and resolves here,
                    // before a same-named speculative operation can claim it.
                    let (id, proxy, _) = pending_active.remove(pos);
                    self.sheet_renames.push((old.to_string(), new.to_string(), id));
                    self.move_sheet_cache(old, new, true, proxy, id);
                    if let Some(p) = proxy {
                        self.active_proxy_names.insert(p, (new.to_string(), id));
                    }
                    id
                } else if let Some((_, _, id)) = self.sheet_renames.iter().find(|(f, t, id)| {
                    pending_sheet_renames.contains(id) && !matched.contains(id) && f.eq_ignore_ascii_case(old) && t.eq_ignore_ascii_case(new)
                }) {
                    *id
                } else {
                    let id = self.next_rename_id;
                    self.next_rename_id = self.next_rename_id.wrapping_add(1);
                    self.sheet_renames.push((old.to_string(), new.to_string(), id));
                    self.move_sheet_cache(old, new, is_active, None, id);
                    id
                };
                matched.push(id);
                if !host_order.contains(&id) {
                    host_order.push(id);
                }
                if is_active {
                    active.push((old.to_string(), new.to_string(), id));
                }
            }
        }
        // The host reports renames in execution order, which can differ from the order their
        // speculative ids were allocated in: replay the batch's entries in host order (the ids
        // still carry the epochs).
        if host_order.len() > 1 {
            let slots: Vec<usize> = self.sheet_renames.iter().enumerate().filter(|(_, (_, _, id))| host_order.contains(id)).map(|(i, _)| i).collect();
            let ordered: Vec<(String, String, u64)> =
                host_order.iter().filter_map(|id| self.sheet_renames.iter().find(|(_, _, i)| i == id).cloned()).collect();
            for (slot, entry) in slots.into_iter().zip(ordered) {
                self.sheet_renames[slot] = entry;
            }
        }
        self.active_sheet_renames.extend(active);
    }

    /// Caches a sync's accepted load results, keeping newer queued writes and the collection load
    /// epoch associated with the matching items snapshot.
    fn apply_loads(&mut self, pending: &Pending, loads: Vec<(usize, Path, Option<u64>)>, results: &[Json]) -> Result<(), OfficeError> {
        // A worksheet proxy that loaded its own name knows which worksheet it is: bind it to
        // that worksheet, so a later rename of another (active) worksheet never moves it.
        for (i, raw_path, _) in &loads {
            let Some(props) = results.get(*i).and_then(Json::as_object) else { continue };
            let Some(name) = props.get("name").and_then(Json::as_str) else { continue };
            let Some(last) = raw_path.last() else { continue };
            if last.get("m").and_then(Json::as_str) != Some("getActiveWorksheet") {
                continue;
            }
            let Some(proxy) = last.get("proxy").and_then(Json::as_u64) else { continue };
            // A proxy the host's own rename recorded this batch is already pinned to its sheet.
            if self.active_proxy_names.contains_key(&proxy) {
                continue;
            }
            let captured = last.get("epoch").and_then(Json::as_u64).unwrap_or_else(|| self.rename_epoch());
            self.bind_proxy_name(proxy, name, captured);
        }
        for (i, raw_path, load_epoch) in loads {
            // The wire path was normalized when the load was queued; replaying worksheet renames
            // here would apply them a second time. Table renames may still have happened since.
            let path = self.with_current_names(&raw_path);
            let source_path = self.with_source_names(&raw_path);
            let props = results
                .get(i)
                .and_then(Json::as_object)
                .ok_or_else(|| OfficeError::new("GeneralException", format!("load {i} has no result object")))?;
            // A load result queued before an assignment of the same property must not overwrite
            // it: the assignment is newer. One queued after the assignment does. A write queued
            // after the batch left the context is newer than every load in it, even if that
            // write's own sync finished first; the batch's generation is the baseline.
            let load_key = key(&path);
            let overridden = |target_key: &str, action: usize, p: &str| {
                pending.sets.iter().any(|(j, sp, spr, _, _)| {
                    spr == p && pending.set_raw.get(j).map_or_else(|| key(sp), |raw| key(&self.with_current_names(raw))) == target_key && *j > action
                }) || self.sets.iter().any(|(j, sp, spr, _, _)| {
                    spr == p && self.set_raw.get(j).map_or_else(|| key(sp), |raw| key(&self.with_current_names(raw))) == target_key
                }) || self.latest_write.get(&format!("{target_key}::{p}")).copied().unwrap_or(0) > pending.write_gen
            };
            let mut props = props.clone();
            props.retain(|p, _| !overridden(&load_key, i, p));
            let loaded_items = props.contains_key("items");
            // A collection's items become objects of their own: `worksheets.items[0].name`.
            let is_collection = path.last().and_then(|s| s.get("p")).and_then(Json::as_str).is_some_and(|p| matches!(p, "tables" | "worksheets"));
            let mut members: Vec<(Path, Path, Map<String, Json>)> = Vec::new();
            if let Some(Json::Array(items)) = props.get("items") {
                for item in items {
                    if let Some(name) = item.get("name").and_then(Json::as_str)
                        && let Json::Object(fields) = item
                    {
                        // Build members from the queued path (whose worksheet lookups keep their
                        // proxy epoch), so an already-normalized parent is not renamed again.
                        let mut at = child(&raw_path, method("getItem", vec![json!(name)]));
                        let mut source_at = at.clone();
                        if is_collection && let Some(epoch) = load_epoch {
                            if let Some(obj) = at.last_mut().and_then(Json::as_object_mut) {
                                obj.insert("epoch".into(), json!(epoch));
                            }
                            source_at = at.clone();
                            at = self.with_current_names(&at);
                        }
                        let source_at = self.with_source_names(&source_at);
                        let member_key = key(&at);
                        let fields: Map<String, Json> = fields
                            .iter()
                            .filter(|(prop, _)| !overridden(&member_key, i, prop))
                            .map(|(prop, value)| (prop.clone(), value.clone()))
                            .collect();
                        if !fields.is_empty() {
                            members.push((at, source_at, fields));
                        }
                    }
                }
            }
            for (at, source_at, fields) in members {
                self.cache.entry(key(&at)).or_default().extend(fields.clone());
                let loaded_members: Vec<String> = fields.keys().cloned().collect();
                for prop in &loaded_members {
                    self.touch_cache(&at, prop);
                }
                self.track_delayed_sheet_load(&source_at, &at, &loaded_members);
            }
            let loaded: Vec<String> = props.keys().cloned().collect();
            self.cache.entry(key(&path)).or_default().extend(props);
            for prop in &loaded {
                self.touch_cache(&path, prop);
            }
            self.track_delayed_sheet_load(&source_path, &path, &loaded);
            if let Some(epoch) = load_epoch
                && loaded_items
            {
                let dest_key = key(&path);
                let source_key = key(&source_path);
                if source_key != dest_key {
                    let previous_dest = self.collection_epochs.get(&dest_key).copied();
                    self.sheet_delayed_epochs.retain(|e| e.dest_key != dest_key);
                    self.sheet_delayed_epochs.push(DelayedSheetEpoch { source_key, dest_key: dest_key.clone(), epoch, previous_dest });
                }
                self.collection_epochs.insert(dest_key, epoch);
            }
        }
        Ok(())
    }

    /// Records properties a load cached under a speculative worksheet destination while the
    /// request itself named the source worksheet, so a rejection can move them back.
    fn track_delayed_sheet_load(&mut self, source: &[Json], dest: &[Json], props: &[String]) {
        if props.is_empty() {
            return;
        }
        let source_key = key(source);
        let dest_key = key(dest);
        if source_key == dest_key {
            return;
        }
        for prop in props {
            let Some(generation) = self.cache_gen.get(&format!("{dest_key}::{prop}")).copied() else { continue };
            if generation == 0 {
                continue;
            }
            self.sheet_delayed_loads.retain(|e| !(e.dest_key == dest_key && e.prop == *prop));
            self.sheet_delayed_loads.push(DelayedSheetLoad {
                source_key: source_key.clone(),
                dest_key: dest_key.clone(),
                prop: prop.clone(),
                generation,
            });
        }
    }

    /// Settles delayed sheet loads whose speculative rename was accepted: their destination is
    /// now permanent, so only renames still in flight keep tracking them.
    fn accept_delayed_sheet_loads(&mut self, accepted: &[u64]) {
        if accepted.is_empty() || self.sheet_delayed_loads.is_empty() {
            return;
        }
        let renames: Vec<(String, String, u64)> = self.sheet_renames.iter().filter(|(_, _, id)| accepted.contains(id)).cloned().collect();
        let tracked = std::mem::take(&mut self.sheet_delayed_loads);
        for mut entry in tracked {
            let source = remap_sheet_key(&entry.source_key, &renames);
            if source == entry.dest_key {
                continue;
            }
            entry.source_key = source;
            if self.cache_gen.get(&format!("{}::{}", entry.dest_key, entry.prop)).copied().unwrap_or(0) != entry.generation {
                continue;
            }
            self.sheet_delayed_loads.push(entry);
        }
    }

    /// Moves delayed sheet load values back to the source identity their request named when a
    /// speculative rename is rejected, without touching properties independently loaded under the
    /// destination or overwritten by a newer load/write.
    fn rollback_delayed_sheet_loads(&mut self, rejected: &[u64]) {
        if self.sheet_delayed_loads.is_empty() {
            return;
        }
        let rejected_set: HashSet<u64> = rejected.iter().copied().collect();
        let remaining: Vec<(String, String, u64)> =
            self.sheet_renames.iter().filter(|(_, _, id)| self.sheet_moves.contains_key(id) && !rejected_set.contains(id)).cloned().collect();
        let tracked = std::mem::take(&mut self.sheet_delayed_loads);
        for mut entry in tracked {
            let target = remap_sheet_key(&entry.source_key, &remaining);
            let dest_gen_key = format!("{}::{}", entry.dest_key, entry.prop);
            if self.cache_gen.get(&dest_gen_key).copied().unwrap_or(0) != entry.generation {
                continue;
            }
            if target == entry.dest_key {
                self.sheet_delayed_loads.push(entry);
                continue;
            }
            let Some(value) = self.cache.get_mut(&entry.dest_key).and_then(|m| m.remove(&entry.prop)) else { continue };
            if self.cache.get(&entry.dest_key).is_some_and(Map::is_empty) {
                self.cache.remove(&entry.dest_key);
            }
            self.cache_gen.remove(&dest_gen_key);
            let write = self.latest_write.remove(&dest_gen_key);
            let target_gen_key = format!("{target}::{}", entry.prop);
            let target_gen = self.cache_gen.get(&target_gen_key).copied().unwrap_or(0);
            if target_gen > entry.generation {
                continue;
            }
            self.cache.entry(target.clone()).or_default().insert(entry.prop.clone(), value);
            if entry.generation > 0 {
                self.cache_gen.insert(target_gen_key.clone(), entry.generation);
            }
            if let Some(w) = write {
                self.latest_write.insert(target_gen_key, w);
            }
            if target != entry.source_key {
                entry.dest_key = target;
                self.sheet_delayed_loads.push(entry);
            }
        }
    }

    /// Settles delayed collection epochs whose speculative rename was accepted.
    fn accept_delayed_sheet_epochs(&mut self, accepted: &[u64]) {
        if accepted.is_empty() || self.sheet_delayed_epochs.is_empty() {
            return;
        }
        let renames: Vec<(String, String, u64)> = self.sheet_renames.iter().filter(|(_, _, id)| accepted.contains(id)).cloned().collect();
        let tracked = std::mem::take(&mut self.sheet_delayed_epochs);
        for mut entry in tracked {
            let source = remap_sheet_key(&entry.source_key, &renames);
            if source == entry.dest_key {
                continue;
            }
            entry.source_key = source;
            self.sheet_delayed_epochs.push(entry);
        }
    }

    /// Moves a delayed collection's captured epoch back to the source identity its request named
    /// on rejection, preserving a destination epoch that was refreshed independently.
    fn rollback_delayed_sheet_epochs(&mut self, rejected: &[u64]) {
        if self.sheet_delayed_epochs.is_empty() {
            return;
        }
        let rejected_set: HashSet<u64> = rejected.iter().copied().collect();
        let remaining: Vec<(String, String, u64)> =
            self.sheet_renames.iter().filter(|(_, _, id)| self.sheet_moves.contains_key(id) && !rejected_set.contains(id)).cloned().collect();
        let tracked = std::mem::take(&mut self.sheet_delayed_epochs);
        for mut entry in tracked {
            let target = remap_sheet_key(&entry.source_key, &remaining);
            if target == entry.dest_key {
                self.sheet_delayed_epochs.push(entry);
                continue;
            }
            if self.collection_epochs.get(&entry.dest_key).copied() == Some(entry.epoch) {
                self.collection_epochs.remove(&entry.dest_key);
                if let Some(prev) = entry.previous_dest {
                    self.collection_epochs.insert(entry.dest_key.clone(), prev);
                }
            }
            let target_current = self.collection_epochs.get(&target).copied();
            if target_current.is_none_or(|current| current <= entry.epoch) {
                self.collection_epochs.insert(target.clone(), entry.epoch);
            }
            if target != entry.source_key {
                entry.previous_dest = target_current;
                entry.dest_key = target;
                self.sheet_delayed_epochs.push(entry);
            }
        }
    }

    /// A batch whose outcome is unknown (transport failure or timeout): keep speculative renames
    /// and writes, because the host may have committed them, but settle the rename bookkeeping.
    pub fn apply_unknown(&mut self, pending: Pending) {
        self.finish_renames(&pending.table_ops, false);
        for id in &pending.sheet_renames {
            self.sheet_moves.remove(id);
        }
        self.accept_delayed_sheet_loads(&pending.sheet_renames);
        self.accept_delayed_sheet_epochs(&pending.sheet_renames);
    }
}

/// A sync's answer: the results, one per action, or the error it carries.
pub fn results(reply: &Json) -> Result<&[Json], OfficeError> {
    if let Some(e) = reply.get("error") {
        return Err(OfficeError {
            code: e.get("code").and_then(Json::as_str).unwrap_or("GeneralException").to_string(),
            message: e.get("message").and_then(Json::as_str).unwrap_or("The request failed").to_string(),
            action: e.get("action").and_then(Json::as_u64),
        });
    }
    reply
        .get("results")
        .and_then(Json::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| OfficeError::new("GeneralException", "the host's answer has no results"))
}

/// The property names a `load()` argument names: `"a, b"`, `["a", "b"]`, `{select: "a,b"}` or
/// `{a: true, b: true}` (already turned into JSON).
pub fn load_props(arg: &Json) -> Vec<String> {
    match arg {
        Json::String(s) => s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect(),
        Json::Array(list) => list.iter().filter_map(Json::as_str).map(str::to_string).collect(),
        Json::Object(o) => match o.get("select") {
            Some(sel) => load_props(sel),
            None => o.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect(),
        },
        _ => Vec::new(),
    }
}

/// The requirement sets this library supports, with the highest version of each. The plugin
/// host checks Office add-ins' `<Requirements>` against the same table
/// (`gridcraft_plugin::office::API_SETS`; a test keeps them equal).
///
/// ExcelApi 1.4 is reported so add-ins written for it load; only the objects `js` defines exist
/// (docs/officejs.md), the rest answers `NotImplemented`.
pub const SUPPORTED_SETS: &[(&str, (u32, u32))] = &[
    ("ExcelApi", (1, 4)),
    ("AddinCommands", (1, 1)),
    ("DocumentEvents", (1, 1)),
    ("Settings", (1, 1)),
    ("Selection", (1, 1)),
    ("TextCoercion", (1, 1)),
    ("MatrixCoercion", (1, 1)),
];

/// The Common API methods this library implements (`<Requirements><Methods>`), as the plugin
/// host checks them (`gridcraft_plugin::office::API_METHODS`).
pub const SUPPORTED_METHODS: &[&str] = &[
    "Document.getSelectedDataAsync",
    "Document.setSelectedDataAsync",
    "Document.addHandlerAsync",
    "Document.removeHandlerAsync",
    "Settings.get",
    "Settings.set",
    "Settings.remove",
    "Settings.saveAsync",
];

/// `Office.context.requirements.isSetSupported(name, minVersion)`.
pub fn is_set_supported(name: &str, min: Option<&str>) -> bool {
    let Some((_, have)) = SUPPORTED_SETS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) else { return false };
    let want = match min {
        None | Some("") => (1, 1, 0),
        Some(v) => match version(v) {
            Some(w) => w,
            None => return false,
        },
    };
    want <= (have.0, have.1, 0)
}

/// Mirror of `gridcraft_plugin::version::Version::parse`: returns `None` for anything the host
/// would reject (malformed input), so the two implementations agree.
fn version(v: &str) -> Option<(u32, u32, u32)> {
    let s = v.trim();
    if s.is_empty() || s.len() > 64 {
        return None;
    }
    let s = s.split_once('+').map_or(s, |(c, _)| c);
    let core = match s.split_once('-') {
        Some((c, pre)) if !pre.is_empty() => c,
        Some(_) => return None,
        None => s,
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut out = [0u32; 3];
    for (i, p) in parts.iter().enumerate() {
        if i >= 3 {
            break;
        }
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        out[i] = p.parse().ok()?;
    }
    Some((out[0], out[1], out[2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plugin host blocks Office add-ins that need more than this library reports: both read
    /// the same table.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_plugin_host_checks_the_same_requirement_sets() {
        let host: Vec<(String, (u64, u64))> = gridcraft_plugin::office::API_SETS.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        let here: Vec<(String, (u64, u64))> = SUPPORTED_SETS.iter().map(|(n, (a, b))| (n.to_string(), (u64::from(*a), u64::from(*b)))).collect();
        assert_eq!(host, here);
        assert_eq!(gridcraft_plugin::office::API_METHODS, SUPPORTED_METHODS);
    }

    fn range() -> Path {
        vec![prop("workbook"), method("getSelectedRange", vec![])]
    }

    #[test]
    fn loads_fill_the_objects_their_paths_name() {
        let mut c = Ctx::new();
        let r = range();
        assert!(c.get(&r, "values").is_none());
        c.load(&r, &["values".into(), "format/font/bold".into(), "address".into()]);
        let (actions, pending) = c.take();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0], json!({"op": "load", "path": r, "props": ["values", "address"]}));
        assert_eq!(actions[1]["path"][3], json!({"p": "font"}));
        assert!(!c.has_queued());
        c.apply(pending, &json!({"results": [{"values": [[1]], "address": "Sheet1!A1"}, {"bold": true}]})).unwrap();
        assert_eq!(c.get(&r, "values"), Some(&json!([[1]])));
        let font = child(&child(&r, prop("format")), prop("font"));
        assert_eq!(c.get(&font, "bold"), Some(&json!(true)));
    }

    #[test]
    fn sets_are_known_at_once_and_errors_carry_their_code() {
        let mut c = Ctx::new();
        let r = range();
        c.set(&r, "values", json!([[5]]));
        assert_eq!(c.get(&r, "values"), Some(&json!([[5]])));
        c.call(&r, "clear", vec![json!("Formats")]);
        let (actions, pending) = c.take();
        assert_eq!(actions[1]["method"], "clear");
        let e = c.apply(pending, &json!({"error": {"code": "ItemNotFound", "message": "no sheet", "action": 1}})).unwrap_err();
        assert_eq!((e.code.as_str(), e.action), ("ItemNotFound", Some(1)));
    }

    #[test]
    fn a_truncated_answer_is_an_error_not_a_half_filled_batch() {
        let mut c = Ctx::new();
        let r = range();
        c.set(&r, "values", json!([[1]]));
        c.load(&r, &["values".into()]);
        let (actions, pending) = c.take();
        assert_eq!(actions.len(), 2);
        let error = c.apply(pending, &json!({"results": [null]})).unwrap_err();
        assert_eq!(error.code, "GeneralException");
        assert!(error.message.contains("1 results for 2 actions"), "{}", error.message);
    }

    #[test]
    fn renaming_a_table_moves_its_cached_properties() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.load(&sales, &["name".into(), "values".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"name": "Sales", "values": [[1]]}]})).unwrap();
        c.set(&sales, "name", json!("Revenue"));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        assert_eq!(c.get(&revenue, "name"), Some(&json!("Revenue")));
        assert_eq!(c.get(&revenue, "values"), Some(&json!([[1]])), "properties loaded before the rename follow the table");
        assert!(c.get(&sales, "values").is_none(), "nothing stays under the old name");
        // The queued action still renames what the host knows, before any later action uses the new name.
        let (actions, _) = c.take();
        assert_eq!(actions[0]["path"], json!(sales));
    }

    #[test]
    fn a_failed_rename_restores_the_original_table_name() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.load(&sales, &["name".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"name": "Sales"}]})).unwrap();
        // The host refuses a duplicate name; nothing was renamed.
        c.set(&sales, "name", json!("Revenue"));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        assert_eq!(c.with_current_names(&sales), sales, "the original proxy still names Sales");
        assert_eq!(c.get(&sales, "name"), Some(&json!("Sales")), "properties loaded before the rename come back");
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        assert!(c.get(&revenue, "name").is_none(), "nothing stays under the rejected name");
        c.load(&sales, &["values".into()]);
        let (actions, _) = c.take();
        assert_eq!(actions[0]["path"], json!(sales), "later actions do not target the other table");
    }

    #[test]
    fn rejected_rename_chains_do_not_restore_an_intermediate_name() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        // Batch A renames Sales → Revenue, then batch B chains from that speculative name.
        c.set(&sales, "name", json!("Revenue"));
        let (_, a) = c.take();
        c.set(&revenue, "name", json!("Final"));
        let (_, b) = c.take();
        let rejection = json!({"error": {"code": "GeneralException", "message": "duplicate table name"}});
        c.apply(a, &rejection).unwrap_err();
        assert_eq!(c.with_current_names(&sales), sales, "A's rejection removes its mapping");
        c.apply(b, &rejection).unwrap_err();
        assert_eq!(c.with_current_names(&sales), sales, "B's rejection must not restore Revenue");
    }

    #[test]
    fn a_failed_rename_restores_a_preloaded_destination_cache() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        c.load(&revenue, &["name".into(), "values".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"name": "Revenue", "values": [[9]]}]})).unwrap();
        c.load(&sales, &["name".into(), "values".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"name": "Sales", "values": [[1]]}]})).unwrap();
        c.set(&sales, "name", json!("Revenue"));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        assert_eq!(c.get(&revenue, "name"), Some(&json!("Revenue")), "the destination table's cached properties are restored");
        assert_eq!(c.get(&revenue, "values"), Some(&json!([[9]])), "the destination values are not the moved table's");
        assert_eq!(c.get(&sales, "values"), Some(&json!([[1]])), "the rejected table keeps its own cache");
    }

    #[test]
    fn a_failed_rename_restores_a_setter_only_destination_property() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        c.load(&revenue, &["name".into()]);
        let (_, p) = c.take();
        c.apply(p, &json!({"results": [{"name": "Revenue"}]})).unwrap();
        c.set(&sales, "name", json!("Revenue"));
        let (_, p) = c.take();
        c.apply(p, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        assert_eq!(c.get(&revenue, "name"), Some(&json!("Revenue")), "the setter-only destination name is restored");
    }

    #[test]
    fn two_rejected_setters_do_not_leave_a_speculative_name() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let costs = child(&tables, method("getItem", vec![json!("Costs")]));
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.load(&costs, &["name".into()]);
        let (_, p) = c.take();
        c.apply(p, &json!({"results": [{"name": "Costs"}]})).unwrap();
        c.set(&costs, "name", json!("Revenue"));
        c.set(&sales, "name", json!("Revenue"));
        let (_, p) = c.take();
        c.apply(p, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        assert!(c.get(&revenue, "name").is_none(), "no speculative name remains after the rejected batch");
    }

    #[test]
    fn a_load_queued_through_a_rejected_rename_targets_the_original_table() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.set(&sales, "name", json!("Revenue"));
        let (_, pending) = c.take();
        c.load(&sales, &["name".into()]);
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        let (actions, _) = c.take();
        assert_eq!(
            actions[0]["path"],
            json!(child(&tables, method("getItem", vec![json!("Sales")]))),
            "the pending load stays on the host table after the rejection"
        );
    }

    #[test]
    fn an_unknown_batch_outcome_keeps_the_speculative_rename() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.set(&sales, "name", json!("Revenue"));
        let (_, pending) = c.take();
        c.apply_unknown(pending);
        assert_eq!(
            c.with_current_names(&sales),
            child(&tables, method("getItem", vec![json!("Revenue")])),
            "a timeout does not undo a rename the host may have committed"
        );
    }

    #[test]
    fn a_later_load_of_the_same_value_survives_a_failed_rename() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        c.load(&sales, &["values".into()]);
        let (_, p) = c.take();
        c.apply(p, &json!({"results": [{"values": [[1]]}]})).unwrap();
        c.load(&revenue, &["values".into()]);
        let (_, p) = c.take();
        c.apply(p, &json!({"results": [{"values": [[9]]}]})).unwrap();
        c.set(&sales, "name", json!("Revenue"));
        let (_, rename_batch) = c.take();
        // A destination load succeeds while the rename is in flight and writes the same value.
        c.load(&revenue, &["values".into()]);
        let (_, load_batch) = c.take();
        c.apply(load_batch, &json!({"results": [{"values": [[1]]}]})).unwrap();
        c.apply(rename_batch, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        assert_eq!(c.get(&revenue, "values"), Some(&json!([[1]])), "the later successful load is not overwritten by the rollback");
    }

    #[test]
    fn a_failed_batch_does_not_restore_its_own_assignment() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.load(&sales, &["name".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"name": "Sales"}]})).unwrap();
        c.set(&sales, "name", json!("Revenue"));
        c.set(&sales, "name", json!("Taken"));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        assert!(c.get(&revenue, "name").is_none(), "the failed batch's Revenue assignment is not recreated");
        assert_eq!(c.get(&sales, "name"), Some(&json!("Sales")), "the confirmed original name comes back");
    }

    #[test]
    fn a_later_same_proxy_rename_is_rebased_after_an_earlier_rejection() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        c.set(&sales, "name", json!("Revenue"));
        let (_, a) = c.take();
        // The same proxy queues another rename while the first sync is in flight.
        c.set(&sales, "name", json!("Costs"));
        c.apply(a, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        assert_eq!(
            c.with_current_names(&sales),
            child(&tables, method("getItem", vec![json!("Costs")])),
            "the second rename follows the rejected name back to Sales"
        );
        let (actions, b) = c.take();
        assert_eq!(actions[0]["path"], json!(child(&tables, method("getItem", vec![json!("Sales")]))), "the queued action targets the host's name");
        c.apply(b, &json!({"results": [null]})).unwrap();
        assert_eq!(c.with_current_names(&sales), child(&tables, method("getItem", vec![json!("Costs")])));
    }

    #[test]
    fn a_later_rename_survives_an_earlier_rejection() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        let revenue = child(&tables, method("getItem", vec![json!("Revenue")]));
        c.set(&sales, "name", json!("Revenue"));
        let (_, a) = c.take();
        c.set(&revenue, "name", json!("Final"));
        let (_, b) = c.take();
        c.apply(a, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        c.apply(b, &json!({"results": [null]})).unwrap();
        assert_eq!(c.with_current_names(&sales), sales, "the failed rename stays undone");
        assert_eq!(c.with_current_names(&revenue), child(&tables, method("getItem", vec![json!("Final")])), "the successful chain stays");
    }

    #[test]
    fn settled_renames_do_not_accumulate_in_the_replay_log() {
        let mut c = Ctx::new();
        let tables = vec![prop("workbook"), prop("tables")];
        let sales = child(&tables, method("getItem", vec![json!("Sales")]));
        for i in 0..2_000 {
            c.set(&sales, "name", json!(format!("Name{i}")));
            let (_, pending) = c.take();
            c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
        }
        assert!(c.rename_log.is_empty(), "a settled rename must not be replayed on every later one");
        assert!(c.rename_baseline.is_empty(), "rejected renames leave no mapping");
        assert!(c.outstanding_renames.is_empty());
        assert_eq!(c.with_current_names(&sales), sales);
    }

    #[test]
    fn a_failed_sync_keeps_a_newer_queued_write() {
        let mut c = Ctx::new();
        let r = range();
        c.set(&r, "values", json!([[1]]));
        let (_, pending) = c.take();
        // Queued while the sync was in flight, so it is not part of the batch that failed.
        c.set(&r, "values", json!([[2]]));
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "the host failed"}})).unwrap_err();
        assert_eq!(c.get(&r, "values"), Some(&json!([[2]])), "the newer write is still known");
    }

    #[test]
    fn a_later_batch_without_sets_can_reload_after_an_earlier_write() {
        let mut c = Ctx::new();
        let r = range();
        c.set(&r, "values", json!([[1]]));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [null]})).unwrap();
        // A new batch has no sets: clearing the range cannot make an earlier write newer.
        c.call(&r, "clear", vec![json!("Contents")]);
        c.load(&r, &["values".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [null, {"values": [[9]]}]})).unwrap();
        assert_eq!(c.get(&r, "values"), Some(&json!([[9]])), "the host's values are current");
    }

    #[test]
    fn a_successful_reload_restores_a_property_after_a_failed_write() {
        let mut c = Ctx::new();
        let r = range();
        c.set(&r, "values", json!([[1]]));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "the host failed"}})).unwrap_err();
        assert_eq!(c.get(&r, "values"), None, "the failed write took the speculative value back");
        c.load(&r, &["values".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"values": [[3]]}]})).unwrap();
        assert_eq!(c.get(&r, "values"), Some(&json!([[3]])), "a later load is not blocked by the failed write");
    }

    #[test]
    fn an_inflight_load_still_yields_to_a_newer_queued_write() {
        let mut c = Ctx::new();
        let r = range();
        c.load(&r, &["values".into()]);
        let (_, pending) = c.take();
        c.set(&r, "values", json!([[2]]));
        c.apply(pending, &json!({"results": [{"values": [[1]]}]})).unwrap();
        assert_eq!(c.get(&r, "values"), Some(&json!([[2]])), "the older load must not undo a newer write");
    }

    #[test]
    fn a_load_before_a_set_in_one_batch_does_not_overwrite_it() {
        let mut c = Ctx::new();
        let r = range();
        c.load(&r, &["values".into()]);
        c.set(&r, "values", json!([[2]]));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"values": [[1]]}, null]})).unwrap();
        assert_eq!(c.get(&r, "values"), Some(&json!([[2]])), "the load answered before the assignment in the batch");
    }

    #[test]
    fn collection_items_become_objects() {
        let mut c = Ctx::new();
        let ws = vec![prop("workbook"), prop("worksheets")];
        c.load(&ws, &["items/name".into(), "items/position".into()]);
        assert_eq!(c.take().0, vec![json!({"op": "load", "path": ws, "props": ["items"]})]);
        c.load(&ws, &["items".into()]);
        let (_, pending) = c.take();
        c.apply(pending, &json!({"results": [{"items": [{"name": "Data", "position": 0}]}]})).unwrap();
        assert_eq!(c.get(&child(&ws, method("getItem", vec![json!("Data")])), "position"), Some(&json!(0)));
    }

    #[test]
    fn load_arguments_and_requirement_sets() {
        assert_eq!(load_props(&json!("values, address")), ["values", "address"]);
        assert_eq!(load_props(&json!(["text"])), ["text"]);
        assert_eq!(load_props(&json!({"select": "a,b"})), ["a", "b"]);
        assert_eq!(load_props(&json!({"values": true, "text": false})), ["values"]);
        assert!(is_set_supported("ExcelApi", Some("1.4")) && is_set_supported("excelapi", Some("1.1")) && is_set_supported("ExcelApi", None));
        assert!(!is_set_supported("ExcelApi", Some("1.5")) && !is_set_supported("ExcelApi", Some("1.10")));
        assert!(!is_set_supported("WordApi", Some("1.1")));
        assert!(is_set_supported("AddinCommands", Some("1.1")) && !is_set_supported("AddinCommands", Some("1.3")));
        assert!(is_set_supported("DocumentEvents", None) && !is_set_supported("DialogApi", Some("1.1")));
        assert!(!is_set_supported("ExcelApi", Some("1.4.0.1")) && !is_set_supported("ExcelApi", Some("1.4-")));
    }

    #[test]
    fn malformed_load_results_do_not_silently_pass() {
        let mut c = Ctx::new();
        let r = range();
        c.load(&r, &["values".into()]);
        let (_, pending) = c.take();
        let e = c.apply(pending, &json!({"results": [null]})).unwrap_err();
        assert!(e.message.contains("load 0 has no result object"), "{}", e.message);
    }
}

#[test]
fn a_cached_table_stays_readable_after_an_unrelated_rename() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    let sales = c.freeze_get_item(&tables, json!("Sales"));
    let path = c.with_current_names(&sales);
    assert!(!path.iter().any(|s| s.get("epoch").is_some()), "the epoch never reaches the host path or cache key");
    c.load(&path, &["name".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sales"}]})).unwrap();
    assert_eq!(c.get(&path, "name"), Some(&json!("Sales")));
    // Renaming another table leaves a rename in the log; the Sales proxy must keep its key.
    let other = c.freeze_get_item(&tables, json!("Costs"));
    let other_path = c.with_current_names(&other);
    c.set(&other_path, "name", json!("Expenses"));
    assert!(!c.rename_log.is_empty() && c.rename_history.is_empty(), "a live rename log must not move the cache key");
    let after = c.with_current_names(&sales);
    assert_eq!(after, path);
    assert_eq!(c.get(&after, "name"), Some(&json!("Sales")), "cached Sales properties survive an unrelated rename");
}

#[test]
fn an_unsent_rename_is_not_folded_into_the_baseline() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    let sales = child(&tables, method("getItem", vec![json!("Sales")]));
    c.set(&sales, "name", json!("Revenue"));
    let (_, a) = c.take();
    // Queue the chained rename but do not send it yet.
    c.set(&child(&tables, method("getItem", vec![json!("Revenue")])), "name", json!("Final"));
    c.apply(a, &json!({"results": [null]})).unwrap();
    assert!(c.rename_history.iter().any(|o| o.from == "Sales"), "the settled rename moved into history");
    assert!(c.rename_log.iter().any(|o| o.from == "Revenue"), "the unsent rename stays undoable");
    let (_, b) = c.take();
    c.apply(b, &json!({"error": {"code": "GeneralException", "message": "duplicate table name"}})).unwrap_err();
    assert_eq!(
        c.with_current_names(&sales),
        child(&tables, method("getItem", vec![json!("Revenue")])),
        "the rejected chain leaves the settled rename only"
    );
}

#[test]
fn a_fresh_table_lookup_does_not_follow_an_old_proxys_rename() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    let old_proxy = c.freeze_get_item(&tables, json!("Sales"));
    c.set(&old_proxy, "name", json!("Revenue"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    let fresh = c.freeze_get_item(&tables, json!("Sales"));
    assert_eq!(c.with_current_names(&old_proxy), child(&tables, method("getItem", vec![json!("Revenue")])));
    assert_eq!(c.with_current_names(&fresh), child(&tables, method("getItem", vec![json!("Sales")])));
}

#[test]
fn a_fresh_table_lookup_loads_under_its_own_name_after_a_rename() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    let old_proxy = c.freeze_get_item(&tables, json!("Sales"));
    c.set(&old_proxy, "name", json!("Revenue"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    // A new table named Sales exists now: its lookup excludes the settled rename.
    let fresh = c.freeze_get_item(&tables, json!("Sales"));
    c.load(&fresh, &["name".into()]);
    let (actions, pending) = c.take();
    assert_eq!(actions[0]["path"], json!(child(&tables, method("getItem", vec![json!("Sales")]))), "the wire request names the fresh table");
    c.apply(pending, &json!({"results": [{"name": "Sales"}]})).unwrap();
    let fresh_path = c.with_current_names(&fresh);
    let old_path = c.with_current_names(&old_proxy);
    assert_eq!(c.get(&fresh_path, "name"), Some(&json!("Sales")), "the reply lands under the fresh proxy's key");
    assert_eq!(c.get(&old_path, "name"), Some(&json!("Revenue")), "the old proxy still reads the renamed table");
}

#[test]
fn a_worksheet_rename_moves_its_cached_range_values() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let sheet = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    let range = child(&sheet, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[1]]));
    c.set(&sheet, "name", json!("Archive"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null, null]})).unwrap();
    let renamed = child(&sheets, method("getItem", vec![json!("Archive")]));
    let renamed_range = child(&renamed, method("getRange", vec![json!("A1")]));
    assert_eq!(c.get(&renamed_range, "values"), Some(&json!([[1]])), "the range cache follows the worksheet rename");
    assert_eq!(c.get(&renamed, "name"), Some(&json!("Archive")), "the assigned name is under the new worksheet");
}

#[test]
fn a_rejected_worksheet_rename_restores_its_cache() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let sheet = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    let range = child(&sheet, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[9]]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    c.set(&range, "values", json!([[1]]));
    c.set(&sheet, "name", json!("Archive"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate sheet name"}})).unwrap_err();
    assert_ne!(c.get(&range, "values"), Some(&json!([[1]])), "the rejected assignment is not readable");
    let archived = child(&sheets, method("getItem", vec![json!("Archive")]));
    assert!(c.get(&archived, "values").is_none(), "nothing stays under the rejected name");
    let renamed = child(&sheets, method("getItem", vec![json!("Archive")]));
    assert!(c.get(&renamed, "values").is_none(), "nothing stays under the rejected name");
}

#[test]
fn an_engine_resolved_rename_reaches_unnamed_worksheet_proxies() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let active = child(&sheets, method("getActiveWorksheet", vec![]));
    let plain = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [], "renames": [{"old": "Sheet1", "new": "Archive", "active": true}]})).unwrap();
    assert_eq!(c.with_current_names(&active), child(&sheets, method("getItem", vec![json!("Archive")])));
    assert_eq!(c.with_current_names(&plain), child(&sheets, method("getItem", vec![json!("Archive")])));
}

#[test]
fn each_active_proxy_keeps_its_own_worksheet_after_later_renames() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let first = child(&sheets, method("getActiveWorksheet", vec![]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [], "renames": [{"old": "Sheet1", "new": "Archive", "active": true}]})).unwrap();
    let mut step = method("getActiveWorksheet", vec![]);
    step["epoch"] = json!(c.rename_epoch());
    let second = child(&sheets, step);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [], "renames": [{"old": "Budget", "new": "Forecast", "active": true}]})).unwrap();
    assert_eq!(c.with_current_names(&first), child(&sheets, method("getItem", vec![json!("Archive")])));
    assert_eq!(c.with_current_names(&second), child(&sheets, method("getItem", vec![json!("Forecast")])));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [], "renames": [{"old": "Archive", "new": "Final", "active": true}]})).unwrap();
    assert_eq!(c.with_current_names(&first), child(&sheets, method("getItem", vec![json!("Final")])));
    assert_eq!(c.with_current_names(&second), child(&sheets, method("getItem", vec![json!("Forecast")])));
}

#[test]
fn active_worksheet_proxies_keep_their_own_identity_across_another_sheets_rename() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut first_step = method("getActiveWorksheet", vec![]);
    first_step["epoch"] = json!(c.rename_epoch());
    first_step["proxy"] = json!(c.allocate_sheet_proxy());
    let first = child(&sheets, first_step);
    c.load(&first, &["name".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}]})).unwrap();
    // Another active proxy created in the same rename epoch (Sheet2 is active now).
    let mut second_step = method("getActiveWorksheet", vec![]);
    second_step["epoch"] = json!(c.rename_epoch());
    second_step["proxy"] = json!(c.allocate_sheet_proxy());
    let second = child(&sheets, second_step);
    c.set(&second, "name", json!("Budget"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null], "renames": [{"old": "Sheet2", "new": "Budget", "active": true}], "active": ["Sheet2"]})).unwrap();
    assert_eq!(
        c.with_current_names(&first),
        child(&sheets, method("getItem", vec![json!("Sheet1")])),
        "the first proxy must not follow an unrelated sheet's rename"
    );
    assert_eq!(
        c.with_current_names(&second),
        child(&sheets, method("getItem", vec![json!("Budget")])),
        "the proxy that renamed Sheet2 follows it to Budget"
    );
    let range = child(&first, method("getRange", vec![json!("A1")]));
    assert_eq!(
        c.with_current_names(&range),
        child(&child(&sheets, method("getItem", vec![json!("Sheet1")])), method("getRange", vec![json!("A1")])),
        "later operations through the first proxy still target Sheet1"
    );
}

#[test]
fn mixed_worksheet_and_table_moves_roll_back_in_reverse_order() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let sheet = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    let tables = child(&sheet, prop("tables"));
    let sales = child(&tables, method("getItem", vec![json!("Sales")]));
    let range = child(&sales, method("getRange", vec![]));
    c.set(&range, "values", json!([[1]]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    c.set(&sheet, "name", json!("Archive"));
    c.set(&sales, "name", json!("Revenue"));
    c.call(&range, "clear", vec![json!("Formats")]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "fail", "action": 2}})).unwrap_err();
    assert_eq!(c.get(&range, "values"), Some(&json!([[1]])), "both moves reverse back to the original key");
}

#[test]
fn fresh_sheet_table_lookup_does_not_replay_earlier_sheet_renames() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [], "renames": [{"old": "B", "new": "C"}, {"old": "A", "new": "B"}]})).unwrap();
    let epoch = c.rename_epoch();
    let mut step = method("getItem", vec![json!("B")]);
    step["epoch"] = json!(epoch);
    let fresh_b = child(&sheets, step);
    let tables = child(&fresh_b, prop("tables"));
    c.load(&tables, &["items".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"items": [{"name": "Sales"}]}]})).unwrap();
    let original = child(&sheets, method("getItem", vec![json!("B")]));
    let expected = child(&child(&original, prop("tables")), method("getItem", vec![json!("Sales")]));
    assert_eq!(c.get(&expected, "name"), Some(&json!("Sales")), "the fresh B parent is not replayed to C");
}

#[test]
fn rejected_table_rename_records_are_discarded() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    let sales = child(&tables, method("getItem", vec![json!("Sales")]));
    for i in 0..50 {
        c.set(&sales, "name", json!(format!("R{i}")));
        let (_, pending) = c.take();
        c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "no"}})).unwrap_err();
    }
    assert!(c.rename_history.is_empty(), "rejected renames do not accumulate in history");
    assert!(c.settled_renames.is_empty(), "settled ids are released when folded");
}

#[test]
fn collection_items_keep_the_load_epoch_for_later_renames() {
    let mut c = Ctx::new();
    let tables = vec![prop("workbook"), prop("tables")];
    c.load(&tables, &["items".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"items": [{"name": "Sales"}]}]})).unwrap();
    let epoch = c.collection_epoch(&tables);
    let member = c.freeze_get_item_at(&tables, json!("Sales"), epoch);
    let sales = child(&tables, method("getItem", vec![json!("Sales")]));
    c.set(&sales, "name", json!("Revenue"));
    assert_eq!(c.with_current_names(&member), child(&tables, method("getItem", vec![json!("Revenue")])));
}

#[test]
fn binding_an_active_proxy_moves_only_its_own_cached_values() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // Sheet2!A1.values through a named proxy: [[9]].
    let sheet2 = child(&sheets, method("getItem", vec![json!("Sheet2")]));
    let range2 = child(&sheet2, method("getRange", vec![json!("A1")]));
    c.set(&range2, "values", json!([[9]]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    // Sheet1 is active: its active proxy loads A1.values as [[1]] without loading its name.
    let mut p1_step = method("getActiveWorksheet", vec![]);
    p1_step["epoch"] = json!(c.rename_epoch());
    p1_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p1 = child(&sheets, p1_step);
    let range1 = child(&p1, method("getRange", vec![json!("A1")]));
    // The first operation through the proxy also asks for the worksheet's name, pinning it.
    c.load(&range1, &["values".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}, {"values": [[1]]}]})).unwrap();
    assert_eq!(c.get(&c.with_current_names(&range1), "values"), Some(&json!([[1]])));
    assert_eq!(
        c.with_current_names(&range1),
        child(&child(&sheets, method("getItem", vec![json!("Sheet1")])), method("getRange", vec![json!("A1")])),
        "the proxy is pinned to the worksheet its first operation resolved to"
    );
    // Sheet2 is active now; a new active proxy loads only its name.
    let mut p2_step = method("getActiveWorksheet", vec![]);
    p2_step["epoch"] = json!(c.rename_epoch());
    p2_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p2 = child(&sheets, p2_step);
    c.load(&p2, &["name".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sheet2"}]})).unwrap();
    assert_eq!(
        c.get(&c.with_current_names(&range2), "values"),
        Some(&json!([[9]])),
        "binding the new active proxy must not overwrite Sheet2's confirmed range"
    );
    assert_eq!(c.get(&c.with_current_names(&range1), "values"), Some(&json!([[1]])), "the old active proxy keeps its own value");
}

#[test]
fn a_bound_active_proxy_does_not_replay_worksheet_renames_twice() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut p_step = method("getActiveWorksheet", vec![]);
    p_step["epoch"] = json!(c.rename_epoch());
    p_step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, p_step);
    c.load(&active, &["name".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "A"}]})).unwrap();
    // Through named proxies, B becomes C and A becomes B.
    let b = child(&sheets, method("getItem", vec![json!("B")]));
    let a = child(&sheets, method("getItem", vec![json!("A")]));
    c.set(&b, "name", json!("C"));
    c.set(&a, "name", json!("B"));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({"results": [null, null], "renames": [{"old": "B", "new": "C", "active": false}, {"old": "A", "new": "B", "active": false}]}),
    )
    .unwrap();
    assert_eq!(
        c.with_current_names(&active),
        child(&sheets, method("getItem", vec![json!("B")])),
        "the bound active proxy follows its own worksheet A to B, not B's rename to C"
    );
}

#[test]
fn active_worksheet_renames_keep_their_queue_time_epoch_boundary() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // With A active and B present: queue active A -> C, then B -> A, then getItem("A") (epoch
    // after B -> A) renamed to B.
    let active = child(&sheets, method("getActiveWorksheet", vec![]));
    c.set(&active, "name", json!("C"));
    let b = child(&sheets, method("getItem", vec![json!("B")]));
    c.set(&b, "name", json!("A"));
    let epoch = c.rename_epoch();
    let mut a_step = method("getItem", vec![json!("A")]);
    a_step["epoch"] = json!(epoch);
    let a = child(&sheets, a_step);
    c.set(&a, "name", json!("B"));
    let (_, pending) = c.take();
    // The host executes the batch in order: active A -> C, B -> A, A -> B.
    c.apply(
        pending,
        &json!({
            "results": [null, null, null],
            "renames": [
                {"old": "A", "new": "C", "active": true},
                {"old": "B", "new": "A", "active": false},
                {"old": "A", "new": "B", "active": false}
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        c.with_current_names(&a),
        child(&sheets, method("getItem", vec![json!("B")])),
        "the fresh proxy at its queue-time epoch resolves to the sheet originally named B"
    );
    let mut old_step = method("getActiveWorksheet", vec![]);
    old_step["epoch"] = json!(0);
    old_step["proxy"] = json!(c.allocate_sheet_proxy());
    let old = child(&sheets, old_step);
    assert_eq!(
        c.with_current_names(&old),
        child(&sheets, method("getItem", vec![json!("C")])),
        "an active proxy from before the active rename follows it to C"
    );
}

#[test]
fn wire_paths_strip_active_proxy_metadata() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut step = method("getActiveWorksheet", vec![]);
    step["epoch"] = json!(c.rename_epoch());
    step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, step);
    let range = child(&active, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[1]]));
    let (queue, _) = c.take();
    let wire = serde_json::to_string(&queue).unwrap();
    assert!(!wire.contains("\"proxy\""), "proxy ownership is library-only: {wire}");
    assert!(!wire.contains("\"epoch\""), "rename epochs are library-only: {wire}");
    assert!(wire.contains("getActiveWorksheet"), "the host still resolves the active worksheet: {wire}");
}

#[test]
fn a_load_through_an_unresolved_active_proxy_survives_same_sheet_rename() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut p1_step = method("getActiveWorksheet", vec![]);
    p1_step["epoch"] = json!(c.rename_epoch());
    p1_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p1 = child(&sheets, p1_step);
    let range1 = child(&p1, method("getRange", vec![json!("A1")]));
    c.load(&range1, &["values".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}, {"values": [[1]]}]})).unwrap();
    // Another active proxy renames the same active worksheet; p2's own name load (queued with
    // its rename) returns the name before the rename, and the host's rename pins p2.
    let mut p2_step = method("getActiveWorksheet", vec![]);
    p2_step["epoch"] = json!(c.rename_epoch());
    p2_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p2 = child(&sheets, p2_step);
    c.set(&p2, "name", json!("Archive"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null], "renames": [{"old": "Sheet1", "new": "Archive", "active": true}], "active": ["Sheet1"]})).unwrap();
    assert_eq!(
        c.get(&c.with_current_names(&range1), "values"),
        Some(&json!([[1]])),
        "the load through the unresolved proxy stays readable after the same sheet's rename"
    );
}

#[test]
fn each_host_rename_consumes_a_distinct_pending_operation() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // A named A proxy from before the batch must replay the whole host chain to B.
    let mut a_step = method("getItem", vec![json!("A")]);
    a_step["epoch"] = json!(c.rename_epoch());
    let named_a = child(&sheets, a_step);
    // Active A -> B (id 0), named B -> A (id 1), active A -> B (id 2): duplicate A -> B
    // entries in the reply must consume distinct pending ids.
    let active = child(&sheets, method("getActiveWorksheet", vec![]));
    c.set(&active, "name", json!("B"));
    let b = child(&sheets, method("getItem", vec![json!("B")]));
    c.set(&b, "name", json!("A"));
    c.set(&active, "name", json!("B"));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({
            "results": [null, null, null],
            "renames": [
                {"old": "A", "new": "B", "active": true},
                {"old": "B", "new": "A", "active": false},
                {"old": "A", "new": "B", "active": true}
            ]
        }),
    )
    .unwrap();
    assert_eq!(c.sheet_renames.len(), 3, "every host rename recorded its own operation");
    assert_eq!(
        c.with_current_names(&named_a),
        child(&sheets, method("getItem", vec![json!("B")])),
        "the pre-batch named proxy replays A -> B -> A -> B to the host's final name"
    );
}

#[test]
fn active_replies_claim_their_own_pending_rename_before_named_pairs() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let active = child(&sheets, method("getActiveWorksheet", vec![]));
    c.set(&active, "name", json!("B"));
    let mut epoch1_step = method("getItem", vec![json!("A")]);
    epoch1_step["epoch"] = json!(c.rename_epoch());
    let epoch1 = child(&sheets, epoch1_step);
    let b = child(&sheets, method("getItem", vec![json!("B")]));
    c.set(&b, "name", json!("A"));
    c.set(&epoch1, "name", json!("B"));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({
            "results": [null, null, null],
            "renames": [
                {"old": "A", "new": "B", "active": true},
                {"old": "B", "new": "A", "active": false},
                {"old": "A", "new": "B", "active": false}
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        c.sheet_renames,
        vec![("A".to_string(), "B".to_string(), 0), ("B".to_string(), "A".to_string(), 1), ("A".to_string(), "B".to_string(), 2)],
        "host renames keep their queue-time ids in host order"
    );
    assert_eq!(
        c.with_current_names(&epoch1),
        child(&sheets, method("getItem", vec![json!("B")])),
        "the epoch-1 proxy follows the later A -> B rename and targets the host's B"
    );
}

#[test]
fn cache_movement_respects_the_proxy_rename_epoch() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let active1 = child(&sheets, method("getActiveWorksheet", vec![]));
    c.set(&active1, "name", json!("Archive"));
    // A proxy created after that rename was queued has epoch 1 and ignores rename id 0.
    let mut p2_step = method("getActiveWorksheet", vec![]);
    p2_step["epoch"] = json!(c.rename_epoch());
    p2_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p2 = child(&sheets, p2_step);
    let range2 = child(&p2, method("getRange", vec![json!("A1")]));
    c.set(&range2, "values", json!([[1]]));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({
            "results": [null, null],
            "renames": [{"old": "Sheet1", "new": "Archive", "active": true}],
            "active": ["Sheet1", "Archive"]
        }),
    )
    .unwrap();
    assert_eq!(
        c.get(&c.with_current_names(&range2), "values"),
        Some(&json!([[1]])),
        "a proxy created after the rename keeps its per-proxy cached values on the active path"
    );
}

#[test]
fn a_range_only_op_pins_an_active_proxy_to_the_worksheet_it_first_resolved_to() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // With Sheet1 active, retain P1 from getActiveWorksheet() and load only a range's values.
    let mut p1_step = method("getActiveWorksheet", vec![]);
    p1_step["epoch"] = json!(c.rename_epoch());
    p1_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p1 = child(&sheets, p1_step);
    let range1 = child(&p1, method("getRange", vec![json!("A1")]));
    c.load(&range1, &["values".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}, {"values": [[1]]}]})).unwrap();
    // Another active proxy (on Sheet2, now active) renames its own worksheet to Archive.
    let mut p2_step = method("getActiveWorksheet", vec![]);
    p2_step["epoch"] = json!(c.rename_epoch());
    p2_step["proxy"] = json!(c.allocate_sheet_proxy());
    let p2 = child(&sheets, p2_step);
    c.set(&p2, "name", json!("Archive"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null], "renames": [{"old": "Sheet2", "new": "Archive", "active": true}], "active": ["Sheet2"]})).unwrap();
    // Assigning through P1's retained range still targets Sheet1, not the active Archive.
    c.set(&range1, "values", json!([[7]]));
    let (queue, _) = c.take();
    let wire = serde_json::to_string(&queue).unwrap();
    assert!(!wire.contains("getActiveWorksheet"), "the pinned proxy no longer resolves the active worksheet: {wire}");
    assert!(wire.contains("getItem") && wire.to_ascii_lowercase().contains("sheet1"), "the assignment names Sheet1: {wire}");
}

#[test]
fn an_active_proxy_write_binds_from_the_hosts_active_answer_without_a_name_load() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut step = method("getActiveWorksheet", vec![]);
    step["epoch"] = json!(c.rename_epoch());
    step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, step);
    let range = child(&active, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[1]]));
    let (queue, pending) = c.take();
    assert_eq!(queue.len(), 1, "a write through an active proxy queues no worksheet name load: {queue:?}");
    assert!(!serde_json::to_string(&queue).unwrap().contains("\"op\":\"load\""), "no load is queued: {queue:?}");
    c.apply(pending, &json!({"results": [null], "active": ["Sheet1"]})).unwrap();
    assert_eq!(c.get(&c.with_current_names(&range), "values"), Some(&json!([[1]])));
    assert_eq!(
        c.with_current_names(&range),
        child(&child(&sheets, method("getItem", vec![json!("Sheet1")])), method("getRange", vec![json!("A1")])),
        "the proxy is bound to the worksheet the host resolved"
    );
}

#[test]
fn binding_an_active_proxy_keeps_a_newer_named_assignments_value() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut step = method("getActiveWorksheet", vec![]);
    step["epoch"] = json!(c.rename_epoch());
    step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, step);
    let active_range = child(&active, method("getRange", vec![json!("A1")]));
    let sheet1 = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    let named_range = child(&sheet1, method("getRange", vec![json!("A1")]));
    c.set(&active_range, "values", json!([[1]]));
    c.set(&named_range, "values", json!([[2]]));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null, null], "active": ["Sheet1", null]})).unwrap();
    assert_eq!(c.get(&named_range, "values"), Some(&json!([[2]])), "the newer named assignment wins the cache merge");
    assert_eq!(c.get(&c.with_current_names(&active_range), "values"), Some(&json!([[2]])), "the active proxy reads the newer named value");
}

#[test]
fn a_name_load_uses_its_queue_time_rename_epoch() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // A retained active proxy created before B -> C and A -> B.
    let mut p_step = method("getActiveWorksheet", vec![]);
    p_step["epoch"] = json!(c.rename_epoch());
    p_step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, p_step);
    let b = child(&sheets, method("getItem", vec![json!("B")]));
    let a = child(&sheets, method("getItem", vec![json!("A")]));
    c.set(&b, "name", json!("C"));
    c.set(&a, "name", json!("B"));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({"results": [null, null], "renames": [{"old": "B", "new": "C", "active": false}, {"old": "A", "new": "B", "active": false}]}),
    )
    .unwrap();
    // The proxy loads its name: the host answers the current name, B.
    c.load(&active, &["name".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"name": "B"}]})).unwrap();
    let range = child(&active, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[1]]));
    let (queue, _) = c.take();
    let wire = serde_json::to_string(&queue).unwrap();
    assert!(wire.contains("\"B\""), "later writes target B, not C: {wire}");
    assert_eq!(
        c.with_current_names(&range),
        child(&child(&sheets, method("getItem", vec![json!("B")])), method("getRange", vec![json!("A1")])),
        "completed renames before the load are not replayed"
    );
}

#[test]
fn a_refused_rename_leaves_the_active_proxy_on_the_worksheet_it_was_observed_on() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut p_step = method("getActiveWorksheet", vec![]);
    p_step["epoch"] = json!(c.rename_epoch());
    p_step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, p_step);
    // Sheet2 already has its own range values cached.
    let sheet2 = child(&sheets, method("getItem", vec![json!("Sheet2")]));
    let range2 = child(&sheet2, method("getRange", vec![json!("A1")]));
    c.load(&range2, &["values".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"values": [[9]]}]})).unwrap();
    // The proxy loads its range; the answer is still on its way.
    let range = child(&active, method("getRange", vec![json!("A1")]));
    c.load(&range, &["values".into()]);
    let (_, pending) = c.take();
    // Before the answer arrives, the worksheet is renamed to a name that is already taken.
    let sheet1 = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    c.set(&sheet1, "name", json!("Sheet2"));
    // The answer reports the worksheet the proxy resolved to, with the range's loaded values.
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}, {"values": [[1]]}], "active": ["Sheet1", "Sheet1"]})).unwrap();
    // The host refuses the duplicate name: nothing was renamed.
    let (_, pending) = c.take();
    c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate worksheet name"}})).unwrap_err();
    // The delayed load returns to the observed worksheet, and Sheet2 keeps its own values.
    assert_eq!(
        c.get(&c.with_current_names(&range), "values"),
        Some(&json!([[1]])),
        "the delayed range load is restored to the worksheet it was observed on"
    );
    assert_eq!(c.get(&range2, "values"), Some(&json!([[9]])), "Sheet2's independently loaded range keeps its own values");
    // The proxy still identifies the worksheet it was observed on.
    c.set(&range, "values", json!([[1]]));
    let (queue, _) = c.take();
    let wire = serde_json::to_string(&queue).unwrap();
    assert!(wire.contains("\"Sheet1\""), "the write targets the observed worksheet: {wire}");
    assert!(!wire.contains("\"Sheet2\""), "the refused rename must not move the proxy: {wire}");
}

#[test]
fn a_refused_rename_restores_a_delayed_collection_epoch() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    // Sheet2 already has tables items cached with its own collection epoch (0).
    let sheet2 = child(&sheets, method("getItem", vec![json!("Sheet2")]));
    let sheet2_tables = child(&sheet2, prop("tables"));
    c.load(&sheet2_tables, &["items".into()]);
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [{"items": [{"name": "Other"}]}]})).unwrap();
    // Advance the rename epoch with an accepted table rename on Sheet2.
    let other = child(&sheet2_tables, method("getItem", vec![json!("Other")]));
    c.set(&other, "name", json!("Other2"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    let destination_epoch = c.collection_epoch(&sheet2_tables);
    // An active proxy on Sheet1 loads its tables items at epoch 1; the answer is in flight.
    let mut p_step = method("getActiveWorksheet", vec![]);
    p_step["epoch"] = json!(c.rename_epoch());
    p_step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, p_step);
    let tables = child(&active, prop("tables"));
    c.load(&tables, &["items".into()]);
    let (_, pending) = c.take();
    let source_epoch = c.rename_epoch();
    // Before the answer arrives, the worksheet is renamed to a name that is already taken.
    let sheet1 = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    c.set(&sheet1, "name", json!("Sheet2"));
    // The load reply reports Sheet1 and its items; its values and epoch move speculatively.
    c.apply(pending, &json!({"results": [{"name": "Sheet1"}, {"items": [{"name": "Sales"}]}], "active": ["Sheet1", "Sheet1"]})).unwrap();
    // The host refuses the duplicate name: the collection and its epoch return to Sheet1.
    let (_, pending) = c.take();
    c.apply(pending, &json!({"error": {"code": "GeneralException", "message": "duplicate worksheet name"}})).unwrap_err();
    assert_eq!(c.collection_epoch(&tables), source_epoch, "the delayed collection's captured epoch is restored to the source");
    assert_eq!(c.collection_epoch(&sheet2_tables), destination_epoch, "Sheet2's own collection epoch is preserved");
    // Refreshing the epoch with a successful table rename still lets the restored member follow it.
    let restored_tables = c.with_current_names(&tables);
    let sales = child(&restored_tables, method("getItem", vec![json!("Sales")]));
    c.set(&sales, "name", json!("Revenue"));
    let (_, pending) = c.take();
    c.apply(pending, &json!({"results": [null]})).unwrap();
    let epoch = c.collection_epoch(&tables);
    let member = c.freeze_get_item_at(&restored_tables, json!("Sales"), epoch);
    assert_eq!(
        c.with_current_names(&member),
        child(&restored_tables, method("getItem", vec![json!("Revenue")])),
        "the restored snapshot epoch follows Sales to Revenue"
    );
    assert_eq!(c.get(&c.with_current_names(&member), "name"), Some(&json!("Revenue")), "the member reads the renamed table");
}

#[test]
fn binding_moves_an_active_assignments_cache_to_the_worksheets_final_name() {
    let mut c = Ctx::new();
    let sheets = vec![prop("workbook"), prop("worksheets")];
    let mut p_step = method("getActiveWorksheet", vec![]);
    p_step["epoch"] = json!(c.rename_epoch());
    p_step["proxy"] = json!(c.allocate_sheet_proxy());
    let active = child(&sheets, p_step);
    let range = child(&active, method("getRange", vec![json!("A1")]));
    c.set(&range, "values", json!([[1]]));
    let sheet1 = child(&sheets, method("getItem", vec![json!("Sheet1")]));
    c.set(&sheet1, "name", json!("Archive"));
    let (_, pending) = c.take();
    c.apply(
        pending,
        &json!({
            "results": [null, null],
            "renames": [{"old": "Sheet1", "new": "Archive", "active": false}],
            "active": ["Sheet1", null]
        }),
    )
    .unwrap();
    assert_eq!(
        c.get(&c.with_current_names(&range), "values"),
        Some(&json!([[1]])),
        "the assigned value is readable through the retained proxy under its final name"
    );
    assert_eq!(
        c.with_current_names(&range),
        child(&child(&sheets, method("getItem", vec![json!("Archive")])), method("getRange", vec![json!("A1")])),
        "the proxy follows its worksheet to Archive"
    );
}
