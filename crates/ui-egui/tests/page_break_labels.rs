//! Page Break Preview labels repaint in every interface language with cached pagination.
use egui::vec2;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, grid, i18n::Language};
use serde_json::json;

/// Opens a synthetic paginated sheet using the existing Page Break Preview commands.
fn harness(grid_only: bool) -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("pageLayout.pageSetup", json!({"printArea":"B2:L30","rowBreaks":[12],"colBreaks":["G"]})).unwrap();
    session.execute("view.pageBreakPreview", json!({})).unwrap();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 1100.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            if grid_only {
                grid::show(app, ui);
            } else {
                app.ui(ui);
            }
        },
        SheetApp::new(session, Default::default()),
    );
    h.run_steps(4);
    h
}

/// Page labels repaint in every interface language without changing the cached sheet pagination.
#[test]
fn page_labels_follow_every_interface_language() {
    // Paint the real grid in isolation: the runner may lack fonts for unrelated ribbon text.
    let mut h = harness(true);
    for language in Language::ALL {
        let label = language.tr("Page {page}").replace("{page}", "1");
        h.state_mut().ui.language = language;
        h.run_steps(4);
        assert!(
            h.output().shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==label.as_str())),
            "{language:?}: {label} must be painted"
        );
    }
}

/// A language command repaints cached page labels on the first frame without a font-order change.
#[test]
fn page_label_repaints_on_language_change_with_cached_pagination() {
    let mut h = harness(false);
    assert!(h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Page 1")));
    h.state_mut().run("app.language.set", json!({"language":"es"})).unwrap();
    h.run_steps(1);
    let spanish = Language::Es.tr("Page {page}").replace("{page}", "1");
    assert!(
        h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == spanish.as_str())),
        "the translated label must be painted on the first frame after the language change"
    );
}

/// Japanese changes the Han font order: repaint cached labels once egui activates the new fonts.
#[test]
fn page_label_repaints_after_japanese_font_change() {
    let mut h = harness(false);
    for language in [Language::Ja, Language::En] {
        let label = language.tr("Page {page}").replace("{page}", "1");
        h.state_mut().run("app.language.set", json!({"language":language.code()})).unwrap();
        h.run_steps(1);
        assert!(!h.state().fonts_ready, "font definitions must activate before painting");
        h.run_steps(1);
        assert!(h.state().fonts_ready);
        assert!(
            h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label.as_str())),
            "{language:?}: cached page labels must repaint after the font transition"
        );
    }
}
