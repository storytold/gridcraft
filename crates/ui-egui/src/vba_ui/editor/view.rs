//! Original GridCraft chrome arranged around familiar project/code/properties/output regions.
use super::{Action, Draft, Kind, MAX_SOURCE, Page, Snapshot};
use crate::icons::{self, Icon};
use crate::{
    code_editor::{self, FieldOptions, Lang},
    theme::{self, Tokens},
};
use egui::{Align2, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use serde_json::json;

fn glyph(ui: &mut Ui, icon: Icon) {
    let (rect, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
    icons::paint(ui.painter(), rect, icon, Tokens::get(ui.ctx()).accent);
}

pub(super) fn draft_procedures(text: &str) -> Vec<(String, u32)> {
    let mut result = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace().peekable();
        while words.peek().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "private" | "public" | "friend" | "static")) {
            words.next();
        }
        match words.next().map(str::to_ascii_lowercase).as_deref() {
            Some("function" | "sub") => {}
            Some("property") if words.next().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "get" | "let" | "set")) => {}
            _ => continue,
        }
        if let Some(name) = words.next().and_then(|w| w.split('(').next()).filter(|n| !n.is_empty()) {
            result.push((name.to_owned(), (i + 1) as u32));
        }
    }
    result
}

fn label(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.header_bg).inner_margin(vec2(7.0, 5.0)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(text).strong().color(t.header_text));
    });
}

pub(super) fn show(ctx: &egui::Context, draft: &mut Draft, snap: &Snapshot, open: &mut bool, action: &mut Option<Action>) {
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let maximized = draft.maximized;
    let mut close = false;
    super::debugger::shortcuts(ctx, draft, snap, action);
    let window = egui::Window::new(snap.language.tr("VBA Editor"))
        // Separate area identities retain the floating window's size when returning from maximized.
        .id(egui::Id::unique(if maximized { "vba_workbench_full" } else { "vba_workbench" }))
        .open(open)
        .collapsible(false)
        .title_bar(!maximized);
    let window = if maximized {
        window.fixed_rect(screen).movable(false).resizable(false).frame(egui::Frame::NONE.fill(t.window).inner_margin(egui::Margin::symmetric(6, 0)))
    } else {
        window
            .default_pos(screen.min + vec2(18.0, 18.0))
            .default_size(vec2((screen.width() - 36.0).max(640.0), (screen.height() - 70.0).max(440.0)))
            .min_size(vec2(600.0, 400.0))
    };
    window.show(ctx, |ui| {
        if maximized {
            super::chrome::title_bar(ui, draft, snap, &mut close);
        }
        super::chrome::menus(ui, draft, snap, action);
        super::chrome::toolbar(ui, draft, snap, action, &mut close);
        #[cfg(not(target_arch = "wasm32"))]
        super::recovery::banner(ui, draft, snap, action);
        ui.separator();
        egui::Panel::bottom(("vba_status", snap.uid))
            .exact_size(24.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(t.status_bar).inner_margin(vec2(9.0, 3.0)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    glyph(ui, Icon::Script);
                    ui.label(&snap.title);
                    if let Some(b) = draft.active() {
                        ui.separator();
                        ui.label(&b.name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.strong("VBA");
                            ui.separator();
                            ui.monospace(format!("{} {}, {}", snap.language.tr("Line"), b.position.0, b.position.1));
                        });
                    }
                });
            });
        egui::Panel::left(("vba_rail", snap.uid))
            .exact_size(41.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(t.ribbon).inner_margin(7.0))
            .show(ui, |ui| super::chrome::rail(ui, draft, snap));
        let frame = egui::Frame::NONE.fill(t.window).inner_margin(6.0);
        if draft.explorer {
            let max_width = (ui.available_width() * 0.48).max(170.0);
            egui::Panel::left(("vba_explorer", snap.uid)).default_size(275.0).min_size(170.0).max_size(max_width).frame(frame).show(ui, |ui| {
                if draft.properties {
                    egui::Panel::bottom(("vba_properties", snap.uid))
                        .default_size(if draft.page == Page::Design { 320.0 } else { 240.0 })
                        .min_size(if draft.page == Page::Design { 260.0 } else { 100.0 })
                        .max_size((ui.available_height() * 0.65).max(if draft.page == Page::Design { 260.0 } else { 100.0 }))
                        .frame(frame)
                        .show(ui, |ui| properties(ui, draft, snap));
                }
                egui::CentralPanel::no_frame().show(ui, |ui| explorer(ui, draft, snap, action));
            });
        }
        if draft.console {
            egui::Panel::bottom(("vba_output", snap.uid))
                .default_size(if super::debugger::paused(snap) { 260.0 } else { 235.0 })
                .min_size(75.0)
                .max_size((ui.available_height() * 0.5).max(75.0))
                .frame(frame)
                .show(ui, |ui| output(ui, draft, snap, action));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| center(ui, draft, snap, action));
    });
    if close {
        // Hiding the editor leaves per-document drafts intact, just like its floating close button.
        *open = false;
    }
}

fn explorer(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    label(ui, l.tr("Project Explorer"));
    egui::ScrollArea::both().id_salt(("vba_tree", snap.uid)).auto_shrink([false, false]).show(ui, |ui| {
        for (uid, title) in &snap.documents {
            let heading = format!("VBAProject ({title})");
            egui::CollapsingHeader::new(&heading).id_salt(("project", uid)).default_open(*uid == snap.uid).show(ui, |ui| {
                if *uid != snap.uid {
                    if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Activate project"))).clicked() {
                        *action = Some(Action::Switch(*uid));
                    }
                    return;
                }
                egui::CollapsingHeader::new(l.tr("Workbook objects")).default_open(true).show(ui, |ui| {
                    for object in &snap.objects {
                        let selected = draft.active().is_some_and(|b| b.target.as_ref() == Some(&object.target));
                        if ui
                            .horizontal(|ui| {
                                glyph(ui, if object.target == super::Target::Workbook { Icon::Book } else { Icon::Sheet });
                                ui.selectable_label(selected, format!("{} ({})", object.name, object.label))
                            })
                            .inner
                            .clicked()
                        {
                            *action = Some(Action::Open(object.name.clone(), Kind::Document, Some(object.target.clone())));
                        }
                    }
                });
                for (name, kind) in [("Forms", Kind::Class), ("Modules", Kind::Standard), ("Class modules", Kind::Class)] {
                    egui::CollapsingHeader::new(l.tr(name)).id_salt(("group", name)).default_open(true).show(ui, |ui| {
                        let mut count = 0;
                        for module in &draft.modules {
                            let is_form = draft.forms.iter().any(|f| f.name.eq_ignore_ascii_case(&module.name));
                            if module.kind != kind || (name == "Forms") != is_form {
                                continue;
                            }
                            count += 1;
                            let selected = draft.active().is_some_and(|b| b.name.eq_ignore_ascii_case(&module.name));
                            if ui
                                .horizontal(|ui| {
                                    glyph(ui, if is_form { Icon::Button } else { Icon::Script });
                                    ui.selectable_label(selected, &module.name).accessible_name(format!("Open module {}", module.name))
                                })
                                .inner
                                .clicked()
                            {
                                *action = Some(Action::Open(module.name.clone(), kind, None));
                            }
                            if is_form && ui.small_button(l.tr("Design")).accessible_name(format!("Design {}", module.name)).clicked() {
                                *action = Some(Action::OpenDesign(module.name.clone()));
                            }
                        }
                        if count == 0 {
                            ui.weak(if l == crate::i18n::Language::PtBr { "Vazio" } else { l.tr("Empty") });
                        }
                    });
                }
            });
        }
    });
}

fn properties(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot) {
    let l = snap.language;
    label(ui, l.tr("Properties"));
    if draft.page == Page::Design {
        super::design::properties(ui, draft, snap);
        return;
    }
    ui.small(l.tr("Read-only inspection"));
    let pt = l == crate::i18n::Language::PtBr;
    let yes_no = |v: bool| match (pt, v) {
        (true, true) => "Sim",
        (true, false) => "Não",
        (_, true) => l.tr("Yes"),
        _ => l.tr("No"),
    };
    let mut rows = vec![("Project", snap.title.clone())];
    if let Some(buffer) = draft.active() {
        rows.extend([
            ("(Name)", buffer.name.clone()),
            (
                "Type",
                if pt {
                    match buffer.kind {
                        Kind::Standard => "Módulo",
                        Kind::Document => "Documento",
                        Kind::Class => "Classe",
                    }
                } else {
                    buffer.kind.as_str()
                }
                .into(),
            ),
            ("Lines", buffer.source.lines().count().to_string()),
            ("Saved", yes_no(!buffer.dirty()).to_owned()),
            ("Conflict", yes_no(buffer.conflict).to_owned()),
        ]);
        if let Some(form) = draft.forms.iter().find(|f| f.name.eq_ignore_ascii_case(&buffer.name)) {
            if let Some(control) = draft.selected_control.and_then(|i| form.controls.get(i)) {
                rows = vec![
                    ("(Name)", control.name.clone()),
                    ("Type", control.kind.clone()),
                    ("Caption", control.caption.clone()),
                    ("Width", control.width.to_string()),
                    ("Height", control.height.to_string()),
                    ("Left", control.left.to_string()),
                    ("Top", control.top.to_string()),
                    ("UserForm", form.name.clone()),
                    ("Project", snap.title.clone()),
                ];
            } else {
                rows = vec![
                    ("(Name)", form.name.clone()),
                    ("Type", "UserForm".into()),
                    ("Caption", form.caption.clone()),
                    ("Width", form.width.to_string()),
                    ("Height", form.height.to_string()),
                    ("Controls", form.controls.len().to_string()),
                    ("Project", snap.title.clone()),
                ];
            }
        }
    }
    egui::ScrollArea::both().id_salt(("props_scroll", snap.uid)).auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new(("props_grid", snap.uid)).striped(true).num_columns(2).show(ui, |ui| {
            for (key, value) in rows {
                ui.label(l.tr(key));
                ui.label(value);
                ui.end_row();
            }
        });
    });
}

fn output(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    if super::debugger::panel(ui, draft, snap, action) {
        return;
    }
    ui.horizontal(|ui| {
        ui.strong(l.tr("Output"));
        ui.weak(l.tr("Commands and execution results"));
        if ui.small_button(l.tr("Clear")).clicked() {
            draft.output.clear();
        }
    });
    ui.separator();
    egui::ScrollArea::both().id_salt(("output_scroll", snap.uid)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
        if draft.output.is_empty() {
            ui.weak(l.tr("Ready. Open a module, save and run a macro."));
        }
        for entry in &draft.output {
            ui.add(egui::Label::new(RichText::new(entry).monospace()).selectable(true));
        }
    });
}

fn center(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    match draft.page {
        Page::Code => code(ui, draft, snap, action),
        Page::Browser => super::intelligence::browser(ui, draft, snap),
        Page::Form => preview(ui, draft, snap),
        Page::Design => super::design::show(ui, draft, snap, action),
        Page::Import => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                ui.label(l.tr("Import UserForm files"));
                ui.horizontal(|ui| {
                    let label = ui.label(l.tr("FRM path"));
                    ui.add(egui::TextEdit::singleline(&mut draft.import_frm).char_limit(4096).desired_width(400.0)).labelled_by(label.id);
                });
                ui.horizontal(|ui| {
                    let label = ui.label(l.tr("FRX path"));
                    ui.add(egui::TextEdit::singleline(&mut draft.import_frx).char_limit(4096).desired_width(400.0)).labelled_by(label.id);
                });
                ui.weak(l.tr("Enter explicit paths. FRX is optional for text forms. Importing does not enable macros."));
                if ui.add_enabled(!snap.busy && !draft.import_frm.trim().is_empty(), egui::Button::new(l.tr("Import files"))).clicked() {
                    *action = Some(Action::ImportFiles);
                }
                ui.separator();
            }
            ui.label(l.tr("Paste the text form definition and its VBA code."));
            let text = ui.label(l.tr("UserForm source"));
            egui::ScrollArea::vertical().id_salt("form_import").max_height((ui.available_height() - 65.0).max(50.0)).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut draft.designer).code_editor().desired_width(f32::INFINITY).desired_rows(16).char_limit(MAX_SOURCE),
                )
                .labelled_by(text.id);
            });
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Import UserForm"))).clicked() {
                *action = Some(Action::Command("vba.importForm", json!({"source":draft.designer})));
            }
            ui.small(l.tr("Binary designer editing and other FRX resource formats remain unsupported."));
        }
        Page::Permissions => permissions(ui, draft, snap, action),
        Page::Help => {
            ui.heading(l.tr("Editor capabilities"));
            ui.label(l.tr("Project navigation, module tabs, source editing, saving, execution and read-only form inspection are available."));
            ui.label(l.tr("Text UserForms have a visual designer. The debugger supports breakpoints, stepping and live variable previews. Binary designer editing remains incomplete."));
            ui.label(l.tr("Saving a module updates the workbook in memory. Save the workbook as XLSM to keep it on disk."));
        }
    }
}

fn code(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    let mut close = None;
    egui::ScrollArea::horizontal().id_salt(("module_tabs", snap.uid)).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (i, buffer) in draft.buffers.iter().enumerate() {
                let t = Tokens::get(ui.ctx());
                let ext = match buffer.kind {
                    Kind::Standard => "bas",
                    Kind::Class if draft.forms.iter().any(|f| f.name.eq_ignore_ascii_case(&buffer.name)) => "frm",
                    _ => "cls",
                };
                let title = format!("{}.{}{}", buffer.name, ext, if buffer.dirty() { " •" } else { "" });
                let active = i == draft.active;
                let tab = ui
                    .add(
                        egui::Button::new(RichText::new(title).color(if active { t.text } else { t.text_dim }))
                            .fill(if active { t.tab_active } else { t.tab_bar })
                            .min_size(vec2(65.0, 28.0)),
                    )
                    .accessible_name(&buffer.name);
                if active {
                    ui.painter().line_segment([tab.rect.left_top(), tab.rect.right_top()], Stroke::new(2.0, t.accent));
                }
                if tab.clicked() {
                    draft.active = i;
                    draft.selected_control = None;
                }
                if ui.add_enabled(!snap.busy, egui::Button::new("×").small()).accessible_name(format!("Close {}", buffer.name)).clicked() {
                    if buffer.dirty() {
                        draft.pending_close = Some(buffer.key);
                    } else {
                        close = Some(i);
                    }
                }
            }
        });
    });
    if let Some(key) = draft.pending_close
        && let Some((index, buffer)) = draft.buffers.iter().enumerate().find(|(_, b)| b.key == key)
    {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} {}?", l.tr("Discard unsaved changes to"), buffer.name));
            if ui.button(l.tr("Discard and close")).clicked() {
                close = Some(index);
                draft.pending_close = None;
            }
            if ui.button(l.tr("Keep editing")).clicked() {
                draft.pending_close = None;
            }
        });
    }
    if let Some(i) = close {
        if i == draft.active {
            draft.selected_control = None;
        }
        draft.buffers.remove(i);
        draft.active = if i < draft.active { draft.active.saturating_sub(1) } else { draft.active.min(draft.buffers.len().saturating_sub(1)) };
    }
    if draft.pending_reload != draft.active().map(|b| b.key) {
        draft.pending_reload = None;
    }
    if draft.pending_reload.is_some() {
        ui.horizontal_wrapped(|ui| {
            if ui.button(l.tr("Discard draft and reload")).clicked() {
                *action = Some(Action::Reload);
            }
            if ui.button(l.tr("Keep editing")).clicked() {
                draft.pending_reload = None;
            }
        });
    }
    let metadata = draft.active().and_then(|b| draft.modules.iter().find(|m| m.name.eq_ignore_ascii_case(&b.name))).cloned();
    let clean = draft.active().is_some_and(|b| !b.dirty() && !b.conflict);
    let current = draft.active().and_then(|b| super::debugger::current(draft, snap, &b.name));
    let points: Vec<u32> = draft
        .active()
        .map(|b| draft.breakpoints.iter().filter(|(m, _)| m.eq_ignore_ascii_case(&b.name)).map(|(_, l)| *l).collect())
        .unwrap_or_default();
    let mut toggle = None;
    let modules = &draft.modules;
    let Some(buffer) = draft.buffers.get_mut(draft.active) else {
        ui.label(l.tr("Open a module from Project Explorer."));
        return;
    };
    ui.horizontal_wrapped(|ui| {
        let width = ((ui.available_width() - 126.0) * 0.5).clamp(100.0, 470.0);
        if buffer.saved.is_none() && buffer.target.is_none() {
            let text = ui.label(l.tr("Module"));
            ui.add_enabled(!snap.busy, egui::TextEdit::singleline(&mut buffer.name).desired_width((width - 60.0).max(60.0)).char_limit(31))
                .labelled_by(text.id);
        } else {
            egui::ComboBox::from_id_salt(("vba_module", snap.uid))
                .width(width)
                .selected_text(&buffer.name)
                .show_ui(ui, |ui| {
                    for m in modules.iter().filter(|m| m.kind != Kind::Document) {
                        if ui.selectable_label(m.name.eq_ignore_ascii_case(&buffer.name), &m.name).clicked() {
                            *action = Some(Action::Open(m.name.clone(), m.kind, None));
                        }
                    }
                    for o in &snap.objects {
                        if ui.selectable_label(buffer.target.as_ref() == Some(&o.target), &o.name).clicked() {
                            *action = Some(Action::Open(o.name.clone(), Kind::Document, Some(o.target.clone())));
                        }
                    }
                })
                .response
                .accessible_name(l.tr("Module"));
        }
        let draft_names;
        let names = if let Some(m) = metadata.as_ref().filter(|_| clean) {
            &m.procedures
        } else {
            draft_names = draft_procedures(&buffer.source);
            &draft_names
        };
        let here = names.iter().rev().find(|(_, line)| *line as usize <= buffer.position.0);
        egui::ComboBox::from_id_salt(("vba_procedure", snap.uid, buffer.key))
            .width(width)
            .selected_text(here.map_or(l.tr("Procedure"), |(name, _)| name.as_str()))
            .show_ui(ui, |ui| {
                for (name, line) in names {
                    if ui.selectable_label(here.is_some_and(|p| p.1 == *line), name).clicked() {
                        buffer.caret = Some(super::debugger::line_start(&buffer.source, *line as usize));
                    }
                }
            })
            .response
            .accessible_name(l.tr("Go to procedure"));
        if ui
            .add_enabled(!snap.busy, egui::Button::new("Aa"))
            .accessible_name(l.tr("Complete code"))
            .on_hover_text(format!("{} · Ctrl+Space", l.tr("Complete code")))
            .clicked()
        {
            buffer.completion.force = true;
        }
        if ui
            .add_enabled(!snap.busy, egui::Button::new("( )"))
            .accessible_name(l.tr("Parameter help"))
            .on_hover_text(format!("{} · Ctrl+Shift+Space", l.tr("Parameter help")))
            .clicked()
        {
            super::intelligence::request_parameters(buffer);
        }
        if ui
            .add_enabled(!snap.busy && buffer.saved.is_some(), egui::Button::new("↺"))
            .accessible_name(l.tr("Reload saved source"))
            .on_hover_text(l.tr("Reload saved source"))
            .clicked()
        {
            draft.pending_reload = Some(buffer.key);
        }
    });
    if buffer.conflict {
        ui.colored_label(Tokens::get(ui.ctx()).danger, l.tr("External changes detected. Copy your draft before refreshing/reopening."));
    }
    let height = (ui.available_height() - 27.0).max(50.0);
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.input_bg).stroke(Stroke::new(1.0, t.input_border)).inner_margin(8.0).show(ui, |ui| {
        ui.set_min_height(height);
        let mut options = FieldOptions::new(Lang::Vba);
        options.width = ui.available_width();
        options.max_height = height;
        options.interactive = !snap.busy || super::debugger::paused(snap);
        options.read_only = snap.busy;
        options.name = l.tr("VBA source");
        options.caret = buffer.caret.take();
        options.gutter = Some(code_editor::Gutter {
            breakpoints: &points,
            executable: metadata.as_ref().map(|m| m.executable.as_slice()).unwrap_or_default(),
            current,
            enabled: clean && (!snap.busy || super::debugger::paused(snap)),
            label: l.tr("Toggle breakpoint at line"),
        });
        let source_id=egui::Id::unique(("vba_source",snap.uid,buffer.key));
        if buffer.completion.force||super::intelligence::parameters_requested(buffer){ui.memory_mut(|m|m.request_focus(source_id));}
        let completion_open=buffer.completion.open;
        options.keep_escape=completion_open||super::intelligence::parameters_open(buffer);
        let parameters_open=super::intelligence::parameters_open(buffer);
        let stop=|e:&egui::Event|matches!(e,egui::Event::Key{key,pressed:true,modifiers,..} if (*key==egui::Key::Space&&(modifiers.ctrl||modifiers.command)) || parameters_open&&*key==egui::Key::Escape || completion_open&&matches!(key,egui::Key::ArrowDown|egui::Key::ArrowUp|egui::Key::Enter|egui::Key::Tab|egui::Key::Escape));
        options.stop=&stop;
        let out = code_editor::code_field(ui, source_id, &mut buffer.source, &options);
        super::intelligence::complete(ui,buffer,modules,&out,source_id,snap);
        super::intelligence::parameter_help(ui,buffer,modules,&out,source_id,snap,completion_open);
        toggle = out.breakpoint;
        buffer.position =
            buffer.source.chars().take(out.selection.0).fold((1, 1), |(row, col), ch| if ch == '\n' { (row + 1, 1) } else { (row, col + 1) });
    });
    let module_name = buffer.name.to_ascii_lowercase();
    if buffer.source.len() > MAX_SOURCE {
        ui.colored_label(t.danger, l.tr("Source exceeds 1 MiB; saving is disabled until it is shortened."));
    }
    if let Some(line) = toggle {
        let point = (module_name, line);
        if !draft.breakpoints.remove(&point) && draft.breakpoints.len() < 256 {
            draft.breakpoints.insert(point);
        }
    }
}

fn preview(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot) {
    let l = snap.language;
    ui.label(l.tr("Read-only form preview. Select a control to inspect its properties."));
    let mut selected = draft.selected_control;
    let Some(form) = draft.active().and_then(|b| draft.forms.iter().find(|f| f.name.eq_ignore_ascii_case(&b.name))) else {
        ui.label(l.tr("Select a UserForm in Project Explorer. Text forms can be edited on the Form designer page."));
        return;
    };
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::both().id_salt(("preview", snap.uid)).auto_shrink([false, false]).show(ui, |ui| {
        let (area, _) = ui.allocate_exact_size(vec2(form.width.max(120.0) + 24.0, form.height.max(80.0) + 50.0), Sense::hover());
        let canvas = area.shrink(8.0);
        let origin = canvas.min + vec2(8.0, 30.0);
        ui.painter().rect_filled(area, 0.0, t.desk);
        ui.painter().rect_filled(canvas, 2.0, t.window);
        ui.painter().text(canvas.min + vec2(8.0, 6.0), Align2::LEFT_TOP, &form.caption, theme::ui_font(13.0), t.text);
        for (i, control) in form.controls.iter().enumerate() {
            let Some(([left, top, width, height], _, _, visible)) = form.placement(i) else { continue };
            if !visible || control.kind == "Page" {
                continue;
            }
            let rect = Rect::from_min_size(origin + vec2(left, top), vec2(width.max(1.0), height.max(1.0))).intersect(canvas);
            if !rect.is_positive() {
                continue;
            }
            let fill = if control.kind == "CommandButton" { t.ribbon } else { t.input_bg };
            ui.painter().rect_filled(rect, 1.0, fill);
            ui.painter().rect_stroke(
                rect,
                1.0,
                Stroke::new(if selected == Some(i) { 2.0 } else { 1.0 }, if selected == Some(i) { t.accent } else { t.input_border }),
                StrokeKind::Inside,
            );
            let text = if control.caption.is_empty() { control.name.as_str() } else { control.caption.as_str() };
            let painter = ui.painter().with_clip_rect(rect.shrink(3.0));
            painter.text(rect.min + vec2(4.0, 4.0), Align2::LEFT_TOP, text, FontId::proportional(12.0), t.text);
            if ui
                .interact(rect, egui::Id::unique(("inspect_control", snap.uid, &form.name, &control.name)), Sense::click())
                .accessible_name(format!("Inspect {}", control.name))
                .clicked()
            {
                selected = Some(i);
            }
        }
    });
    draft.selected_control = selected;
}

fn permissions(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    #[cfg(target_arch = "wasm32")]
    let _ = (&draft, &action);
    egui::ScrollArea::vertical().id_salt("vba_permissions").show(ui, |ui| {
        #[cfg(not(target_arch = "wasm32"))]
        ui.add_enabled_ui(!snap.busy, |ui| {
            ui.collapsing(l.tr("Binary data file"), |ui| {
                let label = ui.label(l.tr("Authorized file path"));
                ui.add(egui::TextEdit::singleline(&mut draft.file_path).char_limit(4096)).labelled_by(label.id);
                ui.checkbox(&mut draft.file_write, l.tr("Allow writes"));
                ui.checkbox(&mut draft.file_create, l.tr("Create if missing"));
                ui.label(l.tr("File writes are outside worksheet Undo. Only this file is authorized."));
                ui.horizontal(|ui| {
                    if ui.button(l.tr("Authorize file")).clicked() {
                        *action = Some(Action::Command(
                            "vba.files",
                            json!({"path":draft.file_path,"writable":draft.file_write,"create":draft.file_create}),
                        ));
                    }
                    if ui.button(l.tr("Revoke file")).clicked() {
                        *action = Some(Action::Command("vba.files", json!({"path":null})));
                    }
                });
            });
            ui.collapsing(l.tr("ADO / SQLite database"), |ui| {
                let text = ui.label(l.tr("Database path"));
                ui.add(egui::TextEdit::singleline(&mut draft.database).char_limit(4096)).labelled_by(text.id);
                ui.checkbox(&mut draft.database_write, l.tr("Allow writes"));
                ui.checkbox(&mut draft.database_create, l.tr("Create if missing"));
                ui.label(l.tr("Authorization resets the VBA runtime. Committed SQL changes are outside worksheet Undo."));
                ui.horizontal(|ui| {
                    if ui.button(l.tr("Authorize database")).clicked() {
                        *action = Some(Action::Command(
                            "vba.database",
                            json!({"path":draft.database,"writable":draft.database_write,"create":draft.database_create}),
                        ));
                    }
                    if ui.button(l.tr("Revoke")).clicked() {
                        *action = Some(Action::Command("vba.database", json!({"path":null})));
                    }
                });
            });
            ui.collapsing(l.tr("Windows COM automation"), |ui| {
                let text = ui.label(l.tr("COM ProgIDs (comma separated)"));
                ui.add(egui::TextEdit::singleline(&mut draft.com_progids).char_limit(4096)).labelled_by(text.id);
                ui.label(l.tr("Objects use your local Windows permissions. External effects are outside worksheet Undo."));
                ui.horizontal(|ui| {
                    if ui.button(l.tr("Authorize COM")).clicked() {
                        let ids = draft.com_progids.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>();
                        *action = Some(Action::Command("vba.com", json!({"progIds":ids})));
                    }
                    if ui.button(l.tr("Revoke COM")).clicked() {
                        *action = Some(Action::Command("vba.com", json!({"progIds":[]})));
                    }
                });
            });
        });
        #[cfg(target_arch = "wasm32")]
        ui.label(l.tr("Native VBA execution, databases and COM require the desktop application."));
    });
}
