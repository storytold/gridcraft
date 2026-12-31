//! Native designer discovery is read-only and cached against the exact project bytes.
use super::{bad, request};
use crate::{EngineError, Result, Session, vba};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

pub(super) fn load(s: &mut Session) -> Result<()> {
    let uid = s.doc()?.uid;
    let project = s.doc()?.wb.vba_project.clone();
    let text = vba::definitions(s)?;
    let text_names: BTreeSet<_> = text.iter().map(|f| f.name.to_ascii_lowercase()).collect();
    if s.vba.binary_projects.get(&uid) == Some(&project) && s.vba.binary_overrides.get(&uid) == Some(&text_names) {
        return Ok(());
    }
    let report = if project.is_some() { request(s, "macros/forms", json!({}))? } else { json!({"forms":[],"unsupported":[]}) };
    let forms = report.get("forms").and_then(Json::as_array).ok_or_else(|| bad("vba.forms", "invalid native form inventory"))?;
    let errors = report.get("unsupported").and_then(Json::as_array).ok_or_else(|| bad("vba.forms", "invalid native form diagnostics"))?;
    if forms.len().saturating_add(errors.len()) > 32 {
        return Err(bad("vba.forms", "more than 32 binary forms"));
    }
    let mut names = text_names.clone();
    let mut binary_names = BTreeSet::new();
    let mut definitions = Vec::new();
    let mut diagnostics = Vec::new();
    let mut notes = Vec::new();
    let mut bytes = text.iter().map(form_bytes).sum::<usize>();
    for raw in forms {
        let f = vba::Form::from_binary(raw).map_err(EngineError::Other)?;
        let key = f.name.to_ascii_lowercase();
        if !binary_names.insert(key.clone()) {
            return Err(bad("vba.forms", "duplicate binary form name"));
        }
        names.insert(key.clone());
        if text_names.contains(&key) {
            notes.push(json!({"name":f.name,"warning":"The imported text designer overrides the preserved binary designer."}));
            continue;
        }
        bytes = bytes.saturating_add(form_bytes(&f));
        if bytes > 4 << 20 {
            return Err(bad("vba.forms", "form state exceeds 4 MiB"));
        }
        notes.push(json!({"name":f.name,"warning":"Experimental native import: layout and basic control state only; fonts, colors, borders, tab order and accelerators use defaults. Locked controls are disabled."}));
        definitions.push(f);
    }
    for raw in errors {
        let name = raw
            .get("name")
            .and_then(Json::as_str)
            .filter(|n| gridcraft_vba_bridge::forms::identifier(n))
            .ok_or_else(|| bad("vba.forms", "invalid unsupported form name"))?;
        let reason =
            raw.get("reason").and_then(Json::as_str).filter(|s| s.len() <= 4096).ok_or_else(|| bad("vba.forms", "invalid form diagnostic"))?;
        let key = name.to_ascii_lowercase();
        if !binary_names.insert(key.clone()) {
            return Err(bad("vba.forms", "duplicate binary form diagnostic"));
        }
        names.insert(key.clone());
        if !text_names.contains(&key) {
            diagnostics.push((key, reason.to_string()));
        }
    }
    if names.len() > 32 {
        return Err(bad("vba.forms", "more than 32 combined forms"));
    }
    // Publish only after every descriptor has passed validation.
    s.vba.forms.retain(|key, _| key.0 != uid || !s.vba.binary_names.contains(key));
    s.vba.binary_names.retain(|(doc, _)| *doc != uid);
    s.vba.form_errors.retain(|(doc, _), _| *doc != uid);
    for f in definitions {
        let key = (uid, f.name.to_ascii_lowercase());
        s.vba.binary_names.insert(key.clone());
        s.vba.forms.insert(
            key,
            vba::OpenForm {
                initial: f.clone(),
                definition: f,
                visible: false,
                initialized: false,
                bindings: Default::default(),
                seen: Default::default(),
                events: Vec::new(),
            },
        );
    }
    for (name, reason) in diagnostics {
        s.vba.form_errors.insert((uid, name), reason);
    }
    s.vba.form_notes.insert(uid, Json::Array(notes));
    s.vba.binary_projects.insert(uid, project);
    s.vba.binary_overrides.insert(uid, text_names);
    Ok(())
}
fn form_bytes(f: &vba::Form) -> usize {
    f.caption.len()
        + f.controls
            .iter()
            .map(|c| {
                c.parent.as_ref().map(String::len).unwrap_or(0) + c.caption.len() + c.value.as_str().map(str::len).unwrap_or(32) + c.list.bytes()
            })
            .sum::<usize>()
}

/// Explicit binary import uses the same descriptor validation as workbook discovery.
/// Grouping rolls workbook changes back if any host-side validation fails.
pub(super) fn import(s: &mut Session, params: &Json) -> Result<Json> {
    let source =
        params.get("source").and_then(Json::as_str).filter(|s| s.len() <= 1 << 20).ok_or_else(|| bad("vba.importForm", "invalid FRM source"))?;
    let frx = params
        .get("frx")
        .and_then(Json::as_str)
        .filter(|s| s.len() <= 12 << 20)
        .ok_or_else(|| bad("vba.importForm", "invalid or oversized FRX base64"))?;
    s.grouped("Import binary UserForm", |s| {
        let raw = request(s, "macros/importForm", json!({"source":source,"frx":frx}))?;
        let form = vba::Form::from_binary(&raw).map_err(EngineError::Other)?;
        load(s)?;
        Ok(json!({"name":form.name,"controls":form.controls.len(),"binary":true}))
    })
}
