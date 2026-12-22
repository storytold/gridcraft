//! Fixed designer-defined collections. VBA cannot mutate the hierarchy at runtime.
use super::Form;
use serde_json::{Value as Json, json};
type Reply = std::result::Result<Json, String>;
fn reference(name: Option<&str>, collection: Option<&str>) -> Json {
    json!({"$formControl":name,"collection":collection})
}
pub(super) fn access(form: &mut Form, p: &Json) -> Option<Reply> {
    let op = p.get("op").and_then(Json::as_str).unwrap_or("get");
    let member = p.get("member").and_then(Json::as_str).unwrap_or("").to_ascii_lowercase();
    let owner = p.get("control").and_then(Json::as_str);
    let control = owner.and_then(|n| form.controls.iter().find(|c| c.name.eq_ignore_ascii_case(n)));
    let canonical = control.map(|c| c.name.as_str());
    let args = p.get("args").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
    if matches!(op, "container" | "collection") {
        let kind = if op == "container" { Some(member.as_str()) } else { p.get("collection").and_then(Json::as_str) };
        let valid = match kind {
            Some("pages") => control.is_some_and(|c| c.kind == "MultiPage"),
            Some("controls") => owner.is_none() || control.is_some_and(|c| matches!(c.kind.as_str(), "Frame" | "Page")),
            _ => false,
        };
        if !valid {
            return Some(Err("This object has no such collection".into()));
        }
        let rows: Vec<_> = form.children(canonical).collect();
        if op == "container" && args.is_empty() {
            return Some(Ok(reference(canonical, kind)));
        }
        if op == "collection" && member == "count" && args.is_empty() {
            return Some(Ok(json!(rows.len())));
        }
        if op == "collection" && member == "_items" && args.is_empty() {
            return Some(Ok(json!(rows.iter().map(|(_, c)| reference(Some(&c.name), None)).collect::<Vec<_>>())));
        }
        if (op == "container" || member == "item") && args.len() == 1 {
            let item = args.first().and_then(|arg| {
                if let Some(name) = arg.as_str() {
                    rows.iter().find(|(_, c)| c.name.eq_ignore_ascii_case(name))
                } else {
                    arg.as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| rows.get(n))
                }
            });
            return Some(item.map(|(_, c)| reference(Some(&c.name), None)).ok_or_else(|| "Collection index out of bounds".into()));
        }
        return Some(Err("Unsupported collection operation".into()));
    }
    if p.get("collection").is_some_and(|v| !v.is_null()) {
        return Some(Err("Collections are read-only".into()));
    }
    let c = control?;
    if op == "get" && member == "parent" && args.is_empty() {
        return Some(Ok(reference(c.parent.as_deref(), None)));
    }
    if c.kind == "Page" && op == "get" && member == "index" && args.is_empty() {
        return Some(Ok(json!(form.children(c.parent.as_deref()).position(|(_, item)| item.name == c.name))));
    }
    if c.kind == "MultiPage" {
        let rows: Vec<_> = form.children(Some(&c.name)).collect();
        if op == "get" && args.is_empty() {
            if member == "count" {
                return Some(Ok(json!(rows.len())));
            }
            if member == "selecteditem" {
                return Some(
                    c.value
                        .as_u64()
                        .and_then(|n| rows.get(n as usize))
                        .map(|(_, c)| reference(Some(&c.name), None))
                        .ok_or_else(|| "No selected page".into()),
                );
            }
        }
        if op == "set" && member == "value" {
            let value = p.get("value").and_then(Json::as_i64).filter(|n| *n >= -1 && *n < rows.len() as i64);
            return Some(if let Some(value) = value {
                let name = c.name.clone();
                if let Some(c) = form.controls.iter_mut().find(|c| c.name == name) {
                    c.value = json!(value);
                }
                Ok(Json::Null)
            } else {
                Err("Page selection out of bounds".into())
            });
        }
    }
    if matches!(c.kind.as_str(), "Frame" | "Page") && matches!(member.as_str(), "value" | "text") {
        return Some(Err("Container has no Value or Text property".into()));
    }
    if op == "get"
        && args.is_empty()
        && let Some((_, child)) = form.children(Some(&c.name)).find(|(_, c)| c.name.eq_ignore_ascii_case(&member))
    {
        return Some(Ok(reference(Some(&child.name), None)));
    }
    None
}
