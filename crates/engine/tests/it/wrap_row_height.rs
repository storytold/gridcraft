//! #1969: a wrapped cell's row must fit WORD-wrapped lines, not the character-fit
//! estimate (words can't split, so each drawn line ends early and narrow columns
//! need more lines than width/estimate suggests).

use std::io::{Cursor, Write};

use gridcraft_engine::Session;
use gridcraft_engine::io::base64_encode;
use serde_json::json;

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn row_height(s: &mut Session, row: u32) -> f32 {
    s.doc().unwrap().wb.active().unwrap().row_height(row)
}

#[test]
fn wrapped_row_fits_word_wrapped_lines() {
    let mut s = session();
    // Column fits ~10 characters; six-character words mean only one word per line.
    s.execute("home.columnWidth", json!({"cols": "A:A", "chars": 10})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "aaaaaa bbbbbb cccccc dddddd"})).unwrap();
    let plain = row_height(&mut s, 0);
    s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
    let wrapped = row_height(&mut s, 0);
    // Word wrap: 4 lines (one word each). The old estimate: ceil(28/10) = 3 lines.
    // Line height at 11pt is ~19.8, so 4 lines need ~79 vs ~59 for 3.
    assert!(wrapped >= plain + 3.0 * 19.0, "4 word-wrapped lines must grow the row by ~4 line heights: plain={plain}, wrapped={wrapped}");
}

#[test]
fn issue_repro_nasa_sentence() {
    let mut s = session();
    s.execute("home.columnWidth", json!({"cols": "A:A", "chars": 12})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Since the 1960s, NASA has left hardware across the solar system\u{2013}on the Moon, on Mars, and in deep space."}))
        .unwrap();
    s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
    let h = row_height(&mut s, 0);
    // Excel shows this at ~10 lines in a 12-char column; the character estimate undercounts.
    assert!(h >= 9.0 * 19.0, "NASA sentence in a 12-char column needs ~10 lines, got height {h}");
}

/// A new workbook's package with its styles and its sheet replaced.
pub(super) fn package(styles: &str, sheet: &str) -> Vec<u8> {
    let blank = gridcraft_xlsx::write_xlsx(&gridcraft_engine::model::Workbook::new()).unwrap();
    let mut blank = zip::ZipArchive::new(Cursor::new(blank)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..blank.len() {
        let mut part = blank.by_index(i).unwrap();
        let name = part.name().unwrap().into_owned();
        out.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        match name.as_str() {
            "xl/styles.xml" => out.write_all(styles.as_bytes()).unwrap(),
            "xl/worksheets/sheet1.xml" => out.write_all(sheet.as_bytes()).unwrap(),
            _ => {
                std::io::copy(&mut part, &mut out).unwrap();
            }
        }
    }
    out.finish().unwrap().into_inner()
}

/// A cell font may leave out its size (ECMA-376 Part 1, 18.8.22). Its text is then as large as the
/// Normal style's, 10 points here, and wraps to the three lines that the file's row has room for.
#[test]
fn a_row_set_for_the_normal_size_holds_wrapped_text_whose_font_states_no_size() {
    let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <fonts count="2"><font><sz val="10"/><name val="Arial"/></font><font><name val="Arial"/></font></fonts>
        <cellXfs count="2"><xf fontId="0"/><xf fontId="1"><alignment wrapText="1"/></xf></cellXfs></styleSheet>"#;
    let text = "Boxes for the north store and crates for the harbour";
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <cols><col min="1" max="1" width="18" customWidth="1"/></cols><sheetData>
        <row r="1" ht="51" customHeight="1"><c r="A1" s="1" t="inlineStr"><is><t>{text}</t></is></c></row>
        <row r="2" ht="15" customHeight="1"><c r="A2" s="1" t="inlineStr"><is><t>{text}</t></is></c></row>
        </sheetData></worksheet>"#
    );
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "wrapped.xlsx", "base64": base64_encode(&package(styles, &sheet))})).unwrap();
    let set = row_height(&mut s, 0);
    let short = row_height(&mut s, 1);
    s.execute("home.autofitRowHeight", json!({"rows": "1:2"})).unwrap();
    let needed = row_height(&mut s, 0);
    let grown = row_height(&mut s, 1);
    assert!(needed <= set, "every line fits the row that the file sets: needed {needed}, set {set}");
    assert!(grown > short, "autofit must grow the short row beyond {short}");
    assert!((grown - needed).abs() < 0.5, "the same text needs the same height: {grown} vs {needed}");
}
