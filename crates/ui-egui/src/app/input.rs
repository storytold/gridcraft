use super::{SheetApp, control};

impl SheetApp {
    /// Records capture geometry from the fresh raw frame, then offers exactly one pending synthetic batch and tracks whether it was applied.
    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Capture geometry from this frame's real input before any synthetic event is added. This
        // runs on every native frame, including hidden/minimized logic-only ticks, so a resize,
        // DPI/zoom change, Wayland frame without `inner_rect`, or minimize/restore is recorded
        // even though egui's last UI pass still describes the old layout.
        let geometry = control::CaptureGeometry::from_raw_input(raw, ctx);
        control::note_capture_geometry(self, geometry);
        self.capture_geometry_from_raw = true;
        // One unapplied gesture step at a time. eframe retains an unconsumed `RawInput` for the
        // next pass and for a hidden logic-only tick, so the batch is offered once and survives
        // until a `ui` pass applies it (which pops it). Press and release stay distinct batches.
        //
        // A completed egui pass may have consumed the injected events without applying them: the
        // font gate returns before input handling, but `begin_pass` has already taken the events.
        // `cumulative_pass_nr` only advances when a pass ends, so a newer value with the batch
        // still pending means exactly that, and the step is offered again for the next real pass.
        let offer_batch = !self.synthetic_pending || self.synthetic_injected_at_pass.is_some_and(|pass| ctx.cumulative_pass_nr() > pass);
        if offer_batch && let Some(batch) = self.synthetic.front() {
            raw.events.extend(batch.iter().cloned());
            self.synthetic_pending = true;
            self.synthetic_injected_at_pass = Some(ctx.cumulative_pass_nr());
        }
        // Wayland never ends a wheel touch, so egui would keep an earlier Ctrl+wheel's Ctrl (#2213).
        // After the synthetic batch is added, so agent-sent wheel events are tracked too.
        if cfg!(all(unix, not(target_vendor = "apple"))) {
            crate::grid::end_stuck_ctrl_wheel(&mut raw.events, &mut self.ctrl_wheel);
        }
    }
}

/// A held paste's text, and the HTML the clipboard had along with it as it came.
type PasteHtml = (String, Option<String>);

/// One window's held keyboard events, in the order they came, and the HTML of the pastes among
/// them.
#[derive(Default)]
struct Held {
    events: Vec<egui::Event>,
    html: Vec<PasteHtml>,
}

/// Keyboard input passes left for their window's next pass ([`SheetApp::hold_keys`]).
#[derive(Default)]
pub(crate) struct HeldKeys {
    /// By the workbook window they were typed in, whichever native window draws it next.
    windows: std::collections::HashMap<Option<u64>, Held>,
    /// The HTML of the held pastes the window drawn now took back, for the paste that uses it.
    replayed: Vec<PasteHtml>,
}

/// What is typed, pressed, pasted (text or a picture) or composed.
fn is_keyboard(ev: &egui::Event) -> bool {
    matches!(
        ev,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::PasteImage(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Ime(_)
    )
}

impl SheetApp {
    /// The keys the grid and the cell's editors act on themselves, which egui would otherwise
    /// take to move focus between widgets: Tab, the arrows and Esc.
    pub(crate) const OWN_KEYS: egui::EventFilter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };

    /// Gives `id` the keyboard with [`Self::OWN_KEYS`] from the next pass on. Focus asked for
    /// plainly takes a widget's filter only after a pass, so a Tab, an arrow or Esc typed in the
    /// pass after the grid or an editor took the keyboard moved focus to another widget, and the
    /// keys after it went there.
    pub(crate) fn take_keyboard(ctx: &egui::Context, id: egui::Id) {
        ctx.memory_mut(|m| m.request_focus_with_filter(id, Self::OWN_KEYS));
    }

    /// Ends this pass's keyboard input at the first event `at` picks; the keyboard events after
    /// it come first in this window's next pass. Keys typed faster than frames come arrive in one
    /// pass, and the text that starts a cell edit, or the key that ends one, changes where the keys
    /// after it go: in the same pass they would go where it went.
    pub(crate) fn hold_keys_after(&mut self, ctx: &egui::Context, at: impl Fn(&egui::Event) -> bool) {
        if let Some(from) = ctx.input(|i| i.events.iter().position(at)) {
            self.hold_keys_where(ctx, |n| n > from);
        }
    }

    /// Holds all of this pass's keyboard input for this window's next pass.
    pub(crate) fn hold_keys(&mut self, ctx: &egui::Context) {
        self.hold_keys_where(ctx, |_| true);
    }

    /// Holds the keyboard events at the places in this pass's input that `pick` takes for this
    /// window's next pass. A paste among them keeps the HTML the clipboard has along with its text
    /// now: by its turn, the clipboard may hold something else.
    pub(crate) fn hold_keys_where(&mut self, ctx: &egui::Context, pick: impl Fn(usize) -> bool) {
        let events: Vec<egui::Event> = ctx.input_mut(|i| {
            let (held, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut i.events).into_iter().enumerate().partition(|(n, e)| is_keyboard(e) && pick(*n));
            i.events = rest.into_iter().map(|(_, e)| e).collect();
            held.into_iter().map(|(_, e)| e).collect()
        });
        if events.is_empty() {
            return;
        }
        let mut html = Vec::new();
        for event in &events {
            if let egui::Event::Paste(text) = event {
                // Held again, it keeps the HTML it came with.
                let came_with = self.held_paste_html(text).unwrap_or_else(|| self.services.paste_html.as_mut().and_then(|read| read()));
                html.push((text.clone(), came_with));
            }
        }
        // Ahead of what an earlier split of this pass held: they came after these.
        let held = self.held_keys.windows.entry(self.ui_window).or_default();
        held.events.splice(0..0, events);
        held.html.splice(0..0, html);
        ctx.request_repaint();
    }

    /// Takes this pass's keyboard input out once it has been acted on, so a widget that takes
    /// the keyboard later in the pass doesn't act on it again.
    pub(crate) fn drop_keys(ctx: &egui::Context) {
        ctx.input_mut(|i| i.events.retain(|e| !is_keyboard(e)));
    }

    /// Puts the keys this window's last pass held back ahead of this pass's input. The keys of a
    /// window that has closed or isn't drawn (hidden, or not the one shown while one window shows
    /// at a time) go: they would be typed whenever it is shown again.
    pub(crate) fn replay_held_keys(&mut self, ctx: &egui::Context) {
        let (session, here, native) = (&self.session, self.ui_window, self.native_windows);
        let drawn = |w: &Option<u64>| *w == here || native && w.and_then(|w| session.window(w)).is_some_and(|w| !w.hidden);
        self.held_keys.windows.retain(|w, _| drawn(w));
        let held = self.held_keys.windows.remove(&here).unwrap_or_default();
        self.held_keys.replayed = held.html;
        if !held.events.is_empty() {
            ctx.input_mut(|i| drop(i.events.splice(0..0, held.events)));
        }
    }

    /// The HTML the clipboard had along with `text` when this pass's window held a paste of it,
    /// taken by the paste that uses it.
    pub(crate) fn held_paste_html(&mut self, text: &str) -> Option<Option<String>> {
        let n = self.held_keys.replayed.iter().position(|(t, _)| t == text)?;
        Some(self.held_keys.replayed.remove(n).1)
    }

    /// Whether keys a pass held still wait for a later one: input not yet applied.
    pub(crate) fn holds_keys(&self) -> bool {
        !self.held_keys.windows.is_empty()
    }
}
