//! Native geometric shapes over the VBA bridge. Original API subset; no foreign assets.
use super::{EngineError, Json, Result, Session, bad, json};
use gridcraft_model::{Color, Shape, ShapeKind};
fn fail(s: &str) -> EngineError {
    bad("host/sync", s)
}
fn rgb(s: &Session, c: Color) -> Result<i32> {
    let [r, g, b] = c.resolve(&s.doc()?.wb.theme).unwrap_or([0, 0, 0]);
    Ok(i32::from(r) | (i32::from(g) << 8) | (i32::from(b) << 16))
}
fn meta(s: &Session, si: usize, shape: &Shape) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if shape.text.len() > 65536 {
        return Err(fail("shape text exceeds bridge limit"));
    }
    Ok(
        json!({"editable":matches!(shape.kind,ShapeKind::Rectangle|ShapeKind::RoundedRectangle|ShapeKind::Ellipse|ShapeKind::Triangle|ShapeKind::TextBox),"uid":shape.uid.get().to_string(),"id":shape.id,"name":format!("Shape {}",shape.id),"left":sh.col_left(shape.anchor.cell.col)+f64::from(shape.anchor.dx),"top":sh.row_top(shape.anchor.cell.row)+f64::from(shape.anchor.dy),"width":shape.anchor.width,"height":shape.anchor.height,"rotation":shape.rotation,"text":shape.text,"fill":rgb(s,shape.fill)?,"line":rgb(s,shape.line)?,"fillvisible":!shape.format.no_fill,"linevisible":!shape.format.no_line,"weight":shape.format.line_width_pt.unwrap_or(1.0)}),
    )
}
pub(super) fn call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p = args.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).ok_or_else(|| fail("one shape packet required"))?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| fail("missing shape operation"))?;
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if sh.shapes.len() > 1024 {
        return Err(fail("shape count exceeds bridge limit"));
    }
    if op == "list" {
        return Ok(json!(sh.shapes.iter().map(|v| json!({"uid":v.uid.get().to_string(),"name":format!("Shape {}",v.id)})).collect::<Vec<_>>()));
    }
    let existing = if op == "add" {
        None
    } else {
        let uid = p.get("uid").and_then(Json::as_str).and_then(|v| v.parse::<u64>().ok()).ok_or_else(|| fail("invalid shape identity"))?;
        let mut found = sh.shapes.iter().filter(|v| v.uid.get() == uid);
        let item = found.next().ok_or_else(|| fail("shape reference expired"))?.clone();
        if found.next().is_some() {
            return Err(fail("shape reference ambiguous after native copy"));
        }
        Some(item)
    };
    if op == "get" {
        return meta(s, si, existing.as_ref().ok_or_else(|| fail("missing shape"))?);
    }
    if sh.is_protected() {
        return Err(fail("sheet is protected"));
    }
    if op == "add" {
        if sh.shapes.len() >= 1024 {
            return Err(fail("too many shapes"));
        }
        let kind = match p.get("kind").and_then(Json::as_i64) {
            Some(1) => ShapeKind::Rectangle,
            Some(5) => ShapeKind::RoundedRectangle,
            Some(9) => ShapeKind::Ellipse,
            Some(7) => ShapeKind::Triangle,
            Some(-1) => ShapeKind::TextBox,
            _ => return Err(fail("unsupported shape type")),
        };
        let coords = p
            .get("bounds")
            .and_then(Json::as_array)
            .ok_or_else(|| fail("missing shape coordinates"))?
            .iter()
            .map(|v| v.as_f64().ok_or_else(|| fail("invalid shape coordinate")))
            .collect::<Result<Vec<_>>>()?;
        let anchor = super::charts::bounds(s, si, &coords)?;
        let id = s.doc()?.wb.free_object_ids(1).first().copied().ok_or_else(|| fail("shape id exhausted"))?;
        let shape = Shape {
            uid: Default::default(),
            id,
            kind,
            anchor,
            fill: Color::rgb(110, 165, 210),
            line: Color::rgb(40, 75, 105),
            text: String::new(),
            format: Default::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let result = meta(s, si, &shape)?;
        return super::super::edit(s, |cx| {
            cx.sheet_mut(si)?.shapes.push(shape);
            Ok(result)
        });
    }
    let mut shape = existing.ok_or_else(|| fail("missing shape"))?;
    let uid = shape.uid.get();
    match op {
        "delete" => {}
        "set" => edit_shape(s, si, &mut shape, p)?,
        _ => return Err(fail("unsupported shape operation")),
    }
    super::super::edit(s, |cx| {
        let items = &mut cx.sheet_mut(si)?.shapes;
        let i = items.iter().position(|v| v.uid.get() == uid).ok_or_else(|| fail("shape reference expired"))?;
        if op == "delete" {
            items.remove(i);
        } else {
            items[i] = shape;
        }
        Ok(Json::Null)
    })
}

fn edit_shape(s: &Session, si: usize, shape: &mut Shape, p: &Json) -> Result<()> {
    let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
    let v = p.get("value").ok_or_else(|| fail("missing shape value"))?;
    if matches!(prop, "fill" | "line" | "fillvisible" | "linevisible" | "weight" | "text")
        && !matches!(shape.kind, ShapeKind::Rectangle | ShapeKind::RoundedRectangle | ShapeKind::Ellipse | ShapeKind::Triangle | ShapeKind::TextBox)
    {
        return Err(fail("format editing is not exposed for this native shape kind"));
    }
    let number = || v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| fail("finite shape number required"));
    match prop {
        "left" | "top" | "width" | "height" => {
            let m = meta(s, si, shape)?;
            let mut coords =
                [m["left"].as_f64().unwrap_or(0.0), m["top"].as_f64().unwrap_or(0.0), f64::from(shape.anchor.width), f64::from(shape.anchor.height)];
            let i = match prop {
                "left" => 0,
                "top" => 1,
                "width" => 2,
                _ => 3,
            };
            coords[i] = number()?;
            let mode = shape.anchor.mode;
            shape.anchor = super::charts::bounds(s, si, &coords)?;
            shape.anchor.mode = mode;
        }
        "rotation" => shape.rotation = number()?.rem_euclid(360.0) as f32,
        "text" => {
            if !matches!(
                shape.kind,
                ShapeKind::Rectangle | ShapeKind::RoundedRectangle | ShapeKind::Ellipse | ShapeKind::Triangle | ShapeKind::TextBox
            ) {
                return Err(fail("text editing unsupported for this native shape"));
            }
            shape.text = v.as_str().filter(|t| t.len() <= 65536 && !t.contains('\0')).ok_or_else(|| fail("invalid shape text"))?.into();
        }
        "fill" | "line" => {
            let n = v.as_i64().filter(|n| (0..=0xffffff).contains(n)).ok_or_else(|| fail("invalid shape RGB"))?;
            let c = Color::rgb(n as u8, (n >> 8) as u8, (n >> 16) as u8);
            if prop == "fill" {
                shape.fill = c;
                shape.format.no_fill = false;
            } else {
                shape.line = c;
                shape.format.no_line = false;
            }
        }
        "fillvisible" | "linevisible" => {
            let on = v.as_i64().filter(|n| matches!(n, 0 | -1)).ok_or_else(|| fail("unsupported tri-state"))? == -1;
            if prop == "fillvisible" {
                shape.format.no_fill = !on;
            } else {
                shape.format.no_line = !on;
            }
        }
        "weight" => {
            let n = number()?;
            if !(0.0..=1584.0).contains(&n) {
                return Err(fail("invalid line weight"));
            }
            shape.format.line_width_pt = Some(n);
        }
        _ => return Err(fail("unsupported shape property")),
    }

    Ok(())
}
