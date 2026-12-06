//! macOS: the native menu bar (File, Edit, View, Insert, Format, Tools, Data, Window, Help), as
//! a desktop spreadsheet has on the Mac. Items run the same commands as the ribbon. Titles and
//! labels are English keys of the interface catalogs, shown in the app's language
//! (`UiState::language`) and relabelled when it changes.

use std::str::FromStr;
use std::sync::mpsc::{Receiver, channel};

use gridcraft_ui_egui::i18n::Language;
use gridcraft_ui_egui::{OpenWindow, SheetApp};
use muda::accelerator::Accelerator;
use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use serde_json::{Value, json};

type Entry = (&'static str, &'static str, Option<&'static str>);

/// (label, command or `dialog:name`, accelerator). `-` is a separator.
fn tree() -> Vec<(&'static str, Vec<Entry>)> {
    vec![
        (
            "File",
            vec![
                ("New Workbook", "file.new", Some("CMD+N")),
                ("New from Sample…", "dialog:start", None),
                ("Open…", "file.open", Some("CMD+O")),
                ("-", "", None),
                ("Close", "file.close", Some("CMD+W")),
                ("Save", "file.save", Some("CMD+S")),
                ("Save As…", "file.saveAs", Some("CMD+SHIFT+S")),
                ("Export as PDF…", "file.exportPdf", None),
                ("Export as CSV…", "dialog:saveCopy:csv", None),
                ("Save as Web Page…", "dialog:saveCopy:html", None),
                ("-", "", None),
                ("Page Setup…", "dialog:pageSetup", None),
                ("Print…", "file.print", Some("CMD+P")),
                ("-", "", None),
                ("Properties…", "dialog:backstage:info", None),
            ],
        ),
        (
            "Edit",
            vec![
                ("Undo", "edit.undo", None),
                ("Redo", "edit.redo", None),
                ("-", "", None),
                ("Cut", "edit.cut", None),
                ("Copy", "edit.copy", None),
                ("Paste", "edit.paste", None),
                ("Paste Special…", "dialog:pasteSpecial", Some("CTRL+CMD+V")),
                ("-", "", None),
                ("Fill Down", "edit.fillDown", None),
                ("Fill Right", "edit.fillRight", None),
                ("Series…", "dialog:series", None),
                ("Flash Fill", "edit.flashFill", None),
                ("-", "", None),
                ("Clear All", "edit.clearAll", None),
                ("Clear Formats", "edit.clearFormats", None),
                ("Clear Contents", "edit.clearContents", None),
                ("-", "", None),
                ("Delete…", "dialog:deleteCells", None),
                ("Delete Sheet", "home.deleteSheet", None),
                ("-", "", None),
                ("Find…", "dialog:find", None),
                ("Replace…", "dialog:find:replace", Some("CTRL+H")),
                ("Go To…", "dialog:goTo", Some("CTRL+G")),
            ],
        ),
        (
            "View",
            vec![
                ("Normal", "view.normal", None),
                ("Page Layout", "view.pageLayout", None),
                ("Page Break Preview", "view.pageBreakPreview", None),
                ("-", "", None),
                ("Formula Bar", "view.formulaBar", None),
                ("Gridlines", "view.gridlines", None),
                ("Headings", "view.headings", None),
                ("-", "", None),
                ("Zoom…", "dialog:zoom", None),
                ("Zoom to Selection", "view.zoomToSelection", None),
                ("Freeze Panes", "view.freezePanes", None),
                ("Freeze Top Row", "view.freezeTopRow", None),
                ("Unfreeze Panes", "view.unfreezePanes", None),
                ("-", "", None),
                ("Display Theme", "view.theme", None),
                ("Collapse Ribbon", "view.collapseRibbon", Some("CMD+ALT+R")),
            ],
        ),
        (
            "Insert",
            vec![
                ("Cells…", "dialog:insertCells", None),
                ("Rows", "home.insertRows", None),
                ("Columns", "home.insertColumns", None),
                ("Sheet", "home.insertSheet", Some("SHIFT+F11")),
                ("-", "", None),
                ("Chart", "insert.recommendedCharts", None),
                ("Sparklines…", "dialog:sparkline", None),
                ("PivotTable", "insert.pivotTable", None),
                ("Table", "insert.table", None),
                ("-", "", None),
                ("Function…", "dialog:insertFunction", Some("SHIFT+F3")),
                ("Name…", "dialog:defineName", None),
                ("New Comment", "dialog:comment", None),
                ("New Note", "dialog:note", None),
                ("Picture…", "dialog:insertPicture", None),
                ("Text Box", "insert.textBox", None),
                ("Link…", "dialog:insertLink", None),
                ("Checkbox", "insert.checkbox", None),
            ],
        ),
        (
            "Format",
            vec![
                ("Cells…", "dialog:formatCells", None),
                ("Row Height…", "dialog:rowHeight", None),
                ("AutoFit Row Height", "home.autofitRowHeight", None),
                ("Column Width…", "dialog:columnWidth", None),
                ("AutoFit Column Width", "home.autofitColumnWidth", None),
                ("-", "", None),
                ("Hide Rows", "home.hideRows", None),
                ("Unhide Rows", "home.unhideRows", None),
                ("Hide Columns", "home.hideColumns", None),
                ("Unhide Columns", "home.unhideColumns", None),
                ("-", "", None),
                ("Rename Sheet…", "dialog:renameSheet", None),
                ("Hide Sheet", "sheet.hide", None),
                ("Unhide Sheet…", "sheet.unhide", None),
                ("-", "", None),
                ("Conditional Formatting…", "dialog:manageRules", None),
                ("Format as Table", "home.formatAsTable", None),
            ],
        ),
        (
            "Tools",
            vec![
                ("Spelling…", "dialog:spelling", None),
                ("Workbook Statistics", "dialog:statistics", None),
                ("Check Accessibility", "dialog:accessibility", None),
                ("-", "", None),
                ("Protect Sheet…", "dialog:protectSheet", None),
                ("Protect Workbook", "review.protectWorkbook", None),
                ("-", "", None),
                ("Goal Seek…", "dialog:goalSeek", None),
                ("Error Checking…", "dialog:errorChecking", None),
                ("Evaluate Formula…", "dialog:evaluateFormula", None),
                ("-", "", None),
                ("Record Actions", "automate.recordActions", None),
                ("Command Palette…", "dialog:commandSearch", Some("CMD+SHIFT+P")),
            ],
        ),
        (
            "Data",
            vec![
                ("Sort…", "dialog:sort", None),
                ("Sort A to Z", "data.sortAscending", None),
                ("Sort Z to A", "data.sortDescending", None),
                ("Filter", "data.filter", None),
                ("Clear Filter", "data.clearFilter", None),
                ("-", "", None),
                ("Text to Columns…", "dialog:textToColumns", None),
                ("Remove Duplicates…", "dialog:removeDuplicates", None),
                ("Data Validation…", "dialog:dataValidation", None),
                ("-", "", None),
                ("Group", "data.group", None),
                ("Ungroup", "data.ungroup", None),
                ("Show Detail", "data.showDetail", None),
                ("Hide Detail", "data.hideDetail", None),
                ("Subtotal…", "dialog:subtotal", None),
                ("-", "", None),
                ("Calculate Now", "formulas.calculateNow", None),
            ],
        ),
        // The open workbooks follow the separator (`NativeMenu::sync_windows`).
        (
            "Window",
            vec![
                ("New Window", "view.newWindow", None),
                ("Next Sheet", "sheet.next", None),
                ("Previous Sheet", "sheet.previous", None),
                ("-", "", None),
            ],
        ),
        (
            "Help",
            vec![
                ("Check for Updates…", "app.checkForUpdates", None),
                ("Agent Control (MCP)…", "dialog:agents", None),
                ("Contributors…", "dialog:about:Contributors", None),
                ("GridCraft on getartcraft.com", "url:https://getartcraft.com/apps/gridcraft", None),
                ("Join the ArtCraft Discord…", "url:https://discord.gg/artcraft", None),
            ],
        ),
    ]
}

/// The application menu's labels, English keys of the catalogs: About, Services, Hide, Hide
/// Others, Show All, Quit. muda's own text for the predefined items is English only.
const APP_MENU: [&str; 6] = ["About GridCraft", "Services", "Hide GridCraft", "Hide Others", "Show All", "Quit GridCraft"];

/// The Display Theme choices: (mode, label).
const THEMES: [(&str, &str); 3] = [("system", "System"), ("light", "Light"), ("dark", "Dark")];

/// A menu bar title in `language` (`Menu|title` where the menu is named apart from the ribbon).
fn title_text(language: Language, title: &str) -> &str {
    language.tr_menu(title)
}

/// A menu item or submenu label in `language`.
fn label_text(language: Language, label: &str) -> &str {
    language.tr(label)
}

/// A menu entry whose text follows the interface language, with its English key.
enum Labelled {
    Title(Submenu),
    Submenu(Submenu),
    Item(MenuItem),
    Check(CheckMenuItem),
    Predefined(PredefinedMenuItem),
}

impl Labelled {
    fn set_text(&self, language: Language, key: &str) {
        match self {
            Labelled::Title(m) => m.set_text(title_text(language, key)),
            Labelled::Submenu(m) => m.set_text(label_text(language, key)),
            Labelled::Item(m) => m.set_text(label_text(language, key)),
            Labelled::Check(m) => m.set_text(label_text(language, key)),
            Labelled::Predefined(m) => m.set_text(label_text(language, key)),
        }
    }
}

pub struct NativeMenu {
    _menu: Menu,
    /// The language the labels show, and every translatable entry with its English key.
    language: Language,
    labels: Vec<(Labelled, &'static str)>,
    events: Receiver<MenuEvent>,
    theme_items: Vec<(&'static str, CheckMenuItem)>,
    window_menu: Option<Submenu>,
    /// The Window menu's window items and what they last showed.
    window_items: Vec<CheckMenuItem>,
    windows: Vec<OpenWindow>,
}

/// Menu id of the Window menu item that brings workbook `doc` forward.
const WINDOW_ITEM: &str = "window:id:";

/// The Quit item: asks about each unsaved workbook in its window first
/// (`SheetApp::request_quit`), which AppKit's own Quit (terminate:) would skip.
const QUIT: &str = "app.quit";

fn select_theme(app: &mut SheetApp, id: &str) -> bool {
    let mode = match id {
        "theme:system" => "system",
        "theme:light" => "light",
        "theme:dark" => "dark",
        _ => return false,
    };
    app.run_or_alert("view.theme", json!({"mode": mode}));
    true
}

impl NativeMenu {
    /// Builds the menu bar in `language` and makes it NSApp's; [`NativeMenu::poll`] relabels it
    /// when the interface language changes.
    pub fn install(ctx: &egui::Context, language: Language) -> NativeMenu {
        let menu = Menu::new();
        let mut labels = Vec::new();
        let app_menu = Submenu::new("GridCraft", true);
        let [about, services, hide, hide_others, show_all, quit] = APP_MENU;
        let text = |key| label_text(language, key);
        let about_item = MenuItem::with_id("dialog:about", text(about), true, None);
        let services_item = PredefinedMenuItem::services(Some(text(services)));
        let hide_item = PredefinedMenuItem::hide(Some(text(hide)));
        let hide_others_item = PredefinedMenuItem::hide_others(Some(text(hide_others)));
        let show_all_item = PredefinedMenuItem::show_all(Some(text(show_all)));
        let quit_item = MenuItem::with_id(QUIT, text(quit), true, Accelerator::from_str("CMD+Q").ok());
        let _ = app_menu.append_items(&[
            &about_item,
            &PredefinedMenuItem::separator(),
            &services_item,
            &PredefinedMenuItem::separator(),
            &hide_item,
            &hide_others_item,
            &show_all_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ]);
        let _ = menu.append(&app_menu);
        labels.push((Labelled::Item(about_item), about));
        labels.push((Labelled::Predefined(services_item), services));
        labels.push((Labelled::Predefined(hide_item), hide));
        labels.push((Labelled::Predefined(hide_others_item), hide_others));
        labels.push((Labelled::Predefined(show_all_item), show_all));
        labels.push((Labelled::Item(quit_item), quit));
        let mut theme_items = Vec::new();
        let mut window_menu = None;
        for (title, entries) in tree() {
            let sub = Submenu::new(title_text(language, title), true);
            for (label, id, acc) in entries {
                if label == "-" {
                    let _ = sub.append(&PredefinedMenuItem::separator());
                    continue;
                }
                if id == "view.theme" {
                    let themes = Submenu::new(label_text(language, label), true);
                    for (mode, theme) in THEMES {
                        let item = CheckMenuItem::with_id(format!("theme:{mode}"), label_text(language, theme), true, false, None);
                        let _ = themes.append(&item);
                        labels.push((Labelled::Check(item.clone()), theme));
                        theme_items.push((mode, item));
                    }
                    let _ = sub.append(&themes);
                    labels.push((Labelled::Submenu(themes), label));
                    continue;
                }
                let accel = acc.and_then(|a| Accelerator::from_str(a).ok());
                let item = MenuItem::with_id(id, label_text(language, label), true, accel);
                let _ = sub.append(&item);
                labels.push((Labelled::Item(item), label));
            }
            let _ = menu.append(&sub);
            if title == "Window" {
                window_menu = Some(sub.clone());
            }
            labels.push((Labelled::Title(sub), title));
        }
        menu.init_for_nsapp();
        // NSApp's windowsMenu is where macOS adds Move & Resize, Fill and Center, the targets of the
        // system tiling shortcuts (Fn+Ctrl+arrows, Fn+F). Only once the menu is NSApp's: muda looks
        // the submenu up in the installed main menu.
        if let Some(window) = &window_menu {
            window.set_as_windows_menu_for_nsapp();
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = tx.send(e);
            ctx.request_repaint();
        }));
        NativeMenu { _menu: menu, language, labels, events: rx, theme_items, window_menu, window_items: Vec::new(), windows: Vec::new() }
    }

    /// Shows every title and label in `language` when it changed (View › Language).
    fn sync_language(&mut self, language: Language) {
        if language == self.language {
            return;
        }
        for (entry, key) in &self.labels {
            entry.set_text(language, key);
        }
        self.language = language;
    }

    /// Keeps the Window menu's list of open windows (title, unsaved bullet, active check) in
    /// step with the session.
    fn sync_windows(&mut self, app: &SheetApp) {
        let windows = app.open_windows();
        if windows != self.windows
            && let Some(menu) = &self.window_menu
        {
            let same_windows = windows.len() == self.windows.len() && windows.iter().zip(&self.windows).all(|(a, b)| a.window == b.window);
            if same_windows {
                for (item, w) in self.window_items.iter().zip(&windows) {
                    item.set_text(w.label());
                }
            } else {
                for item in self.window_items.drain(..) {
                    let _ = menu.remove(&item);
                }
                for w in &windows {
                    let item = CheckMenuItem::with_id(format!("{WINDOW_ITEM}{}", w.window), w.label(), true, w.active, None);
                    let _ = menu.append(&item);
                    self.window_items.push(item);
                }
            }
            self.windows = windows;
        }
        // AppKit flips a check item when it is chosen, so the active check is put back every poll.
        for (item, w) in self.window_items.iter().zip(&self.windows) {
            if item.is_checked() != w.active {
                item.set_checked(w.active);
            }
        }
    }

    /// Runs the chosen menu items. Commands go to the active window, the most recently focused;
    /// `viewport` is its egui viewport, for the items that act on its input.
    pub fn poll(&mut self, app: &mut SheetApp, ctx: &egui::Context, viewport: egui::ViewportId) {
        while let Ok(ev) = self.events.try_recv() {
            let id = ev.id.as_ref().to_string();
            if id == QUIT {
                app.request_quit(ctx);
                continue;
            }
            if let Some(window) = id.strip_prefix(WINDOW_ITEM).and_then(|w| w.parse::<u64>().ok()) {
                app.run_or_alert("view.switchWindows", json!({"window": window}));
                continue;
            }
            // Text selection belongs to the inline editor, not the worksheet clipboard/undo.
            if app.text_box_editor.is_some() {
                let clipboard = match id.as_str() {
                    "edit.copy" => Some(egui::ViewportCommand::RequestCopy),
                    "edit.cut" => Some(egui::ViewportCommand::RequestCut),
                    "edit.paste" => Some(egui::ViewportCommand::RequestPaste),
                    _ => None,
                };
                if let Some(command) = clipboard {
                    ctx.send_viewport_cmd_to(viewport, command);
                    continue;
                }
                if id == "edit.undo" || id == "edit.redo" {
                    ctx.input_mut_for(viewport, |i| {
                        i.events.push(egui::Event::Key {
                            key: egui::Key::Z,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers { command: true, mac_cmd: true, shift: id == "edit.redo", ..Default::default() },
                        });
                    });
                    continue;
                }
            }
            if select_theme(app, &id) {
                continue;
            }
            if let Some(url) = id.strip_prefix("url:") {
                if let Some(open) = &app.services.open_url {
                    open(url);
                }
            } else if let Some(rest) = id.strip_prefix("dialog:") {
                let (name, arg) = rest.split_once(':').unwrap_or((rest, ""));
                let params: Value = match (name, arg) {
                    ("saveCopy", fmt) => json!({"format": fmt}),
                    ("find", "replace") => json!({"replace": true}),
                    ("note", _) => json!({"threaded": false}),
                    ("comment", _) => json!({"threaded": true}),
                    ("about", tab) => json!({"tab": tab}),
                    ("backstage", page) => json!({"page": page}),
                    _ => json!({}),
                };
                let name = if name == "note" { "comment" } else { name };
                app.open_dialog(name, params);
            } else if id == "edit.copy" || id == "edit.cut" {
                app.copy_to_clipboard(ctx, &id);
            } else if id == "edit.paste" {
                app.paste_from_clipboard();
            } else {
                app.run_or_alert(&id, json!({}));
            }
        }
        for (mode, item) in &self.theme_items {
            let checked = app.ui.theme_mode() == *mode;
            if item.is_checked() != checked {
                item.set_checked(checked);
            }
        }
        self.sync_language(app.ui.language);
        self.sync_windows(app);
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: tests/mac_menu_appkit.rs builds this file with cfg(test) but no test
    // harness, so the #[test] functions are left out and a module-level import would be unused.

    #[test]
    fn file_menu_has_export_as_pdf_dispatching_the_command() {
        let tree = super::tree();
        let (_, file) = tree.iter().find(|(title, _)| *title == "File").expect("File menu");
        let item = file.iter().find(|e| e.0 == "Export as PDF…").expect("Export as PDF… in the File menu");
        assert_eq!(item.1, "file.exportPdf");
        assert!(gridcraft_engine::find_command("file.exportPdf").is_some());
    }

    #[test]
    fn help_menu_checks_for_updates_through_the_registered_command() {
        let tree = super::tree();
        let (_, help) = tree.iter().find(|(title, _)| *title == "Help").expect("Help menu");
        let item = help.iter().find(|e| e.0 == "Check for Updates…").expect("Check for Updates… in the Help menu");
        assert_eq!(item.1, "app.checkForUpdates");
        let mut app = super::SheetApp::new(gridcraft_engine::Session::new(), Default::default());
        assert!(app.run(item.1, serde_json::json!({})).is_ok());
    }

    #[test]
    fn every_menu_label_has_a_russian_row() {
        use gridcraft_ui_egui::i18n::Language;
        // Every English key the menu bar shows: the titles, the application menu, the items and
        // the theme choices. The app name stays as it is.
        let tree = super::tree();
        let titles: Vec<&str> = tree.iter().map(|(title, _)| *title).collect();
        let items = tree.iter().flat_map(|(_, entries)| entries.iter().map(|e| e.0)).filter(|label| *label != "-");
        let keys = titles.iter().copied().chain(super::APP_MENU).chain(items).chain(super::THEMES.map(|(_, label)| label));
        for key in keys {
            let shown = if titles.contains(&key) { super::title_text(Language::Ru, key) } else { super::label_text(Language::Ru, key) };
            assert_ne!(shown, key, "the Russian menu bar shows {key:?} in English");
            assert!(!shown.contains('|') && !shown.contains('\n'), "{key:?} => {shown:?}");
        }
    }

    #[test]
    fn english_menu_keeps_its_labels() {
        use gridcraft_ui_egui::i18n::Language;
        for (title, entries) in super::tree() {
            assert_eq!(super::title_text(Language::En, title), title);
            for (label, ..) in entries {
                assert_eq!(super::label_text(Language::En, label), label);
            }
        }
        for key in super::APP_MENU {
            assert_eq!(super::label_text(Language::En, key), key);
        }
    }

    /// The menu bar titles read as on Russian macOS, while the ribbon keeps its own wording for the
    /// same English (the Insert tab, the Edit command).
    #[test]
    fn russian_menu_titles_follow_macos() {
        use gridcraft_ui_egui::i18n::Language;
        let titles: Vec<&str> = super::tree().iter().map(|(title, _)| super::title_text(Language::Ru, title)).collect();
        assert_eq!(titles, ["Файл", "Правка", "Вид", "Вставка", "Формат", "Сервис", "Данные", "Окно", "Справка"]);
        let app: Vec<&str> = super::APP_MENU.iter().map(|key| super::label_text(Language::Ru, key)).collect();
        assert_eq!(app, ["О программе GridCraft", "Службы", "Скрыть GridCraft", "Скрыть остальные", "Показать все", "Завершить GridCraft"]);
        assert_eq!(Language::Ru.tr("Edit"), "Изменение");
        assert_eq!(Language::Ru.tr("Insert"), "Вставить");
        assert_eq!(Language::Ru.tr_tab("Insert"), "Вставка");
    }

    #[test]
    fn theme_choices_use_the_shared_preference_command() {
        let mut app = super::SheetApp::new(gridcraft_engine::Session::new(), Default::default());
        for mode in ["dark", "system", "light"] {
            assert!(super::select_theme(&mut app, &format!("theme:{mode}")));
            assert_eq!(app.ui.theme_mode(), mode);
            assert!(app.message.is_none());
        }
        assert!(!super::select_theme(&mut app, "view.formulaBar"));
        assert_eq!(app.ui.theme_mode(), "light");
    }
}
