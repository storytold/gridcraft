//! Floating pictures on the sheet, with original synthetic pictures.

use std::io::Cursor;

use egui::{Color32, Event, Modifiers, PointerButton, Pos2, Rect, Shape, TextureId, pos2, vec2};
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::{ObjKind, ObjRef};
use gridcraft_ui_egui::objects::Handle;
use gridcraft_ui_egui::{SheetApp, chartview};
use serde_json::json;

fn png(color: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(120, 60, image::Rgba(color));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::blank_harness(4)
}

fn picture_textures(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<TextureId> {
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => Some(mesh.texture_id),
            _ => None,
        })
        .collect()
}

/// Every painted floating-picture mesh in final paint order: `(shape_index, bounds, clip_rect)`.
fn picture_meshes(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<(usize, Rect, Rect)> {
    h.output()
        .shapes
        .iter()
        .enumerate()
        .filter_map(|(index, shape)| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => {
                let mut bounds = Rect::NOTHING;
                for v in &mesh.vertices {
                    bounds.extend_with(v.pos);
                }
                Some((index, bounds, shape.clip_rect))
            }
            _ => None,
        })
        .collect()
}

fn freeze_line_indices(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<usize> {
    let gray = Color32::from_gray(150);
    h.output()
        .shapes
        .iter()
        .enumerate()
        .filter_map(|(index, shape)| match &shape.shape {
            Shape::LineSegment { stroke, .. } if stroke.color == gray && (stroke.width - 1.0).abs() < 0.01 => Some(index),
            _ => None,
        })
        .collect()
}

fn click(h: &mut egui_kittest::Harness<'static, SheetApp>, p: Pos2) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerMoved(p));
        h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

fn split_pos(h: &egui_kittest::Harness<'static, SheetApp>) -> Pos2 {
    let geo = h.state().grid.geo.as_ref().unwrap();
    pos2(geo.cells.left() + geo.frozen_w, geo.cells.top() + geo.frozen_h)
}

/// Picture ids are per workbook, so two open workbooks both have a picture 1. Each must show its
/// own picture, even when the two are the same number of bytes: the texture cache used to tell
/// pictures apart by id and size alone, for the whole app.
#[test]
fn each_workbook_shows_its_own_picture() {
    let (green, red) = (png([24, 150, 110, 255]), png([200, 40, 40, 255]));
    assert_eq!(green.len(), red.len());
    let mut h = harness();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(&green), "at": "B2"})).unwrap();
    h.run_steps(4);
    let first = picture_textures(&h);
    assert_eq!(first.len(), 1, "the picture is painted");

    h.state_mut().run("file.new", json!({})).unwrap();
    h.state_mut().run("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(&red), "at": "B2"})).unwrap();
    h.run_steps(4);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.wb.active().unwrap().images[0].id, h.state().session.documents()[0].wb.active().unwrap().images[0].id);
    let second = picture_textures(&h);
    assert_eq!(second.len(), 1);
    assert_ne!(second, first, "another workbook's picture 1 has a texture of its own");

    // Closing the workbook and painting again leaves the first one's picture as it was.
    h.state_mut().run("file.close", json!({"force": true})).unwrap();
    h.run_steps(4);
    assert_eq!(picture_textures(&h), first);
}

/// #5270: floating images anchored in the scrollable area must clip behind frozen rows, frozen
/// columns and freeze divider lines (including on RTL sheets), and disappear once scrolled past.
#[test]
fn scrolled_pictures_clip_behind_frozen_panes_and_freeze_lines() {
    let img = gridcraft_engine::io::base64_encode(&png([20, 120, 200, 255]));
    let mut h = harness();
    h.state_mut().run("insert.picture", json!({"base64": img, "at": "E6", "width": 120, "height": 80})).unwrap();
    h.state_mut().run("view.freezePanes", json!({"cell": "C3"})).unwrap();
    h.run_steps(4);

    // Scroll vertically so the image's top edge moves into the frozen rows (rows 1..2).
    let (row_top_5, row_top_2, col_left_4, col_left_2) = {
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        (sh.row_top(5) as f32, sh.row_top(2) as f32, sh.col_left(4) as f32, sh.col_left(2) as f32)
    };
    h.state_mut().view_mut().unwrap().scroll.y = (row_top_5 - row_top_2) + 30.0;
    h.run_steps(4);
    let split = split_pos(&h);
    let meshes = picture_meshes(&h);
    assert_eq!(meshes.len(), 1, "partially scrolled image paints once in the scrolling pane");
    let (idx, bounds, clip) = meshes[0];
    assert!(bounds.top() < split.y && bounds.bottom() > split.y, "fixture straddles the horizontal freeze line: {bounds:?} vs {split:?}");
    assert!(clip.top() >= split.y - 0.01, "scrolling image must clip below frozen rows: clip={clip:?}, split={split:?}");
    assert!(clip.left() >= split.x - 0.01, "scrolling image must clip right of frozen cols: clip={clip:?}, split={split:?}");
    let lines = freeze_line_indices(&h);
    assert_eq!(lines.len(), 2, "both horizontal and vertical freeze lines are painted");
    assert!(lines.iter().all(|&line| line > idx), "freeze lines paint over scrolling images: lines={lines:?}, img={idx}");

    // Scroll horizontally too so the image also slides behind frozen columns A..B.
    h.state_mut().view_mut().unwrap().scroll.x = (col_left_4 - col_left_2) + 50.0;
    h.run_steps(4);
    let meshes = picture_meshes(&h);
    assert_eq!(meshes.len(), 1);
    let (_, bounds, clip) = meshes[0];
    assert!(bounds.left() < split.x && bounds.right() > split.x, "fixture straddles the vertical freeze line: {bounds:?} vs {split:?}");
    assert!(clip.left() >= split.x - 0.01 && clip.top() >= split.y - 0.01, "clipped to scrolling quadrant: {clip:?} vs {split:?}");

    // On an RTL sheet the frozen columns sit on the right, so the mirrored clip stays left of them.
    h.state_mut().run("view.rightToLeft", json!({"on": true})).unwrap();
    h.run_steps(4);
    let rtl_split_x = {
        let geo = h.state().grid.geo.as_ref().unwrap();
        geo.mirror_x(geo.cells.left() + geo.frozen_w)
    };
    let meshes = picture_meshes(&h);
    assert_eq!(meshes.len(), 1);
    assert!(meshes[0].2.right() <= rtl_split_x + 0.01, "RTL scrolling image clips left of frozen cols: {:?} vs {rtl_split_x}", meshes[0].2);
    h.state_mut().run("view.rightToLeft", json!({"on": false})).unwrap();

    // Scrolled completely behind frozen rows: nothing painted.
    h.state_mut().view_mut().unwrap().scroll.y = (row_top_5 - row_top_2) + 200.0;
    h.run_steps(4);
    assert!(picture_meshes(&h).is_empty(), "fully hidden image behind frozen rows must not paint");
}

/// Pictures anchored inside frozen panes stay visible in their own pane while scrolling, clip
/// against orthogonal frozen panes, and straddling pictures show in each pane they occupy.
#[test]
fn frozen_pane_and_straddling_pictures_render_in_their_own_panes() {
    let img = gridcraft_engine::io::base64_encode(&png([180, 70, 30, 255]));
    let mut h = harness();
    // Freeze A1:B2 (rows 0..2, cols 0..2).
    h.state_mut().run("view.freezePanes", json!({"cell": "C3"})).unwrap();
    // 1. Small picture wholly inside top-left frozen corner (A1).
    h.state_mut().run("insert.picture", json!({"base64": img, "at": "A1", "width": 30, "height": 16})).unwrap();
    // 2. Small picture inside top frozen rows (E1): scrolls horizontally behind frozen cols.
    h.state_mut().run("insert.picture", json!({"base64": img, "at": "E1", "width": 80, "height": 16})).unwrap();
    // 3. Small picture inside left frozen cols (A6): scrolls vertically behind frozen rows.
    h.state_mut().run("insert.picture", json!({"base64": img, "at": "A6", "width": 30, "height": 60})).unwrap();
    h.run_steps(4);

    let (row_top_5, row_top_2, col_left_4, col_left_2) = {
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        (sh.row_top(5) as f32, sh.row_top(2) as f32, sh.col_left(4) as f32, sh.col_left(2) as f32)
    };
    // Scroll so E1 partially crosses behind frozen col B, and A6 partially crosses behind frozen row 2.
    h.state_mut().view_mut().unwrap().scroll = vec2((col_left_4 - col_left_2) + 30.0, (row_top_5 - row_top_2) + 25.0);
    h.run_steps(4);
    let split = split_pos(&h);
    let meshes = picture_meshes(&h);
    assert_eq!(meshes.len(), 3, "each of the three frozen-strip/corner pictures paints once: {meshes:?}");
    // Top-left corner clip: right <= split.x, bottom <= split.y
    assert!(meshes.iter().any(|(_, _, c)| c.right() <= split.x + 0.01 && c.bottom() <= split.y + 0.01), "corner pane: {meshes:?}");
    // Top frozen rows clip: left >= split.x, bottom <= split.y
    assert!(meshes.iter().any(|(_, _, c)| c.left() >= split.x - 0.01 && c.bottom() <= split.y + 0.01), "top frozen pane: {meshes:?}");
    // Left frozen cols clip: right <= split.x, top >= split.y
    assert!(meshes.iter().any(|(_, _, c)| c.right() <= split.x + 0.01 && c.top() >= split.y - 0.01), "left frozen pane: {meshes:?}");

    // Straddling picture: anchored at A1 with height taller than frozen row 1.
    let mut h2 = harness();
    h2.state_mut().run("insert.picture", json!({"base64": img, "at": "A1", "width": 60, "height": 80})).unwrap();
    h2.state_mut().run("view.freezePanes", json!({"cell": "A2"})).unwrap();
    h2.run_steps(4);
    let split2 = split_pos(&h2);
    let at_zero = picture_meshes(&h2);
    assert_eq!(at_zero.len(), 2, "straddling picture renders seamlessly across both panes at scroll=0");
    assert!(at_zero.iter().any(|(_, _, c)| c.bottom() <= split2.y + 0.01));
    assert!(at_zero.iter().any(|(_, _, c)| c.top() >= split2.y - 0.01));
    // Scroll far down: only the top frozen slice remains visible.
    h2.state_mut().view_mut().unwrap().scroll.y = 300.0;
    h2.run_steps(4);
    let scrolled = picture_meshes(&h2);
    assert_eq!(scrolled.len(), 1, "scrolling portion disappears while frozen slice stays pinned");
    assert!(scrolled[0].2.bottom() <= split2.y + 0.01);
}

/// Clicking a frozen cell over the hidden part of a scrolled image (or its hidden resize handle)
/// must select the frozen cell rather than the obscured image; the visible part stays interactive.
#[test]
fn hidden_image_area_and_handles_behind_frozen_rows_do_not_intercept_clicks() {
    let img = gridcraft_engine::io::base64_encode(&png([40, 160, 80, 255]));
    let mut h = harness();
    let id = h.state_mut().run("insert.picture", json!({"base64": img, "at": "B5", "width": 100, "height": 90})).unwrap()["image"].as_u64().unwrap()
        as u32;
    let obj = ObjRef::new(ObjKind::Image, id);
    // Also place a shape at D5 to verify consistent hit-testing across floating objects.
    h.state_mut().run("insert.shape", json!({"kind": "rectangle", "at": "D5", "width": 100, "height": 90})).unwrap();
    h.state_mut().run("view.freezePanes", json!({"cell": "A3"})).unwrap();
    h.run_steps(4);

    // Scroll so the top ~35pt of B5/D5 sit behind frozen rows 1..2 while the bottom ~55pt show below.
    let (row_top_4, row_top_2) = {
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        (sh.row_top(4) as f32, sh.row_top(2) as f32)
    };
    h.state_mut().view_mut().unwrap().scroll.y = (row_top_4 - row_top_2) + 35.0;
    h.run_steps(4);

    let (b2_center, d2_center, visible_bottom, split, hidden_top_edge_probe, bottom_handle_pt) = {
        let app = h.state();
        let sh = app.session.active().unwrap().wb.active().unwrap();
        let geo = app.grid.geo.as_ref().unwrap();
        let split = pos2(geo.cells.left() + geo.frozen_w, geo.cells.top() + geo.frozen_h);
        let r = chartview::object_rect(geo, sh, obj).unwrap();
        assert!(r.top() < split.y && r.bottom() > split.y);
        let b2 = geo.screen_cell_rect(sh, CellRef::new(1, 1)).center();
        let d2 = geo.screen_cell_rect(sh, CellRef::new(1, 3)).center();
        assert!(r.contains(b2), "B2 lies directly over the hidden top of the image");
        (b2, d2, pos2(r.center().x, (split.y + r.bottom()) * 0.5), split, pos2(r.center().x, split.y + 2.0), Handle::Bottom.pos(r))
    };

    // Clicking frozen B2 selects cell B2, not the image behind it; same for D2 over the shape.
    click(&mut h, b2_center);
    assert_eq!(h.state().selected_object, None, "hidden part of image under frozen row must not be hit");
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(1, 1));
    click(&mut h, d2_center);
    assert_eq!(h.state().selected_object, None, "hidden part of shape under frozen row must not be hit");
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(1, 3));

    // Clicking the visible portion below the freeze line selects the image.
    click(&mut h, visible_bottom);
    assert_eq!(h.state().selected_object, Some(obj));

    // While selected, handles hidden above the freeze line cannot be grabbed (neither over the
    // frozen row nor by their reach spilling across the freeze line), while visible handles work.
    {
        let app = h.state();
        let sh = app.session.active().unwrap().wb.active().unwrap();
        let geo = app.grid.geo.as_ref().unwrap();
        let r = chartview::object_rect(geo, sh, obj).unwrap();
        assert_eq!(chartview::selected_handle(app, geo, sh, Handle::Top.pos(r)), None);
        assert_eq!(chartview::selected_handle(app, geo, sh, Handle::TopLeft.pos(r)), None);
        // Even if the top edge sits only 3px behind the freeze line, a press inside the scrolling
        // pane must not grab the hidden Top handle.
        let near_scroll = (row_top_4 - row_top_2) + 3.0;
        let geo_near = gridcraft_ui_egui::grid::Geo::new(sh, geo.rect, vec2(0.0, near_scroll));
        assert_eq!(chartview::selected_handle(app, &geo_near, sh, hidden_top_edge_probe), None);
        assert!(matches!(chartview::selected_handle(app, geo, sh, bottom_handle_pt), Some((o, _, Handle::Bottom)) if o == obj));
        assert!(bottom_handle_pt.y > split.y);
    }

    // Clicking frozen B2 while the image is selected clears the object selection and selects B2.
    click(&mut h, b2_center);
    assert_eq!(h.state().selected_object, None);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(1, 1));
}

/// A rotated shape anchored on the scrolling side of a freeze line (row == fr or col == fc) must
/// never project into the frozen pane — neither painted nor hit-testable — even when scrolled far
/// away.
#[test]
fn rotated_shape_at_freeze_edge_does_not_bleed_into_frozen_pane() {
    let fill = Color32::from_rgb(0x22, 0x77, 0xCC);
    let mut h = harness();
    // Freeze row 1 and column A (split at B2).
    h.state_mut().run("view.freezePanes", json!({"cell": "B2"})).unwrap();
    let id =
        h.state_mut().run("insert.shape", json!({"kind": "rectangle", "at": "B2", "width": 80, "height": 80, "fill": "2277CC"})).unwrap()["shape"]
            .as_u64()
            .unwrap() as u32;
    h.state_mut().run("object.move", json!({"kind": "shape", "id": id, "rotation": 45.0})).unwrap();
    h.state_mut().select_object_id(Some(id));
    h.run_steps(4);

    // Scroll far down and right so the rotated shape is completely off-screen in the scrolling pane.
    h.state_mut().view_mut().unwrap().scroll = vec2(2000.0, 2000.0);
    h.run_steps(4);

    let leaked_shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter(|s| match &s.shape {
            Shape::Path(p) => p.fill == fill,
            Shape::Rect(r) => r.fill == fill,
            _ => false,
        })
        .collect();
    assert!(leaked_shapes.is_empty(), "scrolled-away rotated shape must not paint in frozen panes: {leaked_shapes:?}");

    // Points right above and left of the freeze split (inside frozen row 1 / frozen col A) must not
    // hit the rotated shape or its handles.
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let split = pos2(geo.cells.left() + geo.frozen_w, geo.cells.top() + geo.frozen_h);
    let in_frozen_row = pos2(split.x + 40.0, split.y - 4.0);
    let in_frozen_col = pos2(split.x - 4.0, split.y + 40.0);
    assert!(geo.cells.contains(in_frozen_row) && geo.cells.contains(in_frozen_col));
    assert_eq!(chartview::hit(app, geo, sh, in_frozen_row), None);
    assert_eq!(chartview::hit(app, geo, sh, in_frozen_col), None);
    assert_eq!(chartview::selected_handle(app, geo, sh, in_frozen_row), None);
    assert_eq!(chartview::selected_handle(app, geo, sh, in_frozen_col), None);
    assert_eq!(chartview::selected_rotate(app, geo, sh, in_frozen_row), None);
}

/// A vertical slider anchored in a frozen row and pressed on its scrolled part keeps that pane's
/// projection while held, so a still pointer leaves its value and linked cell unchanged.
#[test]
fn a_slider_held_in_the_scrolling_pane_keeps_its_value_under_a_still_pointer() {
    let mut h = harness();
    let id = h
        .state_mut()
        .run("insert.slider", json!({"at": "A1", "width": 20, "height": 200, "horizontal": false, "value": 50, "link": "D1"}))
        .unwrap()["control"]
        .as_u64()
        .unwrap() as u32;
    h.state_mut().run("view.freezePanes", json!({"cell": "A2"})).unwrap();
    h.run_steps(4);
    h.state_mut().view_mut().unwrap().scroll.y = 40.0;
    h.run_steps(4);
    let control = |h: &egui_kittest::Harness<'static, SheetApp>| {
        h.state().session.active().unwrap().wb.active().unwrap().controls.iter().find(|c| c.id == id).cloned().unwrap()
    };
    let thumb = {
        let app = h.state();
        let sh = app.session.active().unwrap().wb.active().unwrap();
        let geo = app.grid.geo.as_ref().unwrap();
        // The scrolling pane shows the slider shifted up by the scroll.
        let r = chartview::object_rect(geo, sh, ObjRef::new(ObjKind::Control, id)).unwrap().translate(vec2(0.0, -40.0 * geo.z));
        gridcraft_ui_egui::form_controls::slider_parts(r, &control(&h), geo.z).1.center()
    };
    assert!(thumb.y > split_pos(&h).y, "the thumb shows in the scrolling pane: {thumb:?}");
    assert_eq!(control(&h).value, 50);
    let d1 =
        |h: &egui_kittest::Harness<'static, SheetApp>| h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse("D1").unwrap());
    let linked = d1(&h);

    h.run_steps(30);
    h.input_mut().events.push(Event::PointerMoved(thumb));
    h.input_mut().events.push(Event::PointerButton { pos: thumb, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(4);
    assert!(h.state().grid.control.is_some(), "the press works the slider");
    assert_eq!(control(&h).value, 50, "a still pointer doesn't move the thumb");
    assert_eq!(d1(&h), linked, "the linked cell keeps its value");
    h.input_mut().events.push(Event::PointerButton { pos: thumb, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(control(&h).value, 50);
}

/// A text box anchored in a frozen row shows only its frozen slice once the rows scroll, so its
/// editor stops at the freeze line: a press on the scrolling cells below commits the edit.
#[test]
fn a_text_box_editor_in_frozen_rows_stops_at_the_freeze_line_once_scrolled() {
    let mut h = harness();
    let id = h.state_mut().run("insert.textBox", json!({"at": "A1", "width": 200, "height": 200, "text": "Note"})).unwrap()["shape"].as_u64().unwrap()
        as u32;
    h.state_mut().run("view.freezePanes", json!({"cell": "A2"})).unwrap();
    h.run_steps(4);
    assert!(h.state_mut().begin_text_box_edit(id));
    h.run_steps(4);
    let below = {
        let app = h.state();
        let sh = app.session.active().unwrap().wb.active().unwrap();
        let geo = app.grid.geo.as_ref().unwrap();
        let r = chartview::object_rect(geo, sh, ObjRef::new(ObjKind::Shape, id)).unwrap();
        pos2(r.center().x, split_pos(&h).y + 40.0)
    };
    // Unscrolled, the box is one piece across the freeze line, and so is its editor.
    click(&mut h, below);
    assert!(h.state().text_box_editor.is_some(), "a press inside the unscrolled box keeps editing");

    h.state_mut().view_mut().unwrap().scroll.y = 300.0;
    h.run_steps(4);
    click(&mut h, below);
    assert!(h.state().text_box_editor.is_none(), "a press on the scrolling cells commits the edit");
}

/// A button and a spin button anchored in a frozen row and pressed on their scrolled part: their
/// projection in the scrolling pane reaches up under the column headers, but a release or a held
/// arrow there doesn't work them. Only the pane the press landed in counts.
#[test]
fn a_held_control_does_not_work_from_under_the_column_headers() {
    type H = egui_kittest::Harness<'static, SheetApp>;
    let mut h = harness();
    let macro_steps = json!([{"command": "cell.set", "params": {"cell": "H1", "input": "pressed"}}]);
    h.state_mut().run("macro.save", json!({"name": "Mark", "steps": macro_steps})).unwrap();
    let id = |v: serde_json::Value| v["control"].as_u64().unwrap() as u32;
    let button = id(h.state_mut().run("insert.button", json!({"at": "A1", "width": 60, "height": 200, "macro": "Mark"})).unwrap());
    let spin = id(h.state_mut().run("insert.spinButton", json!({"at": "C1", "width": 20, "height": 200, "max": 100, "value": 50})).unwrap());
    h.state_mut().run("view.freezePanes", json!({"cell": "A2"})).unwrap();
    h.run_steps(4);
    h.state_mut().view_mut().unwrap().scroll.y = 40.0;
    h.run_steps(30);
    // Just below the freeze line (the scrolled part) and just above the cells (the column header).
    let points = |h: &H, id: u32| {
        let geo = h.state().grid.geo.as_ref().unwrap();
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        let x = chartview::object_rect(geo, sh, ObjRef::new(ObjKind::Control, id)).unwrap().center().x;
        (pos2(x, split_pos(h).y + 10.0), pos2(x, geo.cells.top() - 10.0))
    };
    let press = |h: &mut H, p: Pos2, pressed: bool| {
        h.input_mut().events.push(Event::PointerMoved(p));
        h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    };
    let h1 = |h: &H| h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse("H1").unwrap());
    let value = |h: &H| h.state().session.active().unwrap().wb.active().unwrap().controls.iter().find(|c| c.id == spin).unwrap().value;

    // The button: released over the column header, it doesn't run; released on it, it does.
    let (on, header) = points(&h, button);
    press(&mut h, on, true);
    assert_eq!(h.state().grid.control.as_ref().map(|g| g.id), Some(button), "the press works the button");
    press(&mut h, header, false);
    assert_eq!(h1(&h), Value::Empty, "a release over the column header doesn't press the button");
    press(&mut h, on, true);
    press(&mut h, on, false);
    assert_eq!(h1(&h), Value::text("pressed"), "a release on the button presses it");

    // The spin button's up arrow: one step on the press, no repeats while held over the header.
    let (on, header) = points(&h, spin);
    press(&mut h, on, true);
    assert_eq!(h.state().grid.control.as_ref().map(|g| g.id), Some(spin), "the press works the spin button");
    let stepped = value(&h);
    assert_ne!(stepped, 50, "the press steps the spin button once");
    h.input_mut().events.push(Event::PointerMoved(header));
    h.run_steps(60);
    assert_eq!(value(&h), stepped, "a held arrow doesn't repeat over the column header");
    press(&mut h, header, false);
}
