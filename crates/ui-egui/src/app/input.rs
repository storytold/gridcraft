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

/// Keyboard events a pass left for the next one, in the order they came.
#[derive(Clone, Default)]
struct HeldKeys(Vec<egui::Event>);

/// Where a window's held keys wait: they are its own.
fn held_keys_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("gridcraft.held_keys").with(ctx.viewport_id())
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
    /// it come first in the next pass. Keys typed faster than frames come arrive in one pass,
    /// and the text that starts a cell edit, or the key that ends one, changes where the keys
    /// after it go: in the same pass they would go where it went.
    pub(crate) fn hold_keys_after(ctx: &egui::Context, at: impl Fn(&egui::Event) -> bool) {
        Self::hold_keys_from(ctx, |events| events.iter().position(at).map(|n| n + 1));
    }

    /// Holds all of this pass's keyboard input for the next pass.
    pub(crate) fn hold_keys(ctx: &egui::Context) {
        Self::hold_keys_from(ctx, |_| Some(0));
    }

    /// Holds the keyboard events from the one `from` picks on for the next pass.
    fn hold_keys_from(ctx: &egui::Context, from: impl FnOnce(&[egui::Event]) -> Option<usize>) {
        let held: Vec<egui::Event> = ctx.input_mut(|i| {
            let Some(n) = from(&i.events) else { return Vec::new() };
            let (held, rest): (Vec<_>, Vec<_>) = i.events.split_off(n).into_iter().partition(is_keyboard);
            i.events.extend(rest);
            held
        });
        if !held.is_empty() {
            // Ahead of what an earlier split of this pass held: they came after these.
            let id = held_keys_id(ctx);
            ctx.data_mut(|d| drop(d.get_temp_mut_or_default::<HeldKeys>(id).0.splice(0..0, held)));
            ctx.request_repaint();
        }
    }

    /// Takes this pass's keyboard input out once it has been acted on, so a widget that takes
    /// the keyboard later in the pass doesn't act on it again.
    pub(crate) fn drop_keys(ctx: &egui::Context) {
        ctx.input_mut(|i| i.events.retain(|e| !is_keyboard(e)));
    }

    /// Puts the keys the last pass held back ahead of this pass's input.
    pub(crate) fn replay_held_keys(ctx: &egui::Context) {
        let id = held_keys_id(ctx);
        let held = ctx.data_mut(|d| d.remove_temp::<HeldKeys>(id));
        if let Some(HeldKeys(held)) = held {
            ctx.input_mut(|i| drop(i.events.splice(0..0, held)));
        }
    }
}
