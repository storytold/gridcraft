use super::Dialog;
use crate::controls::EditorUi as _;

/// Help ▸ About GridCraft: the app, its contributors and the AI models that helped. The credits
/// are compiled in (`crate::credits`, docs/contributors.md).
pub(super) fn about(ui: &mut egui::Ui, d: &mut Dialog) {
    ui.horizontal(|ui| {
        for tab in ["About", "Contributors", "Models"] {
            if ui.choice(d.tab == tab, tab).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.rule();
    match d.tab.as_str() {
        "Contributors" => crate::credits::contributors_ui(ui),
        "Models" => crate::credits::models_ui(ui),
        _ => {
            ui.caption(egui::RichText::new(crate::channel::name()).heading());
            ui.add(egui::Label::new(format!("Version {}", crate::channel::version())).selectable(true));
            if let Some(commit) = crate::channel::commit() {
                ui.add(egui::Label::new(egui::RichText::new(format!("Built from {commit}")).small()).selectable(true));
            }
            ui.add_space(4.0);
            ui.caption("A clean-room, open-source, Rust-native spreadsheet. Part of ArtCraft.");
            ui.web_link("getartcraft.com/apps/gridcraft", "https://getartcraft.com/apps/gridcraft");
            ui.web_link("Join the ArtCraft Discord", "https://discord.gg/artcraft");
        }
    }
}
