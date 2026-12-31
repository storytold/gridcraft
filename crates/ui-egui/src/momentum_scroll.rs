//! Keeps a shortcut pressed while a scroll coasts from zooming the sheet (#3954).

use egui::{Context, Event, Modifiers, MouseWheelSource, RawInput, TouchPhase};

/// Takes Ctrl and Cmd off the momentum events of a scroll that began to coast without them, so
/// the sheet keeps coasting. egui reads any wheel event with Ctrl or Cmd as a zoom.
///
/// A plugin, because it has to see the input of every window, not only the root one.
/// Only macOS tells momentum from fingers; elsewhere the events pass through unchanged.
#[derive(Default)]
pub(crate) struct MomentumScroll {
    /// The running scroll only scrolls: Ctrl and Cmd were up as the fingers moved, or up when it began to coast.
    plain_scroll: bool,
}

impl egui::Plugin for MomentumScroll {
    fn debug_name(&self) -> &'static str {
        "momentum_scroll"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        for event in &mut input.events {
            if let Event::MouseWheel { source, phase, modifiers, .. } = event {
                self.note_scroll(*source, *phase, has_zoom_key(*modifiers));
                if *source == MouseWheelSource::Momentum && self.plain_scroll {
                    *modifiers = without_zoom_keys(*modifiers);
                }
            }
        }
    }
}

impl MomentumScroll {
    fn note_scroll(&mut self, source: MouseWheelSource, phase: TouchPhase, zoom_key: bool) {
        match (source, phase) {
            (MouseWheelSource::Trackpad, TouchPhase::Start) => self.plain_scroll = !zoom_key,
            (MouseWheelSource::Trackpad, TouchPhase::Move) => self.plain_scroll &= !zoom_key,
            (MouseWheelSource::Momentum, TouchPhase::Start) => self.plain_scroll |= !zoom_key,
            _ => {}
        }
    }
}

fn has_zoom_key(modifiers: Modifiers) -> bool {
    modifiers.ctrl || modifiers.command || modifiers.mac_cmd
}

fn without_zoom_keys(modifiers: Modifiers) -> Modifiers {
    Modifiers { ctrl: false, command: false, mac_cmd: false, ..modifiers }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseWheelSource::{Momentum, Trackpad, Unknown, Wheel};
    use TouchPhase::{End, Move, Start};
    use egui::Plugin as _;

    const CMD: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: true, command: true };
    const CTRL: Modifiers = Modifiers::CTRL;
    const NONE: Modifiers = Modifiers::NONE;

    /// The modifiers each wheel event of `scroll` has once the plugin has seen it, one event a frame.
    fn seen(scroll: &[(MouseWheelSource, TouchPhase, Modifiers)]) -> Vec<Modifiers> {
        let ctx = Context::default();
        let mut plugin = MomentumScroll::default();
        let mut see = |&(source, phase, modifiers)| {
            let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::Vec2::ZERO, phase, source, modifiers };
            let mut input = RawInput { events: vec![wheel], ..Default::default() };
            plugin.input_hook(&ctx, &mut input);
            match input.events[..] {
                [Event::MouseWheel { modifiers, .. }] => modifiers,
                _ => panic!("the wheel event stays the only one: {:?}", input.events),
            }
        };
        scroll.iter().map(&mut see).collect()
    }

    #[test]
    fn momentum_after_a_plain_scroll_loses_ctrl_and_cmd_only() {
        for (pressed, left) in [(CMD, NONE), (CTRL, NONE), (CMD | Modifiers::SHIFT, Modifiers::SHIFT), (Modifiers::ALT, Modifiers::ALT)] {
            // The key can go down before the fingers' last event, which moves nothing.
            let scroll =
                [(Trackpad, Start, NONE), (Trackpad, Move, NONE), (Trackpad, End, pressed), (Momentum, Start, pressed), (Momentum, Move, pressed)];
            assert_eq!(seen(&scroll)[3..], [left, left], "{pressed:?}");
        }
    }

    #[test]
    fn momentum_after_a_zoom_keeps_its_keys() {
        // Held from the start, or pressed while the fingers still move.
        for first in [CMD, NONE] {
            let scroll = [(Trackpad, Start, first), (Trackpad, Move, CMD), (Trackpad, End, CMD), (Momentum, Start, CMD), (Momentum, Move, CMD)];
            assert_eq!(seen(&scroll)[3..], [CMD, CMD], "{first:?}");
        }
    }

    #[test]
    fn a_zoom_key_released_before_the_coast_leaves_a_plain_scroll() {
        let scroll = [(Trackpad, Start, CMD), (Trackpad, Move, CMD), (Trackpad, End, NONE), (Momentum, Start, NONE), (Momentum, Move, CMD)];
        assert_eq!(seen(&scroll)[3..], [NONE, NONE]);
    }

    #[test]
    fn a_new_scroll_or_a_wheel_zooms_again() {
        let scroll = [
            (Trackpad, Start, NONE),
            (Momentum, Move, CMD),
            (Wheel, Move, CMD),
            (Unknown, Move, CTRL),
            (Trackpad, Start, CMD),
            (Momentum, Move, CMD),
        ];
        assert_eq!(seen(&scroll), [NONE, NONE, CMD, CTRL, CMD, CMD]);
    }
}
