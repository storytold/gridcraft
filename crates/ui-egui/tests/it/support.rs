//! Constructors for the suite's usual harness shapes.
//!
//! The strict font and lifecycle setup stays in `crate::common`; these wrap it at the sizes and
//! step timings the `it` tests share. Keeping them here (rather than in `common`) leaves the
//! `keytips` test binary's copy of `common` free of helpers only this binary uses.

use crate::common::{Harness, app, builder, harness_with, prepare};
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp};

/// A blank workbook session, as most integration tests start.
pub fn blank_session() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    session
}

/// The suite's usual 1200×800 harness around `session`, warmed for `steps` frames.
pub fn harness(session: Session, steps: usize) -> Harness {
    harness_with(builder().with_size(egui::vec2(1200.0, 800.0)), app(session), steps)
}

/// A blank workbook in the suite's usual 1200×800 harness.
pub fn blank_harness(steps: usize) -> Harness {
    harness(blank_session(), steps)
}

/// A 1200×800 harness advancing in 1/60 s frames, for drags and hover sequences.
pub fn stepped_harness(session: Session) -> Harness {
    harness_with(builder().with_step_dt(1.0 / 60.0).with_size(egui::vec2(1200.0, 800.0)), app(session), 4)
}

/// A harness around an app built with the caller's `Services` (e.g. a test inbox).
pub fn services_harness(services: Services, steps: usize) -> Harness {
    harness_with(builder().with_size(egui::vec2(1200.0, 800.0)), prepare(SheetApp::new(blank_session(), services)), steps)
}

/// A harness around an already-prepared `app`, at the suite's usual 1200×800 size.
pub fn app_harness(app: SheetApp, steps: usize) -> Harness {
    harness_with(builder().with_size(egui::vec2(1200.0, 800.0)), app, steps)
}

/// Runs `n` frames as the desktop and web shells do: the app hands the runtime its frame input
/// (theme mode, interface scale) before each one.
pub fn frames(h: &mut Harness, n: usize) {
    for _ in 0..n {
        let ctx = h.ctx.clone();
        h.state_mut().before_input(&ctx);
        h.step();
    }
}

/// Whether the harness has a face for a language translated only in craft-i18n (the Indian ones and Georgian); true for every other language.
/// It never uses the host's fonts, and the pinned craft-fonts may lack a script's face even when
/// they are loaded.
pub fn shared_script_drawable(language: gridcraft_ui_egui::i18n::Language) -> bool {
    !gridcraft_ui_egui::i18n::Language::SHARED_ONLY.contains(&language) || gridcraft_ui_egui::theme::craft_fonts_cover(language.name())
}

/// Runs a primary pointer press-and-release gesture while holding `modifiers`: announces
/// `Event::ModifiersChanged(modifiers)` before the press and `Event::ModifiersChanged(Modifiers::NONE)`
/// after the release so Craft widgets observe the held modifiers on press.
///
/// `after_press` runs right after the press pass and returns the events for the release pass (or
/// an empty vec to release in place at `press_pos`).
pub fn primary_gesture_with_modifiers(
    h: &mut Harness,
    press_pos: egui::Pos2,
    modifiers: egui::Modifiers,
    after_press: impl FnOnce(&mut Harness) -> Vec<egui::Event>,
) {
    h.input_mut().events.extend([
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::PointerMoved(press_pos),
        egui::Event::PointerButton { pos: press_pos, button: egui::PointerButton::Primary, pressed: true, modifiers },
    ]);
    h.step();
    let release = after_press(h);
    if release.is_empty() {
        h.input_mut().events.push(egui::Event::PointerButton { pos: press_pos, button: egui::PointerButton::Primary, pressed: false, modifiers });
    } else {
        h.input_mut().events.extend(release);
    }
    h.step();
    h.input_mut().events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(3);
}
