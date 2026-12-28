//! Multi-workbook scope is explicit; the running project's document stays selected during callbacks.
use super::{Json, Result, Session, bad, json};
use crate::{DocState, GroupToken, Trust};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
#[derive(Default)]
pub(crate) struct State {
    transactions: BTreeMap<u64, Transaction>,
    pub(super) route_owner: Option<u64>,
    pub(super) event_stack: Vec<u64>,
    event_queue: BTreeMap<u64, Vec<Json>>,
    events_enabled: Option<bool>,
}
struct Transaction {
    active: u64,
    groups: BTreeMap<u64, GroupToken>,
    created: Vec<u64>,
    closed: BTreeSet<u64>,
    runtimes: BTreeMap<u64, Option<crate::vba::RuntimeCheckpoint>>,
    events_were: bool,
    disabled_were: BTreeSet<u64>,
}
pub(super) fn root(s: &Session) -> Result<u64> {
    Ok(s.vba.books.route_owner.unwrap_or(s.doc()?.uid))
}
pub(super) fn enabled(s: &Session) -> bool {
    s.vba.books.events_enabled.unwrap_or(true)
}
fn transaction(s: &mut Session, owner: u64) -> &mut Transaction {
    let events_were = enabled(s);
    let disabled_were = s.vba.disabled.clone();
    s.vba.books.transactions.entry(owner).or_insert_with(|| Transaction {
        active: owner,
        groups: BTreeMap::new(),
        created: Vec::new(),
        closed: BTreeSet::new(),
        runtimes: BTreeMap::new(),
        events_were,
        disabled_were,
    })
}
fn closed(s: &Session, owner: u64, id: u64) -> bool {
    s.vba.books.transactions.get(&owner).is_some_and(|t| t.closed.contains(&id))
}
pub(super) fn touch(s: &mut Session, owner: u64, id: u64) -> Result<()> {
    if id != owner && !transaction(s, owner).groups.contains_key(&id) {
        if transaction(s, owner).groups.len() >= 64 {
            return Err(bad("host/workbooks", "too many workbooks in one macro"));
        }
        let runtime = s.vba.runtime.get(&id).cloned();
        transaction(s, owner).runtimes.insert(id, runtime);
        let token = s.group_begin("VBA macro")?;
        transaction(s, owner).groups.insert(id, token);
    }
    Ok(())
}
pub(super) fn scoped<T>(s: &mut Session, owner: u64, id: u64, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    if closed(s, owner, id) {
        return Err(bad("host/workbooks", "workbook has been closed"));
    }
    let index = s.document_index(id).ok_or_else(|| bad("host/workbooks", "workbook reference is no longer valid"))?;
    let before = s.active().map(|d| d.uid);
    let old_owner = s.vba.books.route_owner;
    s.set_active(index);
    s.vba.books.route_owner = Some(owner);
    let result = touch(s, owner, id).and_then(|_| f(s));
    s.vba.books.route_owner = old_owner;
    if let Some(i) = before.and_then(|id| s.document_index(id)) {
        s.set_active(i);
    }
    result
}
pub(super) fn sync(s: &mut Session, p: &Json) -> Result<Json> {
    let project = s.doc()?.uid;
    let owner = root(s)?;
    let id = p
        .get("book")
        .and_then(Json::as_str)
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| bad("host/sync", "invalid workbook identity"))?;
    if id == project {
        return super::sync_actions(s, p, true);
    }
    scoped(s, owner, id, |s| super::sync_actions(s, p, false))
}
fn metadata(s: &Session, owner: u64) -> Result<Json> {
    let transaction_owner = root(s)?;
    let active = s.vba.books.transactions.get(&transaction_owner).map(|t| t.active).unwrap_or(owner);
    let books = s
        .documents()
        .iter()
        .filter(|d| !closed(s, transaction_owner, d.uid))
        .map(|d| json!({"uid":d.uid.to_string(),"name":super::workbook::display_name(s,d.uid).unwrap_or_else(||d.display_title())}))
        .collect::<Vec<_>>();
    if books.len() > 64 {
        return Err(bad("host/workbooks", "workbook collection exceeds 64 entries"));
    }
    Ok(json!({"owner":owner.to_string(),"active":active.to_string(),"books":books,"eventsEnabled":enabled(s)}))
}
fn calculation_mode(s: &Session) -> Result<gridcraft_model::CalcMode> {
    let owner = root(s)?;
    s.documents().iter().find(|d| d.uid == owner).map(|d| d.wb.calc.mode).ok_or_else(|| bad("host/workbooks", "project workbook closed"))
}
fn calculate(s: &mut Session, p: &Json, setting: bool) -> Result<Json> {
    use gridcraft_model::CalcMode;
    let mode = if setting {
        match p.get("mode") {
            None => {
                return Ok(
                    json!({"mode": match calculation_mode(s)? { CalcMode::Automatic => -4105, CalcMode::Manual => -4135, CalcMode::AutomaticExceptTables => 2 }}),
                );
            }
            Some(v) => match v.as_i64() {
                Some(-4105) => "automatic",
                Some(-4135) => "manual",
                Some(2) => "automaticExceptTables",
                _ => return Err(bad("host/workbooks", "unsupported calculation mode")),
            },
        }
    } else {
        ""
    };
    let owner = root(s)?;
    let ids = s.documents().iter().filter(|d| !closed(s, owner, d.uid)).map(|d| d.uid).collect::<Vec<_>>();
    if ids.len() > 64 {
        return Err(bad("host/workbooks", "workbook collection exceeds 64 entries"));
    }
    transaction(s, owner);
    for id in ids {
        scoped(s, owner, id, |s| {
            if setting { s.execute("formulas.calculationOptions", json!({"mode":mode})) } else { s.execute("formulas.calculateNow", json!({})) }
        })?;
    }
    Ok(json!({}))
}
pub(super) fn call(s: &mut Session, p: &Json) -> Result<Json> {
    let project = s.doc()?.uid;
    let owner = root(s)?;
    let result = match p.get("op").and_then(Json::as_str).unwrap_or("") {
        "list" => metadata(s, project),
        "calculation" => calculate(s, p, true),
        "calculate" => calculate(s, p, false),
        "events" => {
            let value = p.get("enabled").and_then(Json::as_bool).ok_or_else(|| bad("host/workbooks", "invalid EnableEvents"))?;
            transaction(s, owner);
            s.vba.books.events_enabled = Some(value);
            metadata(s, project)
        }
        "sheet" => super::transfers::sheet(s, p),
        "copy" => copy_range(s, p),
        "activate" => {
            let id = p
                .get("uid")
                .and_then(Json::as_str)
                .and_then(|n| n.parse::<u64>().ok())
                .filter(|n| s.document_index(*n).is_some() && !closed(s, owner, *n))
                .ok_or_else(|| bad("host/workbooks", "workbook reference is no longer valid"))?;
            activate(s, id)?;
            metadata(s, project)
        }
        "add" | "open" => open_or_add(s, owner, p),
        _ => Err(bad("host/workbooks", "unsupported workbook operation")),
    };
    result.map(|mut out| {
        let mut events = out.get("events").and_then(Json::as_array).cloned().unwrap_or_default();
        events.extend(take_events(s));
        out["events"] = json!(events);
        out["eventsEnabled"] = json!(enabled(s));
        out
    })
}
fn open_or_add(s: &mut Session, owner: u64, p: &Json) -> Result<Json> {
    let project = s.doc()?.uid;
    if s.documents().len() >= 64 {
        return Err(bad("host/workbooks", "workbook collection exceeds 64 entries"));
    }
    let mode = calculation_mode(s)?;
    let op = p.get("op").and_then(Json::as_str).unwrap_or("");
    if op == "open" {
        let path = p
            .get("path")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
            .ok_or_else(|| bad("host/workbooks", "invalid workbook filename"))?;
        let canonical = Path::new(path).canonicalize().map_err(|_| bad("host/workbooks", "workbook file was not found"))?;
        if let Some(id) =
            s.documents().iter().find(|d| d.path.as_ref().and_then(|v| Path::new(v).canonicalize().ok()).as_ref() == Some(&canonical)).map(|d| d.uid)
        {
            if closed(s, owner, id) {
                return Err(bad("host/workbooks", "reopen the workbook after this macro has committed its Close"));
            }
            transaction(s, owner).active = id;
            return Ok(json!({"uid":id.to_string()}));
        }
        let (bytes, writable) = s.vba.files.snapshot(project, &canonical).map_err(|(_, m)| bad("host/workbooks", m))?;
        let name = canonical.to_string_lossy().into_owned();
        let encrypted = gridcraft_xlsx::sniff(&bytes) == gridcraft_xlsx::Format::Encrypted;
        if !matches!(Path::new(&name).extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("xlsx" | "xlsm")) {
            return Err(bad("host/workbooks", "Open supports explicitly authorized XLSX/XLSM workbooks"));
        }
        let (mut wb, _) = crate::io::open_bytes_with(&name, &bytes, p.get("password").and_then(Json::as_str), false)?;
        wb.calc.mode = mode;
        wb.source_dir = crate::io::source_dir(&name);
        wb.source_path = crate::io::source_path(&name);
        let title = canonical.file_name().and_then(|v| v.to_str()).unwrap_or("Book.xlsx").to_owned();
        if s.documents()
            .iter()
            .any(|d| !closed(s, owner, d.uid) && super::workbook::display_name(s, d.uid).is_some_and(|n| n.eq_ignore_ascii_case(&title)))
        {
            return Err(bad("host/workbooks", "another open workbook has the same filename"));
        }
        // An open password decrypts the package. A modification password authorizes edits.
        let read_only = !writable || p.get("readOnly") == Some(&json!(true));
        if !read_only && let Some(hash) = wb.write_reservation.as_ref().and_then(|r| r.password.as_ref()) {
            let password =
                p.get("modifyPassword").and_then(Json::as_str).ok_or_else(|| bad("host/workbooks", crate::io::MODIFY_PASSWORD_REQUIRED))?;
            if !hash.verify(password).map_err(|e| bad("host/workbooks", e))? {
                return Err(bad("host/workbooks", crate::io::WRONG_PASSWORD));
            }
        }
        let mut doc = DocState::from_saved(wb, if encrypted { None } else { Some(name) }, title, Trust::FromFile);
        doc.read_only = read_only;
        if doc.read_only {
            doc.read_only_source = Some(canonical.to_string_lossy().into_owned());
        }
        let index = s.add_document(doc);
        let id = s.documents().get(index).ok_or_else(|| bad("host/workbooks", "cannot open workbook"))?.uid;
        s.set_active(s.document_index(project).ok_or_else(|| bad("host/workbooks", "project workbook closed"))?);
        let t = transaction(s, owner);
        t.created.push(id);
        activate(s, id)?;
        return Ok(json!({"uid":id.to_string()}));
    }
    let index = s.new_workbook();
    std::sync::Arc::make_mut(&mut s.doc_mut()?.wb).calc.mode = mode;
    let id = s.documents().get(index).ok_or_else(|| bad("host/workbooks", "cannot add workbook"))?.uid;
    s.set_active(s.document_index(project).ok_or_else(|| bad("host/workbooks", "project workbook closed"))?);
    let t = transaction(s, owner);
    t.created.push(id);
    if p.get("deferActivate") != Some(&json!(true)) {
        activate(s, id)?;
    }
    Ok(json!({"uid":id.to_string()}))
}
pub(super) fn note_close(s: &mut Session, id: u64) {
    let owner = s.vba.books.route_owner.unwrap_or(id);
    let fallback = s.documents().iter().rev().find(|d| d.uid != id && !closed(s, owner, d.uid)).map(|d| d.uid).unwrap_or(owner);
    let t = transaction(s, owner);
    t.closed.insert(id);
    if t.active == id {
        t.active = fallback;
    }
}
/// Finish groups before committing disk/lifetime effects; rollback also removes newly created documents.
pub(super) fn finish(s: &mut Session, owner: u64, success: bool) -> Result<(Vec<u64>, u64)> {
    let Some(t) = s.vba.books.transactions.remove(&owner) else {
        return Ok((Vec::new(), owner));
    };
    let ids = t.groups.keys().chain(t.created.iter()).copied().filter(|id| *id != owner).collect::<BTreeSet<_>>();
    for (_, group) in t.groups.into_iter().rev() {
        if success {
            s.group_end(group)?;
        } else {
            let _ = s.group_rollback(group);
        }
    }
    if !success {
        s.vba.books.events_enabled = Some(t.events_were);
        s.vba.disabled = t.disabled_were;
        for (id, state) in t.runtimes {
            if let Some(state) = state {
                s.vba.runtime.insert(id, state);
            } else {
                s.vba.runtime.remove(&id);
            }
        }
        s.vba.books.event_queue.clear();
        for id in t.created {
            if let Some(i) = s.document_index(id) {
                s.close_document(i);
            }
        }
    }
    if let Some(i) = s.document_index(owner) {
        s.set_active(i);
    }
    Ok((ids.into_iter().collect(), if success { t.active } else { owner }))
}

pub(super) fn range_descriptor(s: &Session, p: &Json) -> Result<(u64, Json)> {
    let id = p
        .get("book")
        .and_then(Json::as_str)
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| s.document_index(*n).is_some())
        .ok_or_else(|| bad("host/workbooks", "invalid workbook range identity"))?;
    Ok((id, p.get("path").filter(|p| p.is_array()).cloned().ok_or_else(|| bad("host/workbooks", "invalid range path"))?))
}
fn copy_range(s: &mut Session, p: &Json) -> Result<Json> {
    if p.get("cut") == Some(&json!(true)) {
        return super::transfers::cut(s, p);
    }
    let owner = root(s)?;
    let (source, src) = range_descriptor(s, p.get("source").ok_or_else(|| bad("host/workbooks", "source is required"))?)?;
    let (dest, dst) = range_descriptor(s, p.get("destination").ok_or_else(|| bad("host/workbooks", "destination is required"))?)?;
    let clipboard = s.clipboard.clone();
    let result = (|| {
        let size = scoped(s, owner, source, |s| {
            let super::Target::Range(si, r) = super::target(s, &src)? else {
                return Err(bad("host/workbooks", "source must be a Range"));
            };
            if r.count() > 1_000_000 {
                return Err(bad("host/workbooks", "cross-workbook Copy is limited to one million cells"));
            }
            let selection = s.doc()?.selection.clone();
            let copied = s.execute("edit.copy", json!({"sheet":si,"range":r.a1()}));
            s.doc_mut()?.selection = selection;
            copied?;
            Ok((r.height(), r.width()))
        })?;
        scoped(s, owner, dest, |s| {
            let super::Target::Range(si, r) = super::target(s, &dst)? else {
                return Err(bad("host/workbooks", "destination must be a Range"));
            };
            if r.start.offset(i64::from(size.0) - 1, i64::from(size.1) - 1).is_none() {
                return Err(bad("host/workbooks", "copy destination outside worksheet"));
            }
            let params = json!({"sheet":si,"at":r.start.a1(),"range":r.a1(),"what":"all"});
            let plan = Some(super::events_changes::before_command(s, "edit.pasteSpecial", &params)?);
            let selection = s.doc()?.selection.clone();
            let pasted = s.execute("edit.pasteSpecial", params);
            s.doc_mut()?.selection = selection;
            let pasted = pasted?;
            let events = if let Some(plan) = plan { plan.after(s, &pasted)? } else { Vec::new() };
            if dest != s.vba.books.event_stack.first().copied().unwrap_or(owner) {
                deliver(s, events)?;
                Ok(json!({"result":pasted,"events":[]}))
            } else {
                Ok(json!({"result":pasted,"events":events}))
            }
        })
    })();
    s.clipboard = clipboard;
    result
}

pub(super) fn note_activation(s: &mut Session) {
    if let Some(id) = s.active().map(|d| d.uid) {
        let owner = s.vba.books.route_owner.unwrap_or(id);
        transaction(s, owner).active = id;
    }
}

pub(super) fn take_events(s: &mut Session) -> Vec<Json> {
    s.active().map(|d| d.uid).and_then(|id| s.vba.books.event_queue.remove(&id)).unwrap_or_default()
}
pub(super) fn deliver(s: &mut Session, events: Vec<Json>) -> Result<bool> {
    if events.is_empty() || !enabled(s) || !crate::vba::enabled(s) || s.doc()?.wb.vba_project.is_none() {
        return Ok(false);
    }
    let id = s.doc()?.uid;
    if s.vba.books.event_stack.contains(&id) {
        let q = s.vba.books.event_queue.entry(id).or_default();
        if q.len().saturating_add(events.len()) > 1024 {
            return Err(bad("VBA events", "too many events"));
        }
        q.extend(events);
        return Ok(false);
    }
    if s.vba.books.event_stack.len() >= 16 {
        return Err(bad("VBA events", "cross-project recursion limit"));
    }
    let owner = root(s)?;
    touch(s, owner, id)?;
    super::binary::load(s)?;
    let forms = crate::vba::prepare(s)?;
    let result = super::request(s, "macros/runDocumentEvents", json!({"events":events,"forms":forms}))?;
    Ok(result.get("cancelled").and_then(Json::as_bool).unwrap_or(false))
}
pub(super) fn activate(s: &mut Session, id: u64) -> Result<()> {
    let owner = root(s)?;
    let old = transaction(s, owner).active;
    if old == id {
        return Ok(());
    }
    transaction(s, owner).active = id;
    for (uid, kind) in [(old, "WorkbookDeactivate"), (id, "WorkbookActivate")] {
        scoped(s, owner, uid, |s| {
            let e = super::events::descriptor(s, kind, None, None)?;
            deliver(s, vec![e]).map(|_| ())
        })?;
    }
    Ok(())
}
pub(super) fn discard_created(s: &mut Session, owner: u64, id: u64) -> Result<()> {
    let t = transaction(s, owner);
    t.created.retain(|n| *n != id);
    let group = t.groups.remove(&id);
    if let Some(g) = group {
        s.group_rollback(g)?;
    }
    if let Some(i) = s.document_index(id) {
        s.close_document(i);
    }
    if let Some(i) = s.document_index(owner) {
        s.set_active(i);
    }
    Ok(())
}
