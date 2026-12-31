//! VBA commands. The interpreter is installed separately; workbook bytes never choose a program.
use super::{CommandSpec, bad, cmd, has_doc, str_param};
#[cfg(not(target_arch = "wasm32"))]
use crate::UiRequest;
use crate::{EngineError, Result, Session, vba};
#[cfg(any(not(target_arch = "wasm32"), test))]
use gridcraft_core::{CellRef, RangeRef, quote_sheet};
use serde_json::{Value as Json, json};
#[cfg(any(not(target_arch = "wasm32"), test))]
use std::sync::Arc;

mod binary;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod books;
mod borders;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod cell_features;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod charts;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod conditional_advanced;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod conditional_formats;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod debugger;
mod designer;
pub(crate) mod events;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod events_changes;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod formatting;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod objects_v31;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod palette;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod pivots;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod printing;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod range_commands;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod range_ops;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod range_query;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod runtime;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod shapes;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod sheet_objects;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod tables;
#[cfg(not(target_arch = "wasm32"))]
mod transfers;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod workbook;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "vba.enable", "Enable Content", [], None, "{enabled: bool}: VBA consent for the current project, until close", has_doc, enable),
        cmd!(query "vba.status", "VBA Status", [], None, "{}", has_doc, |s,_|Ok(json!({"enabled":vba::enabled(s),"present":s.doc()?.wb.vba_project.is_some()}))),
        cmd!(noundo "vba.files", "Authorize VBA File", [], None, "{path:string|null,writable?:bool,create?:bool}: authorize one regular file per workbook; null revokes", has_doc, files_configure),
        cmd!(query "vba.filesStatus", "VBA File Status", [], None, "{}", has_doc, files_status),
        cmd!(noundo "vba.database", "Authorize VBA Database", [], None, "{path: string|null, writable?: bool, create?: bool}: authorize SQLite for this workbook until close; null revokes", has_doc, database),
        cmd!(noundo "vba.com", "Authorize Windows COM", [], None, "{progIds: [string], files?: [string]}: explicit per-document COM class/file grants; [] revokes", has_doc, com_configure),
        cmd!(query "vba.comStatus", "Windows COM Status", [], None, "{}", has_doc, com_status),
        cmd!(query "vba.databaseStatus", "VBA Database Status", [], None, "{}", has_doc, database_status),
        cmd!(query "vba.list", "List VBA Macros", [], None, "{}", has_doc, |s,_|request(s,"macros/list",json!({}))),
        cmd!(query "vba.modules", "VBA Modules", [], None, "{}", has_doc, |s,_|request(s,"macros/modules",json!({}))),
        cmd!("vba.saveModule", "Save VBA Module", [], None, "{name, source, kind?: class|document, sheet?: index|name}", has_doc, save_module),
        cmd!(
            "vba.deleteModule",
            "Delete VBA Module",
            [],
            None,
            "{name}: delete a standard or class module; document modules and UserForms are protected",
            has_doc,
            delete_module
        ),
        cmd!(noundo "vba.start", "Start VBA Macro", [], None, "{name}: cooperative UI execution with modal forms", has_doc, start),
        cmd!(noundo "vba.debug", "Debug VBA Macro", [], None, "{action:start|pause|step|next|out|continue|runTo|setNext|retry|inspect|immediate,name?,breakpoints?:[{module,line,condition?,hitCount?,enabled?}],watches?:[expression],frame?,source?,module?,line?,stopOnEntry?,breakOnError?:none|unhandled|all,previewDepth?:0..4}", has_doc, debug),
        cmd!(query "vba.debugState", "VBA Debug State", [], None, "{}: live paused stack and bounded variable previews", has_doc, |s,_|Ok(vba::debug_state(s))),
        cmd!(noundo "vba.poll", "Poll VBA Execution", [], None, "{}", has_doc, poll),
        cmd!(noundo "vba.cancel", "Cancel VBA Execution", [], None, "{}", has_doc, cancel),
        cmd!(noundo "vba.reset", "Reset VBA Runtime", [], None, "{}: clear variables and unload forms", has_doc, reset),
        cmd!(
            "vba.documentEvent",
            "VBA Document Event",
            [],
            None,
            "{event: Open|BeforeSave|BeforeClose|Change|SelectionChange|Activate|Deactivate, sheet?, range?, saveAsUI?}",
            has_doc,
            events::run
        ),
        cmd!("vba.run", "Run VBA Macro", [], None, "{name}", has_doc, run),
        cmd!(query "vba.formDesign", "Read UserForm Design", [], None, "{name}: raw supported text designer; null for binary/absent forms", has_doc, designer::read),
        cmd!(
            "vba.saveFormDesign",
            "Save UserForm Design",
            [],
            None,
            "{name,source,expectedSource:string|null}: lossless text layout save; preserves existing VBA and resets stopped runtime",
            has_doc,
            designer::save
        ),
        cmd!(
            "vba.importForm",
            "Import UserForm",
            [],
            None,
            "{source, frx?:base64}: text designer or explicit FRM/FRX CFB pair",
            has_doc,
            import_form
        ),
        cmd!(query "vba.forms", "UserForms", [], None, "{}: supported text and native designers", has_doc, forms),
        cmd!(query "vba.refreshBindings", "Refresh UserForm Bindings", [], None, "{}: update loaded controls from their bound cells", has_doc, |s,_|{vba::bindings::refresh(s)?;Ok(json!({}))}),
        cmd!(query "vba.formDiagnostics", "UserForm Import Diagnostics", [], None, "{}: unsupported native forms and import limitations", has_doc, diagnostics),
        cmd!(
            "vba.formEvent",
            "UserForm Event",
            [],
            None,
            "{form, control?, event: Click|Change|Initialize, value?, listIndex?, selected?}",
            has_doc,
            event
        ),
        cmd!(noundo "vba.hideForm", "Close UserForm", [], None, "{form}", has_doc, |s,p|vba::form_call(s,&json!({"form":p.get("form"),"op":"call","member":"hide"}))),
    ]
}

fn com_status(s: &mut Session, _: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(s.vba.com.status(s.doc()?.uid))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        Ok(json!({"enabled":false,"windows":false}))
    }
}
fn com_configure(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let uid = s.doc()?.uid;
        p.get("progIds").ok_or_else(|| bad("vba.com", "Explicit progIds are required; [] revokes"))?;
        let status = s.vba.com.configure(uid, p).map_err(|e| bad("vba.com", e.message))?;
        reset(s, &json!({}))?;
        Ok(status)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(bad("vba.com", "COM requires native Windows"))
    }
}
fn files_configure(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if s.vba.busy() {
            return Err(bad("vba.files", "Cannot change file authorization while VBA runs"));
        }
        let uid = s.doc()?.uid;
        s.vba.files.configure(uid, p).map_err(|(_, message)| bad("vba.files", message))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(bad("vba.files", "File I/O requires the native application"))
    }
}
fn files_status(s: &mut Session, _: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(s.vba.files.status(s.doc()?.uid))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        Ok(json!({"configured":false,"supported":false}))
    }
}
fn database_status(s: &mut Session, _: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(s.vba.ado.status(s.doc()?.uid))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        Ok(json!({"configured":false,"supported":false}))
    }
}
fn database(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = p.get("path").ok_or_else(|| bad("vba.database", "path is required; null revokes authorization"))?;
        let boolean = |key: &str| -> Result<bool> {
            p.get(key)
                .map(|v| v.as_bool().ok_or_else(|| bad("vba.database", format!("{key} must be a boolean"))))
                .transpose()
                .map(|v| v.unwrap_or(false))
        };
        let cap = if path.is_null() {
            None
        } else {
            Some(
                vba::ado::Capability::new(
                    path.as_str().ok_or_else(|| bad("vba.database", "path must be text or null"))?,
                    boolean("writable")?,
                    boolean("create")?,
                )
                .map_err(|e| bad("vba.database", e.message))?,
            )
        };
        let uid = s.doc()?.uid;
        reset(s, &json!({}))?;
        s.vba.ado.configure(uid, cap);
        database_status(s, &json!({}))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(bad("vba.database", "SQLite ADO requires the native application"))
    }
}

fn forms(s: &mut Session, _: &Json) -> Result<Json> {
    binary::load(s)?;
    vba::prepare(s)?;
    let uid = s.doc()?.uid;
    Ok(json!(s.vba.forms.iter().filter(|((doc, _), _)| *doc == uid).map(|(_, f)| &f.initial).collect::<Vec<_>>()))
}
fn diagnostics(s: &mut Session, _: &Json) -> Result<Json> {
    binary::load(s)?;
    let uid = s.doc()?.uid;
    Ok(
        json!({"unsupported":s.vba.form_errors.iter().filter(|((doc,_),_)|*doc==uid).map(|((_,name),reason)|json!({"name":name,"reason":reason})).collect::<Vec<_>>(),"warnings":s.vba.form_notes.get(&uid).cloned().unwrap_or(json!([]))}),
    )
}

fn enable(s: &mut Session, p: &Json) -> Result<Json> {
    let on = p.get("enabled").and_then(Json::as_bool).ok_or_else(|| bad("vba.enable", "`enabled` must be a boolean"))?;
    let d = s.doc()?;
    let (uid, project) = (d.uid, d.wb.vba_project.clone());
    if on {
        s.vba.approvals.insert(uid, project);
        s.vba.disabled.remove(&uid);
        #[cfg(not(target_arch = "wasm32"))]
        events::queue_open(s)?;
    } else {
        s.vba.closing.remove(&uid);
        s.vba.approvals.remove(&uid);
        s.vba.disabled.insert(uid);
        s.vba.runtime.remove(&uid);
        s.vba.debug_console.remove(&uid);
        s.vba.debug_history.remove(&uid);
        reset(s, &json!({}))?;
    }
    Ok(json!({"enabled":vba::enabled(s)}))
}

fn allowed(s: &Session) -> Result<()> {
    if vba::enabled(s) { Ok(()) } else { Err(bad("vba.run", "VBA macros are disabled. Enable Content for this workbook first.")) }
}

fn debug(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        debugger::command(s, p)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(EngineError::Other("VBA debugging requires the native application".into()))
    }
}

fn start(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime::start(s, p)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(EngineError::Other("VBA execution requires the native application".into()))
    }
}
fn poll(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime::poll(s, p)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Ok(json!({"running":false}))
    }
}
fn cancel(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime::cancel(s, p)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Ok(json!({"running":false}))
    }
}

fn reset(s: &mut Session, _: &Json) -> Result<Json> {
    let uid = s.doc()?.uid;
    #[cfg(not(target_arch = "wasm32"))]
    s.vba.files.reset(uid);
    s.vba.runtime.remove(&uid);
    #[cfg(not(target_arch = "wasm32"))]
    s.vba.ado.reset(uid);
    #[cfg(not(target_arch = "wasm32"))]
    s.vba.com.reset(uid);
    s.vba.modal.clear();
    for ((doc, _), form) in &mut s.vba.forms {
        if *doc == uid {
            form.definition = form.initial.clone();
            form.initialized = false;
            form.visible = false;
            form.bindings.clear();
            form.seen = Default::default();
            form.events.clear();
        }
    }
    Ok(json!({"reset":true}))
}

fn save_module(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").ok_or_else(|| bad("vba.saveModule", "missing name"))?;
    let source = str_param(p, "source").filter(|t| t.len() <= 1 << 20).ok_or_else(|| bad("vba.saveModule", "source is missing or exceeds 1 MiB"))?;
    let kind = p.get("kind").and_then(Json::as_str);
    if kind.is_some_and(|kind| !matches!(kind, "class" | "document" | "standard")) {
        return Err(bad("vba.saveModule", "invalid module kind"));
    }
    s.grouped("Save VBA module", |s| {
        if kind == Some("document") {
            events::bind(s, p, name)?;
        }
        request(s, "macros/saveModule", json!({"name":name,"source":source,"kind":kind}))
    })
}

fn delete_module(s: &mut Session, p: &Json) -> Result<Json> {
    let name =
        str_param(p, "name").filter(|n| gridcraft_vba_bridge::forms::identifier(n)).ok_or_else(|| bad("vba.deleteModule", "invalid module name"))?;
    let uid = s.doc()?.uid;
    if s.vba.busy() || s.vba.forms.iter().any(|((doc, _), form)| *doc == uid && form.visible) {
        return Err(bad("vba.deleteModule", "Stop VBA execution and close visible forms before deleting modules"));
    }
    if crate::cmd::stash::get(&s.doc()?.wb, &format!("vbaform_{}", name.to_ascii_lowercase())).is_some() {
        return Err(bad("vba.deleteModule", "Deleting UserForm designers is not supported"));
    }
    let forms = request(s, "macros/forms", json!({}))?;
    if ["forms", "unsupported"].iter().any(|key| {
        forms
            .get(key)
            .and_then(Json::as_array)
            .is_some_and(|rows| rows.iter().any(|row| row.get("name").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name))))
    }) {
        return Err(bad("vba.deleteModule", "Deleting UserForm designers is not supported"));
    }
    let out = s.grouped("Delete VBA module", |s| request(s, "macros/deleteModule", json!({"name":name})))?;
    reset(s, &json!({}))?;
    Ok(out)
}

fn run(s: &mut Session, p: &Json) -> Result<Json> {
    allowed(s)?;
    let name = str_param(p, "name").ok_or_else(|| bad("vba.run", "missing name"))?;
    binary::load(s)?;
    let forms = vba::prepare(s)?;
    let old = s.vba.forms.clone();
    let uid = s.doc()?.uid;
    let result = s.grouped("VBA macro", |s| request(s, "macros/run", json!({"name":name,"forms":forms})));
    if result.is_err() {
        s.vba.forms = old;
    }
    #[cfg(not(target_arch = "wasm32"))]
    workbook::complete(s, uid, result.is_ok())?;
    result
}

fn import_form(s: &mut Session, p: &Json) -> Result<Json> {
    let source = str_param(p, "source").ok_or_else(|| bad("vba.importForm", "missing source"))?;
    if p.get("frx").is_some() {
        return binary::import(s, p);
    }
    let form = vba::Form::parse(source).map_err(EngineError::Other)?;
    let mut defs = vba::definitions(s)?;
    defs.retain(|f| !f.name.eq_ignore_ascii_case(&form.name));
    if defs.len() >= 32 {
        return Err(bad("vba.importForm", "limit of 32 forms"));
    }
    s.grouped("Import UserForm", |s| {
        let r = request(s, "macros/saveModule", json!({"name":form.name,"source":form.source,"kind":"class"}))?;
        if r.get("compileError").is_some() {
            return Err(EngineError::Other(format!("UserForm compile error: {r}")));
        }
        super::edit(s, |cx| super::stash::set(&mut cx.wb, &format!("vbaform_{}", form.name.to_ascii_lowercase()), source))?;
        Ok(json!({"name":form.name,"controls":form.controls.len(),"mode":"modeless"}))
    })?;
    let uid = s.doc()?.uid;
    s.vba.forms.remove(&(uid, form.name.to_ascii_lowercase()));
    Ok(json!({"name":form.name}))
}

fn event(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(not(target_arch = "wasm32"))]
    if s.vba.running.is_some() {
        return runtime::event(s, p);
    }
    allowed(s)?;
    let form = str_param(p, "form").ok_or_else(|| bad("vba.formEvent", "missing form"))?;
    let ev = str_param(p, "event")
        .filter(|e| matches!(*e, "Click" | "Change" | "Initialize" | "Activate" | "QueryClose" | "Terminate"))
        .ok_or_else(|| bad("vba.formEvent", "unsupported event"))?;
    binary::load(s)?;
    let forms = vba::prepare(s)?;
    let uid = s.doc()?.uid;
    let open = s.vba.forms.get(&(uid, form.to_ascii_lowercase())).ok_or_else(|| bad("vba.formEvent", "unknown form"))?;
    let control = str_param(p, "control");
    let mut old_selection = None;
    if let Some(name) = control {
        let c = open.definition.controls.iter().find(|c| c.name.eq_ignore_ascii_case(name)).ok_or_else(|| bad("vba.formEvent", "unknown control"))?;
        if c.kind == "MultiPage" {
            old_selection = Some((c.value.as_i64().unwrap_or(-1) as i32, Default::default()));
        }
        if matches!(c.kind.as_str(), "ListBox" | "ComboBox") {
            old_selection = Some((c.list.index, c.list.selected.clone()));
        }
        if !open.visible || !open.definition.interactive(name) {
            return Err(bad("vba.formEvent", "control is not interactive"));
        }
    }
    let procedure = match control {
        Some(c) => format!("{c}_{ev}"),
        None => format!("UserForm_{ev}"),
    };
    let old = s.vba.forms.clone();
    let r = s.grouped("UserForm event", |s| {
        if let Some(text) = p.get("text") {
            vba::form_call(s,&json!({"form":form,"control":control,"op":"set","member":"text","value":text}))?;
        } else if let Some(index) = p.get("listIndex") {
            vba::form_call(s, &json!({"form":form,"control":control,"op":"select","member":"rows","args":[index],"value":p.get("selected").ok_or_else(|| bad("vba.formEvent", "missing selected rows"))?}))?;
        } else if let Some(value) = p.get("value") {
            vba::form_call(s, &json!({"form":form,"control":control,"op":"set","member":"value","value":value}))?;
        }
        let changed = old_selection.as_ref().is_some_and(|old| {
            s.vba.forms.get(&(uid, form.to_ascii_lowercase())).and_then(|f| f.definition.controls.iter().find(|c| control.is_some_and(|name| c.name.eq_ignore_ascii_case(name))))
                .is_some_and(|c| if c.kind == "MultiPage" { c.value.as_i64() != Some(old.0 as i64) } else { c.list.index != old.0 || c.list.selected != old.1 })
        });
        let before = if ev == "Click" && changed { control.map(|c| format!("{form}.{c}_Change")) } else { None };
        request(s, "macros/runEvent", json!({"name":format!("{form}.{procedure}"),"before":before,"forms":forms,"close":ev=="QueryClose","form":form}))
    });
    if r.is_err() {
        s.vba.forms = old;
    }
    #[cfg(not(target_arch = "wasm32"))]
    workbook::complete(s, uid, r.is_ok())?;
    r
}

fn request(s: &mut Session, method: &str, mut params: Json) -> Result<Json> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, method, &mut params);
        Err(EngineError::Other("VBA execution requires the native application".into()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let executable =
            s.vba.executable.clone().or_else(|| std::env::var_os("GRIDCRAFT_VBA_EXECUTABLE").map(Into::into)).unwrap_or_else(|| "craft-vba".into());
        let persistent = matches!(method, "macros/run" | "macros/runEvent" | "macros/runDocumentEvents");
        if persistent {
            params["context"] = events::context(s)?;
        }
        let uid = s.doc()?.uid;
        let project = s.doc()?.wb.vba_project.clone();
        if persistent {
            params["persistState"] = json!(true);
            params["runtime"] = vba::runtime_state(s);
        }
        let old = vba::runtime_state(s);
        if persistent {
            s.vba.ado.collect(uid, &old);
            s.vba.com.collect(uid, &old);
        }
        if persistent {
            s.vba.books.event_stack.push(uid);
        }
        let completed = (|| -> Result<Json> {
            let mut result = gridcraft_vba_bridge::process::request(&executable, method, params, |method, params| {
                host(s, method, &params).map_err(|e| e.to_string())
            })
            .map_err(EngineError::Other)?;
            if persistent {
                let state = result
                    .as_object_mut()
                    .and_then(|r| r.remove("runtime"))
                    .ok_or_else(|| bad(method, "interpreter did not return runtime state"))?;
                if serde_json::to_vec(&state).map_err(|e| EngineError::Other(e.to_string()))?.len() > 4 << 20
                    || state.get("version").and_then(Json::as_u64) != Some(22)
                {
                    return Err(bad(method, "invalid or oversized runtime checkpoint"));
                }
                let state = vba::pin_runtime(s, state)?;
                s.vba.ado.collect(uid, &state);
                s.vba.com.collect(uid, &state);
                s.vba.runtime.insert(uid, (project, state));
            }
            Ok(result)
        })();
        if persistent {
            s.vba.books.event_stack.pop();
        }
        if persistent && completed.is_err() {
            s.vba.ado.abort(uid);
            s.vba.ado.collect(uid, &old);
            s.vba.com.collect(uid, &old);
        }
        completed
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host(s: &mut Session, method: &str, p: &Json) -> Result<Json> {
    match method {
        "host/vbaProject/get" => {
            let project = s.doc()?.wb.vba_project.as_ref();
            if project.is_some_and(|b| b.len() > 8 << 20) {
                return Err(bad(method, "VBA execution project exceeds 8 MiB; original bytes are preserved"));
            }
            Ok(json!({"base64":project.map(|b|crate::io::base64_encode(b))}))
        }
        "host/vbaProject/set" => {
            let b64 = p
                .get("base64")
                .and_then(Json::as_str)
                .filter(|b| b.len() <= 24 << 20)
                .ok_or_else(|| bad(method, "invalid or oversized VBA project"))?;
            let bytes = crate::io::base64_decode(b64).ok_or_else(|| bad(method, "invalid base64"))?;
            super::edit(s, |cx| {
                cx.wb.vba_project = Some(Arc::new(bytes));
                Ok(json!({}))
            })
        }
        "host/workbooks" => books::call(s, p),
        "host/sync" if p.get("book").is_some() => books::sync(s, p),
        "host/sync" => sync_actions(s, p, true),
        "host/userform" if p.get("op").and_then(Json::as_str) == Some("await") => {
            Err(bad(method, "modal UserForms require vba.start and cooperative UI polling"))
        }
        "host/userform" => vba::form_call(s, p),
        #[cfg(not(target_arch = "wasm32"))]
        "host/file" => {
            allowed(s)?;
            let uid = s.doc()?.uid;
            Ok(s.vba.files.call(uid, p))
        }
        #[cfg(not(target_arch = "wasm32"))]
        "host/com" => {
            allowed(s)?;
            let uid = s.doc()?.uid;
            Ok(s.vba.com.call(uid, p))
        }
        #[cfg(not(target_arch = "wasm32"))]
        "host/ado" => {
            if p.get("op").and_then(Json::as_str) == Some("create") {
                let kind = p.get("kind").and_then(Json::as_str).unwrap_or("");
                let name = match kind {
                    "connection" => "ADODB.Connection",
                    "recordset" => "ADODB.Recordset",
                    "command" => "ADODB.Command",
                    "parameter" => "ADODB.Parameter",
                    _ => "",
                };
                let name = p.get("progid").and_then(Json::as_str).filter(|name| name.to_ascii_lowercase().starts_with("adodb.")).unwrap_or(name);
                let uid = s.doc()?.uid;
                if s.vba.com.authorized(uid, name) {
                    allowed(s)?;
                    return Ok(s.vba.com.call(uid, &json!({"op":"create","progid":name})));
                }
            }
            allowed(s)?;
            let uid = s.doc()?.uid;
            Ok(s.vba.ado.call(uid, p))
        }
        "host/log" => {
            let uid = s.doc()?.uid;
            let text = p.get("text").and_then(Json::as_str).unwrap_or_default().chars().take(512).collect();
            let console = s.vba.debug_console.entry(uid).or_default();
            if console.len() >= 32 {
                console.remove(0);
            }
            console.push(text);
            Ok(json!({}))
        }
        "host/message" => {
            let text = p.get("text").and_then(Json::as_str).unwrap_or("").chars().take(4000).collect();
            s.ui_requests.push(UiRequest::Message(text));
            Ok(json!({"result":1}))
        }
        _ => Err(bad(method, "unsupported VBA host request")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_actions(s: &mut Session, p: &Json, events_enabled: bool) -> Result<Json> {
    let actions = p.get("actions").and_then(Json::as_array).filter(|a| a.len() <= 1000).ok_or_else(|| bad("host/sync", "invalid action batch"))?;
    let mut results = Vec::new();
    let mut events = if events_enabled { vba::bindings::take_events(s)? } else { Vec::new() };
    let mut bytes = 0usize;
    for a in actions {
        let plan = Some(events_changes::before_action(s, a)?);
        let result = action(s, a)?;
        if a.get("op").and_then(Json::as_str) == Some("call") && matches!(a.get("method").and_then(Json::as_str), Some("activate" | "select")) {
            books::note_activation(s);
        }
        if let Some(plan) = plan {
            events.extend(plan.after(s, &result)?);
        }
        bytes = bytes.saturating_add(serde_json::to_vec(&result).map_err(|e| bad("host/sync", e.to_string()))?.len());
        if bytes > 12 << 20 {
            return Err(bad("host/sync", "host response exceeds 12 MiB"));
        }
        results.push(result);
    }
    if !events_enabled {
        books::deliver(s, std::mem::take(&mut events))?;
    } else {
        events.extend(books::take_events(s));
    }
    Ok(json!({"results":results,"events":events,"eventsEnabled":books::enabled(s)}))
}

#[cfg(any(not(target_arch = "wasm32"), test))]
#[derive(Clone, Copy)]
enum Target {
    Workbook,
    Sheets,
    Sheet(usize),
    Range(usize, RangeRef),
    Format(usize, RangeRef, formatting::Part),
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn target(s: &Session, path: &Json) -> Result<Target> {
    let steps = path.as_array().filter(|a| a.len() <= 10).ok_or_else(|| bad("host/sync", "invalid object path"))?;
    if steps.first() != Some(&json!({"p":"workbook"})) {
        return Err(bad("host/sync", "only workbook objects are allowed"));
    }
    let wb = &s.doc()?.wb;
    let mut target = Target::Workbook;
    for step in steps.iter().skip(1) {
        let args = step.get("a").and_then(Json::as_array);
        let first = args.and_then(|a| a.first());
        target = match (target, step.get("p").and_then(Json::as_str), step.get("m").and_then(Json::as_str)) {
            (Target::Workbook, Some("worksheets"), _) => Target::Sheets,
            (Target::Sheets, _, Some("getActiveWorksheet")) => Target::Sheet(wb.active_sheet()),
            (Target::Sheets, _, Some("getItem")) => {
                let index = match first {
                    Some(Json::String(name)) => wb.sheets.iter().position(|sh| sh.name.eq_ignore_ascii_case(name)),
                    Some(n) => n.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < wb.sheets.len()),
                    _ => None,
                }
                .ok_or_else(|| bad("host/sync", "ItemNotFound: worksheet"))?;
                Target::Sheet(index)
            }
            (Target::Sheet(si), _, Some("getRange")) => {
                let r = first
                    .and_then(Json::as_str)
                    .and_then(RangeRef::parse)
                    .filter(|r| r.start.is_valid() && r.end.is_valid())
                    .ok_or_else(|| bad("host/sync", "invalid cell range"))?;
                Target::Range(si, r)
            }
            (Target::Sheet(si), _, Some("getUsedRange")) => {
                Target::Range(si, wb.sheet(si).and_then(|sh| sh.used_range()).unwrap_or(RangeRef::cell(CellRef::new(0, 0))))
            }
            (Target::Range(si, r), Some("format"), _) => Target::Format(si, r, formatting::Part::Format),
            (Target::Format(si, r, formatting::Part::Format), Some("font"), _) => Target::Format(si, r, formatting::Part::Font),
            (Target::Format(si, r, formatting::Part::Format), Some("fill"), _) => Target::Format(si, r, formatting::Part::Fill),
            (Target::Format(si, r, formatting::Part::Format), _, Some("getBorders")) => {
                let index = match first {
                    Some(Json::Null) => None,
                    Some(v) => Some(
                        v.as_u64()
                            .and_then(|n| u8::try_from(n).ok())
                            .filter(|n| (5..=12).contains(n))
                            .ok_or_else(|| bad("host/sync", "invalid border index"))?,
                    ),
                    None => return Err(bad("host/sync", "missing border index")),
                };
                Target::Format(si, r, formatting::Part::Border(index))
            }
            (Target::Workbook, _, Some("getSelectedRange")) => Target::Range(wb.active_sheet(), s.doc()?.selection.current()),
            _ => return Err(bad("host/sync", "unsupported object path")),
        };
    }
    Ok(target)
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn action(s: &mut Session, a: &Json) -> Result<Json> {
    let t = target(s, a.get("path").unwrap_or(&Json::Null))?;
    match a.get("op").and_then(Json::as_str) {
        Some("load") => load(s, t, a.get("props").unwrap_or(&Json::Null)),
        Some("set") => match (t, a.get("prop").and_then(Json::as_str)) {
            #[cfg(not(target_arch = "wasm32"))]
            (Target::Workbook, Some("saved")) => {
                workbook::mark(s, a.get("value").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "Saved requires boolean"))?)
            }
            (Target::Sheet(si), Some("visible")) => sheet_objects::visible(s, si, a.get("value").unwrap_or(&Json::Null)),
            (Target::Range(si, r), Some("mergeCells")) => {
                let merge = a.get("value").and_then(Json::as_bool).ok_or_else(|| bad("host/sync", "expected boolean"))?;
                range_ops::merge(s, si, r, if merge { "merge" } else { "unmerge" }, &json!([]))
            }
            (Target::Range(si, r), Some("values" | "formulas")) => {
                if r.count() > 1_000_000 {
                    return Err(bad("host/sync", "range exceeds one million cells"));
                }
                let value = a.get("value").cloned().unwrap_or(Json::Null);
                let values = if value.is_array() {
                    value
                } else {
                    json!((0..r.height()).map(|_| (0..r.width()).map(|_| value.clone()).collect::<Vec<_>>()).collect::<Vec<_>>())
                };
                let rows = values.as_array().ok_or_else(|| bad("host/sync", "invalid values"))?;
                if rows.len() != r.height() as usize || rows.iter().any(|row| row.as_array().is_none_or(|cols| cols.len() != r.width() as usize)) {
                    return Err(bad("host/sync", "value shape does not match range"));
                }
                s.execute("range.setValues", json!({"sheet":si,"range":r.a1(),"values":values,"parse":false}))
            }
            (Target::Sheet(si), Some("name")) => s.execute("sheet.rename", json!({"sheet":si,"name":a.get("value")})),
            (_, Some(prop)) => formatting::set(s, t, prop, a.get("value").unwrap_or(&Json::Null)),
            _ => Err(bad("host/sync", "unsupported property assignment")),
        },
        Some("call") => match (t, a.get("method").and_then(Json::as_str)) {
            (Target::Sheet(si), Some("calculate")) => {
                if a.get("args") != Some(&json!([])) {
                    return Err(bad("host/sync", "Calculate takes no arguments"));
                }
                s.execute("formulas.calculateSheet", json!({"sheet":si}))
            }
            (Target::Range(si, range), Some("calculate")) => {
                if a.get("args") != Some(&json!([])) {
                    return Err(bad("host/sync", "Calculate takes no arguments"));
                }
                s.execute("formulas.calculateRange", json!({"sheet":si,"range":range.a1()}))
            }
            #[cfg(not(target_arch = "wasm32"))]
            (target @ (Target::Workbook | Target::Sheet(_) | Target::Range(..)), Some("printout")) => {
                printing::print(s, target, a.get("args").unwrap_or(&Json::Null))
            }
            (Target::Sheet(si), Some("pagesetup")) => printing::page_setup(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Workbook, Some("palette")) => palette::call(s, a.get("args").unwrap_or(&Json::Null)),
            (Target::Workbook, Some("pivots")) => pivots::workbook_call(s, a.get("args").unwrap_or(&Json::Null)),
            #[cfg(not(target_arch = "wasm32"))]
            (Target::Workbook, Some(method @ ("save" | "saveas" | "close"))) => workbook::call(s, method, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some(method @ ("copy" | "move" | "protect" | "unprotect"))) => {
                sheet_objects::call(s, si, method, a.get("args").unwrap_or(&Json::Null))
            }
            (Target::Workbook, Some(method @ ("namesList" | "nameResolve" | "namePut" | "nameDelete"))) => {
                objects_v31::names(s, method, a.get("args").unwrap_or(&Json::Null))
            }
            (Target::Sheet(si), Some(method @ ("filterInfo" | "showalldata" | "reapplyfilter" | "removeautofilter"))) => {
                objects_v31::filters(s, si, method, a.get("args").unwrap_or(&Json::Null))
            }
            (Target::Sheet(si), Some("shapes")) => shapes::call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some("charts")) => charts::call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some("conditionalFormats")) => conditional_formats::call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some("cellFeatures")) => cell_features::call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some("pivots")) => pivots::sheet_call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Sheet(si), Some("tables")) => tables::call(s, si, a.get("args").unwrap_or(&Json::Null)),
            (Target::Workbook, Some("evaluate")) => {
                let formula = a
                    .get("args")
                    .and_then(Json::as_array)
                    .filter(|a| a.len() == 1)
                    .and_then(|a| a.first())
                    .and_then(Json::as_str)
                    .filter(|s| s.len() <= 65_536)
                    .ok_or_else(|| bad("host/sync", "invalid formula"))?;
                s.execute("formulas.evaluate", json!({"formula":formula}))
            }
            (
                Target::Range(si, r),
                Some(
                    method @ ("find" | "sort" | "autofilter" | "copy" | "cut" | "pastespecial" | "insert" | "delete" | "size" | "autofit"
                    | "specialcells" | "currentregion"),
                ),
            ) => range_commands::call(s, si, r, method, a.get("args").unwrap_or(&Json::Null)),
            (Target::Range(si, r), Some(method @ ("merge" | "unmerge"))) => range_ops::merge(s, si, r, method, a.get("args").unwrap_or(&json!([]))),
            (Target::Sheets, Some("add")) => {
                let name = a
                    .get("args")
                    .and_then(Json::as_array)
                    .filter(|args| args.len() == 1)
                    .and_then(|args| args.first())
                    .and_then(Json::as_str)
                    .ok_or_else(|| bad("host/sync", "expected a worksheet name"))?;
                let before = s.doc()?.wb.active_sheet();
                s.execute("home.insertSheet", json!({"name": name, "before": before}))
            }
            (Target::Sheet(si), Some("activate" | "select")) => s.execute("sheet.activate", json!({"sheet":si})),
            (Target::Sheet(si), Some("delete")) => {
                let uid = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.uid.get();
                s.execute("home.deleteSheet", json!({"sheet":si}))?;
                Ok(json!({"sheetUid":uid}))
            }
            (Target::Range(si, r), Some("clear")) => {
                let mode = a.get("args").and_then(Json::as_array).and_then(|a| a.first()).and_then(Json::as_str).unwrap_or("All");
                let command = match mode {
                    "Contents" => "edit.clearContents",
                    "Formats" => "edit.clearFormats",
                    "All" => "edit.clearAll",
                    _ => return Err(bad("host/sync", "invalid clear mode")),
                };
                s.execute(command, json!({"sheet":si,"range":r.a1()}))
            }
            (Target::Range(si, r), Some("select")) => {
                s.execute("sheet.activate", json!({"sheet":si}))?;
                s.execute("selection.set", json!({"range":r.a1()}))
            }
            _ => Err(bad("host/sync", "unsupported object method")),
        },
        _ => Err(bad("host/sync", "unknown object action")),
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn load(s: &Session, t: Target, props: &Json) -> Result<Json> {
    let props = props.as_array().filter(|p| p.len() <= 16).ok_or_else(|| bad("host/sync", "invalid load properties"))?;
    let d = s.doc()?;
    let wb = &d.wb;
    let mut out = serde_json::Map::new();
    let mut budget = 8usize << 20;
    for prop in props {
        let p = prop.as_str().ok_or_else(|| bad("host/sync", "invalid property"))?;
        let value = match (t, p) {
            #[cfg(not(target_arch = "wasm32"))]
            (Target::Workbook, "name" | "saved" | "fullname" | "path" | "readonly") => workbook::load(s, p)?,
            (Target::Sheet(si), "visible" | "protectcontents" | "autofiltermode" | "filtermode") => sheet_objects::load(s, si, p)?,
            (Target::Sheets, "items") => json!(wb.sheets.iter().map(|sh| json!({"name":sh.name})).collect::<Vec<_>>()),
            (Target::Sheet(si), "name") => json!(wb.sheet(si).ok_or(EngineError::NoDocument)?.name),
            (Target::Sheet(si), "position") => json!(si),
            (Target::Range(si, r), "address") => json!(format!("{}!{}", quote_sheet(&wb.sheet(si).ok_or(EngineError::NoDocument)?.name), r.a1())),
            (Target::Range(si, r), "hasFormula") => {
                let sheet = wb.sheet(si).ok_or(EngineError::NoDocument)?;
                let n = sheet.cells.iter_range(r).filter(|(_, cell)| cell.formula.is_some()).count() as u64;
                if n == 0 {
                    json!(false)
                } else if n == r.count() {
                    json!(true)
                } else {
                    Json::Null
                }
            }
            (Target::Range(si, r), "mergeArea" | "mergeCells") => range_ops::load(s, si, r, p)?,
            (Target::Range(si, r), "rowheight" | "columnwidth" | "height" | "width") => range_query::size(s, si, r, p)?,
            (Target::Range(si, r), "wrapText" | "horizontalAlignment" | "verticalAlignment" | "locked" | "formulaHidden") => {
                formatting::load(s, si, r, formatting::Part::Format, p)?
            }
            (Target::Range(si, _), "isNullObject") => json!(wb.sheet(si).is_none_or(|sh| sh.used_range().is_none())),
            (Target::Range(_, r), "rowIndex") => json!(r.start.row),
            (Target::Range(_, r), "columnIndex") => json!(r.start.col),
            (Target::Range(_, r), "rowCount") => json!(r.height()),
            (Target::Range(_, r), "columnCount") => json!(r.width()),
            (Target::Range(si, r), "values" | "formulas" | "text" | "numberFormat") => {
                if r.count() > 1_000_000 {
                    return Err(bad("host/sync", "range exceeds one million cells"));
                }
                let sh = wb.sheet(si).ok_or(EngineError::NoDocument)?;
                // Bound escaped JSON before cloning strings or building a dense response.
                for at in r.iter() {
                    let cost = match p {
                        "numberFormat" => wb.styles.get(sh.style_id(at)).num_fmt.as_str().len().saturating_mul(6).saturating_add(32),
                        "formulas" => sh.cell(at).and_then(|c| c.formula.as_ref()).map_or(32, |f| f.text.len().saturating_mul(6).saturating_add(32)),
                        "text" => crate::display::cell_text(wb, sh, at).len().saturating_mul(6).saturating_add(32),
                        _ => match sh.value_ref(at) {
                            Some(gridcraft_core::Value::Text(t)) => t.len().saturating_mul(6).saturating_add(32),
                            Some(gridcraft_core::Value::Array(_)) => return Err(bad("host/sync", "nested array cell values are unsupported")),
                            _ => 32,
                        },
                    };
                    budget = budget.checked_sub(cost).ok_or_else(|| bad("host/sync", "range response exceeds 8 MiB; read a smaller range"))?;
                }
                let rows: Vec<Vec<Json>> = (r.start.row..=r.end.row)
                    .map(|row| {
                        (r.start.col..=r.end.col)
                            .map(|col| {
                                let at = CellRef::new(row, col);
                                if p == "numberFormat" {
                                    json!(wb.styles.get(sh.style_id(at)).num_fmt.as_str())
                                } else if p == "text" {
                                    json!(crate::display::cell_text(wb, sh, at))
                                } else if p == "formulas" {
                                    sh.cell(at).and_then(|c| c.formula.as_ref()).map(|f| json!(format!("={}", f.text))).unwrap_or(Json::Null)
                                } else {
                                    super::inspect::value_json(&sh.value(at))
                                }
                            })
                            .collect()
                    })
                    .collect();
                json!(rows)
            }
            (Target::Format(si, r, part), _) => formatting::load(s, si, r, part, p)?,
            _ => return Err(bad("host/sync", format!("unsupported load property: {p}"))),
        };
        out.insert(p.into(), value);
    }
    Ok(Json::Object(out))
}

#[cfg(test)]
mod tests;
