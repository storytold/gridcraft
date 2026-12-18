//! Column widths count in digits of the workbook's Normal font (ECMA-376 Part 1, §18.3.1.13).

use super::minimal;
use crate::{read_xlsx, write_xlsx};

const STYLES_REL: &str =
    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#;
const BODY: &str = r#"<cols><col min="1" max="1" width="20" customWidth="1"/></cols><sheetData/>"#;

/// A one-sheet package whose Normal font is `name` at `size` points, column A 20 characters wide.
fn book(name: &str, size: u32) -> Vec<u8> {
    let styles = format!(
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="{size}"/><name val="{name}"/></font></fonts><cellXfs count="1"><xf numFmtId="0" fontId="0"/></cellXfs></styleSheet>"#
    );
    minimal(BODY, &[("xl/styles.xml", &styles)], STYLES_REL, "")
}

#[test]
fn a_larger_normal_font_widens_stored_and_default_columns() {
    let (calibri, _) = read_xlsx(&book("Calibri", 11)).unwrap();
    let (simsun, _) = read_xlsx(&book("宋体", 12)).unwrap();
    let (calibri, simsun) = (calibri.sheet(0).unwrap(), simsun.sheet(0).unwrap());
    assert!(simsun.col_width(0) > calibri.col_width(0), "{} vs {}", simsun.col_width(0), calibri.col_width(0));
    assert!(simsun.default_col_width > calibri.default_col_width, "{} vs {}", simsun.default_col_width, calibri.default_col_width);
}

#[test]
fn widths_in_a_larger_normal_font_survive_a_save() {
    let (wb, _) = read_xlsx(&book("宋体", 12)).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let (before, after) = (wb.sheet(0).unwrap(), back.sheet(0).unwrap());
    assert_eq!(after.col_width(0), before.col_width(0));
    assert_eq!(after.default_col_width, before.default_col_width);
}

#[test]
fn widths_count_in_the_named_normal_style_font_not_cell_format_zero() {
    // Cell format 0 in 12 points, the Normal style in 11: widths count in the Normal style's digits.
    let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="12"/><name val="Calibri"/></font><font><sz val="11"/><name val="Calibri"/></font></fonts><cellStyleXfs count="1"><xf numFmtId="0" fontId="1"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" xfId="0"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;
    let (mixed, _) = read_xlsx(&minimal(BODY, &[("xl/styles.xml", styles)], STYLES_REL, "")).unwrap();
    let (calibri, _) = read_xlsx(&book("Calibri", 11)).unwrap();
    assert_eq!(mixed.sheet(0).unwrap().col_width(0), calibri.sheet(0).unwrap().col_width(0));
}

#[test]
fn a_default_from_a_wide_base_width_survives_a_save() {
    // 254 characters of 9-point digits round up past the widest default a file can store.
    let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="9"/><name val="Calibri"/></font></fonts><cellXfs count="1"><xf numFmtId="0" fontId="0"/></cellXfs></styleSheet>"#;
    let body = r#"<sheetFormatPr baseColWidth="254" defaultRowHeight="15"/><sheetData/>"#;
    let (wb, _) = read_xlsx(&minimal(body, &[("xl/styles.xml", styles)], STYLES_REL, "")).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(back.sheet(0).unwrap().default_col_width, wb.sheet(0).unwrap().default_col_width);
}
