use super::about::about;
use super::analysis::{analysis_toolpak, cancel_solver_options, goal_seek, in_solver_options, solver, solver_results};
use super::charts::{recommended_charts, select_data};
use super::command_search::command_search;
use super::cond_format_rules::manage_rules;
use super::data::{advanced_filter_form, data_validation_form, sort};
use super::find::{find, go_to};
use super::format_cells::format_cells;
use super::function_arguments::function_arguments;
use super::insert_function::insert_function;
use super::names::{name_manager, paste_name};
use super::paste::{paste_special, paste_special_shortcuts};
use super::ref_edit::{RefLabel, SHEET_DELETED, end_pick, home_sheet_deleted, place_window, ref_edit, window_shown};
use super::spelling::spelling;
use super::zoom::zoom;
use super::{Dialog, Field, Json, Key, Map, RefPick, SheetApp, json, vec2};
use crate::controls::EditorUi as _;
use gridcraft_engine::model::PageOrder;

const GO_TO_SPECIAL_VALUE_TYPES: [(&str, &str); 4] = [("numbers", "Numbers"), ("text", "Text"), ("logicals", "Logical"), ("errors", "Errors")];
/// Maximum number of recent journal commands listed in the Command Journal dialog.
const JOURNAL_VISIBLE_LIMIT: usize = 500;
/// Maximum characters formatted into one cached journal preview line.
const JOURNAL_PREVIEW_CHARS: usize = 200;
/// Minimum horizontal breathing room kept around modal dialog windows.
const DIALOG_VIEWPORT_MARGIN: f32 = 32.0;

/// Identity of the journal snapshot cached by [`JournalCache`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct JournalKey {
    len: usize,
    first: Option<(usize, usize)>,
    last: Option<(usize, usize)>,
}

impl JournalKey {
    fn of(journal: &[(String, Json)]) -> Self {
        Self {
            len: journal.len(),
            first: journal.first().map(|(id, _)| (id.as_ptr() as usize, id.len())),
            last: journal.last().map(|(id, _)| (id.as_ptr() as usize, id.len())),
        }
    }
}

/// One cached single-line journal preview paired with its index in `Session::journal`.
#[derive(Clone, Debug)]
struct JournalRow {
    index: usize,
    preview: String,
}

/// Formatted single-line previews kept on the Command Journal dialog until `Session::journal`
/// changes, so opening or scrolling the dialog does not re-serialize large payloads every pass.
#[derive(Clone, Debug)]
pub(crate) struct JournalCache {
    key: JournalKey,
    rows: Vec<JournalRow>,
}

/// `fmt::Write` sink that folds line breaks into spaces and stops once `limit` chars are written.
struct BoundedLine {
    text: String,
    chars: usize,
    limit: usize,
    truncated: bool,
}

impl std::fmt::Write for BoundedLine {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for ch in s.chars() {
            if self.chars >= self.limit {
                self.truncated = true;
                return Err(std::fmt::Error);
            }
            if matches!(ch, '\n' | '\r' | '\t') {
                self.text.push(' ');
            } else {
                self.text.push(ch);
            }
            self.chars += 1;
        }
        Ok(())
    }
}

fn format_journal_preview(id: &str, params: &Json) -> String {
    use std::fmt::Write as _;
    let mut line = BoundedLine { text: String::with_capacity(JOURNAL_PREVIEW_CHARS), chars: 0, limit: JOURNAL_PREVIEW_CHARS, truncated: false };
    let _ = write!(&mut line, "{id} {params}");
    if line.truncated {
        line.text.push('…');
    }
    line.text
}

fn journal_rows<'a>(cache: &'a mut Option<JournalCache>, journal: &[(String, Json)]) -> &'a [JournalRow] {
    let key = JournalKey::of(journal);
    if cache.as_ref().is_none_or(|cached| cached.key != key) {
        let rows = journal
            .iter()
            .enumerate()
            .rev()
            .take(JOURNAL_VISIBLE_LIMIT)
            .map(|(index, (id, params))| JournalRow { index, preview: format_journal_preview(id, params) })
            .collect();
        *cache = Some(JournalCache { key, rows });
    }
    cache.as_ref().map_or(&[], |cached| cached.rows.as_slice())
}

fn go_to_special_includes(d: &Dialog, value_type: &str) -> bool {
    d.values.get(value_type).and_then(Json::as_bool).unwrap_or(true)
}

fn go_to_special_params(d: &Dialog) -> Json {
    let kind = d.values.get("kind").and_then(Json::as_str).unwrap_or("blanks");
    let mut params = json!({"kind": kind});
    if matches!(kind, "constants" | "formulas") {
        let types: Vec<_> =
            GO_TO_SPECIAL_VALUE_TYPES.iter().filter_map(|&(value_type, _)| go_to_special_includes(d, value_type).then_some(value_type)).collect();
        if types.len() != GO_TO_SPECIAL_VALUE_TYPES.len() {
            params["valueTypes"] = json!(types);
        }
    }
    params
}

/// Builds the command params from form values for dialogs that need translation.
/// The parameters OK sends to the dialog's command: its field values, reshaped per dialog.
/// Unchanged hyperlink display text is omitted so its number or formula stays intact.
pub(crate) fn build_params(d: &Dialog) -> Json {
    let mut v = Json::Object(d.values.clone());
    match d.name.as_str() {
        "insertLink" => {
            if d.original_link_text.as_deref().is_some_and(|text| d.values.get("text").and_then(Json::as_str) == Some(text))
                && let Some(m) = v.as_object_mut()
            {
                m.remove("text");
            }
        }
        "advancedFilter" => {
            if let Some(m) = v.as_object_mut() {
                m.remove("action");
                if d.values.get("action").and_then(Json::as_str) != Some("copy") {
                    m.remove("copyTo");
                }
                if m.get("criteria").and_then(Json::as_str).is_some_and(|s| s.trim().is_empty()) {
                    m.remove("criteria");
                }
            }
        }
        "dataValidation" => {
            let kind = d.values.get("type").and_then(Json::as_str).unwrap_or("any");
            let operator = d.values.get("operator").and_then(Json::as_str).unwrap_or("between");
            if let Some(m) = v.as_object_mut() {
                if !matches!(operator, "between" | "notBetween") || matches!(kind, "any" | "list" | "custom") {
                    m.remove("formula2");
                }
                if matches!(kind, "any" | "list" | "custom") {
                    m.remove("operator");
                }
                if kind == "any" {
                    m.remove("formula1");
                }
                if kind != "list" {
                    m.remove("dropdown");
                }
            }
        }
        "goToSpecial" => v = go_to_special_params(d),
        "fromClipboard" => {
            let delimiter = match d.values.get("separator").and_then(Json::as_str) {
                Some("semicolon") => ";",
                Some("tab") => "\t",
                Some("space") => " ",
                Some("other") => d.values.get("other").and_then(Json::as_str).unwrap_or_default(),
                _ => ",",
            };
            v = json!({ "text": d.values.get("text"), "delimiter": delimiter, "at": d.values.get("at") });
        }
        "textToColumns" => {
            let mut delims = Vec::new();
            for (k, c) in [("tab", "\t"), ("semicolon", ";"), ("comma", ","), ("space", " ")] {
                if d.values.get(k).and_then(Json::as_bool) == Some(true) {
                    delims.push(json!(c));
                }
            }
            v["delimiters"] = Json::Array(delims);
        }
        "removeDuplicates" | "subtotal" => {
            if let Some(t) = d.values.get("columnsText").and_then(Json::as_str).filter(|t| !t.trim().is_empty()) {
                v["columns"] = Json::Array(t.split(',').map(|c| json!(c.trim().to_ascii_uppercase())).collect());
            }
        }
        "allowEditRanges" => {
            if let Some(m) = v.as_object_mut() {
                // Blank fields mean "unchanged"; the check box clears a password.
                m.retain(|_, x| x.as_str().is_none_or(|s| !s.trim().is_empty()));
                if m.remove("removePassword").and_then(|x| x.as_bool()) == Some(true) {
                    m.insert("password".into(), json!(""));
                }
            }
        }
        "cfQuick" => {
            let mut rule = Map::new();
            for (k, val) in &d.values {
                rule.insert(k.clone(), val.clone());
            }
            v = json!({"rule": Json::Object(rule)});
            if let Some(pick) = d.pick.as_ref().filter(|pick| !pick.applies_to.is_empty() && !pick.sheet.is_empty()) {
                v["sheet"] = json!(pick.sheet.as_str());
                v["range"] = json!(pick.applies_to);
            }
        }
        "newFormattingRule" => v = super::cond_format_rules::rule_params(d),
        "series" => {
            if let Some(s) = d.values.get("stop").and_then(Json::as_str).and_then(|s| s.parse::<f64>().ok()) {
                v["stop"] = json!(s);
            } else if let Some(m) = v.as_object_mut() {
                m.remove("stop");
            }
        }
        "defineName" => {
            if let Some(m) = v.as_object_mut() {
                for key in ["scope", "oldScope"] {
                    if m.get(key).and_then(Json::as_str) == Some("Workbook") {
                        m.remove(key);
                    }
                }
            }
        }
        "pageSetup" => {
            // A margin dragged below zero is zero, as the Margins command makes it (Page Setup
            // refuses negative margins from other callers).
            for key in ["left", "right", "top", "bottom", "header", "footer"] {
                if let Some(inches) = d.values.get(key).and_then(Json::as_f64) {
                    v[key] = json!(inches.max(0.0));
                }
            }
        }
        _ => {}
    }
    v
}

fn command_error(app: &mut SheetApp, d: &mut Dialog, e: String) {
    if d.name == "analysisToolPak" && e.contains(gridcraft_engine::cmd::analysis::OVERWRITE_ERROR) {
        // Data Analysis asks before replacing data in its output range.
        d.values.insert("askOverwrite".into(), json!(true));
    } else if d.name == "openPassword" && e.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED) {
        // The decryption password opened an encrypted, reserved workbook; ask for the modify password.
        let mut params = Json::Object(d.values.clone());
        params["modify"] = json!(true);
        if let Some(next) = Dialog::open(app, "openPassword", params) {
            *d = Dialog { back: d.back.take(), ..next };
        }
    } else if d.name == "openPassword" {
        // A wrong password: say so, clear the field and stay open for another try.
        let field = if d.values.contains_key("modifyPassword") { "modifyPassword" } else { "password" };
        d.values.insert(field.into(), json!(""));
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    } else {
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
}

fn journal_dialog(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog) {
    let rows = journal_rows(&mut d.journal_cache, &app.session.journal);
    let row_height = ui.spacing().interact_size.y;
    let row_step = row_height + ui.spacing().item_spacing.y;
    let copy_label = app.ui.language.tr("Copy");
    let copy_tip = app.ui.language.tr("Copy full entry");
    let mut copy_index = None;
    egui::ScrollArea::vertical().max_height(360.0).show_rows(ui, row_height, rows.len(), |ui, range| {
        for row in rows.get(range).unwrap_or_default() {
            ui.push_id(row.index, |ui| {
                let row_resp =
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), row_height), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let copy = ui.compact_action(copy_label).on_hover_text(copy_tip);
                        if copy.clicked() {
                            copy_index = Some(row.index);
                        }
                        let mut gained = copy.gained_focus();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            gained |= crate::controls::selectable_mono_line(ui, &row.preview).gained_focus();
                        });
                        gained
                    });
                if row_resp.inner {
                    // Reveal one neighbor above and below so virtualized `show_rows` draws the
                    // next/previous row before the next Tab or Shift+Tab press.
                    ui.scroll_to_rect(row_resp.response.rect.expand2(vec2(0.0, row_step)), None);
                }
            });
        }
    });
    if let Some((id, p)) = copy_index.and_then(|idx| app.session.journal.get(idx)) {
        ui.ctx().copy_text(format!("{id} {p}"));
    }
}

#[derive(Clone, Default)]
pub(crate) struct DialogTabStops {
    pub first: Option<craft_ui::runtime::focus::FocusTarget>,
    pub focused: bool,
    pub last: Option<craft_ui::runtime::focus::FocusTarget>,
    pub close: Option<craft_ui::runtime::focus::FocusTarget>,
    pub body_widgets: std::ops::Range<usize>,
    pub modal: bool,
}

#[derive(Clone, Copy, Default)]
struct DialogTabState {
    pass: u64,
    in_body: bool,
    /// Non-dialog control that held focus when the dialog opened (for example a ribbon or
    /// status-bar button that opened it), kept until focus enters the dialog or moves elsewhere.
    opener_focus: Option<egui::Id>,
    /// True after a dialog opens during a primary pointer press whose Craft focus change applies
    /// at the end of that pass, so the next pass captures the clicked opener control.
    capture_click_opener: bool,
}

fn dialog_tab_state_key(ctx: &egui::Context, id: egui::Id) -> egui::Id {
    id.with(("focus_in_body", ctx.viewport_id()))
}

pub(crate) fn clear_dialog_tab_state(ctx: &egui::Context, id: egui::Id) {
    let key = dialog_tab_state_key(ctx, id);
    ctx.data_mut(|d| d.remove_temp::<DialogTabState>(key));
}

fn widget_in_dialog(ctx: &egui::Context, id: egui::Id, widget_id: egui::Id) -> bool {
    ctx.viewport(|v| v.this_pass.widgets.get(widget_id).or_else(|| v.prev_pass.widgets.get(widget_id)).is_some_and(|widget| widget.layer_id.id == id))
}

fn dialog_tab_origin(ctx: &egui::Context, id: egui::Id, stops: &DialogTabStops, was_in_body: bool, opener_focus: Option<egui::Id>) -> (bool, bool) {
    if stops.modal {
        return (true, was_in_body);
    }
    let Some(prev_focused) = crate::framework::focus_before_pass(ctx) else {
        return (true, was_in_body);
    };
    let Some(prev_id) = prev_focused else {
        return (true, false);
    };
    if crate::framework::is_sheet_grid(ctx, prev_id) || opener_focus == Some(prev_id) {
        return (true, false);
    }
    if Some(craft_ui::runtime::focus::FocusTarget::Id(prev_id)) == stops.close {
        return (true, false);
    }
    ctx.viewport(|v| {
        if let Some((layer, idx)) = v.this_pass.widgets.order(prev_id) {
            return if layer.id == id { (true, stops.body_widgets.contains(&idx)) } else { (false, false) };
        }
        if let Some(widget) = v.prev_pass.widgets.get(prev_id) {
            return if widget.layer_id.id == id { (true, was_in_body) } else { (false, false) };
        }
        (false, false)
    })
}

pub(crate) fn focus_dialog_on_tab(ctx: &egui::Context, id: egui::Id, stops: DialogTabStops, active: bool) {
    let key = dialog_tab_state_key(ctx, id);
    let pass = ctx.cumulative_pass_nr();
    let prev = ctx.data(|d| d.get_temp::<DialogTabState>(key)).filter(|state| state.pass.checked_add(1) == Some(pass));
    let was_in_body = prev.is_some_and(|state| state.in_body);
    let before = crate::framework::focus_before_pass(ctx).flatten();
    let (mut opener_focus, mut capture_click_opener) = match prev {
        None => {
            let opener = before.filter(|&fid| !widget_in_dialog(ctx, id, fid));
            let click_open = ctx.input(|i| i.pointer.primary_pressed()) && !stops.focused;
            (opener, click_open)
        }
        Some(state) if state.capture_click_opener => {
            let opener = before.filter(|&fid| !widget_in_dialog(ctx, id, fid));
            (opener, false)
        }
        Some(state) => (state.opener_focus, false),
    };
    let mut in_body = stops.focused;
    if active && !stops.focused && !crate::controls::any_popup_open(ctx) {
        let tab_dir = craft_ui::runtime::keys::pass_events(ctx).iter().find_map(|(_, ev)| match ev {
            egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. }
                if !modifiers.ctrl && !modifiers.alt && !modifiers.command && !modifiers.mac_cmd =>
            {
                Some(modifiers.shift)
            }
            _ => None,
        });
        if let Some(back) = tab_dir {
            let (may_enter, came_from_body) = dialog_tab_origin(ctx, id, &stops, was_in_body, opener_focus);
            if may_enter {
                let target = if came_from_body {
                    stops.close.or(if back { stops.last.or(stops.first) } else { stops.first })
                } else if back {
                    stops.last.or(stops.first)
                } else {
                    stops.first
                };
                if let Some(target) = target {
                    craft_ui::runtime::focus::request(ctx, target);
                    in_body = Some(target) != stops.close;
                    opener_focus = None;
                    capture_click_opener = false;
                }
            }
        }
    }
    if !capture_click_opener && (stops.focused || ctx.memory(|m| m.focused()) != opener_focus) {
        opener_focus = None;
    }
    ctx.data_mut(|d| {
        d.insert_temp(key, DialogTabState { pass, in_body, opener_focus, capture_click_opener });
    });
}

fn dialog_width(name: &str, ctx: &egui::Context) -> f32 {
    let base: f32 = match name {
        "formatCells" => 560.0,
        "about" => 820.0,
        "insertFunction" | "functionArguments" | "commandSearch" | "nameManager" | "manageRules" | "newFormattingRule" | "journal" | "agents"
        | "equation" => 520.0,
        "macros" => 480.0,
        "recommendedCharts" => 600.0,
        "analysisToolPak" => 420.0,
        "solver" => 460.0,
        "assignAction" => 440.0,
        "zoom" => 220.0,
        "pasteSpecial" => 480.0,
        _ => 380.0,
    };
    let viewport_width = ctx.content_rect().width();
    if viewport_width.is_finite() && viewport_width > 0.0 { base.min((viewport_width - DIALOG_VIEWPORT_MARGIN).max(200.0)) } else { base }
}

/// Takes and draws the active dialog, dispatches its body by name, consumes picture-inbox results, runs OK/confirm commands, handles Esc/close and restores the back-dialog stack.
pub fn show(app: &mut SheetApp, ctx: &egui::Context) {
    crate::controls::forward_claimed_keys(ctx);
    let Some(mut d) = app.dialog.take() else { return };
    let home = app.ui_window();
    if d.name == "createFromSelection" {
        show_create_from_selection(app, ctx, d);
        return;
    }
    // The macro step editor is a large resizable window of its own.
    if d.name == "macroEditor" {
        let mut open = true;
        crate::macro_editor::window(app, ctx, &mut d, &mut open);
        if !open {
            app.macros.editor = None;
            app.grid.macro_overlay = None;
        } else if app.ui_window() != home {
            // Something run from the editor switched windows: the editor stays in its own.
            app.return_dialog(home, d);
        } else {
            app.dialog = Some(d);
        }
        return;
    }
    if d.name == "pasteSpecial" {
        paste_special_shortcuts(&mut d, ctx);
    }
    let mut open = true;
    let mut win_open = true;
    let mut confirm = false;
    let width = dialog_width(&d.name, ctx);
    let window_id = egui::Id::unique("dialog").with(&d.name);
    let window = egui::Window::new(app.ui.language.tr(&d.title))
        .id(window_id)
        .collapsible(false)
        .resizable(false)
        .default_width(width)
        // A default position, not an anchor: egui anchors can't be dragged, and dialogs move by their title bar.
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center() + vec2(0.0, -40.0))
        .open(&mut win_open);
    let window = match d.name.as_str() {
        "insertPicture" => window.default_height(240.0),
        "advancedFilter" => window.default_height(0.0),
        _ => window,
    };
    let window = super::sort_dialog::window(window, &d.name, ctx, app.ui.language);
    let (window, collapsed) = place_window(app, ctx, &mut d, window, window_id);
    let mut body_stops = craft_ui::runtime::focus::RegionStops::default();
    let mut tracked_stops = crate::controls::DialogStops::default();
    let mut body_widgets = 0..0;
    let (shown, outer_stops) = craft_ui::runtime::focus::stops_in(ctx, || {
        crate::controls::with_dialog_scope(ctx, || {
            window.show(ctx, |ui| {
                // Track body stops separately from egui::Window's title bar so initial Tab enters
                // the first control, while Tab past the last control can still reach Close window.
                let layer = ui.layer_id();
                let start = ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(layer).count());
                let ((), inner_stops) = craft_ui::runtime::focus::stops_in(ctx, || {
                    let ((), tracked) = crate::controls::with_dialog_stops(ctx, || {
            if let Some(key) = &collapsed {
                let title = d.title.clone();
                ref_edit(app, ui, &mut d, key, RefLabel::Named(&title), (width - 40.0).min(380.0));
                return;
            }
            ui.set_min_width(width - 20.0);
            match d.name.as_str() {
                "formatCells" => format_cells(app, ui, &mut d, &mut confirm),
                "dataValidation" => data_validation_form(app, ui, &mut d, &mut confirm, &mut open),
                "advancedFilter" => advanced_filter_form(app, ui, &mut d, &mut confirm, &mut open),
                "insertFunction" => insert_function(app, ui, &mut d, &mut confirm),
                "functionArguments" => function_arguments(app, ui, &mut d, &mut confirm, &mut open),
                "find" => find(app, ui, &mut d),
                "goTo" => go_to(app, ui, &mut d, &mut confirm),
                "zoom" => zoom(ui, &mut d, &mut confirm, &mut open),
                "sort" => sort(app, ui, &mut d, &mut confirm),
                "nameManager" => name_manager(app, ui, &mut d, &mut open),
                "pasteName" => paste_name(app, ui, &mut d, &mut confirm, &mut open),
                "manageRules" => manage_rules(app, ui),
                "newFormattingRule" => super::cond_format_rules::new_formatting_rule(ui, &mut d, &mut confirm, &mut open),
                "recommendedCharts" => recommended_charts(app, ui, &mut d, &mut confirm, &mut open),
                "selectData" => select_data(app, ui, &mut d, &mut confirm, &mut open),
                "commandSearch" => command_search(app, ui, &mut d, &mut confirm),
                "goalSeek" => goal_seek(app, ui, &mut d, &mut confirm, &mut open),
                "equation" => crate::equation::editor(app, ui, &mut d, &mut confirm, &mut open),
                "pasteSpecial" => paste_special(app, ui, &mut d, &mut confirm, &mut open),
                "analysisToolPak" => analysis_toolpak(app, ui, &mut d, &mut confirm, &mut open),
                "solver" => solver(app, ui, &mut d, &mut confirm, &mut open),
                "solverResults" => solver_results(app, ui, &mut d, &mut open),
                "spelling" => spelling(app, ui, &mut d, &mut open),
                "assignAction" => crate::control_ui::assign_dialog(app, ui, &mut d, &mut open),
                "formatControl" => crate::control_ui::format_dialog(app, ui, &mut d, &mut open),
                "controlQuestion" => crate::control_ui::question_dialog(app, ui, &mut d, &mut open),
                "agents" => {
                    ui.caption("GridCraft is fully drivable by agents. Every menu item, button and gesture is a command:");
                    ui.add_space(4.0);
                    crate::controls::selectable_mono(
                        ui,
                        "gridcraft --control 7979        # JSON-lines control channel\ngridcraft-cli mcp --connect 7979   # MCP bridged to this window\ngridcraft-cli mcp                   # headless MCP server",
                    );
                    ui.add_space(4.0);
                    ui.caption(format!("{} engine commands are available. See docs/mcp.md and docs/control-protocol.md.", gridcraft_engine::command_specs().len()));
                }
                "about" => about(ui, &mut d),
                "journal" => journal_dialog(app, ui, &mut d),
                "macros" => crate::macro_ui::macros_dialog(app, ui, &mut d, &mut open),
                "recordMacro" => crate::macro_ui::record_dialog(app, ui, &mut d, &mut open),
                "statistics" | "accessibility" | "errorChecking" | "evaluateFormula" | "comments" => {
                    let r = if d.name == "comments" {
                        app.session.active().and_then(|doc| doc.wb.active().map(|s| json!(s.comments.iter().map(|(c, m)| json!({"cell": c.a1(), "author": m.author, "text": m.text})).collect::<Vec<_>>())))
                    } else {
                        d.result.clone()
                    };
                    let pretty = serde_json::to_string_pretty(&r.unwrap_or(Json::Null)).unwrap_or_default();
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        crate::controls::selectable_mono(ui, &pretty);
                    });
                }
                "insertPicture" => {
                    // A private inbox dies with this dialog; late browser results
                    // cannot affect a later picture choice or another workbook.
                    let arrived = d.picture_inbox.as_ref().and_then(|inbox| {
                        inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop()
                    });
                    if let Some((name, bytes)) = arrived {
                        d.picture_inbox = None;
                        if bytes.len() > 16 * 1024 * 1024 {
                            app.message = Some((d.title.clone(), "Choose a PNG or JPEG no larger than 16 MB.".into()));
                        } else {
                            d.values.remove("path");
                            d.values.insert("alt".into(), json!(name));
                            d.values.insert("base64".into(), json!(gridcraft_engine::io::base64_encode(&bytes)));
                        }
                    }
                    if app.services.pick_picture_async.is_some() {
                        let name = d.values.get("alt").and_then(Json::as_str).unwrap_or("No picture selected");
                        ui.caption(name);
                    } else {
                        ui.caption("Picture file path (PNG or JPEG):");
                        let mut path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                        if ui.add(crate::controls::Input::new(&mut path)).accessible_name("Picture file path (PNG or JPEG):").changed() {
                            d.values.remove("base64");
                            d.values.insert("path".into(), json!(path));
                        }
                    }
                    if (app.services.pick_picture.is_some() || app.services.pick_picture_async.is_some()) && ui.action("Browse…").clicked() {
                        if let Some(start) = &app.services.pick_picture_async {
                            let inbox = crate::Inbox::default();
                            start(inbox.clone());
                            d.picture_inbox = Some(inbox);
                        } else if let Some(pick) = &app.services.pick_picture
                            && let Some(path) = pick()
                        {
                            d.values.remove("base64");
                            let alt = std::path::Path::new(&path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("");
                            d.values.insert("alt".into(), json!(alt));
                            d.values.insert("path".into(), json!(path));
                        }
                    }
                    ui.caption("Description (optional):");
                    let mut alt = d.values.get("alt").and_then(Json::as_str).unwrap_or("").to_string();
                    if ui.add(crate::controls::Input::new(&mut alt)).accessible_name("Description (optional):").changed() {
                        d.values.insert("alt".into(), json!(alt));
                    }
                    if d.values.get("placement").and_then(Json::as_str) == Some("cell") {
                        ui.caption(egui::RichText::new("Fits inside the selected cell and moves with its content.").small());
                    }
                    ok_cancel(ui, &mut confirm, &mut open);
                }
                "pickList" => {
                    let items: Vec<String> = app
                        .session
                        .active()
                        .and_then(|doc| {
                            let sh = doc.wb.active()?;
                            let a = doc.selection.active;
                            let mut seen = std::collections::BTreeSet::new();
                            let mut r = a.row;
                            while r > 0 && !sh.value(gridcraft_engine::core::CellRef::new(r - 1, a.col)).is_empty() {
                                r -= 1;
                                seen.insert(sh.value(gridcraft_engine::core::CellRef::new(r, a.col)).display());
                            }
                            Some(seen.into_iter().collect())
                        })
                        .unwrap_or_default();
                    for it in items {
                        if ui.action(&it).clicked() {
                            app.run_or_alert("cell.set", json!({"input": it}));
                            open = false;
                        }
                    }
                }
                "saveCopy" => {
                    let fmt = d.values.get("format").and_then(Json::as_str).unwrap_or("xlsx").to_string();
                    ui.caption(format!("Save a copy as .{fmt}"));
                    let mut path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                    ui.add(crate::controls::Input::new(&mut path)).accessible_name(format!("Save a copy as .{fmt}"));
                    d.values.insert("path".into(), json!(path.clone()));
                    ok_cancel(ui, &mut confirm, &mut open);
                    if confirm {
                        // A bare name has no folder: written as typed it would land in the
                        // process's working directory (`/` from the Finder, the install folder on
                        // Windows), never where the user looks. The picker chooses the folder.
                        let pick = app.services.pick_save.as_ref();
                        let target = if path.is_empty() {
                            pick.and_then(|f| f(&format!("Copy.{fmt}")))
                        } else if let Some(f) = pick.filter(|_| std::path::Path::new(&path).is_relative()) {
                            f(&if path.ends_with(&format!(".{fmt}")) { path } else { format!("{path}.{fmt}") })
                        } else {
                            Some(path)
                        };
                        if let Some(t) = target {
                            let id = match fmt.as_str() {
                                "csv" => "file.exportCsv",
                                "html" => "file.exportHtml",
                                _ => "file.saveAs",
                            };
                            app.run_or_alert(id, json!({"path": t}));
                        }
                    }
                }
                "textEncoding" => text_encoding(app, ui, &mut d, &mut confirm, &mut open),
                "saveChanges" => {
                    ui.caption(format!("Do you want to save the changes you made to {}?", d.values.get("title").and_then(Json::as_str).unwrap_or("this workbook")));
                    let lang = app.ui.language;
                    let quitting = d.values.get("quit").and_then(Json::as_bool) == Some(true);
                    ui.horizontal(|ui| {
                        for (label, answer) in
                            [("Don't Save", crate::SaveAnswer::DontSave), ("Cancel", crate::SaveAnswer::Cancel), ("Save", crate::SaveAnswer::Save)]
                        {
                            if ui.action(lang.tr(label)).clicked() && app.answer_save_changes(answer, quitting, ui.ctx()) {
                                open = false;
                            }
                        }
                    });
                }
                "saveLoss" => {
                    let lang = app.ui.language;
                    let pending = d.pending_save();
                    for loss in pending.iter().flat_map(|p| p.losses.messages()) {
                        ui.add(egui::Label::new(loss).wrap().selectable(true));
                    }
                    ui.horizontal(|ui| {
                        for (label, answer) in [
                            ("Cancel", crate::SaveLossAnswer::Cancel),
                            ("Save Anyway", crate::SaveLossAnswer::Anyway),
                            ("Save as GridCraft Workbook…", crate::SaveLossAnswer::Json),
                        ] {
                            if answer == crate::SaveLossAnswer::Json && pending.as_ref().is_some_and(|p| !p.losses.offers_native_alternative()) {
                                continue;
                            }
                            if ui.action(lang.tr(label)).clicked() && pending.clone().is_none_or(|p| app.answer_save_loss(answer, p, ui.ctx())) {
                                open = false;
                            }
                        }
                    });
                }
                "start" => {
                    ui.caption(egui::RichText::new("Start a new workbook").heading());
                    ui.horizontal_wrapped(|ui| {
                        if ui.action("Blank workbook").clicked() {
                            app.run_or_alert("file.new", json!({}));
                            open = false;
                        }
                        for (n, t) in gridcraft_engine::sample::SAMPLES {
                            if ui.action(*t).clicked() {
                                app.run_or_alert("file.new", json!({"sample": n}));
                                open = false;
                            }
                        }
                    });
                    ui.rule();
                    ui.caption(egui::RichText::new("Recent").strong());
                    for path in app.ui.recent.clone() {
                        if ui.link_action(&path).clicked() {
                            app.open_path(&path);
                            open = false;
                        }
                    }
                    if ui.action("Open…").clicked() {
                        app.open_dialog("open", json!({}));
                        open = false;
                    }
                }
                _ => form(app, ui, &mut d, &mut confirm, &mut open),
            }
                    });
                    tracked_stops = tracked;
                });
                let end = ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(layer).count());
                body_widgets = start..end;
                body_stops = inner_stops;
            })
        })
    });
    let tab_stops = DialogTabStops {
        first: tracked_stops.resolve_first(body_stops.first),
        focused: body_stops.focused,
        last: tracked_stops.last,
        close: outer_stops.first.filter(|&first| Some(first) != body_stops.first),
        body_widgets,
        modal: false,
    };
    focus_dialog_on_tab(ctx, window_id, tab_stops, collapsed.is_none() && app.message.is_none());
    window_shown(app, ctx, &mut d, collapsed.is_some(), shown.map(|r| r.response.rect));
    // Hyperlinks inside dialogs (About ▸ Contributors) open through the host's `open_url`, since
    // the native shell has no browser integration of its own.
    if let Some(open_url) = &app.services.open_url {
        let urls: Vec<String> = ctx.output_mut(|o| {
            let mut urls = vec![];
            o.commands.retain(|c| match c {
                egui::OutputCommand::OpenUrl(u) => {
                    urls.push(u.url.clone());
                    false
                }
                _ => true,
            });
            urls
        });
        for u in urls {
            open_url(&u);
        }
    }
    if crate::framework::escape_pressed(ctx) || !win_open {
        // In Solver Options, Escape (or closing the window) cancels the options only.
        if in_solver_options(&d) {
            cancel_solver_options(&mut d);
        } else {
            open = false;
            super::function_arguments::closed(app, &d);
        }
    }
    if confirm && d.name == "insertPicture" && d.view_target != app.view_key() {
        app.message = Some((d.title.clone(), "Return to the original worksheet to insert this picture, or cancel and choose another cell.".into()));
        confirm = false;
    }
    if confirm && d.name == "openLink" {
        confirm = false;
        if confirm_open_link(app, &d) {
            open = false;
        }
    }
    if confirm && d.command.is_some() && home_sheet_deleted(app, &mut d) {
        // References without a sheet name would land on whichever sheet is shown now.
        app.message = Some((d.title.clone(), SHEET_DELETED.into()));
        confirm = false;
    }
    if confirm && let Err(e) = end_pick(app, &mut d) {
        // References without a sheet name mean the sheet the dialog was opened on: when it can't
        // be shown again (a text-box draft on the picked sheet could not be saved), the command
        // would read them against the wrong sheet, so it doesn't run and the dialog stays.
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
        confirm = false;
    }
    if confirm && let Some(cmd) = d.command {
        let params = build_params(&d);
        match d.validate_page_setup_target(app).and_then(|()| app.run(cmd, params)) {
            Ok(r) => {
                open = false;
                if d.name == "solver" {
                    app.open_dialog("solverResults", r);
                } else if d.name == "openPassword" {
                    let path = d.values.get("path").and_then(Json::as_str).map(str::to_string);
                    app.after_open(path.as_deref(), &r);
                }
            }
            Err(e) => command_error(app, &mut d, e),
        }
    } else if confirm {
        open = false;
    }
    if !open
        && !confirm
        && let Err(e) = end_pick(app, &mut d)
    {
        // Cancelled or closed: back to the sheet and selection from before picking. A confirmed
        // OK went back before its command ran, and stays where the command left things (Data
        // Analysis shows the report sheet it added). When the dialog's sheet can't be shown
        // again (a text-box draft on the picked sheet could not be saved), Cancel still closes
        // the dialog, since there is no command left to protect: the reason is shown, and the
        // draft and the selection stay where they are for the person to deal with. A script's
        // `ui.dialog.cancel` gets the error instead and keeps the dialog, so it can act on it.
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
    if !open {
        clear_dialog_tab_state(ctx, window_id);
    }
    if app.ui_window() != home {
        // A command run from the dialog switched windows: whatever it opened shows in the new
        // window, and this dialog (or the one it returns to) stays in its own.
        let keep = if open { Some(d) } else { d.back.take().map(|b| *b) };
        if let Some(keep) = keep {
            app.return_dialog(home, keep);
        }
        return;
    }
    if let Some(child) = app.dialog.as_mut() {
        // The body opened another dialog (Name Manager › New…). It takes over; this one waits
        // behind it and comes back when it closes, as Excel returns to the Name Manager. Go To
        // hands over to Go To Special for good, as in Excel.
        if open && d.name != "goTo" {
            child.back = Some(Box::new(d));
        } else if child.back.is_none() {
            child.back = d.back.take();
        }
        return;
    }
    if open {
        app.dialog = Some(d);
    } else if let Some(back) = d.back.take() {
        app.dialog = Some(*back);
    }
}

/// Save in Another Encoding?: a text file's encoding can't hold some characters (`file.save` /
/// `file.exportCsv` wrote nothing). Pick another, UTF-8 suggested, and save again.
fn text_encoding(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    use gridcraft_engine::model::TextEncoding;
    let get = |k: &str| d.values.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let (suggested, command) = (get("suggested"), get("command"));
    // What each encoding would lose, this file's and any other: picking another ANSI encoding can
    // lose characters this one holds.
    let list = |chars: &str| gridcraft_engine::io::char_list(&chars.chars().collect::<Vec<_>>());
    let lost = |e: TextEncoding| d.values.get("losses").and_then(|l| l.get(e.id())).and_then(Json::as_str).filter(|l| !l.is_empty()).map(list);
    ui.label(format!("This file is in {}, which can't hold {}.", get("encodingName"), list(&get("unencodable"))));
    ui.label("Which encoding should it be saved in?");
    ui.add_space(4.0);
    let mut choice = d.values.get("choice").and_then(Json::as_str).map_or_else(|| suggested.clone(), str::to_string);
    let labels = TextEncoding::ALL.map(|e| match lost(e) {
        Some(lost) => format!("{}: {lost} become ?", e.name()),
        None if e.id() == suggested => format!("{} (suggested: holds every character)", e.name()),
        None => e.name().to_string(),
    });
    let mut entries = labels.iter();
    ui.options("Encoding", &mut choice, TextEncoding::ALL.map(|e| (e.id().to_string(), entries.next().map_or("", String::as_str))));
    d.values.insert("choice".into(), json!(choice));
    ok_cancel(ui, confirm, open);
    if *confirm {
        let mut params = d.values.get("params").cloned().unwrap_or_else(|| json!({}));
        if let Some(o) = params.as_object_mut() {
            o.insert("encoding".into(), json!(choice));
        }
        match command.as_str() {
            "file.exportCsv" => app.run_or_alert("file.exportCsv", params),
            _ => app.run_or_alert("file.save", params),
        }
    }
}

/// OK in Open Hyperlink; returns whether the prompt closes. A pass that carries control-channel
/// input (`ui.key`, `ui.click`, `ui.drag`) can't say yes for the user (#2181): the link stays
/// unopened and the prompt open, with a message. Real input in that same pass is refused too, so
/// the user just presses OK again.
pub(super) fn confirm_open_link(app: &mut SheetApp, d: &Dialog) -> bool {
    if app.synthetic_pending {
        app.message = Some((d.title.clone(), SYNTHETIC_LINK_CONFIRM.into()));
        return false;
    }
    if let Err(e) = open_confirmed_link(app, d) {
        app.message = Some((d.title.clone(), crate::clean_error(&e)));
    }
    true
}

/// Why Open Hyperlink ignored an OK that arrived with synthetic control-channel input.
pub(super) const SYNTHETIC_LINK_CONFIRM: &str = "Synthetic input from the control channel can't open a link: press OK yourself to open it.";

/// The user pressed OK in Open Hyperlink: opens the address the prompt showed (`d.link`), never
/// one a caller edited into its values afterwards.
pub(super) fn open_confirmed_link(app: &mut SheetApp, d: &Dialog) -> Result<(), String> {
    let url = d.link.as_deref().unwrap_or_default();
    let r = app.session.open_confirmed_link(url).map(|_| ()).map_err(|e| e.to_string());
    app.after_engine();
    r
}

/// Draws the standard OK and Cancel button row, consuming unmodified Enter on confirmation (#2189).
pub(super) fn ok_cancel(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool) {
    ok_cancel_enabled(ui, confirm, open, true);
}

/// Like [`ok_cancel`], but OK (and Enter) do nothing while `enabled` is false.
pub(super) fn ok_cancel_enabled(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool, enabled: bool) {
    ok_cancel_row(ui, confirm, open, enabled, false);
}

/// Lets the focused Cancel button see Enter before the dialog's default confirmation.
pub(super) fn ok_cancel_with_button_priority(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool) {
    ok_cancel_row(ui, confirm, open, true, true);
}

fn ok_cancel_row(ui: &mut egui::Ui, confirm: &mut bool, open: &mut bool, enabled: bool, button_priority: bool) {
    ui.add_space(8.0);
    // A row as tall as the buttons: a right-to-left layout straight in the window takes all the
    // height it is offered, which stretched every form dialog to the screen's height.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let lang = crate::i18n::current(ui.ctx());
            let ok = ui.add_enabled(enabled, crate::controls::Action::primary(format!("   {}   ", lang.tr("OK"))));
            // Consume Enter so a newly opened error message cannot dismiss itself (#2189).
            let consume_enter = |ui: &mut egui::Ui| {
                enabled && !crate::controls::any_popup_open(ui.ctx()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter))
            };
            let early_enter = !button_priority && consume_enter(ui);
            let cancel = ui.action(format!(" {} ", lang.tr("Cancel"))).clicked();
            let enter = early_enter || (button_priority && consume_enter(ui));
            if enabled && (ok.clicked() || enter) && !(button_priority && cancel) {
                *confirm = true;
            }
            if cancel {
                *open = false;
            }
        });
    });
}

fn form(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    form_fields(app, ui, d);
    if d.name == "goToSpecial" && matches!(d.values.get("kind").and_then(Json::as_str), Some("constants" | "formulas")) {
        ui.rule();
        let lang = crate::i18n::current(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            for (value_type, label) in GO_TO_SPECIAL_VALUE_TYPES {
                let mut checked = go_to_special_includes(d, value_type);
                if ui.check(&mut checked, lang.tr(label)).changed() {
                    d.set_value(value_type, json!(checked));
                }
            }
        });
    }
    ok_cancel(ui, confirm, open);
}

fn show_create_from_selection(app: &mut SheetApp, ctx: &egui::Context, mut d: Dialog) {
    let home = app.ui_window();
    let mut open = true;
    let mut confirm = false;
    let modal_id = egui::Id::unique("gridcraft.create_from_selection");
    let ((_, tracked_stops), stops) = craft_ui::runtime::focus::stops_in(ctx, || {
        crate::controls::with_dialog_scope(ctx, || {
            crate::controls::with_dialog_stops(ctx, || {
                egui::Modal::new(modal_id).show(ctx, |ui| {
                    ui.set_width(250.0);
                    ui.caption(egui::RichText::new(app.ui.language.tr(&d.title)).heading());
                    form_fields(app, ui, &mut d);
                    ok_cancel_enabled(ui, &mut confirm, &mut open, d.has_name_selection_edge());
                })
            })
        })
    });
    focus_dialog_on_tab(
        ctx,
        modal_id,
        DialogTabStops {
            first: tracked_stops.resolve_first(stops.first),
            focused: stops.focused,
            last: tracked_stops.last,
            close: None,
            body_widgets: 0..0,
            modal: true,
        },
        app.message.is_none(),
    );
    if !open || crate::framework::escape_pressed(ctx) {
        clear_dialog_tab_state(ctx, modal_id);
        return;
    }
    if confirm {
        let result = d.validate_name_selection(app).and_then(|()| app.run("formulas.createFromSelection", build_params(&d)));
        match result {
            Ok(_) => {
                clear_dialog_tab_state(ctx, modal_id);
                return;
            }
            Err(error) => command_error(app, &mut d, error),
        }
    }
    app.return_dialog(home, d);
}

/// Returns the key of the first text, number, or reference field in a form dialog.
pub(super) fn first_focus_key(d: &Dialog) -> Option<&'static str> {
    d.fields.iter().find_map(|f| match f {
        Field::Text { key, .. } | Field::Number { key, .. } | Field::Ref { key, .. } => Some(*key),
        Field::Password { .. } | Field::Choice { .. } | Field::Check { .. } | Field::Note(_) => None,
    })
}

/// Gives keyboard focus to the first text, number, or reference field the first time a form is drawn. A
/// focused number field is in typing mode with its value selected, so Alt+H, O, W then 12 and
/// Enter sets the width, as in Excel.
/// Keeps asking until the field really has focus: a new window's first frame is an invisible
/// sizing pass where a focus request is ignored.
pub(super) fn take_first_focus(d: &mut Dialog, r: &egui::Response) {
    if !d.focus_first_field {
        return;
    }
    if !r.has_focus() {
        r.request_focus();
        return;
    }
    // Focus has landed, and the field is now a text box: select its whole value so typing
    // replaces it (the field's own select-on-focus fired before it was a text box).
    let mut state = egui::text_edit::TextEditState::load(&r.ctx, r.id).unwrap_or_default();
    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(usize::MAX / 2));
    state.cursor.set_char_range(Some(all));
    state.store(&r.ctx, r.id);
    d.focus_first_field = false;
}

/// Keeps a picking formula box's caret, and gives it the keyboard back after a grid click put a
/// reference in it (the click took the focus), its caret after the reference.
pub(super) fn track_pick(pick: &mut RefPick, r: &egui::Response, typed: bool) {
    if typed {
        pick.point = None;
    }
    if pick.refocus {
        let mut state = egui::text_edit::TextEditState::load(&r.ctx, r.id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pick.caret))));
        state.store(&r.ctx, r.id);
        r.request_focus();
        pick.refocus = false;
    } else if r.has_focus()
        && let Some(range) = egui::text_edit::TextEditState::load(&r.ctx, r.id).and_then(|state| state.cursor.char_range())
    {
        pick.caret = range.primary.index.into();
    }
}

/// Draws a dialog's `fields`, editing its values.
pub(super) fn form_fields(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog) {
    // Field labels, choices and notes are English source strings, translated as they are drawn.
    let lang = crate::i18n::current(ui.ctx());
    egui::Grid::new("form").num_columns(1).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
        for f in d.fields.clone() {
            match f {
                Field::Text { key, label } => {
                    ui.vertical(|ui| {
                        let label = ui.caption(lang.tr(label));
                        let mut s = d
                            .values
                            .get(key)
                            .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }))
                            .unwrap_or_default();
                        let multiline = key == "text";
                        let r = if multiline {
                            ui.add(egui::TextEdit::multiline(&mut s).desired_rows(4).desired_width(320.0)).labelled_by(label.id)
                        } else {
                            ui.add(egui::TextEdit::singleline(&mut s).desired_width(320.0)).labelled_by(label.id)
                        };
                        if first_focus_key(d) == Some(key) {
                            take_first_focus(d, &r);
                        }
                        if r.changed() {
                            d.set_value(key, json!(s));
                        }
                        if let Some(pick) = d.pick.as_mut().filter(|pick| pick.key == key) {
                            track_pick(pick, &r, r.changed());
                        }
                    });
                }
                Field::Ref { key, label } => {
                    ui.vertical(|ui| {
                        let l = ui.caption(lang.tr(label));
                        ref_edit(app, ui, d, key, RefLabel::By(l.id), 320.0);
                    });
                }
                Field::Password { key, label } => {
                    // Masked as typed (Excel shows dots); "Show password" reveals it on purpose.
                    ui.vertical(|ui| {
                        let label = ui.caption(lang.tr(label));
                        let mut s = d.values.get(key).and_then(Json::as_str).unwrap_or_default().to_string();
                        if ui.add(egui::TextEdit::singleline(&mut s).password(!d.show_password).desired_width(320.0)).labelled_by(label.id).changed()
                        {
                            d.values.insert(key.into(), json!(s));
                        }
                        ui.check(&mut d.show_password, lang.tr("Show password"));
                    });
                }
                Field::Number { key, label } => {
                    ui.horizontal(|ui| {
                        let label = ui.caption(lang.tr(label));
                        let mut n = d.values.get(key).and_then(Json::as_f64).unwrap_or(0.0);
                        // Typed values count straight away: otherwise Enter or OK in the same frame
                        // confirms the old value, because a number field only commits when it loses focus.
                        let r = ui.add(egui::DragValue::new(&mut n).speed(0.5).update_while_editing(true)).labelled_by(label.id);
                        if first_focus_key(d) == Some(key) {
                            take_first_focus(d, &r);
                        }
                        if r.changed() {
                            d.values.insert(key.into(), json!(n));
                        }
                    });
                }
                Field::Choice { key, label, options } => {
                    ui.vertical(|ui| {
                        let field_label = ui.caption(egui::RichText::new(lang.tr(label)).strong());
                        let cur = d.values.get(key).and_then(Json::as_str).unwrap_or("").to_string();
                        if d.name == "dataValidation" {
                            let selected = options.iter().find(|(val, _)| *val == cur).map(|(_, text)| lang.tr(text)).unwrap_or("");
                            crate::controls::Picker::new(("dataValidation", key))
                                .selected_text(selected)
                                .width(300.0)
                                .show_ui(ui, |ui| {
                                    for (val, text) in options {
                                        if ui.choice(cur == val, lang.tr(text)).clicked() {
                                            d.set_value(key, json!(val));
                                        }
                                    }
                                })
                                .response
                                .labelled_by(field_label.id);
                        } else {
                            let mut selected = cur.clone();
                            let radios = |ui: &mut egui::Ui, selected: &mut String| {
                                // Radio group: one Tab stop, arrows move between options, Space
                                // selects the focused choice, and Enter confirms the dialog.
                                crate::controls::radio_group(ui, lang.tr(label), selected, |ui| {
                                    for (val, text) in &options {
                                        crate::controls::radio(ui, (*val).to_owned(), lang.tr(text));
                                    }
                                });
                            };
                            if key == "pageOrder" {
                                // Page Setup pictures the order beside its choices.
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| radios(ui, &mut selected));
                                    ui.add_space(24.0);
                                    page_order_preview(ui, PageOrder::parse(&selected).unwrap_or_default());
                                });
                            } else {
                                radios(ui, &mut selected);
                            }
                            if selected != cur {
                                d.set_value(key, json!(selected));
                            }
                        }
                    });
                }
                Field::Check { key, label } => {
                    let mut b = d.values.get(key).and_then(Json::as_bool).unwrap_or(false);
                    if ui.check(&mut b, lang.tr(label)).changed() {
                        d.values.insert(key.into(), json!(b));
                    }
                }
                Field::Note(t) => {
                    // A note can carry user data (a URL, a file or sheet name); `tr` reads a `|` as a
                    // context separator, so such a note is shown as it is.
                    let text = if t.contains('|') { t.as_str() } else { lang.tr(&t) };
                    ui.add(egui::Label::new(egui::RichText::new(text).small()).selectable(true));
                }
            }
            ui.end_row();
        }
    });
}

/// Page Setup's picture of a page order: four pages, two tall and two wide, numbered in the
/// order they print, with a line through them from the first to the last.
fn page_order_preview(ui: &mut egui::Ui, order: PageOrder) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let (page, gap) = (vec2(22.0, 28.0), 8.0);
    let (rect, _) = ui.allocate_exact_size(vec2(page.x * 2.0 + gap, page.y * 2.0 + gap), egui::Sense::hover());
    let p = ui.painter();
    let mut path = [egui::Pos2::ZERO; 4];
    for (row, col) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let r = egui::Rect::from_min_size(rect.min + vec2(col as f32 * (page.x + gap), row as f32 * (page.y + gap)), page);
        p.rect_filled(r, 1.0, t.paper);
        p.rect_stroke(r, 1.0, egui::Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
        let n = order.index(row, col, 2, 2);
        p.text(r.left_top() + vec2(4.0, 2.0), egui::Align2::LEFT_TOP, (n + 1).to_string(), crate::theme::ui_font(9.0), t.text);
        if let Some(at) = path.get_mut(n) {
            *at = r.center() + vec2(2.0, 3.0);
        }
    }
    let stroke = egui::Stroke::new(1.5, t.accent);
    p.add(egui::Shape::line(path.to_vec(), stroke));
    // An arrowhead on the last page.
    let (from, to) = (path[2], path[3]);
    let d = (to - from).normalized();
    let n = vec2(-d.y, d.x);
    p.add(egui::Shape::convex_polygon(vec![to, to - d * 6.0 + n * 3.5, to - d * 6.0 - n * 3.5], t.accent, egui::Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_copy_button_shows_the_catalog_tooltip() {
        use crate::i18n::{Language, set_test_catalog};
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable as _;

        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        session.execute("cell.set", json!({"cell": "A1", "input": "123"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        app.ui.language = Language::Fr;
        let copy = app.ui.language.tr("Copy");
        assert_ne!(copy, "Copy");
        let d = Dialog::custom("journal", "Action Journal", json!({}));
        let mut h = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(|ui, (app, d): &mut (SheetApp, Dialog)| journal_dialog(app, ui, d), (app, d));
        h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
        h.run_steps(3);
        let pos = h.get_all_by_role_and_label(Role::Button, copy).next().expect("journal Copy button").rect().center();
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.run_steps(6);
        let tip = h.get_by_role(Role::Tooltip).get_by_role(Role::Label).value();
        assert_eq!(tip.as_deref(), Some(Language::Fr.tr("Copy full entry")));

        // Use the catalog's short French text for the missing entry in this test only.
        set_test_catalog(&[("Copy full entry", copy)]);
        h.run_steps(2);
        let tip = h.get_by_role(Role::Tooltip).get_by_role(Role::Label).value();
        set_test_catalog(&[]);
        assert_eq!(tip.as_deref(), Some(copy));
    }
}
