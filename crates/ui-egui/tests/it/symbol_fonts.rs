//! Cells in a symbol font that isn't installed show its symbols: a check mark is the letter `P` in
//! Wingdings 2 (#5401).

use egui::Shape;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, fonts, theme};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "H9"})).unwrap();
    crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        crate::common::app(s),
    )
}

fn set(h: &mut Harness, cell: &str, text: &str, font: &str) {
    h.state_mut().run("cell.set", json!({"cell": cell, "input": text})).unwrap();
    h.state_mut().run("home.fontName", json!({"range": cell, "name": font})).unwrap();
}

fn collect_text(shape: &Shape, texts: &mut Vec<String>) {
    match shape {
        Shape::Text(t) => texts.push(t.galley.text().to_string()),
        Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_text(s, texts)),
        _ => {}
    }
}

/// Without Craft's fonts, the tests have glyphs for the Greek letters of Symbol only.
fn has_glyphs_for(font: &str) -> bool {
    theme::craft_fonts_loaded() || matches!(font, "Symbol" | "Arial")
}

fn painted(h: &mut Harness) -> Vec<String> {
    h.run_steps(4);
    let mut texts = Vec::new();
    h.output().shapes.iter().for_each(|s| collect_text(&s.shape, &mut texts));
    texts
}

#[test]
fn letters_in_a_symbol_font_show_as_its_symbols() {
    let mut h = harness();
    let cells = [
        ("A1", "PPO", "Wingdings 2", "🗸🗸🗴"),
        ("A2", "üü", "wingdings", "✓✓"),
        ("A3", "aar", "Webdings", "✔✔🗙"),
        ("A4", "abS", "Symbol", "αβΣ"),
        ("A5", "\u{f0fc}\u{f0fc}", "Wingdings", "✓✓"),
        ("A6", "PPO", "Arial", "PPO"),
    ];
    let cells = || cells.into_iter().filter(|(_, _, font, _)| has_glyphs_for(font));
    for (cell, text, font, _) in cells() {
        set(&mut h, cell, text, font);
    }
    let texts = painted(&mut h);
    for (cell, text, font, shown) in cells() {
        assert!(texts.iter().any(|t| t == shown), "{cell}: {text} in {font} shows as {shown}, painted: {texts:?}");
    }
}

/// The embedded fonts have the usual marks, so they don't show as empty boxes.
#[test]
fn the_usual_marks_have_a_glyph() {
    if !has_glyphs_for("Wingdings") {
        return;
    }
    let ctx = egui::Context::default();
    ctx.set_fonts(theme::pinned_font_definitions());
    ctx.run_ui(egui::RawInput::default(), |_ui| {}).textures_delta.clear();
    let font = egui::FontId::new(14.0, egui::FontFamily::Name(theme::CELL.into()));
    for (family, marks) in [("Wingdings", "\u{a8}oûüýþ"), ("Wingdings 2", "OPQRST£"), ("Webdings", "ar")] {
        let shown = fonts::shown_text(family, false, false, marks);
        let missing: String = shown.chars().filter(|&c| !ctx.fonts_mut(|f| f.has_glyph(&font, c))).collect();
        assert_eq!(missing, "", "{family}: no glyph");
    }
}

#[test]
fn numbers_in_a_symbol_font_show_its_symbols_but_keep_the_overflow_marks() {
    let numbers = [("A1", "12", "General"), ("A2", "12", "_(* #,##0_)"), ("A3", "123456789012", "General"), ("A4", "123456789012", "0.00")];
    // Symbol has the usual digits, and is narrower.
    for (font, twelve, width) in [("Symbol", "12", 36), ("Webdings", "🗖🗗", 60)].into_iter().filter(|(font, ..)| has_glyphs_for(font)) {
        let mut h = harness();
        for (cell, text, code) in numbers {
            set(&mut h, cell, text, font);
            h.state_mut().run("home.numberFormat", json!({"range": cell, "code": code})).unwrap();
        }
        h.state_mut().run("home.columnWidth", json!({"cols": "A:A", "width": width})).unwrap();
        // Only the cells: the row headers have a 12 too.
        h.state_mut().run("view.headings", json!({"on": false})).unwrap();
        let texts = painted(&mut h);
        assert_eq!(texts.iter().filter(|t| t.trim() == twelve).count(), 2, "{font}: {texts:?}");
        assert_eq!(texts.iter().filter(|t| !t.is_empty() && t.chars().all(|c| c == '#')).count(), 2, "{font}: {texts:?}");
    }
}

/// The symbol is for display only: the cell keeps the letter and the font it came with.
#[test]
fn the_cell_keeps_its_letter_and_font() {
    let mut h = harness();
    set(&mut h, "A1", "a", "Symbol");
    assert!(painted(&mut h).iter().any(|t| t == "α"));
    let cell = h.state_mut().run("cell.get", json!({"cell": "A1"})).unwrap();
    assert_eq!((&cell["value"], &cell["style"]["font"]["name"]), (&json!("a"), &json!("Symbol")));
}

#[test]
fn autofit_measures_the_symbols() {
    let mut h = harness();
    set(&mut h, "A1", "llllllllllllllllllll", "Wingdings");
    set(&mut h, "B1", "llllllllllllllllllll", "Arial");
    painted(&mut h);
    h.state_mut().run("home.autofitColumnWidth", json!({"cols": "A:B"})).unwrap();
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    assert!(sheet.col_width(0) > 1.5 * sheet.col_width(1), "a circle is wider than l: {} and {}", sheet.col_width(0), sheet.col_width(1));
}
