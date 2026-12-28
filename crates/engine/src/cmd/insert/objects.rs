use super::{
    Anchor, CellPicture, CellRef, Color, EngineError, Image, Json, MAX_OBJECT_OFFSET, ObjKind, ObjRef, PROTECTED, Result, Session, Shape, ShapeKind,
    Sparkline, SparklineKind, anchor_mode_name, anchor_mode_param, bad, bool_param, cell_param, edit, f64_param, json, locked_cell_error, ok,
    size_cap, str_param, u32_param,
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
    let id = s.next_object_id();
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
    let id = s.next_object_id();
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
        format: Default::default(),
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

/// The objects a command names: `{objects: [{kind, id}, …]}`, or the single `{kind, id}` the
/// object commands have always taken. Repeated references name the object once. Anything else —
/// an empty list, an entry without a kind or an id, an unknown kind — is an error, so a stale or
/// malformed list never acts on part of what it named.
fn objects_param(p: &Json, cmd: &str) -> Result<Vec<ObjRef>> {
    let one = |v: &Json| -> Result<ObjRef> {
        let kind = v
            .get("kind")
            .and_then(Json::as_str)
            .and_then(ObjKind::parse)
            .ok_or_else(|| bad(cmd, "kind must be chart, image, shape, slicer, equation or control"))?;
        let id = v.get("id").and_then(Json::as_u64).and_then(|id| u32::try_from(id).ok()).ok_or_else(|| bad(cmd, "missing `id`"))?;
        Ok(ObjRef::new(kind, id))
    };
    let mut out: Vec<ObjRef> = Vec::new();
    match p.get("objects") {
        None => out.push(one(p)?),
        Some(Json::Array(list)) if !list.is_empty() => {
            for v in list {
                let o = one(v)?;
                if !out.contains(&o) {
                    out.push(o);
                }
            }
        }
        Some(_) => return Err(bad(cmd, "`objects` must be a non-empty array of {kind, id}")),
    }
    Ok(out)
}

/// The object `o` names, by identity: an equation named as a `shape`
/// (the alias the single-object commands have always accepted) is the
/// equation, so references to it under both kinds name one object.
fn canonical_ref(sh: &crate::model::Sheet, o: ObjRef) -> ObjRef {
    if o.kind == ObjKind::Shape && sh.shapes.iter().any(|x| x.id == o.id && x.kind == ShapeKind::Equation) {
        ObjRef::new(ObjKind::Equation, o.id)
    } else {
        o
    }
}

/// Checks every object `refs` names on the active sheet before a command changes anything: each
/// must exist under its kind, and a locked form control on a protected sheet stays as it is, as
/// for the single-object commands. Returns the sheet index and the references canonicalised by
/// object identity, deduplicated: an equation named as both `shape` and `equation` is one
/// object, copied, cut, deleted or moved once, never twice.
fn check_objects(s: &Session, refs: &[ObjRef], cmd: &str) -> Result<(usize, Vec<ObjRef>)> {
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let mut canonical: Vec<ObjRef> = Vec::with_capacity(refs.len());
    for o in refs {
        if !sh.has_object(*o) {
            return Err(bad(cmd, "no such object"));
        }
        let o = canonical_ref(sh, *o);
        if !canonical.contains(&o) {
            canonical.push(o);
        }
    }
    for kind in ObjKind::ALL {
        let ids: Vec<u32> = canonical.iter().filter(|o| o.kind == kind).map(|o| o.id).collect();
        if !ids.is_empty() {
            crate::cmd::controls::check_objects_unlocked(s, sheet, kind, &ids)?;
        }
    }
    Ok((sheet, canonical))
}

/// Clones of the objects `refs` names on `sheet`, in the order named. The caller checks the
/// references first ([`check_objects`]); one that is not there is an error, never left out.
fn clone_objects(s: &Session, sheet: usize, refs: &[ObjRef], cmd: &str) -> Result<Vec<crate::CopiedObject>> {
    use crate::CopiedObject;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let mut out = Vec::with_capacity(refs.len());
    for o in refs {
        let copied = match o.kind {
            ObjKind::Chart => sh.charts.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Chart {
                chart: c.clone(),
                preserved: sh.preserved.as_deref().and_then(|p| p.charts.iter().find(|k| k.id == o.id).cloned()),
            }),
            ObjKind::Image => sh.images.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Image(c.clone())),
            ObjKind::Shape => sh.shapes.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Shape(c.clone())),
            ObjKind::Equation => sh.shapes.iter().find(|c| c.id == o.id && c.kind == ShapeKind::Equation).map(|c| CopiedObject::Shape(c.clone())),
            ObjKind::Slicer => sh.slicers.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Slicer(c.clone())),
            ObjKind::Control => sh.controls.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Control(c.clone())),
        };
        out.push(copied.ok_or_else(|| bad(cmd, "no such object"))?);
    }
    Ok(out)
}

/// How far a duplicate or a paste lands from the original when the command gives no offset, in
/// points: enough to see both, as Excel offsets a pasted object.
const DUPLICATE_OFFSET: f64 = 12.0;

/// The offset a duplicate or paste command asks for: `dx`/`dy` in points, each defaulting to
/// [`DUPLICATE_OFFSET`] and held to the range `object.move` accepts for an offset.
fn offset_param(p: &Json) -> (f32, f32) {
    let one = |key: &str| f64_param(p, key).filter(|v| v.is_finite()).unwrap_or(DUPLICATE_OFFSET).clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
    (one("dx"), one("dy"))
}

/// Inserts clones of `objects` on `sheet`, each with a fresh workbook-unique id and its anchor
/// offset by (`dx`, `dy`) points from where it was copied, keeping their relative positions and
/// their order within each kind. One undo step. Returns the new objects in the order given.
fn insert_copies(
    s: &mut Session,
    sheet: usize,
    objects: &[crate::CopiedObject],
    carried: (&[crate::model::Macro], &[String]),
    dx: f32,
    dy: f32,
    cmd: &str,
) -> Result<Vec<ObjRef>> {
    use crate::CopiedObject;
    let (macros, missing_macros) = carried;
    // A slicer binds to a table on its own sheet (it holds no source sheet), so one copied
    // to a sheet without that table would be a dead card. Refuse the whole set before
    // anything is inserted; the clipboard keeps the copy for a paste on the right sheet.
    if let Some(dest) = s.doc()?.wb.sheet(sheet) {
        // Sheet protection locks drawing objects: inserting a picture or an equation on a
        // protected sheet is refused, so pasting or duplicating one there is too. The
        // whole set is refused before anything is inserted, and the clipboard keeps it.
        if dest.is_protected()
            && objects.iter().any(|o| match o {
                CopiedObject::Image(_) => true,
                CopiedObject::Shape(shape) => shape.kind == ShapeKind::Equation,
                _ => false,
            })
        {
            return Err(EngineError::Other(PROTECTED.into()));
        }
        for object in objects {
            if let CopiedObject::Slicer(slicer) = object
                && !dest.tables.iter().any(|t| t.name.eq_ignore_ascii_case(&slicer.table) && t.column_index(&slicer.column).is_some())
            {
                return Err(bad(
                    cmd,
                    format!("the slicer for table `{}` can't go on this sheet: paste it on the sheet with that table", slicer.table),
                ));
            }
        }
    }
    // Macros the copied buttons run, carried from another workbook: install each one
    // the destination does not already hold identically, under a fresh name when the
    // destination has a different macro of that name, and point the pasted buttons at
    // the installed copy. A button must never silently run whatever macro of that name
    // the destination happens to hold. Refused whole, before anything is inserted,
    // when the destination has no room for them.
    let mut installs: Vec<crate::model::Macro> = Vec::new();
    let mut renames: Vec<(String, String)> = Vec::new();
    {
        let dest_wb = &s.doc()?.wb;
        let dest_macros = &dest_wb.macros;
        // A name kept in a newer format is taken too: installing a readable macro
        // with it would leave the workbook holding two macros of one name. So is
        // a name an existing button already names but no macro defines:
        // installing under it would silently activate that button, which the
        // person neither pasted nor reassigned, so the carried macro installs
        // under a fresh name and only the pasted buttons point at it.
        let dangling: Vec<&str> = dest_wb
            .sheets
            .iter()
            .flat_map(|sh| sh.controls.iter())
            .filter_map(|c| match &c.action {
                Some(crate::model::ControlAction::Macro { name, .. }) => Some(name.as_str()),
                _ => None,
            })
            .filter(|name| !dest_macros.iter().any(|m| m.name.eq_ignore_ascii_case(name)) && crate::macros::kept_name(dest_wb, name).is_none())
            .collect();
        let taken = |name: &str, installs: &[crate::model::Macro]| {
            dest_macros.iter().chain(installs).any(|m| m.name.eq_ignore_ascii_case(name))
                || crate::macros::kept_name(dest_wb, name).is_some()
                || dangling.iter().any(|d| d.eq_ignore_ascii_case(name))
        };
        for mac in macros {
            // Already held identically, under its own name or a conflict name an
            // earlier paste installed it under: reuse that copy instead of
            // installing another identical macro on every paste.
            if let Some(existing) = dest_macros.iter().chain(&installs).find(|m| {
                let mut same = mac.clone();
                same.name = m.name.clone();
                // The shortcut is not carried (below), so it does not tell
                // an installed copy from the macro it came from.
                same.shortcut = m.shortcut.clone();
                same == **m
            }) {
                if existing.name != mac.name {
                    renames.push((mac.name.clone(), existing.name.clone()));
                }
                continue;
            }
            let mut name = mac.name.clone();
            if taken(&name, &installs) {
                for n in 2.. {
                    let suffix = format!(" ({n})");
                    let base: String = mac.name.chars().take(crate::model::MAX_MACRO_NAME.saturating_sub(suffix.chars().count())).collect();
                    name = format!("{base}{suffix}");
                    if !taken(&name, &installs) {
                        break;
                    }
                }
            }
            if name != mac.name {
                renames.push((mac.name.clone(), name.clone()));
            }
            let mut installed = mac.clone();
            installed.name = name;
            // The button needs the macro's steps, not its keyboard entry
            // point: a shortcut assigned in the source workbook must not
            // become live in this one unassigned, where it could invoke
            // the imported macro from the keyboard.
            installed.shortcut = None;
            // Validate as installed, under its conflict name: a macro that only
            // just fitted under its own name can exceed the size a save can hold
            // once renamed, and installing it would make the next save fail. The
            // whole paste is refused before anything is inserted.
            crate::macros::check(&installed).map_err(|e| bad(cmd, format!("the button's macro `{}` can't come with it: {e}", mac.name)))?;
            installs.push(installed);
        }
        // A copied button whose macro the source workbook did not define
        // brought no definition with it: when this workbook defines that
        // name, keeping it would silently bind the button to this
        // workbook's unrelated macro. Point it at a fresh name no macro
        // defines instead, so the binding stays unresolved, as it was.
        for name in missing_macros {
            if renames.iter().any(|(from, _)| from.eq_ignore_ascii_case(name)) {
                continue;
            }
            if !taken(name, &installs) {
                continue;
            }
            for n in 2.. {
                let suffix = format!(" ({n})");
                let base: String = name.chars().take(crate::model::MAX_MACRO_NAME.saturating_sub(suffix.chars().count())).collect();
                let fresh = format!("{base}{suffix}");
                if !taken(&fresh, &installs) && !renames.iter().any(|(_, to)| to.eq_ignore_ascii_case(&fresh)) {
                    renames.push((name.clone(), fresh));
                    break;
                }
            }
        }
        // Macros kept in a newer format count towards the limit too: a save writes
        // them with the readable ones, and the next open keeps only the limit.
        if crate::macros::count(dest_wb) + installs.len() > crate::model::MAX_MACROS {
            return Err(bad(cmd, "this workbook already holds the most macros it can; the buttons' macros can't come with them"));
        }
    }
    let ids = s.free_object_ids(objects.len());
    if ids.len() < objects.len() {
        return Err(bad(cmd, "no free object ids left in this workbook"));
    }
    let mut made: Vec<ObjRef> = Vec::with_capacity(objects.len());
    let mut copies: Vec<CopiedObject> = objects.to_vec();
    for (copy, id) in copies.iter_mut().zip(&ids) {
        let (kind, anchor) = match copy {
            CopiedObject::Chart { chart, preserved } => {
                chart.id = *id;
                if let Some(k) = preserved {
                    k.id = *id;
                }
                (ObjKind::Chart, &mut chart.anchor)
            }
            CopiedObject::Image(image) => {
                image.id = *id;
                (ObjKind::Image, &mut image.anchor)
            }
            CopiedObject::Shape(shape) => {
                shape.id = *id;
                (if shape.kind == ShapeKind::Equation { ObjKind::Equation } else { ObjKind::Shape }, &mut shape.anchor)
            }
            CopiedObject::Slicer(slicer) => {
                slicer.id = *id;
                (ObjKind::Slicer, &mut slicer.anchor)
            }
            CopiedObject::Control(control) => {
                control.id = *id;
                if let Some(crate::model::ControlAction::Macro { name, .. }) = &mut control.action
                    && let Some((_, renamed)) = renames.iter().find(|(from, _)| from.eq_ignore_ascii_case(name))
                {
                    *name = renamed.clone();
                }
                (ObjKind::Control, &mut control.anchor)
            }
        };
        anchor.dx += dx;
        anchor.dy += dy;
        made.push(ObjRef::new(kind, *id));
    }
    edit(s, |cx| {
        cx.wb.macros.extend(installs);
        let sh = cx.sheet_mut(sheet)?;
        for copy in copies {
            match copy {
                CopiedObject::Chart { chart, preserved } => {
                    // A kept chart part left behind by a removed chart can hold this id:
                    // free ids count live objects only. It is orphaned (the id was free),
                    // and the writer takes the first record with the id, so drop it rather
                    // than let it shadow the copied chart's own record (or be resurrected
                    // for a copied chart that brought none).
                    if let Some(p) = sh.preserved.as_mut().map(std::sync::Arc::make_mut) {
                        p.charts.retain(|k| k.id != chart.id);
                    }
                    if let Some(k) = preserved {
                        std::sync::Arc::make_mut(sh.preserved.get_or_insert_with(Default::default)).charts.push(k);
                    }
                    sh.charts.push(chart);
                }
                CopiedObject::Image(image) => sh.images.push(image),
                CopiedObject::Shape(shape) => sh.shapes.push(shape),
                CopiedObject::Slicer(slicer) => sh.slicers.push(slicer),
                CopiedObject::Control(control) => sh.controls.push(control),
            }
        }
        Ok(())
    })?;
    Ok(made)
}

/// `object.duplicate`: copies of the named objects on the same sheet, offset by `dx`/`dy` points
/// (12 each by default), as one undo step. Replies `{objects: [{kind, id}, …]}` with the copies.
pub(super) fn duplicate_objects(s: &mut Session, p: &Json) -> Result<Json> {
    let refs = objects_param(p, "object.duplicate")?;
    let (sheet, refs) = check_objects(s, &refs, "object.duplicate")?;
    let copies = clone_objects(s, sheet, &refs, "object.duplicate")?;
    let (dx, dy) = offset_param(p);
    let made = insert_copies(s, sheet, &copies, (&[], &[]), dx, dy, "object.duplicate")?;
    Ok(json!({"objects": made}))
}

/// `object.copy`: holds clones of the named objects on the object clipboard for `object.paste`.
/// With `cut: true` the originals are removed in the same step and the clipboard pastes once.
/// Copying objects replaces any copied cells, as the host clipboard holds one copy at a time.
pub(super) fn copy_objects(s: &mut Session, p: &Json) -> Result<Json> {
    s.check_authored_clipboard_replace("object.copy")?;
    let refs = objects_param(p, "object.copy")?;
    let (sheet, refs) = check_objects(s, &refs, "object.copy")?;
    let copies = clone_objects(s, sheet, &refs, "object.copy")?;
    let cut = bool_param(p, "cut").unwrap_or(false);
    if cut {
        edit(s, |cx| {
            let sh = cx.sheet_mut(sheet)?;
            for o in &refs {
                sh.remove_object(*o);
            }
            Ok(())
        })?;
    }
    let (source_doc, trust) = (s.doc()?.uid, s.doc()?.trust);
    // The macros the copied buttons run come with them, so a paste into another
    // workbook can install the very macro each button referred to.
    let mut macros: Vec<crate::model::Macro> = Vec::new();
    let mut missing_macros: Vec<String> = Vec::new();
    for copy in &copies {
        if let crate::CopiedObject::Control(control) = copy
            && let Some(crate::model::ControlAction::Macro { name, .. }) = &control.action
            && !macros.iter().any(|m| m.name.eq_ignore_ascii_case(name))
            && !missing_macros.iter().any(|m| m.eq_ignore_ascii_case(name))
        {
            match s.doc()?.wb.macros.iter().find(|m| m.name.eq_ignore_ascii_case(name)) {
                Some(mac) => macros.push(mac.clone()),
                // No definition to carry: remember the dangling name, so
                // a destination defining it does not capture the button.
                None => missing_macros.push(name.clone()),
            }
        }
    }
    let cut_from = if cut { Some((source_doc, s.next_object_cut_id())) } else { None };
    let id = s.next_clipboard_id();
    s.clipboard_seq = s.clipboard_seq.saturating_add(1);
    s.clipboard = None;
    s.undone_object_cut = None;
    s.recovered_object_cuts.clear();
    s.object_clipboard = Some(crate::ObjectClipboard { id, source_doc, macros, missing_macros, objects: copies, cut, pastes: 0, trust, cut_from });
    if let Some((doc, cut_id)) = cut_from {
        // Recorded now, not read back from the clipboard when the command or
        // group ends: a paste in the same group may consume it first, and the
        // step that removed the originals must still carry the cut event.
        let groups = s.groups_on(doc);
        s.pending_cut_records.push(crate::PendingCut { doc, id: cut_id, seq: s.clipboard_seq, groups });
    }
    Ok(json!({"objects": refs, "cut": cut}))
}

/// `object.paste`: the objects `object.copy` held, inserted on the active sheet with fresh ids,
/// offset from where they were copied. Each paste of a copy lands one step further (`dx`/`dy`
/// points a step, 12 by default); a cut pastes once, at the copied position unless an offset is
/// given, and then the clipboard is empty. Replies `{objects: [{kind, id}, …]}`.
pub(super) fn paste_objects(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(clip) = s.object_clipboard.clone() else {
        return Err(EngineError::Other("Nothing to paste.".into()));
    };
    // A workbook-authored action — a macro step or a command button — pastes
    // only what was copied from its own workbook: the session clipboard may
    // hold another workbook's objects, and approving the macro or button never
    // authorised importing whatever happens to be copied on a later run or
    // press. The copy stays pending for the person to paste themselves.
    if let Some(authored_doc) = s.authored_doc
        && clip.source_doc != authored_doc
    {
        return Err(bad("object.paste", "a macro or button can't paste objects copied from another workbook; copy them in this workbook first"));
    }
    // A cut made inside an undo group that is still open on its source (a
    // paused debugger run, say) is not transferable to another workbook yet:
    // the destination would commit its insertion while stopping the run could
    // still restore the originals, leaving both workbooks holding the group.
    // Pasting it back into its own workbook stays inside the group, and once
    // the group commits the cut pastes anywhere.
    if let Some((source, cut_id)) = clip.cut_from
        && source != s.doc()?.uid
        && s.pending_cut_records.iter().any(|pending| pending.id == cut_id && pending.groups.iter().any(|g| s.groups_on(source).contains(g)))
    {
        return Err(bad("object.paste", "the cut objects are still being edited in their workbook; finish or stop that run, then paste"));
    }
    // A cut whose originals an undo or rollback restored is not pasteable,
    // however its payload reached the clipboard (a group snapshot restored
    // after the source was undone, say): the originals are back.
    if let Some((_, cut_id)) = clip.cut_from
        && s.restored_object_cuts.contains(&cut_id)
    {
        return Err(bad("object.paste", "the cut objects are back in their workbook; cut them again to move them"));
    }
    // A cut a destination already accepted must not paste again,
    // however its payload reached the clipboard again (a discarded
    // destination returning it beside a redirected insertion, say):
    // an insertion still present in a workbook, or saved in a closed
    // destination's file, is the transfer standing. A destination
    // that saved this cut's paste and then undid it still holds the
    // objects in its saved file until that removal is saved:
    // redirecting the re-armed cut into another workbook before then
    // would leave the transfer durably in both. The claim releases
    // when that workbook saves the removal. Closing it without saving
    // the removal instead restores the saved insertion and consumes
    // the cut, so closing is not a way to redirect it. Pasting back
    // into that same workbook recreates its own insertion, so only
    // another workbook's saved claim blocks.
    if let Some((_, cut_id)) = clip.cut_from {
        let here = s.doc()?.uid;
        let mut already_accepted = false;
        let mut claimed = false;
        for (doc, record_clip, inserted, claim) in s.transfer_records() {
            if !record_clip.cut_from.is_some_and(|(_, id)| id == cut_id) {
                continue;
            }
            if claim.is_some() {
                // A retained claim is the transfer standing durably —
                // in a closed destination's file, or in a downloaded
                // copy. Pasting back into that same destination (its
                // insertion undone since the download) recreates its
                // own copy; anywhere else would duplicate it.
                if doc != here {
                    already_accepted = true;
                }
                continue;
            }
            if let Some(d) = s.docs.iter().find(|d| d.uid == doc) {
                let holds = |wb: &crate::model::Workbook| inserted.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
                if holds(&d.wb) {
                    already_accepted = true;
                } else if doc != here && holds(&d.saved) {
                    claimed = true;
                }
            }
        }
        if already_accepted {
            return Err(bad("object.paste", "the cut objects were already pasted into a workbook; undo that paste before pasting them elsewhere"));
        }
        if claimed {
            return Err(bad(
                "object.paste",
                "the cut objects are still in another workbook's saved file; save that workbook before pasting them elsewhere",
            ));
        }
    }
    let sheet = s.doc()?.wb.active_sheet();
    let step = clip.pastes.saturating_add(1) as f32;
    let (dx, dy) = if clip.cut && p.get("dx").is_none() && p.get("dy").is_none() {
        (0.0, 0.0)
    } else {
        let (dx, dy) = offset_param(p);
        (dx * step, dy * step)
    };
    // Within the source workbook the buttons' macros are already there; into another
    // workbook the carried definitions are installed with the objects.
    let same_workbook = clip.source_doc == s.doc()?.uid;
    let macros: &[crate::model::Macro] = if same_workbook { &[] } else { &clip.macros };
    let missing_macros: &[String] = if same_workbook { &[] } else { &clip.missing_macros };
    let made = insert_copies(s, sheet, &clip.objects, (macros, missing_macros), dx, dy, "object.paste")?;
    // A pasted form button carries its action: from an untrusted file it leaves the
    // destination untrusted, as a non-passive cell paste does. Passive objects (a picture,
    // a shape, a chart) carry nothing that runs and leave the trust alone.
    if clip.objects.iter().any(|o| matches!(o, crate::CopiedObject::Control(c) if c.action.is_some())) {
        let d = s.doc_mut()?;
        d.trust = d.trust.receive(clip.trust);
    }
    s.clipboard_seq = s.clipboard_seq.saturating_add(1);
    if clip.cut {
        s.object_clipboard = None;
        if let Some((_, cut_id)) = clip.cut_from {
            s.committed_object_cuts.insert(cut_id);
            s.mark_cut_spent(cut_id);
        }
        // Kept with the paste's undo step: undoing the paste re-arms the cut, so the
        // move can continue to another destination instead of losing the objects.
        // The record belongs to the groups open on the destination now, so rolling
        // one back discards it with the insertion.
        let doc = s.doc()?.uid;
        let groups = s.groups_on(doc);
        // Kept at session level as well as with the undo step: history is
        // bounded, and closing this workbook without saving must retract
        // every unsaved acceptance, not only those still in its history.
        s.transfer_pastes.push(crate::TransferPaste {
            doc,
            clip: clip.clone(),
            inserted: made.clone(),
            seq: s.clipboard_seq,
            path: None,
            saved_inserted: Vec::new(),
            exported: false,
        });
        s.pending_paste_cuts.push(crate::PendingPaste { doc, clip, inserted: made.clone(), seq: s.clipboard_seq, groups });
    } else if let Some(clip) = &mut s.object_clipboard {
        clip.pastes = clip.pastes.saturating_add(1);
    }
    Ok(json!({"objects": made}))
}

pub(super) fn delete_object(s: &mut Session, p: &Json) -> Result<Json> {
    let supplied = objects_param(p, "object.delete")?;
    let (sheet, refs) = check_objects(s, &supplied, "object.delete")?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        for o in &refs {
            sh.remove_object(*o);
        }
        // The single-object reply keeps its shape and the reference as
        // supplied — an equation deleted through its `shape` alias
        // replies `shape`, as it did before references were
        // canonicalised for deletion; several objects reply with the list.
        Ok(if supplied.len() == 1 { json!({"deleted": supplied.first()}) } else { json!({"deleted": refs}) })
    })
}

/// One entry of a multiple `object.move`: the object and the anchor parts it names.
type ObjectMove = (ObjRef, Option<CellRef>, Option<f64>, Option<f64>);

pub(super) fn move_object(s: &mut Session, p: &Json) -> Result<Json> {
    // Several objects at once, each to its own anchor: `{objects: [{kind, id, at?, dx?, dy?}, …]}`.
    // A group drag sends this, so the whole selection moves as one undo step. Size and rotation
    // stay single-object changes.
    if let Some(list) = p.get("objects") {
        let entries = list.as_array().ok_or_else(|| bad("object.move", "`objects` must be a non-empty array of {kind, id}"))?;
        if entries.is_empty() {
            return Err(bad("object.move", "`objects` must be a non-empty array of {kind, id}"));
        }
        // Parse each entry once and validate exactly the references that will move: a nested
        // `objects` list must not smuggle an unvalidated reference past the protection check.
        let mut moves: Vec<ObjectMove> = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.get("objects").is_some() {
                return Err(bad("object.move", "each entry names one object; nested `objects` lists are not accepted"));
            }
            if entry.get("width").is_some() || entry.get("height").is_some() || entry.get("rotation").is_some() {
                return Err(bad("object.move", "width, height and rotation move one object at a time"));
            }
            let o = objects_param(entry, "object.move")?.into_iter().next().ok_or_else(|| bad("object.move", "missing `kind` and `id`"))?;
            let mv = (o, cell_param(s, entry, "at")?, f64_param(entry, "dx"), f64_param(entry, "dy"));
            // A repeated reference moves once, to the last place it names.
            match moves.iter_mut().find(|m| m.0 == o) {
                Some(slot) => *slot = mv,
                None => moves.push(mv),
            }
        }
        let refs: Vec<ObjRef> = moves.iter().map(|m| m.0).collect();
        let (sheet, _) = check_objects(s, &refs, "object.move")?;
        // Canonicalise by identity and deduplicate again: an equation
        // named as both `shape` and `equation` moves once, to the last
        // place it names.
        if let Some(sh) = s.doc()?.wb.sheet(sheet) {
            let mut deduped: Vec<ObjectMove> = Vec::with_capacity(moves.len());
            for (o, at, dx, dy) in moves {
                let mv = (canonical_ref(sh, o), at, dx, dy);
                match deduped.iter_mut().find(|m| m.0 == mv.0) {
                    Some(slot) => *slot = mv,
                    None => deduped.push(mv),
                }
            }
            moves = deduped;
        }
        return edit(s, |cx| {
            let sh = cx.sheet_mut(sheet)?;
            for (o, at, dx, dy) in &moves {
                let Some(a) = sh.object_anchor_mut(*o) else { return Err(bad("object.move", "no such object")) };
                if let Some(at) = at {
                    a.cell = *at;
                }
                if let Some(v) = dx {
                    a.dx = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
                }
                if let Some(v) = dy {
                    a.dy = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
                }
            }
            Ok(Json::Null)
        });
    }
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
