//! The Comments pane: one Show Comments button, and a pane that keeps its width (#710).

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::{Node, kittest::Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::model::{Comment, CommentThread};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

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

fn reply_field(h: &Harness, row: usize) -> Node<'_> {
    let edge = grid_right(h);
    let mut fields: Vec<_> = h.get_all_by_role(Role::TextInput).filter(|node| node.rect().center().x > edge).collect();
    fields.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    fields[row]
}

fn click_comment_button(h: &mut Harness, row: usize, label: &str) {
    let field = reply_field(h, row).rect();
    let edge = grid_right(h);
    h.get_all_by_label(label)
        .find(|node| {
            let center = node.rect().center();
            center.x > edge && center.y >= field.top() && center.y <= field.bottom()
        })
        .unwrap()
        .click();
    h.run_steps(3);
}

fn type_reply(h: &mut Harness, row: usize, text: &str) {
    reply_field(h, row).focus();
    h.step();
    assert!(reply_field(h, row).is_focused());
    h.input_mut().events.push(Event::Text(text.into()));
    h.step();
    assert_eq!(reply_field(h, row).value().as_deref(), Some(text));
}

fn comment_at(h: &Harness, cell: CellRef) -> &Comment {
    &h.state().session.doc().unwrap().wb.active().unwrap().comments[&cell]
}

#[test]
fn a_reply_draft_is_discarded_only_when_its_primary_thread_is_deleted() {
    let mut h = harness();
    let primary = CellRef::parse("B2").unwrap();
    let neighbor = CellRef::parse("B3").unwrap();
    for (cell, text) in [(primary, "Primary thread"), (neighbor, "Neighbor thread")] {
        h.state_mut().run("review.newComment", json!({"cell": cell.a1(), "text": text, "author": "Bob"})).unwrap();
    }
    let wb = std::sync::Arc::make_mut(&mut h.state_mut().session.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().comments.get_mut(&primary).unwrap().other_threads.push(CommentThread {
        author: "Ada".into(),
        text: "Earlier thread".into(),
        replies: vec![("Eve".into(), "Earlier reply".into())],
        resolved: true,
        dates: vec![],
    });
    let bytes = gridcraft_xlsx::write_xlsx(wb).unwrap();
    h.state_mut().run("file.open", json!({"name": "threads.xlsx", "base64": gridcraft_engine::io::base64_encode(&bytes)})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(3);

    for value in ["Primary thread", "Earlier thread", "Neighbor thread"] {
        assert_eq!(h.query_all_by_value(value).count(), 1);
    }
    type_reply(&mut h, 1, "Ordinary reply");
    click_comment_button(&mut h, 1, "Send");
    assert_eq!(comment_at(&h, neighbor).replies[0].1, "Ordinary reply");
    type_reply(&mut h, 1, "Neighbor draft");
    type_reply(&mut h, 0, "Discard this draft");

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
    click_comment_button(&mut h, 0, "Delete");
    assert!(h.state().toast.as_ref().is_some_and(|(text, _)| text.contains("review.deleteComment")));
    assert_eq!(comment_at(&h, primary).text, "Primary thread");
    assert_eq!(reply_field(&h, 0).value().as_deref(), Some("Discard this draft"));
    h.state_mut().session.execute("macro.debug", json!({"action": "stop"})).unwrap();

    click_comment_button(&mut h, 0, "Delete");
    assert_eq!(h.query_all_by_value("Primary thread").count(), 0);
    assert_eq!(h.query_all_by_value("Earlier thread").count(), 1);
    assert!(comment_at(&h, primary).resolved);
    assert!(reply_field(&h, 0).value().unwrap_or_default().is_empty());
    assert_eq!(reply_field(&h, 1).value().as_deref(), Some("Neighbor draft"));
    click_comment_button(&mut h, 0, "Send");
    assert_eq!(comment_at(&h, primary).replies.len(), 1);

    type_reply(&mut h, 0, "Fresh reply");
    h.key_press(Key::Enter);
    h.run_steps(3);
    let replies: Vec<_> = comment_at(&h, primary).replies.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(replies, ["Earlier reply", "Fresh reply"]);
    assert_eq!(reply_field(&h, 1).value().as_deref(), Some("Neighbor draft"));
    assert_eq!(comment_at(&h, neighbor).replies.len(), 1);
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
