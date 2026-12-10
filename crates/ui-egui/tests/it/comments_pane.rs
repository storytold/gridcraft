//! The Comments pane: one Show Comments button, and a pane that keeps its width (#710).

use egui::{Event, Key, Modifiers, PointerButton, Pos2, accesskit::Role, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::model::{CellComments, Comment, ThreadEntry};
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

fn in_comments_pane(h: &Harness, pos: Pos2) -> bool {
    let grid = h.state().grid.rect.unwrap();
    pos.x > grid.right() && pos.y >= grid.top()
}

fn click_card_control(h: &mut Harness, label: &str, index: usize) {
    let mut buttons: Vec<_> = h.get_all_by_label(label).filter(|n| in_comments_pane(h, n.rect().center())).collect();
    buttons.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    buttons[index].click();
    h.run_steps(2);
}

fn type_reply_draft(h: &mut Harness, index: usize, text: &str) {
    let mut inputs: Vec<_> = h.get_all_by_role(Role::TextInput).filter(|n| in_comments_pane(h, n.rect().center())).collect();
    inputs.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    inputs[index].click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn threads(h: &Harness) -> &CellComments {
    &h.state().session.active().unwrap().wb.active().unwrap().comments[&CellRef::parse("B2").unwrap()]
}

#[test]
fn comment_cards_act_on_their_own_root_and_keep_the_surviving_reply_draft() {
    let mut h = harness();
    let comments = CellComments {
        primary: Comment {
            author: "First Author".into(),
            text: "First root".into(),
            threaded: true,
            thread_entries: vec![Some(ThreadEntry { id: Some("first-root-id".into()), ..Default::default() })],
            ..Default::default()
        },
        additional_threads: vec![Comment { author: "Second Author".into(), text: "Second root".into(), threaded: true, ..Default::default() }],
    };
    let d = h.state_mut().session.active_mut().unwrap();
    std::sync::Arc::make_mut(&mut d.wb).sheet_mut(0).unwrap().comments.insert(CellRef::parse("B2").unwrap(), comments);
    h.state_mut().run("selection.set", json!({"cell": "B2"})).unwrap();
    h.state_mut().open_dialog("comment", json!({}));
    h.run_steps(3);
    assert!(h.query_by_label("First root").is_some() && h.query_by_label("Second root").is_some());

    type_reply_draft(&mut h, 0, "Draft for first root");
    type_reply_draft(&mut h, 1, "Draft for second root");
    click_card_control(&mut h, "Edit", 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("Edited second root".into()));
    h.run_steps(2);
    click_card_control(&mut h, "Save", 0);
    assert_eq!(threads(&h).primary.text, "First root");
    assert_eq!(threads(&h).additional_threads[0].text, "Edited second root");

    click_card_control(&mut h, "Resolve", 1);
    assert!(!threads(&h).primary.resolved && threads(&h).additional_threads[0].resolved);
    click_card_control(&mut h, "Reopen", 0);
    assert!(!threads(&h).additional_threads[0].resolved);

    click_card_control(&mut h, "Delete", 0);
    assert!(threads(&h).additional_threads.is_empty());
    assert_eq!(threads(&h).primary.text, "Edited second root");
    assert!(h.query_by_label("First root").is_none());
    assert!(h.query_by_label("Edited second root").is_some());
    click_card_control(&mut h, "Send", 0);
    let reply = &threads(&h).primary.replies;
    assert_eq!(reply.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), ["Draft for second root"]);
}
