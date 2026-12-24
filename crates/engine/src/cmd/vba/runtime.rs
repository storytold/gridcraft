//! Cooperative native execution: a worker owns pipes; commands alone touch Session.
use super::{allowed, bad, binary, host};
use crate::{EngineError, GroupToken, Result, Session, vba};
use gridcraft_vba_bridge::process::{HostCall, Task, Update};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

pub struct Running {
    pub doc: u64,
    task: Task,
    group: GroupToken,
    forms: BTreeMap<(u64, String), vba::OpenForm>,
    project: Option<Arc<Vec<u8>>>,
    waiting: Option<HostCall>,
    // DoEvents resumes on the next poll, independently of modal input.
    yielded: Option<HostCall>,
    events: VecDeque<Json>,
    pub(super) debugging: bool,
    pub(super) pause_requested: bool,
    pub(super) debug_locations: super::debugger::Locations,
    pub(super) debug_points: Json,
    pub(super) debug_watches: Json,
    pub(super) debug_pause: Option<HostCall>,
}

impl Running {
    pub fn waiting(&self) -> bool {
        self.waiting.is_some() && self.events.is_empty()
    }
}

pub fn start(s: &mut Session, p: &Json) -> Result<Json> {
    allowed(s)?;
    if s.vba.busy() || s.macro_debug.is_some() {
        return Err(bad("vba.start", "another macro is already running"));
    }
    let name = p.get("name").and_then(Json::as_str).filter(|s| !s.is_empty()).ok_or_else(|| bad("vba.start", "missing name"))?;
    if s.doc()?.wb.vba_project.is_none() {
        return Err(bad("vba.start", "this workbook has no VBA project"));
    }
    let debug = p.get("debug").cloned().unwrap_or(Json::Null);
    let debug_locations = if debug.is_null() { Default::default() } else { super::debugger::prepare(s, &debug)? };
    let context = super::events::context(s)?;
    binary::load(s)?;
    let forms = vba::prepare(s)?;
    let doc = s.doc()?.uid;
    let project = s.doc()?.wb.vba_project.clone();
    let state = vba::runtime_state(s);
    s.vba.ado.collect(s.doc()?.uid, &state);
    s.vba.com.collect(s.doc()?.uid, &state);
    let executable =
        s.vba.executable.clone().or_else(|| std::env::var_os("GRIDCRAFT_VBA_EXECUTABLE").map(Into::into)).unwrap_or_else(|| "craft-vba".into());
    let group = s.group_begin("VBA macro")?;
    let task = match Task::start(
        &executable,
        "macros/run",
        json!({"name":name,"forms":forms,"persistState":true,"runtime":state,"modal":true,"cooperativeEvents":true,"context":context,"debug":debug}),
    ) {
        Ok(task) => task,
        Err(e) => {
            s.group_rollback(group)?;
            return Err(EngineError::Other(e));
        }
    };
    if !debug.is_null() {
        s.vba.debug_console.remove(&doc);
        s.vba.debug_history.remove(&doc);
    }
    s.vba.running = Some(Running {
        doc,
        task,
        group,
        forms: s.vba.forms.clone(),
        project,
        waiting: None,
        yielded: None,
        events: VecDeque::new(),
        debugging: !debug.is_null(),
        pause_requested: false,
        debug_locations,
        debug_watches: debug.get("watches").cloned().unwrap_or(json!([])),
        debug_points: debug.get("breakpoints").cloned().unwrap_or(json!([])),
        debug_pause: None,
    });
    Ok(json!({"running":true}))
}

fn finish(s: &mut Session, r: Running, result: std::result::Result<Json, String>) -> Result<Json> {
    let result = result.and_then(|mut value| {
        let state = value.as_object_mut().and_then(|v| v.remove("runtime")).ok_or("interpreter did not return runtime state")?;
        if state.get("version").and_then(Json::as_u64) != Some(22) || serde_json::to_vec(&state).map_err(|e| e.to_string())?.len() > 4 << 20 {
            return Err("invalid runtime state".into());
        }
        Ok((value, vba::pin_runtime(s, state).map_err(|e| e.to_string())?))
    });
    s.vba.modal.clear();
    match result {
        Ok((value, state)) => {
            s.group_end(r.group)?;
            s.vba.ado.collect(r.doc, &state);
            s.vba.com.collect(r.doc, &state);
            s.vba.runtime.insert(r.doc, (r.project, state));
            super::workbook::complete(s, r.doc, true)?;
            Ok(json!({"running":false,"result":value}))
        }
        Err(error) => {
            super::workbook::complete(s, r.doc, false)?;
            s.vba.ado.abort(r.doc);
            let old = s.vba.runtime.get(&r.doc).map(|(_, v)| v.clone()).unwrap_or(Json::Null);
            s.vba.ado.collect(r.doc, &old);
            s.vba.com.collect(r.doc, &old);
            let _ = s.group_rollback(r.group);
            s.vba.forms = r.forms;
            Ok(json!({"running":false,"error":error}))
        }
    }
}

pub fn cancel(s: &mut Session, _: &Json) -> Result<Json> {
    if let Some(p) = s.vba.pending.take() {
        let _ = s.group_rollback(p.group);
        s.vba.forms = p.forms;
        return Ok(json!({"running":false,"error":"VBA execution cancelled"}));
    }
    match s.vba.running.take() {
        Some(r) => finish(s, r, Err("VBA execution cancelled".into())),
        None => Ok(json!({"running":false})),
    }
}

pub fn poll(s: &mut Session, _: &Json) -> Result<Json> {
    if let Some(p) = s.vba.pending.take() {
        return start_pending(s, p);
    }
    let Some(mut r) = s.vba.running.take() else {
        return Ok(json!({"running":false}));
    };
    if s.active().is_none_or(|d| d.uid != r.doc || d.wb.vba_project != r.project) || !vba::enabled(s) {
        return finish(s, r, Err("VBA document or consent changed".into()));
    }
    if let Some(call) = r.yielded.take() {
        call.respond(Ok(json!(0)));
    }
    for _ in 0..64 {
        if r.debug_pause.is_some() {
            break;
        }
        if r.waiting.is_some() {
            if let Some(event) = r.events.pop_front() {
                if let Some(call) = r.waiting.take() {
                    call.respond(Ok(event));
                }
            } else {
                break;
            }
        }
        match r.task.poll() {
            None => break,
            Some(Update::Finished(result)) => return finish(s, r, result),
            Some(Update::Host(call)) => {
                if call.method == "host/doEvents" {
                    r.yielded = Some(call);
                    break;
                } else if call.method == "host/debugPoll" {
                    if !r.debugging {
                        call.respond(Err("Not a debug run".into()));
                    } else {
                        call.respond(Ok(json!({"pause":std::mem::take(&mut r.pause_requested)})));
                    }
                } else if call.method == "host/debug" {
                    // The process boundary already caps frames; cap inspector data separately.
                    if !r.debugging
                        || call.params.get("version").and_then(Json::as_u64) != Some(4)
                        || call.params.get("frames").and_then(Json::as_array).is_none_or(|f| f.is_empty() || f.len() > 200)
                        || serde_json::to_vec(&call.params).map_or(true, |v| v.len() > 2 << 20)
                        || call
                            .params
                            .get("immediate")
                            .is_none_or(|h| h.as_array().is_none_or(|a| a.len() > 32) || serde_json::to_vec(h).map_or(true, |v| v.len() > 256 << 10))
                    {
                        return finish(s, r, Err("Invalid VBA debug snapshot".into()));
                    }
                    if let Some(history) = call.params.get("immediate") {
                        s.vba.debug_history.insert(r.doc, history.clone());
                    }
                    // Any live pause satisfies a pending request, including an earlier breakpoint.
                    r.pause_requested = false;
                    r.debug_pause = Some(call);
                } else if call.method == "host/userform" && call.params.get("op").and_then(Json::as_str) == Some("await") {
                    let name = call.params.get("form").and_then(Json::as_str).unwrap_or("").to_ascii_lowercase();
                    if s.vba.modal.last() != Some(&name) {
                        call.respond(Err("only the active modal form can await events".into()));
                    } else {
                        r.waiting = Some(call);
                    }
                } else {
                    let result = host(s, &call.method, &call.params).map_err(|e| e.to_string());
                    call.respond(result);
                }
            }
        }
    }
    let yielded = r.yielded.is_some();
    let waiting = r.waiting.is_some();
    let paused = r.debug_pause.is_some();
    s.vba.running = Some(r);
    Ok(json!({"running":true,"waiting":waiting,"paused":paused,"yielded":yielded}))
}

pub fn event(s: &mut Session, p: &Json) -> Result<Json> {
    allowed(s)?;
    let uid = s.doc()?.uid;
    let form = p.get("form").and_then(Json::as_str).ok_or_else(|| bad("vba.formEvent", "missing form"))?;
    if s.vba.modal.last().is_none_or(|f| !f.eq_ignore_ascii_case(form)) {
        return Err(bad("vba.formEvent", "only the active modal form accepts input"));
    }
    let running = s.vba.running.as_ref().ok_or_else(|| bad("vba.formEvent", "no active VBA execution"))?;
    if running.waiting.is_none() || !running.events.is_empty() {
        return Err(bad("vba.formEvent", "VBA handler is busy"));
    }
    let event = p
        .get("event")
        .and_then(Json::as_str)
        .filter(|e| matches!(*e, "Click" | "Change" | "QueryClose"))
        .ok_or_else(|| bad("vba.formEvent", "unsupported event"))?;
    let control = p.get("control").and_then(Json::as_str);
    let open = s.vba.forms.get(&(uid, form.to_ascii_lowercase())).filter(|f| f.visible).ok_or_else(|| bad("vba.formEvent", "form is not visible"))?;
    let old = if let Some(name) = control {
        let c = open
            .definition
            .controls
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name) && open.definition.interactive(name))
            .ok_or_else(|| bad("vba.formEvent", "control is not interactive"))?;
        Some((c.list.index, c.list.selected.clone(), c.value.clone()))
    } else {
        None
    };
    if event == "QueryClose" && control.is_some() {
        return Err(bad("vba.formEvent", "QueryClose is a form event"));
    }
    let mut payload =
        json!({"form":form,"name":control.map(|c|format!("{c}_{event}")).unwrap_or_else(||format!("UserForm_{event}")),"close":event=="QueryClose"});
    if let Some(control) = control {
        if let Some(text) = p.get("text") {
            vba::form_call(s, &json!({"form":form,"control":control,"op":"set","member":"text","value":text}))?;
        } else if let Some(index) = p.get("listIndex") {
            vba::form_call(
                s,
                &json!({"form":form,"control":control,"op":"select","member":"rows","args":[index],"value":p.get("selected").ok_or_else(||bad("vba.formEvent","missing selected rows"))?}),
            )?;
            let changed = s
                .vba
                .forms
                .get(&(uid, form.to_ascii_lowercase()))
                .and_then(|f| f.definition.controls.iter().find(|c| c.name.eq_ignore_ascii_case(control)))
                .is_some_and(|c| old.as_ref().is_some_and(|old| c.list.index != old.0 || c.list.selected != old.1));
            if changed && event == "Click" {
                payload["before"] = json!(format!("{control}_Change"));
            }
        } else if let Some(value) = p.get("value") {
            if event == "Click"
                && old.as_ref().is_some_and(|old| old.2 != *value)
                && s.vba
                    .forms
                    .get(&(uid, form.to_ascii_lowercase()))
                    .and_then(|f| f.definition.controls.iter().find(|c| c.name.eq_ignore_ascii_case(control)))
                    .is_some_and(|c| c.kind == "MultiPage")
            {
                payload["before"] = json!(format!("{control}_Change"));
            }
            vba::form_call(s, &json!({"form":form,"control":control,"op":"set","member":"value","value":value}))?;
        }
    }
    s.vba.running.as_mut().ok_or_else(|| bad("vba.formEvent", "no active VBA execution"))?.events.push_back(payload);
    Ok(json!({"queued":true}))
}

fn start_pending(s: &mut Session, p: super::events::Pending) -> Result<Json> {
    if s.active().is_none_or(|d| d.uid != p.doc || d.wb.vba_project != p.project) || !vba::enabled(s) {
        let _ = s.group_rollback(p.group);
        s.vba.forms = p.forms;
        return Ok(json!({"running":false,"error":"VBA document or consent changed"}));
    }
    let preparation = (|| -> Result<_> {
        let forms = vba::prepare(s)?;
        let context = super::events::context(s)?;
        let state = vba::runtime_state(s);
        s.vba.ado.collect(s.doc()?.uid, &state);
        s.vba.com.collect(s.doc()?.uid, &state);
        let executable =
            s.vba.executable.clone().or_else(|| std::env::var_os("GRIDCRAFT_VBA_EXECUTABLE").map(Into::into)).unwrap_or_else(|| "craft-vba".into());
        Task::start(
            &executable,
            "macros/runDocumentEvents",
            json!({"events":p.events,"forms":forms,"context":context,"runtime":state,"persistState":true,"modal":true,"cooperativeEvents":true}),
        )
        .map_err(EngineError::Other)
    })();
    match preparation {
        Ok(task) => {
            s.vba.running = Some(Running {
                doc: p.doc,
                task,
                group: p.group,
                forms: p.forms,
                project: p.project,
                waiting: None,
                yielded: None,
                events: VecDeque::new(),
                debugging: false,
                pause_requested: false,
                debug_locations: Default::default(),
                debug_points: json!([]),
                debug_watches: json!([]),
                debug_pause: None,
            });
            Ok(json!({"running":true}))
        }
        Err(error) => {
            let _ = s.group_rollback(p.group);
            s.vba.forms = p.forms;
            Err(error)
        }
    }
}
