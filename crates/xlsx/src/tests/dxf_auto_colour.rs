//! A conditional format whose font colour is stated as automatic (`<color auto="1"/>`, a rule that sets the text back to the
//! automatic colour) keeps saying so through an open and a save (ECMA-376 Part 1 §18.8.14 `dxf`, §18.8.3 `color`).

use std::io::Read;

use super::minimal;
use crate::{read_xlsx, write_xlsx};

/// A minimal styles part whose two differential formats are: automatic font colour with a yellow fill, and bold.
fn styles() -> String {
    let stated_auto = format!("<dxf><font><color {}=\"1\"/></font><fill><patternFill><bgColor rgb=\"FFFFFF00\"/></patternFill></fill></dxf>", "auto");
    let parts: [&str; 10] = [
        "<?xml version=\"1.0\"?><styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>",
        "<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>",
        "<borders count=\"1\"><border/></borders>",
        "<cellStyleXfs count=\"1\"><xf/></cellStyleXfs>",
        "<cellXfs count=\"1\"><xf/></cellXfs>",
        "<dxfs count=\"2\">",
        &stated_auto,
        "<dxf><font><b/></font></dxf>",
        "</dxfs></styleSheet>",
    ];
    parts.concat()
}
const STYLES_REL: &str =
    r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#;

fn saved_styles() -> String {
    let body = r#"<sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData><conditionalFormatting sqref="A1"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>5</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="B1"><cfRule type="cellIs" dxfId="1" priority="2" operator="greaterThan"><formula>5</formula></cfRule></conditionalFormatting>"#;
    let bytes = minimal(body, &[("xl/styles.xml", styles().as_str())], STYLES_REL, "");
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(saved)).unwrap();
    let mut out = String::new();
    zip.by_name("xl/styles.xml").unwrap().read_to_string(&mut out).unwrap();
    out
}

#[test]
fn a_rule_that_sets_the_font_colour_to_automatic_says_so_when_saved() {
    let styles = saved_styles();
    let dxfs = &styles[styles.find("<dxfs").expect("dxfs")..];
    assert_eq!(dxfs.matches("<color auto=").count(), 1, "{dxfs}");
}
