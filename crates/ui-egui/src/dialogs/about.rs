use super::Dialog;
use crate::i18n;

/// Help ▸ About GridCraft: the app, its contributors and the AI models that helped. The credits
/// are compiled in (`crate::credits`, docs/contributors.md).
pub(super) fn about(ui: &mut egui::Ui, d: &mut Dialog) {
    let lang = i18n::current(ui.ctx());
    ui.horizontal(|ui| {
        for tab in ["About", "Contributors", "Models"] {
            if ui.selectable_label(d.tab == tab, lang.tr(tab)).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.separator();
    match d.tab.as_str() {
        "Contributors" => crate::credits::contributors_ui(ui),
        "Models" => crate::credits::models_ui(ui),
        _ => {
            ui.heading(crate::channel::name());
            ui.label(lang.tr_fill("Version {version}", &[("version", crate::channel::version())]));
            if let Some(commit) = crate::channel::commit() {
                ui.label(egui::RichText::new(lang.tr_fill("Built from {commit}", &[("commit", commit)])).small());
            }
            ui.add_space(4.0);
            ui.label(lang.tr("A clean-room, open-source, Rust-native spreadsheet. Part of ArtCraft."));
            ui.hyperlink_to("getartcraft.com/apps/gridcraft", "https://getartcraft.com/apps/gridcraft");
            ui.hyperlink_to(lang.tr("Join the ArtCraft Discord"), "https://discord.gg/artcraft");
        }
    }
}
