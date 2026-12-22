//! On macOS a drag on an empty part of the status bar moves the window, as the title bar does;
//! the bar's controls keep their own presses.
#![cfg(target_os = "macos")]

use egui::{Event, Modifiers, PointerButton, Pos2, ViewportCommand, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;

type Harness = crate::common::Harness;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    crate::common::harness_with(crate::common::builder().with_size(vec2(1200.0, 800.0)), crate::common::app(session), 4)
}

/// Presses at `from`, drags 40 points right and releases; whether the window was asked to move.
fn drag_moves_window(h: &mut Harness, from: Pos2, button: PointerButton) -> bool {
    let mut started = false;
    let mut step = |h: &mut Harness, e: Event| {
        h.input_mut().events.push(e);
        h.run_steps(1);
        started |= h.output().viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::StartDrag));
    };
    step(h, Event::PointerMoved(from));
    step(h, Event::PointerButton { pos: from, button, pressed: true, modifiers: Modifiers::NONE });
    for dx in [10.0, 20.0, 40.0] {
        step(h, Event::PointerMoved(from + vec2(dx, 0.0)));
    }
    step(h, Event::PointerButton { pos: from + vec2(40.0, 0.0), button, pressed: false, modifiers: Modifiers::NONE });
    started
}

#[test]
fn dragging_the_empty_status_bar_moves_the_window() {
    let mut h = harness();
    let ready = h.get_by_label("Ready").rect();
    // Right of the mode text, on the bar's empty stretch.
    assert!(drag_moves_window(&mut h, pos2(ready.right() + 200.0, ready.center().y), PointerButton::Primary));
    // On the mode text itself: plain text is empty bar.
    let mut h = harness();
    assert!(drag_moves_window(&mut h, ready.center(), PointerButton::Primary));
}

#[test]
fn secondary_and_middle_drags_leave_the_window_in_place() {
    for button in [PointerButton::Secondary, PointerButton::Middle] {
        let mut h = harness();
        let ready = h.get_by_label("Ready").rect();
        assert!(!drag_moves_window(&mut h, pos2(ready.right() + 200.0, ready.center().y), button), "{button:?}");
    }
}

fn zoom(h: &Harness) -> u32 {
    h.state().session.active().and_then(|d| d.wb.active().map(|s| s.zoom)).unwrap_or_default().into()
}

#[test]
fn the_status_bar_controls_keep_their_presses() {
    let mut h = harness();
    let before = zoom(&h);
    let slider = h.get_by_label("Zoom").rect();
    assert!(!drag_moves_window(&mut h, slider.center(), PointerButton::Primary), "the zoom slider keeps its drag");
    assert_ne!(zoom(&h), before, "dragging the slider zooms");
    let before = zoom(&h);
    for label in ["Zoom In", "Zoom Out"] {
        let start = h.get_by_label(label).rect().center();
        assert!(!drag_moves_window(&mut h, start, PointerButton::Primary), "{label} keeps the press even when the pointer leaves");
    }
    h.get_by_label("Zoom In").click();
    let mut sent = false;
    for _ in 0..3 {
        h.run_steps(1);
        sent |= h.output().viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::StartDrag));
    }
    assert!(!sent, "a click on Zoom In does not move the window");
    assert!(zoom(&h) > before, "Zoom In still zooms in");
}
