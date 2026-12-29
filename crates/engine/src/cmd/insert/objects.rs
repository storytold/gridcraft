use super::{
    Anchor, Bevel3d, BevelPreset, CAMERA_PRESETS_3D, CellPicture, CellRef, Color, EngineError, Image, Json, LIGHT_DIRECTIONS_3D, LIGHT_RIGS_3D,
    MATERIALS_3D, MAX_OBJECT_OFFSET, ObjKind, ObjRef, PROTECTED, Result, Rotation3d, Scene3d, Session, Shape, Shape3d, ShapeKind, Sp3d, Sparkline,
    SparklineKind, anchor_mode_name, anchor_mode_param, bad, bool_param, cell_param, edit, f64_param, json, locked_cell_error, ok, size_cap,
    str_param, u32_param,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

pub(super) fn insert_sparkline(s: &mut Session, p: &Json) -> Result<Json> {
    let src = str_param(p, "range").ok_or_else(|| bad("insert.sparkline", "missing `range`"))?.to_string();
    let loc = cell_param(s, p, "location")?.ok_or_else(|| bad("insert.sparkline", "missing `location`"))?;
    let kind = match str_param(p, "type") {
        Some("column") => SparklineKind::Column,
        Some("winLoss") => SparklineKind::WinLoss,
        _ => SparklineKind::Line,
    };
    let markers = bool_param(p, "markers").unwrap_or(false);
    let sheet = s.doc()?.wb.active_sheet();
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        sh.sparklines.retain(|x| x.cell != loc);
        sh.sparklines.push(Sparkline { cell: loc, source: src.clone(), kind, color: Color::Theme(4, 0), markers, group: None });
        Ok(Json::Null)
    })
}

pub(super) fn insert_picture(s: &mut Session, p: &Json) -> Result<Json> {
    let placement = str_param(p, "placement").unwrap_or("overCells");
    if !matches!(placement, "cell" | "overCells") {
        return Err(bad("insert.picture", "placement must be cell or overCells"));
    }
    let data = if let Some(b) = str_param(p, "base64") {
        crate::io::base64_decode(b).ok_or_else(|| bad("insert.picture", "invalid base64"))?
    } else if let Some(path) = str_param(p, "path") {
        crate::io::read_file(path)?
    } else {
        s.ui_requests.push(crate::UiRequest::Dialog("insertPicture".into(), json!({"placement": placement})));
        return ok();
    };
    if placement == "cell" {
        let mime = validate_cell_picture(&data)?;
        let d = s.doc()?;
        let sheet = d.wb.active_sheet();
        let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
        let at = match str_param(p, "at") {
            Some(a) => CellRef::parse(a).ok_or_else(|| bad("insert.picture", "invalid cell address"))?,
            None => d.selection.active,
        };
        let at = sh.merge_at(at).map(|r| r.start).unwrap_or(at);
        let style = sh.style_id(at);
        if sh.is_protected() && d.wb.styles.get(style).protection.locked && locked_cell_error(sh, at, &d.unlocked_ranges).is_some() {
            return Err(EngineError::Other("The cell you're trying to change is on a protected sheet.".into()));
        }
        let picture = CellPicture { data, mime: mime.into(), alt: str_param(p, "alt").unwrap_or("").into() };
        return edit(s, |cx| {
            cx.sheet_mut(sheet)?.set_picture(at, std::sync::Arc::new(picture));
            cx.touch(sheet, at);
            Ok(json!({"cell": at.a1(), "placement": "cell"}))
        });
    }
    if data.len() > 64 * 1024 * 1024 {
        return Err(bad("insert.picture", "image larger than 64 MB"));
    }
    let mime = str_param(p, "mime")
        .map(str::to_string)
        .unwrap_or_else(|| if data.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png".into() } else { "image/jpeg".into() });
    let (w, h) = crate::io::image_size(&data).unwrap_or((320, 240));
    let d = s.doc()?;
    // Sheet protection locks drawing objects, as for a text box's text.
    if d.wb.active().is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    let id = d.wb.next_object_id();
    let at = cell_param(s, p, "at")?.unwrap_or(d.selection.active);
    let scale = (640.0 / w.max(1) as f32).min(1.0);
    let img = Image {
        id,
        anchor: Anchor {
            cell: at,
            dx: 0.0,
            dy: 0.0,
            width: f64_param(p, "width").map(|v| v as f32).unwrap_or(w as f32 * scale),
            height: f64_param(p, "height").map(|v| v as f32).unwrap_or(h as f32 * scale),
            // Excel inserts pictures as "Move but don't size with cells" (`editAs="oneCell"`).
            mode: anchor_mode_param(p).unwrap_or(gridcraft_model::AnchorMode::MoveOnly),
        },
        data: data.into(),
        mime,
        alt: str_param(p, "alt").unwrap_or("").into(),
    };
    let sheet = d.wb.active_sheet();
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.images.push(img);
        Ok(json!({"image": id}))
    })
}

/// Validate before mutating the workbook; header dimensions alone do not prove the pixels decode.
fn validate_cell_picture(data: &[u8]) -> Result<&'static str> {
    if data.len() > 16 * 1024 * 1024 {
        return Err(bad("insert.picture", "cell pictures must be at most 16 MiB"));
    }
    let format = image::guess_format(data).map_err(|_| bad("insert.picture", "choose a valid PNG or JPEG picture"))?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        _ => return Err(bad("insert.picture", "cell pictures support PNG and JPEG")),
    };
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(data), format)
        .into_dimensions()
        .map_err(|_| bad("insert.picture", "invalid image dimensions"))?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 || u64::from(width) * u64::from(height) > 16_000_000 {
        return Err(bad("insert.picture", "cell pictures are limited to 8192 pixels per side and 16 million pixels"));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| bad("insert.picture", "picture cannot be decoded within the 64 MiB limit"))?;
    Ok(mime)
}

pub(super) fn insert_shape(s: &mut Session, p: &Json) -> Result<Json> {
    let kind = match str_param(p, "kind").unwrap_or("rectangle") {
        "roundedRectangle" => ShapeKind::RoundedRectangle,
        "ellipse" | "oval" => ShapeKind::Ellipse,
        "triangle" => ShapeKind::Triangle,
        "line" => ShapeKind::Line,
        "arrow" => ShapeKind::Arrow,
        "textBox" => ShapeKind::TextBox,
        _ => ShapeKind::Rectangle,
    };
    let d = s.doc()?;
    let id = d.wb.next_object_id();
    let at = cell_param(s, p, "at")?.unwrap_or(d.selection.active);
    let fill = crate::cmd::format::color_param(p.get("fill")).unwrap_or(if kind == ShapeKind::TextBox {
        Color::rgb(255, 255, 255)
    } else {
        Color::Theme(4, 0)
    });
    let line = crate::cmd::format::color_param(p.get("line")).unwrap_or(if kind == ShapeKind::TextBox {
        Color::rgb(0x80, 0x80, 0x80)
    } else {
        Color::Theme(4, -250)
    });
    let shape = Shape {
        id,
        kind,
        anchor: Anchor {
            cell: at,
            dx: 0.0,
            dy: 0.0,
            width: f64_param(p, "width").unwrap_or(144.0) as f32,
            height: f64_param(p, "height").unwrap_or(if kind == ShapeKind::Line { 0.0 } else { 96.0 }) as f32,
            mode: anchor_mode_param(p).unwrap_or_default(),
        },
        fill,
        line,
        text: str_param(p, "text").unwrap_or("").into(),
        format: {
            let mut format = gridcraft_model::ShapeFormat::default();
            // A native text box is one on reopening too; the writer only states what was authored.
            if kind == ShapeKind::TextBox {
                format.tx_box = Some(true);
            }
            format
        },
        rotation: 0.0,
        math: Default::default(),
    };
    let sheet = d.wb.active_sheet();
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.shapes.push(shape);
        Ok(json!({"shape": id}))
    })
}

/// A text box holds at most as many characters as a cell.
const SHAPE_TEXT_MAX_CHARS: usize = 32_767;

pub(super) fn shape_set_text(s: &mut Session, p: &Json) -> Result<Json> {
    let id =
        p.get("id").and_then(Json::as_u64).and_then(|id| u32::try_from(id).ok()).ok_or_else(|| bad("shape.setText", "`id` must be a text box id"))?;
    let text = str_param(p, "text").ok_or_else(|| bad("shape.setText", "`text` must be a string"))?;
    if text.chars().nth(SHAPE_TEXT_MAX_CHARS).is_some() {
        return Err(bad("shape.setText", "`text` is longer than 32,767 characters"));
    }
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let sh = d.wb.active().ok_or_else(|| bad("shape.setText", "no such text box"))?;
    let shape = sh.shapes.iter().find(|shape| shape.id == id).ok_or_else(|| bad("shape.setText", "no such text box"))?;
    if !matches!(shape.kind, ShapeKind::TextBox | ShapeKind::WordArt) {
        return Err(bad("shape.setText", "the shape is not a text box"));
    }
    if shape.kind == ShapeKind::WordArt && text.is_empty() {
        return Err(bad("shape.setText", "WordArt text must not be empty"));
    }
    if shape.kind == ShapeKind::WordArt && text.chars().nth(crate::cmd::wordart::MAX_CHARS).is_some() {
        return Err(bad("shape.setText", format!("`text` is longer than {} characters", crate::cmd::wordart::MAX_CHARS)));
    }
    // Sheet protection locks drawing objects (there is no "edit objects" allowance yet).
    if sh.is_protected() {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    if shape.text == text {
        return ok();
    }
    edit(s, |cx| {
        let shape = cx.sheet_mut(sheet)?.shapes.iter_mut().find(|shape| shape.id == id).ok_or_else(|| bad("shape.setText", "no such text box"))?;
        shape.text = text.into();
        Ok(Json::Null)
    })
}

/// Sets or clears a shape's 3-D format (`a:sp3d`/`a:scene3d` on its `xdr:spPr`).
pub(super) fn shape_set_3d(s: &mut Session, p: &Json) -> Result<Json> {
    let id = u32_param(p, "id").ok_or_else(|| bad("shape.set3D", "missing `id`"))?;
    let Some(three_d) = shape_three_d_param(p)? else { return Err(bad("shape.set3D", "missing `threeD`")) };
    let sheet = s.doc()?.wb.active_sheet();
    let d = s.doc()?;
    let Some(shape) = d.wb.active().and_then(|sh| sh.shapes.iter().find(|shape| shape.id == id)) else {
        return Err(bad("shape.set3D", "no such shape"));
    };
    // An equation has no `a:sp3d` on save (`write_equation`), so reporting success would only
    // lose the format on reopen; refuse it like an unknown id.
    // Equations, ink strokes and icons save through writers without `a:sp3d`, so success would
    // only lose the format on reopen; refuse them like an unknown id.
    if matches!(shape.kind, ShapeKind::Equation | ShapeKind::Ink | ShapeKind::Icon) {
        return Err(bad("shape.set3D", "this shape kind does not support 3-D formatting"));
    }
    // A format-only edit is still an edit: protection refuses `shape.setText` the same way.
    if d.wb.active().is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    let prev = shape.format.three_d.clone();
    edit(s, |cx| {
        let Some(shape) = cx.sheet_mut(sheet)?.shapes.iter_mut().find(|shape| shape.id == id) else {
            return Err(bad("shape.set3D", "no such shape"));
        };
        shape.format.three_d = three_d.map(|mut td| {
            if let Some(prev) = &prev {
                keep_unchanged(&mut td, prev, p);
            }
            td
        });
        // Disabling 3-D removes the outline the writer generated for its letters, but not an
        // outline the user chose (the flag tells them apart across save/reopen).
        if shape.format.three_d.is_none() && shape.format.generated_outline {
            shape.format.text_outline = None;
            shape.format.generated_outline = false;
        }
        Ok(json!({"shape": id}))
    })
}

/// A pane edit resends every 3-D field, and the parser clamps to the command's ranges. When the
/// raw number equals the stored one the user did not touch it, so a schema-valid imported value
/// outside those ranges (an imported `z` of 2000 pt, say) must survive instead of being clamped.
fn keep_unchanged(parsed: &mut Shape3d, prev: &Shape3d, p: &Json) {
    let Some(three_d) = p.get("threeD") else { return };
    // Exact after the f32 conversion: a different requested value must take effect.
    let same = |raw: Option<f64>, stored: Option<f32>| raw.zip(stored).is_some_and(|(raw, stored)| raw as f32 == stored);
    if let Some(f) = three_d.get("format").and_then(|f| f.as_object()) {
        if same(f.get("extrusionHeight").and_then(|v| v.as_f64()), prev.format.extrusion_height) {
            parsed.format.extrusion_height = prev.format.extrusion_height;
        }
        if same(f.get("contourWidth").and_then(|v| v.as_f64()), prev.format.contour_width) {
            parsed.format.contour_width = prev.format.contour_width;
        }
        if same(f.get("z").and_then(|v| v.as_f64()), prev.format.z) {
            parsed.format.z = prev.format.z;
        }
        for (key, parsed_bevel, prev_bevel) in [
            ("bevelTop", &mut parsed.format.bevel_top, prev.format.bevel_top),
            ("bevelBottom", &mut parsed.format.bevel_bottom, prev.format.bevel_bottom),
        ] {
            let (Some(raw), Some(mut bevel)) = (f.get(key).and_then(|b| b.as_object()), parsed_bevel.take()) else {
                continue;
            };
            // A bevel the user just enabled has no stored counterpart: keep it as parsed.
            let Some(prev) = prev_bevel else {
                *parsed_bevel = Some(bevel);
                continue;
            };
            if same(raw.get("width").and_then(|v| v.as_f64()), Some(prev.width)) {
                bevel.width = prev.width;
            }
            if same(raw.get("height").and_then(|v| v.as_f64()), Some(prev.height)) {
                bevel.height = prev.height;
            }
            *parsed_bevel = Some(bevel);
        }
    }
    if let (Some(camera), Some(prev_scene), Some(parsed_scene)) =
        (three_d.get("scene").and_then(|s| s.get("camera")).and_then(|c| c.as_object()), prev.scene.as_ref(), parsed.scene.as_mut())
        && same(camera.get("zoom").and_then(|v| v.as_f64()), prev_scene.camera.zoom)
    {
        parsed_scene.camera.zoom = prev_scene.camera.zoom;
    }
}

/// `threeD` for a shape: `{format?: {bevelTop?, bevelBottom?, material?, extrusionHeight?,
/// contourWidth?, z?}, scene?: {camera?, light?}}`, or `null` to clear it.
fn shape_three_d_param(p: &Json) -> Result<Option<Option<Shape3d>>> {
    let Some(v) = p.get("threeD") else { return Ok(None) };
    if v.is_null() {
        return Ok(Some(None));
    }
    let o = shape_3d_object(v, "")?;
    let mut shape = Shape3d::default();
    if let Some(f) = o.get("format") {
        shape.format = parse_sp3d(f)?;
    }
    if let Some(scene) = o.get("scene") {
        shape.scene = Some(parse_scene(scene)?);
    }
    Ok(Some(Some(shape)))
}

fn shape_3d_object<'a>(v: &'a Json, what: &str) -> Result<&'a serde_json::Map<String, Json>> {
    v.as_object().ok_or_else(|| bad("shape.set3D", format!("`threeD.{what}` must be an object")))
}

fn shape_3d_num(o: &serde_json::Map<String, Json>, key: &str) -> Result<Option<f64>> {
    match o.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|n| n.is_finite()).map(Some).ok_or_else(|| bad("shape.set3D", format!("`{key}` must be a number"))),
    }
}

fn shape_3d_text<'a>(o: &'a serde_json::Map<String, Json>, key: &str, what: &str) -> Result<Option<&'a str>> {
    match o.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad("shape.set3D", format!("`threeD.{what}.{key}` must be a string"))),
    }
}

fn shape_3d_choice<'a>(value: Option<&'a str>, allowed: &[&str], what: &str) -> Result<Option<&'a str>> {
    match value {
        None => Ok(None),
        Some(v) if allowed.contains(&v) => Ok(Some(v)),
        Some(v) => Err(bad("shape.set3D", format!("unknown {what} `{v}`"))),
    }
}

fn parse_rotation(v: &Json) -> Result<Rotation3d> {
    let o = shape_3d_object(v, "rotation")?;
    let deg = |key: &str| -> Result<f32> { Ok(shape_3d_num(o, key)?.map_or(0.0, |n| n.clamp(-360.0, 360.0) as f32)) };
    Ok(Rotation3d { x: deg("x")?, y: deg("y")?, z: deg("z")? })
}

fn parse_bevel(v: &Json) -> Result<Bevel3d> {
    let o = shape_3d_object(v, "bevel")?;
    let mut bevel = Bevel3d::default();
    if let Some(w) = shape_3d_num(o, "width")? {
        bevel.width = w.clamp(0.0, 1584.0) as f32;
    }
    if let Some(h) = shape_3d_num(o, "height")? {
        bevel.height = h.clamp(0.0, 1584.0) as f32;
    }
    if let Some(p) = shape_3d_text(o, "preset", "bevel")? {
        bevel.preset = BevelPreset::from_xml(p).ok_or_else(|| bad("shape.set3D", format!("unknown bevel preset `{p}`")))?;
    }
    Ok(bevel)
}

fn parse_sp3d(v: &Json) -> Result<Sp3d> {
    let o = shape_3d_object(v, "format")?;
    let mut format = Sp3d::default();
    if let Some(b) = o.get("bevelTop") {
        format.bevel_top = Some(parse_bevel(b)?);
    }
    if let Some(b) = o.get("bevelBottom") {
        format.bevel_bottom = Some(parse_bevel(b)?);
    }
    format.material = shape_3d_choice(shape_3d_text(o, "material", "format")?, MATERIALS_3D, "material")?.map(str::to_string);
    format.extrusion_height = shape_3d_num(o, "extrusionHeight")?.map(|n| n.clamp(0.0, 1584.0) as f32);
    format.contour_width = shape_3d_num(o, "contourWidth")?.map(|n| n.clamp(0.0, 1584.0) as f32);
    format.z = shape_3d_num(o, "z")?.map(|n| n.clamp(-1584.0, 1584.0) as f32);
    Ok(format)
}

fn parse_scene(v: &Json) -> Result<Scene3d> {
    let o = shape_3d_object(v, "scene")?;
    let mut scene = Scene3d::default();
    if let Some(c) = o.get("camera") {
        let c = shape_3d_object(c, "scene.camera")?;
        if let Some(p) = shape_3d_choice(shape_3d_text(c, "preset", "scene.camera")?, CAMERA_PRESETS_3D, "camera preset")? {
            scene.camera.preset = p.to_string();
        }
        scene.camera.fov = shape_3d_num(c, "fov")?.map(|n| n.clamp(0.0, 180.0) as f32);
        // DrawingML's zoom can be far smaller than the slider's usual range; clamping an
        // imported value here would rewrite untouched camera state on the next pane edit.
        scene.camera.zoom = shape_3d_num(c, "zoom")?.filter(|n| n.is_finite() && *n > 0.0).map(|n| n.clamp(1e-5, 1000.0) as f32);
        if let Some(r) = c.get("rotation") {
            scene.camera.rotation = Some(parse_rotation(r)?);
        }
    }
    if let Some(l) = o.get("light") {
        let l = shape_3d_object(l, "scene.light")?;
        if let Some(rig) = shape_3d_choice(shape_3d_text(l, "rig", "scene.light")?, LIGHT_RIGS_3D, "light rig")? {
            scene.light.rig = rig.to_string();
        }
        if let Some(dir) = shape_3d_choice(shape_3d_text(l, "direction", "scene.light")?, LIGHT_DIRECTIONS_3D, "light direction")? {
            scene.light.direction = dir.to_string();
        }
        if let Some(r) = l.get("rotation") {
            scene.light.rotation = Some(parse_rotation(r)?);
        }
    }
    // The pane (and any caller) passes the backdrop through as XML, so an edit to depth or
    // rotation does not drop the imported backdrop. Validate it as the inner `a:backdrop` child
    // fragment the writer persists, so a value XLSX would drop is refused instead of acknowledged.
    scene.backdrop = match shape_3d_text(o, "backdrop", "scene")? {
        None => None,
        Some(raw) => Some(gridcraft_xlsx::backdrop_fragment_xml(raw).ok_or_else(|| {
            bad("shape.set3D", "`threeD.scene.backdrop` must be the inner a:backdrop XML: one a:anchor (x,y,z), a:norm and a:up (dx,dy,dz)")
        })?),
    };
    Ok(scene)
}

/// The floating object a `{kind, id}` command names on the active sheet. Unknown kinds and
/// objects are errors, so a stale id never succeeds silently.
fn object_param(s: &Session, p: &Json, cmd: &str) -> Result<(usize, ObjRef)> {
    let id = u32_param(p, "id").ok_or_else(|| bad(cmd, "missing `id`"))?;
    let kind =
        str_param(p, "kind").and_then(ObjKind::parse).ok_or_else(|| bad(cmd, "kind must be chart, image, shape, slicer, equation or control"))?;
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let o = ObjRef::new(kind, id);
    if !d.wb.sheet(sheet).is_some_and(|sh| sh.has_object(o)) {
        return Err(bad(cmd, "no such object"));
    }
    // A locked form control on a protected sheet stays as it is.
    crate::cmd::controls::check_objects_unlocked(s, sheet, kind, &[id])?;
    Ok((sheet, o))
}

pub(super) fn delete_object(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.delete")?;
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.remove_object(o);
        Ok(json!({"deleted": o}))
    })
}

pub(super) fn move_object(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.move")?;
    let at = cell_param(s, p, "at")?;
    let rotation = f64_param(p, "rotation").filter(|v| v.is_finite());
    if rotation.is_some() {
        let ink = s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.shapes.iter().any(|x| x.id == o.id && x.kind == ShapeKind::Ink));
        if o.kind != ObjKind::Shape || ink {
            return Err(bad("object.move", "only shapes other than ink rotate"));
        }
        if s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
            return Err(EngineError::Other(PROTECTED.into()));
        }
    }
    edit(s, |cx| {
        let Some(a) = cx.sheet_mut(sheet)?.object_anchor_mut(o) else { return Err(bad("object.move", "no such object")) };
        if let Some(at) = at {
            a.cell = at;
        }
        if let Some(v) = f64_param(p, "dx") {
            a.dx = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
        }
        if let Some(v) = f64_param(p, "dy") {
            a.dy = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
        }
        if let Some(v) = f64_param(p, "width") {
            a.width = v.clamp(1.0, size_cap(a.width)) as f32;
        }
        if let Some(v) = f64_param(p, "height") {
            a.height = v.clamp(0.0, size_cap(a.height)) as f32;
        }
        if let Some(r) = rotation
            && let Some(shape) = cx.sheet_mut(sheet)?.shapes.iter_mut().find(|x| x.id == o.id)
        {
            shape.rotation = r.rem_euclid(360.0) as f32;
        }
        Ok(Json::Null)
    })
}

/// Sets an object's anchor mode (Excel's "Move and size with cells" / "Move but don't size with
/// cells" / "Don't move or size with cells"), so it follows — or ignores — its rows and columns
/// when the sheet is sorted or edited structurally.
pub(super) fn set_anchor_mode(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.setAnchorMode")?;
    let mode = anchor_mode_param(p).ok_or_else(|| bad("object.setAnchorMode", "mode must be moveAndSize, moveOnly or absolute"))?;
    edit(s, |cx| {
        let Some(a) = cx.sheet_mut(sheet)?.object_anchor_mut(o) else { return Err(bad("object.setAnchorMode", "no such object")) };
        a.mode = mode;
        Ok(json!({"mode": anchor_mode_name(mode)}))
    })
}
