//! Arrange: Bring Forward, Send Backward, Selection Pane, Align, and the controls Excel disables
//! for a chart. The buttons use Excel's measured widths so the two columns fill the group.
use egui::{Layout, Ui};
use serde_json::json;

use crate::SheetApp;
use crate::icons::Icon;
use crate::widgets::tr;

use super::super::controls::{act, wide_button, wide_split_button};
use super::disabled_wide;

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32) {
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(egui::vec2(165.0, 77.0), Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let (bring, bring_menu) = wide_split_button(ui, Icon::SortAsc, "Bring Forward", "Bring Forward", 165.0);
        if bring.clicked() {
            act(app, "arrange.bringForward", json!({"kind": "chart", "id": id}));
        }
        egui::Popup::menu(&bring_menu).show(|ui| {
            for (label, to_front) in [("Bring Forward", false), ("Bring to Front", true)] {
                if ui.button(tr(ui, label)).clicked() {
                    act(app, "arrange.bringForward", json!({"kind": "chart", "id": id, "toFront": to_front}));
                    ui.close();
                }
            }
        });
        let (send, send_menu) = wide_split_button(ui, Icon::SortDesc, "Send Backward", "Send Backward", 146.0);
        if send.clicked() {
            act(app, "arrange.sendBackward", json!({"kind": "chart", "id": id}));
        }
        egui::Popup::menu(&send_menu).show(|ui| {
            for (label, to_back) in [("Send Backward", false), ("Send to Back", true)] {
                if ui.button(tr(ui, label)).clicked() {
                    act(app, "arrange.sendBackward", json!({"kind": "chart", "id": id, "toBack": to_back}));
                    ui.close();
                }
            }
        });
        if wide_button(ui, Icon::SheetList, "Selection Pane", "Selection Pane", false, 161.0).clicked() {
            act(app, "ui.selectionPane", json!({}));
        }
    });
    ui.allocate_ui_with_layout(egui::vec2(108.0, 77.0), Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let align = wide_button(ui, Icon::AlignLeft, "Align", "Align", true, 101.0);
        egui::Popup::menu(&align).show(|ui| {
            for (label, value) in [
                ("Align Left", "left"),
                ("Align Center", "center"),
                ("Align Right", "right"),
                ("Align Top", "top"),
                ("Align Middle", "middle"),
                ("Align Bottom", "bottom"),
            ] {
                // One object has nothing to align against; Excel disables these entries.
                ui.add_enabled(false, egui::Button::new(tr(ui, label))).on_disabled_hover_text(tr(ui, "Alignment needs more than one object"));
                let _ = value;
            }
        });
        ui.allocate_ui_with_layout(egui::vec2(108.0, 23.0), Layout::left_to_right(egui::Align::Min), |ui| {
            disabled_wide(ui, Icon::Group, "Group", "Group", "Group is not available for a chart", true, 108.0);
        });
        ui.allocate_ui_with_layout(egui::vec2(86.0, 23.0), Layout::left_to_right(egui::Align::Min), |ui| {
            disabled_wide(ui, Icon::Orientation, "Rotate", "Rotate", "Rotate is not available for a chart", true, 86.0);
        });
    });
}
