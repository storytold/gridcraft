//! Craft controls for GridCraft's dense inspector rows, menus and floating panels.
//! GridCraft supplies the bounds, theme and session actions. Craft renders each
//! control and handles keyboard, pointer and accessibility input.
pub(crate) mod palette;
use craft_ui::buttons::{ActiveLook, Button, ToggleButton};

use craft_ui::choice::{Checkbox, Radio, RadioGroup};
use craft_ui::contract::{Bind, Props, Show, ShowContainer};
use craft_ui::display::{Divider, Elide, Text};
use craft_ui::fonts::FontRef;

use craft_ui::primitives::DocRun;
use egui::{Color32, Response, TextStyle, TextWrapMode, Ui, Vec2, Widget, WidgetText};

/// Thickness reserved for a horizontal or vertical divider rule.
const RULE_EXTENT: f32 = 6.0;
/// Size of the ribbon's font and number-format dropdown triggers.
const RIBBON_PICKER_SIZE: Vec2 = egui::vec2(150.0, 24.0);
/// Unmodified Enter chord claimed on checkboxes and radios so dialogs confirm on Enter.
const ENTER: craft_keymap::Chord = craft_keymap::Chord::plain(craft_keymap::Key::Enter);
/// Unmodified Escape chord claimed on selectable text and dialog fields so Escape closes the window.
const ESCAPE: craft_keymap::Chord = craft_keymap::Chord::plain(craft_keymap::Key::Escape);

/// Checkboxes and radio buttons that pass Enter through to the enclosing dialog instead of
/// toggling themselves. Stored persistently (not rotated per pass) because radio buttons inside
/// a [`RadioGroup`] may have their `keys::claim` replayed by Craft without re-running the closure.
#[derive(Clone, Default)]
struct EnterPassThrough(egui::IdSet);

/// Selectable text and dialog fields that pass plain Escape through to the enclosing window/dialog
/// instead of swallowing it or only dropping focus.
#[derive(Clone, Default)]
struct EscapePassThrough(egui::IdSet);

/// How [`forward_claimed_keys`] interacts with an open egui popup's keyboard navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopupKeyNav {
    /// The popup manages its own arrow and Tab/focus navigation (e.g., ribbon Font/Number/Size lists).
    SelfManaged,
    /// The popup manages its own arrow keys (e.g., color palette swatch grid); Tab still enters normally.
    TabOnly,
}

/// Per-viewport, per-pass state tracking whether a focused radio, checkbox, or Format Cells button
/// forwarded Enter this pass and per-popup keyboard navigation overrides for open host popups.
#[derive(Clone, Default)]
struct PassKeyState {
    pass: Option<u64>,
    enter_forwarded: bool,
    enter_forwarded_for: Option<egui::Id>,
    popup_nav_prev: egui::IdMap<PopupKeyNav>,
    popup_nav_cur: egui::IdMap<PopupKeyNav>,
}

fn pass_key_state_key(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("gridcraft.pass_key_state").with(ctx.viewport_id())
}

/// Scoped flags active while rendering inside a dialog or confirmation popup.
#[derive(Clone, Copy, Default)]
struct KeyScope {
    confirm_enter: bool,
    close_on_escape: bool,
    track_stops: bool,
    picker_popup: bool,
}

/// Tracked Tab endpoints recorded within the active `with_dialog_stops` scope: the last focusable
/// Craft control (paired with `Memory::focus_candidates()` length so trailing plain egui controls
/// are still found after it) and, when a radio group is drawn, its first-radio-to-selected-radio
/// arrival mapping so initial Tab into the dialog lands on the selected radio option.
#[derive(Clone, Copy, Default)]
struct TrackedDialogStop {
    last: Option<(usize, craft_ui::runtime::focus::FocusTarget)>,
    first_radio: Option<(egui::Id, egui::Id)>,
}

/// First and selected radio button ids observed inside the active [`radio_group`] call.
#[derive(Clone, Copy, Default)]
struct ActiveRadioGroup {
    first: Option<egui::Id>,
    selected: Option<egui::Id>,
}

/// Dialog Tab-stop hints returned by [`with_dialog_stops`].
#[derive(Clone, Copy, Default)]
pub(crate) struct DialogStops {
    pub last: Option<craft_ui::runtime::focus::FocusTarget>,
    first_radio: Option<(egui::Id, egui::Id)>,
}

impl DialogStops {
    /// Replaces a radio group's first radio with its selected radio when that group is the
    /// dialog's first Tab stop, matching Craft's roving-group arrival rule.
    pub(crate) fn resolve_first(&self, first: Option<craft_ui::runtime::focus::FocusTarget>) -> Option<craft_ui::runtime::focus::FocusTarget> {
        match (first, self.first_radio) {
            (Some(craft_ui::runtime::focus::FocusTarget::Id(id)), Some((radio_first, selected))) if id == radio_first => {
                Some(craft_ui::runtime::focus::FocusTarget::Id(selected))
            }
            _ => first,
        }
    }
}

/// Whether `ui` sits inside an egui popup or menu that owns its own keyboard focus and navigation.
pub(super) fn in_egui_popup(ui: &Ui) -> bool {
    egui::containers::menu::is_in_menu(ui)
}

fn current_key_scope(ctx: &egui::Context) -> KeyScope {
    ctx.data(|data| data.get_temp::<KeyScope>(egui::Id::NULL)).unwrap_or_default()
}

/// Runs `f` with dialog key semantics active: checkboxes pass Enter to the dialog's confirmation
/// handler, and text/number fields pass plain Escape straight to the dialog.
pub(crate) fn with_dialog_scope<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> R {
    let prev = current_key_scope(ctx);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::NULL, KeyScope { confirm_enter: true, close_on_escape: true, ..prev });
    });
    let out = f();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, prev));
    out
}

/// Runs `f` with Enter-confirmation semantics active for checkboxes (e.g., the column filter menu).
pub(crate) fn with_confirm_enter_scope<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> R {
    let prev = current_key_scope(ctx);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::NULL, KeyScope { confirm_enter: true, ..prev });
    });
    let out = f();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, prev));
    out
}

/// Runs `f` while tracking the last focusable control drawn in the dialog (Craft or plain egui)
/// so Shift+Tab can land on the last stop instead of always jumping to the first, and recording
/// radio-group selection arrival for the first stop.
pub(crate) fn with_dialog_stops<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> (R, DialogStops) {
    let prev_scope = current_key_scope(ctx);
    let prev_stop = ctx.data(|data| data.get_temp::<TrackedDialogStop>(egui::Id::NULL)).unwrap_or_default();
    let before_candidates = ctx.memory(|m| m.focus_candidates().len());
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::NULL, KeyScope { track_stops: true, ..prev_scope });
        data.insert_temp(egui::Id::NULL, TrackedDialogStop::default());
    });
    let out = f();
    let tracked = ctx.data(|data| data.get_temp::<TrackedDialogStop>(egui::Id::NULL)).unwrap_or_default();
    let last = ctx.memory(|m| {
        let candidates = m.focus_candidates();
        let trailing_egui = match tracked.last {
            Some((at, _)) if candidates.len() > at => candidates.last().map(|c| craft_ui::runtime::focus::FocusTarget::Id(c.id)),
            None if candidates.len() > before_candidates => candidates.last().map(|c| craft_ui::runtime::focus::FocusTarget::Id(c.id)),
            _ => None,
        };
        trailing_egui.or_else(|| tracked.last.map(|(_, target)| target))
    });
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::NULL, prev_scope);
        data.insert_temp(egui::Id::NULL, prev_stop);
    });
    (out, DialogStops { last, first_radio: tracked.first_radio })
}

pub(super) fn record_dialog_stop(ui: &Ui, id: egui::Id) {
    if !ui.is_enabled() || craft_ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    if current_key_scope(ui.ctx()).track_stops {
        let len = ui.ctx().memory(|m| m.focus_candidates().len());
        ui.ctx().data_mut(|data| {
            let state = data.get_temp_mut_or_default::<TrackedDialogStop>(egui::Id::NULL);
            state.last = Some((len, craft_ui::runtime::focus::FocusTarget::Id(id)));
        });
    }
}

/// Declares that the open egui popup containing `ui` manages its own arrow (or arrow + Tab) keys.
pub(crate) fn set_popup_key_nav(ui: &Ui, nav: PopupKeyNav) {
    if craft_ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    let layer_id = ui.layer_id().id;
    let key = pass_key_state_key(ui.ctx());
    ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_default::<PassKeyState>(key);
        state.popup_nav_cur.insert(layer_id, nav);
    });
}

fn in_picker_popup(ctx: &egui::Context) -> bool {
    current_key_scope(ctx).picker_popup
}

fn with_picker_popup_scope<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> R {
    let prev = current_key_scope(ctx);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::NULL, KeyScope { picker_popup: true, ..prev });
    });
    let out = f();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, prev));
    out
}

/// Whether any host egui popup or Craft popup/modal overlay is currently open and owns keys.
pub(crate) fn any_popup_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx) || crate::framework::craft_overlay_open(ctx)
}

pub(super) fn in_confirm_enter_scope(ctx: &egui::Context) -> bool {
    current_key_scope(ctx).confirm_enter
}

pub(super) fn in_close_on_escape_scope(ctx: &egui::Context) -> bool {
    current_key_scope(ctx).close_on_escape
}

/// Claims plain Enter on `id` so the framework neither toggles the control nor emits a submit
/// intent; [`forward_claimed_keys`] hands the press back to egui's dialog confirmation handlers.
///
/// Returns `true` on a pass where a plain non-repeat Enter was forwarded from `id` and has not
/// already been consumed by a higher overlay (such as a modal message box), so action buttons like
/// Format Cells presets and border choices can apply their value right before `ok_cancel` confirms.
pub(crate) fn pass_enter_to_dialog(ctx: &egui::Context, id: egui::Id) -> bool {
    if craft_ui::runtime::measure::active(ctx) {
        return false;
    }
    craft_ui::runtime::keys::claim(ctx, id, ENTER);
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<EnterPassThrough>(egui::Id::NULL).0.insert(id);
    });
    let state_key = pass_key_state_key(ctx);
    let forwarded_here = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<PassKeyState>(state_key);
        if state.enter_forwarded_for == Some(id) {
            state.enter_forwarded_for = None;
            true
        } else {
            false
        }
    });
    forwarded_here
        && ctx.input(|i| {
            i.events.iter().any(|ev| {
                matches!(
                    ev,
                    egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none()
                )
            })
        })
}

/// Result of resolving a single-select dialog Craft [`List`](craft_ui::list::List).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DialogListOutcome {
    /// Keyboard or assistive-technology lead move (without necessarily changing the selection).
    pub keyboard_lead: Option<usize>,
    /// Row committed on this pass (by keyboard, assistive technology, completed primary click, or
    /// confirmed activation).
    pub chosen: Option<usize>,
    /// Whether this pass activated the row to confirm the dialog (`Enter` always; mouse
    /// double-click only when `confirm_on_double_click` is `true`).
    pub confirm: bool,
    /// Whether a primary pointer click (plain or Shift/Ctrl/Cmd) completed on a row on this pass.
    pub completed_primary_click: bool,
}

/// In-flight primary pointer press on a single-select dialog list row, kept until release so
/// modifier-held presses (`Shift`, `Ctrl`/`Cmd`) commit only when the press completes as a click.
#[derive(Clone, Copy, Debug, Default)]
struct PendingDialogListPress {
    row: usize,
}

fn single_selection_key(change: &craft_behavior::SelectionChange<usize>, selected: &craft_behavior::Selection<usize>) -> Option<usize> {
    match change {
        craft_behavior::SelectionChange::Set(keys) => keys.last().copied(),
        _ => selected.lead,
    }
}

/// Resolves events from a single-select dialog Craft [`List`](craft_ui::list::List) configured
/// with `primary_picks(true)`.
///
/// Craft `List` picks on press when `Shift` or `Ctrl`/`Cmd` is held, while plain presses wait for
/// release. This helper defers any press-time pointer choice until the response reports a completed
/// primary click (`Flags::CLICKED`, which the framework withholds after a drag past click distance
/// or cancel), reports `completed_primary_click` on both plain and modifier-held primary clicks,
/// and gates double-click confirmation on `confirm_on_double_click` (keeping keyboard `Enter`
/// confirming whenever `Activate` fires with `activation_clicks == 0`).
pub(crate) fn resolve_dialog_list<E>(
    ctx: &egui::Context,
    selected: &craft_behavior::Selection<usize>,
    out: craft_ui::contract::CollectionResponse<usize, E>,
    confirm_on_double_click: bool,
) -> DialogListOutcome {
    use craft_ui::contract::{CollectionEvent, LeadSource};

    if craft_ui::runtime::measure::active(ctx) {
        return DialogListOutcome::default();
    }

    let pending_key = out.response.id.with(("gridcraft.dialog_list_press", ctx.viewport_id()));
    let pointer_down = out.response.flags.contains(egui::response::Flags::IS_POINTER_BUTTON_DOWN_ON);
    let pointer_clicked = out.response.flags.contains(egui::response::Flags::CLICKED);

    let mut keyboard_lead = None;
    let mut pointer_lead = None;
    let mut key_selection = None;
    let mut pointer_selection = None;
    let mut picked = None;
    let mut activated = None;

    for event in &out.events {
        match event {
            CollectionEvent::LeadMoved { key, by: LeadSource::Keys } => keyboard_lead = Some(*key),
            CollectionEvent::LeadMoved { key, by: LeadSource::Pointer } => pointer_lead = Some(*key),
            CollectionEvent::Selection { change, by: LeadSource::Keys, .. } => {
                key_selection = single_selection_key(change, selected);
            }
            CollectionEvent::Selection { change, by: LeadSource::Pointer, .. } => {
                pointer_selection = single_selection_key(change, selected);
            }
            CollectionEvent::Picked { key, .. } => picked = Some(*key),
            CollectionEvent::Activate(row) => activated = Some(*row),
            _ => {}
        }
    }

    let confirm_activation = activated.filter(|_| out.activation_clicks == 0 || confirm_on_double_click);

    if pointer_down {
        if let Some(row) = confirm_activation {
            ctx.data_mut(|data| {
                data.remove_temp::<PendingDialogListPress>(pending_key);
            });
            return DialogListOutcome { keyboard_lead, chosen: Some(row), confirm: true, completed_primary_click: false };
        }
        let primary_active = ctx.input(|i| i.pointer.primary_pressed() || i.pointer.primary_down());
        if primary_active && let Some(row) = pointer_lead {
            ctx.data_mut(|data| {
                if data.get_temp::<PendingDialogListPress>(pending_key).is_none() {
                    data.insert_temp(pending_key, PendingDialogListPress { row });
                }
            });
        }
        return DialogListOutcome { keyboard_lead, chosen: key_selection, confirm: false, completed_primary_click: false };
    }

    let pending = ctx.data_mut(|data| data.remove_temp::<PendingDialogListPress>(pending_key));
    if let Some(row) = confirm_activation {
        return DialogListOutcome { keyboard_lead, chosen: Some(row), confirm: true, completed_primary_click: false };
    }

    if let Some(PendingDialogListPress { row }) = pending {
        if pointer_clicked {
            return DialogListOutcome { keyboard_lead, chosen: Some(row), confirm: false, completed_primary_click: true };
        }
        return DialogListOutcome { keyboard_lead, chosen: key_selection, confirm: false, completed_primary_click: false };
    }

    if pointer_clicked && let Some(row) = pointer_selection.or(pointer_lead).or(picked.filter(|_| key_selection.is_none())) {
        return DialogListOutcome { keyboard_lead, chosen: Some(row), confirm: false, completed_primary_click: true };
    }

    let chosen = if pointer_lead.is_some() { key_selection } else { key_selection.or(pointer_selection).or(picked) };
    DialogListOutcome { keyboard_lead, chosen, confirm: false, completed_primary_click: false }
}

/// Claims plain Escape on `id` so the framework hands it back to the enclosing window or dialog
/// through [`forward_claimed_keys`].
pub(super) fn pass_escape_to_window(ctx: &egui::Context, id: egui::Id) {
    if craft_ui::runtime::measure::active(ctx) {
        return;
    }
    craft_ui::runtime::keys::claim(ctx, id, ESCAPE);
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<EscapePassThrough>(egui::Id::NULL).0.insert(id);
    });
}

/// Consumes a plain Enter that was forwarded this pass by a focused Craft radio or checkbox,
/// returning `true` only when the Enter key event is still present in egui input (not already
/// consumed by a higher overlay such as a modal message box).
pub(crate) fn consume_forwarded_enter(ctx: &egui::Context) -> bool {
    let key = pass_key_state_key(ctx);
    let forwarded = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<PassKeyState>(key);
        std::mem::replace(&mut state.enter_forwarded, false)
    });
    forwarded && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

/// Returns plain Enter or Escape claimed by a focused control to egui's input so the active
/// dialog, message box, or filter menu handles it cleanly, and lets arrow/Tab keys enter an open
/// egui popup only when no widget inside any open popup holds focus.
pub(crate) fn forward_claimed_keys(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    let state_key = pass_key_state_key(ctx);
    let (already_ran, popup_nav_prev) = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<PassKeyState>(state_key);
        if state.pass == Some(pass) {
            (true, state.popup_nav_prev.clone())
        } else {
            state.pass = Some(pass);
            state.enter_forwarded = false;
            state.enter_forwarded_for = None;
            state.popup_nav_prev = std::mem::take(&mut state.popup_nav_cur);
            (false, state.popup_nav_prev.clone())
        }
    });
    if !already_ran && egui::Popup::is_any_open(ctx) && !crate::framework::craft_overlay_open(ctx) {
        let mut parent_of: egui::IdMap<egui::Id> = egui::IdMap::default();
        ctx.viewport(|viewport| {
            for (parent_layer, state) in &viewport.prev_pass.layers {
                for &popup_id in &state.open_popups {
                    parent_of.insert(popup_id, parent_layer.id);
                }
            }
        });
        let mut active_open: egui::IdSet = egui::IdSet::default();
        for (&popup_id, &parent_id) in &parent_of {
            let open = if parent_of.contains_key(&parent_id) {
                egui::Popup::is_id_open(ctx, parent_id)
                    && egui::containers::menu::MenuState::from_id(ctx, parent_id, |s| s.open_item == Some(popup_id))
            } else {
                egui::Popup::is_id_open(ctx, popup_id)
                    || egui::containers::menu::MenuState::from_id(ctx, parent_id, |s| s.open_item == Some(popup_id))
            };
            if open {
                active_open.insert(popup_id);
            }
        }
        let focused = ctx.memory(|m| m.focused());
        let focused_in_popup = focused
            .is_some_and(|id| ctx.viewport(|viewport| viewport.prev_pass.widgets.get(id).is_some_and(|w| active_open.contains(&w.layer_id.id))));
        if !focused_in_popup && !active_open.is_empty() {
            let layer_order: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
            let target_layer = layer_order.into_iter().rev().find(|layer| layer.order != egui::Order::Tooltip && active_open.contains(&layer.id));
            if let Some(layer) = target_layer {
                let nav = popup_nav_prev.get(&layer.id).copied();
                if nav != Some(PopupKeyNav::SelfManaged) {
                    let (first, last) = ctx.viewport(|viewport| {
                        let mut iter = viewport.prev_pass.widgets.get_layer(layer).filter(|w| w.enabled && w.sense.is_focusable()).map(|w| w.id);
                        let first = iter.next();
                        let last = iter.last().or(first);
                        (first, last)
                    });
                    let allow_arrows = nav != Some(PopupKeyNav::TabOnly);
                    let enter_popup = craft_ui::runtime::keys::pass_events(ctx).iter().find_map(|(_, ev)| match ev {
                        egui::Event::Key { key, pressed: true, modifiers, .. }
                            if !modifiers.ctrl && !modifiers.alt && !modifiers.command && !modifiers.mac_cmd =>
                        {
                            match key {
                                egui::Key::ArrowDown if allow_arrows => first,
                                egui::Key::Tab if !modifiers.shift => first,
                                egui::Key::ArrowUp if allow_arrows => last,
                                egui::Key::Tab if modifiers.shift => last,
                                _ => None,
                            }
                        }
                        _ => None,
                    });
                    if let Some(target) = enter_popup {
                        ctx.memory_mut(|m| {
                            m.request_focus(target);
                            m.move_focus(egui::FocusDirection::None);
                        });
                        ctx.request_repaint();
                    }
                }
            }
        }
    }
    if any_popup_open(ctx) {
        return;
    }
    let focused = craft_ui::runtime::focus::focused_rec(ctx).map(|rec| rec.stop.id).or_else(|| ctx.memory(|m| m.focused()));
    let Some(focused) = focused else { return };
    let (owns_enter, owns_escape) = ctx.data(|data| {
        let enter = data.get_temp::<EnterPassThrough>(egui::Id::NULL).is_some_and(|state| state.0.contains(&focused));
        let escape = data.get_temp::<EscapePassThrough>(egui::Id::NULL).is_some_and(|state| state.0.contains(&focused));
        (enter, escape)
    });
    if owns_enter && let Some((_, place)) = craft_ui::runtime::keys::take_first_claimed_placed(ctx, focused, &[ENTER]) {
        let repeat = place.is_some_and(|p| craft_ui::runtime::keys::key_repeat_at(ctx, p) == Some(true));
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<PassKeyState>(state_key);
            state.enter_forwarded = !repeat;
            state.enter_forwarded_for = (!repeat).then_some(focused);
        });
        ctx.input_mut(|i| {
            i.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::NONE,
            });
        });
    }
    if owns_escape && let Some((_, place)) = craft_ui::runtime::keys::take_first_claimed_placed(ctx, focused, &[ESCAPE]) {
        let repeat = place.is_some_and(|p| craft_ui::runtime::keys::key_repeat_at(ctx, p) == Some(true));
        ctx.input_mut(|i| {
            i.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: Some(egui::Key::Escape),
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::NONE,
            });
        });
    }
}

/// A radio group whose selected option is recorded as the group's Tab entry point inside
/// [`with_dialog_stops`]. Returns whether an option was committed this pass.
pub fn radio_group<V: craft_behavior::Value>(ui: &mut Ui, label: impl Into<String>, current: &mut V, mut body: impl FnMut(&mut Ui)) -> bool {
    let ctx = ui.ctx().clone();
    let prev = ctx.data(|data| data.get_temp::<Option<ActiveRadioGroup>>(egui::Id::NULL)).flatten();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, Some(ActiveRadioGroup::default())));
    let group = RadioGroup::new(label.into(), Bind::bound(current)).show(ui, |ui, _| body(ui));
    let tracked = ctx.data(|data| data.get_temp::<Option<ActiveRadioGroup>>(egui::Id::NULL)).flatten().unwrap_or_default();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, prev));
    if current_key_scope(&ctx).track_stops
        && let (Some(first), Some(selected)) = (tracked.first, tracked.selected)
    {
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<TrackedDialogStop>(egui::Id::NULL);
            if state.first_radio.is_none() {
                state.first_radio = Some((first, selected));
            }
        });
    }
    group.output.events.committed().is_some()
}

/// One radio option inside a [`RadioGroup`]: Space selects it, arrow keys move within the group,
/// and Enter passes through to confirm an enclosing dialog (or selects the option outside dialogs).
pub fn radio<V: craft_behavior::Value>(ui: &mut Ui, value: V, label: impl Into<String>) -> Response {
    let selected = craft_ui::runtime::env::Env::of(ui).get::<craft_ui::contract::GroupHandle<craft_ui::choice::RadioKind<V>>>().is(&value);
    let response = Radio::new(value).label(label.into()).show(ui);
    if current_key_scope(ui.ctx()).confirm_enter {
        pass_enter_to_dialog(ui.ctx(), response.id);
    }
    if ui.is_enabled() && !craft_ui::runtime::measure::active(ui.ctx()) && current_key_scope(ui.ctx()).track_stops {
        ui.ctx().data_mut(|data| {
            if let Some(group) = data.get_temp_mut_or_default::<Option<ActiveRadioGroup>>(egui::Id::NULL) {
                if group.first.is_none() {
                    group.first = Some(response.id);
                }
                if selected {
                    group.selected = Some(response.id);
                }
            }
        });
    }
    record_dialog_stop(ui, response.id);
    response
}

/// Wrapping, selectable, copyable body text (comments, replies and error messages).
pub fn selectable_caption(ui: &mut Ui, text: &str) -> Response {
    let response = craft_ui::text::SelectableText::new("", text).multiline().show(ui);
    pass_escape_to_window(ui.ctx(), response.id);
    response
}

/// Wrapping, selectable, copyable monospace text (command lines and JSON output).
pub fn selectable_mono(ui: &mut Ui, text: &str) -> Response {
    let response = craft_ui::text::SelectableText::new("", text).mono().multiline().show(ui);
    pass_escape_to_window(ui.ctx(), response.id);
    response
}

/// One-line, elided, selectable monospace text for virtualized rows.
pub fn selectable_mono_line(ui: &mut Ui, text: &str) -> Response {
    let mut widget = craft_ui::text::SelectableText::new("", text).mono().elide(Elide::End);
    let measured = craft_ui::runtime::measure::run(ui.ctx(), || widget.measure_in(ui, craft_behavior::Proposal::Ideal));
    let (id, rect) = ui.allocate_space(egui::vec2(ui.available_width().max(0.0), measured.y));
    let response = widget.id(id).show_at(ui, rect);
    pass_escape_to_window(ui.ctx(), response.id);
    response
}

/// Rows recorded inside an open egui popup menu so [`Picker`] can focus the selected or first row
/// on open and wrap Up/Down arrows at the ends.
#[derive(Clone, Default)]
struct MenuRows {
    first: Option<egui::Id>,
    last: Option<egui::Id>,
    selected: Option<egui::Id>,
    focused: Option<egui::Id>,
}

fn menu_rows_key(layer: egui::Id) -> egui::Id {
    layer.with("gridcraft.menu_rows")
}

fn menu_needs_focus_key(popup: egui::Id) -> egui::Id {
    popup.with("gridcraft.menu_needs_focus")
}

fn menu_closed_by_key_key(layer: egui::Id) -> egui::Id {
    layer.with("gridcraft.menu_closed_by_key")
}

#[derive(Clone, Copy, Default)]
struct MenuScrollTarget(Option<egui::Id>);

fn menu_scroll_target_key(layer: egui::Id) -> egui::Id {
    layer.with("gridcraft.menu_scroll_target")
}

fn menu_last_focused_key(layer: egui::Id) -> egui::Id {
    layer.with("gridcraft.menu_last_focused")
}

fn set_menu_scroll_target(ui: &Ui, target: egui::Id) {
    let key = menu_scroll_target_key(ui.layer_id().id);
    ui.ctx().data_mut(|data| data.insert_temp(key, MenuScrollTarget(Some(target))));
}

fn take_menu_scroll_target(ui: &Ui, id: egui::Id) -> bool {
    let key = menu_scroll_target_key(ui.layer_id().id);
    ui.ctx().data_mut(|data| {
        if data.get_temp::<MenuScrollTarget>(key).and_then(|t| t.0) == Some(id) {
            data.remove_temp::<MenuScrollTarget>(key);
            true
        } else {
            false
        }
    })
}

fn record_menu_row(ui: &Ui, id: egui::Id, selected: bool, focused: bool) {
    let key = menu_rows_key(ui.layer_id().id);
    ui.ctx().data_mut(|data| {
        let rows = data.get_temp_mut_or_default::<MenuRows>(key);
        if rows.first.is_none() {
            rows.first = Some(id);
        }
        rows.last = Some(id);
        if selected {
            rows.selected = Some(id);
        }
        if focused {
            rows.focused = Some(id);
        }
    });
}

fn mark_menu_closed_by_key(ui: &Ui) {
    let key = menu_closed_by_key_key(ui.layer_id().id);
    ui.ctx().data_mut(|data| data.insert_temp(key, true));
}

fn take_menu_closed_by_key(ctx: &egui::Context, popup: egui::Id) -> bool {
    let key = menu_closed_by_key_key(popup);
    ctx.data_mut(|data| data.remove_temp::<bool>(key)).unwrap_or(false)
}

pub trait EditorUi {
    fn check(&mut self, on: &mut bool, text: impl Into<WidgetText>) -> Response {
        self.check_enabled(true, on, text)
    }
    fn check_enabled(&mut self, enabled: bool, on: &mut bool, text: impl Into<WidgetText>) -> Response;
    fn check_mixed(&mut self, state: &mut craft_behavior::Mixed<bool>, text: impl Into<WidgetText>) -> Response;
    /// Each set is one tab stop. The framework owns movement between its members.
    fn options<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool {
        let before = current.clone();
        self.options_activated(label, current, entries);
        before != *current
    }
    /// Reports a committed choice even when the current option was chosen again.
    fn options_activated<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool;
    fn link_action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn caption(&mut self, text: impl Into<WidgetText>) -> Response;
    fn action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn compact_action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response;
    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response;
    fn rule(&mut self) -> Response;
    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response;
}

fn show_checkbox(ui: &mut Ui, enabled: bool, check: Checkbox<'_>, label: String) -> Response {
    let height = ui.spacing().interact_size.y;
    let response = if label.is_empty() {
        let side = ui.spacing().icon_width;
        let (id, rect) = ui.allocate_space(egui::vec2(side, height));
        check.id(id).show_at(ui, rect).response
    } else {
        // Bound the row to the label's ideal width so it doesn't consume a horizontal bar, while
        // capping at the available width so long field names wrap instead of overflowing.
        let text = ui.painter().layout_no_wrap(label.clone(), TextStyle::Body.resolve(ui.style()), ui.visuals().text_color());
        let env = craft_ui::runtime::env::Env::of(ui);
        // The box and the gap `Checkbox` draws. egui's own `icon_width` is narrower.
        let (side, gap) = (env.tokens.size.icon.md, env.tokens.space.gap.inline);
        let ideal_width = side + gap + text.size().x.ceil();
        let max_width = if ui.layout().is_horizontal() && ui.layout().main_wrap { ui.max_rect().width() } else { ui.available_width() };
        let width = if max_width.is_finite() && max_width > 0.0 { ideal_width.min(max_width).max(side + gap) } else { ideal_width };
        let outer = ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_height(height);
            ui.set_max_width(width);
            check.label(label).show(ui).response
        });
        let mut response = outer.inner;
        response.rect = outer.response.rect;
        response.interact_rect = response.rect.intersect(ui.clip_rect());
        use craft_ui::runtime::memory::sub;
        let caption = sub(sub(response.id, "field"), "label");
        ui.ctx().accesskit_node_builder(caption, |node| node.clear_label());
        response
    };
    if current_key_scope(ui.ctx()).confirm_enter {
        pass_enter_to_dialog(ui.ctx(), response.id);
    }
    if enabled {
        record_dialog_stop(ui, response.id);
    }
    response
}

impl EditorUi for Ui {
    fn check_enabled(&mut self, enabled: bool, on: &mut bool, text: impl Into<WidgetText>) -> Response {
        let text = text.into();
        if in_egui_popup(self) {
            return self.add_enabled(enabled, egui::Checkbox::new(on, text));
        }
        let was = *on;
        let label = text.text().to_owned();
        let check = Checkbox::new(Bind::bound(on)).enabled(enabled);
        let mut response = show_checkbox(self, enabled, check, label);
        if was != *on {
            response.mark_changed();
        }
        response
    }
    fn check_mixed(&mut self, state: &mut craft_behavior::Mixed<bool>, text: impl Into<WidgetText>) -> Response {
        let text = text.into();
        if in_egui_popup(self) {
            let mut checked = *state == craft_behavior::Mixed::Same(true);
            let mut resp = self.add(egui::Checkbox::new(&mut checked, text).indeterminate(*state == craft_behavior::Mixed::Mixed));
            if resp.changed() {
                *state = craft_behavior::Mixed::Same(checked);
                resp.mark_changed();
            }
            return resp;
        }
        let was = *state;
        let label = text.text().to_owned();
        let check = Checkbox::new(Bind::bound_mixed(state));
        let mut response = show_checkbox(self, true, check, label);
        if was != *state {
            response.mark_changed();
        }
        response
    }
    fn options_activated<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool {
        if in_egui_popup(self) {
            let mut activated = false;
            for (value, name) in entries {
                if self.radio(*current == value, name).clicked() {
                    *current = value;
                    activated = true;
                }
            }
            return activated;
        }
        // A radio group starts a vertical body by default. Retain the host's
        // row direction and wrapping so a labelled field can sit beside it.
        let layout = *self.layout();
        radio_group(self, label.to_owned(), current, |ui| {
            ui.with_layout(layout, |ui| {
                for (value, name) in &entries {
                    radio(ui, value.clone(), *name);
                }
            });
        })
    }
    fn link_action(&mut self, text: impl Into<WidgetText>) -> Response {
        let text = text.into();
        if in_egui_popup(self) {
            return self.link(text);
        }
        let response = craft_ui::buttons::Link::new(text.text().to_owned()).show(self).response;
        record_dialog_stop(self, response.id);
        response
    }

    fn caption(&mut self, text: impl Into<WidgetText>) -> Response {
        caption(self, text.into(), self.wrap_mode())
    }

    fn action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Action::new(text))
    }

    fn compact_action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Action::new(text).small())
    }

    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response {
        self.add(Action::choice(selected, text))
    }

    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response {
        let mut response = self.choice(*current == value, text);
        if response.clicked() && *current != value {
            *current = value;
            response.mark_changed();
        }
        response
    }

    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response {
        let text = text.into();
        let url = url.into();
        if in_egui_popup(self) {
            return self.hyperlink_to(text, url);
        }
        // The host dispatches Craft's request at the next input boundary.
        let response = craft_ui::buttons::Link::new(text.text().to_owned()).url(url).show(self).response;
        record_dialog_stop(self, response.id);
        response
    }
    fn rule(&mut self) -> Response {
        let horizontal = self.layout().is_horizontal();
        let room = if self.is_sizing_pass() { Vec2::ZERO } else { self.available_size_before_wrap() };
        let (divider, size) = if horizontal {
            (Divider::vertical(), egui::vec2(RULE_EXTENT, room.y))
        } else {
            (Divider::horizontal(), egui::vec2(room.x, RULE_EXTENT))
        };
        let (id, rect) = self.allocate_space(size);
        divider.id(id).show_at(self, rect)
    }
}

/// Resolve existing typography roles, including font overrides and coloured
/// document runs, without flattening data and prose to the same face.
pub struct Caption(WidgetText, Option<TextWrapMode>);
impl Caption {
    pub fn new(text: impl Into<WidgetText>) -> Self {
        Self(text.into(), None)
    }
    pub fn wrap(self) -> Self {
        Self(self.0, Some(TextWrapMode::Wrap))
    }
}
impl Widget for Caption {
    fn ui(self, ui: &mut Ui) -> Response {
        caption(ui, self.0, self.1.unwrap_or_else(|| ui.wrap_mode()))
    }
}

fn caption(ui: &mut Ui, text: WidgetText, mode: TextWrapMode) -> Response {
    let how = if mode == TextWrapMode::Truncate { Elide::End } else { Elide::Off };
    let response = match text {
        WidgetText::Text(plain) if mode == TextWrapMode::Extend => {
            // `Text::show` wraps at `available_width`, which collapses non-final `egui::Grid`
            // columns to their longest word on the first pass. Size to the unwrapped extent so
            // `Extend` labels stay on one line.
            let mut label = Text::new(plain.clone()).sample(plain);
            let measured = craft_ui::runtime::measure::run(ui.ctx(), || label.measure_in(ui, craft_behavior::Proposal::Ideal));
            let size = egui::vec2(measured.x.ceil(), measured.y.ceil());
            let (id, rect) = ui.allocate_space(size);
            let rect = ui.layout().align_size_within_rect(size, rect);
            label.id(id).show_at(ui, rect)
        }
        WidgetText::Text(plain) => Text::new(plain).elide(how).show(ui),
        other => {
            let galley = other.into_galley(ui, Some(mode), ui.available_width(), TextStyle::Body);
            let runs: Vec<_> = galley
                .job
                .sections
                .iter()
                .map(|section| {
                    let f = &section.format;
                    let face = match &f.font_id.family {
                        egui::FontFamily::Monospace => FontRef::monospace(),
                        egui::FontFamily::Proportional => FontRef::proportional(),
                        egui::FontFamily::Name(name) => FontRef::named(name),
                    };
                    let ink = if f.color == Color32::PLACEHOLDER { ui.visuals().text_color() } else { f.color };
                    let mut span =
                        DocRun::new(&galley.job.text[section.byte_range.start.0..section.byte_range.end.0], face, f.font_id.size, ink.into());
                    span.italic = f.italics;
                    span.underline = !f.underline.is_empty();
                    span.strikethrough = !f.strikethrough.is_empty();
                    span
                })
                .collect();
            let (id, rect) = ui.allocate_space(galley.size());
            let rect = ui.layout().align_size_within_rect(galley.size(), rect);
            Text::spans(&runs).id(id).elide(how).show_at(ui, rect)
        }
    };
    ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
    response
}

/// The ribbon’s font and number-format pickers share the existing editable popup, exposing a fixed
/// translated accessible name and reporting the current selection as their accessible value.
pub fn ribbon_picker(ui: &mut Ui, name: &str, value: &str, align: craft_ui::primitives::HAlign) -> Response {
    let (id, rect) = ui.allocate_space(RIBBON_PICKER_SIZE);
    let response = Button::new(name.to_owned())
        .painted(value.to_owned())
        .id(id)
        .frame(craft_ui::buttons::ButtonFrame::Dropdown)
        .tight()
        .align(align)
        .popup(craft_ui::contract::PopupKind::Listbox)
        .show_at(ui, rect)
        .response;
    let expanded = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::ComboBox);
        node.set_value(value.to_owned());
        node.set_expanded(expanded);
    });
    response
}

fn status_bar_button_widget(name: String, visible: String) -> Button<'static> {
    Button::new(name)
        .painted(visible)
        .variant(craft_theme::Variant::GHOST)
        .size(craft_theme::ControlSize::Sm)
        .tight()
        .ink(craft_ui::style::TextInk::Muted)
}

/// Exact width of a compact status-bar button showing `visible`, for fitting budgets.
pub fn status_bar_button_width(ui: &Ui, visible: &str) -> f32 {
    let mut button = status_bar_button_widget(visible.to_owned(), visible.to_owned());
    craft_ui::runtime::measure::run(ui.ctx(), || button.measure_in(ui, craft_behavior::Proposal::Ideal)).x
}

/// A focusable, ghost-styled status-bar button whose visible text and accessible name may differ.
pub fn status_bar_button(ui: &mut Ui, id: egui::Id, accessible_name: &str, visible: &str) -> Response {
    let mut button = status_bar_button_widget(accessible_name.to_owned(), visible.to_owned());
    let measured = craft_ui::runtime::measure::run(ui.ctx(), || button.measure_in(ui, craft_behavior::Proposal::Ideal));
    let (_, rect) = ui.allocate_space(measured);
    button.id(id).show_at(ui, rect).response
}

fn table_sort_header_button(ctx: &egui::Context, label: &str, active: bool) -> Button<'static> {
    let mut button = Button::new(label.to_owned()).tight().variant(craft_theme::Variant::GHOST);
    if active {
        let ink = crate::theme::Tokens::get(ctx).accent_soft;
        button = button.tint(craft_theme::Rgba(ink.to_srgba_unmultiplied()));
    }
    button
}

/// Exact width of a compact sortable table header button showing `label`, for column fitting.
pub(crate) fn table_sort_header_width(ui: &Ui, label: &str) -> f32 {
    let mut button = table_sort_header_button(ui.ctx(), label, false);
    craft_ui::runtime::measure::run(ui.ctx(), || button.measure_in(ui, craft_behavior::Proposal::Ideal)).x.ceil()
}

/// A sortable table column header button: visually highlights the active sort column without
/// exposing toggle state, announces the active sort direction as an accessible description, clamps
/// to the column width so narrow headers elide cleanly, and carries a single tooltip without
/// duplicating Craft's elision tooltip.
pub(crate) fn table_sort_header(ui: &mut Ui, label: &str, sorted_ascending: Option<bool>, tooltip: &str) -> Response {
    let mut button = table_sort_header_button(ui.ctx(), label, sorted_ascending.is_some());
    if !tooltip.is_empty() {
        button = button.tooltip(tooltip.to_owned());
    }
    if let Some(ascending) = sorted_ascending {
        let state = crate::i18n::current(ui.ctx()).tr(if ascending { "sorted ascending" } else { "sorted descending" });
        let description = if !tooltip.is_empty() && tooltip != label { format!("{tooltip}, {state}") } else { state.to_owned() };
        button = button.description(description);
    }
    let measured = craft_ui::runtime::measure::run(ui.ctx(), || button.measure_in(ui, craft_behavior::Proposal::Ideal));
    let avail = ui.available_width();
    let width = if avail.is_finite() && avail > 0.0 { measured.x.min(avail) } else { measured.x };
    let height = measured.y.max(ui.spacing().interact_size.y);
    let (id, rect) = ui.allocate_space(egui::vec2(width, height));
    let response = button.id(id).show_at(ui, rect).response;
    record_dialog_stop(ui, response.id);
    response
}

pub struct Action {
    label: WidgetText,
    selected: Option<bool>,
    primary: bool,
    truncate: bool,
    minimum: Vec2,
    small: bool,
    frame: bool,
    tooltip: Option<String>,
}

impl Action {
    pub fn new(label: impl Into<WidgetText>) -> Self {
        Self { label: label.into(), selected: None, primary: false, truncate: false, minimum: Vec2::ZERO, small: false, frame: true, tooltip: None }
    }
    pub fn primary(label: impl Into<WidgetText>) -> Self {
        Self { primary: true, ..Self::new(label) }
    }
    pub fn choice(selected: bool, label: impl Into<WidgetText>) -> Self {
        Self { selected: Some(selected), ..Self::new(label) }
    }
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = frame;
        self
    }
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.minimum = size;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn tooltip(mut self, tip: impl Into<String>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }
}

fn choice_row_button(ctx: &egui::Context, label: String, selected: bool, tooltip: Option<String>) -> Button<'static> {
    let mut row = Button::new(label).tight().selected(selected).align(craft_ui::primitives::HAlign::Start).variant(craft_theme::Variant::GHOST);
    if selected {
        let ink = crate::theme::Tokens::get(ctx).accent_soft;
        row = row.tint(craft_theme::Rgba(ink.to_srgba_unmultiplied()));
    }
    if let Some(tip) = tooltip {
        row = row.tooltip(tip);
    }
    row
}

impl Widget for Action {
    fn ui(self, ui: &mut Ui) -> Response {
        let in_menu = in_egui_popup(ui);
        let truncate = self.truncate || ui.wrap_mode() == TextWrapMode::Truncate;
        if in_menu {
            // Host popup menus own keyboard focus, arrow navigation and dismissal, so every
            // control inside an egui popup (including horizontal rows) stays an egui widget.
            let mut button = match self.selected {
                Some(selected) => egui::Button::selectable(selected, self.label),
                None => egui::Button::new(self.label).frame_when_inactive(false),
            };
            if self.small {
                button = button.small();
            }
            if self.primary {
                button = button.fill(crate::theme::Tokens::get(ui.ctx()).accent);
            }
            if truncate {
                button = button.truncate();
            }
            if self.minimum != Vec2::ZERO {
                button = button.min_size(self.minimum);
            }
            let response = ui.add(button);
            let response = match self.tooltip {
                Some(tip) => response.on_hover_text(tip),
                None => response,
            };
            if let Some(selected) = self.selected
                && in_picker_popup(ui.ctx())
            {
                ui.ctx().accesskit_node_builder(response.id, |node| {
                    node.set_role(egui::accesskit::Role::ListBoxOption);
                    node.set_selected(selected);
                    node.clear_toggled();
                });
            }
            record_menu_row(ui, response.id, self.selected == Some(true), response.has_focus());
            let last_focused_key = menu_last_focused_key(ui.layer_id().id);
            let prev_focused = ui.ctx().data(|data| data.get_temp::<Option<egui::Id>>(last_focused_key)).flatten();
            let arrow_pressed = ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp));
            let focus_arrived = response.has_focus() && prev_focused != Some(response.id);
            if response.gained_focus()
                || take_menu_scroll_target(ui, response.id)
                || (response.has_focus() && (focus_arrived || arrow_pressed) && !ui.clip_rect().contains_rect(response.rect))
            {
                response.scroll_to_me(None);
            }
            if response.has_focus() {
                ui.ctx().data_mut(|data| data.insert_temp(last_focused_key, Some(response.id)));
            }
            if response.clicked() && response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)) {
                if egui::containers::menu::MenuConfig::find(ui).close_behavior == egui::PopupCloseBehavior::CloseOnClick {
                    ui.close();
                    mark_menu_closed_by_key(ui);
                }
                ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
                });
            }
            return response;
        }

        let label = self.label.text().to_owned();
        let clamp_size = |mut size: Vec2| {
            if !self.small {
                size.y = size.y.max(ui.spacing().interact_size.y);
            }
            if truncate {
                size.x = size.x.min(ui.available_width());
            }
            size.max(self.minimum)
        };
        let hover_wash = |ui: &Ui, rect: egui::Rect| {
            // Keep the exact hover wash of the sheet's unframed context actions.
            if !self.frame && ui.is_enabled() && ui.rect_contains_pointer(rect) {
                let radius = craft_ui::runtime::env::Env::of(ui).tokens.shape.radius.button;
                ui.painter().rect_filled(rect, radius, ui.visuals().widgets.hovered.weak_bg_fill);
            }
        };

        let response = if let Some(selected) = self.selected {
            let wrap_cap = if truncate {
                f32::INFINITY
            } else if ui.layout().is_horizontal() {
                if ui.layout().main_wrap { ui.max_rect().width() } else { f32::INFINITY }
            } else {
                ui.available_width()
            };
            // Full-width results share a leading edge, including the highlighted row.
            if self.minimum.x > 0.0 || ui.layout().horizontal_justify() {
                let mut row = choice_row_button(ui.ctx(), label.clone(), selected, self.tooltip.clone());
                let measured = craft_ui::runtime::measure::run(ui.ctx(), || row.measure_in(ui, craft_behavior::Proposal::Ideal));
                if !truncate && wrap_cap.is_finite() && wrap_cap > 0.0 && measured.x > wrap_cap {
                    wrapped_choice(ui, label, selected, self.tooltip, wrap_cap, self.minimum, hover_wash)
                } else {
                    let (id, rect) = ui.allocate_space(clamp_size(measured));
                    hover_wash(ui, rect);
                    row.id(id).show_at(ui, rect).response
                }
            } else {
                let mut toggle = ToggleButton::new(label.clone(), Bind::given(selected)).active_look(ActiveLook::Pressed);
                if let Some(tip) = &self.tooltip {
                    toggle = toggle.tooltip(tip.clone());
                }
                let measured = craft_ui::runtime::measure::run(ui.ctx(), || toggle.measure_in(ui, craft_behavior::Proposal::Ideal));
                if !truncate && wrap_cap.is_finite() && wrap_cap > 0.0 && measured.x > wrap_cap {
                    wrapped_choice(ui, label, selected, self.tooltip, wrap_cap, self.minimum, hover_wash)
                } else {
                    let target = clamp_size(measured);
                    let (id, rect) = ui.allocate_space(target);
                    hover_wash(ui, rect);
                    if rect.width() > target.x + ui.spacing().button_padding.x {
                        choice_row_button(ui.ctx(), label, selected, self.tooltip).id(id).show_at(ui, rect).response
                    } else {
                        toggle.id(id).show_at(ui, rect).edit.response
                    }
                }
            }
        } else {
            let mut button = Button::new(label).tight();
            if self.primary {
                button = button.variant(craft_theme::Variant::PRIMARY);
            } else if !self.frame {
                button = button.variant(craft_theme::Variant::GHOST).align(craft_ui::primitives::HAlign::Start);
            }
            if self.small {
                button = button.size(craft_theme::ControlSize::Sm);
            }
            if let Some(tip) = self.tooltip {
                button = button.tooltip(tip);
            }
            let measured = craft_ui::runtime::measure::run(ui.ctx(), || button.measure_in(ui, craft_behavior::Proposal::Ideal));
            let (id, rect) = ui.allocate_space(clamp_size(measured));
            hover_wash(ui, rect);
            button.id(id).show_at(ui, rect).response
        };
        record_dialog_stop(ui, response.id);
        response
    }
}

/// Renders a selectable choice whose label exceeds the available width by wrapping its text inside
/// a Craft button surface so dialogs stay within narrow viewports.
fn wrapped_choice(
    ui: &mut Ui,
    label: String,
    selected: bool,
    tooltip: Option<String>,
    max_width: f32,
    minimum: Vec2,
    hover_wash: impl Fn(&Ui, egui::Rect),
) -> Response {
    let pad = ui.spacing().button_padding;
    let inner_width = (max_width - 2.0 * pad.x).max(1.0);
    let ink = if ui.is_enabled() { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    let galley = ui.painter().layout(label.clone(), TextStyle::Body.resolve(ui.style()), ink, inner_width);
    let target = egui::vec2(max_width, (galley.size().y + 2.0 * pad.y).max(ui.spacing().interact_size.y)).max(minimum);
    let (id, rect) = ui.allocate_space(target);
    hover_wash(ui, rect);
    let response = choice_row_button(ui.ctx(), label, selected, tooltip).painted("").id(id).show_at(ui, rect).response;
    let pos = egui::pos2(rect.left() + pad.x, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, ink);
    response
}
/// The picker face belongs to Craft. The popup shares the host's menu stack so
/// Escape closes the list before the underlying dialog.
pub struct Picker {
    label: Option<WidgetText>,
    name: Option<String>,
    widget_key: egui::IdSalt,
    value: WidgetText,
    width: Option<f32>,
    max_width: Option<f32>,
}

impl Picker {
    pub fn new(widget_key: impl egui::AsIdSalt) -> Self {
        Self { label: None, name: None, widget_key: egui::IdSalt::new(widget_key), value: WidgetText::default(), width: None, max_width: None }
    }
    pub fn labelled(key: impl egui::AsIdSalt, label: impl Into<WidgetText>) -> Self {
        Self { label: Some(label.into()), ..Self::new(key) }
    }
    pub fn from_label(label: impl Into<WidgetText>) -> Self {
        let label = label.into();
        Self::labelled(label.text().to_owned(), label)
    }
    pub fn accessible_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
    pub fn selected_text(mut self, value: impl Into<WidgetText>) -> Self {
        self.value = value.into();
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    pub fn show_ui<R>(mut self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
        if let Some(label) = self.label.take() {
            let label_w =
                ui.painter().layout_no_wrap(label.text().to_owned(), TextStyle::Body.resolve(ui.style()), ui.visuals().text_color()).size().x.ceil();
            let avail = ui.available_width();
            if avail.is_finite() && avail > 0.0 {
                let cap = (avail - label_w - ui.spacing().item_spacing.x).max(ui.spacing().interact_size.x);
                self.max_width = Some(self.max_width.map_or(cap, |prev| prev.min(cap)));
            }
            return ui
                .horizontal(|ui| {
                    let result = self.show_ui(ui, contents);
                    let name = ui.caption(label);
                    egui::InnerResponse { response: result.response.labelled_by(name.id), inner: result.inner }
                })
                .inner;
        }
        let id = ui.make_persistent_id(self.widget_key);
        let list = id.with("popup");
        let was_open = egui::Popup::is_id_open(ui.ctx(), list);
        let value = self.value.text().to_owned();
        let mut trigger = match self.name {
            Some(name) => Button::new(name).painted(value.clone()),
            None => Button::new(value.clone()),
        }
        .id(id)
        .frame(craft_ui::buttons::ButtonFrame::Dropdown)
        .tight()
        .align(craft_ui::primitives::HAlign::Start)
        .trailing_icon(craft_ui::controls::disclosure::DisclosureGlyph::dropdown_of(craft_ui::controls::disclosure::DropdownArrow::Triangle))
        .popup(craft_ui::contract::PopupKind::Listbox)
        .expanded(was_open);
        let measured = craft_ui::runtime::measure::run(ui.ctx(), || trigger.measure_in(ui, craft_behavior::Proposal::Ideal));
        let avail = ui.available_width();
        let cap = match (self.max_width, avail.is_finite() && avail > 0.0) {
            (Some(max), true) => max.min(avail),
            (Some(max), false) => max,
            (None, true) => avail,
            (None, false) => f32::INFINITY,
        };
        let desired = match self.width {
            Some(explicit) => explicit,
            None => ui.spacing().combo_width.max(measured.x),
        };
        let width = if cap.is_finite() { desired.min(cap).max(ui.spacing().interact_size.x) } else { desired };
        let size = egui::vec2(width, ui.spacing().interact_size.y.max(measured.y));
        if craft_ui::runtime::measure::active(ui.ctx()) || !ui.is_visible() {
            return egui::InnerResponse { inner: None, response: ui.allocate_response(size, egui::Sense::hover()) };
        }
        let (_, rect) = ui.allocate_space(size);
        let was_focused = craft_ui::runtime::focus::is_focused(ui.ctx(), id);
        let button = trigger.show_at(ui, rect);
        let activated = button.clicked() || button.response.clicked();
        let response = button.response;
        record_dialog_stop(ui, response.id);
        let return_focus_key = list.with("return_focus");
        if activated && !was_open {
            ui.data_mut(|data| data.insert_temp(return_focus_key, was_focused));
        }
        let height = ui.spacing().combo_height;
        let needs_focus_key = menu_needs_focus_key(list);
        let shown = egui::Popup::menu(&response)
            .open_memory(activated.then_some(egui::SetOpenCommand::Toggle))
            .id(list)
            .width(rect.width())
            .max_height_from_constrain(true)
            .style(egui::style::StyleModifier::default())
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                let rows_key = menu_rows_key(ui.layer_id().id);
                ui.ctx().data_mut(|data| data.insert_temp(rows_key, MenuRows::default()));
                let ctx = ui.ctx().clone();
                let inner = with_picker_popup_scope(&ctx, || {
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                            ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), contents).inner
                        })
                        .inner
                });
                if !was_open {
                    ui.ctx().data_mut(|data| data.insert_temp(needs_focus_key, true));
                }
                let needs_focus = ui.ctx().data(|data| data.get_temp::<bool>(needs_focus_key)).unwrap_or(false);
                if needs_focus {
                    if ui.is_sizing_pass() {
                        ui.ctx().request_repaint();
                    } else {
                        ui.ctx().data_mut(|data| data.remove_temp::<bool>(needs_focus_key));
                        let rows = ui.ctx().data(|data| data.get_temp::<MenuRows>(rows_key)).unwrap_or_default();
                        if let Some(target) = rows.selected.or(rows.first) {
                            ui.memory_mut(|m| {
                                m.request_focus(target);
                                m.move_focus(egui::FocusDirection::None);
                            });
                            set_menu_scroll_target(ui, target);
                            ui.ctx().request_repaint();
                        }
                    }
                } else if !ui.is_sizing_pass() {
                    let rows = ui.ctx().data(|data| data.get_temp::<MenuRows>(rows_key)).unwrap_or_default();
                    if let (Some(first), Some(last)) = (rows.first, rows.last)
                        && first != last
                    {
                        let wrap = ui.input(|i| match rows.focused {
                            Some(focused) if focused == first && i.key_pressed(egui::Key::ArrowUp) => Some(last),
                            Some(focused) if focused == last && i.key_pressed(egui::Key::ArrowDown) => Some(first),
                            _ => None,
                        });
                        if let Some(target) = wrap {
                            ui.memory_mut(|m| {
                                m.request_focus(target);
                                m.move_focus(egui::FocusDirection::None);
                            });
                            set_menu_scroll_target(ui, target);
                            ui.ctx().request_repaint();
                        }
                    }
                }
                inner
            });
        let popup_rect = shown.as_ref().map(|outer| outer.response.rect);
        let inner = shown.map(|outer| outer.inner);
        let now_open = egui::Popup::is_id_open(ui.ctx(), list);
        if !now_open {
            ui.ctx().data_mut(|data| {
                data.remove_temp::<bool>(needs_focus_key);
                data.remove_temp::<Option<egui::Id>>(menu_last_focused_key(list));
            });
        }
        if was_open && !now_open {
            let had_focus = ui.data_mut(|data| data.remove_temp::<bool>(return_focus_key)).unwrap_or(false);
            let closed_by_key = take_menu_closed_by_key(ui.ctx(), list);
            let closed_by_escape = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) || crate::framework::escape_pressed(ui.ctx());
            if closed_by_escape {
                crate::framework::consume_escape(ui.ctx());
            }
            // Both modal dialogs and the nonmodal macro editor track their own Tab stops.
            if (closed_by_escape || closed_by_key) && (had_focus || current_key_scope(ui.ctx()).track_stops) {
                craft_ui::runtime::focus::request(ui.ctx(), craft_ui::runtime::focus::FocusTarget::Id(id));
                ui.ctx().request_repaint();
            } else if let Some(focus) = ui.memory(|m| m.focused()).and_then(|focused| ui.ctx().read_response(focused))
                && (focus.id == id || focus.layer_id.id == list)
            {
                focus.surrender_focus();
                ui.ctx().request_repaint();
            }
        }
        if now_open {
            ui.ctx().accesskit_node_builder(list, |node| {
                node.set_role(egui::accesskit::Role::ListBox);
                if let Some(bounds) = popup_rect {
                    node.set_bounds(egui::accesskit::Rect {
                        x0: bounds.min.x.into(),
                        y0: bounds.min.y.into(),
                        x1: bounds.max.x.into(),
                        y1: bounds.max.y.into(),
                    });
                }
            });
        }
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::accesskit::Role::ComboBox);
            node.set_value(value);
            node.set_expanded(now_open);
        });
        egui::InnerResponse { response, inner }
    }
}

pub struct Input<'a> {
    value: &'a mut String,
    before: String,
    width: Option<f32>,
    multiline_rows: Option<usize>,
    char_limit: Option<usize>,
    code: bool,
    hint: Option<String>,
    salt: Option<egui::IdSalt>,
}
impl<'a> Input<'a> {
    pub fn new(value: &'a mut String) -> Self {
        let before = value.clone();
        Self { value, before, width: None, multiline_rows: None, char_limit: None, code: false, hint: None, salt: None }
    }
    pub fn desired_width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn id_salt(mut self, key: impl egui::AsIdSalt) -> Self {
        self.salt = Some(egui::IdSalt::new(key));
        self
    }
    pub fn char_limit(mut self, count: usize) -> Self {
        self.char_limit = Some(count);
        self
    }
    pub fn multiline(mut self, rows: usize) -> Self {
        self.multiline_rows = Some(rows);
        self
    }
    pub fn code(mut self) -> Self {
        self.code = true;
        self
    }
    pub fn hint_text(mut self, hint: impl Into<WidgetText>) -> Self {
        self.hint = Some(hint.into().text().to_owned());
        self
    }
}
impl Widget for Input<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        if in_egui_popup(ui) {
            let mut edit = if let Some(rows) = self.multiline_rows {
                egui::TextEdit::multiline(self.value).desired_rows(rows)
            } else {
                egui::TextEdit::singleline(self.value)
            };
            if let Some(width) = self.width {
                edit = edit.desired_width(width);
            }
            if let Some(salt) = self.salt {
                edit = edit.id_salt(salt);
            }
            if let Some(limit) = self.char_limit {
                edit = edit.char_limit(limit);
            }
            if self.code {
                edit = edit.code_editor();
            }
            if let Some(hint) = self.hint {
                edit = edit.hint_text(hint);
            }
            return ui.add(edit);
        }
        let mut field = craft_ui::text::TextField::new("", Bind::bound(self.value)).limit(self.char_limit).keeps_on_escape();
        if let Some(rows) = self.multiline_rows {
            field = field.lines(rows).wraps();
        }
        if self.code {
            field = field.mono().tab_inserts(true);
        }
        if let Some(hint) = self.hint {
            field = field.label(hint.clone()).placeholder(hint);
        }
        let width = self.width.unwrap_or(ui.spacing().text_edit_width).min(ui.available_width()).max(ui.spacing().interact_size.x);
        let height = if self.multiline_rows.is_some() {
            craft_ui::runtime::measure::run(ui.ctx(), || field.measure_in(ui, craft_behavior::Proposal::Width(width)).y)
        } else {
            ui.spacing().interact_size.y
        };
        let (auto, rect) = ui.allocate_space(egui::vec2(width, height));
        let id = self.salt.map_or(auto, |salt| ui.make_persistent_id(salt));
        let edit = field.id(id).show_at(ui, rect);
        let mut response = edit.response;
        if self.multiline_rows.is_some() && response.has_focus() {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        }
        if in_close_on_escape_scope(ui.ctx()) {
            pass_escape_to_window(ui.ctx(), response.id);
        }
        record_dialog_stop(ui, response.id);
        if edit.events.landed().is_some_and(|landed| *landed != self.before) {
            response.mark_changed();
        }
        response
    }
}

pub mod number;
