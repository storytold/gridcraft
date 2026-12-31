//! Runtime-only worksheet bindings. Only checked engine commands write workbook content.
use super::{Control, OpenForm, form_call_inner};
use crate::{EngineError, Result, Session, cmd};
use gridcraft_core::{CellRef, RangeRef, split_sheet};
use gridcraft_model::Workbook;
use serde_json::{Value as Json, json};
use std::sync::{Arc, Weak};

#[derive(Clone, Debug)]
pub(crate) struct BoundRange {
    sheet: u64,
    range: RangeRef,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct ControlBinding {
    rows: Option<BoundRange>,
    value: Option<BoundRange>,
}
fn error(text: &str) -> EngineError {
    EngineError::Other(format!("UserForm binding: {text}"))
}
fn resolve(wb: &Workbook, text: &str, default_sheet: usize, depth: u8) -> Result<BoundRange> {
    if text.len() > 1024 || text.contains(['[', ']', '\0']) || depth > 8 {
        return Err(error("invalid, external or recursive source"));
    }
    let text = text.trim().strip_prefix('=').unwrap_or(text.trim());
    let (sheet, body) = split_sheet(text);
    let si = match sheet {
        Some(name) => wb.sheet_index(&name).ok_or_else(|| error("worksheet not found"))?,
        None => default_sheet,
    };
    if let Some(range) = RangeRef::parse(body).filter(|r| r.start.is_valid() && r.end.is_valid()) {
        return Ok(BoundRange { sheet: wb.sheet(si).ok_or_else(|| error("worksheet not found"))?.uid.get(), range });
    }
    let name = wb.name(body, si).ok_or_else(|| error("source must be a worksheet range or a defined range name"))?;
    resolve(wb, &name.formula, si, depth + 1)
}
fn sheet<'a>(wb: &'a Workbook, range: &BoundRange) -> Result<(usize, &'a gridcraft_model::Sheet)> {
    wb.sheets
        .iter()
        .enumerate()
        .find(|(_, sh)| sh.uid.get() == range.sheet)
        .map(|(i, sh)| (i, sh.as_ref()))
        .ok_or_else(|| error("source worksheet was deleted"))
}
fn scalar(sh: &gridcraft_model::Sheet, at: CellRef, budget: &mut usize) -> Result<Json> {
    let cell = sh.value(at);
    if matches!(cell, gridcraft_core::Value::Array(_) | gridcraft_core::Value::Error(_)) {
        return Err(error("source cells must contain scalar numbers, text, booleans or blanks"));
    }
    let value = cmd::inspect::value_json(&cell);
    let cost = value.as_str().map(str::len).unwrap_or(0).saturating_add(32);
    if value.as_str().is_some_and(|s| s.len() > 65536) || cost > *budget {
        return Err(error("bound data exceeds the control budget"));
    }
    *budget -= cost;
    Ok(value)
}
pub(crate) fn form_bytes(f: &OpenForm) -> usize {
    f.definition.caption.len()
        + f.definition
            .controls
            .iter()
            .map(|c| {
                c.caption.len()
                    + c.tag.len()
                    + c.tip.len()
                    + c.group_name.len()
                    + c.row_source.len()
                    + c.control_source.len()
                    + c.value.as_str().map(str::len).unwrap_or(32)
                    + c.list.bytes()
                    + 128
            })
            .sum::<usize>()
}
fn refresh_rows(wb: &Workbook, c: &mut Control, rows: &BoundRange, budget: &mut usize) -> Result<()> {
    let r = rows.range;
    if r.height() > 10_000 || r.width() > 10 || r.count() > 100_000 {
        return Err(error("RowSource exceeds 10000 rows or 10 columns"));
    }
    let (_, sh) = sheet(wb, rows)?;
    let mut data = Vec::new();
    for row in r.start.row..=r.end.row {
        let mut values = Vec::new();
        for col in r.start.col..=r.end.col {
            values.push(scalar(sh, CellRef::new(row, col), budget)?);
        }
        data.push(values);
    }
    c.list.rows = data;
    c.list.headers.clear();
    if c.list.column_heads && r.start.row > 0 {
        for col in r.start.col..=r.end.col {
            c.list.headers.push(scalar(sh, CellRef::new(r.start.row - 1, col), budget)?);
        }
    }
    c.list.selected.retain(|i| *i < c.list.rows.len());
    if c.list.index as usize >= c.list.rows.len() {
        c.list.index = -1;
    }
    Ok(())
}
fn refresh_value(wb: &Workbook, c: &mut Control, value: &BoundRange, budget: &mut usize) -> Result<()> {
    if value.range.count() != 1 {
        return Err(error("ControlSource must name a single cell"));
    }
    if matches!(c.kind.as_str(), "ListBox" | "ComboBox") && c.list.multi_select != 0 {
        return Err(error("ControlSource cannot bind a multiple-selection list"));
    }
    let (_, sh) = sheet(wb, value)?;
    let value = scalar(sh, value.range.start, budget)?;
    if matches!(c.kind.as_str(), "ListBox" | "ComboBox") {
        if c.list.access(c.kind == "ComboBox", "set", "value", &[], &value, 4 << 20).is_err() {
            c.list.access(c.kind == "ComboBox", "set", "value", &[], &Json::Null, 4 << 20).map_err(EngineError::Other)?;
        }
    } else if matches!(c.kind.as_str(), "CheckBox" | "OptionButton" | "ToggleButton") {
        c.value = match value {
            Json::Bool(v) => json!(v),
            Json::Null => json!(false),
            Json::Number(n) => json!(n.as_f64().unwrap_or(0.) != 0.),
            _ => return Err(error("boolean control requires a boolean or numeric source")),
        };
    } else {
        c.value = value;
    }
    Ok(())
}
fn refresh_one(s: &Session, f: &mut OpenForm, force: bool) -> Result<()> {
    let wb = &s.doc()?.wb;
    if !force && Weak::ptr_eq(&f.seen, &Arc::downgrade(wb)) {
        return Ok(());
    }
    let mut budget = 4usize << 20;
    for c in &mut f.definition.controls {
        let b = f.bindings.entry(c.name.to_ascii_lowercase()).or_default();
        if !c.row_source.is_empty() && b.rows.is_none() {
            b.rows = Some(resolve(wb, &c.row_source, wb.active_sheet(), 0)?);
        }
        if !c.control_source.is_empty() && b.value.is_none() {
            b.value = Some(resolve(wb, &c.control_source, wb.active_sheet(), 0)?);
        }
        if let Some(rows) = &b.rows {
            refresh_rows(wb, c, rows, &mut budget)?;
        }
        if let Some(value) = &b.value {
            refresh_value(wb, c, value, &mut budget)?;
        }
    }
    f.seen = Arc::downgrade(wb);
    Ok(())
}
fn value(c: &Control) -> Json {
    if matches!(c.kind.as_str(), "ListBox" | "ComboBox") { c.list.value() } else { c.value.clone() }
}
pub(crate) fn refresh(s: &mut Session) -> Result<()> {
    if !super::enabled(s) {
        return Ok(());
    }
    let uid = s.doc()?.uid;
    let mut updates = Vec::new();
    let mut bytes = 0usize;
    for (key, form) in &s.vba.forms {
        if key.0 != uid {
            continue;
        }
        if !form.initialized || Weak::ptr_eq(&form.seen, &Arc::downgrade(&s.doc()?.wb)) {
            bytes = bytes.saturating_add(form_bytes(form));
            if bytes > 4 << 20 {
                return Err(error("form state exceeds 4 MiB"));
            }
            continue;
        }
        let mut next = form.clone();
        if form.initialized {
            refresh_one(s, &mut next, false)?;
        }
        bytes = bytes.saturating_add(form_bytes(&next));
        if bytes > 4 << 20 {
            return Err(error("form state exceeds 4 MiB"));
        }
        updates.push((key.clone(), next));
    }
    s.vba.forms.extend(updates);
    Ok(())
}

pub(crate) fn take_events(s: &mut Session) -> Result<Vec<Json>> {
    let uid = s.doc()?.uid;
    let count: usize = s.vba.forms.iter().filter(|(key, _)| key.0 == uid).map(|(_, f)| f.events.len()).sum();
    if count > 1024 {
        return Err(error("too many bound-cell events"));
    }
    let mut events = Vec::new();
    for (key, f) in &mut s.vba.forms {
        if key.0 == uid {
            events.append(&mut f.events);
        }
    }
    Ok(events)
}
fn source_property(f: &mut OpenForm, p: &Json, member: &str, op: &str) -> Result<Option<Json>> {
    let control = p.get("control").and_then(Json::as_str).ok_or_else(|| error("source requires a control"))?;
    let c = f.definition.controls.iter_mut().find(|c| c.name.eq_ignore_ascii_case(control)).ok_or_else(|| error("control not found"))?;
    if member == "rowsource" && !matches!(c.kind.as_str(), "ListBox" | "ComboBox")
        || member == "controlsource" && !matches!(c.kind.as_str(), "TextBox" | "CheckBox" | "OptionButton" | "ToggleButton" | "ListBox" | "ComboBox")
    {
        return Err(error("source does not apply to this control"));
    }
    if p.get("args").and_then(Json::as_array).is_some_and(|a| !a.is_empty()) {
        return Err(error("source takes no indexes"));
    }
    if op == "get" {
        return Ok(Some(json!(if member == "rowsource" { &c.row_source } else { &c.control_source })));
    }
    if op != "set" {
        return Err(error("invalid source operation"));
    }
    let text = p.get("value").and_then(Json::as_str).filter(|s| s.len() <= 1024).ok_or_else(|| error("source must be a bounded string"))?;
    let binding = f.bindings.entry(c.name.to_ascii_lowercase()).or_default();
    if member == "rowsource" {
        c.row_source = text.into();
        binding.rows = None;
        c.list.rows.clear();
        c.list.headers.clear();
        c.list.index = -1;
        c.list.selected.clear();
        c.list.edit = Json::Null;
    } else {
        c.control_source = text.into();
        binding.value = None;
    }
    f.seen = Weak::new();
    Ok(None)
}
pub(crate) fn call(s: &mut Session, p: &Json) -> Result<Json> {
    let uid = s.doc()?.uid;
    let name = p.get("form").and_then(Json::as_str).ok_or_else(|| error("missing form"))?;
    let key = (uid, name.to_ascii_lowercase());
    let Some(old) = s.vba.forms.get(&key).cloned() else {
        return form_call_inner(s, p);
    };
    let mut next = old.clone();
    let member = p.get("member").and_then(Json::as_str).unwrap_or("").to_ascii_lowercase();
    let op = p.get("op").and_then(Json::as_str).unwrap_or("get");
    let source = matches!(member.as_str(), "rowsource" | "controlsource");
    if source && let Some(value) = source_property(&mut next, p, &member, op)? {
        return Ok(value);
    }
    let initial_load = op == "call" && member == "load" && !next.initialized;
    let data_call = p.get("control").and_then(Json::as_str).is_some() && !source;
    let nonempty_source = source && p.get("value").and_then(Json::as_str).is_some_and(|s| !s.is_empty());
    // A broken source must not trap the form: control lookup, clearing a source,
    // Hide and Unload remain usable even after the source sheet was deleted.
    if initial_load || nonempty_source || next.initialized && data_call {
        refresh_one(s, &mut next, source)?;
    }
    let used: usize = s.vba.forms.iter().filter(|(k, _)| k.0 == uid && **k != key).map(|(_, f)| form_bytes(f)).sum();
    if used.saturating_add(form_bytes(&next)) > 4 << 20 {
        return Err(error("form state exceeds 4 MiB"));
    }
    let before = next.clone();
    s.vba.forms.insert(key.clone(), next);
    let result = (|| {
        let reply = if source { Json::Null } else { form_call_inner(s, p)? };
        if op == "set"
            && member == "columnheads"
            && let Some(f) = s.vba.forms.get_mut(&key)
        {
            f.seen = Weak::new();
        }
        if let Some(f) = s.vba.forms.get(&key)
            && f.definition.controls.iter().any(|c| !c.control_source.is_empty() && c.list.multi_select != 0)
        {
            return Err(error("ControlSource cannot bind a multiple-selection list"));
        }
        if !source && (op == "set" || op == "select" || op == "call" && matches!(member.as_str(), "additem" | "removeitem" | "clear")) {
            commit(s, &key, &before)?;
        }
        Ok(reply)
    })();
    if result.is_err() {
        s.vba.forms.insert(key, old);
    }
    result
}
fn commit(s: &mut Session, key: &(u64, String), before: &OpenForm) -> Result<()> {
    let form = s.vba.forms.get(key).ok_or_else(|| error("form missing"))?;
    let mut writes = Vec::new();
    for c in &form.definition.controls {
        let Some(binding) = form.bindings.get(&c.name.to_ascii_lowercase()).and_then(|b| b.value.as_ref()) else {
            continue;
        };
        let Some(old) = before.definition.controls.iter().find(|old| old.name == c.name) else {
            continue;
        };
        if value(c) != value(old) {
            let (si, _) = sheet(&s.doc()?.wb, binding)?;
            let event = crate::cmd::vba::events::descriptor(s, "Change", Some(si), Some(binding.range))?;
            writes.push((si, binding.range, value(c), event));
        }
    }
    let queued: usize = s.vba.forms.iter().filter(|(k, _)| k.0 == key.0).map(|(_, f)| f.events.len()).sum();
    if queued.saturating_add(writes.len()) > 1024 {
        return Err(error("too many bound-cell events"));
    }
    let driving = s.vba.driving;
    s.vba.driving = true;
    let result = s.grouped("Bound UserForm controls", |s| {
        for (si, r, v, _) in &writes {
            if let Some(text) = v.as_str().filter(|t| t.starts_with('=')) {
                // range.setValues intentionally treats '=' strings as formulas even
                // with parse:false. Text entered in a bound control remains literal.
                let wb = &s.doc()?.wb;
                let style = wb.sheet(*si).ok_or_else(|| error("bound sheet is missing"))?.style_id(r.start);
                let input = if wb.styles.get(style).num_fmt.as_str() == "@" { text.to_owned() } else { format!("'{text}") };
                s.execute("cell.set", json!({"sheet":si,"cell":r.start.a1(),"input":input}))?;
            } else {
                s.execute("range.setValues", json!({"sheet":si,"range":r.a1(),"values":[[v]],"parse":false}))?;
            }
        }
        Ok(())
    });
    s.vba.driving = driving;
    result?;
    if let Some(f) = s.vba.forms.get_mut(key) {
        // Undo may return to the same workbook allocation that was last read, while
        // the control has since changed. Its cached value must still be refreshed.
        if !writes.is_empty() {
            f.seen = Weak::new();
        }
        f.events.extend(writes.into_iter().map(|(_, _, _, e)| e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_core::Value;
    fn session() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range":"A1:B3","values":[["Code","Product"],[10,"Tea"],[20,"Coffee"]]})).unwrap();
        s.execute("cell.set", json!({"cell":"E1","input":"20"})).unwrap();
        let source = "Begin VB.UserForm Bound\n Begin MSForms.ListBox Products\n ColumnCount = 2\n ColumnHeads = True\n RowSource = \"Sheet1!A2:B3\"\n ControlSource = \"E1\"\n End\n Begin MSForms.TextBox Amount\n ControlSource = \"F1\"\n End\nEnd";
        cmd::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_bound", source).unwrap();
        super::super::prepare(&mut s).unwrap();
        call(&mut s, &json!({"form":"Bound","op":"call","member":"load"})).unwrap();
        s
    }
    fn access(s: &mut Session, control: &str, op: &str, member: &str, value: Json) -> Result<Json> {
        call(s, &json!({"form":"Bound","control":control,"op":op,"member":member,"value":value}))
    }
    #[test]
    fn sheet_sources_are_live_read_only_lists_and_control_writes_share_undo() {
        let mut s = session();
        assert_eq!(access(&mut s, "Products", "get", "listindex", Json::Null).unwrap(), json!(1));
        let uid = s.doc().unwrap().uid;
        assert_eq!(s.vba.forms[&(uid, "bound".into())].definition.controls[0].list.headers, json!(["Code", "Product"]).as_array().unwrap().clone());
        assert!(access(&mut s, "Products", "call", "additem", json!("x")).is_err());
        s.grouped("selection", |s| access(s, "Products", "set", "listindex", json!(0))).unwrap();
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 4)), Value::Number(10.));
        s.execute("edit.undo", json!({})).unwrap();
        refresh(&mut s).unwrap();
        assert_eq!(access(&mut s, "Products", "get", "value", Json::Null).unwrap(), json!(20.));
        s.execute("cell.set", json!({"cell":"B3","input":"Updated"})).unwrap();
        refresh(&mut s).unwrap();
        assert_eq!(s.vba.forms[&(uid, "bound".into())].definition.controls[0].list.rows[1][1], json!("Updated"));
        access(&mut s, "Amount", "set", "value", json!("=1+2")).unwrap();
        let cell = s.doc().unwrap().wb.active().unwrap().cell(CellRef::new(0, 5)).unwrap();
        assert_eq!(cell.value, Value::text("=1+2"));
        assert!(cell.formula.is_none());
    }
    #[test]
    fn rejected_bindings_and_protected_writes_restore_control_state() {
        let mut s = session();
        for source in ["[other.xlsx]Sheet1!A1", "A1:A2", "Missing!A1", "A0", "=SUM(A1:A2)"] {
            assert!(access(&mut s, "Amount", "set", "controlsource", json!(source)).is_err());
            assert_eq!(access(&mut s, "Amount", "get", "controlsource", Json::Null).unwrap(), json!("F1"));
        }
        assert!(access(&mut s, "Products", "set", "rowsource", json!("A:XFD")).is_err());
        s.execute("review.protectSheet", json!({})).unwrap();
        assert!(access(&mut s, "Products", "set", "listindex", json!(0)).is_err());
        assert_eq!(access(&mut s, "Products", "get", "value", Json::Null).unwrap(), json!(20.));
    }
    #[test]
    fn bindings_follow_sheet_identity_and_never_redirect_to_a_deleted_namesake() {
        let mut s = session();
        s.execute("sheet.rename", json!({"name":"Renamed"})).unwrap();
        assert_eq!(access(&mut s, "Products", "get", "value", Json::Null).unwrap(), json!(20.));
        s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
        s.execute("home.deleteSheet", json!({"sheet":0})).unwrap();
        s.execute("home.insertSheet", json!({"name":"Sheet1"})).unwrap();
        assert!(access(&mut s, "Products", "set", "listindex", json!(0)).unwrap_err().to_string().contains("deleted"));
        assert!(refresh(&mut s).is_err());
        call(&mut s, &json!({"form":"Bound","op":"call","member":"hide"})).unwrap();
        call(&mut s, &json!({"form":"Bound","op":"call","member":"unload"})).unwrap();
        assert!(!s.vba.forms[&(s.doc().unwrap().uid, "bound".into())].initialized);
    }
    #[test]
    fn named_ranges_are_bounded_and_name_cycles_are_rejected() {
        let mut s = session();
        s.execute("formulas.defineName", json!({"name":"ProductsData","refersTo":"=Sheet1!$A$2:$B$3"})).unwrap();
        access(&mut s, "Products", "set", "rowsource", json!("ProductsData")).unwrap();
        assert_eq!(access(&mut s, "Products", "get", "listcount", Json::Null).unwrap(), json!(2));
        s.execute("formulas.defineName", json!({"name":"CycleA","refersTo":"=CycleB"})).unwrap();
        s.execute("formulas.defineName", json!({"name":"CycleB","refersTo":"=CycleA"})).unwrap();
        assert!(access(&mut s, "Products", "set", "rowsource", json!("CycleA")).is_err());
    }
    #[test]
    fn refresh_refuses_error_cells_without_partly_replacing_visible_data() {
        let mut s = session();
        let uid = s.doc().unwrap().uid;
        let before = s.vba.forms[&(uid, "bound".into())].definition.clone();
        s.execute("cell.set", json!({"cell":"B2","input":"=1/0"})).unwrap();
        assert!(refresh(&mut s).is_err());
        assert_eq!(s.vba.forms[&(uid, "bound".into())].definition, before);
    }
}
