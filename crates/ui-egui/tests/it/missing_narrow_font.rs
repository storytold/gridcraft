//! Cells in a narrow font that isn't installed.

use egui::{FontFamily, Shape};
use gridcraft_ui_egui::theme;
use serde_json::json;

/// A file counts its column widths in digits of the workbook's own font (ECMA-376 Part 1, 18.3.1.13), so in a wide
/// substitute the numbers of a narrow font no longer fit and turned into ####.
#[test]
fn a_number_in_a_missing_narrow_font_still_fits_its_column() {
    let mut session = crate::support::blank_session();
    for (cell, font) in [("A1", "Made Up"), ("A2", "Made Up Narrow"), ("A3", "Made Up Condensed")] {
        session.execute("cell.set", json!({"cell": cell, "input": "-1234.5"})).unwrap();
        let style = json!({"num_fmt": "\"$\"#,##0.00", "font": {"name": font, "size": 12}});
        session.execute("home.formatCells", json!({"range": cell, "style": style})).unwrap();
    }
    session.execute("home.columnWidth", json!({"cols": "A:A", "width": 90})).unwrap();
    let mut h = crate::support::harness(session, 4);
    // Two bundled faces stand in for the host's: the monospaced one is too wide for the column, the other isn't.
    let mut fonts = theme::pinned_font_definitions();
    let cell_chain = fonts.families[&FontFamily::Name("cell".into())].clone();
    for (role, face) in [("cell", "Hack"), ("cell-narrow", "Ubuntu-Light")] {
        fonts.families.insert(FontFamily::Name(role.into()), [&[face.to_string()], &cell_chain[..]].concat());
    }
    h.ctx.set_fonts(fonts);
    h.run_steps(4);
    let painted = |is: fn(&str) -> bool| h.output().shapes.iter().filter(|s| matches!(&s.shape, Shape::Text(t) if is(t.galley.text()))).count();
    let (values, hashes) = (painted(|text| text == "-$1,234.50"), painted(|text| text.starts_with("##")));
    assert_eq!((values, hashes), (2, 1), "the narrow fonts keep their values; the wide substitute has no room for one");
}
