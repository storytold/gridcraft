//! Design changes never replace an existing module's VBA source or a binary designer.
use super::{bad, binary, request, reset};
use crate::{EngineError, Result, Session, vba};
use serde_json::{Value as Json, json};

fn name(p: &Json) -> Result<&str> {
    p.get("name")
        .and_then(Json::as_str)
        .filter(|s| gridcraft_vba_bridge::forms::identifier(s))
        .ok_or_else(|| bad("vba.formDesign", "Invalid form name"))
}
pub(super) fn read(s: &mut Session, p: &Json) -> Result<Json> {
    let name = name(p)?;
    let source = crate::cmd::stash::get(&s.doc()?.wb, &format!("vbaform_{}", name.to_ascii_lowercase()));
    Ok(json!({"name":name,"source":source,"editable":source.is_some()}))
}
pub(super) fn save(s: &mut Session, p: &Json) -> Result<Json> {
    let name = name(p)?;
    let uid = s.doc()?.uid;
    if s.vba.busy() || s.vba.forms.iter().any(|((doc, _), f)| *doc == uid && f.visible) {
        return Err(bad("vba.saveFormDesign", "Stop macros and close open UserForms before saving a design"));
    }
    let source = p
        .get("source")
        .and_then(Json::as_str)
        .filter(|v| v.len() <= 1 << 20)
        .ok_or_else(|| bad("vba.saveFormDesign", "Missing or oversized designer"))?;
    let form = vba::Form::parse(source).map_err(EngineError::Other)?;
    if form.name != name {
        return Err(bad("vba.saveFormDesign", "Renaming forms is not supported"));
    }
    let key = format!("vbaform_{}", name.to_ascii_lowercase());
    let old = crate::cmd::stash::get(&s.doc()?.wb, &key);
    let expected = match p.get("expectedSource") {
        Some(Json::Null) => None,
        Some(Json::String(text)) if text.len() <= 1 << 20 => Some(text.as_str()),
        _ => return Err(bad("vba.saveFormDesign", "expectedSource must be the previous designer or explicit null")),
    };
    if old.as_deref() != expected {
        return Err(bad("vba.saveFormDesign", "The designer changed outside this tab; reload or discard explicitly"));
    }
    if let Some(old) = &old {
        let previous = vba::Form::parse(old).map_err(EngineError::Other)?;
        if form.source != previous.source {
            return Err(bad("vba.saveFormDesign", "Use the source editor to change VBA code"));
        }
    } else {
        if !form.source.trim().is_empty() {
            return Err(bad("vba.saveFormDesign", "New designers cannot contain VBA code; use the source editor afterwards"));
        }
        if s.doc()?.wb.vba_project.is_some() {
            let modules = request(s, "macros/modules", json!({}))?;
            let rows = modules
                .get("modules")
                .and_then(Json::as_array)
                .filter(|r| r.len() <= 256)
                .ok_or_else(|| bad("vba.saveFormDesign", "Invalid module inventory"))?;
            if rows.iter().any(|row| row.get("name").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name))) {
                return Err(bad("vba.saveFormDesign", "The name belongs to an existing module or preserved binary form"));
            }
        }
        binary::load(s)?;
        let forms = vba::prepare(s)?;
        if forms
            .as_array()
            .is_some_and(|rows| rows.iter().any(|f| f.get("name").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name))))
        {
            return Err(bad("vba.saveFormDesign", "Preserved binary designers are read-only"));
        }
        if forms.as_array().is_none_or(|rows| rows.len() >= 32) {
            return Err(bad("vba.saveFormDesign", "Limit of 32 forms"));
        }
    }
    let defs = vba::definitions(s)?;
    let mut total = 0usize;
    for f in &defs {
        if !f.name.eq_ignore_ascii_case(name) {
            let text = crate::cmd::stash::get(&s.doc()?.wb, &format!("vbaform_{}", f.name.to_ascii_lowercase()))
                .ok_or_else(|| bad("vba.saveFormDesign", "Invalid designer source"))?;
            total = total.saturating_add(text.len());
        }
    }
    if total.saturating_add(source.len()) > 8 << 20 {
        return Err(bad("vba.saveFormDesign", "Designer sources exceed 8 MiB"));
    }
    s.grouped("Save UserForm design", |s| {
        if old.is_none() {
            let result = request(s, "macros/saveModule", json!({"name":name,"source":"Option Explicit\n","kind":"class"}))?;
            if result.get("compileError").is_some_and(|v| !v.is_null()) {
                return Err(EngineError::Other(format!("UserForm compile error: {result}")));
            }
        }
        super::super::edit(s, |cx| crate::cmd::stash::set(&mut cx.wb, &key, source))?;
        Ok(())
    })?;
    // Design changes invalidate stopped form/control aliases and external-adapter sessions.
    reset(s, &json!({}))?;
    s.vba.forms.remove(&(uid, name.to_ascii_lowercase()));
    Ok(json!({"name":name,"controls":form.controls.len(),"reset":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    const FORM: &str = "Begin VB.UserForm Entry\n Caption = \"Old\"\n Begin MSForms.TextBox Amount\n Tag = \"keep\"\n End\nEnd\nPrivate Sub Amount_Change()\nEnd Sub\n";
    fn session() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        crate::cmd::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry", FORM).unwrap();
        s
    }
    #[test]
    fn layout_edits_are_undoable_persisted_and_cannot_overwrite_code_or_conflicts() {
        let mut s = session();
        let mut d = gridcraft_vba_bridge::designer::Document::parse(FORM.into()).unwrap();
        d.set(None, "Caption", json!("New")).unwrap();
        let project = s.doc().unwrap().wb.vba_project.clone();
        s.execute("vba.saveFormDesign", json!({"name":"Entry","source":d.source(),"expectedSource":FORM})).unwrap();
        assert_eq!(s.doc().unwrap().wb.vba_project, project);
        let saved = s.execute("vba.formDesign", json!({"name":"Entry"})).unwrap()["source"].as_str().unwrap().to_string();
        assert_eq!(saved, d.source());
        assert!(s.execute("vba.saveFormDesign", json!({"name":"Entry","source":FORM,"expectedSource":FORM})).is_err());
        assert!(
            s.execute("vba.saveFormDesign", json!({"name":"Entry","source":saved.replace("Amount_Change","Other_Change"),"expectedSource":saved}))
                .is_err()
        );
        let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
        let wb = gridcraft_xlsx::read_xlsx(&bytes).unwrap().0;
        assert_eq!(crate::cmd::stash::get(&wb, "vbaform_entry").as_deref(), Some(d.source()));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.execute("vba.formDesign", json!({"name":"Entry"})).unwrap()["source"], FORM);
    }
    #[test]
    fn visible_forms_and_invalid_input_refuse_without_editing_workbook() {
        let mut s = session();
        vba::prepare(&mut s).unwrap();
        let uid = s.doc().unwrap().uid;
        s.vba.forms.get_mut(&(uid, "entry".into())).unwrap().visible = true;
        assert!(s.execute("vba.saveFormDesign", json!({"name":"Entry","source":FORM,"expectedSource":FORM})).is_err());
        assert!(s.execute("vba.formDesign", json!({"name":"../x"})).is_err());
        assert_eq!(s.execute("vba.formDesign", json!({"name":"Entry"})).unwrap()["source"], FORM);
    }
}
