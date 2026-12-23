//! Cells in Calibri on a machine that doesn't have the font.

use egui::Shape;
use gridcraft_ui_egui::theme;
use serde_json::json;

/// A file counts its column widths in digits of the workbook's own font (ECMA-376 Part 1, 18.3.1.13), so a number that
/// fits its column in Calibri must not turn into #### where the font is missing.
#[test]
fn a_number_in_a_missing_calibri_still_fits_its_column() {
    if !theme::craft_fonts_loaded() {
        assert!(!theme::craft_fonts_required(), "CRAFT_FONTS_REQUIRED=1 but no craft-fonts faces were embedded");
        return;
    }
    let mut session = crate::support::blank_session();
    for (cell, font) in [("A1", "Calibri"), ("A2", "Calibri (Body)"), ("A3", "Made Up")] {
        session.execute("cell.set", json!({"cell": cell, "input": "1234567.25"})).unwrap();
        let style = json!({"num_fmt": "#,##0.00", "font": {"name": font, "size": 11}});
        session.execute("home.formatCells", json!({"range": cell, "style": style})).unwrap();
    }
    // Room for 81 points: the amount takes 78 in Calibri's widths and 85 in the test set's cell face.
    session.execute("home.columnWidth", json!({"cols": "A:A", "width": 86})).unwrap();
    let h = crate::support::harness(session, 4);
    let painted = |is: fn(&str) -> bool| h.output().shapes.iter().filter(|s| matches!(&s.shape, Shape::Text(t) if is(t.galley.text()))).count();
    let (values, hashes) = (painted(|text| text == "1,234,567.25"), painted(|text| text.starts_with("##")));
    assert_eq!((values, hashes), (2, 1), "Calibri keeps its values, also with its theme role in the name; another font has no room for one");
}
