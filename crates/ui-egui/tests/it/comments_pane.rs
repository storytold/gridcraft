//! The Comments pane: one Show Comments button, and a pane that keeps its width (#710).

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::{
    Node,
    kittest::{NodeT, Queryable},
};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::model::{Comment, CommentThread};
use gridcraft_ui_egui::{SheetApp, control};
use serde_json::{Value as Json, json};

type Harness = egui_kittest::Harness<'static, SheetApp>;

const WIDTH: f32 = 1200.0;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(WIDTH, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn grid_right(h: &Harness) -> f32 {
    h.state().grid.rect.unwrap().right()
}

/// A comment whose author line and reply row are wide enough to push the pane if they don't wrap.
fn open_pane_on_long_comment(h: &mut Harness) {
    let text = "A long comment that should wrap inside the pane instead of pushing it wider. ".repeat(6);
    let author = "Someone With A Rather Long Display Name, Finance Department, Head Office";
    h.state_mut().run("review.newComment", json!({"cell": "B2", "text": text, "author": author})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(3);
}

fn comments_pane(h: &Harness) -> Node<'_> {
    task_pane(h, "Comments")
}

fn task_pane<'a>(h: &'a Harness, title: &'a str) -> Node<'a> {
    let heading = h.get_by_role_and_label(Role::Label, title);
    std::iter::successors(heading.parent(), NodeT::parent)
        .find(|node| node.accesskit_node().role() == Role::Pane)
        .expect("the heading is inside the task pane")
}

fn assert_pane_label(h: &Harness, text: &str, expected: usize) {
    let pane = comments_pane(h);
    // An egui selectable label also has TextRun children with the same text.
    let labels = pane.query_all_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some(text)).count();
    assert_eq!(labels, expected, "pane label {text:?}, value matches: {:?}", pane.query_all_by_value(text).collect::<Vec<_>>());
}

fn comment_card<'a>(h: &'a Harness, thread: &'static str) -> Node<'a> {
    comments_pane(h)
        .get_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some(thread))
        .parent()
        .expect("the thread label is inside its card")
}

fn reply_field<'a>(h: &'a Harness, thread: &'static str) -> Node<'a> {
    comment_card(h, thread).get_by_role(Role::TextInput)
}

fn comment_button<'a>(h: &'a Harness, thread: &'static str, label: &'static str) -> Node<'a> {
    comment_card(h, thread).get_by_role_and_label(Role::Button, label)
}

fn type_focused_reply(h: &mut Harness, thread: &'static str, text: &str) {
    assert!(reply_field(h, thread).is_focused(), "reply field for {thread:?} should have focus");
    h.input_mut().events.push(Event::Text(text.into()));
    h.step();
    assert_eq!(reply_field(h, thread).value().as_deref(), Some(text));
}

fn type_reply(h: &mut Harness, thread: &'static str, text: &str) {
    reply_field(h, thread).focus();
    h.step();
    type_focused_reply(h, thread, text);
}

fn comment_at(h: &Harness, cell: CellRef) -> &Comment {
    &h.state().session.doc().unwrap().wb.active().unwrap().comments[&cell]
}

#[test]
fn a_reply_draft_is_discarded_only_when_its_primary_thread_is_deleted() {
    const PRIMARY: &str = "Primary thread";
    const EARLIER: &str = "Earlier thread";
    const NEIGHBOR: &str = "Neighbor thread";

    let mut h = harness();
    let primary = CellRef::parse("B2").unwrap();
    let neighbor = CellRef::parse("B3").unwrap();
    for (cell, text) in [(primary, PRIMARY), (neighbor, NEIGHBOR)] {
        h.state_mut().run("review.newComment", json!({"cell": cell.a1(), "text": text, "author": "Bob"})).unwrap();
    }
    let wb = std::sync::Arc::make_mut(&mut h.state_mut().session.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().comments.get_mut(&primary).unwrap().other_threads.push(CommentThread {
        uid: Default::default(),
        author: "Ada".into(),
        text: EARLIER.into(),
        replies: vec![("Eve".into(), "Earlier reply".into())],
        resolved: true,
        dates: vec![],
    });
    let bytes = gridcraft_xlsx::write_xlsx(wb).unwrap();
    h.state_mut().run("file.open", json!({"name": "threads.xlsx", "base64": gridcraft_engine::io::base64_encode(&bytes)})).unwrap();
    let imported = &h.state().session.doc().unwrap().wb.active().unwrap().comments;
    assert_eq!(imported.len(), 2);
    let active = &imported[&primary];
    assert!(active.threaded && active.replies.is_empty());
    assert_eq!(active.text, PRIMARY);
    assert_eq!(active.other_threads.len(), 1);
    assert_eq!(active.other_threads[0].text, EARLIER);
    assert_eq!(active.other_threads[0].replies[0].1, "Earlier reply");
    assert_eq!(imported[&neighbor].text, NEIGHBOR);
    assert!(imported[&neighbor].other_threads.is_empty());

    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(3);
    for text in [PRIMARY, EARLIER, NEIGHBOR] {
        assert_pane_label(&h, text, 1);
    }
    type_reply(&mut h, NEIGHBOR, "Ordinary reply");
    comment_button(&h, NEIGHBOR, "Send").click();
    h.run_steps(3);
    assert_eq!(comment_at(&h, neighbor).replies[0].1, "Ordinary reply");
    type_reply(&mut h, NEIGHBOR, "Neighbor draft");
    type_reply(&mut h, PRIMARY, "Discard this draft");

    // A paused macro blocks edits without removing the pane or its current thread.
    let s = &mut h.state_mut().session;
    s.execute(
        "macro.save",
        json!({
            "name": "Pause edit",
            "output": {"onConflict": "overwrite"},
            "steps": [{"command": "cell.set", "params": {"cell": "A1", "input": "unused"}}]
        }),
    )
    .unwrap();
    s.execute("macro.debug", json!({"name": "Pause edit", "approve": true})).unwrap();
    comment_button(&h, PRIMARY, "Delete").click();
    h.run_steps(3);
    assert!(h.state().toast.as_ref().is_some_and(|(text, _)| text.contains("review.deleteComment")));
    assert_eq!(comment_at(&h, primary).text, PRIMARY);
    assert_eq!(reply_field(&h, PRIMARY).value().as_deref(), Some("Discard this draft"));
    h.state_mut().session.execute("macro.debug", json!({"action": "stop"})).unwrap();

    comment_button(&h, PRIMARY, "Delete").focus();
    h.step();
    let delete = comment_button(&h, PRIMARY, "Delete");
    assert!(delete.is_focused());
    let delete_id = delete.accesskit_node().id();
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_pane_label(&h, PRIMARY, 0);
    assert_pane_label(&h, EARLIER, 1);
    assert_eq!(comment_at(&h, primary).text, EARLIER);
    assert!(comment_at(&h, primary).resolved);
    let delete = comment_button(&h, EARLIER, "Delete");
    assert_eq!(delete.accesskit_node().id(), delete_id);
    assert!(delete.is_focused(), "focus should stay on Delete in the promoted card");
    assert!(reply_field(&h, EARLIER).value().unwrap_or_default().is_empty());
    assert_eq!(reply_field(&h, NEIGHBOR).value().as_deref(), Some("Neighbor draft"));

    for label in ["Reopen", "Send"] {
        h.key_press(Key::Tab);
        h.run_steps(2);
        assert!(comment_button(&h, EARLIER, label).is_focused(), "Tab should reach {label} in the promoted card");
    }
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(comment_at(&h, primary).replies.len(), 1);

    h.key_press(Key::Tab);
    h.run_steps(2);
    type_focused_reply(&mut h, EARLIER, "Fresh reply");
    h.key_press(Key::Enter);
    h.run_steps(3);
    let replies: Vec<_> = comment_at(&h, primary).replies.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(replies, ["Earlier reply", "Fresh reply"]);
    assert_eq!(reply_field(&h, NEIGHBOR).value().as_deref(), Some("Neighbor draft"));
    assert_eq!(comment_at(&h, neighbor).replies.len(), 1);
}

#[test]
fn ribbon_and_keytip_clear_the_selected_comments_without_reusing_their_drafts() {
    const PRIMARY: &str = "Primary thread";
    const NEIGHBOR: &str = "Neighbor thread";
    let primary = CellRef::parse("B2").unwrap();
    let neighbor = CellRef::parse("D2").unwrap();

    for keytip in [false, true] {
        let mut h = harness();
        for (cell, text) in [("B2", PRIMARY), ("B3", "Second selected cell"), ("D2", NEIGHBOR)] {
            h.state_mut().run("review.newComment", json!({"cell": cell, "text": text, "author": "Ada"})).unwrap();
        }
        let wb = std::sync::Arc::make_mut(&mut h.state_mut().session.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().comments.get_mut(&primary).unwrap().other_threads.push(CommentThread {
            uid: Default::default(),
            author: "Bob".into(),
            text: "Earlier thread".into(),
            replies: vec![],
            resolved: false,
            dates: vec![],
        });
        h.state_mut().run("ui.ribbonTab", json!({"tab": "Review"})).unwrap();
        h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
        h.state_mut().run("selection.set", json!({"range": "B2:B3"})).unwrap();
        h.run_steps(4);
        type_reply(&mut h, NEIGHBOR, "Keep this draft");
        type_reply(&mut h, PRIMARY, "Reply for the old thread");

        let grid_top = h.state().grid.rect.unwrap().top();
        let delete = h
            .query_all_by(|node| node.role() == Role::Button && node.label().as_deref() == Some("Delete"))
            .find(|node| node.rect().top() < grid_top)
            .expect("the Review ribbon's Delete button");
        if keytip {
            delete.focus();
            h.step();
            h.key_press(Key::F10);
            h.run_steps(2);
            for (key, text) in [(Key::R, "r"), (Key::D, "d")] {
                h.input_mut().events.extend([
                    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
                    Event::Text(text.into()),
                    Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
                ]);
                h.run_steps(2);
            }
        } else {
            delete.click();
            h.run_steps(3);
        }
        let comments = &h.state().session.doc().unwrap().wb.active().unwrap().comments;
        assert_eq!(comments.len(), 1, "keytip={keytip}");
        assert!(comments.contains_key(&neighbor));
        assert_eq!(reply_field(&h, NEIGHBOR).value().as_deref(), Some("Keep this draft"));

        h.state_mut().run("review.newComment", json!({"cell": "B2", "text": PRIMARY, "author": "Ada"})).unwrap();
        h.run_steps(3);
        assert!(reply_field(&h, PRIMARY).value().unwrap_or_default().is_empty());
        assert!(comment_at(&h, primary).replies.is_empty());
    }
}

fn drag(h: &mut Harness, from: Pos2, to: Pos2) {
    let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(from), press(from, true)]);
    h.step();
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        h.input_mut().events.push(Event::PointerMoved(from + (to - from) * t));
        h.step();
    }
    h.input_mut().events.push(press(to, false));
    h.run_steps(3);
}

#[test]
fn the_pane_does_not_grow_on_its_own_and_keeps_a_manual_resize() {
    let mut h = harness();
    // Between the grid and the right edge of the window, before any pane is open.
    let gutter = WIDTH - grid_right(&h);
    open_pane_on_long_comment(&mut h);
    let opened = grid_right(&h);
    assert!(WIDTH - opened < WIDTH / 2.0, "the pane opens at its default width, got {}", WIDTH - opened);
    h.run_steps(60);
    assert_eq!(grid_right(&h), opened, "the pane must not widen itself frame after frame");

    // Drag the pane's left edge 150px to the left: the new width stays.
    let edge = pos2(opened + gutter, 450.0);
    drag(&mut h, edge, edge - vec2(150.0, 0.0));
    let resized = grid_right(&h);
    // The grab point is a few pixels off the exact edge, so allow some slack on the 150px.
    assert!(opened - resized > 120.0, "the drag widens the pane, grid edge {opened} -> {resized}");
    h.run_steps(60);
    assert_eq!(grid_right(&h), resized, "a manual resize must hold");

    // Dragged almost to the window's left edge, the pane stops at half the window.
    let edge = pos2(resized + gutter, 450.0);
    drag(&mut h, edge, pos2(60.0, 450.0));
    assert!(grid_right(&h) > WIDTH / 2.0 - gutter - 30.0, "the pane is capped at half the window, grid edge {}", grid_right(&h));
}

fn control_call(h: &mut Harness, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    let control::Outcome::Done(reply) = control::handle(h.state_mut(), &ctx, method, &params) else {
        panic!("{method} must return immediately");
    };
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

#[test]
fn inspect_reports_the_rendered_task_pane_without_changing_the_workbook() {
    let mut h = harness();
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "baseline"})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "B2:C3,E5", "active": "B2"})).unwrap();
    h.state_mut().begin_edit(Some("=1+2".into()), false);
    h.run_steps(3);
    let before = control_call(&mut h, "ui.inspect", json!({}));
    let workbook = control_call(&mut h, "document.inspect", json!({}));
    assert_eq!(before["editor"]["text"], "=1+2");
    assert_eq!(before["taskPane"], Json::Null);
    let closed_edge = grid_right(&h);

    control_call(&mut h, "ui.dialog", json!({"name": "watch"}));
    h.run_steps(3);
    let opened = control_call(&mut h, "ui.inspect", json!({}));
    assert_eq!(opened["taskPane"]["id"], "watch");
    let width = opened["taskPane"]["width"].as_f64().unwrap();
    let opened_edge = grid_right(&h);
    assert!((width - f64::from(closed_edge - opened_edge)).abs() <= 1.0);

    let gutter = WIDTH - closed_edge;
    let edge = pos2(opened_edge + gutter, 450.0);
    drag(&mut h, edge, edge - vec2(120.0, 0.0));
    let resized = control_call(&mut h, "ui.inspect", json!({}));
    let resized_width = resized["taskPane"]["width"].as_f64().unwrap();
    assert!(resized_width > width);
    assert!((resized_width - f64::from(closed_edge - grid_right(&h))).abs() <= 1.0);

    task_pane(&h, "Watch Window").get_by_role_and_label(Role::Button, "Close").click_accesskit();
    h.run_steps(3);
    let after = control_call(&mut h, "ui.inspect", json!({}));
    assert_eq!(after["taskPane"], Json::Null);
    assert_eq!(after["editor"], before["editor"]);
    let final_workbook = control_call(&mut h, "document.inspect", json!({}));
    for field in ["selection", "activeCell", "dirty", "undo", "redo"] {
        assert_eq!(final_workbook[field], workbook[field], "{field}");
    }
}

/// How many separate ribbon buttons show `tip` when hovered, scanning the big-button row.
fn buttons_with_tip(h: &mut Harness, tip: &str) -> usize {
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let (mut count, mut inside) = (0, false);
    let mut x = 2.0;
    while x < WIDTH {
        h.input_mut().events.push(Event::PointerMoved(pos2(x, 120.0)));
        h.run_steps(6);
        let shown = h.query_all_by_value(tip).next().is_some();
        if shown && !inside {
            count += 1;
        }
        inside = shown;
        x += 8.0;
    }
    count
}

#[test]
fn review_has_a_single_show_comments_button() {
    let mut h = harness();
    h.state_mut().ui.ribbon_tab = "Review".into();
    h.run_steps(2);
    // The scan has to find a known single button, or a count of one below would prove nothing.
    assert_eq!(buttons_with_tip(&mut h, "New Comment"), 1);
    assert_eq!(buttons_with_tip(&mut h, "Comments pane"), 1);
}

#[test]
fn clicking_comment_text_leaves_arrows_and_typing_with_the_grid() {
    let mut h = harness();
    h.state_mut().run("review.newComment", json!({"cell": "B2", "text": "Review this figure", "author": "Ada"})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.state_mut().run("selection.set", json!({"cell": "A1"})).unwrap();
    h.run_steps(4);

    // Click inside the comment body text in the Comments pane.
    let comment_pos =
        comments_pane(&h).get_by(|node| node.role() == Role::Label && node.value().as_deref() == Some("Review this figure")).rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(comment_pos),
            Event::PointerButton { pos: comment_pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);

    // Arrow keys and typing still act on the worksheet instead of being trapped by the comment text.
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A2", "ArrowDown still moves the active cell");
    h.input_mut().events.push(Event::Text("hello".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(
        h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse("A2").unwrap()),
        gridcraft_engine::core::Value::Text("hello".into()),
        "typing after clicking comment text still edits the sheet cell"
    );
}
