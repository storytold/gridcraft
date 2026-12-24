//! Native live-stack debugger commands. A pause retains the worker and its undo group.
use super::{bad, request};
use crate::{Result, Session};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

pub(super) type Locations = BTreeSet<(String, u32)>;
fn point(p: &Json) -> Result<(String, u32)> {
    let module =
        p.get("module").and_then(Json::as_str).filter(|s| !s.is_empty() && s.len() <= 31).ok_or_else(|| bad("vba.debug", "Invalid module"))?;
    let line = p.get("line").and_then(Json::as_u64).filter(|n| *n > 0 && *n <= 1_048_576).ok_or_else(|| bad("vba.debug", "Invalid line"))?;
    Ok((module.to_ascii_lowercase(), line as u32))
}
pub(super) fn validate(p: &Json, locations: &Locations) -> Result<()> {
    let points = p
        .get("breakpoints")
        .and_then(Json::as_array)
        .filter(|a| a.len() <= 256)
        .ok_or_else(|| bad("vba.debug", "Expected at most 256 breakpoints"))?;
    let mut seen = BTreeSet::new();
    for p in points {
        if !seen.insert(point(p)?) {
            return Err(bad("vba.debug", "Duplicate breakpoint"));
        }
        if p.get("condition").is_some_and(|v| !v.is_null() && !v.as_str().is_some_and(|s| s.len() <= 1024 && !s.contains(['\r', '\n', '\0']))) {
            return Err(bad("vba.debug", "Invalid condition"));
        }
        if p.get("hitCount").is_some_and(|v| !v.as_u64().is_some_and(|n| (1..=1_000_000).contains(&n))) {
            return Err(bad("vba.debug", "Invalid hit count"));
        }
        if p.get("enabled").is_some_and(|v| !v.is_boolean()) {
            return Err(bad("vba.debug", "Invalid Enabled"));
        }
        if !locations.contains(&point(p)?) {
            return Err(bad("vba.debug", "Breakpoint has no executable statement"));
        }
    }
    if p.get("breakOnError").is_some_and(|v| !v.as_str().is_some_and(|m| matches!(m, "none" | "unhandled" | "all"))) {
        return Err(bad("vba.debug", "Invalid breakOnError"));
    }
    if p.get("previewDepth").is_some_and(|v| v.as_u64().is_none_or(|n| n > 4)) {
        return Err(bad("vba.debug", "Inspection depth must be 0..4"));
    }
    if let Some(watches) = p.get("watches") {
        let w = watches.as_array().filter(|w| w.len() <= 64).ok_or_else(|| bad("vba.debug", "Expected at most 64 watches"))?;
        if w.iter().any(|w| !w.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 1024 && !s.contains(['\r', '\n', '\0']))) {
            return Err(bad("vba.debug", "Invalid watch expression"));
        }
    }
    if p.get("action").and_then(Json::as_str) == Some("runTo") && !locations.contains(&point(p)?) {
        return Err(bad("vba.debug", "Run to cursor requires an executable statement"));
    }
    Ok(())
}
pub(super) fn prepare(s: &mut Session, config: &Json) -> Result<Locations> {
    if config.get("stopOnEntry").and_then(Json::as_bool).is_none() {
        return Err(bad("vba.debug", "Missing stopOnEntry"));
    }
    let value = request(s, "macros/modules", json!({}))?;
    let mut locations = Locations::new();
    let modules =
        value.get("modules").and_then(Json::as_array).filter(|a| a.len() <= 256).ok_or_else(|| bad("vba.debug", "Invalid module inventory"))?;
    for m in modules {
        let name = m.get("name").and_then(Json::as_str).filter(|s| s.len() <= 31).ok_or_else(|| bad("vba.debug", "Invalid module name"))?;
        let lines = m.get("executableLines").and_then(Json::as_array).ok_or_else(|| bad("vba.debug", "Install the matching debugger interpreter"))?;
        if locations.len().saturating_add(lines.len()) > 200_000 {
            return Err(bad("vba.debug", "Too many debug locations"));
        }
        for line in lines {
            locations.insert(point(&json!({"module":name,"line":line}))?);
        }
    }
    validate(config, &locations)?;
    syntax(s, config)?;
    Ok(locations)
}

fn syntax(s: &mut Session, p: &Json) -> Result<()> {
    if p.get("breakpoints")
        .and_then(Json::as_array)
        .is_some_and(|a| a.iter().any(|p| p.get("condition").and_then(Json::as_str).is_some_and(|s| !s.trim().is_empty())))
    {
        request(s, "macros/debugValidate", p.clone())?;
    }
    Ok(())
}
pub(super) fn command(s: &mut Session, p: &Json) -> Result<Json> {
    let action = p.get("action").and_then(Json::as_str).ok_or_else(|| bad("vba.debug", "Missing action"))?;
    if action == "start" {
        return super::runtime::start(
            s,
            &json!({"name":p.get("name"),"debug":{"stopOnEntry":p.get("stopOnEntry").cloned().unwrap_or(json!(true)),"breakpoints":p.get("breakpoints").cloned().unwrap_or(json!([])),"watches":p.get("watches").cloned().unwrap_or(json!([])),"breakOnError":p.get("breakOnError").cloned().unwrap_or(json!("unhandled")),"previewDepth":p.get("previewDepth").cloned().unwrap_or(json!(0))}}),
        );
    }
    if action == "pause" {
        super::allowed(s)?;
        let r = s.vba.running.as_mut().filter(|r| r.debugging).ok_or_else(|| bad("vba.debug", "No active VBA debug run"))?;
        if r.debug_pause.is_none() {
            r.pause_requested = true;
        }
        return Ok(json!({"running":true,"paused":r.debug_pause.is_some(),"pauseRequested":r.pause_requested}));
    }
    if !matches!(action, "step" | "next" | "out" | "continue" | "runTo" | "inspect" | "immediate" | "setNext" | "retry") {
        return Err(bad("vba.debug", "Invalid action"));
    }
    super::allowed(s)?;
    let r = s.vba.running.as_ref().ok_or_else(|| bad("vba.debug", "No VBA macro is being debugged"))?;
    let pause = r.debug_pause.as_ref().ok_or_else(|| bad("vba.debug", "VBA is not paused"))?;
    let mut params = p.clone();
    if params.get("breakpoints").is_none() {
        params["breakpoints"] = r.debug_points.clone();
    }
    if params.get("watches").is_none() {
        params["watches"] = r.debug_watches.clone();
    }
    if let Some(f) = params.get("frame")
        && !f.as_u64().is_some_and(|i| {
            pause.params.get("frames").and_then(Json::as_array).is_some_and(|a| a.iter().any(|f| f.get("index").and_then(Json::as_u64) == Some(i)))
        })
    {
        return Err(bad("vba.debug", "Invalid stack frame"));
    }
    if action == "immediate"
        && !params.get("source").and_then(Json::as_str).is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024 && !s.contains(['\r', '\n', '\0']))
    {
        return Err(bad("vba.debug", "Immediate requires one line of at most 1024 bytes"));
    }
    if action == "setNext" {
        let (module, line) = point(&params)?;
        let top =
            pause.params.get("frames").and_then(Json::as_array).and_then(|f| f.first()).ok_or_else(|| bad("vba.debug", "Missing stack frame"))?;
        let frame = params.get("frame").unwrap_or(&pause.params["frame"]);
        if frame != &top["index"]
            || !top["module"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(&module))
            || !pause.params["setNextLines"].as_array().is_some_and(|ls| ls.iter().any(|v| v.as_u64() == Some(u64::from(line))))
        {
            return Err(bad("vba.debug", "Target is outside the active lexical block/top frame or is ambiguous"));
        }
    }
    if action == "retry" && !pause.params["fault"].is_object() {
        return Err(bad("vba.debug", "No failed statement to retry"));
    }
    validate(&params, &r.debug_locations)?;
    syntax(s, &params)?;
    let r = s.vba.running.as_mut().ok_or_else(|| bad("vba.debug", "VBA worker closed"))?;
    r.debug_points = params["breakpoints"].clone();
    r.debug_watches = params["watches"].clone();
    if let Some(call) = r.debug_pause.take() {
        call.respond(Ok(params));
    }
    Ok(json!({"running":true,"paused":false}))
}
pub fn state(s: &Session) -> Json {
    let console = s.active().and_then(|d| s.vba.debug_console.get(&d.uid)).cloned().unwrap_or_default();
    let immediate = s.active().and_then(|d| s.vba.debug_history.get(&d.uid)).cloned().unwrap_or(json!([]));
    let Some(r) = &s.vba.running else {
        return json!({"running":false,"paused":false,"console":console,"immediate":immediate});
    };
    json!({"running":true,"debugging":r.debugging,"paused":r.debug_pause.is_some(),"console":console,"immediate":immediate,"pauseRequested":r.pause_requested,"snapshot":r.debug_pause.as_ref().map(|c|&c.params)})
}
