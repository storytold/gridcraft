//! What plugins add to the app: ribbon groups (on a built-in tab or a tab of their own) and
//! right-click menu items, declared in their manifest's `ui` section. Each runs one of the
//! plugin's commands through `plugins.run`.
//!
//! Protocol 1.2: when a button, menu item or plugin dialog ran the command, its result's `open`
//! opens the file as File › Open does and its `dialog` is drawn here ([`dialog_window`]), whose
//! OK and buttons run the next plugin command the same way (so dialogs chain). What plugins
//! answer to document events shows in the status bar or the info bar ([`poll_events`]).

use egui::Ui;
use gridcraft_engine::plugin::{self, ButtonSize, MenuKind};
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::icons::Icon;
use crate::widgets::{big_button, small_button};

/// One button or menu item.
pub struct Item {
    pub plugin: String,
    pub command: String,
    pub label: String,
    pub tooltip: String,
    pub icon: Icon,
    pub small: bool,
    pub params: Json,
}

/// The tabs plugins add (names not among the built-in tabs), in load order.
pub fn extra_tabs() -> Vec<String> {
    let mut tabs: Vec<String> = Vec::new();
    for p in plugin::list().into_iter().filter(|p| p.active()) {
        for g in &p.manifest.ui.ribbon {
            let built_in = plugin::RIBBON_TABS.contains(&g.tab.as_str()) || (g.tab == "Developer" && crate::developer_ui::visible());
            if !built_in && !tabs.contains(&g.tab) {
                tabs.push(g.tab.clone());
            }
        }
    }
    tabs
}

/// The plugin groups on `tab`: (group name, buttons).
pub fn groups(tab: &str) -> Vec<(String, Vec<Item>)> {
    let mut out = Vec::new();
    for p in plugin::list().into_iter().filter(|p| p.active()) {
        let m = &p.manifest;
        for g in m.ui.ribbon.iter().filter(|g| g.tab.eq_ignore_ascii_case(tab)) {
            let buttons = g
                .buttons
                .iter()
                .map(|b| {
                    let decl = m.command(&b.command);
                    Item {
                        plugin: m.id.clone(),
                        command: b.command.clone(),
                        label: b.label.clone().or_else(|| decl.map(|c| c.label.clone())).unwrap_or_else(|| b.command.clone()),
                        tooltip: b.tooltip.clone().or_else(|| decl.map(|c| c.description.clone())).unwrap_or_default(),
                        icon: b.icon.as_deref().and_then(icon_named).unwrap_or(Icon::Script),
                        small: b.size == ButtonSize::Small,
                        params: b.params.clone(),
                    }
                })
                .collect();
            out.push((g.group.clone(), buttons));
        }
    }
    out
}

/// The plugin items for a right-click menu.
pub fn menu_items(kind: MenuKind) -> Vec<Item> {
    let mut out = Vec::new();
    for p in plugin::list().into_iter().filter(|p| p.active()) {
        let m = &p.manifest;
        for item in m.ui.menus.iter().filter(|i| i.menu == kind) {
            let decl = m.command(&item.command);
            out.push(Item {
                plugin: m.id.clone(),
                command: item.command.clone(),
                label: item.label.clone().or_else(|| decl.map(|c| c.label.clone())).unwrap_or_else(|| item.command.clone()),
                tooltip: decl.map(|c| c.description.clone()).unwrap_or_default(),
                icon: Icon::Script,
                small: true,
                params: item.params.clone(),
            });
        }
    }
    out
}

/// Runs an item's command; `extra` fields (e.g. the right-clicked sheet) are added to its params.
pub fn run(app: &mut SheetApp, item: &Item, extra: Json) {
    let mut params = if item.params.is_object() { item.params.clone() } else { json!({}) };
    if let (Some(p), Json::Object(e)) = (params.as_object_mut(), extra) {
        for (k, v) in e {
            // The clicked sheet is UI context, so it wins over a manifest's static `sheet`.
            if k == "sheet" {
                p.insert(k, v);
            } else {
                p.entry(k).or_insert(v);
            }
        }
    }
    run_command(app, json!({"plugin": item.plugin, "command": item.command, "params": params}));
}

/// `plugins.run` from the interface (a button, a menu item, a plugin dialog): runs the command in
/// the engine, shows its error, and performs what its result asks for after the step: opens
/// `open`, joins `collab.join` and shows `dialog`. A programmatic caller of `Session::run` gets
/// the result (with `open` and `dialog` in it) instead.
pub fn run_command(app: &mut SheetApp, params: Json) {
    let plugin = params.get("plugin").and_then(Json::as_str).unwrap_or("").to_string();
    match app.session.run("plugins.run", params) {
        Ok(r) => {
            // The engine's own requests (a message, say) are picked up first, so a message that
            // comes with a dialog can move to the status bar.
            app.after_engine();
            follow(app, &plugin, &r);
        }
        Err(e) => app.alert(e),
    }
}

/// Performs a plugin command's `open`, `collab.join` and `dialog` (already validated by the engine).
pub fn follow(app: &mut SheetApp, plugin: &str, r: &Json) {
    if let Some(o) = r.get("open").and_then(|o| plugin::dialog::OpenRequest::parse(o).ok()) {
        if let Some(label) = &o.label {
            app.pending_doc_label = Some((o.path.clone(), label.clone()));
        }
        if !app.open_path(&o.path) {
            // A pending password dialog for this workbook keeps the rest of the response (without
            // `open`, so the replay does not open it again); `after_open` replays it for the same
            // path. A permanent failure drops only a pending entry for this same path.
            let waiting = app
                .dialog
                .as_ref()
                .is_some_and(|d| d.name() == "openPassword" && d.values.get("path").and_then(Json::as_str) == Some(o.path.as_str()));
            if waiting {
                let mut rest = r.clone();
                if let Some(obj) = rest.as_object_mut() {
                    obj.remove("open");
                }
                app.pending_plugin_follow = Some((plugin.to_string(), o.path.clone(), rest));
            } else {
                if app.pending_plugin_follow.as_ref().is_some_and(|(_, want, _)| *want == o.path) {
                    app.pending_plugin_follow = None;
                }
                if app.pending_doc_label.as_ref().is_some_and(|(want, _)| *want == o.path) {
                    app.pending_doc_label = None;
                }
            }
            return;
        }
        // The label shows where the app shows the document's location (the status bar). GridCraft
        // has no read-only mode: `readOnly` is ignored.
        if let Some(d) = app.session.active().filter(|d| d.path.as_deref() == Some(o.path.as_str())) {
            let uid = d.uid;
            match o.label {
                Some(l) => {
                    app.doc_labels.insert(uid, l);
                }
                None => {
                    app.doc_labels.remove(&uid);
                }
            }
        }
    }
    follow_after_open(app, plugin, r);
}

/// Performs the actions of a plugin command's response that follow its `open` (already validated
/// by the engine and already handled): `collab.join` and `dialog`.
pub fn follow_after_open(app: &mut SheetApp, plugin: &str, r: &Json) {
    // Protocol 2: the room the transport's command set up (its Share or Join). The invitation
    // it returned (`result.link`) is kept for the title bar's Share › Copy invitation.
    if let Some(join) = r.get("collab").and_then(|c| c.get("join")).filter(|j| j.is_object()) {
        let mut join = join.clone();
        if join.get("plugin").and_then(Json::as_str).is_none() {
            join["plugin"] = json!(plugin);
        }
        // The room is created under the effective transport, which may be a delegated one.
        let transport = join.get("plugin").and_then(Json::as_str).unwrap_or(plugin).to_string();
        match app.run("collab.join", join) {
            Ok(out) => {
                let link = r.get("result").and_then(|x| x.get("link")).and_then(Json::as_str);
                if let (Some(room), Some(link)) = (out.get("room").and_then(Json::as_str), link) {
                    app.collab_invites.insert((transport, room.to_string()), link.to_string());
                }
            }
            Err(e) => app.alert(e),
        }
    }
    if let Some(d) = r.get("dialog") {
        // A message that comes with a dialog goes to the status bar, so two modals don't stack.
        if let Some(m) = r.get("message").and_then(Json::as_str)
            && app.message.as_ref().is_some_and(|(_, shown)| shown == m)
        {
            app.message = None;
            app.status_message = Some((m.to_string(), crate::monotonic_ms()));
        }
        match plugin::dialog::Dialog::parse(d) {
            Ok(dialog) => app.plugin_dialog = Some(DialogState::new(plugin, dialog, app.session.active().map(|d| d.uid))),
            Err(e) => app.alert(e),
        }
    }
}

// ---------------------------------------------------------------- dialogs (protocol 1.2)

/// A form field being edited.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    /// Text, secret and number fields (a number is parsed on OK).
    Text(String),
    Check(bool),
    /// A choice field's option id.
    Choice(String),
}

/// A plugin's dialog on screen.
pub struct DialogState {
    pub plugin: String,
    pub dialog: plugin::dialog::Dialog,
    /// The workbook whose command opened the dialog.
    pub doc: Option<u64>,
    /// The list's filter text.
    pub filter: String,
    /// The selected items (indices into the list), in the order they were picked.
    pub selected: Vec<usize>,
    pub values: Vec<FieldValue>,
}

impl DialogState {
    pub fn new(plugin: &str, dialog: plugin::dialog::Dialog, doc: Option<u64>) -> DialogState {
        let values = match &dialog.content {
            plugin::dialog::Content::Form { fields } => fields
                .iter()
                .map(|f| match f.kind {
                    plugin::dialog::FieldKind::Checkbox => FieldValue::Check(f.value.as_bool().unwrap_or(false)),
                    plugin::dialog::FieldKind::Choice => FieldValue::Choice(f.value.as_str().unwrap_or("").to_string()),
                    plugin::dialog::FieldKind::Number => FieldValue::Text(match &f.value {
                        Json::Number(n) => n.to_string(),
                        _ => String::new(),
                    }),
                    _ => FieldValue::Text(f.value.as_str().unwrap_or("").to_string()),
                })
                .collect(),
            _ => Vec::new(),
        };
        DialogState { plugin: plugin.to_string(), dialog, doc, filter: String::new(), selected: Vec::new(), values }
    }

    /// The selected items' ids.
    pub fn selection(&self) -> Vec<String> {
        match &self.dialog.content {
            plugin::dialog::Content::List { items, .. } => self.selected.iter().filter_map(|i| items.get(*i)).map(|it| it.id.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// The form's values by field id: text, a number (null when it isn't one), true/false, an
    /// option id.
    pub fn fields(&self) -> serde_json::Map<String, Json> {
        let mut out = serde_json::Map::new();
        if let plugin::dialog::Content::Form { fields } = &self.dialog.content {
            for (f, v) in fields.iter().zip(&self.values) {
                let value = match (f.kind, v) {
                    (plugin::dialog::FieldKind::Number, FieldValue::Text(t)) => {
                        let clean = t.trim().replace(',', ".");
                        let unchanged = match &f.value {
                            Json::String(s) => s == &clean,
                            Json::Number(_) => match (f.value.as_i64(), clean.parse::<i64>().ok()) {
                                (Some(a), Some(b)) => a == b,
                                _ => match (f.value.as_u64(), clean.parse::<u64>().ok()) {
                                    (Some(a), Some(b)) => a == b,
                                    _ => false,
                                },
                            },
                            _ => false,
                        };
                        if unchanged {
                            f.value.clone()
                        } else if let Ok(n) = clean.parse::<i64>() {
                            json!(n)
                        } else if let Ok(n) = clean.parse::<u64>() {
                            json!(n)
                        } else {
                            clean.parse::<f64>().ok().filter(|x| x.is_finite()).map_or(Json::Null, |x| json!(x))
                        }
                    }
                    (_, FieldValue::Text(t)) => json!(t),
                    (_, FieldValue::Check(b)) => json!(b),
                    (_, FieldValue::Choice(c)) => json!(c),
                };
                out.insert(f.id.clone(), value);
            }
        }
        out
    }

    /// The `plugins.run` params OK runs (None for a message dialog without a command).
    pub fn ok_run(&self) -> Option<Json> {
        let command = self.dialog.command.as_ref()?;
        let params = self.dialog.ok_params(&self.selection(), &self.fields());
        Some(json!({"plugin": self.plugin, "command": command, "params": params}))
    }

    /// The `plugins.run` params extra button `i` runs.
    pub fn button_run(&self, i: usize) -> Option<Json> {
        let (command, params) = self.dialog.button_params(i, &self.selection(), &self.fields())?;
        Some(json!({"plugin": self.plugin, "command": command, "params": params}))
    }

    /// Whether OK can run: a list needs a selected item.
    pub fn can_ok(&self) -> bool {
        match &self.dialog.content {
            plugin::dialog::Content::List { .. } => !self.selected.is_empty(),
            _ => true,
        }
    }

    /// The list items the filter lets through (indices), all of them when there's no filter box.
    pub fn visible(&self) -> Vec<usize> {
        let plugin::dialog::Content::List { items, .. } = &self.dialog.content else { return Vec::new() };
        let needle = self.filter.trim().to_lowercase();
        if items.len() <= plugin::dialog::FILTER_AFTER || needle.is_empty() {
            return (0..items.len()).collect();
        }
        items.iter().enumerate().filter(|(_, it)| it.label.to_lowercase().contains(&needle)).map(|(i, _)| i).collect()
    }
}

enum DialogAction {
    Keep,
    Close,
    Run(Json),
}

/// Draws the plugin's dialog, if one is up: a modal the app draws itself, with the theme's
/// colours. OK, a double-clicked item or a button runs the next plugin command; Cancel and Escape
/// close it.
pub fn dialog_window(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut st) = app.plugin_dialog.take() else { return };
    if let Some(uid) = st.doc {
        if app.session.documents().iter().all(|d| d.uid != uid) {
            // Its workbook was closed since the dialog opened.
            return;
        }
        if app.session.active().is_none_or(|d| d.uid != uid) {
            // Another window's pass: the dialog belongs to the window showing its workbook.
            app.plugin_dialog = Some(st);
            return;
        }
    }
    let lang = app.ui.language;
    let t = crate::theme::Tokens::get(ctx);
    let mut action = DialogAction::Keep;
    // A form with a multi-line field (code, say) gets room for its lines.
    let wide = matches!(&st.dialog.content, plugin::dialog::Content::Form { fields } if fields.iter().any(|f| f.multiline));
    egui::Modal::new(egui::Id::unique("plugin_dialog")).show(ctx, |ui| {
        ui.set_width(if wide { 640.0 } else { 460.0 });
        if !st.dialog.title.is_empty() {
            ui.label(egui::RichText::new(&st.dialog.title).strong().size(15.0).color(t.text));
            ui.add_space(4.0);
        }
        if !st.dialog.prompt.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&st.dialog.prompt).color(t.text)).wrap());
            ui.add_space(6.0);
        }
        let popup_before = egui::Popup::is_any_open(ctx);
        let (list, form) = match &st.dialog.content {
            plugin::dialog::Content::List { items, multi } => (Some((items.len(), *multi)), None),
            plugin::dialog::Content::Form { fields } => (None, Some(fields.clone())),
            plugin::dialog::Content::Message => (None, None),
        };
        if let Some((item_count, multi)) = list {
            let visible = st.visible();
            if item_count > plugin::dialog::FILTER_AFTER {
                ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text(lang.tr("Filter")).desired_width(f32::INFINITY));
                ui.add_space(4.0);
            }
            let row_h = 26.0;
            egui::Frame::NONE.stroke(egui::Stroke::new(1.0, t.input_border)).fill(t.input_bg).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show_rows(ui, row_h, visible.len(), |ui, range| {
                    for slot in range {
                        let Some(&i) = visible.get(slot) else { continue };
                        // Clone only the rows the viewport paints: a 10,000-row list of
                        // 4,096-byte ids would otherwise move tens of MiB per frame.
                        let it = match &st.dialog.content {
                            plugin::dialog::Content::List { items, .. } => items.get(i).cloned(),
                            _ => None,
                        };
                        let Some(it) = it else { continue };
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                        let on = st.selected.contains(&i);
                        if on {
                            ui.painter().rect_filled(rect, 2.0, t.accent_soft);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 2.0, t.hover);
                        }
                        let mut x = rect.left() + 6.0;
                        if multi {
                            let b = egui::Rect::from_center_size(egui::pos2(x + 7.0, rect.center().y), egui::vec2(12.0, 12.0));
                            ui.painter().rect_stroke(b, 2.0, egui::Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
                            if on {
                                crate::icons::paint(ui.painter(), b.shrink(1.0), Icon::Check, t.accent);
                            }
                            x += 20.0;
                        }
                        let icon = icon_named(&it.icon).unwrap_or(Icon::Paper);
                        crate::icons::paint(
                            ui.painter(),
                            egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 8.0), egui::vec2(16.0, 16.0)),
                            icon,
                            t.text_dim,
                        );
                        x += 24.0;
                        let font = crate::theme::ui_font(13.0);
                        ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, &it.label, font.clone(), t.text);
                        if !it.detail.is_empty() {
                            ui.painter().text(
                                egui::pos2(rect.right() - 8.0, rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                &it.detail,
                                crate::theme::ui_font(12.0),
                                t.text_dim,
                            );
                        }
                        let label = it.label.clone();
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &label));
                        if resp.double_clicked() && !multi {
                            st.selected = vec![i];
                            if let Some(run) = st.ok_run() {
                                action = DialogAction::Run(run);
                            }
                        } else if resp.clicked() {
                            if multi {
                                if let Some(k) = st.selected.iter().position(|s| *s == i) {
                                    st.selected.remove(k);
                                } else {
                                    st.selected.push(i);
                                }
                            } else {
                                st.selected = vec![i];
                            }
                        }
                    }
                });
            });
        } else if let Some(fields) = &form {
            egui::ScrollArea::vertical().max_height((ui.available_height() - 80.0).max(120.0)).show(ui, |ui| {
                egui::Grid::new("plugin_dialog_form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    for (i, f) in fields.iter().enumerate() {
                        let label_id = ui.label(egui::RichText::new(&f.label).color(t.text)).id;
                        match st.values.get_mut(i) {
                            Some(FieldValue::Text(text)) if f.multiline => {
                                // Protocol 2.2: several lines (Enter is a new line), monospace for code,
                                // scrolling past its height; bounded like the plugin's value.
                                let mut edit = egui::TextEdit::multiline(text)
                                    .desired_width(460.0)
                                    .desired_rows(usize::from(f.rows))
                                    .char_limit(plugin::dialog::MAX_MULTILINE_TEXT);
                                if f.code {
                                    edit = edit.code_editor();
                                }
                                let label = f.label.clone();
                                let line_h = ui.text_style_height(&if f.code { egui::TextStyle::Monospace } else { egui::TextStyle::Body });
                                egui::ScrollArea::vertical()
                                    .id_salt(("plugin_dialog_multiline", i))
                                    .max_height(line_h * f32::from(f.rows) + 12.0)
                                    .show(ui, |ui| {
                                        let _ = &label;
                                        ui.add(edit).labelled_by(label_id);
                                    });
                            }
                            Some(FieldValue::Text(text)) => {
                                let edit = egui::TextEdit::singleline(text)
                                    .desired_width(280.0)
                                    .char_limit(plugin::dialog::MAX_FIELD_TEXT)
                                    .password(f.kind == plugin::dialog::FieldKind::Secret);
                                let _ = &f.label;
                                ui.add(edit).labelled_by(label_id);
                            }
                            Some(FieldValue::Check(b)) => {
                                let label = f.label.clone();
                                let r = ui.checkbox(b, "");
                                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *b, &label));
                            }
                            Some(FieldValue::Choice(c)) => {
                                let shown = f.options.iter().find(|(id, _)| id == c).map(|(_, l)| l.clone()).unwrap_or_default();
                                let label = f.label.clone();
                                let r =
                                    egui::ComboBox::from_id_salt(("plugin_dialog_choice", i)).selected_text(shown).width(280.0).show_ui(ui, |ui| {
                                        for (id, label) in &f.options {
                                            ui.selectable_value(c, id.clone(), label);
                                        }
                                    });
                                r.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &label));
                            }
                            None => {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                });
            }); // scroll area
        }
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let has_command = st.dialog.command.is_some();
            if has_command && ui.button(lang.tr("Cancel")).clicked() {
                action = DialogAction::Close;
            }
            if ui.add_enabled(st.can_ok(), egui::Button::new(&st.dialog.ok_label)).clicked() {
                action = match st.ok_run() {
                    Some(run) => DialogAction::Run(run),
                    None => DialogAction::Close,
                };
            }
            for i in (0..st.dialog.buttons.len()).rev() {
                let label = st.dialog.buttons.get(i).map(|b| b.label.clone()).unwrap_or_default();
                if ui.button(label).clicked()
                    && let Some(run) = st.button_run(i)
                {
                    action = DialogAction::Run(run);
                }
            }
        });
        if !popup_before && !egui::Popup::is_any_open(ctx) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            action = DialogAction::Close;
        }
    });
    match action {
        DialogAction::Keep => app.plugin_dialog = Some(st),
        DialogAction::Close => {}
        DialogAction::Run(params) => run_command(app, params),
    }
}

/// Shows what plugins answered to document events: a message in the status bar, an error in the
/// info bar, a `host/message` in a message box. Keeps painting while events are on their way.
pub fn poll_events(app: &mut SheetApp, ctx: &egui::Context) {
    for o in plugin::events::take_outcomes() {
        let name = plugin::get(&o.plugin).map(|p| p.manifest.name.clone()).unwrap_or_else(|| o.plugin.clone());
        match o.kind {
            plugin::events::OutcomeKind::Message => app.status_message = Some((o.text, crate::monotonic_ms())),
            plugin::events::OutcomeKind::Error => {
                app.notice = Some(crate::Notice { text: format!("{name}: {}", o.text), kind: crate::NoticeKind::Warning, action: None });
            }
            plugin::events::OutcomeKind::HostMessage => app.message = Some((name, o.text)),
        }
    }
    if plugin::events::pending() > 0 || plugin::invalidation_pending() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    // Plugins started from now on are told the interface's language.
    let tag = match app.ui.language {
        crate::i18n::Language::PtBr => "pt-BR",
        l => l.code(),
    };
    if plugin::host_language() != tag {
        plugin::set_host_language(tag);
    }
}

/// Draws the plugin groups on `tab`, each after a separator; small buttons stack three high.
pub fn ribbon_groups(app: &mut SheetApp, ui: &mut Ui, tab: &str, separate_first: bool) {
    for (i, (_group, buttons)) in groups(tab).into_iter().enumerate() {
        if separate_first || i > 0 {
            crate::ribbon::sep(ui);
        }
        let mut k = 0;
        while let Some(b) = buttons.get(k) {
            if !b.small {
                if big_button(ui, b.icon, &b.label, &b.tooltip, false).clicked() {
                    run(app, b, json!({}));
                }
                k += 1;
                continue;
            }
            let column: Vec<&Item> = buttons.iter().skip(k).take_while(|b| b.small).take(3).collect();
            k += column.len();
            ui.vertical(|ui| {
                for b in column {
                    if small_button(ui, b.icon, &b.label, &b.tooltip, false).clicked() {
                        run(app, b, json!({}));
                    }
                }
            });
        }
    }
}

/// The icon a manifest names (`"icon": "chart"`); case and `-`/`_` don't matter.
pub fn icon_named(name: &str) -> Option<Icon> {
    let key: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    Some(match key.as_str() {
        "script" | "plugin" => Icon::Script,
        "paste" => Icon::Paste,
        "copy" => Icon::Copy,
        "cut" => Icon::Cut,
        "insert" => Icon::Insert,
        "delete" => Icon::Delete,
        "format" => Icon::Format,
        "sum" => Icon::Sum,
        "function" => Icon::Function,
        "fx" => Icon::Fx,
        "calc" | "calculate" | "refresh" => Icon::Calc,
        "table" => Icon::Table,
        "pivottable" => Icon::PivotTable,
        "chart" => Icon::Chart,
        "chartbar" => Icon::ChartBar,
        "chartline" => Icon::ChartLine,
        "chartpie" => Icon::ChartPie,
        "chartscatter" => Icon::ChartScatter,
        "sparkline" => Icon::Sparkline,
        "picture" | "image" => Icon::Picture,
        "link" => Icon::Link,
        "comment" => Icon::Comment,
        "note" => Icon::Note,
        "filter" => Icon::Filter,
        "sort" | "sortasc" => Icon::SortAsc,
        "sortdesc" => Icon::SortDesc,
        "find" => Icon::Find,
        "search" => Icon::Search,
        "lock" => Icon::Lock,
        "settings" => Icon::Settings,
        "share" => Icon::Share,
        "sheet" => Icon::Sheet,
        "book" | "workbook" => Icon::Book,
        "folder" | "open" => Icon::OpenFolder,
        "save" => Icon::Save,
        "print" => Icon::Print,
        "calendar" | "date" => Icon::Calendar,
        "clock" | "time" => Icon::Clock,
        "info" => Icon::Info,
        "check" => Icon::Check,
        "plus" | "add" => Icon::Plus,
        "minus" => Icon::Minus,
        "pen" => Icon::Pen,
        "currency" | "money" => Icon::Currency,
        "percent" => Icon::Percent,
        "validation" => Icon::Validation,
        "name" => Icon::Name,
        "zoom" => Icon::Zoom,
        "more" => Icon::More,
        _ => return None,
    })
}

// ---------------------------------------------------------------- managing plugins

/// Installing a plugin from GitHub: the address typed, the confirmation step, and the download,
/// which runs on its own thread so the window keeps painting. Also the questions requirements
/// between add-ins raise (manifest 1.3): installing the add-ins an add-in needs, updating one
/// to a version an add-in that needs it doesn't accept, and turning off one others need.
#[derive(Default)]
pub struct Install {
    pub url: String,
    /// The repository waiting for the user's go-ahead (`owner/name`).
    pub confirming: Option<String>,
    /// The address the confirmation was asked for: the Install button installs it, not
    /// whatever the (still editable) field says by then.
    pub confirmed_url: Option<String>,
    pending: Option<std::sync::mpsc::Receiver<Result<Done, String>>>,
    /// The last install's outcome: `Ok(message)` or `Err(error)`.
    pub outcome: Option<Result<String, String>>,
    /// A download whose version an installed add-in that needs it doesn't accept: what to say,
    /// and the conflict messages the user is being asked to approve.
    pub confirm_update: Option<(plugin::install::Fetched, String, Vec<String>)>,
    /// The add-ins an add-in needs, offered for installing ("Install it too?").
    pub offer: Option<Offer>,
    /// Add-ins whose requirements still need an offer after the current one is answered.
    revisit: Vec<String>,
    /// Turning off or unloading an add-in others need: asking first.
    pub confirm_off: Option<ConfirmOff>,
}

/// The missing add-ins of `plugin` offered for installing, each with whether it's ticked
/// (required ones are, optional ones aren't).
pub struct Offer {
    pub plugin: String,
    pub name: String,
    pub items: Vec<(plugin::requires::Missing, bool)>,
}

/// Turning off (or unloading) `id`, which `dependents` need.
pub struct ConfirmOff {
    pub id: String,
    pub unload: bool,
    pub dependents: Vec<String>,
}

/// A required add-in's name and what came of it: its download, or why it failed.
type RequirementResult = (String, Result<plugin::install::Fetched, String>);

/// What a download thread hands back.
enum Done {
    /// Downloaded; the add-ins that need it don't accept its version (the messages).
    Conflicts(Box<plugin::install::Fetched>, Vec<String>),
    /// Downloaded and ready to unpack on the UI thread (swap and load stay one step), with the
    /// conflicts the user approved (empty: none).
    Fetched(Box<plugin::install::Fetched>, Vec<String>),
    /// Required add-ins: per add-in, its download or why it failed.
    Requirements(Vec<RequirementResult>),
}

impl Install {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

/// Runs `job` on a thread; its outcome is picked up by [`poll_install`].
fn spawn(app: &mut SheetApp, job: impl FnOnce() -> Result<Done, String> + Send + 'static) {
    let st = &mut app.plugin_install;
    if st.pending.is_some() {
        st.outcome = Some(Err("Another install is already running.".into()));
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("plugin-install".into()).spawn(move || {
            let _ = tx.send(job());
        });
        match spawned {
            Ok(_) => {
                st.pending = Some(rx);
                st.outcome = None;
            }
            Err(e) => st.outcome = Some(Err(format!("Couldn't start the download: {e}"))),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        drop(job);
        st.outcome = Some(Err("Plugins need the desktop app.".into()));
    }
}

/// Starts downloading the plugin at `url` (after the user confirmed).
pub fn start_install(app: &mut SheetApp, url: &str) {
    let url = url.trim().to_string();
    app.plugin_install.confirming = None;
    app.plugin_install.confirmed_url = None;
    if plugin::install::install_dir().is_none() {
        app.plugin_install.outcome = Some(Err("There's no plugins folder to install into (preferences are turned off).".into()));
        return;
    }
    spawn(app, move || {
        let fetched = plugin::install::fetch(&url, None)?;
        let conflicts = plugin::conflicts(&fetched.manifest);
        if !conflicts.is_empty() {
            return Ok(Done::Conflicts(Box::new(fetched), conflicts.into_iter().map(|c| c.message).collect()));
        }
        Ok(Done::Fetched(Box::new(fetched), Vec::new()))
    });
}

/// Installs the ticked add-ins of the offer: for each, the newest release in its range.
pub fn install_offer(app: &mut SheetApp) {
    let Some(offer) = app.plugin_install.offer.take() else { return };
    if plugin::install::install_dir().is_none() {
        app.plugin_install.outcome = Some(Err("There's no plugins folder to install into (preferences are turned off).".into()));
        return;
    }
    let wanted: Vec<plugin::requires::Missing> = offer.items.into_iter().filter(|(_, on)| *on).map(|(m, _)| m).collect();
    if wanted.is_empty() {
        next_offer(app);
        return;
    }
    spawn(app, move || {
        let done = wanted
            .into_iter()
            .map(|m| {
                let r = (|| -> Result<plugin::install::Fetched, String> {
                    let github = m.github.as_deref().ok_or_else(|| format!("{} has no GitHub repository to install from", m.name))?;
                    let range = plugin::version::Range::parse(&m.version)?;
                    let fetched = plugin::install::fetch(github, Some(&range))?;
                    if fetched.manifest.id != m.id {
                        return Err(format!("github.com/{github} holds {}, not {}", fetched.manifest.id, m.id));
                    }
                    let fits = plugin::version::Version::parse(&fetched.manifest.version).map(|v| range.matches(&v)).unwrap_or(range.is_any());
                    if !fits {
                        return Err(format!("{} {} from github.com/{github} isn't in {range}", m.name, fetched.manifest.version));
                    }
                    if let Some(c) = plugin::conflicts(&fetched.manifest).first() {
                        return Err(c.message.clone());
                    }
                    Ok(fetched)
                })();
                (m.id, r)
            })
            .collect();
        Ok(Done::Requirements(done))
    });
}

/// Offers the missing or out-of-range add-ins `id` needs that name a GitHub repository; does
/// nothing when there are none.
pub fn offer_missing(app: &mut SheetApp, id: &str) {
    let items: Vec<(plugin::requires::Missing, bool)> =
        plugin::missing(id).into_iter().filter(|m| m.github.is_some()).map(|m| (m.clone(), !m.optional)).collect();
    if items.is_empty() {
        return;
    }
    let name = plugin::get(id).map(|p| p.manifest.name.clone()).unwrap_or_else(|| id.to_string());
    app.plugin_install.offer = Some(Offer { plugin: id.to_string(), name, items });
}

/// Shows the next queued requirements offer, once the current one has been answered.
fn next_offer(app: &mut SheetApp) {
    while app.plugin_install.offer.is_none() {
        let Some(id) = app.plugin_install.revisit.pop() else { break };
        offer_missing(app, &id);
    }
}

/// Whether `id` is blocked by required add-ins that Install Missing can install.
pub fn can_install_missing(id: &str) -> bool {
    plugin::missing(id).iter().any(|m| !m.optional && m.github.is_some())
}

/// The conflicts an install would cause right now, as user-facing messages.
fn conflict_messages(manifest: &plugin::Manifest) -> Vec<String> {
    plugin::conflicts(manifest).into_iter().map(|c| c.message).collect()
}

/// The question shown before installing a version that conflicts with installed add-ins.
fn conflict_prompt(fetched: &plugin::install::Fetched, conflicts: &[String]) -> String {
    format!("{}. Install {} {} anyway?", conflicts.join("; "), fetched.manifest.name, fetched.manifest.version)
}

/// Loads a plugin unpacked by the UI thread (its version was checked, or the user agreed).
fn load_unpacked(app: &mut SheetApp, dir: &std::path::Path, force: bool) -> Result<Json, String> {
    app.run("plugins.load", json!({"path": dir, "force": force}))
}

/// Unpacks and loads a downloaded plugin on the UI thread, stopping the previous registration
/// first and restoring its files and registration if the successor is rejected.
fn install_fetched(app: &mut SheetApp, fetched: &plugin::install::Fetched, force: bool) -> Result<Json, String> {
    let root = plugin::install::install_dir().ok_or_else(|| "There's no plugins folder to install into.".to_string())?;
    if !force {
        let conflicts = conflict_messages(&fetched.manifest);
        if !conflicts.is_empty() {
            return Err(format!("{}. Install it anyway?", conflicts.join("; ")));
        }
    }
    let id = fetched.manifest.id.clone();
    // Capture the original directory before unloading: an externally loaded plugin isn't under
    // `root/<id>`, so rollback has to reload it from where it actually was.
    let previous = plugin::get(&id).map(|p| p.dir.clone());
    if previous.is_some() {
        let _ = app.run("plugins.unload", json!({"id": id}));
    }
    let restore = |app: &mut SheetApp, err: String| match previous.as_deref() {
        Some(dir) => match app.run("plugins.load", json!({"path": dir, "force": true})) {
            Ok(_) => err,
            Err(reload) => format!("{err}; the previous version couldn't be reloaded: {reload}"),
        },
        None => err,
    };
    let previous_owner = previous.as_ref().and_then(|dir| std::fs::read_to_string(dir.join(".install-owner")).ok());
    let (dir, old, token) = match fetched.unpack_keep_old(&root) {
        Ok(v) => v,
        // The unpack failed before this installer owned the managed path. Reload the predecessor
        // only if its folder still holds the install it was unloaded from.
        Err(e) => {
            if let Some(dir) = previous.as_deref()
                && dir.exists()
                && std::fs::read_to_string(dir.join(".install-owner")).ok() == previous_owner
            {
                return Err(restore(app, e));
            }
            return Err(e);
        }
    };
    match load_unpacked(app, &dir, force) {
        Ok(info) => {
            plugin::install::commit_old(&root, old);
            Ok(info)
        }
        Err(e) => {
            let restored = plugin::install::restore_old(&dir, old.as_deref(), &token);
            Err(match restored {
                // Only reload the managed predecessor after its files were restored.
                Ok(()) => restore(app, e),
                Err(restore) => format!("{e}; restoring the previous install failed: {restore}"),
            })
        }
    }
}

/// Takes the pending plugin follow only when `path` is the workbook it was waiting for.
pub fn take_pending_follow(pending: &mut Option<(String, String, Json)>, path: Option<&str>) -> Option<(String, Json)> {
    let matches = pending.as_ref().is_some_and(|(_, want, _)| path == Some(want.as_str()));
    if matches { pending.take().map(|(plugin, _, r)| (plugin, r)) } else { None }
}

/// Drops a pending plugin follow when the password dialog for its workbook was cancelled.
pub fn cancel_pending_follow(app: &mut SheetApp, path: &str) {
    if app.pending_plugin_follow.as_ref().is_some_and(|(_, want, _)| want == path) {
        app.pending_plugin_follow = None;
    }
    if app.pending_doc_label.as_ref().is_some_and(|(want, _)| want == path) {
        app.pending_doc_label = None;
    }
}

/// Picks up a finished download and loads the plugin (every frame; nothing to do most of them).
pub fn poll_install(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(rx) = &app.plugin_install.pending else { return };
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("the download stopped unexpectedly".into()),
    };
    app.plugin_install.pending = None;
    match result {
        Err(e) => app.plugin_install.outcome = Some(Err(e)),
        Ok(Done::Conflicts(fetched, why)) => {
            let text = conflict_prompt(&fetched, &why);
            app.plugin_install.confirm_update = Some((*fetched, text, why));
        }
        Ok(Done::Fetched(fetched, approved)) => {
            // The worker's check ran while the registry was live: recheck on the UI thread right
            // before unloading the predecessor, and ask again if the conflicts changed.
            let current = conflict_messages(&fetched.manifest);
            if current != approved && !current.is_empty() {
                let text = conflict_prompt(&fetched, &current);
                app.plugin_install.confirm_update = Some((*fetched, text, current));
            } else {
                let outcome = install_fetched(app, &fetched, !current.is_empty()).map(|info| {
                    let name = info.get("name").and_then(Json::as_str).unwrap_or("The plugin");
                    let version = info.get("version").and_then(Json::as_str).unwrap_or("");
                    (info.get("id").and_then(Json::as_str).unwrap_or("").to_string(), format!("Installed {name} {version}").trim_end().to_string())
                });
                if let Ok((id, _)) = &outcome {
                    app.plugin_install.url.clear();
                    let id = id.clone();
                    offer_missing(app, &id);
                }
                app.plugin_install.outcome = Some(outcome.map(|(_, m)| m));
            }
        }
        Ok(Done::Requirements(list)) => {
            let (mut done, mut failed, mut ids) = (Vec::new(), Vec::new(), Vec::new());
            for (id, r) in list {
                match r.and_then(|fetched| {
                    let release = fetched.release.clone();
                    install_fetched(app, &fetched, false).map(|info| (info, release))
                }) {
                    Ok((info, release)) => {
                        let name = info.get("name").and_then(Json::as_str).unwrap_or(&id).to_string();
                        let version = info.get("version").and_then(Json::as_str).unwrap_or("").to_string();
                        done.push(match release {
                            Some(tag) => format!("{name} {version} (release {tag})"),
                            None => format!("{name} {version}").trim_end().to_string(),
                        });
                        ids.push(id);
                    }
                    Err(e) => failed.push(e),
                }
            }
            // What the new ones need in turn.
            // Queue every new add-in: one offer slot must not hide another install's needs.
            app.plugin_install.revisit.extend(ids);
            next_offer(app);
            app.plugin_install.outcome = Some(if failed.is_empty() {
                Ok(format!("Installed {}", done.join(", ")))
            } else if done.is_empty() {
                Err(failed.join("; "))
            } else {
                Err(format!("Installed {}; {}", done.join(", "), failed.join("; ")))
            });
        }
    }
}

/// "Install from GitHub": an address field, a confirmation naming the repository, progress and
/// the outcome; then the questions an install can raise (an update the add-ins that need it
/// don't accept; the add-ins it needs).
pub fn install_row(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    ui.horizontal(|ui| {
        ui.label(lang.tr("Install from GitHub:"));
        let busy = app.plugin_install.busy();
        let field = egui::TextEdit::singleline(&mut app.plugin_install.url).hint_text("https://github.com/owner/repository").desired_width(340.0);
        let resp = ui.add_enabled(!busy, field);
        let go = ui.add_enabled(!busy && !app.plugin_install.url.trim().is_empty(), egui::Button::new(lang.tr("Install"))).clicked()
            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !app.plugin_install.url.trim().is_empty());
        if go {
            match plugin::install::parse_github_url(&app.plugin_install.url) {
                Ok(r) => {
                    app.plugin_install.confirming = Some(format!("{}/{}", r.owner, r.name));
                    app.plugin_install.confirmed_url = Some(app.plugin_install.url.clone());
                }
                Err(e) => app.plugin_install.outcome = Some(Err(e)),
            }
        }
        if busy {
            ui.spinner();
            ui.label(lang.tr("Installing…"));
        }
    });
    if let Some(repo) = app.plugin_install.confirming.clone() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(format!(
                "{} github.com/{repo}",
                lang.tr("A plugin is a program that runs with your permissions. Install it only if you trust its author. Install and run")
            ));
            ui.horizontal(|ui| {
                if ui.button(lang.tr("Install")).clicked() {
                    // The confirmed repository, not the (still editable) field: the warning
                    // names one repository and the app must install that one.
                    let url = app.plugin_install.confirmed_url.clone().unwrap_or_else(|| app.plugin_install.url.clone());
                    start_install(app, &url);
                }
                if ui.button(lang.tr("Cancel")).clicked() {
                    app.plugin_install.confirming = None;
                    app.plugin_install.confirmed_url = None;
                }
            });
        });
    }
    if let Some((_, text, _)) = &app.plugin_install.confirm_update {
        let text = text.clone();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.add(egui::Label::new(text).wrap());
            ui.weak(lang.tr("The add-ins that need the installed version are blocked until it suits them again."));
            ui.horizontal(|ui| {
                if ui.add_enabled(!app.plugin_install.busy(), egui::Button::new(lang.tr("Install Anyway"))).clicked()
                    && let Some((fetched, _, approved)) = app.plugin_install.confirm_update.take()
                {
                    if plugin::install::install_dir().is_none() {
                        app.plugin_install.outcome = Some(Err("There's no plugins folder to install into.".into()));
                    } else {
                        spawn(app, move || Ok(Done::Fetched(Box::new(fetched), approved)));
                    }
                }
                if ui.button(lang.tr("Cancel")).clicked() {
                    app.plugin_install.confirm_update = None;
                }
            });
        });
    }
    offer_frame(app, ui);
    match &app.plugin_install.outcome {
        Some(Ok(m)) => {
            ui.label(egui::RichText::new(m).color(crate::theme::Tokens::get(ui.ctx()).accent));
        }
        Some(Err(e)) => {
            ui.label(egui::RichText::new(e).color(ui.visuals().error_fg_color));
        }
        None => {}
    }
}

/// "Reports needs craft-vba ^0.1.4 (Runs the report macros). Install it too?", one tick box per
/// add-in (optional ones unticked), and Install / Not Now.
fn offer_frame(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    let busy = app.plugin_install.busy();
    let Some(offer) = app.plugin_install.offer.as_mut() else { return };
    let mut install = false;
    let mut dismiss = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        for (m, on) in offer.items.iter_mut() {
            let why = if m.why.trim().is_empty() { String::new() } else { format!(" ({})", m.why.trim()) };
            let what = match &m.installed {
                Some(v) => format!("{} {}{why}; {} {v} {}", m.name, m.version, lang.tr("version"), lang.tr("is installed")),
                None => format!("{} {}{why}", m.name, m.version),
            };
            let text = if m.optional {
                format!("{} {} {what}. {}", offer.name, lang.tr("can use"), lang.tr("Install it too?"))
            } else {
                format!("{} {} {what}. {}", offer.name, lang.tr("needs"), lang.tr("Install it too?"))
            };
            ui.checkbox(on, text);
            if let Some(g) = &m.github {
                ui.indent(("offer", &m.id), |ui| {
                    ui.weak(format!("github.com/{g} · {}", lang.tr("the newest release in range")));
                });
            }
        }
        ui.weak(lang.tr("Add-ins are programs that run with your permissions. Install them only if you trust their authors."));
        ui.horizontal(|ui| {
            install = ui.add_enabled(!busy && offer.items.iter().any(|(_, on)| *on), egui::Button::new(lang.tr("Install Selected"))).clicked();
            dismiss = ui.button(lang.tr("Not Now")).clicked();
        });
    });
    if install {
        install_offer(app);
    } else if dismiss {
        app.plugin_install.offer = None;
        next_offer(app);
    }
}

/// Turns `id` off (or unloads it), and first the add-ins that need it when the user agreed.
fn turn_off(app: &mut SheetApp, id: &str, unload: bool, dependents: &[String]) {
    // The ones furthest up the chain first.
    for d in dependents.iter().rev() {
        app.run_or_alert("plugins.setEnabled", json!({"id": d, "enabled": false}));
    }
    if unload {
        app.run_or_alert("plugins.unload", json!({"id": id}));
    } else {
        app.run_or_alert("plugins.setEnabled", json!({"id": id, "enabled": false}));
    }
}

/// Deactivate or Unload: asks first when other add-ins need it.
fn ask_turn_off(app: &mut SheetApp, id: &str, unload: bool) {
    let dependents = plugin::dependents(id);
    if dependents.is_empty() {
        turn_off(app, id, unload, &[]);
    } else {
        app.plugin_install.confirm_off = Some(ConfirmOff { id: id.to_string(), unload, dependents });
    }
}

fn names(ids: &[String]) -> Vec<String> {
    ids.iter().map(|d| plugin::get(d).map(|p| p.manifest.name.clone()).unwrap_or_else(|| d.clone())).collect()
}

/// One plugin as a full-width card: name and version, then status, author, id and where it came
/// from, the description across the width, and Documentation / Activate or Deactivate / Unload on
/// the right. A blocked plugin says why, with Install Missing when that can help; turning off one
/// that others need asks first.
pub fn plugin_card(app: &mut SheetApp, ui: &mut Ui, p: &plugin::Plugin, unload: bool) {
    let lang = app.ui.language;
    let m = &p.manifest;
    let on = p.enabled();
    egui::Frame::group(ui.style()).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(format!("{} {}", m.name, m.version).trim_end().to_string()).strong());
                let status = p.status();
                let mut about = vec![match status.as_str() {
                    "off" => lang.tr("Inactive").to_string(),
                    s if s.starts_with("blocked") => lang.tr("Blocked").to_string(),
                    s if s.starts_with("failed") => s.to_string(),
                    _ => lang.tr("Active").to_string(),
                }];
                if !m.author.is_empty() {
                    about.push(m.author.clone());
                }
                about.push(m.id.clone());
                if let Some(repo) = p.source.as_ref().and_then(|s| s.get("repository")).and_then(Json::as_str) {
                    about.push(repo.trim_start_matches("https://").to_string());
                }
                ui.weak(about.join(" · "));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if unload && ui.button(lang.tr("Unload")).on_hover_text(lang.tr("Until the next start")).clicked() {
                    ask_turn_off(app, &m.id, true);
                }
                if ui.button(lang.tr(if on { "Deactivate" } else { "Activate" })).clicked() {
                    if on {
                        ask_turn_off(app, &m.id, false);
                    } else {
                        app.run_or_alert("plugins.setEnabled", json!({"id": m.id, "enabled": true}));
                    }
                }
                if on
                    && p.is_blocked()
                    && can_install_missing(&m.id)
                    && ui.add_enabled(!app.plugin_install.busy(), egui::Button::new(lang.tr("Install Missing"))).clicked()
                {
                    offer_missing(app, &m.id);
                }
                if !m.homepage.trim().is_empty() && ui.link(lang.tr("Documentation")).on_hover_text(m.homepage.trim()).clicked() {
                    app.run_or_alert("plugins.openHomepage", json!({"id": m.id}));
                }
            });
        });
        if on {
            for b in p.blocked_by() {
                ui.add(egui::Label::new(egui::RichText::new(&b.message).color(ui.visuals().warn_fg_color)).wrap());
            }
        }
        if !m.description.is_empty() {
            ui.add(egui::Label::new(&m.description).wrap());
        }
        let asking = app.plugin_install.confirm_off.as_ref().filter(|c| c.id == m.id).map(|c| (c.unload, c.dependents.clone()));
        if let Some((unloading, dependents)) = asking {
            let who = names(&dependents).join(", ");
            let verb = if dependents.len() == 1 { lang.tr("needs") } else { lang.tr("need") };
            let question = if dependents.len() == 1 { lang.tr("Turn both off?") } else { lang.tr("Turn them all off?") };
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.add(egui::Label::new(format!("{who} {verb} {}. {question}", m.name)).wrap());
                ui.horizontal(|ui| {
                    let label = if dependents.len() == 1 { "Turn Both Off" } else { "Turn All Off" };
                    if ui.button(lang.tr(label)).clicked() {
                        app.plugin_install.confirm_off = None;
                        turn_off(app, &m.id, unloading, &dependents);
                    }
                    if ui.button(lang.tr("Cancel")).clicked() {
                        app.plugin_install.confirm_off = None;
                    }
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gridcraft-ui-plugin-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app() -> SheetApp {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        SheetApp::new(session, Default::default())
    }

    fn fetched(manifest: Json) -> plugin::install::Fetched {
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        out.start_file("plugin.json", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(manifest.to_string().as_bytes()).unwrap();
        let bytes = out.finish().unwrap().into_inner();
        plugin::install::fetched_from_zip(bytes, json!({})).unwrap()
    }

    #[test]
    fn a_failed_update_reloads_the_previous_plugin_from_its_own_folder() {
        let _g = test_lock();
        let root = temp_dir("root");
        let old_dir = temp_dir("old");
        plugin::install::set_install_dir(Some(root.clone()));
        std::fs::write(
            old_dir.join("plugin.json"),
            json!({"id": "t.ui.rollback", "name": "Rollback", "version": "1.0.0", "run": {"command": "true"}}).to_string(),
        )
        .unwrap();
        plugin::load(&old_dir).unwrap();
        let expected = plugin::get("t.ui.rollback").unwrap().dir.clone();
        // The replacement names a built-in function, so loading it is rejected after the old
        // registration was unloaded and the new files unpacked.
        let bad = fetched(json!({
            "id": "t.ui.rollback", "name": "Rollback", "version": "2.0.0", "run": {"command": "true"},
            "functions": [{"name": "SUM", "signature": "SUM(x)"}],
        }));
        let mut a = app();
        let err = install_fetched(&mut a, &bad, false).expect_err("the built-in function is refused");
        assert!(err.contains("built-in"), "{err}");
        let restored = plugin::get("t.ui.rollback").expect("the previous plugin is loaded again");
        assert_eq!(restored.dir, expected, "reloaded from the folder it was originally loaded from");
        assert_eq!(restored.manifest.version, "1.0.0");
        plugin::unload("t.ui.rollback");
        plugin::install::set_install_dir(None);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(old_dir);
    }

    #[test]
    fn a_failed_rollback_reload_is_reported() {
        let _g = test_lock();
        let root = temp_dir("root2");
        let old_dir = temp_dir("old2");
        plugin::install::set_install_dir(Some(root.clone()));
        std::fs::write(
            old_dir.join("plugin.json"),
            json!({"id": "t.ui.rollback2", "name": "Rollback", "version": "1.0.0", "run": {"command": "true"}}).to_string(),
        )
        .unwrap();
        plugin::load(&old_dir).unwrap();
        let _ = std::fs::remove_dir_all(&old_dir);
        let bad = fetched(json!({
            "id": "t.ui.rollback2", "name": "Rollback", "version": "2.0.0", "run": {"command": "true"},
            "functions": [{"name": "SUM", "signature": "SUM(x)"}],
        }));
        let mut a = app();
        let err = install_fetched(&mut a, &bad, false).expect_err("the replacement is refused");
        assert!(err.contains("previous version couldn't be reloaded"), "the rollback failure is reported: {err}");
        plugin::unload("t.ui.rollback2");
        plugin::install::set_install_dir(None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_new_conflict_before_the_handoff_asks_again_instead_of_forcing_the_load() {
        let _g = test_lock();
        let base = temp_dir("conflict");
        let dependent = plugin::Manifest::parse(
            r#"{"id": "t.ui.dependent", "name": "Dependent", "version": "1.0.0", "run": {"command": "true"},
                "requires": {"addins": [{"id": "t.ui.target", "version": "^2.0.0"}]}}"#,
        )
        .unwrap();
        let target = plugin::Manifest::parse(r#"{"id": "t.ui.target", "name": "Target", "version": "2.0.0", "run": {"command": "true"}}"#).unwrap();
        plugin::install(target, base.clone()).unwrap();
        plugin::install(dependent, base.clone()).unwrap();
        let replacement = fetched(json!({"id": "t.ui.target", "name": "Target", "version": "3.0.0", "run": {"command": "true"}}));
        let mut a = app();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok::<_, String>(Done::Fetched(Box::new(replacement), Vec::new()))).unwrap();
        a.plugin_install.pending = Some(rx);
        poll_install(&mut a, &egui::Context::default());
        assert!(a.plugin_install.outcome.is_none(), "the newer conflict asked instead of installing");
        let (_, text, conflicts) = a.plugin_install.confirm_update.as_ref().expect("the changed conflict is shown");
        assert!(text.contains("Install Target 3.0.0 anyway?"), "{text}");
        assert!(conflicts.iter().any(|c| c.contains("3.0.0") && c.contains("doesn't match")), "{conflicts:?}");
        assert_eq!(plugin::get("t.ui.target").unwrap().manifest.version, "2.0.0", "the predecessor stays loaded");
        plugin::unload("t.ui.dependent");
        plugin::unload("t.ui.target");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn pending_follow_matches_the_opened_path_only() {
        let mut pending = Some(("p".to_string(), "/a.xlsx".to_string(), json!({"dialog": {"kind": "message"}})));
        assert!(take_pending_follow(&mut pending, Some("/b.xlsx")).is_none());
        assert!(pending.is_some(), "an unrelated open leaves the pending follow intact");
        let (plugin, rest) = take_pending_follow(&mut pending, Some("/a.xlsx")).expect("the requested path replays it");
        assert_eq!(plugin, "p");
        assert!(rest.get("open").is_none(), "the replay carries only the actions after open");
        assert!(pending.is_none());
    }

    #[test]
    fn cancelling_a_password_dialog_drops_its_pending_follow() {
        let mut a = app();
        a.pending_plugin_follow = Some(("p".to_string(), "/a.xlsx".to_string(), json!({})));
        a.pending_doc_label = Some(("/a.xlsx".to_string(), "label".to_string()));
        cancel_pending_follow(&mut a, "/b.xlsx");
        assert!(a.pending_plugin_follow.is_some());
        cancel_pending_follow(&mut a, "/a.xlsx");
        assert!(a.pending_plugin_follow.is_none());
        assert!(a.pending_doc_label.is_none());
    }

    #[test]
    fn a_failed_unpack_keeps_the_previous_registration() {
        let _g = test_lock();
        let root = temp_dir("root_dup");
        let old_dir = temp_dir("old_dup");
        plugin::install::set_install_dir(Some(root.clone()));
        std::fs::write(
            old_dir.join("plugin.json"),
            json!({"id": "t.ui.dupunpack", "name": "Dup", "version": "1.0.0", "run": {"command": "true"}}).to_string(),
        )
        .unwrap();
        plugin::load(&old_dir).unwrap();
        let manifest = json!({"id": "t.ui.dupunpack", "name": "Dup", "version": "2.0.0", "run": {"command": "true"}});
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        out.start_file("plugin.json", opts).unwrap();
        out.write_all(manifest.to_string().as_bytes()).unwrap();
        out.start_file("README.txt", opts).unwrap();
        out.write_all(b"a").unwrap();
        out.start_file("readme.txt", opts).unwrap();
        out.write_all(b"b").unwrap();
        let bytes = out.finish().unwrap().into_inner();
        let bad = plugin::install::fetched_from_zip(bytes, json!({})).unwrap();
        let mut a = app();
        let err = install_fetched(&mut a, &bad, false).expect_err("duplicate paths are refused before the swap");
        assert!(err.contains("more than one entry"), "{err}");
        let restored = plugin::get("t.ui.dupunpack").expect("the predecessor stays registered");
        assert_eq!(restored.manifest.version, "1.0.0");
        plugin::unload("t.ui.dupunpack");
        plugin::install::set_install_dir(None);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(old_dir);
    }
}
