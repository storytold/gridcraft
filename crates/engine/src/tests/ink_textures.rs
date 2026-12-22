//! Brush textures: importing, listing, removing, and what hostile input gets refused.

use std::io::Cursor;

use serde_json::json;

use super::s;

/// A solid PNG of `w`×`h`, enough for the store to accept and the engine to bound.
fn png(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(w, h, image::Rgba([30, 120, 200, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// The base64 a `draw.textureImport` call takes.
fn b64(bytes: &[u8]) -> String {
    crate::io::base64_encode(bytes)
}

/// Importing the same bytes twice lists one texture and reports the second import as not added.
#[test]
fn an_imported_texture_is_listed_and_reused() {
    let mut s = s();
    let bytes = png(16, 8);
    let first = s.execute("draw.textureImport", json!({"name": "stripes.png", "base64": b64(&bytes)})).unwrap();
    assert_eq!(first["added"], true);
    assert_eq!(first["width"], 16);
    assert_eq!(first["height"], 8);
    let id = first["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 32);
    let again = s.execute("draw.textureImport", json!({"name": "same.png", "base64": b64(&bytes)})).unwrap();
    assert_eq!(again["added"], false, "the same bytes reuse the entry");
    assert_eq!(again["id"].as_str().unwrap(), id);
    // The reused entry describes itself: the name it was first given, not the name this call
    // carried, so the answer and the store agree.
    assert_eq!(again["name"], "stripes.png", "the reused entry keeps its own name: {again}");
    let list = s.execute("draw.textureList", json!({})).unwrap();
    assert_eq!(list["textures"].as_array().unwrap().len(), 1);
    assert_eq!(list["textures"][0]["name"], "stripes.png");
    assert_eq!(list["textures"][0]["mime"], "image/png");
    assert_eq!(list["textures"][0]["bytes"].as_u64().unwrap() as usize, bytes.len());
}

/// Removing a texture drops it from the workbook and clears it from the pen that painted with it.
#[test]
fn removing_a_texture_forgets_it_and_clears_the_pen() {
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    let pen = s.execute("draw.pen", json!({"texture": id, "textureScale": 3})).unwrap();
    assert_eq!(pen["texture"], id.as_str());
    assert_eq!(pen["textureScale"], 3.0);
    let removed = s.execute("draw.textureRemove", json!({"id": id})).unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(s.execute("draw.textureRemove", json!({"id": id})).unwrap()["removed"], false);
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["textures"].as_array().unwrap().len(), 0);
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["texture"], "");
    // The pen no longer names a texture that is gone.
    assert!(s.execute("draw.pen", json!({"texture": id})).is_err());
}

/// An import and the pen change it makes undo as a single step.
#[test]
fn importing_is_one_undo_step() {
    let mut s = s();
    let bytes = png(8, 8);
    s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap();
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), 0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), 1);
}

/// Invalid base64, non-image bytes and oversized images are refused with a message and leave the store untouched.
#[test]
fn hostile_imports_are_refused() {
    let mut s = s();
    for (params, why) in [
        (json!({"name": "x.png", "base64": "!!!!"}), "invalid base64"),
        (json!({"name": "x.png", "base64": b64(b"not an image at all")}), "not an image"),
        (json!({"name": "x.gif", "base64": b64(b"GIF89a\x01\x00\x01\x00\x00\x00\x00")}), "not a PNG or JPEG"),
        (json!({"name": "x.png", "base64": b64(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3])}), "truncated"),
        (json!({"name": "x.png", "base64": b64(&vec![0u8; 16 * 1024 * 1024 + 1])}), "too large"),
        (json!({"path": ""}), "an empty path is no image chosen"),
        (json!({"path": "   "}), "a blank path is no image chosen"),
    ] {
        assert!(s.execute("draw.textureImport", params).is_err(), "{why} must be refused");
    }
    // The empty-path refusal names the action, not the OS: OK on an untouched dialog must say
    // what to do rather than `: No such file or directory`.
    let err = s.execute("draw.textureImport", json!({"path": ""})).unwrap_err().to_string();
    assert!(err.contains("choose a PNG or JPEG"), "the message must name the action: {err}");
}

/// The pen's repeat size is clamped to its documented range rather than trusted.
#[test]
fn the_pen_scale_is_kept_within_its_limits() {
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(s.execute("draw.pen", json!({"texture": id, "textureScale": 0.001})).unwrap()["textureScale"], 0.5);
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 10_000})).unwrap()["textureScale"], 512.0);
    // A finite JSON number too large for f32 reaches the maximum: narrowing first would turn it
    // into infinity and silently fall back to the default of 8.
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 1e300})).unwrap()["textureScale"], 512.0);
    // A value of the wrong type is an error now, not silently ignored.
    assert!(s.execute("draw.pen", json!({"textureScale": "junk"})).is_err(), "a non-numeric repeat size is refused");
    assert_eq!(s.execute("draw.pen", json!({"texture": ""})).unwrap()["texture"], "", "an empty id clears the texture");
}

/// Setting only a pen's texture or repeat size still counts as selecting that pen.
#[test]
fn choosing_a_texture_keeps_the_pen_in_hand() {
    // A command that only sets the pen's texture or its repeat size is still selecting the pen:
    // without that, the pen was put down at the moment its texture was chosen.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(s.execute("draw.pen", json!({"texture": id, "textureScale": 4})).unwrap()["tool"], "pen");
    assert_eq!(s.execute("draw.pen", json!({"texture": id})).unwrap()["tool"], "pen", "texture alone selects the pen");
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 2})).unwrap()["tool"], "pen", "the repeat size alone selects it too");
    assert_eq!(s.execute("draw.pen", json!({"on": false})).unwrap()["tool"], "", "an explicit off still puts it down");
}

/// A stroke whose texture was undone still commits, painting plainly instead of failing on the stale id.
#[test]
fn a_texture_undone_from_the_workbook_paints_plainly() {
    // The pen keeps its texture id in session state, which undo does not restore. A stroke must
    // still commit (plainly) rather than fail on an id the workbook no longer holds.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"texture": id})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["textures"].as_array().unwrap().len(), 0);
    // The query names the texture the pen paints with: a gone one paints plainly, so it is not
    // reported (the session keeps the id, so a redo brings the texture back).
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["texture"], "", "the gone texture is not the pen's texture");
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|i| i.texture.as_deref()), None, "the stroke paints plainly");
    // A caller that names a missing texture itself is still refused.
    assert!(s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]], "texture": id})).is_err());
}

/// Choosing a built-in effect clears the imported texture in hand, so the effect shows.
#[test]
fn choosing_an_effect_clears_the_texture_in_hand() {
    // The renderer gives an imported texture priority, so a session holding both would never
    // show the effect. The pen dropdown avoids this through draw.updatePen; draw.pen must too.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"texture": id})).unwrap();
    let pen = s.execute("draw.pen", json!({"effect": "galaxy"})).unwrap();
    assert_eq!(pen["texture"], "", "the effect replaces the imported texture: {pen}");
}

/// An explicit empty texture on a stroke is a plain stroke, not the pen's texture.
#[test]
fn an_explicit_empty_stroke_texture_paints_plainly() {
    // draw.pen and draw.updatePen treat "" as none; draw.stroke fell back to the session texture.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"texture": id})).unwrap();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]], "texture": ""})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|i| i.texture.as_deref()), None, "an explicit empty texture paints plainly");
}

/// An explicit plain stroke does not inherit the pen's built-in effect.
#[test]
fn an_explicit_plain_stroke_ignores_the_pen_s_effect() {
    // `texture: ""` is documented as an explicit plain stroke, so it must not paint the effect
    // the pen holds either.
    let mut s = s();
    s.execute("draw.pen", json!({"effect": "galaxy"})).unwrap();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]], "texture": ""})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|i| i.effect), None, "an explicit plain stroke paints plainly");
    // Without the explicit texture the effect is inherited, as before.
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|i| i.effect), Some(gridcraft_model::InkEffect::Galaxy), "the pen's effect is inherited");
}

/// The pen in hand is the gallery pen it was taken from, not a pen that looks like it.
#[test]
fn the_pen_in_hand_is_the_gallery_pen_it_came_from() {
    // Two pens with the same settings: the second is in hand, so changing or deleting the first
    // must leave the pen in hand alone. The appearance comparison the commands used to make
    // could not tell the two apart.
    let mut s = s();
    let first = s.execute("draw.addPen", json!({"brush": "pen", "color": "#C00000"})).unwrap()["id"].as_u64().unwrap();
    let second = s.execute("draw.addPen", json!({"brush": "pen", "color": "#C00000"})).unwrap()["id"].as_u64().unwrap();
    assert_ne!(first, second);
    let in_hand = s.execute("draw.pen", json!({"on": true})).unwrap();
    assert_eq!(in_hand["width"], 0.25, "the pen in hand is the one that was added last");
    s.execute("draw.updatePen", json!({"id": first, "width": 2.0})).unwrap();
    let in_hand = s.execute("draw.pen", json!({"on": true})).unwrap();
    assert_eq!(in_hand["width"], 0.25, "changing the other pen leaves the pen in hand alone");
    s.execute("draw.deletePen", json!({"id": first})).unwrap();
    let in_hand = s.execute("draw.pen", json!({"on": true})).unwrap();
    assert_eq!(in_hand["width"], 0.25, "deleting the other pen leaves the pen in hand alone");
    // The pen in hand does follow its own gallery entry.
    s.execute("draw.updatePen", json!({"id": second, "width": 3.0})).unwrap();
    let in_hand = s.execute("draw.pen", json!({"on": true})).unwrap();
    assert_eq!(in_hand["width"], 3.0, "the pen in hand follows its own gallery entry");
}

/// A removed brush texture stays in the undo history, and its image bytes are charged to it.
#[test]
fn a_removed_texture_is_charged_to_the_undo_budget() {
    // A varying image, so its encoded size is thousands of bytes and not a few.
    let mut image = image::RgbaImage::new(64, 64);
    for (x, y, p) in image.enumerate_pixels_mut() {
        *p = image::Rgba([(x % 251) as u8, (y % 253) as u8, ((x * y) % 247) as u8, 255]);
    }
    let mut encoded = Cursor::new(Vec::new());
    image.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
    let bytes = encoded.into_inner();
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap()["id"].as_str().unwrap().to_string();
    // A texture both snapshots hold is shared, and is charged to neither of them.
    let older = (*s.doc().unwrap().wb).clone();
    s.execute("cell.set", json!({"cell": "B2", "input": "x"})).unwrap();
    let newer = (*s.doc().unwrap().wb).clone();
    let shared = crate::history_retained_bytes(&older, &newer);
    assert!(shared < bytes.len(), "a shared texture is charged to neither snapshot: {shared}");
    // A removed texture stays in the older snapshot: its pixels are charged to it.
    let older = (*s.doc().unwrap().wb).clone();
    s.execute("draw.textureRemove", json!({"id": id})).unwrap();
    let newer = (*s.doc().unwrap().wb).clone();
    let removed = crate::history_retained_bytes(&older, &newer);
    assert!(removed >= bytes.len(), "the removed image is charged to the snapshot that keeps it: {removed}");
}

#[test]
fn removing_an_empty_texture_id_keeps_an_effect_only_pen() {
    let mut s = s();
    s.execute("draw.pen", json!({"effect": "galaxy"})).unwrap();
    let removed = s.execute("draw.textureRemove", json!({"id": ""})).unwrap();
    assert_eq!(removed["removed"], false);
    s.execute("draw.stroke", json!({"points": [[0, 0], [20, 20]]})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|ink| ink.effect), Some(gridcraft_model::InkEffect::Galaxy));
}

#[test]
fn removing_a_missing_texture_still_clears_a_stale_pen() {
    let mut s = s();
    let bytes = png(4, 4);
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"texture": id})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let removed = s.execute("draw.textureRemove", json!({"id": id})).unwrap();
    assert_eq!(removed["removed"], false);
    s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap();
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["texture"], "", "the stale pen reference was cleared");
}

#[test]
fn texture_remove_and_restoring_import_respect_a_protected_sheet() {
    let mut s = s();
    let bytes = png(4, 4);
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"texture": id})).unwrap();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    let err = s.execute("draw.textureRemove", json!({"id": id})).unwrap_err().to_string();
    assert!(err.contains("protected"), "{err}");
    assert!(s.doc().unwrap().wb.ink_texture(&id).is_some(), "the protected stroke's texture stays");
    // Remove it while unprotected; the stroke keeps the dangling id and paints plainly.
    s.execute("review.unprotectSheet", json!({})).unwrap();
    s.execute("draw.textureRemove", json!({"id": id})).unwrap();
    assert!(s.doc().unwrap().wb.ink_texture(&id).is_none());
    s.execute("review.protectSheet", json!({})).unwrap();
    let err = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap_err().to_string();
    assert!(err.contains("protected"), "restoring a protected stroke's texture is refused: {err}");
    assert!(s.doc().unwrap().wb.ink_texture(&id).is_none(), "the protected sheet's stroke stays plain");
}

/// A stroke painted with an imported texture keeps the colour it was given.
#[test]
fn a_textured_stroke_keeps_the_colour_it_was_given() {
    // The Galaxy pen, then an imported texture and a green colour: the renderer paints the image
    // (an imported texture wins over a built-in effect), so the stroke keeps the green the
    // preview showed, not Galaxy's base colour.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"effect": "galaxy"})).unwrap();
    s.execute("draw.pen", json!({"texture": id, "color": "#00B050"})).unwrap();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.ink.as_ref().and_then(|i| i.texture.as_deref()), Some(id.as_str()), "the stroke paints with the image");
    assert_eq!(shape.line, gridcraft_model::Color::from_hex("#00B050").unwrap(), "the stroke keeps the colour it was given");
    // A stroke that really paints with the built-in effect keeps the effect's base colour.
    s.execute("draw.pen", json!({"texture": "", "color": "#00B050"})).unwrap();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    let d = s.doc().unwrap();
    let shape = d.wb.sheets[0].shapes.last().expect("the stroke was committed");
    assert_eq!(shape.line, gridcraft_model::Color::from_hex("#5B3EA8").unwrap(), "the effect's own colour");
}

/// Choosing a built-in effect on a gallery pen replaces its imported texture, as `draw.pen` does.
#[test]
fn choosing_an_effect_on_a_gallery_pen_replaces_its_texture() {
    // The renderer gives an imported texture priority, so a pen holding both would never show the
    // effect the caller just chose.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    let pen_id = s.execute("draw.addPen", json!({"brush": "pen", "texture": id})).unwrap()["id"].as_u64().unwrap();
    let pen = s.execute("draw.updatePen", json!({"id": pen_id, "effect": "galaxy"})).unwrap();
    assert_eq!(pen["effect"], "galaxy");
    assert_eq!(pen["texture"], "", "the effect replaces the imported texture: {pen}");
    // A texture the caller names itself is kept, even with an effect.
    let pen = s.execute("draw.updatePen", json!({"id": pen_id, "effect": "lava", "texture": id})).unwrap();
    assert_eq!(pen["texture"], id, "an explicit texture is kept: {pen}");
}

/// An explicit repeat size is clamped into the documented range, a zero included.
#[test]
fn an_explicit_repeat_size_clamps_to_the_documented_range() {
    let mut s = s();
    // A zero is a number, so it is clamped to the minimum and not treated as "no value".
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 0})).unwrap()["textureScale"], 0.5);
    assert_eq!(s.execute("draw.pen", json!({"textureScale": -3})).unwrap()["textureScale"], 0.5);
    // The range's other end and a value beyond it.
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 0.5})).unwrap()["textureScale"], 0.5);
    assert_eq!(s.execute("draw.pen", json!({"textureScale": 10_000})).unwrap()["textureScale"], 512.0);
}

/// A stroke's points and colours are checked like every other parameter.
#[test]
fn a_malformed_stroke_point_or_colour_is_refused() {
    let mut s = s();
    // A point with a third coordinate is not an [x, y] pair: the extra number used to be dropped
    // without a word.
    let err = s.execute("draw.stroke", json!({"points": [[0, 0], [10, 10, 99]]})).unwrap_err().to_string();
    assert!(err.contains("[x, y] pair"), "{err}");
    // A colour that is not one is refused, like the other draw commands refuse it.
    let err = s.execute("draw.stroke", json!({"points": [[0, 0], [10, 10]], "color": "not-a-color"})).unwrap_err().to_string();
    assert!(err.contains("#RRGGBB"), "{err}");
    // A valid colour still commits.
    s.execute("draw.stroke", json!({"points": [[0, 0], [10, 10]], "color": "#C00000"})).unwrap();
}

/// A key restored from hand-edited JSON is compared in the canonical form the XLSX writer emits,
/// so it still blocks a fresh lowercase GUID with the same value.
#[test]
fn an_uppercase_restored_key_blocks_the_same_lowercase_guid() {
    let mut s = s();
    s.execute("draw.stroke", json!({"points": [[0, 0], [40, 40]]})).unwrap();
    let key = {
        let d = s.doc().unwrap();
        d.wb.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.key.clone()).expect("a stroke has a key")
    };
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().shapes[0].ink.as_mut().unwrap().key = Some(key.to_ascii_uppercase());
    let held = crate::cmd::draw::held_ink_keys(&s.doc().unwrap().wb);
    assert!(held.contains(&key), "the uppercase key must canonicalise to the GUID the writer writes");
}

/// Imported textures and their ids survive a save to and read from the JSON format.
#[test]
fn textures_travel_in_the_workbook_json() {
    let mut s = s();
    let bytes = png(6, 4);
    s.execute("draw.textureImport", json!({"name": "json.png", "base64": b64(&bytes)})).unwrap();
    let saved = s.execute("file.saveBytes", json!({"format": "json"})).unwrap();
    let mut back = super::s();
    back.execute("file.open", json!({"name": "book.json", "base64": saved["base64"]})).unwrap();
    let list = back.execute("draw.textureList", json!({})).unwrap();
    assert_eq!(list["textures"].as_array().unwrap().len(), 1);
    assert_eq!(list["textures"][0]["name"], "json.png");
}

/// A texture imports from a file path as well as from base64 bytes.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_texture_imports_from_a_path() {
    let dir = std::env::temp_dir().join(format!("gridcraft-texture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("stripes.png");
    std::fs::write(&path, png(9, 5)).unwrap();
    let mut s = s();
    let r = s.execute("draw.textureImport", json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(r["name"], "stripes.png", "the file name names the texture");
    assert_eq!(r["width"], 9);
    std::fs::remove_dir_all(&dir).ok();
}

/// Every brush's across width — pen width, highlighter height, pencil taper — is what its textured stroke and its preview both measure.
#[test]
fn the_across_width_is_what_each_brush_paints() {
    use crate::cmd::draw::{across_cm, ink_across, ink_height, ink_size_cm, ink_width};
    use crate::model::{Anchor, AnchorMode, Color, InkStyle, InkTool, Shape, ShapeKind};
    let shape = |tool: InkTool, (w_cm, h_cm): (f32, f32)| Shape {
        id: 1,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: gridcraft_core::CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 10.0, height: 10.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::Auto,
        text: "0,0;10,10".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { tool, width_cm: w_cm, height_cm: h_cm, ..InkStyle::default() }),
    };
    assert_eq!(across_cm(InkTool::Pen, 0.6, 0.6), 0.6);
    assert_eq!(across_cm(InkTool::Highlighter, 0.6, 1.2), 1.2, "a highlighter paints at its height");
    assert!((across_cm(InkTool::Pencil, 0.6, 3.6) - 0.48).abs() < 1e-6, "a pencil paints at 0.8 of its width");
    let pen = shape(InkTool::Pen, ink_size_cm(InkTool::Pen, 6.0));
    assert_eq!(ink_across(&pen), ink_width(&pen));
    let hl = shape(InkTool::Highlighter, ink_size_cm(InkTool::Highlighter, 6.0));
    assert_eq!(ink_across(&hl), ink_height(&hl), "twice the pen width");
    let pencil = shape(InkTool::Pencil, ink_size_cm(InkTool::Pencil, 6.0));
    assert!((ink_across(&pencil) - ink_width(&pencil) * 0.8).abs() < 0.01);
    // A legacy stroke without an InkStyle paints its legacy width.
    let legacy = Shape { ink: None, ..shape(InkTool::Pen, (0.6, 0.6)) };
    assert_eq!(ink_across(&legacy), ink_width(&legacy));
}

/// Changing or deleting a pen that differs only in repeat size leaves the scale the person draws at untouched.
#[test]
fn another_pens_scale_or_deletion_leaves_the_pen_in_hand_alone() {
    // Two pens on the same texture at different repeat sizes are not the same pen: changing or
    // deleting the one that is not in hand must not overwrite the scale the person is drawing at.
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    let other = s.execute("draw.addPen", json!({"brush": "pen", "texture": id, "textureScale": 2})).unwrap()["id"].as_u64().unwrap();
    let in_hand = s.execute("draw.addPen", json!({"brush": "pen", "texture": id, "textureScale": 9})).unwrap()["id"].as_u64().unwrap();
    assert_ne!(other, in_hand);
    s.execute("draw.updatePen", json!({"id": other, "textureScale": 5})).unwrap();
    let list = s.execute("draw.textureList", json!({})).unwrap();
    assert_eq!(list["texture"], id, "the pen in hand still paints with its texture");
    assert_eq!(list["textureScale"], 9.0, "and keeps its own repeat size");
    s.execute("draw.deletePen", json!({"id": other})).unwrap();
    let list = s.execute("draw.textureList", json!({})).unwrap();
    assert_eq!(list["texture"], id, "deleting the other pen leaves the pen in hand textured");
    assert_eq!(list["textureScale"], 9.0);
}

/// A path import larger than the texture cap is refused before the bytes are decoded.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_file_read_is_bounded_before_a_texture_import_parses_it() {
    let dir = std::env::temp_dir().join(format!("gridcraft-texture-bound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("small.png");
    std::fs::write(&path, b"1234").unwrap();
    let p = path.to_string_lossy().to_string();
    assert_eq!(crate::io::read_file_limited(&p, 4).unwrap(), b"1234");
    assert_eq!(crate::io::read_file_limited(&p, u64::MAX).unwrap(), b"1234", "a u64::MAX cap never overflows the sentinel byte");
    assert!(crate::io::read_file_limited(&p, 3).is_err(), "a file over the cap is refused before it is read whole");
    std::fs::remove_dir_all(&dir).ok();
}

/// Deleting an untextured pen that is not in hand does not reset the pen being drawn with.
#[test]
fn deleting_an_untextured_pen_with_another_scale_leaves_the_pen_in_hand_alone() {
    // Two untextured pens that differ only in their repeat size are still different pens:
    // deleting the one that is not in hand must not reset the pen being drawn with.
    let mut s = s();
    let other = s.execute("draw.addPen", json!({"brush": "pen", "textureScale": 2})).unwrap()["id"].as_u64().unwrap();
    let in_hand = s.execute("draw.addPen", json!({"brush": "pen", "textureScale": 7})).unwrap()["id"].as_u64().unwrap();
    assert_ne!(other, in_hand);
    s.execute("draw.deletePen", json!({"id": other})).unwrap();
    let list = s.execute("draw.textureList", json!({})).unwrap();
    assert_eq!(list["texture"], "", "no texture");
    assert_eq!(list["textureScale"], 7.0, "the pen in hand keeps its repeat size");
    // Deleting the pen that is in hand does put the default pen back.
    s.execute("draw.deletePen", json!({"id": in_hand})).unwrap();
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["textureScale"], 8.0, "the default pen's repeat size");
}

/// A JPEG imports as readily as a PNG, and the store records its own mime.
#[test]
fn a_jpeg_imports_and_keeps_its_mime() {
    let image = image::RgbImage::from_pixel(12, 7, image::Rgb([20, 90, 200]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Jpeg).unwrap();
    let mut s = s();
    let r = s.execute("draw.textureImport", json!({"name": "photo.jpg", "base64": b64(&bytes.into_inner())})).unwrap();
    assert_eq!(r["mime"], "image/jpeg");
    assert_eq!(r["width"], 12);
    assert_eq!(r["height"], 7);
    assert_eq!(s.execute("draw.textureList", json!({})).unwrap()["textures"][0]["mime"], "image/jpeg");
}

/// Images whose header is valid but whose size is over a cap, or whose pixels do not decode, are
/// refused and leave the store untouched.
#[test]
fn oversized_and_undecodable_images_are_refused() {
    // A CRC-32 as a PNG chunk carries it, so a header-only image fails on its size rather than
    // on a bad checksum.
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
    // A PNG whose header declares the size and whose first IDAT chunk is empty: the reader takes
    // the dimensions from the header, so the size limits are what refuses it. Without the IDAT
    // chunk the reader would fail on the header itself, before any limit was reached.
    let header = |w: u32, h: u32| {
        let mut body = b"IHDR".to_vec();
        body.extend_from_slice(&w.to_be_bytes());
        body.extend_from_slice(&h.to_be_bytes());
        body.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        v.extend_from_slice(&body);
        v.extend_from_slice(&crc32(&body).to_be_bytes());
        // The reader takes the dimensions once it sees the start of an IDAT chunk. The chunk's
        // data does not have to be a valid zlib stream for that: an empty one is enough.
        let idat = b"IDAT".to_vec();
        v.extend_from_slice(&0u32.to_be_bytes());
        v.extend_from_slice(&idat);
        v.extend_from_slice(&crc32(&idat).to_be_bytes());
        v
    };
    let png = png(8, 8);
    let truncated = png[..png.len() / 2].to_vec();
    let mut s = s();
    let good = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png)})).unwrap();
    assert_eq!(good["added"], true);
    let before = s.doc().unwrap().wb.ink_textures.len();
    for (bytes, why) in [(header(8193, 1), "over 8192 pixels a side"), (header(5000, 4000), "over 16 million pixels")] {
        // The size limits are what refuse these: a reader that never got that far would answer
        // "invalid image dimensions" instead, and the test would pass without them.
        let err = s.execute("draw.textureImport", json!({"name": "x.png", "base64": b64(&bytes)})).unwrap_err().to_string();
        assert!(err.contains("limited to 8192 pixels a side and 16 million pixels"), "{why}: {err}");
        assert_eq!(s.doc().unwrap().wb.ink_textures.len(), before, "{why}: the store is unchanged");
    }
    // An image whose pixels are truncated is refused as well.
    assert!(s.execute("draw.textureImport", json!({"name": "x.png", "base64": b64(&truncated)})).is_err(), "truncated pixels must be refused");
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), before, "the store is unchanged");
}

/// A full store refuses a new texture while still reusing the entry the same bytes already made.
#[test]
fn a_full_store_refuses_a_new_texture_but_reuses_an_existing_one() {
    use gridcraft_model::ink::{InkTexture, MAX_INK_TEXTURES};
    use std::sync::Arc;
    let mut s = s();
    let bytes = png(4, 4);
    let first = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&bytes)})).unwrap()["id"].as_str().unwrap().to_string();
    // Fill the store to its cap with distinct tiny textures.
    {
        let doc = s.doc_mut().unwrap();
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        while wb.ink_textures.len() < MAX_INK_TEXTURES {
            let mut data = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
            data.extend_from_slice(b"IHDR");
            data.extend_from_slice(&[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0, 0, 0, 0, 0]);
            data.extend_from_slice(&(wb.ink_textures.len() as u32).to_le_bytes());
            let texture = InkTexture::new("fill.png", "image/png", Arc::new(data), 2, 2).expect("valid");
            assert!(wb.add_ink_texture(texture).is_some());
        }
    }
    // A new image is refused: the store already holds its maximum.
    let err = s.execute("draw.textureImport", json!({"name": "b.png", "base64": b64(&png(6, 6))})).unwrap_err().to_string();
    assert!(err.contains("most brush textures"), "{err}");
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), MAX_INK_TEXTURES);
    // The same bytes as an entry already there still reuse it, even at the cap.
    let again = s.execute("draw.textureImport", json!({"name": "a-again.png", "base64": b64(&bytes)})).unwrap();
    assert_eq!(again["added"], false);
    assert_eq!(again["id"].as_str(), Some(first.as_str()));
    assert_eq!(s.doc().unwrap().wb.ink_textures.len(), MAX_INK_TEXTURES);
}

/// A rejected `draw.pen` leaves the pen in hand exactly as it was.
#[test]
fn a_rejected_pen_call_changes_nothing() {
    let mut s = s();
    let id = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("draw.pen", json!({"pen": 1, "width": 1.5})).unwrap();
    let before = s.execute("draw.textureList", json!({})).unwrap();
    let (tool, brush, color, width) = (s.draw_tool.clone(), s.draw_brush.clone(), s.draw_color.clone(), s.draw_width);
    // Each call names a valid change and one bad parameter: the valid part must not stick.
    for params in [
        json!({"pen": 3, "brush": "crayon"}),
        json!({"pen": 3, "color": "not-a-colour"}),
        json!({"pen": 3, "effect": "plaid"}),
        json!({"pen": 3, "texture": "ffffffffffffffffffffffffffffffff"}),
        json!({"pen": 3, "width": "wide"}),
        json!({"pen": 3, "textureScale": "big"}),
        json!({"pen": 99}),
    ] {
        assert!(s.execute("draw.pen", params.clone()).is_err(), "{params} must be refused");
        assert_eq!(s.draw_tool, tool, "{params}");
        assert_eq!(s.draw_brush, brush, "{params}");
        assert_eq!(s.draw_color, color, "{params}");
        assert_eq!(s.draw_width, width, "{params}");
        assert_eq!(s.execute("draw.textureList", json!({})).unwrap(), before, "{params}");
    }
    // The texture is still selectable with a valid call.
    assert_eq!(s.execute("draw.pen", json!({"texture": id})).unwrap()["texture"], id.as_str());
}

/// Points and pressure past the documented limits are errors, not silently cut data.
#[test]
fn stroke_limits_are_errors_not_truncation() {
    let mut s = s();
    let too_many: Vec<[f64; 2]> = (0..=crate::cmd::draw::MAX_STROKE_POINTS).map(|i| [i as f64, 0.0]).collect();
    let err = s.execute("draw.stroke", json!({"points": too_many})).unwrap_err().to_string();
    assert!(err.contains("at most"), "{err}");
    // One pressure per point at most.
    assert!(s.execute("draw.stroke", json!({"points": [[0, 0], [1, 1]], "pressure": [1, 2, 3]})).is_err());
    // Values outside 0..32767 and non-numbers are refused.
    for pressure in [json!([1, 40000]), json!([1, -1]), json!([1, "high"])] {
        assert!(s.execute("draw.stroke", json!({"points": [[0, 0], [1, 1]], "pressure": pressure})).is_err(), "{pressure}");
    }
    // A shorter pressure list is fine: the device simply stopped recording.
    s.execute("draw.stroke", json!({"points": [[0, 0], [1, 1]], "pressure": [100]})).unwrap();
    // A malformed point or a wrong-typed width is refused rather than skipped.
    assert!(s.execute("draw.stroke", json!({"points": [[0, 0], ["x", 1]]})).is_err());
    assert!(s.execute("draw.stroke", json!({"points": [[0, 0], [1, 1]], "width": "wide"})).is_err());
    // A finite coordinate past the sheet's own extent is refused: it would saturate the stroke's
    // box to an infinite anchor and format each point to hundreds of characters.
    let past_the_sheet = format!("±{:.0}", crate::cmd::draw::MAX_STROKE_COORD);
    for far in [1e300, -1e300, crate::cmd::draw::MAX_STROKE_COORD * 2.0] {
        let err = s.execute("draw.stroke", json!({"points": [[0, 0], [far, 1]]})).unwrap_err().to_string();
        assert!(err.contains(&past_the_sheet), "{err}");
    }
    // A stroke on a lower row sits past the round 10,000,000 this guard used to allow. The sheet
    // holds it, so it is accepted: a default-height row around 500,002 used to be dropped.
    s.execute("draw.stroke", json!({"points": [[0.0, 10_000_040.0], [10.0, 10_000_050.0]]})).unwrap();
    // The absolute coordinate is inside the sheet, but the trace stored on the shape is relative to
    // its start: a span the InkML reader and writer cannot round-trip is refused separately.
    let err = s.execute("draw.stroke", json!({"points": [[0, 0], [crate::cmd::draw::MAX_STROKE_TRACE * 2.0, 1]]})).unwrap_err().to_string();
    assert!(err.contains("spans at most"), "{err}");
    // The span bound itself is accepted.
    s.execute("draw.stroke", json!({"points": [[0, 0], [crate::cmd::draw::MAX_STROKE_TRACE, 1]]})).unwrap();
}

/// A texture import takes one source: giving both a path and base64 is refused.
#[test]
fn texture_import_rejects_two_sources() {
    let mut s = s();
    let err = s.execute("draw.textureImport", json!({"path": "a.png", "base64": b64(&png(4, 4))})).unwrap_err().to_string();
    assert!(err.contains("not both"), "{err}");
    assert!(s.doc().unwrap().wb.ink_textures.is_empty());
    // The answer names the mime and the store index as well as the id.
    let r = s.execute("draw.textureImport", json!({"name": "a.png", "base64": b64(&png(4, 4))})).unwrap();
    assert_eq!(r["mime"], "image/png");
    assert_eq!(r["index"], 0);
}
