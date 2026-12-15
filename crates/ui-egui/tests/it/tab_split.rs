//! The handle between the sheet tabs and the horizontal scrollbar: dragging it gives the tabs more
//! or less of the tab bar, as in Excel.
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape, pos2, vec2};
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn tab_session(sheets: usize) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet":0,"name":"Tab00"})).unwrap();
    for i in 1..sheets {
        s.execute("home.insertSheet", json!({"name":format!("Tab{i:02}")})).unwrap();
    }
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s
}

fn harness(width: f32, sheets: usize) -> Harness {
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(width, 120.0)).build_ui_state(
        move |ui, app: &mut SheetApp| {
            app.grid.cells_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(ui.max_rect().width(), 80.0)));
            gridcraft_ui_egui::tabs::sheet_tabs(app, ui);
        },
        crate::common::app(tab_session(sheets)),
    );
    h.run_steps(20);
    h
}

fn split(h: &Harness) -> Rect {
    h.state().grid.tab_split.expect("the tab bar has a split handle")
}

fn track(h: &Harness) -> Rect {
    h.state().grid.hscroll.expect("the tab bar has a horizontal scrollbar")
}

/// The clip rectangle of the tab strip: the viewport the tab names are painted in.
fn strip(h: &Harness) -> Rect {
    h.output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == "Tab00" => Some(s.clip_rect),
            _ => None,
        })
        .expect("Tab00 was painted")
}

fn drag(h: &mut Harness, from: Pos2, to: Pos2) {
    h.input_mut().events.extend([
        Event::PointerMoved(from),
        Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    for i in 1..=6 {
        h.input_mut().events.push(Event::PointerMoved(from + (to - from) * (i as f32 / 6.0)));
        h.step();
    }
    h.input_mut().events.push(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(20);
}

#[test]
fn dragging_the_handle_right_gives_overflowing_tabs_more_room() {
    let mut h = harness(1200.0, 30);
    let (before, handle) = (strip(&h), split(&h));
    assert!(before.width() <= 1200.0 * 0.6, "the tabs start at their default share: {before:?}");
    drag(&mut h, handle.center(), pos2(1000.0, handle.center().y));
    let after = strip(&h);
    assert!(after.width() > before.width() + 200.0, "the strip grew: {before:?} -> {after:?}");
    assert!((split(&h).center().x - 1000.0).abs() <= 2.0, "the handle follows the pointer: {:?}", split(&h));
    assert_eq!(track(&h).left(), split(&h).right(), "the scrollbar starts at the handle");
    assert!(track(&h).width() >= 100.0, "the scrollbar keeps a usable width: {:?}", track(&h));
    assert_eq!(h.state().session.doc().unwrap().wb.sheets.len(), 30, "dragging the handle does not edit the workbook");
}

#[test]
fn dragging_the_handle_left_gives_the_scrollbar_more_room() {
    let mut h = harness(1200.0, 30);
    let (before, handle) = (track(&h), split(&h));
    drag(&mut h, handle.center(), pos2(handle.center().x - 300.0, handle.center().y));
    let after = track(&h);
    assert!(after.width() > before.width() + 280.0, "the scrollbar grew: {before:?} -> {after:?}");
    assert!(strip(&h).width() < 1200.0 * 0.6 - 280.0, "the strip shrank: {:?}", strip(&h));
}

#[test]
fn the_handle_stops_before_the_scrollbar_gets_too_narrow_and_keeps_new_sheet_shown() {
    let mut h = harness(1200.0, 30);
    let handle = split(&h);
    drag(&mut h, handle.center(), pos2(1195.0, handle.center().y));
    assert!(track(&h).width() >= 100.0 - 0.5, "the scrollbar keeps 100 px: {:?}", track(&h));
    let (handle, bar_left) = (split(&h), strip(&h).left());
    drag(&mut h, handle.center(), pos2(0.0, handle.center().y));
    // The tab strip has no width left, and the New sheet button (26 px after a 6 px gap) still
    // fits before the handle.
    assert!((split(&h).left() - bar_left - 32.0).abs() <= 1.0, "the handle is 32 px after the strip's start {bar_left}: {:?}", split(&h));
}

#[test]
fn a_narrower_window_keeps_the_scrollbar_after_the_handle_was_dragged_right() {
    let mut h = harness(1200.0, 30);
    let handle = split(&h);
    drag(&mut h, handle.center(), pos2(1195.0, handle.center().y));
    h.set_size(vec2(700.0, 120.0));
    h.run_steps(20);
    let track = track(&h);
    assert!(track.width() >= 100.0 - 0.5 && track.right() <= 700.5, "the scrollbar keeps 100 px in the bar: {track:?}");
    assert_eq!(track.left(), split(&h).right(), "the scrollbar starts at the handle");
    assert!(strip(&h).right() <= split(&h).left() - 32.0 + 0.5, "the tabs end before New sheet: {:?}", strip(&h));
}

#[test]
fn room_the_tabs_do_not_fill_stays_empty_and_new_sheet_follows_the_last_tab() {
    let mut h = harness(1200.0, 2);
    let plus_before = track(&h).left() - 8.0 - 26.0;
    let handle = split(&h);
    drag(&mut h, handle.center(), pos2(900.0, handle.center().y));
    assert!((split(&h).center().x - 900.0).abs() <= 2.0, "the handle stays where it was dragged: {:?}", split(&h));
    assert_eq!(track(&h).left(), split(&h).right());
    // New sheet (+) is still right after the last tab: clicking there adds a sheet.
    let at = pos2(plus_before + 13.0, handle.center().y);
    h.input_mut().events.extend([
        Event::PointerMoved(at),
        Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.input_mut().events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(20);
    assert_eq!(h.state().session.doc().unwrap().wb.sheets.len(), 3, "New sheet stayed after the last tab");
}

#[test]
fn the_handle_shows_the_resize_cursor() {
    let mut h = harness(1200.0, 30);
    let at = split(&h).center();
    h.input_mut().events.push(Event::PointerMoved(at));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeHorizontal);
}

#[test]
fn each_workbook_keeps_its_own_tab_share() {
    let mut h = harness(1200.0, 30);
    let handle = split(&h);
    drag(&mut h, handle.center(), pos2(1000.0, handle.center().y));
    assert!(track(&h).left() > 990.0, "the first workbook's scrollbar starts at the handle: {:?}", track(&h));
    h.state_mut().session.new_workbook();
    h.run_steps(20);
    // The new workbook's one tab takes its default room, so its scrollbar starts right after New sheet.
    assert!(track(&h).left() < 400.0, "a new workbook starts at the default share: {:?}", track(&h));
    assert_eq!(h.state().grid.tab_shares.len(), 1, "only the dragged workbook has a share");
}

/// The tab bar of a workbook whose window has `command` run with `{on: false}` first.
fn harness_without(command: &str) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": 0, "name": "Tab00"})).unwrap();
    s.execute(command, json!({"on": false})).unwrap();
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(900.0, 120.0)).build_ui_state(
        move |ui, app: &mut SheetApp| {
            app.grid.cells_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(ui.max_rect().width(), 80.0)));
            gridcraft_ui_egui::tabs::sheet_tabs(app, ui);
        },
        crate::common::app(s),
    );
    h.run_steps(20);
    h
}

fn shows_tab_name(h: &Harness) -> bool {
    h.output().shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.job.text == "Tab00"))
}

#[test]
fn display_options_hide_the_sheet_tabs_and_the_horizontal_scroll_bar() {
    // #3101: File › Options › Advanced, Display options for this workbook.
    let h = harness_without("view.showSheetTabs");
    assert!(!shows_tab_name(&h), "no sheet tabs");
    assert!(h.state().grid.tab_split.is_none(), "nothing to split without tabs");
    let bar = h.state().grid.hscroll.expect("the scroll bar stays");
    assert!(bar.left() < 40.0, "the scroll bar takes the bar from its left edge: {bar:?}");

    let h = harness_without("view.showHorizontalScrollBar");
    assert!(shows_tab_name(&h), "the tabs stay");
    assert!(h.state().grid.hscroll.is_none() && h.state().grid.tab_split.is_none(), "no scroll bar and no split handle");

    // Both off: no bar at all.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("view.showSheetTabs", json!({"on": false})).unwrap();
    s.execute("view.showHorizontalScrollBar", json!({"on": false})).unwrap();
    let mut h = crate::common::builder()
        .with_size(vec2(900.0, 120.0))
        .build_ui_state(|ui, app: &mut SheetApp| gridcraft_ui_egui::tabs::sheet_tabs(app, ui), crate::common::app(s));
    h.run_steps(5);
    assert!(!shows_tab_name(&h) && h.state().grid.hscroll.is_none() && h.state().grid.tab_split.is_none(), "no bar at all");
}

#[test]
fn hiding_the_controls_clears_their_cached_rectangles() {
    // Turned off on a live window, the controls drop the rectangles of the frame that drew them.
    let mut h = harness(900.0, 1);
    assert!(h.state().grid.tab_split.is_some() && h.state().grid.hscroll.is_some(), "both controls drawn first");

    h.state_mut().run("view.showSheetTabs", json!({"on": false})).unwrap();
    h.run_steps(5);
    assert!(h.state().grid.tab_split.is_none(), "no split handle once the tabs are hidden");
    assert!(h.state().grid.hscroll.is_some(), "the scroll bar stays");

    h.state_mut().run("view.showSheetTabs", json!({"on": true})).unwrap();
    h.state_mut().run("view.showHorizontalScrollBar", json!({"on": false})).unwrap();
    h.run_steps(5);
    assert!(h.state().grid.hscroll.is_none() && h.state().grid.tab_split.is_none(), "no scroll bar and no split handle");

    h.state_mut().run("view.showSheetTabs", json!({"on": false})).unwrap();
    h.run_steps(5);
    assert!(h.state().grid.hscroll.is_none() && h.state().grid.tab_split.is_none(), "no bar at all");
}

fn control_harness(width: f32) -> Harness {
    crate::common::harness_with(
        crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(width, 700.0)),
        crate::common::app(tab_session(30)),
        20,
    )
}

fn control(h: &mut Harness, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = egui::Context::default();
    let gridcraft_ui_egui::control::Outcome::Done(reply) = gridcraft_ui_egui::control::handle(h.state_mut(), &ctx, method, &params) else {
        panic!("{method} must reply without waiting")
    };
    reply
}

#[test]
fn control_tab_strip_ratio_preserves_selection_and_editor_and_matches_the_drag_clamp() {
    let mut h = control_harness(1200.0);
    h.state_mut().session.execute("selection.set", json!({"range": "B2:C3", "active": "B2"})).unwrap();
    h.state_mut().begin_edit(None, false);
    h.state_mut().editor.as_mut().expect("edit opened").text = "unfinished draft".into();

    let doc = h.state().session.doc().unwrap();
    let state = (doc.selection.clone(), doc.is_dirty(), doc.undo.len(), doc.redo.len());
    let before = control(&mut h, "ui.inspect", json!({}));
    let draft = before["result"]["editor"].clone();
    assert_eq!(draft["text"], "unfinished draft");
    let initial = split(&h).left();

    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": "0.4"}))["ok"], false);
    assert!(h.state().grid.tab_shares.is_empty());
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.4}))["ok"], true);
    h.run_steps(5);

    let valid = control(&mut h, "ui.inspect", json!({}));
    assert!((valid["result"]["tabStripRatio"].as_f64().unwrap() - 0.4).abs() < 0.002, "{valid}");
    assert!(split(&h).left() + 30.0 < initial);
    assert_eq!(track(&h).left(), split(&h).right());

    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 2.0}))["ok"], true);
    h.run_steps(5);
    let reported = control(&mut h, "ui.inspect", json!({}));
    let ratio = reported["result"]["tabStripRatio"].as_f64().unwrap();
    assert!(ratio > 0.4 && ratio < 1.0, "{reported}");
    assert!(track(&h).width() >= 99.5);
    let bar_left = strip(&h).left();
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": -1.0}))["ok"], true);
    h.run_steps(5);
    assert!((split(&h).left() - bar_left - 32.0).abs() <= 1.0);
    let after = control(&mut h, "ui.inspect", json!({}));
    assert_eq!(after["result"]["editor"], draft);
    let doc = h.state().session.doc().unwrap();
    assert_eq!((doc.selection.clone(), doc.is_dirty(), doc.undo.len(), doc.redo.len()), state);
}

#[test]
fn control_tab_strip_ratio_does_not_reuse_another_workbooks_layout() {
    let mut h = control_harness(1200.0);
    let first_window = h.state().session.active_window().unwrap();
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.8}))["ok"], true);
    h.run_steps(5);
    let first = split(&h).left();
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.3}))["ok"], true);
    h.state_mut().session.new_workbook();

    // Before a new layout, the old splitter must not be exposed or written through.
    assert!(control(&mut h, "ui.inspect", json!({}))["result"]["tabStripRatio"].is_null());
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.2}))["ok"], false);
    h.run_steps(5);
    assert!(split(&h).left() < first);
    let active = h.state().session.doc().unwrap().uid;
    assert!(!h.state().grid.tab_shares.contains_key(&active));

    h.state_mut().session.execute("view.showSheetTabs", json!({"on": false})).unwrap();
    assert!(control(&mut h, "ui.inspect", json!({}))["result"]["tabStripRatio"].is_null());
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.2}))["ok"], false);

    h.state_mut().session.execute("window.activate", json!({"window": first_window})).unwrap();
    h.run_steps(5);
    assert!((split(&h).left() - first).abs() <= 1.0, "the unapplied request did not travel with the window");
}

#[test]
fn control_tab_strip_ratio_waits_for_layout_after_backstage() {
    let mut h = control_harness(400.0);
    let window = h.state().session.active_window();
    let doc = h.state().session.doc().unwrap().uid;
    let ratio = |h: &mut Harness| control(h, "ui.inspect", json!({}))["result"]["tabStripRatio"].clone();

    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.8}))["ok"], true);
    h.state_mut().run("ui.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(5);
    assert_eq!(control(&mut h, "ui.inspect", json!({}))["result"]["backstage"], "info");
    assert!(ratio(&mut h).is_null());
    assert!(!h.state().grid.tab_shares.contains_key(&doc));

    h.state_mut().run("ui.backstage", json!({"page": "close"})).unwrap();
    h.run_steps(5);
    assert!(control(&mut h, "ui.inspect", json!({}))["result"]["backstage"].is_null());
    assert_eq!(h.state().session.active_window(), window);
    let applied = ratio(&mut h).as_f64().unwrap();
    let stored = h.state().grid.tab_shares[&doc];

    // Match a fresh request on an already restored sheet and a drag to the right-hand clamp.
    let mut fresh = control_harness(400.0);
    let fresh_doc = fresh.state().session.doc().unwrap().uid;
    fresh.state_mut().run("ui.backstage", json!({"page": "info"})).unwrap();
    fresh.run_steps(5);
    fresh.state_mut().run("ui.backstage", json!({"page": "close"})).unwrap();
    fresh.run_steps(5);
    assert_eq!(control(&mut fresh, "view.setTabStripRatio", json!({"ratio": 0.8}))["ok"], true);
    fresh.run_steps(5);

    let mut manual = control_harness(400.0);
    let manual_doc = manual.state().session.doc().unwrap().uid;
    let handle = split(&manual).center();
    let grid_right = manual.state().grid.rect.unwrap().right();
    drag(&mut manual, handle, pos2(grid_right - 1.0, handle.y));

    for (reference, uid) in [(&mut fresh, fresh_doc), (&mut manual, manual_doc)] {
        let expected = ratio(reference).as_f64().unwrap();
        assert!((applied - expected).abs() < 0.002, "restored ratio {applied}, reference {expected}");
        assert!((stored - reference.state().grid.tab_shares[&uid]).abs() < 0.002);
        assert!((split(&h).left() - split(reference).left()).abs() <= 0.5);
        assert!((track(&h).right() - track(reference).right()).abs() <= 0.5);
        assert!((track(&h).width() - track(reference).width()).abs() <= 0.5);
    }
    assert!(applied < 0.8 && track(&h).width() >= 99.5);
    assert!((f64::from(stored) - applied).abs() < 0.002);

    h.set_size(vec2(1200.0, 700.0));
    h.run_steps(5);
    assert_eq!(h.state().grid.tab_shares[&doc], stored, "the queued request was consumed");
    assert!((ratio(&mut h).as_f64().unwrap() - applied).abs() < 0.002, "a later resize must not replay the request");
}

#[test]
fn control_tab_strip_ratio_clamps_once_against_the_resized_layout() {
    let mut h = control_harness(400.0);
    let ratio = |h: &mut Harness| control(h, "ui.inspect", json!({}))["result"]["tabStripRatio"].as_f64().unwrap();

    // An already narrow window clamps the request and keeps the clamped share when it grows later.
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.8}))["ok"], true);
    h.run_steps(5);
    let narrow = ratio(&mut h);
    assert!(narrow < 0.79 && track(&h).width() >= 99.5, "{narrow}");
    h.set_size(vec2(1200.0, 700.0));
    h.run_steps(5);
    assert!((ratio(&mut h) - narrow).abs() < 0.002, "a later resize must not replay the request");

    h.set_size(vec2(400.0, 700.0));
    h.run_steps(5);
    h.state_mut().session.execute("selection.set", json!({"range": "B2:C3", "active": "B2"})).unwrap();
    h.state_mut().begin_edit(None, false);
    h.state_mut().editor.as_mut().unwrap().text = "resize draft".into();
    let selection = h.state().session.doc().unwrap().selection.clone();
    let before = control(&mut h, "ui.inspect", json!({}));
    assert_eq!(before["result"]["editor"]["text"], "resize draft");

    // Accept the command before either viewport layout has seen the new width.
    h.set_size(vec2(1200.0, 700.0));
    assert_eq!(ratio(&mut h), narrow);
    assert_eq!(control(&mut h, "view.setTabStripRatio", json!({"ratio": 0.8}))["ok"], true);
    h.run_steps(5);

    assert!((ratio(&mut h) - 0.8).abs() < 0.002);
    assert_eq!(h.state().session.doc().unwrap().selection, selection);
    assert_eq!(control(&mut h, "ui.inspect", json!({}))["result"]["editor"], before["result"]["editor"]);
}
