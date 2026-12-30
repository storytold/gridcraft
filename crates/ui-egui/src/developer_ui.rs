//! The Developer tab: macros run by a macro add-in (VBA). It shows once an add-in that runs
//! macros is loaded (`"macros": {"language": "VBA"}` in its manifest), with Visual Basic (the
//! workbook's code modules in an editor), Macros (list, run, edit, create, delete), Record Macro,
//! Macro Security and Add-ins. Everything goes through the `developer.*` commands; the add-in
//! owns the language, GridCraft the interface. A workbook with macros opens with them disabled
//! and a message bar to enable them (Macro Security: prompt).
//!
//! The workbook's own ribbon buttons (Developer › Ribbon Buttons, `developer.*RibbonButton`) run
//! its macros. They show on the tab they name, a built-in one or their own, whether or not a
//! macro add-in is loaded (without one, a click says to install one), and are saved with the
//! workbook so Excel shows them too.

use egui::{RichText, Ui, vec2};
use serde_json::{Value as Json, json};

use gridcraft_engine::model::RibbonGroup;

use crate::SheetApp;
use crate::icons::Icon;
use crate::widgets::{big_button, small_button};

/// A workbook ribbon's tabs: each tab's name and its groups.
type RibbonTabs = std::rc::Rc<Vec<(String, Vec<RibbonGroup>)>>;
/// A workbook ribbon as read: its tabs and whether they're editable.
type RibbonRead = (RibbonTabs, bool);
/// The remembered ribbon: (workbook uid, workbook pointer, tabs, editable).
type BookRibbon = (u64, usize, RibbonTabs, bool);

/// The Developer tab's windows.
#[derive(Default)]
pub struct DevState {
    pub macros: Option<MacrosWindow>,
    pub editor: Option<Editor>,
    /// Editors of other workbooks, with their unsaved module drafts, parked while another
    /// workbook's editor is shown.
    editors: std::collections::HashMap<u64, Editor>,
    pub confirm_discard_editor: bool,
    pub security: bool,
    pub buttons: Option<ButtonsWindow>,
    /// The workbook's ribbon as last read.
    book: Option<BookRibbon>,
    /// Workbooks whose "macros disabled" bar was shown (once per workbook).
    notice_seen: std::collections::HashSet<u64>,
}

#[derive(Default)]
pub struct MacrosWindow {
    /// The workbook the list was read from.
    pub doc: Option<u64>,
    pub list: Vec<Json>,
    pub selected: usize,
    pub new_name: String,
    pub error: Option<String>,
}

/// Developer › Ribbon Buttons: the workbook's buttons, and the form adding one.
#[derive(Default)]
pub struct ButtonsWindow {
    /// The workbook the macro list was read from.
    pub doc: Option<u64>,
    /// Each macro's name and the add-in it belongs to.
    pub macros: Vec<(String, Option<String>)>,
    pub macro_name: String,
    /// The add-in of the selected macro, handed to the button so it runs the same add-in's code.
    pub plugin: Option<String>,
    pub label: String,
    pub tab: String,
    pub group: String,
    pub image: String,
    pub small: bool,
    pub error: Option<String>,
}

/// One code module: its name, kind, the editor's text for it, and whether that text is unsaved.
#[derive(Default)]
pub struct Module {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub dirty: bool,
}

#[derive(Default)]
pub struct Editor {
    /// The workbook whose modules were loaded into this editor.
    pub doc: Option<u64>,
    /// Whether `developer.modules` returned successfully for this workbook.
    pub loaded: bool,
    /// The macro add-in whose modules are shown and saved; `None` before the first load.
    pub plugin: Option<String>,
    pub modules: Vec<Module>,
    pub current: usize,
    pub text: String,
    /// Whether `text` holds edits not yet saved to the workbook.
    pub dirty: bool,
    pub error: Option<String>,
    pub new_module: String,
}

impl Editor {
    /// Whether any module holds unsaved edits.
    fn has_drafts(&self) -> bool {
        self.dirty || self.modules.iter().any(|m| m.dirty)
    }

    /// Shows module `i`, leaving the current module's text (and whether it is unsaved) with it.
    fn select(&mut self, i: usize) {
        if i == self.current || i >= self.modules.len() {
            return;
        }
        if let Some(m) = self.modules.get_mut(self.current) {
            m.source = self.text.clone();
            m.dirty = self.dirty;
        }
        self.current = i;
        let m = &self.modules[i];
        self.text = m.source.clone();
        self.dirty = m.dirty;
    }

    /// Adds a module already saved into the workbook and shows it, keeping the previous module's
    /// unsaved text with that module instead of dropping it or marking the new one dirty.
    fn insert_module(&mut self, name: String, source: String) {
        if let Some(m) = self.modules.get_mut(self.current) {
            m.source = self.text.clone();
            m.dirty = self.dirty;
        }
        self.current = self.modules.len();
        self.text = source.clone();
        self.dirty = false;
        self.modules.push(Module { name, kind: "standard".into(), source, dirty: false });
    }
}

/// Whether the Developer tab shows: an add-in that runs macros is loaded.
pub fn visible() -> bool {
    !gridcraft_engine::plugin::macro_plugins().is_empty()
}

fn language() -> String {
    gridcraft_engine::plugin::macro_plugins().into_iter().next().map(|(_, l)| l).unwrap_or_else(|| "VBA".into())
}

/// Adds the macro add-in to command params when one is selected.
fn plugin_params(mut params: Json, plugin: Option<&str>) -> Json {
    if let Some(plugin) = plugin.filter(|p| !p.is_empty()) {
        params["plugin"] = json!(plugin);
    }
    params
}

/// A macro's row label: its name and the add-in it belongs to, so two add-ins with the same
/// macro name are distinguishable.
fn macro_label(m: &Json) -> String {
    let name = m.get("name").and_then(Json::as_str).unwrap_or("");
    match m.get("plugin").and_then(Json::as_str).filter(|p| !p.is_empty()) {
        Some(plugin) => format!("{name} ({plugin})"),
        None => match m.get("language").and_then(Json::as_str).filter(|l| !l.is_empty()) {
            Some(lang) => format!("{name} ({lang})"),
            None => name.to_string(),
        },
    }
}

/// Whether the active workbook has unsaved module text in its open or parked editor.
fn editor_has_drafts(app: &SheetApp) -> bool {
    app.session.active().is_some_and(|d| workbook_has_drafts(app, d.uid))
}

/// Drafts in the workbook a Stop Recording save will target (the recording's starting workbook,
/// or the active one when recording started before a target was recorded).
fn recording_has_drafts(app: &SheetApp) -> bool {
    let uid = app.session.recording_doc.or_else(|| app.session.active().map(|d| d.uid));
    uid.is_some_and(|uid| workbook_has_drafts(app, uid))
}

/// Whether any Developer window is open.
pub(crate) fn windows_open(app: &SheetApp) -> bool {
    app.dev.editor.is_some() || app.dev.macros.is_some() || app.dev.buttons.is_some() || app.dev.security
}

/// Whether `uid` has unsaved module text in its open or parked editor.
pub(crate) fn workbook_has_drafts(app: &SheetApp, uid: u64) -> bool {
    app.dev.editor.as_ref().is_some_and(|e| e.doc == Some(uid) && e.has_drafts()) || app.dev.editors.get(&uid).is_some_and(Editor::has_drafts)
}

/// Names a painted button for screen readers (and tests).
fn named(resp: egui::Response, label: &str) -> egui::Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp
}

pub fn ribbon(app: &mut SheetApp, ui: &mut Ui) {
    if named(big_button(ui, Icon::Script, "Visual\nBasic", "The workbook's code modules", false), "Visual Basic").clicked() {
        open_editor(app, None, None);
    }
    if named(big_button(ui, Icon::Script, "Macros", "Run, edit or delete a macro", false), app.ui.language.tr("Macros")).clicked() {
        open_macros(app);
    }
    ui.vertical(|ui| {
        let recording = app.session.recording.is_some();
        let label = if recording { "Stop Recording" } else { "Record Macro" };
        if named(small_button(ui, if recording { Icon::Close } else { Icon::Plus }, label, "Record what you do as a macro in Module1", false), label)
            .clicked()
        {
            if recording && recording_has_drafts(app) {
                app.message =
                    Some(("Record Macro".into(), "Save or discard the module edits in the Visual Basic editor before recording a macro.".into()));
            } else {
                match app.session.run("developer.recordMacro", json!({"stop": recording})) {
                    Ok(r) if recording => {
                        let module = r.get("module").and_then(Json::as_str).unwrap_or("Module1").to_string();
                        // The module was saved into the workbook where the recording started; the
                        // editor shows that workbook, not the one that happens to be active now.
                        let doc = r.get("doc").and_then(Json::as_u64);
                        app.after_engine();
                        let mut failure = None;
                        let ready = match doc {
                            Some(uid) => {
                                if app.session.active().map(|d| d.uid) != Some(uid) {
                                    if let Some(wid) = app.session.doc_window(uid) {
                                        // Dispatch through the registered window command so its
                                        // draft-settlement path runs; only open the editor if the
                                        // recording workbook is active afterwards.
                                        if let Err(e) = app.run("window.activate", json!({"window": wid})) {
                                            failure =
                                                Some(format!("The macro was saved in another workbook, but its window couldn't be activated: {e}"));
                                        }
                                    } else {
                                        failure = Some("The macro was saved in another workbook that has no open window.".into());
                                    }
                                }
                                let active = app.session.active().map(|d| d.uid) == Some(uid);
                                if !active && failure.is_none() {
                                    failure = Some("The macro was saved in another workbook, but its window could not be activated.".into());
                                }
                                active
                            }
                            None => true,
                        };
                        if let Some(message) = failure {
                            app.message = Some(("Record Macro".into(), message));
                        }
                        if ready {
                            open_editor(app, Some(&module), None);
                        }
                    }
                    Ok(_) => app.after_engine(),
                    Err(e) => app.message = Some(("Record Macro".into(), e)),
                }
            }
        }
        if named(small_button(ui, Icon::Check, "Macro Security", "Which workbooks' macros may run", false), app.ui.language.tr("Macro Security"))
            .clicked()
        {
            app.dev.security = true;
        }
    });
    if named(
        big_button(ui, Icon::Plus, "Ribbon\nButtons", "Buttons on the ribbon that run this workbook's macros", false),
        app.ui.language.tr("Ribbon Buttons"),
    )
    .clicked()
    {
        open_buttons(app, None, None);
    }
    crate::ribbon::sep(ui);
    if named(big_button(ui, Icon::Script, "Add-ins", "Plugins and Office add-ins", false), app.ui.language.tr("Add-ins")).clicked() {
        app.open_dialog("addIns", json!({}));
    }
}

/// The workbook's ribbon tabs (GridCraft tab name, groups), read again when the workbook changed.
fn book(app: &mut SheetApp) -> RibbonRead {
    let Some(d) = app.session.active() else { return Default::default() };
    let key = (d.uid, std::sync::Arc::as_ptr(&d.wb) as usize);
    if let Some((uid, ptr, tabs, editable)) = &app.dev.book
        && (*uid, *ptr) == key
    {
        return (tabs.clone(), *editable);
    }
    let (r, editable) = gridcraft_engine::cmd::developer::current_ribbon(&app.session);
    let mut tabs: Vec<(String, Vec<RibbonGroup>)> = Vec::new();
    for t in r.tabs.iter() {
        let name = gridcraft_engine::cmd::developer::tab_name(t);
        match tabs.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some((_, groups)) => groups.extend(t.groups.iter().cloned()),
            None => tabs.push((name, t.groups.clone())),
        }
    }
    let tabs = std::rc::Rc::new(tabs);
    app.dev.book = Some((key.0, key.1, tabs.clone(), editable));
    (tabs, editable)
}

/// The workbook's own tabs (not GridCraft's or a plugin's), for the tab row.
pub fn book_tabs(app: &mut SheetApp, shown: &[&str]) -> Vec<String> {
    book(app).0.iter().map(|(n, _)| n.clone()).filter(|n| !shown.iter().any(|s| s.eq_ignore_ascii_case(n))).collect()
}

/// Whether the workbook has groups on `tab`.
pub fn has_book_groups(app: &mut SheetApp, tab: &str) -> bool {
    book(app).0.iter().any(|(n, g)| n.eq_ignore_ascii_case(tab) && !g.is_empty())
}

/// The picture names offered for a button (Excel's `imageMso` names) and the icon GridCraft draws.
const PICTURES: &[(&str, Icon)] = &[
    ("MacroPlay", Icon::Script),
    ("HappyFace", Icon::Check),
    ("FileSave", Icon::Save),
    ("FilePrint", Icon::Print),
    ("Copy", Icon::Copy),
    ("Paste", Icon::Paste),
    ("Cut", Icon::Cut),
    ("Undo", Icon::Undo),
    ("Redo", Icon::Redo),
];

fn picture(name: Option<&str>) -> Icon {
    let Some(name) = name else { return Icon::Script };
    PICTURES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, i)| *i)
        .or_else(|| crate::plugin_ui::icon_named(name))
        .unwrap_or(Icon::Script)
}

/// Draws the workbook's groups on `tab` (after its own groups, separated when there are any).
pub fn book_ribbon_groups(app: &mut SheetApp, ui: &mut Ui, tab: &str, separate_first: bool) {
    let (tabs, _) = book(app);
    let groups: Vec<&RibbonGroup> = tabs.iter().filter(|(n, _)| n.eq_ignore_ascii_case(tab)).flat_map(|(_, g)| g).collect();
    let mut press = None;
    for (i, g) in groups.iter().enumerate() {
        if separate_first || i > 0 {
            crate::ribbon::sep(ui);
        }
        let mut k = 0;
        while let Some(b) = g.buttons.get(k) {
            let tip = b.screentip.clone().unwrap_or_else(|| format!("Runs {}", b.on_action));
            if b.large {
                if named(big_button(ui, picture(b.image.as_deref()), &b.label, &tip, false), &b.label).clicked() {
                    press = Some(b.id.clone());
                }
                k += 1;
                continue;
            }
            let column: Vec<_> = g.buttons.iter().skip(k).take_while(|b| !b.large).take(3).collect();
            k += column.len();
            ui.vertical(|ui| {
                for b in column {
                    let tip = b.screentip.clone().unwrap_or_else(|| format!("Runs {}", b.on_action));
                    if named(small_button(ui, picture(b.image.as_deref()), &b.label, &tip, false), &b.label).clicked() {
                        press = Some(b.id.clone());
                    }
                }
            });
        }
    }
    if let Some(id) = press {
        if let Err(e) = app.session.run("developer.pressRibbonButton", json!({"id": id})) {
            app.message = Some(("Run Macro".into(), e));
        }
        app.after_engine();
    }
}

/// Opens Developer › Ribbon Buttons, with `macro_name` (and its add-in `plugin`) filled in.
pub fn open_buttons(app: &mut SheetApp, macro_name: Option<&str>, plugin: Option<&str>) {
    let mut w = ButtonsWindow {
        doc: app.session.active().map(|d| d.uid),
        tab: "Macros".into(),
        group: "Macros".into(),
        image: "MacroPlay".into(),
        ..Default::default()
    };
    if let Ok(r) = app.session.run("developer.macros", json!({})) {
        w.macros = r
            .get("macros")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let name = m.get("name").and_then(Json::as_str)?.to_string();
                let plugin = m.get("plugin").and_then(Json::as_str).filter(|p| !p.is_empty()).map(str::to_string);
                Some((name, plugin))
            })
            .collect();
    }
    app.after_engine();
    w.macro_name = macro_name.map(str::to_string).or_else(|| w.macros.first().map(|(name, _)| name.clone())).unwrap_or_default();
    let inferred = w.macros.iter().find(|(name, _)| name == &w.macro_name).and_then(|(_, plugin)| plugin.clone());
    w.plugin = plugin.map(str::to_string).or(inferred);
    app.dev.buttons = Some(w);
}

fn buttons_window(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut w) = app.dev.buttons.take() else { return };
    if w.doc != app.session.active().map(|d| d.uid) {
        // The list belongs to the workbook it was read from; after a switch, close rather
        // than adding B's button from A's retained macro.
        return;
    }
    let mut open = true;
    let mut close = false;
    let (tabs, editable) = book(app);
    let mut remove = None;
    let lang = app.ui.language;
    let buttons_note = lang.tr("Buttons that run this workbook's macros. They are saved with the workbook, and Excel shows them too.").to_string();
    let no_buttons = lang.tr("No buttons yet.").to_string();
    let remove_label = lang.tr("Remove").to_string();
    let new_button = lang.tr("New button").to_string();
    let macro_label = lang.tr("Macro:").to_string();
    let type_name = lang.tr("or type a name: Module1.Go").to_string();
    let label_label = lang.tr("Label:").to_string();
    let macro_name_hint = lang.tr("the macro's name").to_string();
    let tab_label = lang.tr("Tab:").to_string();
    let new_tab_hint = lang.tr("or a new tab's name").to_string();
    let group_label = lang.tr("Group:").to_string();
    let picture_label = lang.tr("Picture:").to_string();
    let small_button = lang.tr("Small button (three to a column)").to_string();
    let add = lang.tr("Add").to_string();
    let close_label = lang.tr("Close").to_string();
    egui::Window::new(app.ui.language.tr("Ribbon Buttons"))
        .id(egui::Id::unique("dev_buttons"))
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.weak(&buttons_note);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_width(440.0);
                egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                    if tabs.iter().all(|(_, g)| g.is_empty()) {
                        ui.weak(&no_buttons);
                    }
                    for (tab, groups) in tabs.iter() {
                        for g in groups {
                            for b in &g.buttons {
                                ui.horizontal(|ui| {
                                    ui.label(format!("{tab} › {} › {}", g.label, b.label));
                                    let runs = match &b.plugin {
                                        Some(plugin) => format!("runs {} ({plugin})", b.on_action),
                                        None => format!("runs {}", b.on_action),
                                    };
                                    ui.weak(runs);
                                    if editable && ui.small_button(&remove_label).clicked() {
                                        remove = Some(b.id.clone());
                                    }
                                });
                            }
                        }
                    }
                });
            });
            if !editable {
                ui.label(RichText::new("This workbook's ribbon came from another program with more than buttons: its buttons run, but GridCraft doesn't change it.").weak());
                if ui.button(&close_label).clicked() {
                    close = true;
                }
                return;
            }
            ui.add_space(4.0);
            ui.strong(&new_button);
            egui::Grid::new("dev_button_form").num_columns(2).spacing(vec2(8.0, 4.0)).show(ui, |ui| {
                ui.label(&macro_label);
                egui::ComboBox::from_id_salt("dev_button_macro").selected_text(w.macro_name.clone()).width(260.0).show_ui(ui, |ui| {
                    for (name, plugin) in &w.macros {
                        let label = match plugin {
                            Some(plugin) => format!("{name} ({plugin})"),
                            None => name.clone(),
                        };
                        let selected = w.macro_name == *name && w.plugin == *plugin;
                        if ui.selectable_label(selected, label).clicked() {
                            w.macro_name = name.clone();
                            w.plugin = plugin.clone();
                        }
                    }
                });
                ui.end_row();
                ui.label("");
                let typed = ui.add(egui::TextEdit::singleline(&mut w.macro_name).hint_text(&type_name).desired_width(260.0));
                if typed.changed() {
                    w.plugin = None;
                }
                ui.end_row();
                ui.label(&label_label);
                ui.add(egui::TextEdit::singleline(&mut w.label).hint_text(&macro_name_hint).desired_width(260.0));
                ui.end_row();
                ui.label(&tab_label);
                egui::ComboBox::from_id_salt("dev_button_tab").selected_text(w.tab.clone()).width(260.0).show_ui(ui, |ui| {
                    for t in ["Macros", "Home", "Insert", "Page Layout", "Formulas", "Data", "Review", "View", "Developer"] {
                        ui.selectable_value(&mut w.tab, t.to_string(), app.ui.language.tr(t));
                    }
                });
                ui.end_row();
                ui.label("");
                ui.add(egui::TextEdit::singleline(&mut w.tab).hint_text(&new_tab_hint).desired_width(260.0));
                ui.end_row();
                ui.label(&group_label);
                ui.add(egui::TextEdit::singleline(&mut w.group).desired_width(260.0));
                ui.end_row();
                ui.label(&picture_label);
                ui.horizontal(|ui| {
                    for (name, icon) in PICTURES {
                        let on = w.image == *name;
                        if crate::widgets::toggle_button(ui, *icon, on, name).clicked() {
                            w.image = name.to_string();
                        }
                    }
                });
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut w.small, &small_button);
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(!w.macro_name.trim().is_empty(), egui::Button::new(&add)).clicked() {
                    let params = plugin_params(
                        json!({"macro": w.macro_name.trim(), "label": w.label.trim(), "tab": w.tab.trim(), "group": w.group.trim(), "image": w.image, "large": !w.small}),
                        w.plugin.as_deref(),
                    );
                    match app.session.run("developer.addRibbonButton", params) {
                        Ok(_) => {
                            w.error = None;
                            w.label.clear();
                        }
                        Err(e) => w.error = Some(e),
                    }
                }
                if ui.button(&close_label).clicked() {
                    close = true;
                }
            });
            if let Some(e) = &w.error {
                ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
            }
        });
    if let Some(id) = remove
        && let Err(e) = app.session.run("developer.removeRibbonButton", json!({"id": id}))
    {
        w.error = Some(e);
    }
    app.after_engine();
    if open && !close {
        app.dev.buttons = Some(w);
    }
}

pub fn open_macros(app: &mut SheetApp) {
    let mut w = MacrosWindow { doc: app.session.active().map(|d| d.uid), ..Default::default() };
    match app.session.run("developer.macros", json!({})) {
        Ok(r) => w.list = r.get("macros").and_then(Json::as_array).cloned().unwrap_or_default(),
        Err(e) => w.error = Some(e),
    }
    app.after_engine();
    app.dev.macros = Some(w);
}

pub fn open_editor(app: &mut SheetApp, module: Option<&str>, plugin: Option<&str>) {
    let uid = app.session.active().map(|d| d.uid);
    let same_plugin = |e: &Editor| plugin.is_none_or(|p| e.plugin.as_deref() == Some(p));
    if app.dev.editor.as_ref().is_some_and(|e| e.doc == uid && e.has_drafts() && !same_plugin(e)) {
        // Another add-in's drafts are in this workbook: keep them rather than taking (and
        // then discarding) the editor for the requested plugin.
        return;
    }
    if app.dev.editor.as_ref().is_some_and(|e| e.doc == uid && e.has_drafts() && same_plugin(e)) {
        // Reopening the editor for the same workbook must not discard its drafts; selecting
        // another module keeps the current one's draft attached to it.
        if let Some(e) = app.dev.editor.as_mut()
            && let Some(name) = module
            && let Some(i) = e.modules.iter().position(|m| m.name == name)
        {
            e.select(i);
        }
        return;
    }
    // Park another workbook's editor (with its drafts) so switching back keeps them; reload a
    // clean editor for this workbook.
    if let Some(prev) = app.dev.editor.take()
        && let Some(doc) = prev.doc
        && Some(doc) != uid
        && prev.has_drafts()
    {
        app.dev.editors.insert(doc, prev);
    }
    if let Some(doc) = uid
        && let Some(mut parked) = app.dev.editors.remove(&doc)
    {
        // A parked editor belongs to the add-in whose module it holds. Opening another
        // add-in's editor must not show (and then save) that add-in's drafts.
        if parked.has_drafts() && !same_plugin(&parked) {
            app.dev.editors.insert(doc, parked);
            return;
        } else {
            if let Some(name) = module
                && let Some(i) = parked.modules.iter().position(|m| m.name == name)
            {
                parked.select(i);
            }
            app.dev.editor = Some(parked);
            return;
        }
    }
    let mut e = Editor { doc: uid, plugin: plugin.map(str::to_string), ..Editor::default() };
    match app.session.run("developer.modules", plugin_params(json!({}), plugin)) {
        Ok(r) => {
            if e.plugin.is_none() {
                e.plugin = r.get("plugin").and_then(Json::as_str).filter(|p| !p.is_empty()).map(str::to_string);
            }
            e.loaded = true;
            e.modules = r
                .get("modules")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .map(|m| {
                    let s = |k: &str| m.get(k).and_then(Json::as_str).unwrap_or("").to_string();
                    Module { name: s("name"), kind: s("kind"), source: s("source"), dirty: false }
                })
                .collect();
        }
        Err(err) => e.error = Some(err),
    }
    app.after_engine();
    if let Some(m) = module {
        e.current = e.modules.iter().position(|module| module.name == m).unwrap_or(0);
    }
    e.text = e.modules.get(e.current).map(|module| module.source.clone()).unwrap_or_default();
    app.dev.editor = Some(e);
}

/// The message bar for a workbook whose macros are disabled (once per workbook).
pub fn notice(app: &mut SheetApp) {
    if app.notice.is_some() || !visible() || app.session.prefs.macro_security != "prompt" {
        return;
    }
    let Some(d) = app.session.active() else { return };
    if d.wb.vba_project.is_none() || d.macros_enabled || app.dev.notice_seen.contains(&d.uid) {
        return;
    }
    app.dev.notice_seen.insert(d.uid);
    app.notice = Some(crate::Notice {
        text: "SECURITY WARNING  Macros have been disabled.".into(),
        kind: crate::NoticeKind::Warning,
        action: Some(("Enable Content".into(), "enableMacros".into())),
    });
}

/// Draws the open Developer windows.
pub fn windows(app: &mut SheetApp, ctx: &egui::Context) {
    macros_window(app, ctx);
    editor_window(app, ctx);
    security_window(app, ctx);
    buttons_window(app, ctx);
}

fn macros_window(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut w) = app.dev.macros.take() else { return };
    // The window belongs to the workbook it listed: after a workbook switch, refresh it before
    // any row can run against the new workbook.
    if w.doc != app.session.active().map(|d| d.uid) {
        open_macros(app);
        return;
    }
    let mut open = true;
    let mut close = false;
    let mut edit: Option<(String, Option<String>)> = None;
    let mut to_ribbon: Option<(String, Option<String>)> = None;
    let enabled = gridcraft_engine::cmd::developer::macros_allowed(&app.session);
    let lang = app.ui.language;
    let disabled = lang.tr("Macros are disabled for this workbook. Enable Content in the message bar, or change Macro Security.").to_string();
    let macro_name = lang.tr("Macro name:").to_string();
    let empty_macros = lang.tr("This workbook has no macros yet: type a name and Create.").to_string();
    let run = lang.tr("Run").to_string();
    let edit_label = lang.tr("Edit").to_string();
    let add_ribbon = lang.tr("Add to Ribbon…").to_string();
    let create = lang.tr("Create").to_string();
    let close_label = lang.tr("Close").to_string();
    egui::Window::new(app.ui.language.tr("Macros"))
        .id(egui::Id::unique("dev_macros"))
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .open(&mut open)
        .show(ctx, |ui| {
            if !enabled {
                ui.label(RichText::new(&disabled).weak());
            }
            ui.horizontal(|ui| {
                ui.label(&macro_name);
                ui.add(egui::TextEdit::singleline(&mut w.new_name).desired_width(260.0));
            });
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_size(vec2(420.0, 180.0));
                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    if w.list.is_empty() {
                        ui.weak(&empty_macros);
                    }
                    for (i, m) in w.list.iter().enumerate() {
                        let name = m.get("name").and_then(Json::as_str).unwrap_or("");
                        let label = macro_label(m);
                        if ui.selectable_label(i == w.selected, label).clicked() {
                            w.selected = i;
                            w.new_name = name.to_string();
                        }
                    }
                });
            });
            let chosen = w.list.get(w.selected).and_then(|m| m.get("name")).and_then(Json::as_str).map(str::to_string);
            let chosen_plugin = w.list.get(w.selected).and_then(|m| m.get("plugin")).and_then(Json::as_str).map(str::to_string);
            ui.horizontal(|ui| {
                if ui.add_enabled(enabled && chosen.is_some(), egui::Button::new(&run)).clicked()
                    && let Some(name) = &chosen
                {
                    let params = plugin_params(json!({"name": name}), chosen_plugin.as_deref());
                    match app.session.run("developer.runMacro", params) {
                        Ok(_) => close = true,
                        Err(e) => w.error = Some(e),
                    }
                }
                if ui.add_enabled(chosen.is_some(), egui::Button::new(&edit_label)).clicked()
                    && let Some(m) = w.list.get(w.selected)
                {
                    edit = m
                        .get("module")
                        .and_then(Json::as_str)
                        .map(|module| (module.to_string(), m.get("plugin").and_then(Json::as_str).map(str::to_string)));
                }
                if ui.add_enabled(chosen.is_some(), egui::Button::new(&add_ribbon)).clicked() {
                    to_ribbon = chosen.clone().map(|name| (name, chosen_plugin.clone()));
                }
                let name = w.new_name.trim().to_string();
                let valid = !name.is_empty()
                    && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                    && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
                if ui.add_enabled(valid && !macro_name_taken(&w.list, &name), egui::Button::new(&create)).clicked() {
                    if editor_has_drafts(app) {
                        w.error = Some("Save or discard the module edits in the Visual Basic editor before creating a macro.".into());
                    } else {
                        // A new Sub at the end of Module1, opened in the editor.
                        match create_macro(app, &name, chosen_plugin.as_deref()) {
                            Ok(module) => edit = Some((module, chosen_plugin.clone())),
                            Err(e) => w.error = Some(e),
                        }
                    }
                }
                if ui.button(&close_label).clicked() {
                    close = true;
                }
            });
            if let Some(e) = &w.error {
                ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
            }
        });
    app.after_engine();
    if let Some((module, plugin)) = edit {
        open_editor(app, Some(&module), plugin.as_deref());
        return;
    }
    if let Some((name, plugin)) = to_ribbon {
        open_buttons(app, Some(&name), plugin.as_deref());
        return;
    }
    if open && !close {
        app.dev.macros = Some(w);
    }
}

/// Whether a procedure of this name already exists: VBA names are case-insensitive.
fn macro_name_taken(list: &[Json], name: &str) -> bool {
    list.iter().any(|m| m.get("procedure").and_then(Json::as_str).is_some_and(|p| p.eq_ignore_ascii_case(name)))
}

/// The source of the module named `name`, ready to have another procedure appended to it. VBA
/// module names are case-insensitive, so `module1` is the module `Module1`.
fn module_source(modules: &[Json], name: &str) -> String {
    modules
        .iter()
        .find(|m| m.get("name").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|m| m.get("source").and_then(Json::as_str))
        .map(|t| format!("{}\r\n\r\n", t.trim_end()))
        .unwrap_or_default()
}

/// The source of a new procedure in the module named `name`: the module's own procedures first,
/// so a module found under another spelling keeps them.
fn macro_source(modules: &[Json], name: &str, procedure: &str) -> String {
    format!("{}Sub {procedure}()\r\n\r\nEnd Sub\r\n", module_source(modules, name))
}

/// Adds `Sub name()` to Module1 (made when missing); the module's name.
fn create_macro(app: &mut SheetApp, name: &str, plugin: Option<&str>) -> Result<String, String> {
    let module = "Module1".to_string();
    let read = app.session.run("developer.modules", plugin_params(json!({}), plugin));
    let modules = match read {
        Ok(r) => r.get("modules").and_then(Json::as_array).cloned().unwrap_or_default(),
        Err(e) => return Err(e.to_string()),
    };
    let source = macro_source(&modules, &module, name);
    app.session.run("developer.saveModule", plugin_params(json!({"name": module, "source": source}), plugin))?;
    Ok(module)
}

fn editor_window(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut e) = app.dev.editor.take() else { return };
    let mut open = true;
    let bound = e.doc.is_none_or(|uid| app.session.active().is_some_and(|d| d.uid == uid));
    let edited = e.doc.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid).map(|d| d.display_title()));
    let title = format!("{} — {}", app.ui.language.tr("Visual Basic"), edited.unwrap_or_else(|| "Closed workbook".into()));
    let lang = app.ui.language;
    let save = lang.tr("Save").to_string();
    let save_hint = lang.tr("Saves the module into the workbook (save the workbook as .xlsm to keep it)").to_string();
    let run_macro = lang.tr("Run Macro…").to_string();
    let insert_module = lang.tr("Insert Module").to_string();
    let remove_module = lang.tr("Remove Module").to_string();
    let modules = lang.tr("Modules").to_string();
    let no_code = lang.tr("No code yet: Insert Module.").to_string();
    let discard_question = lang.tr("This workbook has unsaved module edits. Discard them?").to_string();
    let keep_editing = lang.tr("Keep editing").to_string();
    let discard_drafts = lang.tr("Discard drafts").to_string();
    // Module edits run through `app.run` (after the window closure) so queued host requests are
    // drained even when the edit succeeds.
    enum DevAct {
        Save { params: Json, source: String, module: String },
        Insert { params: Json, name: String, source: String },
        Delete { params: Json, module: String },
    }
    let mut action: Option<DevAct> = None;
    egui::Window::new(title)
        .id(egui::Id::unique("dev_editor"))
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(820.0, 520.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(e.dirty && bound, egui::Button::new(&save)).on_hover_text(&save_hint).clicked() {
                    let name = e.modules.get(e.current).map(|module| module.name.clone()).unwrap_or_else(|| "Module1".into());
                    let params = plugin_params(json!({"name": name, "source": e.text.clone()}), e.plugin.as_deref());
                    action = Some(DevAct::Save { params, source: e.text.clone(), module: name });
                }
                if ui.button(&run_macro).clicked() {
                    open_macros(app);
                }
                ui.separator();
                ui.add(egui::TextEdit::singleline(&mut e.new_module).hint_text("Module2").desired_width(120.0));
                let valid =
                    e.loaded && !e.new_module.trim().is_empty() && !e.modules.iter().any(|m| m.name.eq_ignore_ascii_case(e.new_module.trim()));
                if ui.add_enabled(valid && bound, egui::Button::new(&insert_module)).clicked() {
                    let name = e.new_module.trim().to_string();
                    let source = format!("Attribute VB_Name = \"{name}\"\r\n");
                    let params = plugin_params(json!({"name": name, "source": source.clone()}), e.plugin.as_deref());
                    action = Some(DevAct::Insert { params, name, source });
                }
                let standard = e.modules.get(e.current).is_some_and(|m| m.kind == "standard");
                if ui.add_enabled(standard && bound, egui::Button::new(&remove_module)).clicked()
                    && let Some(name) = e.modules.get(e.current).map(|m| m.name.clone())
                {
                    let params = plugin_params(json!({"name": name.clone()}), e.plugin.as_deref());
                    action = Some(DevAct::Delete { params, module: name });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(language());
                });
            });
            if let Some(err) = &e.error {
                ui.label(RichText::new(err).color(ui.visuals().error_fg_color));
            }
            ui.separator();
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    ui.weak(&modules);
                    if e.modules.is_empty() {
                        ui.weak(&no_code);
                    }
                    let mut pick = None;
                    for (i, m) in e.modules.iter().enumerate() {
                        let label = if m.kind == "standard" { m.name.clone() } else { format!("{} ({})", m.name, m.kind) };
                        if ui.selectable_label(i == e.current, label).clicked() {
                            pick = Some(i);
                        }
                    }
                    if let Some(i) = pick {
                        // Unsaved text (and its Save state) stays with its module.
                        e.select(i);
                    }
                });
                ui.separator();
                egui::ScrollArea::both().id_salt("dev_code").show(ui, |ui| {
                    let resp = ui.add(
                        egui::TextEdit::multiline(&mut e.text)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(24)
                            .lock_focus(true)
                            .interactive(!e.modules.is_empty()),
                    );
                    if resp.changed() {
                        e.dirty = true;
                    }
                });
            });
        });
    if let Some(act) = action {
        match act {
            DevAct::Save { params, source, module } => match app.run("developer.saveModule", params) {
                Ok(_) => {
                    if let Some(idx) = e.modules.iter().position(|m| m.name == module) {
                        if e.current == idx {
                            let unchanged = e.text == source;
                            if let Some(m) = e.modules.get_mut(idx) {
                                m.source = source;
                                m.dirty = !unchanged;
                            }
                            e.dirty = !unchanged;
                        } else if let Some(m) = e.modules.get_mut(idx) {
                            m.source = source;
                            m.dirty = false;
                        }
                    }
                    e.error = None;
                }
                Err(err) => e.error = Some(err),
            },
            DevAct::Insert { params, name, source } => match app.run("developer.saveModule", params) {
                Ok(_) => {
                    e.insert_module(name, source);
                    e.new_module.clear();
                    e.error = None;
                }
                Err(err) => e.error = Some(err),
            },
            DevAct::Delete { params, module } => match app.run("developer.deleteModule", params) {
                Ok(_) => {
                    if let Some(idx) = e.modules.iter().position(|m| m.name == module) {
                        e.modules.remove(idx);
                        e.current = e.current.min(e.modules.len().saturating_sub(1));
                        e.text = e.modules.get(e.current).map(|m| m.source.clone()).unwrap_or_default();
                        e.dirty = e.modules.get(e.current).is_some_and(|m| m.dirty);
                    }
                    e.error = None;
                }
                Err(err) => e.error = Some(err),
            },
        }
    }
    if !open && (e.dirty || e.modules.iter().any(|m| m.dirty)) {
        // Closing the window would drop unsaved text: ask before doing that.
        open = true;
        app.dev.confirm_discard_editor = true;
    }
    let mut discard = false;
    if app.dev.confirm_discard_editor {
        egui::Modal::new(egui::Id::unique("dev_discard")).show(ctx, |ui| {
            ui.label(&discard_question);
            ui.horizontal(|ui| {
                if ui.button(&keep_editing).clicked() {
                    app.dev.confirm_discard_editor = false;
                }
                if ui.button(&discard_drafts).clicked() {
                    app.dev.confirm_discard_editor = false;
                    discard = true;
                }
            });
        });
    }
    if open && !discard {
        app.dev.editor = Some(e);
    }
}

fn security_window(app: &mut SheetApp, ctx: &egui::Context) {
    if !app.dev.security {
        return;
    }
    let mut open = true;
    let level = app.session.prefs.macro_security.clone();
    let lang = app.ui.language;
    let disable_all = lang.tr("Disable all macros").to_string();
    let prompt = lang.tr("Disable macros with notification (enable them per workbook)").to_string();
    let enable_all = lang.tr("Enable all macros (not recommended: a macro is a program)").to_string();
    let close_label = lang.tr("Close").to_string();
    egui::Window::new(app.ui.language.tr("Macro Security"))
        .id(egui::Id::unique("dev_security"))
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            for (value, text) in [("disable", disable_all.as_str()), ("prompt", prompt.as_str()), ("enable", enable_all.as_str())] {
                if ui.radio(level == value, text).clicked() {
                    app.run_or_alert("developer.macroSecurity", json!({"level": value}));
                }
            }
            ui.add_space(6.0);
            if ui.button(&close_label).clicked() {
                app.dev.security = false;
            }
        });
    if !open {
        app.dev.security = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        Editor {
            modules: vec![
                Module { name: "Module1".into(), kind: "standard".into(), source: "Sub A()\r\nEnd Sub".into(), dirty: false },
                Module { name: "Module2".into(), kind: "standard".into(), source: "Sub B()\r\nEnd Sub".into(), dirty: false },
            ],
            text: "Sub A()\r\nEnd Sub".into(),
            ..Editor::default()
        }
    }

    #[test]
    fn unsaved_text_and_its_save_state_stay_with_each_module() {
        let mut e = editor();
        e.text = "Sub A()\r\n' edited\r\nEnd Sub".into();
        e.dirty = true;
        e.select(1);
        assert_eq!(e.text, "Sub B()\r\nEnd Sub");
        assert!(!e.dirty, "the second module has no edits of its own");
        e.text = "Sub B()\r\n' edited\r\nEnd Sub".into();
        e.dirty = true;
        e.select(0);
        assert_eq!(e.text, "Sub A()\r\n' edited\r\nEnd Sub");
        assert!(e.dirty, "returning to the first module keeps Save enabled");
        assert_eq!(e.modules[1].source, "Sub B()\r\n' edited\r\nEnd Sub");
    }

    #[test]
    fn inserting_a_module_keeps_the_previous_modules_edits() {
        let mut e = editor();
        e.text = "Sub A()\r\n' edited\r\nEnd Sub".into();
        e.dirty = true;
        e.insert_module("Module3".into(), "Attribute VB_Name = \"Module3\"\r\n".into());
        assert_eq!(e.current, 2);
        assert_eq!(e.text, "Attribute VB_Name = \"Module3\"\r\n");
        assert!(!e.dirty);
        assert_eq!(e.modules[0].source, "Sub A()\r\n' edited\r\nEnd Sub");
        assert!(e.modules[0].dirty);
        e.select(0);
        assert_eq!(e.text, "Sub A()\r\n' edited\r\nEnd Sub");
        assert!(e.dirty);
    }

    #[test]
    fn a_procedure_name_is_taken_in_any_case() {
        let list = vec![json!({"procedure": "Foo", "name": "Foo"})];
        assert!(macro_name_taken(&list, "foo"));
        assert!(macro_name_taken(&list, "FOO"));
        assert!(!macro_name_taken(&list, "foobar"));
    }

    #[test]
    fn an_existing_module_is_found_in_any_case() {
        // VBA module names are case-insensitive: `module1` is the module `Module1`.
        let modules = vec![json!({"name": "module1", "kind": "standard", "source": "Sub Old()\r\nEnd Sub"})];
        let source = macro_source(&modules, "Module1", "New");
        assert_eq!(source, "Sub Old()\r\nEnd Sub\r\n\r\nSub New()\r\n\r\nEnd Sub\r\n", "the module's own procedures are kept");
        let other = macro_source(&modules, "Module2", "New");
        assert!(!other.contains("Sub Old()"), "another module holds none of them: {other}");
    }

    #[test]
    fn macro_labels_name_their_add_in() {
        let a = json!({"name": "Module1.Fill", "plugin": "t.addin.a", "language": "VBA"});
        let b = json!({"name": "Module1.Fill", "plugin": "t.addin.b", "language": "VBA"});
        assert_eq!(macro_label(&a), "Module1.Fill (t.addin.a)");
        assert_eq!(macro_label(&b), "Module1.Fill (t.addin.b)");
        assert_ne!(macro_label(&a), macro_label(&b), "same macro names from two add-ins stay distinguishable");
        assert_eq!(macro_label(&json!({"name": "Only", "language": "TestBasic"})), "Only (TestBasic)");
        assert_eq!(macro_label(&json!({"name": "Plain"})), "Plain");
    }

    #[test]
    fn plugin_params_carry_the_selected_add_in() {
        assert_eq!(plugin_params(json!({"name": "M"}), Some("t.addin.b")), json!({"name": "M", "plugin": "t.addin.b"}));
        assert_eq!(plugin_params(json!({"name": "M"}), None), json!({"name": "M"}));
        assert_eq!(plugin_params(json!({"name": "M"}), Some("")), json!({"name": "M"}));
    }

    #[test]
    fn editor_drafts_are_detected_only_for_the_active_workbook() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let uid = s.active().unwrap().uid;
        let mut app = SheetApp::new(s, crate::Services::default());
        app.dev.editor = Some(Editor { doc: Some(uid), text: "draft".into(), dirty: true, ..Editor::default() });
        assert!(editor_has_drafts(&app));
        app.dev.editor.as_mut().unwrap().dirty = false;
        assert!(!editor_has_drafts(&app));
        app.dev.editor.as_mut().unwrap().modules = vec![Module { name: "Module1".into(), dirty: true, ..Default::default() }];
        assert!(editor_has_drafts(&app), "a draft stored on any module counts");
        app.dev.editor.as_mut().unwrap().doc = Some(uid + 1);
        assert!(!editor_has_drafts(&app), "another workbook's draft does not block this one");
        // A draft parked while another workbook's editor is shown still belongs to this one.
        app.dev.editors.insert(uid, Editor { doc: Some(uid), text: "parked".into(), dirty: true, ..Editor::default() });
        assert!(editor_has_drafts(&app), "a parked editor's draft counts for its workbook");
        app.dev.editors.clear();
        app.dev.editors.insert(uid + 1, Editor { doc: Some(uid + 1), text: "other".into(), dirty: true, ..Editor::default() });
        assert!(!editor_has_drafts(&app), "another workbook's parked draft does not block this one");
    }
}

#[test]
fn opening_the_editor_for_the_same_workbook_keeps_its_draft() {
    let mut s = crate::Session::new();
    s.new_workbook();
    let uid = s.active().unwrap().uid;
    let mut app = SheetApp::new(s, crate::Services::default());
    app.dev.editor = Some(Editor { doc: Some(uid), text: "draft".into(), dirty: true, ..Editor::default() });
    open_editor(&mut app, None, None);
    assert_eq!(app.dev.editor.as_ref().unwrap().text, "draft", "reopening does not reload over a draft");
    app.session.execute("file.new", json!({})).unwrap();
    let other = app.session.active().unwrap().uid;
    open_editor(&mut app, None, None);
    assert_ne!(app.dev.editor.as_ref().unwrap().text, "draft", "a different workbook loads its own modules");
    assert_eq!(app.dev.editor.as_ref().unwrap().doc, Some(other));
    assert!(!app.dev.editors.is_empty(), "the first workbook's draft is parked, not dropped");
    app.session.execute("window.activate", json!({"index": 0})).unwrap();
    open_editor(&mut app, None, None);
    assert_eq!(app.dev.editor.as_ref().unwrap().text, "draft", "switching back restores the first workbook's draft");
    assert_eq!(app.dev.editor.as_ref().unwrap().doc, Some(uid));
}

#[test]
fn reopening_with_a_module_over_a_draft_selects_it_without_dropping_drafts() {
    let mut s = crate::Session::new();
    s.new_workbook();
    let uid = s.active().unwrap().uid;
    let mut app = SheetApp::new(s, crate::Services::default());
    let mut e = Editor {
        modules: vec![
            Module { name: "Module1".into(), kind: "standard".into(), source: "Sub A()\r\nEnd Sub".into(), dirty: false },
            Module { name: "Module2".into(), kind: "standard".into(), source: "Sub B()\r\nEnd Sub".into(), dirty: false },
        ],
        text: "Sub A()\r\nEnd Sub".into(),
        ..Editor::default()
    };
    e.doc = Some(uid);
    e.plugin = Some("t.addin.b".into());
    e.text = "Sub A()\r\n' changed\r\nEnd Sub".into();
    e.dirty = true;
    app.dev.editor = Some(e);
    open_editor(&mut app, Some("Module2"), Some("t.addin.b"));
    let e = app.dev.editor.as_ref().unwrap();
    assert_eq!(e.current, 1, "the requested module is selected");
    assert_eq!(e.text, "Sub B()\r\nEnd Sub");
    assert!(e.modules[0].dirty, "the first module's draft is kept with it");
    assert_eq!(e.modules[0].source, "Sub A()\r\n' changed\r\nEnd Sub");
    assert_eq!(e.plugin.as_deref(), Some("t.addin.b"));
}
