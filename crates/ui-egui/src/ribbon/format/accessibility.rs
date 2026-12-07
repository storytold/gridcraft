//! Accessibility: the Alt Text pane toggle.
use egui::Ui;

use crate::SheetApp;
use crate::icons::Icon;
use crate::widgets::small_toggle_button;

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui) {
    let on = app.grid.pane.as_deref() == Some("altText");
    ui.add_space(10.0);
    if small_toggle_button(ui, Icon::Note, "Alt Text", "Alt Text", on).clicked() {
        app.grid.pane = if on { None } else { Some("altText".into()) };
    }
}
