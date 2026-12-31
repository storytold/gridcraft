//! The VBA workbench and cooperative UserForms; actions use the engine command surface.
use crate::{SheetApp, i18n::Language};
use egui::{Rect, TextEdit, Window, pos2, vec2};
use gridcraft_engine::vba::{self, Control};
use serde_json::json;

mod editor;

#[derive(Default)]
pub struct VbaUi {
    pub open: bool,
    binding_error: Option<String>,
    editor: editor::State,
}

impl VbaUi {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn configure_recovery(&mut self, path: std::path::PathBuf) -> Result<(), String> {
        self.editor.configure_recovery(path)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn flush_recovery(&mut self, session: &gridcraft_engine::Session) -> Result<(), String> {
        self.editor.flush_recovery(session, true)
    }
    pub(crate) fn has_unsaved(&self, uid: u64) -> bool {
        self.editor.has_unsaved(uid)
    }
}

/// An explicit force close is the caller's discard decision. Other closes keep local VBA source.
pub(crate) fn guard_close(app: &mut SheetApp, command: &str, params: &serde_json::Value) -> Result<(), String> {
    let force = params.get("force").and_then(serde_json::Value::as_bool) == Some(true);
    let window = match command {
        "file.close" => app.session.active_window(),
        "window.close" => gridcraft_engine::Target::from_json(params).ok().and_then(|target| app.session.target_window(target).ok()),
        _ => return Ok(()),
    };
    let Some(owner) = window.and_then(|window| app.session.window(window)).map(|window| window.doc_uid) else {
        return Ok(());
    };
    let whole = (command == "file.close" && params.get("document").and_then(serde_json::Value::as_bool) == Some(true))
        || app.session.windows().iter().filter(|window| window.doc_uid == owner).count() <= 1;
    if whole && force {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = app.session.documents().iter().find(|d| d.uid == owner).and_then(|d| d.path.clone());
            app.vba_ui.editor.forget_recovery(owner, path.as_deref());
        }
        return Ok(());
    }
    if whole && app.vba_ui.has_unsaved(owner) {
        app.vba_ui.open = true;
        return Err(app
            .ui
            .language
            .tr("The VBA editor has unsaved source or form designs: save or discard them before closing this workbook.")
            .into());
    }
    Ok(())
}

pub(crate) fn guard_quit(app: &mut SheetApp) -> bool {
    if app.session.documents().iter().any(|doc| app.vba_ui.has_unsaved(doc.uid)) {
        app.vba_ui.open = true;
        app.message = Some((
            "VBA".into(),
            app.ui.language.tr("The VBA editor has unsaved source or form designs: save or discard them before quitting.").into(),
        ));
        true
    } else {
        false
    }
}

pub fn security(app: &mut SheetApp, ui: &mut egui::Ui) {
    if app.session.active().is_none_or(|d| d.wb.vba_project.is_none()) || vba::enabled(&app.session) {
        return;
    }
    let lang = app.ui.language;
    let t = crate::theme::Tokens::get(ui.ctx());
    egui::Panel::top("vba_security").frame(egui::Frame::NONE.fill(t.notice_warn_bg).inner_margin(8.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(lang.tr("VBA macros are disabled for this workbook."));
            if ui.button(lang.tr("Enable Content")).clicked() {
                app.run_or_alert("vba.enable", json!({"enabled":true}));
            }
        });
    });
}

pub fn tick(app: &mut SheetApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    editor::recovery_tick(app, ctx);
    if app.session.vba.busy() {
        #[cfg(not(target_arch = "wasm32"))]
        let running_doc = app.session.vba.running.as_ref().map(|running| running.doc);
        #[cfg(target_arch = "wasm32")]
        let running_doc = None;
        let output_doc = running_doc.or_else(|| app.session.active().map(|d| d.uid));
        match app.run("vba.poll", json!({})) {
            Ok(value) => {
                if value.get("yielded").and_then(serde_json::Value::as_bool) == Some(true) {
                    ctx.request_repaint();
                }
                if value.get("paused").and_then(serde_json::Value::as_bool) == Some(true) {
                    app.vba_ui.open = true;
                }
                if value.get("running").and_then(serde_json::Value::as_bool) == Some(false)
                    && let Some(uid) = output_doc
                {
                    app.vba_ui.editor.record(uid, "vba.poll", &value.to_string());
                }
                if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
                    app.message = Some(("VBA".into(), error.into()));
                }
            }
            Err(error) => {
                app.message = Some(("VBA".into(), error));
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
    if vba::enabled(&app.session) && app.session.vba.forms.values().any(|f| f.initialized) {
        match app.run("vba.refreshBindings", json!({})) {
            Ok(_) => app.vba_ui.binding_error = None,
            Err(error) => {
                if app.vba_ui.binding_error.as_ref() != Some(&error) {
                    app.message = Some(("VBA".into(), error.clone()));
                }
                app.vba_ui.binding_error = Some(error);
            }
        }
    }
}

pub fn show(app: &mut SheetApp, ctx: &egui::Context) {
    let lang = app.ui.language;
    workbench(app, ctx);
    if vba::debug_state(&app.session)["paused"] == true {
        return;
    }
    let Some(uid) = app.session.active().map(|d| d.uid) else { return };
    let forms: Vec<_> = app.session.vba.forms.iter().filter(|((doc, _), f)| *doc == uid && f.visible).map(|(_, f)| f.clone()).collect();
    let modal = app.session.vba.modal.last().cloned();
    let mut actions = Vec::new();
    for form in forms.iter().filter(|f| modal.as_ref().is_none_or(|m| !f.definition.name.eq_ignore_ascii_case(m))) {
        let def = &form.definition;
        let mut open = true;
        Window::new(if def.caption.is_empty() { &def.name } else { &def.caption })
            .id(egui::Id::unique(("vba_form", uid, &def.name)))
            .open(&mut open)
            .resizable(false)
            .default_size(vec2(def.width, def.height))
            .show(ctx, |ui| {
                ui.add_enabled_ui(vba::enabled(&app.session) && !app.session.vba.busy(), |ui| draw_form(ui, uid, def, lang, &mut actions));
            });
        if !open {
            actions.push(("vba.formEvent", json!({"form":def.name,"event":"QueryClose"})));
        }
    }
    if let Some(form) = forms.iter().find(|f| modal.as_ref().is_some_and(|m| f.definition.name.eq_ignore_ascii_case(m))) {
        let def = &form.definition;
        egui::Modal::new(egui::Id::unique(("vba_modal", uid, &def.name))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong(if def.caption.is_empty() { &def.name } else { &def.caption });
                if ui.add_enabled(app.session.vba.awaiting_input(), egui::Button::new(lang.tr("Close form"))).clicked() {
                    actions.push(("vba.formEvent", json!({"form":def.name,"event":"QueryClose"})));
                }
                if ui.button(lang.tr("Cancel macro")).clicked() {
                    actions.push(("vba.cancel", json!({})));
                }
            });
            ui.separator();
            ui.add_enabled_ui(vba::enabled(&app.session) && app.session.vba.awaiting_input(), |ui| draw_form(ui, uid, def, lang, &mut actions));
        });
    } else if app.session.vba.busy() && vba::debug_state(&app.session)["debugging"] != true {
        egui::Modal::new(egui::Id::unique("vba_running")).show(ctx, |ui| {
            ui.label(lang.tr("Running VBA…"));
            if ui.button(lang.tr("Cancel macro")).clicked() {
                actions.push(("vba.cancel", json!({})));
            }
        });
    }
    for (command, params) in actions {
        app.run_or_alert(command, params);
    }
}

fn draw_form(ui: &mut egui::Ui, uid: u64, def: &vba::Form, lang: Language, actions: &mut Vec<(&'static str, serde_json::Value)>) {
    ui.allocate_ui(vec2(def.width, def.height), |ui| {
        // Painter-only containers must still reserve their whole client area.
        ui.set_min_size(vec2(def.width, def.height));
        let origin = ui.min_rect().min;
        for (index, mut control) in def.controls.clone().into_iter().enumerate() {
            let Some(([left, top, width, height], clip, enabled, visible)) = def.placement(index) else { continue };
            if !visible || control.kind == "Page" {
                continue;
            }
            let rect = Rect::from_min_size(pos2(origin.x + left, origin.y + top), vec2(width.max(12.0), height.max(12.0)));
            control.enabled = enabled;
            let clip = Rect::from_min_max(origin + vec2(clip[0], clip[1]), origin + vec2(clip[2], clip[3])).intersect(ui.clip_rect());
            let response = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.set_clip_rect(clip);
                if control.kind == "MultiPage" {
                    let t = crate::theme::Tokens::get(ui.ctx());
                    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, t.input_border), egui::StrokeKind::Inside);
                    let mut clicked = false;
                    ui.add_enabled_ui(enabled, |ui| {
                        ui.horizontal(|ui| {
                            for (page, (_, child)) in def.children(Some(&control.name)).enumerate() {
                                if !child.visible {
                                    continue;
                                }
                                let response = ui.add_enabled(
                                    child.enabled,
                                    egui::Button::selectable(control.value.as_u64() == Some(page as u64), &child.caption),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::Tab,
                                        enabled && child.enabled,
                                        control.value.as_u64() == Some(page as u64),
                                        &child.caption,
                                    )
                                });
                                if response.clicked() && control.value != json!(page) {
                                    control.value = json!(page);
                                    clicked = true;
                                }
                            }
                        });
                    });
                    clicked.then_some("Click")
                } else {
                    draw_control(ui, rect, uid, &def.name, &mut control, lang)
                }
            });
            if let Some(event) = response.inner {
                let mut params = json!({"form":def.name,"control":control.name,"event":event});
                if control.kind == "ComboBox" && event == "Change" {
                    params["text"] = json!(control.list.text());
                } else if matches!(control.kind.as_str(), "ComboBox" | "ListBox") {
                    params["listIndex"] = json!(control.list.index);
                    params["selected"] = json!(control.list.selected);
                } else {
                    params["value"] = control.value;
                }
                actions.push(("vba.formEvent", params));
            }
        }
    });
}

fn draw_control(ui: &mut egui::Ui, rect: Rect, uid: u64, form: &str, c: &mut Control, lang: Language) -> Option<&'static str> {
    let tip = c.tip.clone();
    let response = ui.scope_builder(egui::UiBuilder::new().max_rect(rect).id_salt(("vba_control", uid, form, &c.name)), |ui| {
        if !c.enabled {
            ui.disable();
        }
        match c.kind.as_str() {
            "Frame" => {
                let t = crate::theme::Tokens::get(ui.ctx());
                ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, t.input_border), egui::StrokeKind::Inside);
                ui.painter().text(rect.min + vec2(6.0, 2.0), egui::Align2::LEFT_TOP, &c.caption, crate::theme::ui_font(12.0), t.text);
                None
            }
            "Label" => {
                ui.label(&c.caption);
                None
            }
            "CommandButton" => {
                let response = ui.add_sized(rect.size(), egui::Button::new(&c.caption));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), if c.caption.is_empty() { &c.name } else { &c.caption })
                });
                response.clicked().then_some("Click")
            }
            "TextBox" => {
                let mut text =
                    c.value.as_str().map(str::to_string).unwrap_or_else(|| if c.value.is_null() { String::new() } else { c.value.to_string() });
                let response = ui.add_sized(
                    rect.size(),
                    (if c.multi_line { TextEdit::multiline(&mut text) } else { TextEdit::singleline(&mut text) })
                        .password(c.password)
                        .hint_text(&c.name)
                        .char_limit(if c.max_length == 0 { 65536 } else { c.max_length }),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        if c.multi_line { egui::Role::MultilineTextInput } else { egui::Role::TextInput },
                        ui.is_enabled(),
                        &c.name,
                    )
                });
                if response.changed() {
                    c.value = json!(text);
                    Some("Change")
                } else {
                    None
                }
            }
            "OptionButton" | "ToggleButton" => {
                let value = c.value.as_bool().unwrap_or(false);
                let response = if c.kind == "OptionButton" { ui.radio(value, &c.caption) } else { ui.selectable_label(value, &c.caption) };
                if response.clicked() {
                    c.value = json!(if c.kind == "OptionButton" { true } else { !value });
                    Some("Click")
                } else {
                    None
                }
            }
            "CheckBox" => {
                let mut value = c.value.as_bool().unwrap_or(false);
                let response = ui.checkbox(&mut value, &c.caption);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), value, if c.caption.is_empty() { &c.name } else { &c.caption })
                });
                if response.changed() {
                    c.value = json!(value);
                    Some("Click")
                } else {
                    None
                }
            }
            "ComboBox" => {
                let mut picked = None;
                let mut edited = false;
                ui.horizontal(|ui| {
                    if c.list.style == 0 {
                        let mut text = c.list.text();
                        let response =
                            ui.add(TextEdit::singleline(&mut text).desired_width((rect.width() - 36.).max(12.)).hint_text(&c.name).char_limit(65536));
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), &c.name));
                        if response.changed() {
                            edited = c.list.access(true, "set", "text", &[], &json!(text), 4 << 20).is_ok();
                        }
                    }
                    let response = egui::ComboBox::from_id_salt("choices")
                        .selected_text(if c.list.style == 0 { String::new() } else { c.list.text() })
                        .width(if c.list.style == 0 { 24. } else { rect.width() })
                        .show_ui(ui, |ui| {
                            list_headers(ui, &c.list);
                            for (row, _) in c.list.rows.iter().enumerate() {
                                if ui.selectable_label(c.list.index == row as i32, list_label(&c.list, row)).clicked() {
                                    picked = Some(row);
                                }
                            }
                        });
                    response.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), &c.name));
                });
                if edited { Some("Change") } else { picked.and_then(|row| c.list.pick(row, false, false).ok()).map(|()| "Click") }
            }
            "ListBox" => {
                let mut picked = None;
                egui::ScrollArea::both().max_height(rect.height()).show(ui, |ui| {
                    list_headers(ui, &c.list);
                    let widths = c.list.widths();
                    for (row, values) in c.list.rows.iter().enumerate() {
                        let row_width = (0..c.list.visible_columns())
                            .map(|col| widths.get(col).copied().flatten().unwrap_or(100.0))
                            .sum::<f32>()
                            .max(c.width.max(12.0));
                        let (rect, response) = ui.allocate_exact_size(vec2(row_width, 22.0), egui::Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::ListBoxOption,
                                ui.is_enabled(),
                                c.list.selected.contains(&row),
                                format!("{} row {}: {}", c.name, row + 1, list_label(&c.list, row)),
                            )
                        });
                        if c.list.selected.contains(&row) {
                            ui.painter().rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
                        }
                        let mut x = rect.left() + 4.0;
                        for col in 0..c.list.visible_columns() {
                            let width = widths.get(col).copied().flatten().unwrap_or(100.0);
                            if width > 0.0 {
                                let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
                                let color =
                                    if c.list.selected.contains(&row) { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() };
                                let text = values.get(col).map(list_display).unwrap_or_default();
                                ui.painter().with_clip_rect(cell.intersect(ui.clip_rect())).text(
                                    cell.left_center(),
                                    egui::Align2::LEFT_CENTER,
                                    text,
                                    egui::FontId::proportional(13.0),
                                    color,
                                );
                                x += width;
                            }
                        }
                        if response.clicked() {
                            picked = Some((row, ui.input(|i| i.modifiers.ctrl || i.modifiers.command), ui.input(|i| i.modifiers.shift)));
                        }
                    }
                });
                picked.and_then(|(row, ctrl, shift)| c.list.pick(row, ctrl, shift).ok()).map(|()| "Click")
            }
            _ => {
                ui.label(lang.tr("Unsupported control"));
                None
            }
        }
    });
    if !tip.is_empty() {
        response.response.on_hover_text(tip);
    }
    response.inner
}

fn list_display(v: &serde_json::Value) -> String {
    vba::list_display(v)
}

fn list_headers(ui: &mut egui::Ui, list: &vba::List) {
    if !list.column_heads || list.headers.is_empty() {
        return;
    }
    let widths = list.widths();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for col in 0..list.visible_columns() {
            let width = widths.get(col).copied().flatten().unwrap_or(100.);
            if width > 0. {
                ui.add_sized([width, 22.], egui::Label::new(list.headers.get(col).map(list_display).unwrap_or_default()).truncate());
            }
        }
    });
}

fn list_label(list: &vba::List, row: usize) -> String {
    let widths = list.widths();
    (0..list.visible_columns())
        .filter(|c| widths.get(*c).copied().flatten() != Some(0.0))
        .map(|col| list.rows.get(row).and_then(|r| r.get(col)).map(list_display).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("   ")
}

fn workbench(app: &mut SheetApp, ctx: &egui::Context) {
    editor::show(app, ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
        crate::vba_runtime_tests::cases!(out;
            real_container_tabs_hide_children_dispatch_events_and_render => [],
            live_review_5892_escape_and_control_cancel_require_a_fresh_close_event => [],
        );
    }

    fn live_review_5892_escape_and_control_cancel_require_a_fresh_close_event() {
        use gridcraft_engine::core::{CellRef, Value};
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("matching runtime").into());
        session
            .execute(
                "vba.saveModule",
                json!({"name":"ReviewClose","kind":"document","source":r#"
Public visits As Long
Private Sub Workbook_BeforeClose(Cancel As Boolean)
 visits=visits+1
 Range("Z1").Value=visits
End Sub
"#}),
            )
            .unwrap();
        let mut h = Harness::builder().with_size(vec2(1100., 800.)).build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SheetApp::new(session, Default::default()),
        );
        h.run_steps(3);
        for expected in 1..=3 {
            h.state_mut().run("file.close", json!({})).unwrap();
            h.run_steps(3);
            assert_eq!(h.state().session.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 25)), Value::Number(expected as f64));
            assert_eq!(h.state().dialog.as_ref().unwrap().name(), "saveChanges");
            h.check_accessibility();
            if expected == 1 {
                h.key_press(egui::Key::Escape);
                h.run_steps(3);
                assert!(h.state().dialog.is_none());
            } else if expected == 2 {
                let ctx = h.ctx.clone();
                let response = crate::control::handle(h.state_mut(), &ctx, "ui.dialog.cancel", &json!({}));
                let crate::control::Outcome::Done(response) = response else { panic!("unexpected screenshot request") };
                assert_eq!(response["ok"], true);
                assert!(h.state().dialog.is_none());
            } else {
                let ctx = h.ctx.clone();
                assert!(h.state_mut().answer_save_changes(crate::SaveAnswer::Cancel, false, &ctx));
            }
        }
    }

    fn real_container_tabs_hide_children_dispatch_events_and_render() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
        session.execute("vba.importForm", json!({"source":include_str!("../../../examples/vba/ContainerDemo.frm")})).unwrap();
        session.execute("vba.run", json!({"name":"ContainerDemo.Abrir"})).unwrap();
        let app = SheetApp::new(session, Default::default());
        let mut h = Harness::builder().with_size(vec2(1100.0, 760.0)).wgpu().build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        h.check_accessibility();
        let uid = h.state().session.active().unwrap().uid;
        let area = h.ctx.memory(|m| m.area_rect(egui::Id::unique(("vba_form", uid, "ContainerDemo")))).unwrap();
        assert!(area.height() >= 420.0);
        assert!(h.query_by_role_and_label(egui::Role::Button, "Adicionar produto").is_some());
        assert!(h.query_by_role_and_label(egui::Role::Button, "Confirmar pedido").is_none());
        h.get_by_role_and_label(egui::Role::Tab, "Resumo").click();
        h.run_steps(4);
        assert!(h.query_by_role_and_label(egui::Role::Button, "Adicionar produto").is_none());
        h.get_by_role_and_label(egui::Role::Button, "Confirmar pedido").click();
        h.run_steps(4);
        let sheet = &h.state().session.active().unwrap().wb.sheets[0];
        assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(0, 0)), gridcraft_engine::core::Value::Number(1.));
        assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(2, 0)), gridcraft_engine::core::Value::text("Pedido confirmado"));
        if let Some(dir) = std::env::var_os("GRIDCRAFT_CONTAINERS_SNAPSHOTS") {
            std::fs::create_dir_all(&dir).unwrap();
            h.render().unwrap().save(std::path::Path::new(&dir).join("UserForms-Containers-v18.png")).unwrap();
        }
    }
    fn harness(kind: &str, name: &str) -> Harness<'static, Control> {
        let mut form = vba::Form::parse(&format!("Begin VB.UserForm Test\n Begin MSForms.{kind} {name}\n End\nEnd")).unwrap();
        let mut control = form.controls.remove(0);
        control.width = 280.0;
        control.height = 120.0;
        control.list.access(kind == "ComboBox", "set", "list", &[], &json!([["same"], ["same"]]), 4 << 20).unwrap();
        Harness::builder().with_size(vec2(360.0, 180.0)).build_ui_state(
            |ui, control: &mut Control| {
                let rect = Rect::from_min_size(ui.min_rect().min, vec2(control.width, control.height));
                let _ = draw_control(ui, rect, 1, "Test", control, Language::En);
            },
            control,
        )
    }
    #[test]
    fn workbench_inputs_keep_accessible_names_when_import_is_expanded() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.vba_ui.open = true;
        let mut harness = Harness::builder().with_size(vec2(1200.0, 1000.0)).build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                workbench(app, ui.ctx())
            },
            app,
        );
        harness.run_steps(3);
        harness.check_accessibility();
        assert!(harness.query_by_role_and_label(egui::Role::TextInput, "Macro").is_some());
        assert!(harness.query_by_role_and_label(egui::Role::TextInput, "Module").is_some());
        assert!(harness.query_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").is_some());
        harness.get_by_label("Import forms").click();
        harness.run_steps(3);
        harness.check_accessibility();
        assert!(harness.query_by_role_and_label(egui::Role::MultilineTextInput, "UserForm source").is_some());
        #[cfg(not(target_arch = "wasm32"))]
        {
            harness.get_by_label("Permissions").click();
            harness.run_steps(3);
            harness.get_by_label("ADO / SQLite database").click();
            harness.run_steps(3);
            harness.check_accessibility();
            harness.get_by_role_and_label(egui::Role::TextInput, "Database path").focus();
            harness.input_mut().events.push(egui::Event::Text(":memory:".into()));
            harness.run_steps(3);
            harness.get_by_label("Authorize database").click();
            harness.run_steps(3);
            assert_eq!(harness.state_mut().session.execute("vba.databaseStatus", json!({})).unwrap()["configured"], true);
            harness.get_by_label("Revoke").click();
            harness.run_steps(3);
            assert_eq!(harness.state_mut().session.execute("vba.databaseStatus", json!({})).unwrap()["configured"], false);
            harness.get_by_label("ADO / SQLite database").click();
            harness.run_steps(3);
            harness.get_by_label("Windows COM automation").click();
            harness.run_steps(3);
            harness.check_accessibility();
            assert!(harness.query_by_role_and_label(egui::Role::TextInput, "COM ProgIDs (comma separated)").is_some());
            harness.get_by_label("Revoke COM").click();
            harness.run_steps(3);
            assert_eq!(harness.state_mut().session.execute("vba.comStatus", json!({})).unwrap()["enabled"], false);
        }
    }
    #[test]
    fn editable_combo_accepts_text_and_list_only_style_hides_the_editor() {
        let mut combo = harness("ComboBox", "Category");
        combo.run_steps(3);
        combo.get_by_role_and_label(egui::Role::TextInput, "Category").focus();
        combo.input_mut().events.push(egui::Event::Text("Custom".into()));
        combo.run_steps(3);
        combo.check_accessibility();
        assert_eq!(combo.state().list.value(), json!("Custom"));
        combo.state_mut().list.access(true, "set", "style", &[], &json!(2), 4 << 20).unwrap();
        combo.run_steps(3);
        assert!(combo.query_by_role_and_label(egui::Role::TextInput, "Category").is_none());
        assert!(combo.query_by_role_and_label(egui::Role::ComboBox, "Category").is_some());
    }
    #[test]
    fn combo_is_named_and_duplicate_list_rows_are_individually_accessible() {
        let mut combo = harness("ComboBox", "Category");
        combo.run_steps(3);
        combo.check_accessibility();
        assert!(combo.query_by_role_and_label(egui::Role::ComboBox, "Category").is_some());
        let mut list = harness("ListBox", "Catalog");
        list.run_steps(3);
        list.check_accessibility();
        list.get_by_role_and_label(egui::Role::ListBoxOption, "Catalog row 2: same").click();
        list.run_steps(3);
        assert_eq!(list.state().list.index, 1);
        assert_eq!(list.state().list.selected, std::collections::BTreeSet::from([1]));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    tests::runtime_cases(out);
    editor::runtime_cases(out);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn live_vba_runtime_regressions() {
    let mut cases = Vec::new();
    runtime_cases(&mut cases);
    let result = crate::vba_runtime_tests::run(cases).expect("invalid VBA test configuration");
    assert!(!result.has_failed(), "VBA UI runtime cases failed; see the individual results above");
}
