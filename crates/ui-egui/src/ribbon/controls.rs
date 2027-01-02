use super::{Rect, Sense, SheetApp, Stroke, StrokeKind, Style, Tokens, Ui, keytip_table, pos2, theme, vec2};
use std::sync::Arc;

pub(super) fn sep(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(13.0, 72.0), Sense::hover());
    ui.painter().line_segment([pos2(r.center().x, r.top() + 6.0), pos2(r.center().x, r.bottom() - 6.0)], Stroke::new(1.0, t.separator));
}

pub(super) fn active_style(app: &SheetApp) -> Style {
    app.session
        .active()
        .and_then(|d| {
            let sh = d.wb.active()?;
            Some(d.wb.styles.get(sh.style_id(d.selection.active)).clone())
        })
        .unwrap_or_default()
}

pub(super) fn theme_colors(app: &SheetApp) -> [u32; 12] {
    app.session.active().map(|d| d.wb.theme.colors).unwrap_or(gridcraft_engine::model::Theme::default().colors)
}

/// Runs a command from a ribbon click (menu-style: no params may open a dialog).
pub(super) fn act(app: &mut SheetApp, id: &str, params: serde_json::Value) {
    app.run_or_alert(id, params);
}

/// Keytips are painted, not focusable widgets: the grid retains keyboard focus.
pub(super) fn keytip(app: &SheetApp, ui: &Ui, sequence: &str, at: egui::Pos2) {
    let Some(rest) = app
        .keytips
        .prefix()
        .filter(|prefix| keytip_table::paints_badges(prefix))
        .and_then(|prefix| sequence.strip_prefix(prefix))
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let t = Tokens::get(ui.ctx());
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("ribbon_keytips"))).with_clip_rect(ui.clip_rect());
    let text = painter.layout_no_wrap(rest.into(), theme::ui_bold(10.5), t.text);
    let rect = Rect::from_center_size(at, text.size() + vec2(7.0, 3.0));
    painter.rect_filled(rect, 2.0, t.input_bg);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, t.text_dim), StrokeKind::Inside);
    painter.galley(rect.min + vec2(3.5, 1.5), text, t.text);
}

/// Paint the badge for a control that runs command `id`, when the armed prefix matches.
pub(super) fn control_keytip(app: &SheetApp, ui: &Ui, response: &egui::Response, id: &str) {
    if let Some(sequence) = keytip_table::control_badge(app.keytips.prefix().unwrap_or_default(), id) {
        keytip(app, ui, sequence, response.rect.center_bottom());
    }
}

/// Paint the single badge for a menu anchor whose popup items run `targets`.
pub(super) fn anchor_keytip(app: &SheetApp, ui: &Ui, response: &egui::Response, targets: &[&str]) {
    if let Some(sequence) = keytip_table::anchor_badge(app.keytips.prefix().unwrap_or_default(), targets) {
        keytip(app, ui, sequence, response.rect.center_bottom());
    }
}

/// The `on` value for a ribbon checkbox command. A click has already flipped the checkbox bool, so
/// it is sent as is; a key tip leaves the bool untouched, so the command gets the opposite.
pub(super) fn checkbox_on(clicked: bool, shown: bool) -> bool {
    shown == clicked
}

/// Consume a one-shot keytip request for control `id` (set by `Action::Control`).
pub(super) fn invoke(app: &mut SheetApp, id: &str) -> bool {
    if app.ui.keytip_invoke == Some(id) {
        app.ui.keytip_invoke = None;
        true
    } else {
        false
    }
}

/// Force-open command for a popup: either a keytip invoke (open it) or a click (toggle).
pub(super) fn popup_command(forced: bool, clicked: bool) -> Option<egui::SetOpenCommand> {
    if forced { Some(egui::SetOpenCommand::Bool(true)) } else { clicked.then_some(egui::SetOpenCommand::Toggle) }
}

/// Per-control state of an [`editable_combo`]: the filter text, the highlighted row, the value
/// that row holds, and the item values it last saw (a list can change while its popup is open).
#[derive(Clone, Default)]
struct ComboState {
    text: String,
    sel: i32,
    was_open: bool,
    // Share the snapshot so fetching the state is cheap even with the popup closed.
    values: Arc<[String]>,
    /// The displays beside `values`: a preview change can move rows in or out of the filter
    /// while the values stand still, so the sync watches them separately.
    displays: Arc<[String]>,
    /// The value highlighted by navigation, so the rematch can follow it to a new position.
    highlight: Option<String>,
}

/// What the user did with an [`editable_combo`].
pub(crate) enum ComboResult {
    None,
    /// A row was applied: clicked or Enter on the highlighted row.
    Picked(String),
}

/// Excel-style dropdown: a filter field (type to narrow the list) plus arrow/Enter selection.
/// `items` are `(value, display)`; the value is what comes back. When `forced` (keytip invoke)
/// or clicked, the popup opens, focuses the filter field, and selects its text.
pub(crate) fn editable_combo(
    ui: &mut Ui,
    anchor: &egui::Response,
    salt: &'static str,
    current_value: &str,
    items: &[(&str, &str)],
    forced: bool,
) -> ComboResult {
    combo_popup(ui, anchor, salt, current_value, items, ComboPopupOptions { forced, filter: true, under: None })
}

/// The dropdown of [`editable_combo`] without the filter field: the whole list, picked by click or
/// arrows and Enter. It drops directly below `under` and is as wide as it, like Excel's Font Size
/// list under its box.
pub(super) fn list_combo(
    ui: &mut Ui,
    anchor: &egui::Response,
    under: Rect,
    salt: &'static str,
    current_value: &str,
    items: &[(&str, &str)],
) -> ComboResult {
    combo_popup(ui, anchor, salt, current_value, items, ComboPopupOptions { forced: false, filter: false, under: Some(under) })
}

/// What the header of a combo popup hands to its list: the rows to show and the highlighted one.
struct ComboHead {
    filtered: Vec<usize>,
    sel: i32,
    down: bool,
    up: bool,
    enter: bool,
    /// The filter text changed in this pass, so the selection was rematched against the
    /// new rows: the rows should reveal it if the rematch left it off-screen.
    filter_edited: bool,
}

struct ComboPopupOptions {
    forced: bool,
    filter: bool,
    under: Option<Rect>,
}

/// The rows of `items` a filter text shows: the indexes whose display contains the text,
/// ignoring case (an empty filter shows every row). This is the one definition of "filtered" —
/// the popup header builds its row list with it, and the selection rematch reads positions in
/// the list it returns, so the two can never disagree about which row a position means.
fn filtered_positions(items: &[(&str, &str)], filter: &str) -> Vec<usize> {
    let lower = filter.to_lowercase();
    items.iter().enumerate().filter(|(_, (_, d))| d.to_lowercase().contains(&lower)).map(|(i, _)| i).collect()
}

/// Where the highlight goes when a combo's item list changes under an open popup: a position in
/// `filtered` (the rows actually shown), never in the full list. The row highlighted before the
/// change wins, so a list growing under the user's navigation — the font scan landing — keeps
/// their row and only moves its position; when that value is no longer shown, the current value
/// takes over, and when neither is shown the highlight restarts at the first shown row.
fn rematch_selection(items: &[(&str, &str)], filtered: &[usize], highlight: Option<&str>, current_value: &str) -> i32 {
    let position_of = |wanted: &str| filtered.iter().position(|&i| items.get(i).is_some_and(|(v, _)| *v == wanted)).map(|p| p as i32);
    highlight.and_then(position_of).or_else(|| position_of(current_value)).unwrap_or(0)
}

/// Arrow and Enter keys (taken out of the input so a filter field never sees them), the filter
/// field when `text` is given, and the rows its text matches. A filter edited in this very pass
/// rematches the selection against the new rows at once: the sync at the top of the popup ran
/// before the edit, and a same-pass Enter would otherwise apply whatever row the old position
/// happens to land on instead of the highlighted value.
fn combo_head(
    ui: &mut Ui,
    text: Option<(&mut String, egui::Id)>,
    open_now: bool,
    sel: i32,
    items: &[(&str, &str)],
    highlight: Option<&str>,
    current_value: &str,
) -> ComboHead {
    let (mut down, mut up, mut enter) = (false, false, false);
    ui.input(|i| {
        down = i.key_pressed(egui::Key::ArrowDown);
        up = i.key_pressed(egui::Key::ArrowUp);
        enter = i.key_pressed(egui::Key::Enter);
    });
    if down || up || enter {
        ui.ctx().input_mut(|i| {
            i.events
                .retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::ArrowDown | egui::Key::ArrowUp | egui::Key::Enter, pressed: true, .. }));
        });
    }
    let mut filter = String::new();
    let mut filter_edited = false;
    if let Some((text, text_id)) = text {
        let before = text.clone();
        let te = ui.add(egui::TextEdit::singleline(text).id(text_id).desired_width(220.0).hint_text("Type to filter…"));
        if open_now && !te.has_focus() {
            ui.ctx().memory_mut(|m| m.request_focus(text_id));
            // Select all once focus lands so typing replaces the filter.
            if let Some(mut s) = egui::text_edit::TextEditState::load(ui.ctx(), text_id) {
                let len = text.chars().count();
                s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(len))));
                s.store(ui.ctx(), text_id);
            }
        }
        ui.separator();
        filter = text.clone();
        filter_edited = filter != before;
    }
    let filtered = filtered_positions(items, &filter);
    let mut sel = sel;
    if filter_edited {
        sel = rematch_selection(items, &filtered, highlight, current_value);
    }
    if !filtered.is_empty() {
        let n = filtered.len() as i32;
        sel = sel.clamp(0, n - 1);
        if down {
            sel = (sel + 1).rem_euclid(n);
        }
        if up {
            sel = (sel - 1).rem_euclid(n);
        }
    }
    ComboHead { filtered, sel, down, up, enter, filter_edited }
}

/// The rows of a combo popup. Returns the pick, the highlighted position, and the value at that
/// position if the user navigated to it. `reveal` asks for the highlighted row to be scrolled
/// into view on this pass only: a rematch under an open popup moved the selection, possibly
/// below the visible rows, and unchanged passes must not force the scroll position. A pass
/// that edited the filter asks for the same reveal of its own rematch (see `ComboHead`).
fn combo_rows(ui: &mut Ui, head: ComboHead, items: &[(&str, &str)], row_w: f32, reveal: bool) -> (Option<String>, i32, Option<String>) {
    let ComboHead { filtered, mut sel, down, up, enter, filter_edited } = head;
    let mut picked = None;
    let mut navigated = (down || up) && !filtered.is_empty();
    // A pointer resting over a row is not navigation: the hover may move the highlight only
    // on a pass where the pointer actually moved, and an arrow key in the same pass wins —
    // without this, the row under a stationary pointer takes the highlight back from the
    // arrow on the very pass the arrow moved it, and is stored as if the user had chosen it.
    let pointer_moved = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_))));
    if enter && !filtered.is_empty() {
        let idx = filtered[sel.clamp(0, filtered.len() as i32 - 1) as usize];
        picked = Some(items[idx].0.to_string());
    }
    for (pos, i) in filtered.iter().enumerate() {
        let (value, disp) = items[*i];
        let row = ui.add(egui::Button::selectable(pos as i32 == sel, egui::RichText::new(disp)).min_size(vec2(row_w, 20.0)));
        if pos as i32 == sel && !ui.clip_rect().contains_rect(row.rect) {
            if down || up {
                row.scroll_to_me(Some(if down { egui::Align::Max } else { egui::Align::Min }));
            } else if reveal || filter_edited {
                row.scroll_to_me(None);
            }
        }
        let clicked = row.clicked();
        if clicked {
            picked = Some(value.to_string());
        }
        if clicked || (pointer_moved && !down && !up && row.hovered()) {
            sel = pos as i32;
            navigated = true;
        }
    }
    if picked.is_some() {
        ui.close();
    }
    let highlight = if navigated { highlighted_value(items, &filtered, sel) } else { None };
    (picked, sel, highlight)
}

/// Whether the item values a combo last saw differ from `items`: a different length, or any
/// value at the same position, compared in place without building the new list. Displays can
/// change which rows match the filter without changing this snapshot.
fn values_changed(old: &[String], items: &[(&str, &str)]) -> bool {
    old.len() != items.len() || old.iter().zip(items.iter()).any(|(o, (v, _))| o.as_str() != *v)
}

/// What an open combo does with its state before it draws, given the item list as it now
/// stands. On a fresh open, the previous session is forgotten (filter, remembered highlight)
/// and the rematch starts from `current_value`; when the values or the displays change under
/// an open popup, the selection is rematched (see [`rematch_selection`]). Returns
/// whether a repaint is needed: a fresh open's reset lands on the frame after the popup opens,
/// which usually has no input of its own, and without the request the stale filtered list
/// would stay on screen. A closed popup skips all of this — reopening rematches anyway — and
/// only records that it is closed.
fn sync_open_combo(st: &mut ComboState, items: &[(&str, &str)], current_value: &str, open_now: bool) -> bool {
    let fresh = open_now && !st.was_open;
    st.was_open = open_now;
    if !open_now {
        return false;
    }
    if fresh {
        st.text.clear();
        st.highlight = None;
    }
    let changed = values_changed(&st.values, items);
    let displays_changed = displays_changed(&st.displays, items);
    if fresh || changed || displays_changed || st.highlight.is_some() {
        let filtered = filtered_positions(items, &st.text);
        // Number format previews can move the highlighted value among the filtered rows even
        // when the values are unchanged. With no stored highlight a display change rematches
        // outright: the kept position may now hold another row, or fall past the end of a
        // shrunken list, where it resolves to no value and the comparison below cannot fire.
        if fresh || changed || (displays_changed && st.highlight.is_none()) || highlighted_value(items, &filtered, st.sel) != st.highlight {
            st.sel = rematch_selection(items, &filtered, st.highlight.as_deref(), current_value);
        }
    }
    if changed {
        st.values = items.iter().map(|(v, _)| (*v).to_owned()).collect();
    }
    if displays_changed {
        st.displays = items.iter().map(|(_, d)| (*d).to_owned()).collect();
    }
    fresh
}

/// Whether the displays differ from the snapshot taken on an earlier pass: the twin of
/// [`values_changed`] for the preview text, which decides which rows the filter shows.
fn displays_changed(old: &[String], items: &[(&str, &str)]) -> bool {
    old.len() != items.len() || old.iter().zip(items).any(|(o, (_, d))| o != d)
}

/// The value the highlight points at: `sel` is a position in `filtered` (the rows shown), so
/// resolving it back goes through the filtered rows to the item. None when that position shows
/// nothing (no rows shown, or a stale position past the last shown row).
fn highlighted_value(items: &[(&str, &str)], filtered: &[usize], sel: i32) -> Option<String> {
    filtered.get(sel.max(0) as usize).and_then(|&i| items.get(i)).map(|(v, _)| (*v).to_string())
}

/// The engine behind [`editable_combo`] and [`list_combo`]: the popup drawn under the anchor,
/// the state it keeps across frames (a `ComboState` in the egui memory: the filter text, the
/// highlight and the item values it last saw) and the `ComboResult` the caller acts on. An open
/// popup whose item list changes — the font scan landing under the font combo — rematches its
/// highlight against the new list (see [`rematch_selection`]) instead of leaving it at a stale
/// position, so Enter still applies the row the user sees highlighted.
fn combo_popup(
    ui: &mut Ui,
    anchor: &egui::Response,
    salt: &'static str,
    current_value: &str,
    items: &[(&str, &str)],
    options: ComboPopupOptions,
) -> ComboResult {
    let ComboPopupOptions { forced, filter, under } = options;
    let popup_id = egui::Popup::default_response_id(anchor);
    let state_id = anchor.id.with(salt).with("__combo_state");
    let mut st = ui.data_mut(|d| d.get_temp::<ComboState>(state_id)).unwrap_or_default();
    if forced {
        egui::Popup::open_id(ui.ctx(), popup_id);
    }
    let open_now = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let was_open = st.was_open;
    let sel_before = st.sel;
    if sync_open_combo(&mut st, items, current_value, open_now) {
        ui.ctx().request_repaint();
    }
    // A rematch under an already-open popup can move the selection below the visible rows
    // (the current font arriving after the standard names): reveal its row on this pass.
    // A fresh open is not a rematch — its reset does not scroll.
    let reveal = was_open && open_now && st.sel != sel_before;
    // Below `under` and as wide as it, or below the anchor itself.
    let mut field = anchor.clone();
    if let Some(r) = under {
        field.rect = r;
    }
    let row_w = under.map_or(220.0, |r| r.width() - 12.0);
    // Nine rows as today, plus the filter field and its separator, plus the popup frame.
    let button_h = ui.spacing().interact_size.y.max(20.0);
    let spacing = ui.spacing().item_spacing.y;
    let max_rows = 9.0_f32;
    let mut height = max_rows * button_h + (max_rows - 1.0) * spacing + egui::Frame::popup(ui.style()).total_margin().sum().y;
    if filter {
        height += ui.spacing().interact_size.y + 4.0 * spacing + 1.0;
    }
    let menu = crate::combo_menu::Menu::new(ui, &field).height(height);
    let text_id = anchor.id.with(salt).with("__combo_text");
    let sel0 = st.sel;
    let shown = if filter {
        menu.show_ui_with_header(
            |ui| combo_head(ui, Some((&mut st.text, text_id)), open_now, sel0, items, st.highlight.as_deref(), current_value),
            |ui, head| combo_rows(ui, head, items, row_w, reveal),
        )
    } else {
        menu.show_ui(|ui| {
            let head = combo_head(ui, None, open_now, sel0, items, st.highlight.as_deref(), current_value);
            combo_rows(ui, head, items, row_w, reveal)
        })
    };
    let mut result = ComboResult::None;
    if let Some((picked, sel, highlight)) = shown {
        st.sel = sel;
        // An automatic first row leaves the current value free to take over when it arrives.
        if highlight.is_some() {
            st.highlight = highlight;
        }
        if let Some(value) = picked {
            result = ComboResult::Picked(value);
        }
    }
    ui.data_mut(|d| d.insert_temp(state_id, st));
    result
}

pub(super) fn menu_items(app: &mut SheetApp, ui: &mut Ui, items: &[(&str, &str, serde_json::Value)]) {
    let mut buttons = Vec::new();
    for (label, id, p) in items {
        if *label == "-" {
            ui.separator();
            continue;
        }
        let lang = app.ui.language;
        let response = ui.add(egui::Button::new(lang.tr(label)).frame_when_inactive(false).min_size(vec2(220.0, 22.0)));
        if let Some(sequence) = keytip_table::item_letter(app.keytips.prefix().unwrap_or_default(), id) {
            keytip(app, ui, sequence, pos2(response.rect.right() - 10.0, response.rect.center().y));
        }
        if response.clicked() {
            // Enter on a focused item clicks it without a pointer click to close the menu, and the
            // same press must not also confirm the dialog or message the item opens.
            ui.close();
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
            });
            if let Some(d) = id.strip_prefix("dialog:") {
                app.open_dialog(d, p.clone());
            } else if *id == "edit.paste" {
                app.paste_from_clipboard();
            } else {
                act(app, id, p.clone());
            }
        }
        buttons.push(response);
    }
    menu_focus(app, ui, &buttons);
}

/// Up and Down in a menu, as in Excel's: in one that key tips opened (Alt, H, V), the first press
/// ends key tips and moves keyboard focus onto the first or last item; egui then moves it between
/// items, Enter runs the focused one and Esc closes the menu. Focus wraps at the ends rather than
/// leaving the open menu.
fn menu_focus(app: &mut SheetApp, ui: &Ui, buttons: &[egui::Response]) {
    let (Some(first), Some(last)) = (buttons.first(), buttons.last()) else { return };
    if let Some(key) = app.keytips.take_menu_arrow() {
        app.keytips.clear();
        let target = if key == egui::Key::ArrowUp { last } else { first };
        target.request_focus();
        // egui read the arrow before key tips took it: with a widget focused, it would move on
        // from the item just focused.
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        return;
    }
    let focused = buttons.iter().position(egui::Response::has_focus);
    let wrap = ui.input(|i| match focused {
        Some(0) if i.key_pressed(egui::Key::ArrowUp) => Some(last),
        Some(n) if n + 1 == buttons.len() && i.key_pressed(egui::Key::ArrowDown) => Some(first),
        _ => None,
    });
    if let Some(target) = wrap {
        target.request_focus();
        // Instead of the move egui would make, out of the menu.
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
}

#[cfg(test)]
mod checkbox_on_tests {
    use super::*;

    #[test]
    fn click_sends_the_new_checkbox_value_and_key_tip_the_opposite() {
        // Click: the checkbox bool already holds the new choice.
        assert!(!checkbox_on(true, false));
        assert!(checkbox_on(true, true));
        // Key tip: the bool still holds the current setting, so toggle it.
        assert!(checkbox_on(false, false));
        assert!(!checkbox_on(false, true));
    }
}

#[cfg(test)]
mod combo_rematch_tests {
    use super::*;

    #[test]
    fn the_rematch_position_is_in_the_filtered_list_not_the_full_one() {
        // Only "Meiryo" matches the filter, so its row is filtered position 0 — the old code
        // returned its full-list position (2), highlighting a row that is not even shown.
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo"), ("Zebra", "Zebra")];
        let filtered = filtered_positions(&items, "me");
        assert_eq!(filtered, [2]);
        assert_eq!(rematch_selection(&items, &filtered, None, "Meiryo"), 0);
    }

    #[test]
    fn rows_inserted_before_the_highlight_keep_it_on_the_same_value() {
        // The font scan lands while the popup is open: new families sort in before the row the
        // user had navigated to. The highlight follows the value to its new position, even
        // though the current value is a different row.
        let items = [("Arial", "Arial"), ("Beta", "Beta"), ("Cambria", "Cambria"), ("Meiryo", "Meiryo"), ("Zebra", "Zebra")];
        let filtered = filtered_positions(&items, "");
        assert_eq!(rematch_selection(&items, &filtered, Some("Meiryo"), "Beta"), 3);
    }

    #[test]
    fn a_highlight_that_is_gone_falls_back_to_the_current_value() {
        // Filtered position again: "Tahoma" is full-list index 2 but filtered position 1.
        let items = [("Arial", "Arial"), ("Meiryo", "Meiryo"), ("Tahoma", "Tahoma")];
        let filtered = filtered_positions(&items, "a");
        assert_eq!(filtered, [0, 2]);
        assert_eq!(rematch_selection(&items, &filtered, Some("Gone"), "Tahoma"), 1);
    }

    #[test]
    fn a_highlight_and_current_value_both_gone_restart_at_the_first_shown_row() {
        let items = [("Arial", "Arial"), ("Meiryo", "Meiryo"), ("Tahoma", "Tahoma")];
        let filtered = filtered_positions(&items, "");
        assert_eq!(rematch_selection(&items, &filtered, Some("Gone"), "Also Gone"), 0);
        // Nothing shown at all still yields a valid (clamped downstream) position.
        assert_eq!(rematch_selection(&items, &[], Some("Meiryo"), "Meiryo"), 0);
    }
}

#[cfg(test)]
mod combo_sync_tests {
    use super::*;

    /// A state as a previous popup session left it: a typed filter, a moved highlight, and
    /// the values of the (shorter) list that session saw.
    fn left_over_state() -> ComboState {
        ComboState {
            text: "me".to_string(),
            sel: 2,
            was_open: false,
            values: ["Alpha".into(), "Beta".into()].into(),
            displays: ["Alpha".into(), "Beta".into()].into(),
            highlight: Some("Beta".into()),
        }
    }

    #[test]
    fn a_closed_popup_keeps_its_state_and_stale_values() {
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo")];
        let mut st = left_over_state();
        st.was_open = true;
        assert!(!sync_open_combo(&mut st, &items, "Alpha", false));
        // Nothing is rematched or stored while closed; reopening rematches anyway.
        assert_eq!(st.text, "me");
        assert_eq!(st.sel, 2);
        assert_eq!(st.values.len(), 2);
        assert!(!st.was_open);
    }

    #[test]
    fn a_fresh_open_forgets_the_previous_session_and_starts_from_the_current_value() {
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo")];
        let mut st = left_over_state();
        assert!(sync_open_combo(&mut st, &items, "Meiryo", true), "a fresh open asks for a repaint");
        assert_eq!(st.text, "");
        // Unfiltered now, so the current value's own position; the leftover highlight ("Beta",
        // position 1) must not win.
        assert_eq!(st.sel, 2);
        assert_eq!(&*st.values, ["Alpha", "Beta", "Meiryo"]);
        assert!(st.was_open);
    }

    #[test]
    fn an_unchanged_list_leaves_navigation_and_values_alone() {
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo")];
        let mut st = ComboState {
            sel: 2,
            was_open: true,
            values: ["Alpha".into(), "Beta".into(), "Meiryo".into()].into(),
            displays: ["Alpha".into(), "Beta".into(), "Meiryo".into()].into(),
            highlight: None,
            ..Default::default()
        };
        assert!(!sync_open_combo(&mut st, &items, "Alpha", true));
        // A rematch would pull the highlight back to the current value (position 0); with no
        // list change none runs, so the position the user navigated to stays.
        assert_eq!(st.sel, 2);
        assert_eq!(st.values.len(), 3);
    }

    #[test]
    fn an_unchanged_list_reuses_the_values_snapshot_in_an_open_popup() {
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo")];
        let mut st = ComboState {
            sel: 2,
            was_open: true,
            values: ["Alpha".into(), "Beta".into(), "Meiryo".into()].into(),
            displays: ["Alpha".into(), "Beta".into(), "Meiryo".into()].into(),
            highlight: None,
            ..Default::default()
        };
        let snapshot = Arc::clone(&st.values);

        // Another frame with the same list keeps the snapshot and the existing row position.
        // Rematching would move the selection to Alpha at position 0.
        assert!(!sync_open_combo(&mut st, &items, "Alpha", true));
        assert!(Arc::ptr_eq(&snapshot, &st.values));
        assert_eq!(st.sel, 2);
    }

    #[test]
    fn a_list_change_under_an_open_popup_follows_the_highlight_and_stores_the_new_values() {
        // The font scan lands: Cambria sorts in before the row the user had navigated to.
        let items = [("Arial", "Arial"), ("Beta", "Beta"), ("Cambria", "Cambria"), ("Meiryo", "Meiryo")];
        let mut st = ComboState {
            sel: 2,
            was_open: true,
            values: ["Arial".into(), "Beta".into(), "Meiryo".into()].into(),
            displays: ["Arial".into(), "Beta".into(), "Meiryo".into()].into(),
            highlight: Some("Meiryo".into()),
            ..Default::default()
        };
        assert!(!sync_open_combo(&mut st, &items, "Beta", true));
        assert_eq!(st.sel, 3);
        assert_eq!(&*st.values, ["Arial", "Beta", "Cambria", "Meiryo"]);
    }

    #[test]
    fn a_list_change_with_the_highlight_gone_falls_back_to_the_current_value_in_the_filtered_rows() {
        let items = [("Arial", "Arial"), ("Meiryo", "Meiryo"), ("Tahoma", "Tahoma")];
        let mut st = ComboState {
            text: "a".into(),
            sel: 0,
            was_open: true,
            values: ["Arial".into()].into(),
            displays: ["Arial".into()].into(),
            highlight: Some("Gone".into()),
        };
        assert!(!sync_open_combo(&mut st, &items, "Tahoma", true));
        // The filter "a" shows Arial and Tahoma; Tahoma is filtered position 1, not 2.
        assert_eq!(st.sel, 1);
        assert_eq!(st.values.len(), 3);
    }

    #[test]
    fn a_preview_change_under_an_open_popup_follows_the_highlight_in_the_filtered_rows() {
        let items = [("General", "General   2"), ("Currency", "Currency   $2.00"), ("Accounting", "Accounting   $ 2.00")];
        let mut st = ComboState {
            text: "0".into(),
            sel: 1,
            was_open: true,
            values: items.iter().map(|(value, _)| (*value).to_owned()).collect(),
            displays: items.iter().map(|(_, display)| (*display).to_owned()).collect(),
            highlight: Some("Accounting".into()),
        };
        let filtered = filtered_positions(&items, &st.text);
        assert_eq!(highlighted_value(&items, &filtered, st.sel).as_deref(), Some("Accounting"));

        // General now matches the filter and takes a row ahead of the previous highlight.
        let updated = [("General", "General   20"), ("Currency", "Currency   $20.00"), ("Accounting", "Accounting   $ 20.00")];
        assert!(!sync_open_combo(&mut st, &updated, "Currency", true));
        let filtered = filtered_positions(&updated, &st.text);
        assert_eq!(highlighted_value(&updated, &filtered, st.sel).as_deref(), Some("Accounting"));
    }

    #[test]
    fn a_preview_change_rematches_the_current_value_without_a_stored_highlight() {
        let items = [("General", "General   2"), ("Currency", "Currency   $2.00")];
        let mut st = ComboState {
            text: "0".into(),
            sel: 0,
            was_open: true,
            values: items.iter().map(|(value, _)| (*value).to_owned()).collect(),
            displays: items.iter().map(|(_, display)| (*display).to_owned()).collect(),
            highlight: None,
        };
        let snapshot = Arc::clone(&st.values);

        // Currency was the only match. General's preview gains a zero and now matches ahead
        // of it; the user never navigated, so the selection rematches to the current value
        // instead of staying on the position General took.
        let updated = [("General", "General   20"), ("Currency", "Currency   $20.00")];
        assert!(!sync_open_combo(&mut st, &updated, "Currency", true));
        let filtered = filtered_positions(&updated, &st.text);
        assert_eq!(highlighted_value(&updated, &filtered, st.sel).as_deref(), Some("Currency"));
        assert_eq!(st.sel, 1);
        assert!(Arc::ptr_eq(&snapshot, &st.values), "a display-only change leaves the values snapshot alone");
    }

    #[test]
    fn a_preview_change_that_shrinks_the_rows_rematches_the_current_value() {
        let items =
            [("General", "General   0"), ("Number", "Number   0.00"), ("Currency", "Currency   $0.00"), ("Accounting", "Accounting   $ 0.00")];
        let mut st = ComboState {
            text: "0".into(),
            sel: 2,
            was_open: true,
            values: items.iter().map(|(value, _)| (*value).to_owned()).collect(),
            displays: items.iter().map(|(_, display)| (*display).to_owned()).collect(),
            highlight: None,
        };

        // Every preview matched the filter, Currency at position 2. The previews change so
        // only Currency and Accounting still match: position 2 resolves to no row at all, and
        // the rematch must still land on the current value rather than leaving the position
        // to be clamped onto Accounting.
        let updated = [("General", "General"), ("Number", "Number"), ("Currency", "Currency   $0.00"), ("Accounting", "Accounting   $ 0.00")];
        assert!(!sync_open_combo(&mut st, &updated, "Currency", true));
        let filtered = filtered_positions(&updated, &st.text);
        assert_eq!(highlighted_value(&updated, &filtered, st.sel).as_deref(), Some("Currency"));
        assert_eq!(st.sel, 0);
    }

    #[test]
    fn values_changed_compares_values_only() {
        let old = vec!["Alpha".to_string(), "Beta".to_string()];
        assert!(!values_changed(&old, &[("Alpha", "Alpha — a new preview"), ("Beta", "Beta")]), "display-only changes do not count");
        assert!(values_changed(&old, &[("Alpha", "Alpha")]), "shorter");
        assert!(values_changed(&old, &[("Alpha", "Alpha"), ("Gamma", "Gamma")]), "longer");
        assert!(values_changed(&old, &[("Alpha", "Alpha"), ("Beta2", "Beta2")]), "a value replaced");
    }

    #[test]
    fn the_highlighted_value_resolves_through_the_filtered_rows() {
        let items = [("Alpha", "Alpha"), ("Beta", "Beta"), ("Meiryo", "Meiryo")];
        let filtered = filtered_positions(&items, "me");
        assert_eq!(highlighted_value(&items, &filtered, 0).as_deref(), Some("Meiryo"));
        assert_eq!(highlighted_value(&items, &filtered, 5), None);
        assert_eq!(highlighted_value(&items, &[], 0), None);
    }
}

#[cfg(test)]
mod combo_popup_tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// What the harness drives: the item values as they stand this frame (the test swaps them
    /// mid-scenario, as the font scan landing does), the combo's current value, and the pick
    /// the user made, if any.
    struct ComboDrive {
        values: Vec<String>,
        /// The display beside each value, where a test set one; a slot it left unset shows the
        /// value itself. A test swaps these mid-scenario to land a preview change (the number
        /// format combo's previews move with the cell value) under the open popup.
        displays: Vec<Option<String>>,
        current: String,
        picked: Option<String>,
        /// The filter text the combo held on the pass that recorded the pick, so a test can
        /// prove its filter edit was really processed and not silently dropped.
        filter_at_pick: Option<String>,
    }

    /// An editable combo on a plain anchor button, forced open, over the drive's values.
    fn combo_harness(values: &[&str], current: &str) -> egui_kittest::Harness<'static, ComboDrive> {
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(400.0, 400.0)).build_ui_state(
            |ui, drive: &mut ComboDrive| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui.ctx().set_fonts(theme::pinned_font_definitions());
                    return;
                }
                let resp = ui.add(egui::Button::new("Font name"));
                let items: Vec<(&str, &str)> = drive
                    .values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (v.as_str(), drive.displays.get(i).and_then(|d| d.as_deref()).unwrap_or(v.as_str())))
                    .collect();
                if let ComboResult::Picked(value) = editable_combo(ui, &resp, "font", &drive.current, &items, true) {
                    let state_id = resp.id.with("font").with("__combo_state");
                    drive.filter_at_pick = ui.data_mut(|d| d.get_temp::<ComboState>(state_id)).map(|st| st.text);
                    drive.picked = Some(value);
                }
            },
            ComboDrive {
                values: values.iter().map(|v| v.to_string()).collect(),
                displays: Vec::new(),
                current: current.to_string(),
                picked: None,
                filter_at_pick: None,
            },
        );
        h.run_steps(2);
        h
    }

    #[test]
    fn a_list_change_under_the_open_combo_keeps_enter_on_the_current_value() {
        // The review scenario, driven end to end: the combo opens over the standard names
        // only, the background font scan lands and the list grows under the open popup, and
        // Enter must still apply the current value — not the row that took its old position.
        let mut h = combo_harness(&["Arial", "Calibri", "Tahoma"], "Tahoma");
        assert!(h.query_by_label("Tahoma").is_some(), "the open popup draws its rows");
        assert_eq!(h.state().picked, None);

        h.state_mut().values = ["Arial", "Calibri", "Meiryo", "Tahoma", "Zebra"].iter().map(|v| v.to_string()).collect();
        h.run_steps(2);
        assert!(h.query_by_label("Meiryo").is_some(), "the grown list is what the popup now shows");
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked.as_deref(), Some("Tahoma"), "Enter applies the current value, not Meiryo at its stale position");
    }

    #[test]
    fn a_preview_change_under_the_open_combo_keeps_enter_on_the_current_value() {
        // The number-format case, driven end to end: the filter shows only the current value,
        // a preview change lets another format match ahead of it, and Enter must still apply
        // the current value — the user never navigated, so nothing but the previews moved.
        let mut h = combo_harness(&["General", "Currency"], "Currency");
        h.state_mut().displays = vec![Some("General   2".to_string()), Some("Currency   $2.00".to_string())];
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Text("0".to_string()));
        h.run_steps(2);
        assert!(h.query_by_label("General   2").is_none(), "the filter leaves only Currency's preview");
        assert!(h.query_by_label("Currency   $2.00").is_some());
        assert_eq!(h.state().picked, None);

        h.state_mut().displays = vec![Some("General   20".to_string()), Some("Currency   $20.00".to_string())];
        h.run_steps(2);
        assert!(h.query_by_label("General   20").is_some(), "General's preview now matches ahead of Currency");
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().filter_at_pick.as_deref(), Some("0"), "the filter edit was really processed");
        assert_eq!(h.state().picked.as_deref(), Some("Currency"), "Enter applies the current value, not General at its stale position");
    }

    #[test]
    fn enter_applies_the_current_font_when_it_arrives_before_any_navigation() {
        let mut h = combo_harness(&["Arial", "Calibri", "Tahoma"], "Meiryo");
        assert!(h.query_by_label("Arial").is_some(), "the popup opens before the current font is available");
        assert!(h.query_by_label("Meiryo").is_none());

        h.state_mut().values = ["Arial", "Calibri", "Meiryo", "Tahoma"].iter().map(|v| v.to_string()).collect();
        h.run_steps(2);
        assert!(h.query_by_label("Meiryo").is_some(), "the scan has added the current font");
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked.as_deref(), Some("Meiryo"));
    }

    #[test]
    fn enter_applies_the_navigated_row_when_the_list_grows_after_arrow_navigation() {
        // The counterpart of the test above: the highlight is only remembered after the user
        // navigates, and this checks that side of the bargain — a row reached by arrow key IS
        // remembered, and a list change under the open popup follows it to its new position.
        // The combo opens over a list without the current value, the user arrows down to
        // Calibri, and the scan then lands with Beta sorted in ahead of it (and the current
        // value, Meiryo, arriving in the same growth). Enter must apply Calibri: not Beta at
        // its stale position, and not the current value taking over as it does when the user
        // never navigated.
        let mut h = combo_harness(&["Arial", "Calibri"], "Meiryo");
        assert!(h.query_by_label("Calibri").is_some(), "the open popup draws its rows");
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing to a row does not apply it");

        h.state_mut().values = ["Arial", "Beta", "Calibri", "Meiryo"].iter().map(|v| v.to_string()).collect();
        h.run_steps(2);
        assert!(h.query_by_label("Beta").is_some(), "the grown list is what the popup now shows");
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked.as_deref(), Some("Calibri"), "Enter applies the navigated row at its new position, not Beta at its stale one");
    }

    #[test]
    fn a_resting_pointer_does_not_take_the_highlight_back_from_the_arrow_keys() {
        // The pointer comes to rest over Calibri, which highlights it; an ArrowDown with no
        // pointer movement must then move the highlight to Tahoma and keep it there, so
        // Enter applies Tahoma — before the fix, the hovered row took the highlight back
        // on the same pass the arrow moved it, and Enter applied Calibri.
        let mut h = combo_harness(&["Arial", "Calibri", "Tahoma"], "Arial");
        h.query_by_label("Calibri").expect("the open popup draws its rows").hover();
        h.run_steps(2);
        assert_eq!(h.state().picked, None);

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing to a row does not apply it");

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked.as_deref(), Some("Tahoma"), "Enter applies the row the arrow reached, not the row under the resting pointer");
    }

    #[test]
    fn a_rematch_under_the_open_combo_scrolls_the_current_font_into_view() {
        // Seventeen standard names fill more than the nine visible rows, and the current
        // font is not among them. When the scan lands and appends it, the rematch selects
        // its row at the end of the list — the popup must scroll that row into view, not
        // leave the highlight on a row the user cannot see.
        let standard = ["F01", "F02", "F03", "F04", "F05", "F06", "F07", "F08", "F09", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17"];
        let mut h = combo_harness(&standard, "Zebra");
        let first = h.query_by_label("F01").expect("the open popup draws its rows").rect();
        let second = h.query_by_label("F02").expect("the open popup draws its rows").rect();
        let pitch = second.top() - first.top();
        assert!(pitch > 0.0, "the rows are laid out top to bottom");

        let mut grown = standard.to_vec();
        grown.push("Zebra");
        h.state_mut().values = grown.iter().map(|v| v.to_string()).collect();
        // Let the scroll settle: the reveal is requested once, on the rematch pass, and the
        // scroll area animates towards it over the following passes.
        h.run_steps(60);

        let zebra = h.query_by_label("Zebra").expect("the grown list is what the popup now shows").rect();
        assert!(
            zebra.top() >= first.top() - 1.0 && zebra.bottom() <= first.top() + 10.0 * pitch,
            "the rematched row is inside the visible band: first row at {first:?}, Zebra at {zebra:?}"
        );
        assert_eq!(h.state().picked, None, "scrolling to the row does not apply it");
    }

    #[test]
    fn a_filter_edit_and_enter_in_one_pass_apply_the_highlighted_value() {
        // The user arrows down to Alpha, then a filter edit and Enter land in one pass.
        // The edit narrows the rows to Alpha and Alpine: the old position (1) now lands on
        // Alpine, but the highlighted value is still shown — at position 0 — so Enter must
        // apply Alpha. Before the fix, the header clamped the old position into the new
        // rows and Enter applied Alpine; the sync at the top of the popup runs before the
        // edit, so no later pass could correct it.
        let mut h = combo_harness(&["Beta", "Alpha", "Alpine"], "Beta");
        h.run_steps(2); // let the filter field take focus
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing to Alpha does not apply it");

        h.input_mut().events.push(egui::Event::Text("Alp".to_string()));
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(h.state().filter_at_pick.as_deref(), Some("Alp"), "the filter edit was processed on the pick pass");
        assert_eq!(h.state().picked.as_deref(), Some("Alpha"), "Enter applies the highlighted value at its new position, not Alpine at its old one");
    }

    #[test]
    fn a_filter_edit_that_hides_the_highlight_falls_back_to_the_current_value_in_the_same_pass() {
        // The user arrows down to Beta, then a filter edit and Enter land in one pass.
        // The edit hides Beta, so the rematch falls back to the current value, Alpha, at
        // position 0 of the new rows. Before the fix, the old position (1) was clamped
        // onto Alpine and Enter applied that instead.
        let mut h = combo_harness(&["Alpha", "Beta", "Alpine"], "Alpha");
        h.run_steps(2); // let the filter field take focus
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing to Beta does not apply it");

        h.input_mut().events.push(egui::Event::Text("Alp".to_string()));
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(h.state().filter_at_pick.as_deref(), Some("Alp"), "the filter edit was processed on the pick pass");
        assert_eq!(
            h.state().picked.as_deref(),
            Some("Alpha"),
            "with the highlight filtered out, Enter applies the current value, not the row at the old position"
        );
    }

    #[test]
    fn a_filter_edit_with_no_matching_rows_applies_nothing_on_enter() {
        // A filter that matches nothing leaves no row to apply: Enter in the same pass
        // picks nothing. (Had the edit been dropped, Enter would have applied Beta from
        // the unfiltered rows, so this also proves the edit was processed.)
        let mut h = combo_harness(&["Beta", "Alpha", "Alpine"], "Beta");
        h.run_steps(2); // let the filter field take focus
        h.input_mut().events.push(egui::Event::Text("Zzz".to_string()));
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "no shown row means Enter applies nothing");
    }

    #[test]
    fn a_filter_edit_and_an_arrow_in_one_pass_move_from_the_rematched_row() {
        // The user arrows down to Alpha, then a filter edit and ArrowDown land in one
        // pass. The rematch first puts Alpha at position 0 of the new rows (Alpha,
        // Alpine), so the arrow moves on to Alpine, and Enter applies it. Before the
        // fix, the arrow moved from the clamped old position and wrapped back to Alpha.
        let mut h = combo_harness(&["Beta", "Alpha", "Alpine"], "Beta");
        h.run_steps(2); // let the filter field take focus
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing to Alpha does not apply it");

        h.input_mut().events.push(egui::Event::Text("Alp".to_string()));
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(h.state().picked, None, "arrowing after the edit does not apply a row");

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().filter_at_pick.as_deref(), Some("Alp"), "the filter edit was processed before the pick");
        assert_eq!(h.state().picked.as_deref(), Some("Alpine"), "the arrow moved from the rematched row to Alpine");
    }

    #[test]
    fn clearing_the_filter_reveals_the_row_the_edit_rematched() {
        // The report's scenario, driven end to end: seventeen rows, the filter narrows
        // them to the last one, an arrow press makes that row the remembered highlight,
        // and clearing the filter rematches the highlight back to position 16 — beyond
        // the nine visible rows. The popup must scroll that row into view on the edit
        // pass; before the fix it stayed off-screen, although Enter would have applied it.
        let names = ["F01", "F02", "F03", "F04", "F05", "F06", "F07", "F08", "F09", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "Verdana"];
        let mut h = combo_harness(&names, "F01");
        let first = h.query_by_label("F01").expect("the open popup draws its rows").rect();
        let second = h.query_by_label("F02").expect("the open popup draws its rows").rect();
        let pitch = second.top() - first.top();
        assert!(pitch > 0.0, "the rows are laid out top to bottom");

        h.run_steps(2); // let the filter field take focus
        h.input_mut().events.push(egui::Event::Text("v".to_string()));
        h.run_steps(2);
        assert!(h.query_by_label("Verdana").is_some(), "the filter leaves Verdana");
        assert!(h.query_by_label("F02").is_none(), "the filter leaves only Verdana");

        // The single shown row wraps the arrow back to itself, which still counts as
        // navigation and records Verdana as the remembered highlight.
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert_eq!(h.state().picked, None, "arrowing does not apply the row");

        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        // Let the scroll settle: the reveal is requested once, on the edit pass, and
        // the scroll area animates towards it over the following passes.
        h.run_steps(60);

        assert!(h.query_by_label("F02").is_some(), "clearing the filter shows every row again");
        let verdana = h.query_by_label("Verdana").expect("the full list is what the popup now shows").rect();
        assert!(
            verdana.top() >= first.top() - 1.0 && verdana.bottom() <= first.top() + 10.0 * pitch,
            "the rematched row is inside the visible band: first row at {first:?}, Verdana at {verdana:?}"
        );
        assert_eq!(h.state().picked, None, "revealing the row does not apply it");
    }
}
