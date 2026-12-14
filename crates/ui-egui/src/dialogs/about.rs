use super::Dialog;

/// Help ▸ About GridCraft: the app, its contributors and the AI models that helped. The credits
/// are compiled in (`crate::credits`, docs/contributors.md). An embedding page can leave out the
/// community link (`show_community`), which would lead its users out of the page.
pub(super) fn about(ui: &mut egui::Ui, d: &mut Dialog, show_community: bool) {
    ui.horizontal(|ui| {
        for tab in ["About", "Contributors", "Models"] {
            if ui.selectable_label(d.tab == tab, tab).clicked() {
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
            ui.label(format!("Version {}", crate::channel::version()));
            if let Some(commit) = crate::channel::commit() {
                ui.label(egui::RichText::new(format!("Built from {commit}")).small());
            }
            ui.add_space(4.0);
            ui.label("A clean-room, open-source, Rust-native spreadsheet. Part of ArtCraft.");
            ui.hyperlink_to("getartcraft.com/apps/gridcraft", "https://getartcraft.com/apps/gridcraft");
            if show_community {
                ui.hyperlink_to("Join the ArtCraft Discord", "https://discord.gg/artcraft");
            }
        }
    }
}
