use super::{Dialog, Key, SheetApp, json, vec2};
use crate::i18n::Language;

/// Whether a command matches the lowercased `query`: by its English label, its label in
/// `language` or its id, so English searches keep working in every language.
fn matches(language: Language, query: &str, id: &str, label: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(query) || language.tr(label).to_lowercase().contains(query) || id.to_lowercase().contains(query)
}

/// A command's ribbon placement in `language`, `Tab › Group`: the first part is a tab name.
fn menu_path(language: Language, menu: &[&str]) -> String {
    menu.iter().enumerate().map(|(i, part)| if i == 0 { language.tr_tab(part) } else { language.tr(part) }).collect::<Vec<_>>().join(" › ")
}

/// Shows enabled commands and their shortcuts from engine metadata.
pub(super) fn command_search(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool) {
    let (down, up, home, end, pgup, pgdn) = ui.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::CTRL, Key::Home),
            i.consume_key(egui::Modifiers::CTRL, Key::End),
            i.consume_key(egui::Modifiers::NONE, Key::PageUp),
            i.consume_key(egui::Modifiers::NONE, Key::PageDown),
        )
    });
    let language = crate::i18n::current(ui.ctx());
    let width = ui.available_width();
    let r =
        ui.add(egui::TextEdit::singleline(&mut d.search).desired_width(width).hint_text(language.tr("Type a command, e.g. freeze, chart, bold…")));

    if !d.focus_initialized {
        r.request_focus();
        d.focus_initialized = true;
    }

    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let q = d.search.to_lowercase();
    let cmds: Vec<(String, String, String, Option<String>)> = app
        .session
        .commands()
        .into_iter()
        .filter(|c| c.enabled)
        .filter(|c| matches(language, &q, c.id, c.label))
        .map(|c| (c.id.to_string(), language.tr(c.label).to_string(), menu_path(language, &c.menu), c.shortcut_for_platform(mac)))
        .take(40)
        .collect();

    let last = cmds.len().saturating_sub(1);

    let row_h = ui.spacing().interact_size.y.max(20.0);
    let row_step = row_h + ui.spacing().item_spacing.y;

    const LIST_HEIGHT: f32 = 320.0;

    let page_size = ((LIST_HEIGHT / row_step).floor() as usize).saturating_sub(1).max(1);

    if down {
        d.list_index = (d.list_index + 1).min(last);
    }
    if up {
        d.list_index = d.list_index.saturating_sub(1);
    }
    if pgdn {
        d.list_index = (d.list_index + page_size).min(last);
    }
    if pgup {
        d.list_index = d.list_index.saturating_sub(page_size);
    }
    if home {
        d.list_index = 0;
    }
    if end {
        d.list_index = last;
    }

    d.list_index = d.list_index.min(last);

    let current_text = cmds.get(d.list_index).map(|(_, label, menu, shortcut)| match shortcut {
        Some(keys) => format!("{label}  ({keys})    {menu}"),
        None => format!("{label}    {menu}"),
    });
    let prev_announced = d.values.get("_announced").and_then(|v| v.as_str()).map(str::to_owned);
    if current_text != prev_announced {
        if let Some(text) = &current_text {
            craft_ui::runtime::access::announce(ui.ctx(), text.clone(), craft_ui::runtime::access::Politeness::Polite);
            d.values.insert("_announced".into(), json!(text));
        } else {
            d.values.remove("_announced");
        }
    }

    egui::ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([true, false]).show(ui, |ui| {
        let scroll_area_width = ui.available_width();
        for (i, (id, label, menu, shortcut)) in cmds.iter().enumerate() {
            let text = match shortcut {
                Some(keys) => format!("{label}  ({keys})    {menu}"),
                None => format!("{label}    {menu}"),
            };
            // Result rows stay out of the Tab order so arrows always move the highlight and live
            // announcements report the highlighted command to screen readers.
            let r = ui.add(
                egui::Button::selectable(i == d.list_index, text.clone())
                    .truncate()
                    .min_size(vec2(scroll_area_width, 20.0))
                    .sense(egui::Sense::CLICK),
            );

            if (down || up || home || end || pgup || pgdn) && i == d.list_index && !ui.clip_rect().contains_rect(r.rect) {
                r.scroll_to_me(Some(if down || end || pgdn { egui::Align::Max } else { egui::Align::Min }));
            }

            if r.clicked() {
                d.list_index = i;
                *confirm = true;
            }

            r.on_hover_text(format!("{text}\n{id}"));
        }
    });
    let field_owns_enter = r.has_focus() || r.lost_focus() || ui.ctx().memory(|m| m.focused()).is_none();
    if field_owns_enter && ui.input(|i| i.key_pressed(Key::Enter)) {
        *confirm = true;
    }
    if *confirm && let Some((id, ..)) = cmds.get(d.list_index) {
        let id = id.clone();
        app.dialog = None;
        if id == "edit.copyMarkdown" {
            app.copy_to_clipboard(ui.ctx(), &id);
        } else {
            app.run_or_alert(&id, json!({}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, matches, menu_path};

    #[test]
    fn search_matches_the_translated_and_the_english_label() {
        assert!(matches(Language::Ru, "полуж", "home.bold", "Bold"));
        assert!(matches(Language::Ru, "bold", "home.bold", "Bold"));
        assert!(matches(Language::Ru, "home.b", "home.bold", "Bold"));
        assert!(!matches(Language::Ru, "курсив", "home.bold", "Bold"));
        assert!(matches(Language::En, "", "home.bold", "Bold"));
        assert!(!matches(Language::En, "полуж", "home.bold", "Bold"));
    }

    #[test]
    fn menu_path_names_the_tab_as_the_ribbon_does() {
        assert_eq!(menu_path(Language::Ru, &["Home", "Font"]), "Главная › Шрифт");
        assert_eq!(menu_path(Language::Ru, &["Insert", "Charts"]), "Вставка › Диаграммы");
        assert_eq!(menu_path(Language::En, &["Insert", "Charts"]), "Insert › Charts");
        assert_eq!(menu_path(Language::Ru, &[]), "");
    }

    /// The palette lists every engine command with its ribbon placement, so a Russian user must
    /// see each label and each part of each path in Russian.
    #[test]
    fn every_palette_label_and_path_part_has_a_russian_row() {
        // "100%" reads the same in Russian. The engine's two WordArt labels have no row because
        // tests/display_names.rs keeps that name out of the catalogs.
        const SAME_IN_RUSSIAN: [&str; 3] = ["100%", "WordArt", "Format WordArt"];
        let mut missing = std::collections::BTreeSet::new();
        for c in gridcraft_engine::Session::new().commands() {
            if Language::Ru.tr(c.label) == c.label && !SAME_IN_RUSSIAN.contains(&c.label) {
                missing.insert(format!("label {:?}", c.label));
            }
            for (i, part) in c.menu.iter().enumerate() {
                let shown = if i == 0 { Language::Ru.tr_tab(part) } else { Language::Ru.tr(part) };
                if shown == *part {
                    missing.insert(format!("{} {part:?}", if i == 0 { "tab" } else { "group" }));
                }
            }
        }
        assert!(missing.is_empty(), "the Russian palette shows these in English:\n{}", missing.into_iter().collect::<Vec<_>>().join("\n"));
    }
}
