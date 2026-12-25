use super::show::ok_cancel;
use super::{Dialog, Json, json};
use crate::controls::EditorUi as _;
use craft_ui::{
    choice::{Radio, RadioGroup},
    contract::{Bind, Props, Show, ShowContainer},
};

/// Zoom's Magnification presets, as `preset` values and labels, in Excel's order.
const ZOOM_PRESETS: [(&str, &str); 5] = [("200", "200%"), ("100", "100%"), ("75", "75%"), ("50", "50%"), ("25", "25%")];

/// The `preset` that shows a zoom percentage: its Magnification entry, or Custom.
pub(super) fn zoom_preset(percent: f64) -> &'static str {
    ZOOM_PRESETS.iter().map(|(val, _)| *val).find(|val| val.parse::<f64>().ok() == Some(percent)).unwrap_or("custom")
}

/// View › Zoom, laid out as Excel's: one Magnification column of 200% to 25%, Fit selection and
/// Custom with its percentage box. The current zoom is pre-selected; typing a percentage
/// selects Custom; Fit selection zooms so the selected cells fill the grid.
pub(super) fn zoom(ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let cur = d.values.get("preset").and_then(Json::as_str).unwrap_or("custom").to_string();
    ui.caption(egui::RichText::new(lang.tr("Magnification")).strong());
    let mut selected = cur.clone();
    let mut percent = d.values.get("percent").and_then(Json::as_f64).unwrap_or(100.0).round() as i64;
    let original = percent;
    RadioGroup::new(lang.tr("Magnification"), Bind::bound(&mut selected)).show(ui, |ui, _| {
        for (val, text) in ZOOM_PRESETS {
            Radio::new(val.to_owned()).label(text).show(ui);
        }
        Radio::new("fit".to_owned()).label(lang.tr("Fit selection")).show(ui);
        ui.horizontal(|ui| {
            Radio::new("custom".to_owned()).label(format!("{}:", lang.tr("Custom"))).show(ui);
            ui.add(crate::controls::number::Number::new(&mut percent).range(10..=400)).accessible_name(lang.tr("Custom"));
            ui.caption("%");
        });
    });
    if percent != original {
        d.set_value("percent", json!(percent));
        selected = "custom".into();
    }
    if selected != cur {
        d.set_value("preset", json!(selected));
    }
    ok_cancel(ui, confirm, open);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SheetApp;
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn changing_magnification_only_commits_the_chosen_preset_on_ok() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.open_dialog("zoom", json!({}));
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        app.before_input(&ctx);
        let mut h = egui_kittest::Harness::builder()
            .with_context(ctx.clone())
            .with_size(egui::vec2(800.0, 600.0))
            .build_ui_state(|ui, app: &mut SheetApp| crate::dialogs::show(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_label("75%").click();
        h.run_steps(3);
        assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], "75");
        h.get_by_label("50%").click();
        h.run_steps(3);
        assert_eq!(h.state().dialog.as_ref().unwrap().values["preset"], "50");
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().zoom, 100);
        h.get_by_label("   OK   ").click();
        h.run_steps(3);
        assert!(h.state().dialog.is_none());
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().zoom, 50);
    }
}
