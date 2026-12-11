//! Synthetic workbooks for Control viewport scrolling with a live rendered grid.

use crate::common::Harness;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

fn request(h: &mut Harness, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    let Outcome::Done(reply) = handle(h.state_mut(), &ctx, method, &params) else { panic!("{method} must reply immediately") };
    reply
}

fn call(h: &mut Harness, method: &str, params: Json) -> Json {
    let reply = request(h, method, params);
    assert_eq!(reply["ok"], true, "{method}: {reply}");
    reply["result"].clone()
}

fn scroll(h: &mut Harness, x: f32, y: f32) {
    assert_eq!(call(h, "ui.inspect", json!({}))["scroll"], json!([x, y]));
    assert_eq!(h.state().grid.geo.as_ref().unwrap().scroll, egui::vec2(x, y));
}

fn cell_position(h: &Harness, addr: &str) -> egui::Pos2 {
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    app.grid.geo.as_ref().unwrap().cell_rect(sh, CellRef::parse(addr).unwrap()).min
}

#[test]
fn control_scroll_keeps_frozen_cells_selection_draft_and_other_window() {
    let mut h = crate::support::blank_harness(4);
    call(&mut h, "view.freezePanes", json!({"cell": "B3"}));
    call(&mut h, "cell.set", json!({"cell": "A1", "input": "first"}));
    call(&mut h, "cell.set", json!({"cell": "A1", "input": "second"}));
    call(&mut h, "edit.undo", json!({}));
    let first = h.state().session.active_window().unwrap();
    call(&mut h, "view.scrollTo", json!({"x": 96, "y": 140}));
    h.run_steps(3);
    scroll(&mut h, 96.0, 140.0);

    call(&mut h, "view.newWindow", json!({}));
    h.run_steps(3);
    let second = h.state().session.active_window().unwrap();
    assert_ne!(first, second);
    let geo = h.state().grid.geo.as_ref().unwrap();
    assert_eq!((geo.fr, geo.fc), (2, 1));
    let frozen = cell_position(&h, "A1");
    let moving = cell_position(&h, "D5");

    // The three calls share a pass, with selection reveal still queued when scrolling is requested.
    call(&mut h, "selection.set", json!({"range": "B2:C3,D5:E6", "active": "D5"}));
    call(&mut h, "ui.edit.begin", json!({"text": "uncommitted draft"}));
    let editor = call(&mut h, "ui.inspect", json!({}))["editor"].clone();
    assert_eq!(editor["text"], "uncommitted draft");
    let (selection, workbook_state) = {
        let d = h.state().session.doc().unwrap();
        assert_eq!(d.selection.ranges.len(), 2);
        assert_eq!(d.selection.active, CellRef::parse("D5").unwrap());
        assert!(!d.undo.is_empty() && !d.redo.is_empty());
        (d.selection.clone(), (d.is_dirty(), d.undo.len(), d.redo.len()))
    };

    call(&mut h, "view.scrollTo", json!({"x": 640, "y": 510}));
    h.run_steps(3);
    scroll(&mut h, 640.0, 510.0);
    assert_eq!(cell_position(&h, "A1"), frozen);
    let scrolled = cell_position(&h, "D5");
    assert!(scrolled.x < moving.x && scrolled.y < moving.y);
    assert_eq!(call(&mut h, "ui.inspect", json!({}))["editor"], editor);
    let d = h.state().session.doc().unwrap();
    assert_eq!(d.selection, selection);
    assert_eq!((d.is_dirty(), d.undo.len(), d.redo.len()), workbook_state);
    assert_eq!(h.state().session.active_window(), Some(second));

    call(&mut h, "ui.edit.cancel", json!({}));
    call(&mut h, "window.activate", json!({"window": first}));
    h.run_steps(3);
    scroll(&mut h, 96.0, 140.0);

    call(&mut h, "view.scrollTo", json!({"y": 100_000_000}));
    h.run_steps(3);
    let y = h.state().grid.geo.as_ref().unwrap().scroll.y;
    assert!(y > 140.0 && y < 100_000_000.0, "expected the worksheet scroll limit, got {y}");
    scroll(&mut h, 96.0, y);
}

#[test]
fn control_scroll_uses_page_layout_units_and_rejects_invalid_offsets_atomically() {
    let mut h = crate::support::blank_harness(4);
    call(&mut h, "view.pageLayout", json!({}));
    h.run_steps(3);
    assert!(h.state().grid.geo.as_ref().unwrap().paper.is_some());

    call(&mut h, "view.scrollTo", json!({"x": 40, "y": 160}));
    h.run_steps(3);
    scroll(&mut h, 40.0, 160.0);

    for invalid in [json!({}), json!({"x": 70, "y": "bad"}), json!({"x": 1e40}), json!({"x": 0, "window": 1})] {
        assert_eq!(request(&mut h, "view.scrollTo", invalid)["ok"], false);
    }
    h.run_steps(3);
    scroll(&mut h, 40.0, 160.0);

    call(&mut h, "view.scrollTo", json!({"y": -12}));
    h.run_steps(3);
    scroll(&mut h, 40.0, 0.0);
}
