//! Read-only inspection of worksheet shapes and pictures.

use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, anchor_mode_name, bad, cmd, has_doc, target_sheet};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "object.inspect", "Inspect Shapes and Pictures", [], None, "{sheet?, kind?: shape|image, id? (requires kind)} → shape settings or picture metadata without image bytes", has_doc, inspect),
    ]
}

fn inspect(s: &mut Session, p: &Json) -> Result<Json> {
    if let Some(target) = p.get("sheet").filter(|value| !value.is_null()) {
        match target {
            Json::Number(number) => {
                let index = number
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| bad("object.inspect", "sheet index must be a nonnegative integer in range"))?;
                if index >= s.doc()?.wb.sheets.len() {
                    return Err(bad("object.inspect", "no such sheet"));
                }
            }
            Json::String(_) => {}
            _ => return Err(bad("object.inspect", "sheet must be a name or nonnegative integer index")),
        }
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    if sh.protection.is_some() || sh.visibility != gridcraft_model::Visibility::Visible {
        return Err(bad("object.inspect", "objects are unavailable for a protected or hidden sheet"));
    }
    let kind = match p.get("kind") {
        None | Some(Json::Null) => None,
        Some(Json::String(kind)) if matches!(kind.as_str(), "shape" | "image") => Some(kind.as_str()),
        _ => return Err(bad("object.inspect", "kind must be shape or image")),
    };
    let id = match p.get("id") {
        None | Some(Json::Null) => None,
        Some(value) => Some(
            value.as_u64().and_then(|id| u32::try_from(id).ok()).ok_or_else(|| bad("object.inspect", "id must be a nonnegative 32-bit integer"))?,
        ),
    };
    if id.is_some() && kind.is_none() {
        return Err(bad("object.inspect", "kind is required when selecting an object id"));
    }
    let anchor_json = |anchor: gridcraft_model::Anchor| json!({"cell":anchor.cell.a1(),"dx":anchor.dx,"dy":anchor.dy,"width":anchor.width,"height":anchor.height,"mode":anchor_mode_name(anchor.mode)});
    let shapes: Vec<Json> = if kind.is_none_or(|kind| kind == "shape") {
        sh.shapes
            .iter()
            .filter(|shape| shape.kind != gridcraft_model::ShapeKind::Equation && id.is_none_or(|id| shape.id == id))
            .map(|shape| {
                Ok(json!({
                    "kind": "shape",
                    "id": shape.id,
                    "shapeKind": match shape.kind {
                        gridcraft_model::ShapeKind::Rectangle => "rectangle", gridcraft_model::ShapeKind::RoundedRectangle => "roundedRectangle",
                        gridcraft_model::ShapeKind::Ellipse => "ellipse", gridcraft_model::ShapeKind::Triangle => "triangle",
                        gridcraft_model::ShapeKind::Line => "line", gridcraft_model::ShapeKind::Arrow => "arrow",
                        gridcraft_model::ShapeKind::TextBox => "textBox", gridcraft_model::ShapeKind::Icon => "icon",
                        gridcraft_model::ShapeKind::Ink => "ink", gridcraft_model::ShapeKind::WordArt => "wordArt",
                        gridcraft_model::ShapeKind::Equation => "equation",
                    },
                    "anchor": anchor_json(shape.anchor),
                    "fill": serde_json::to_value(shape.fill).map_err(|e| EngineError::Other(e.to_string()))?,
                    "line": serde_json::to_value(shape.line).map_err(|e| EngineError::Other(e.to_string()))?,
                    "text": if shape.kind == gridcraft_model::ShapeKind::Ink { None } else { Some(shape.text.as_str()) },
                    "format": serde_json::to_value(&shape.format).map_err(|e| EngineError::Other(e.to_string()))?,
                    "rotation": shape.rotation,
                }))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let images: Vec<Json> = if kind.is_none_or(|kind| kind == "image") {
        sh.images
            .iter()
            .filter(|image| id.is_none_or(|id| image.id == id))
            .map(|image| {
                json!({
                    "kind": "image", "id": image.id, "mime": image.mime, "alt": image.alt,
                    "anchor": anchor_json(image.anchor)
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(json!({"sheet":sh.name,"shapes":shapes,"images":images}))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use serde_json::json;

    #[test]
    fn object_inspection_returns_shape_settings_without_mutating_workbook() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("insert.shape", json!({"kind":"textBox", "at":"C3", "width":120, "height":48, "text":"Note"})).unwrap();
        let id = s.doc().unwrap().wb.active().unwrap().shapes[0].id;
        let image_id = id + 1;
        let sheet = s.doc_mut().unwrap().wb.active_sheet();
        let workbook = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        workbook.sheet_mut(sheet).unwrap().images.push(gridcraft_model::Image {
            id: image_id,
            anchor: gridcraft_model::Anchor {
                cell: gridcraft_core::CellRef::parse("D4").unwrap(),
                dx: 2.0,
                dy: 3.0,
                width: 40.0,
                height: 30.0,
                mode: gridcraft_model::AnchorMode::MoveOnly,
            },
            data: std::sync::Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            alt: "Synthetic proof image".into(),
        });
        let wb = std::sync::Arc::clone(&s.doc().unwrap().wb);
        let selection = s.doc().unwrap().selection.clone();
        let history = s.execute("history.list", json!({})).unwrap();
        let result = s.execute("object.inspect", json!({"sheet":0, "kind":"shape", "id":id})).unwrap();
        assert_eq!(result["shapes"][0]["shapeKind"], json!("textBox"));
        assert_eq!(result["shapes"][0]["anchor"]["cell"], json!("C3"));
        assert_eq!(result["shapes"][0]["text"], json!("Note"));
        let picture = s.execute("object.inspect", json!({"sheet":"Sheet1", "kind":"image", "id":image_id})).unwrap();
        assert_eq!(picture["images"][0]["mime"], json!("image/png"));
        assert_eq!(picture["images"][0]["alt"], json!("Synthetic proof image"));
        assert_eq!(picture["images"][0]["anchor"]["cell"], json!("D4"));
        assert!(picture["images"][0].get("data").is_none(), "inspection must not return encoded picture data");
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &wb));
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(sheet).unwrap().images.clear();
        s.execute("shape.setText", json!({"id":id, "text":"Updated"})).unwrap();
        let saved = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("file.open", json!({"name":"shape-inspection.xlsx", "base64":saved["base64"]})).unwrap();
        let after = reopened.execute("object.inspect", json!({"sheet":"Sheet1", "kind":"shape"})).unwrap();
        assert_eq!(after["shapes"][0]["text"], json!("Updated"));
        assert_eq!(after["shapes"][0]["anchor"]["cell"], json!("C3"));
    }

    #[test]
    fn object_inspection_refuses_protected_sheets() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("review.protectSheet", json!({})).unwrap();
        let error = s.execute("object.inspect", json!({})).unwrap_err();
        assert!(error.to_string().contains("protected or hidden sheet"));
    }

    #[test]
    fn object_inspection_refuses_hidden_sheets() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.insertSheet", json!({"name":"HiddenTarget"})).unwrap();
        s.execute("sheet.hide", json!({"sheet":"HiddenTarget"})).unwrap();
        let error = s.execute("object.inspect", json!({"sheet":"HiddenTarget"})).unwrap_err();
        assert!(error.to_string().contains("protected or hidden sheet"));
    }
}
