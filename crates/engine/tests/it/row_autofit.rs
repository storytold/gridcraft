//! Whole-row and whole-column formatting must re-fit row heights (issue #833), and opening a file keeps the heights that
//! hold their text.

use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::{StyleId, StyleTable};
use serde_json::json;

fn sheet_mut(s: &mut gridcraft_engine::Session) -> &mut gridcraft_engine::model::Sheet {
    std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb).sheet_mut(0).unwrap()
}

#[test]
fn whole_row_font_format_grows_row_height_and_undoes() {
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A5", "values": [["plain big bold"]]})).unwrap();
    let before = s.doc().unwrap().wb.active().unwrap().row_height(4);
    s.execute("home.fontSize", json!({"range": "5:5", "size": 20})).unwrap();
    let after = s.doc().unwrap().wb.active().unwrap().row_height(4);
    assert!(after > before + 10.0, "20pt whole-row format should grow the row: before={before}, after={after}");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().row_height(4), before, "undo must restore the height");
}

#[test]
fn whole_column_font_format_grows_only_rows_with_cells() {
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "A50", "values": [["b"]]})).unwrap();
    s.execute("home.fontSize", json!({"range": "A:A", "size": 20})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(sh.row_height(0) > 30.0 && sh.row_height(49) > 30.0, "rows with cells grow");
    assert!(sh.rows.len() <= 3, "full-column format must fit only rows that have cells, rows map has {} entries", sh.rows.len());
}

#[test]
fn whole_row_format_does_not_resize_custom_height_rows() {
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A5", "values": [["plain big bold"]]})).unwrap();
    {
        let sh = sheet_mut(&mut s);
        let e = sh.rows.entry(4).or_default();
        e.custom = true;
        e.size = Some(25.0);
    }
    s.execute("home.fontSize", json!({"range": "5:5", "size": 20})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().row_height(4), 25.0, "custom-height rows keep their height");
}

#[test]
fn whole_row_format_keeps_hidden_rows_hidden() {
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A5", "values": [["plain big bold"]]})).unwrap();
    let before = s.doc().unwrap().wb.active().unwrap().row_height(4);
    sheet_mut(&mut s).rows.entry(4).or_default().hidden = true;
    s.execute("home.fontSize", json!({"range": "5:5", "size": 20})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    let info = sh.rows.get(&4).unwrap();
    assert!(info.size.unwrap_or(before) > before + 10.0, "hidden row still grows to its font: before={before}, size={:?}", info.size);
    assert!(info.hidden, "formatting a hidden row must not unhide it");
}

#[test]
fn many_merges_fit_rows_the_same_and_skip_merged_cells() {
    // Rows are fitted with one sweep over the sheet's merges; a merged cell still never grows
    // its row, and rows next to thousands of merges still fit.
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    let values: Vec<_> = (0..2_000).map(|i| json!([format!("v{i}")])).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": values})).unwrap();
    {
        let sh = sheet_mut(&mut s);
        sh.merges.push(gridcraft_engine::core::RangeRef::parse("A3:B4").unwrap());
        for i in 0..20_000u32 {
            let row = 4 + i % 1_990;
            sh.merges.push(gridcraft_engine::core::RangeRef::new(
                gridcraft_engine::core::CellRef::new(row, 3 + (i % 7) * 2),
                gridcraft_engine::core::CellRef::new(row + 3, 4 + (i % 7) * 2),
            ));
        }
    }
    s.execute("home.fontSize", json!({"range": "A:A", "size": 20})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    let default = sh.default_row_height;
    assert!(sh.row_height(0) > 30.0 && sh.row_height(1_999) > 30.0, "rows with big text grow");
    assert_eq!(sh.row_height(2), default, "a merged cell does not grow its row");
    assert_eq!(sh.row_height(3), default, "nor any row of the merge");
    assert!(sh.row_height(4) > 30.0 && sh.row_height(1_000) > 30.0, "rows beside other merges grow");
}

/// Points as the pixels the model keeps.
fn px(points: f32) -> f32 {
    points * 96.0 / 72.0
}

/// Saves a workbook whose Normal font is 12 points and opens it again. Its sheet states `default` points as its default
/// row height; each row holds a short text of the given font size, in points, and states the given height, if any.
fn opened(default: f32, rows: &[(f32, Option<f32>)]) -> gridcraft_engine::model::Sheet {
    let mut wb = gridcraft_engine::model::Workbook::new();
    let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
    normal.font.size = 12.0;
    wb.styles = StyleTable::with_default(normal);
    wb.sheet_mut(0).unwrap().default_row_height = px(default);
    for (row, &(size, height)) in (0..).zip(rows) {
        let style = wb.styles.derive(StyleId::DEFAULT, |s| s.font.size = size);
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(row, 0), Value::text("Kale"));
        sh.set_style(CellRef::new(row, 0), style);
        if height.is_some() {
            sh.rows.entry(row).or_default().size = height.map(px);
        }
    }
    let (wb, _) = gridcraft_engine::io::open_bytes("rows.xlsx", &gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    wb.sheet(0).unwrap().clone()
}

#[test]
fn a_row_opens_at_the_sheet_default_height_when_that_holds_its_text() {
    // By ECMA-376 Part 1, 18.3.1.81, a row that states no height has the sheet's default.
    let sh = opened(16.0, &[(12.0, None), (16.0, None)]);
    assert_eq!(sh.row_height(0), sh.default_row_height, "16 points hold 12 point text");
    assert!(sh.row_height(1) > sh.default_row_height, "16 point text still grows its row");
    let sh = opened(15.0, &[(12.0, None)]);
    assert!(sh.row_height(0) > sh.default_row_height, "15 points are too low for 12 point text");
}

#[test]
fn a_row_opens_at_the_height_it_states_when_that_holds_its_text() {
    let sh = opened(16.0, &[(16.0, Some(21.0)), (16.0, Some(18.0))]);
    assert!((sh.row_height(0) - px(21.0)).abs() < 0.01, "21 points hold 16 point text, the row opened at {} px", sh.row_height(0));
    assert!(sh.row_height(1) > px(18.0) + 1.0, "18 points are too low for 16 point text");
}

#[test]
fn opening_grows_only_the_short_automatic_row_to_the_sheet_default() {
    let mut wb = gridcraft_engine::model::Workbook::new();
    let style = wb.styles.derive(StyleId::DEFAULT, |s| s.font.size = 18.0);
    let sh = wb.sheet_mut(0).unwrap();
    sh.default_row_height = 43.0;
    // The line fits in 31 px but not 15. Even the taller estimate (about 33 px) is below the default.
    for row in 0..4 {
        sh.set_value(CellRef::new(row, 0), Value::text("Kale"));
        sh.set_style(CellRef::new(row, 0), style);
    }
    sh.rows.entry(0).or_default().size = Some(15.0);
    sh.rows.entry(1).or_default().size = Some(31.0);
    let custom = sh.rows.entry(3).or_default();
    custom.size = Some(15.0);
    custom.custom = true;

    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let heights = |sh: &gridcraft_engine::model::Sheet| [0, 1, 2, 3].map(|r| (sh.rows.get(&r).and_then(|i| i.size), sh.row_height(r)));
    let (raw, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut expected = heights(raw.sheet(0).unwrap());
    assert_eq!(expected, [(Some(15.0), 15.0), (Some(31.0), 31.0), (None, 43.0), (Some(15.0), 15.0)]);
    let (opened, _) = gridcraft_engine::io::open_bytes("rows.xlsx", &bytes).unwrap();
    expected[0] = expected[2]; // Grow to the default without storing a height.
    assert_eq!(heights(opened.sheet(0).unwrap()), expected);
}

#[test]
fn opening_does_not_round_a_fitting_wrapped_row_down_to_the_estimate() {
    let mut wb = gridcraft_engine::model::Workbook::new();
    let style = wb.styles.derive(StyleId::DEFAULT, |s| {
        s.font.size = 12.0;
        s.align.wrap = true;
    });
    let sh = wb.sheet_mut(0).unwrap();
    let at = CellRef::new(0, 0);
    sh.set_value(at, Value::text("Tea\nKale"));
    sh.set_style(at, style);
    // The two lines need just under the stored height, by less than half a pixel.
    sh.rows.entry(0).or_default().size = Some(px(34.0));
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let (opened, _) = gridcraft_engine::io::open_bytes("rows.xlsx", &bytes).unwrap();
    assert!((opened.sheet(0).unwrap().row_height(0) - px(34.0)).abs() < 0.01);
}
