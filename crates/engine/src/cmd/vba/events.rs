//! Document identities and checked event descriptors; the interpreter owns dispatch/recursion.
use super::{Json, Result, Session, allowed, bad, binary, json, request};
#[cfg(any(not(target_arch = "wasm32"), test))]
use super::{Target, target};
use crate::{cmd, vba};
use gridcraft_core::RangeRef;

pub fn context(s: &Session) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    let events_enabled = super::books::enabled(s);
    #[cfg(target_arch = "wasm32")]
    let events_enabled = true;
    let wb = &s.doc()?.wb;
    if wb.sheets.len() > 1024 {
        return Err(bad("vba.run", "VBA document context exceeds 1024 sheets"));
    }
    Ok(
        json!({"eventsEnabled":events_enabled,"workbookUid":s.doc()?.uid.to_string(),"workbook":wb.code_name.as_deref().unwrap_or("ThisWorkbook"),"sheets":wb.sheets.iter().map(|sheet|json!({"name":sheet.name,"codeName":sheet.code_name})).collect::<Vec<_>>()}),
    )
}
pub fn bind(s: &mut Session, p: &Json, name: &str) -> Result<Json> {
    if !gridcraft_vba_bridge::forms::identifier(name) {
        return Err(bad("vba.saveModule", "invalid document code name"));
    }
    let sheet = if p.get("sheet").is_some() { Some(cmd::target_sheet(s, p)?) } else { None };
    let wb = &s.doc()?.wb;
    if wb.code_name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(name)) && sheet.is_some()
        || wb.sheets.iter().enumerate().any(|(i, sh)| Some(i) != sheet && sh.code_name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    {
        return Err(bad("vba.saveModule", "document code name is already used"));
    }
    let uid = s.doc()?.uid;
    s.vba.runtime.remove(&uid);
    cmd::edit(s, |cx| {
        if let Some(si) = sheet {
            cx.sheet_mut(si)?.code_name = Some(name.into());
        } else {
            cx.wb.code_name = Some(name.into());
        }
        Ok(json!({}))
    })
}
pub fn descriptor(s: &Session, kind: &str, sheet: Option<usize>, range: Option<RangeRef>) -> Result<Json> {
    let wb = &s.doc()?.wb;
    let sh = sheet.and_then(|si| wb.sheet(si));
    Ok(
        json!({"kind":kind,"workbook":wb.code_name.as_deref().unwrap_or("ThisWorkbook"),"sheet":sh.map(|s|s.name.as_str()),"codeName":sh.and_then(|s|s.code_name.as_deref()),"range":range.map(|r|r.a1())}),
    )
}
#[cfg(any(not(target_arch = "wasm32"), test))]
pub fn host_event(s: &Session, a: &Json) -> Result<Vec<Json>> {
    let content = a.get("op").and_then(Json::as_str) == Some("set") && matches!(a.get("prop").and_then(Json::as_str), Some("values" | "formulas"));
    let clear = a.get("op").and_then(Json::as_str) == Some("call")
        && a.get("method").and_then(Json::as_str) == Some("clear")
        && a.get("args").and_then(Json::as_array).and_then(|a| a.first()).and_then(Json::as_str) != Some("Formats");
    let merge = (a.get("op").and_then(Json::as_str) == Some("call") && a.get("method").and_then(Json::as_str) == Some("merge"))
        || (a.get("op").and_then(Json::as_str) == Some("set")
            && a.get("prop").and_then(Json::as_str) == Some("mergeCells")
            && a.get("value") == Some(&Json::Bool(true)));
    if merge && let Target::Range(si, r) = target(s, a.get("path").unwrap_or(&Json::Null))? {
        let across = a.get("args").and_then(Json::as_array).and_then(|a| a.first()).and_then(Json::as_bool) == Some(true);
        let sh = s.doc()?.wb.sheet(si).ok_or(crate::EngineError::NoDocument)?;
        // Merging changes content only when it removes a non-anchor cell.
        if sh.cells.iter_range(r).any(|(at, cell)| cell.has_content() && if across { at.col != r.start.col } else { at != r.start }) {
            return descriptor(s, "Change", Some(si), Some(r)).map(|event| vec![event]);
        }
    }
    if (content || clear)
        && let Target::Range(si, r) = target(s, a.get("path").unwrap_or(&Json::Null))?
    {
        return descriptor(s, "Change", Some(si), Some(r)).map(|event| vec![event]);
    }
    if a.get("op").and_then(Json::as_str) == Some("call") && matches!(a.get("method").and_then(Json::as_str), Some("activate" | "select")) {
        let old = s.doc()?.wb.active_sheet();
        let (sheet, range) = match target(s, a.get("path").unwrap_or(&Json::Null))? {
            Target::Sheet(si) => (si, None),
            Target::Range(si, r) => (si, Some(r)),
            _ => return Ok(Vec::new()),
        };
        let mut events = Vec::new();
        if sheet != old {
            events.push(descriptor(s, "Deactivate", Some(old), None)?);
            events.push(descriptor(s, "Activate", Some(sheet), None)?);
        }
        if let Some(range) = range {
            events.push(descriptor(s, "SelectionChange", Some(sheet), Some(range))?);
        }
        return Ok(events);
    }
    Ok(Vec::new())
}
pub fn run(s: &mut Session, p: &Json) -> Result<Json> {
    allowed(s)?;
    let kind = p
        .get("event")
        .and_then(Json::as_str)
        .filter(|e| matches!(*e, "Open" | "BeforeSave" | "BeforeClose" | "Change" | "SelectionChange" | "Activate" | "Deactivate"))
        .ok_or_else(|| bad("vba.documentEvent", "unsupported event"))?;
    let sheet = if matches!(kind, "Open" | "BeforeSave" | "BeforeClose") { None } else { Some(cmd::target_sheet(s, p)?) };
    let range = if matches!(kind, "Change" | "SelectionChange") {
        Some(
            p.get("range")
                .and_then(Json::as_str)
                .and_then(RangeRef::parse)
                .filter(|r| r.start.is_valid() && r.end.is_valid())
                .ok_or_else(|| bad("vba.documentEvent", "invalid target range"))?,
        )
    } else {
        None
    };
    binary::load(s)?;
    let forms = vba::prepare(s)?;
    let mut event = descriptor(s, kind, sheet, range)?;
    if kind == "BeforeSave" {
        event["saveAsUI"] = json!(p.get("saveAsUI").and_then(Json::as_bool).unwrap_or(false));
    }
    let old = s.vba.forms.clone();
    let uid = s.doc()?.uid;
    let result = s.grouped("VBA document event", |s| request(s, "macros/runDocumentEvents", json!({"events":[event],"forms":forms})));
    if result.is_err() {
        s.vba.forms = old;
    }
    #[cfg(not(target_arch = "wasm32"))]
    super::workbook::complete(s, uid, result.is_ok())?;
    result
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Pending {
    pub doc: u64,
    pub group: crate::GroupToken,
    pub events: Json,
    pub forms: std::collections::BTreeMap<(u64, String), vba::OpenForm>,
    pub project: Option<std::sync::Arc<Vec<u8>>>,
}
#[cfg(not(target_arch = "wasm32"))]
pub fn wraps(s: &Session, id: &str) -> bool {
    !crate::file_access::is_agent_request()
        && !s.vba.driving
        && !s.vba.busy()
        && vba::enabled(s)
        && matches!(
            id,
            "cell.set"
                | "range.setValues"
                | "edit.clearContents"
                | "edit.clearAll"
                | "selection.set"
                | "sheet.activate"
                | "edit.paste"
                | "edit.pasteSpecial"
                | "data.sort"
                | "data.sortAscending"
                | "data.sortDescending"
                | "home.insertCells"
                | "home.deleteCells"
        )
        && s.active().is_some_and(|d| d.wb.vba_project.is_some() && (d.wb.code_name.is_some() || d.wb.sheets.iter().any(|sh| sh.code_name.is_some())))
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn written_ranges(start: gridcraft_core::CellRef, p: &Json) -> Result<Vec<RangeRef>> {
    let mut ranges: Vec<RangeRef> = Vec::new();
    let rows = p.get("values").and_then(Json::as_array).ok_or_else(|| bad("range.setValues", "missing values"))?;
    for (i, row) in rows.iter().enumerate() {
        let Some(first) = start.offset(i as i64, 0) else { break };
        let width = row.as_array().map_or(1, Vec::len).min((gridcraft_core::MAX_COLS - start.col) as usize);
        if width == 0 {
            continue;
        }
        let last = gridcraft_core::CellRef::new(first.row, first.col + width as u32 - 1);
        if let Some(previous) = ranges.last_mut()
            && previous.end.row + 1 == first.row
            && previous.end.col == last.col
        {
            previous.end = last;
        } else {
            if ranges.len() >= 65536 {
                return Err(bad("range.setValues", "too many change areas"));
            }
            ranges.push(RangeRef::new(first, last));
        }
    }
    Ok(ranges)
}
#[cfg(not(target_arch = "wasm32"))]
pub fn edit(s: &mut Session, id: &str, p: Json) -> Result<Json> {
    binary::load(s)?;
    vba::prepare(s)?;
    let sheet = cmd::target_sheet(s, &p)?;
    let old_sheet = s.doc()?.wb.active_sheet();
    let old_selection = s.doc()?.selection.clone();
    let mut events = match id {
        "cell.set" => {
            let at = cmd::cell_param_on(s, &p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
            vec![descriptor(s, "Change", Some(sheet), Some(RangeRef::cell(at)))?]
        }
        "range.setValues" => {
            let start = cmd::target_range(s, &p)?.start;
            let ranges = written_ranges(start, &p)?;
            if ranges.is_empty() { Vec::new() } else { vec![super::events_changes::change(s, sheet, &ranges)?] }
        }
        "edit.clearContents" | "edit.clearAll" => vec![super::events_changes::change(s, sheet, &cmd::target_ranges(s, &p)?)?],
        _ => Vec::new(),
    };
    let d = s.doc()?;
    let disabled = s
        .vba
        .runtime
        .get(&d.uid)
        .filter(|(project, _)| project == &d.wb.vba_project)
        .and_then(|(_, state)| state.get("eventsDisabled"))
        .and_then(Json::as_bool)
        == Some(true);
    if disabled {
        s.vba.driving = true;
        let result = s.execute(id, p);
        s.vba.driving = false;
        return result;
    }
    let plan = super::events_changes::before_command(s, id, &p)?;
    let group = s.group_begin("Edit and VBA events")?;
    let forms = s.vba.forms.clone();
    s.vba.driving = true;
    let result = s.execute(id, p);
    s.vba.driving = false;
    if result.is_err() {
        let _ = s.group_rollback(group);
        return result;
    }
    let extra = match result.as_ref() {
        Ok(value) => plan.after(s, value),
        Err(_) => Ok(Vec::new()),
    };
    match extra {
        Ok(extra) => events.extend(extra),
        Err(e) => {
            let _ = s.group_rollback(group);
            return Err(e);
        }
    }
    if id == "sheet.activate" && s.doc()?.wb.active_sheet() != old_sheet {
        events.push(descriptor(s, "Deactivate", Some(old_sheet), None)?);
        events.push(descriptor(s, "Activate", Some(s.doc()?.wb.active_sheet()), None)?);
    }
    if id == "selection.set" && s.doc()?.selection != old_selection {
        events.push(descriptor(s, "SelectionChange", Some(s.doc()?.wb.active_sheet()), Some(s.doc()?.selection.current()))?);
    }
    if events.is_empty() {
        s.group_end(group)?;
        return result;
    }
    let doc = s.doc()?.uid;
    let project = s.doc()?.wb.vba_project.clone();
    s.vba.pending = Some(Pending { doc, group, forms, project, events: json!(events) });
    result
}
#[cfg(not(target_arch = "wasm32"))]
pub fn queue_open(s: &mut Session) -> Result<()> {
    if crate::file_access::is_agent_request() {
        return Ok(());
    }
    let d = s.doc()?;
    if d.trust == crate::Trust::Local || d.wb.code_name.is_none() || s.vba.opened.get(&d.uid) == Some(&d.wb.vba_project) {
        return Ok(());
    }
    let (doc, project) = (d.uid, d.wb.vba_project.clone());
    binary::load(s)?;
    vba::prepare(s)?;
    let event = descriptor(s, "Open", None, None)?;
    let group = s.group_begin("Workbook Open event")?;
    s.vba.opened.insert(doc, project.clone());
    s.vba.pending = Some(Pending { doc, project, group, forms: s.vba.forms.clone(), events: json!([event]) });
    Ok(())
}

/// File commands share the macro interpreter's lifecycle event contract.
pub(crate) fn before_file(s: &mut Session, kind: &str, save_as_ui: bool) -> Result<bool> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, kind, save_as_ui);
        Ok(false)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if crate::file_access::is_agent_request() {
            return Ok(false);
        }
        let Some(d) = s.active() else { return Ok(false) };
        if !vba::enabled(s) || d.wb.vba_project.is_none() || d.wb.code_name.is_none() {
            return Ok(false);
        }
        let uid = d.uid;
        let result = run(s, &json!({"event":kind,"saveAsUI":save_as_ui}))?;
        Ok(result.get("cancelled").and_then(Json::as_bool) == Some(true) || s.active().is_none_or(|d| d.uid != uid))
    }
}
pub(crate) fn before_close(s: &mut Session) -> Result<bool> {
    if crate::file_access::is_agent_request() {
        return Ok(false);
    }
    let d = s.doc()?;
    let (uid, project) = (d.uid, d.wb.vba_project.clone());
    if s.vba.closing.get(&uid) == Some(&project) {
        return Ok(false);
    }
    if before_file(s, "BeforeClose", false)? {
        return Ok(true);
    }
    s.vba.closing.insert(uid, project);
    Ok(false)
}
pub(crate) fn cancel_close(s: &mut Session, uid: u64) {
    s.vba.closing.remove(&uid);
}
