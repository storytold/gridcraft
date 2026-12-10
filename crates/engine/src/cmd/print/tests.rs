use gridcraft_model::{Sparkline, SparklineKind};
use serde_json::json;

use super::*;

fn s() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}
fn pdf_of(s: &mut Session, p: Json) -> (Vec<u8>, u64) {
    let r = s.execute("file.exportPdf", p).unwrap();
    let bytes = crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap();
    (bytes, r["pages"].as_u64().unwrap())
}
fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}
fn arabic_face_available() -> bool {
    let mut doc = gridcraft_pdf::PdfDoc::new();
    doc.add_page(100.0, 100.0).text(0.0, 50.0, 10.0, Font::Helvetica, [0, 0, 0], "مرحبا");
    !doc.missing_arabic_font()
}

#[test]
fn editing_page_boundaries_follow_paper_and_orientation_without_changing_print_range() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().print.paper = "A4".into();
    let overlay = |wb: &Workbook| {
        let layout = layout_sheet(wb, 0, &PrintOptions::default(), None).unwrap();
        let original = (layout.area, layout.row_bands.clone(), layout.col_bands.clone(), layout.pages.clone());
        let (rows, cols) = page_break_bands(wb.sheet(0).unwrap(), &layout);
        assert_eq!((layout.area, layout.row_bands.clone(), layout.col_bands.clone(), layout.pages.clone()), original);
        assert_eq!(layout.row_bands.len(), 1);
        assert_eq!(layout.col_bands.len(), 1);
        (rows[0].1, cols[0].1)
    };
    let portrait = overlay(&wb);
    assert!(portrait.0 > 0 && portrait.1 > 0, "an empty one-page sheet still shows its capacity");
    wb.sheet_mut(0).unwrap().print.orientation = Orientation::Landscape;
    let landscape = overlay(&wb);
    assert!(landscape.1 > portrait.1 && landscape.0 < portrait.0);
    wb.sheet_mut(0).unwrap().print.paper = "A3".into();
    let larger = overlay(&wb);
    assert!(larger.0 > landscape.0 && larger.1 > landscape.1);
}

#[test]
fn right_to_left_sheets_mirror_link_rectangles_and_targets() {
    fn numbers_after(pdf: &[u8], key: &str, n: usize) -> Vec<f32> {
        let text = String::from_utf8_lossy(pdf);
        let at = text.find(key).unwrap() + key.len();
        text[at..].split([' ', ']']).filter_map(|t| t.parse().ok()).take(n).collect()
    }
    let mut s = s();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://example.org/report"})).unwrap();
    s.execute("insert.link", json!({"cell": "A2", "target": "Sheet1!B60"})).unwrap();
    s.execute("cell.set", json!({"cell": "B60", "input": "Destination"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    let axis = numbers_after(&ltr, "/MediaBox [", 4)[2];
    let (l, r) = (numbers_after(&ltr, "/Rect [", 4), numbers_after(&rtl, "/Rect [", 4));
    assert!((r[0] - (axis - l[2])).abs() < 0.01 && (r[2] - (axis - l[0])).abs() < 0.01, "{l:?} mirrors to {r:?}");
    assert_eq!(r[1], l[1]);
    let b_width = s.doc().unwrap().wb.active().unwrap().col_width(1);
    let (lx, rx) = (numbers_after(&ltr, "/XYZ ", 1)[0], numbers_after(&rtl, "/XYZ ", 1)[0]);
    let k = (l[2] - l[0]) / s.doc().unwrap().wb.active().unwrap().col_width(0);
    assert!((rx - (axis - lx - b_width * k)).abs() < 0.01, "target {lx} mirrors to {rx}");
}

#[test]
fn chart_data_table_prints_formatted_values_and_follows_recalculation() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 1234], ["Q2", 5678]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "B2:B3", "format": "#,##0.00"})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "at": "D2", "type": "column"})).unwrap();
    let (off, pages) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(pages, 1);
    let count = |bytes: &[u8], text: &str| String::from_utf8_lossy(bytes).matches(text).count();
    s.execute("chart.set", json!({"dataTable": true})).unwrap();
    let (on, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(count(&on, "(1,234.00) Tj"), count(&off, "(1,234.00) Tj") + 1);
    assert_eq!(count(&on, "(5,678.00) Tj"), count(&off, "(5,678.00) Tj") + 1);
    s.execute("cell.set", json!({"cell": "B2", "input": "=1000+111"})).unwrap();
    let (updated, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert!(!contains(&updated, "(1,234.00) Tj"));
    assert!(count(&updated, "(1,111.00) Tj") >= 2, "cell and chart data table both print the new value");
}

#[test]
fn print_range_covers_text_overflowing_the_last_column() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "AAAAAAAAAAAAAAAAAAAA"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:C1");
    // Text from an earlier column that runs past the last used one counts too.
    s.execute("cell.set", json!({"cell": "B2", "input": "x"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:C2");
    // A print area set by the user is kept as it is.
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:B2"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:B2");
}

#[test]
fn print_range_ignores_overflowing_text_in_hidden_rows_and_columns() {
    let long = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let mut rows = s();
    rows.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    rows.execute("cell.set", json!({"cell": "A2", "input": long})).unwrap();
    rows.execute("home.hideRows", json!({"rows": "2:2"})).unwrap();
    let pv = rows.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1");
    rows.execute("home.unhideRows", json!({"rows": "2:2"})).unwrap();
    let pv = rows.execute("file.printPreview", json!({})).unwrap();
    assert_ne!(pv["pageList"][0]["columns"], "A:A", "visible long text still widens the range");

    let mut cols = s();
    cols.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    cols.execute("cell.set", json!({"cell": "C1", "input": long})).unwrap();
    cols.execute("home.hideColumns", json!({"cols": "C:C"})).unwrap();
    let pv = cols.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1");
}

#[test]
fn pdf_export_keeps_safe_links_on_their_printed_pages() {
    let mut s = s();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://example.org/report"})).unwrap();
    s.execute("insert.link", json!({"cell": "A2", "target": "Sheet1!A60"})).unwrap();
    s.execute("insert.link", json!({"cell": "A3", "target": "file:///private/report"})).unwrap();
    s.execute("cell.set", json!({"cell": "A60", "input": "Destination"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 2);
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Link").count(), 2);
    assert!(text.contains("/URI (https://example.org/report)"));
    assert!(text.contains("/Dest [") && text.contains("/XYZ "));
    assert!(!text.contains("/URI (file:"));

    // A link to a cell omitted by the selected print range must not point to a nonexistent
    // destination. The external link in the selected range remains clickable.
    let (cropped, _) = pdf_of(&mut s, json!({"range": "A1:A3"}));
    let cropped = String::from_utf8_lossy(&cropped);
    assert_eq!(cropped.matches("/Subtype /Link").count(), 1);
    assert!(!cropped.contains("/Dest ["));
}

#[test]
fn pdf_export_rotates_a_shape_outline_and_its_text() {
    let make_page = |rotation| {
        let mut s = s();
        let id = s
            .execute(
                "insert.shape",
                json!({"kind": "rectangle", "at": "A1", "width": 120, "height": 60, "text": "TURNED", "fill": "#FF0000", "line": "#0000FF"}),
            )
            .unwrap()["shape"]
            .as_u64()
            .unwrap();
        if rotation != 0 {
            s.execute("object.move", json!({"kind": "shape", "id": id, "at": "A1", "rotation": rotation})).unwrap();
        }
        pdf_pages(&mut s).remove(0)
    };
    let upright = make_page(0);
    let turned = make_page(90);
    let red_path = |page: &str| {
        let start = page.find("1 0 0 rg").expect("red rectangle fill");
        let tail = &page[start..];
        let end = tail.find(" B").expect("filled and stroked rectangle path") + 2;
        tail[..end].to_string()
    };
    assert_ne!(red_path(&upright), red_path(&turned), "the rectangle's printed outline is rotated");
    assert!(turned.contains("0 -1 1 0") && turned.contains("(TURNED) Tj"), "shape text uses the rotation matrix: {turned}");
}
#[test]
fn arabic_with_characters_its_font_lacks_still_exports() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "مرحبا 😀"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "مرحبا Привет"})).unwrap();
    let out = s.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(out["pages"], 1);
}

#[test]
fn wrapping_keeps_combining_marks_with_their_letters() {
    let word = "a\u{301}a\u{301}a\u{301}a\u{301}";
    let lines = wrap_lines(word, Font::Helvetica, 10.0, 7.0, TextDirection::Auto);
    assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<String>(), word);
    assert!(lines.iter().all(|line| line.text == "a\u{301}"));
}

#[test]
fn arabic_cells_headers_and_charts_export_searchable_shaped_text() {
    if !arabic_face_available() && std::env::var_os("CRAFT_FONTS_REQUIRED").is_none() {
        return;
    }
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["مَرْحَبًا 123 (ABC)", "القيمة"], ["تفاح", 3], ["كمثرى", 5], ["العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة", null], ["تقرير ١٢٣ (ABC)", null], ["مرحبا", null]]})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "chars": 32})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:6", "height": 50})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1:B6", "size": 20})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "4:4", "height": 90})).unwrap();
    s.execute("home.bold", json!({"range": "A2"})).unwrap();
    s.execute("home.italic", json!({"range": "A3"})).unwrap();
    s.execute("home.wrapText", json!({"range": "A4"})).unwrap();
    s.execute("home.orientation", json!({"range": "A6", "angle": 30})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"header": "&Cتقرير المبيعات 2026", "gridlines": true})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
    {
        let d = s.doc_mut().unwrap();
        let wb = std::sync::Arc::make_mut(&mut d.wb);
        for chart in &mut wb.sheet_mut(0).unwrap().charts {
            chart.anchor.cell = CellRef::new(8, 0);
            chart.anchor.width = 500.0;
            chart.anchor.height = 280.0;
        }
    }
    let (pdf, pages) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "/Subtype /Type3"));
    for text in ["مَرْحَبًا 123 (ABC)", "تقرير المبيعات 2026", "القيمة", "تفاح", "كمثرى"] {
        let utf16 = text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        assert!(contains(&pdf, &format!("/ActualText <FEFF{utf16}>")), "missing text {text}");
    }
    let lines = wrap_lines("العَرَبِيَّةالعَرَبِيَّة", Font::Helvetica, 20.0, 40.0, TextDirection::Auto);
    assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<String>(), "العَرَبِيَّةالعَرَبِيَّة");
    assert!(lines.iter().all(|line| !line.text.starts_with(['َ', 'ِ', 'ُ', 'ّ', 'ْ'])));
    assert!(lines.iter().all(|line| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 20.0, &line.text, line.direction) <= 40.0));
    let path = std::env::temp_dir().join(format!("gridcraft-arabic-export-{}.pdf", std::process::id()));
    std::fs::write(&path, &pdf).unwrap();
    eprintln!("Arabic PDF artifact: {}", path.display());
}

#[test]
fn arabic_reading_order_export_artifact() {
    if !arabic_face_available() && std::env::var_os("CRAFT_FONTS_REQUIRED").is_none() {
        return;
    }
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Context", "LeftToRight", "RightToLeft"], ["مرحبا ABC !", "مرحبا ABC !", "مرحبا ABC !"], ["123 مرحبا ABC", "123 مرحبا ABC", "123 مرحبا ABC"], ["(مرحبا) ABC", "(مرحبا) ABC", "(مرحبا) ABC"], ["مرحبا ABC ! DEF ? مرحبا", "مرحبا ABC ! DEF ? مرحبا", "مرحبا ABC ! DEF ? مرحبا"]]})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:C", "chars": 24})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:5", "height": 60})).unwrap();
    s.execute("home.fontSize", json!({"range": "A2:C5", "size": 18})).unwrap();
    for (range, order) in [("A2:A5", "Context"), ("B2:B5", "LeftToRight"), ("C2:C5", "RightToLeft")] {
        s.execute("home.formatCells", json!({"range": range, "style": {"align": {"reading_order": order}}})).unwrap();
    }
    s.execute("home.wrapText", json!({"range": "A5:C5"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"gridlines": true, "header": "&CArabic cell reading order"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    for text in ["مرحبا ABC !", "123 مرحبا ABC", "(مرحبا) ABC"] {
        let utf16 = text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        assert!(contains(&pdf, &format!("/ActualText <FEFF{utf16}>")));
    }
    let path = std::env::temp_dir().join(format!("gridcraft-arabic-reading-order-{}.pdf", std::process::id()));
    std::fs::write(&path, &pdf).unwrap();
    eprintln!("Arabic reading-order PDF artifact: {}", path.display());
}

#[test]
fn wrapped_lines_keep_the_paragraph_direction() {
    let lines = wrap_lines("مرحبا ABC ! DEF ?\nLatin مرحبا !", Font::Helvetica, 10.0, 30.0, TextDirection::Auto);
    let split = lines.iter().position(|l| l.text.starts_with("Latin")).unwrap();
    assert!(split > 0);
    assert!(lines[..split].iter().all(|l| l.direction == TextDirection::RightToLeft));
    assert!(lines[split..].iter().all(|l| l.direction == TextDirection::LeftToRight));
    let lines = wrap_lines("123 مرحبا ABC !", Font::Helvetica, 10.0, 30.0, TextDirection::Context.resolve("123 مرحبا ABC !"));
    assert!(lines.iter().all(|l| l.direction == TextDirection::LeftToRight));
}

fn exported_text_x(pdf: &[u8], text: &str) -> f32 {
    let pdf = String::from_utf8_lossy(pdf);
    let marker = format!("({text}) Tj");
    let before = &pdf[..pdf.find(&marker).unwrap()];
    let matrix = before.lines().rev().find(|line| line.ends_with(" Tm")).unwrap();
    matrix.split_whitespace().nth(4).unwrap().parse().unwrap()
}

#[test]
fn cell_reading_order_and_conditional_context_reach_pdf() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "ABC !"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1", "style": {"align": {"reading_order": "RightToLeft"}}})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&rtl, "(! ABC) Tj"));
    assert!(!contains(&rtl, "/Subtype /Type3"));
    s.execute("home.conditionalFormat", json!({"range": "A1", "rule": {"type": "noBlanks", "style": {"align": {"reading_order": "Context"}}}}))
        .unwrap();
    let (context, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&context, "(ABC !) Tj"));
    assert!(!contains(&context, "(! ABC) Tj"));
    assert!(exported_text_x(&rtl, "! ABC") > exported_text_x(&context, "ABC !"));
}

#[test]
fn rtl_sheet_sparkline_reflects_with_cell_geometry() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::Number(1.0));
    sh.set_value(CellRef::new(1, 0), Value::Number(3.0));
    sh.sparklines.push(Sparkline {
        cell: CellRef::new(0, 1),
        source: "A1:A2".into(),
        kind: SparklineKind::Line,
        color: Color::rgb(255, 0, 0),
        markers: false,
    });
    let options = PrintOptions { ranges: RangeRef::parse("A1:B2").into_iter().collect(), ..PrintOptions::default() };
    let ltr = render_pdf(&wb, &layouts(&wb, &options), "", "").unwrap().bytes;
    wb.sheet_mut(0).unwrap().right_to_left = true;
    let rtl = render_pdf(&wb, &layouts(&wb, &options), "", "").unwrap().bytes;
    let points = |pdf: &[u8]| {
        let pdf = String::from_utf8_lossy(pdf);
        let after = pdf.split("1 0 0 RG\n").nth(1).unwrap();
        let line = after.lines().find(|line| line.ends_with(" l  S")).unwrap();
        let values: Vec<_> = line.split_whitespace().collect();
        (values[0].parse::<f32>().unwrap(), values[3].parse::<f32>().unwrap())
    };
    let (left0, left1) = points(&ltr);
    let (right0, right1) = points(&rtl);
    assert!(left0 < left1 && right0 > right1);
    assert!((left0 + right0 - 612.0).abs() < 0.001);
    assert!((left1 + right1 - 612.0).abs() < 0.001);
}

#[test]
fn explicit_left_and_right_keep_their_side_on_a_right_to_left_sheet() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["LEFT"], ["RIGHT"]]})).unwrap();
    s.execute("home.alignLeft", json!({"range": "A1"})).unwrap();
    s.execute("home.alignRight", json!({"range": "A2"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    let width = |label| gridcraft_pdf::text_width(Font::Helvetica, 11.0, label);
    let (left, right) = (width("LEFT"), width("RIGHT"));
    let ltr_gap = exported_text_x(&ltr, "RIGHT") + right - exported_text_x(&ltr, "LEFT");
    let rtl_gap = exported_text_x(&rtl, "RIGHT") + right - exported_text_x(&rtl, "LEFT");
    assert!((ltr_gap - rtl_gap).abs() < 0.01, "Left stays left of Right in the cell: {ltr_gap}, {rtl_gap}");
    assert!(exported_text_x(&rtl, "LEFT") + left < exported_text_x(&rtl, "RIGHT") + right);
}

#[test]
fn rtl_sheet_pdf_mirrors_cells_merges_headings_and_object_anchors() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["FIRST", "SECOND"], [null, "MERGED"]]})).unwrap();
    s.execute("home.mergeCenter", json!({"range": "B2:C2"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:D5", "headings": true, "gridlines": true, "left": 0.8, "right": 0.4})).unwrap();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "B4", "width": 128, "height": 30, "text": "OBJECT"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    for label in ["FIRST", "SECOND", "MERGED", "A", "B", "C", "D", "1", "2", "OBJECT"] {
        let left = exported_text_x(&ltr, label);
        let right = exported_text_x(&rtl, label);
        let font_size = if ["A", "B", "C", "D", "1", "2"].contains(&label) { 9.0 } else { 11.0 };
        let width = gridcraft_pdf::text_width(Font::Helvetica, font_size, label);
        assert!((left + right + width - 612.0).abs() < 0.01, "{label}: {left}, {right}, {width}");
    }
    assert!(exported_text_x(&ltr, "FIRST") < exported_text_x(&ltr, "SECOND"));
    assert!(exported_text_x(&rtl, "FIRST") > exported_text_x(&rtl, "SECOND"));
    for (name, pdf) in [("ltr", ltr), ("rtl", rtl)] {
        let path = std::env::temp_dir().join(format!("gridcraft-print-direction-{name}-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf).unwrap();
        eprintln!("Print direction PDF artifact: {}", path.display());
    }
}

#[test]
fn header_sections_split_join_and_field_names() {
    let spec = "&L&\"Arial,Bold\"Sales &&Co&CPage &P of &N&R&D";
    let parts = split_header_footer(spec);
    assert_eq!(parts, ["&\"Arial,Bold\"Sales &&Co".to_string(), "Page &P of &N".into(), "&D".into()]);
    assert_eq!(join_header_footer(&parts), spec);
    // Text before any section code is the centre section, as when printing.
    assert_eq!(split_header_footer("Report"), [String::new(), "Report".into(), String::new()]);
    assert_eq!(codes_to_fields("Page &P of &N, &A (&F) &&"), "Page &[Page] of &[Pages], &[Tab] (&[File]) &&");
    assert_eq!(fields_to_codes("Page &[Page] of &[Pages], &[Tab] (&[File]) &&"), "Page &P of &N, &A (&F) &&");
    // A dangling ampersand stays literal instead of eating the next section's code.
    assert_eq!(fields_to_codes("R&"), "R&&");
    let joined = join_header_footer(&[fields_to_codes("R&"), "x".into(), String::new()]);
    assert_eq!(split_header_footer(&joined)[0], "R&&");
    let cx = HfContext { page: 2, pages: 5, sheet: "Data".into(), ..Default::default() };
    let out = expand_header_footer(&join_header_footer(&[String::new(), fields_to_codes("&[Page] / &[Pages]"), fields_to_codes("&[Tab]")]), &cx);
    assert_eq!((out[1].text.as_str(), out[2].text.as_str()), ("2 / 5", "Data"));
    // Hostile input never panics.
    for t in ["&", "&\"", "&\"unterminated", "&&&", "&[Pag", "\u{1F600}&[Page]"] {
        let _ = join_header_footer(&split_header_footer(t));
        let _ = fields_to_codes(&codes_to_fields(t));
    }
}

#[test]
fn header_footer_date_follows_the_workbook_date_system() {
    let mut wb = Workbook::new();
    let date_1900 = hf_date_time(&wb).0;
    wb.date_system = gridcraft_core::DateSystem::D1904;
    assert_eq!(hf_date_time(&wb).0, date_1900);
}

#[test]
fn header_footer_section_edits_are_undoable_and_views_are_per_sheet() {
    let mut s = s();
    s.execute("pageLayout.headerFooter", json!({"header": "&LLeft&RRight"})).unwrap();
    let r = s.execute("pageLayout.headerFooter", json!({"part": "header", "section": "center", "text": "Page &[Page] of &[Pages]"})).unwrap();
    assert_eq!(r["header"], "&LLeft&CPage &P of &N&RRight");
    s.execute("pageLayout.headerFooter", json!({"part": "footer", "section": "right", "text": "&[Date]"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.footer, "&R&D");
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.header, "&LLeft&RRight");
    assert!(s.execute("pageLayout.headerFooter", json!({"part": "middle", "text": "x"})).is_err());
    assert!(s.execute("pageLayout.headerFooter", json!({"section": "top"})).is_err());
    let long = "x".repeat(1000);
    s.execute("pageLayout.headerFooter", json!({"part": "header", "section": "left", "text": long})).unwrap();
    assert!(s.doc().unwrap().wb.sheet(0).unwrap().print.header.chars().count() <= 255);
    // The view is per sheet and doesn't dirty a clean workbook.
    let mut fresh = Session::new();
    fresh.new_workbook();
    fresh.execute("home.insertSheet", json!({})).unwrap();
    fresh.doc_mut().unwrap().saved = fresh.doc().unwrap().wb.clone();
    fresh.execute("view.pageLayout", json!({"sheet": 0})).unwrap();
    let wb = &fresh.doc().unwrap().wb;
    assert_eq!((wb.sheet(0).unwrap().view, wb.sheet(1).unwrap().view), (SheetViewMode::PageLayout, SheetViewMode::Normal));
    assert!(!fresh.doc().unwrap().is_dirty(), "switching views is not an edit");
    s.execute("view.pageLayout", json!({"sheet": 0})).unwrap();
    s.execute("view.normal", json!({"sheet": 0})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().view, SheetViewMode::Normal);
    assert_eq!(s.execute("view.ruler", json!({"on": false})).unwrap()["on"], false);
    assert!(s.hide_ruler);
    assert_eq!(s.execute("view.ruler", json!({})).unwrap()["on"], true);
}

#[test]
fn page_count_300_rows_letter_portrait() {
    let mut s = s();
    let rows: Vec<Vec<Json>> = (1..=300).map(|i| vec![json!(i)]).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    // Modeled Calibri 11pt 600-dpi row height is 14.52pt (121 dots): 683.04pt / 14.52pt = 47 rows per page → 7 pages.
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 7);
    assert!(pdf.starts_with(b"%PDF-1.7"));
    assert!(contains(&pdf, "/Count 7"));
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pages"], 7);
    assert_eq!(pv["pageList"][0]["rows"], "1:47");
    assert_eq!(pv["pageList"][1]["rows"], "48:94");
    assert_eq!(s.execute("file.printPreview", json!({"page": 7})).unwrap()["page"]["rows"], "283:300");
    assert!(s.execute("file.printPreview", json!({"page": 8})).is_err());
    // Landscape: 503.04pt / 14.52pt = 34 rows per page → 9 pages.
    s.execute("pageLayout.pageSetup", json!({"orientation": "landscape"})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({})).1, 9);
    // Fit to one page.
    assert_eq!(pdf_of(&mut s, json!({"fitToPage": true})).1, 1);
    s.execute("pageLayout.pageSetup", json!({"fitWidth": 1, "fitHeight": 2, "orientation": "portrait"})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({})).1, 2);
    // Manual break and repeated title rows.
    s.execute("pageLayout.pageSetup", json!({"scale": 100, "rowBreaks": [11], "titleRows": "1:1"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["rows"], "1:10");
    // Title row takes one line on later pages: 46 body rows.
    assert_eq!(pv["pageList"][1]["rows"], "11:56");
}

#[test]
fn wide_sheet_goes_down_then_over() {
    let mut s = s();
    let rows: Vec<Vec<Json>> = (0..60).map(|r| (0..15).map(|c| json!(r * 100 + c)).collect()).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    // Default Calibri 11pt columns are ~51.57pt wide on paper (9 cols A:I); 14.52pt rows (47 rows per page).
    assert_eq!(pv["pages"], 4);
    assert_eq!(pv["pageList"][0]["range"], "A1:I47");
    assert_eq!(pv["pageList"][1]["range"], "A48:I60");
    assert_eq!(pv["pageList"][2]["range"], "J1:O47");
}

/// The ranges of the printed pages, in print order.
fn page_ranges(s: &mut Session) -> Vec<String> {
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    let list = pv["pageList"].as_array().unwrap();
    assert_eq!(pv["pages"], list.len());
    for (i, page) in list.iter().enumerate() {
        assert_eq!(page["page"], i + 1);
        assert_eq!(page["pageOrder"], s.doc().unwrap().wb.active().unwrap().print.page_order.id());
    }
    list.iter().map(|p| p["range"].as_str().unwrap().to_string()).collect()
}

/// The content streams of an exported PDF's pages, in page order (pages without pictures are the
/// file's only streams).
fn pdf_pages(s: &mut Session) -> Vec<String> {
    let (pdf, pages) = pdf_of(s, json!({}));
    let text = String::from_utf8_lossy(&pdf);
    let streams: Vec<String> = text.split("endstream").filter(|part| part.contains("stream\n")).map(str::to_string).collect();
    assert_eq!(streams.len() as u64, pages);
    streams
}

/// The page order measured in Excel: print area A1:D4 with a row break before row 3 and a column
/// break before column C, so four pages two tall and two wide, each filled and labelled in its
/// own colour, with `Page &P of &N` in the footer.
fn two_by_two_pages() -> Session {
    let mut s = s();
    for (range, color, label) in
        [("A1:B2", "#FF0000", "red"), ("A3:B4", "#00FF00", "green"), ("C1:D2", "#0000FF", "blue"), ("C3:D4", "#FFFF00", "yellow")]
    {
        s.execute("home.fillColor", json!({"range": range, "color": color})).unwrap();
        s.execute("cell.set", json!({"cell": &range[..2], "input": label})).unwrap();
    }
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:D4", "rowBreaks": [3], "colBreaks": ["C"], "footer": "Page &P of &N"})).unwrap();
    s
}

/// The colour of each printed page, read from its fill and label; each page's footer must
/// number it in print order.
fn printed_colours(s: &mut Session) -> Vec<&'static str> {
    let pages = pdf_pages(s);
    let n = pages.len();
    pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            assert!(page.contains(&format!("(Page {} of {n}) Tj", i + 1)), "page {}: {page}", i + 1);
            let found: Vec<&str> = [("red", "1 0 0 rg"), ("green", "0 1 0 rg"), ("blue", "0 0 1 rg"), ("yellow", "1 1 0 rg")]
                .into_iter()
                .filter(|(label, fill)| page.contains(&format!("({label}) Tj")) && page.contains(&format!("\n{fill}\n")))
                .map(|(label, _)| label)
                .collect();
            assert_eq!(found.len(), 1, "page {}: {found:?}", i + 1);
            found[0]
        })
        .collect()
}

#[test]
fn page_order_sets_the_sequence_of_the_pages_as_measured_in_excel() {
    let mut s = two_by_two_pages();
    // Down, then over is the default: down the first column of pages, then the next.
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.page_order, PageOrder::DownThenOver);
    assert_eq!(s.execute("pageLayout.pageSetup", json!({})).unwrap()["page_order"], "downThenOver");
    let down = ["A1:B2", "A3:B4", "C1:D2", "C3:D4"];
    assert_eq!(page_ranges(&mut s), down);
    assert_eq!(printed_colours(&mut s), ["red", "green", "blue", "yellow"]);
    // Over, then down: across the first row of pages, then the next.
    let r = s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
    assert_eq!(r["page_order"], "overThenDown");
    let over = ["A1:B2", "C1:D2", "A3:B4", "C3:D4"];
    assert_eq!(page_ranges(&mut s), over);
    assert_eq!(printed_colours(&mut s), ["red", "blue", "green", "yellow"]);
    assert_eq!(s.execute("file.printPreview", json!({"page": 2})).unwrap()["page"]["range"], "C1:D2");
    // One undo step.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(page_ranges(&mut s), down);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(page_ranges(&mut s), over);
    // Anything but the two orders is refused and changes nothing, even next to a good value.
    for bad in [json!("sideways"), json!("OverThenDown"), json!(""), json!(2), json!(null), json!(true), json!(["downThenOver"])] {
        let e = s.execute("pageLayout.pageSetup", json!({"pageOrder": bad, "orientation": "landscape"})).unwrap_err();
        assert!(e.to_string().contains("pageOrder"), "{bad}: {e}");
    }
    let pr = &s.doc().unwrap().wb.active().unwrap().print;
    assert_eq!((pr.page_order, pr.orientation), (PageOrder::OverThenDown, Orientation::Portrait));
    assert!(s.take_ui_requests().is_empty(), "a programmatic call never opens a dialog");
    // First-page and odd/even headers go by the printed sequence too.
    s.execute(
        "pageLayout.headerFooter",
        json!({"header": "&COdd &P", "evenHeader": "&CEven &P", "firstHeader": "&CCover", "differentFirst": true, "differentOddEven": true}),
    )
    .unwrap();
    let pages = pdf_pages(&mut s);
    for (page, (header, label)) in pages.iter().zip([("Cover", "red"), ("Even 2", "blue"), ("Odd 3", "green"), ("Even 4", "yellow")]) {
        assert!(page.contains(&format!("({header}) Tj")) && page.contains(&format!("({label}) Tj")), "{header}: {page}");
    }
    s.execute("pageLayout.pageSetup", json!({"pageOrder": "downThenOver"})).unwrap();
    assert_eq!(page_ranges(&mut s), down);
    let pages = pdf_pages(&mut s);
    for (page, (header, label)) in pages.iter().zip([("Cover", "red"), ("Even 2", "green"), ("Odd 3", "blue"), ("Even 4", "yellow")]) {
        assert!(page.contains(&format!("({header}) Tj")) && page.contains(&format!("({label}) Tj")), "{header}: {page}");
    }
}

#[test]
fn page_order_without_breaks_and_with_print_titles() {
    let mut s = s();
    // Every cell shows its own address: 60 rows and 15 columns are two pages tall and two wide.
    let rows: Vec<Vec<Json>> = (1..=60).map(|r| (0..15).map(|c| json!(format!("{}{r}", gridcraft_core::col_to_letters(c)))).collect()).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    for titles in [false, true] {
        if titles {
            s.execute("pageLayout.pageSetup", json!({"titleRows": "1:1", "titleCols": "A:A"})).unwrap();
        }
        s.execute("pageLayout.pageSetup", json!({"pageOrder": "downThenOver"})).unwrap();
        let down = page_ranges(&mut s);
        if !titles {
            assert_eq!(down, ["A1:I47", "A48:I60", "J1:O47", "J48:O60"]);
        }
        s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
        let over = page_ranges(&mut s);
        assert_eq!(over, [down[0].clone(), down[2].clone(), down[1].clone(), down[3].clone()], "titles: {titles}");
        // Each printed page starts with its own top-left cell; the title row and column (A1 is in
        // both) repeat on every page in either order.
        for (order, ranges) in [("overThenDown", &over), ("downThenOver", &down)] {
            s.execute("pageLayout.pageSetup", json!({"pageOrder": order})).unwrap();
            for (i, (page, range)) in pdf_pages(&mut s).iter().zip(ranges.iter()).enumerate() {
                let top_left = range.split(':').next().unwrap();
                assert!(page.contains(&format!("({top_left}) Tj")), "{order} page {}: no {top_left}", i + 1);
                assert_eq!(page.contains("(A1) Tj"), titles || i == 0, "{order} page {}, titles: {titles}", i + 1);
            }
        }
    }
}

#[test]
fn first_and_even_pages_print_their_own_headers() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a"], ["b"], ["c"], ["d"], ["e"], ["f"]]})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"rowBreaks": [2, 4]})).unwrap();
    let r = s
        .execute(
            "pageLayout.headerFooter",
            json!({"header": "&COdd &P", "evenHeader": "&CEven &P", "firstHeader": "&CCover", "differentFirst": true, "differentOddEven": true}),
        )
        .unwrap();
    assert_eq!(r["firstHeader"], "&CCover");
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 3);
    assert!(contains(&pdf, "(Cover) Tj") && contains(&pdf, "(Even 2) Tj") && contains(&pdf, "(Odd 3) Tj"));
    assert!(!contains(&pdf, "(Odd 1) Tj"), "the first page has its own header");
    // One section of the even-page footer, edited in place.
    s.execute("pageLayout.headerFooter", json!({"page": "even", "part": "footer", "section": "right", "text": "&[Tab]"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.even_footer, "&R&A");
    assert!(s.execute("pageLayout.headerFooter", json!({"page": "last", "part": "header", "text": "x"})).is_err());
    // Turned off, every page prints the odd header again.
    s.execute("pageLayout.headerFooter", json!({"differentFirst": false, "differentOddEven": false})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "(Odd 1) Tj") && contains(&pdf, "(Odd 2) Tj") && !contains(&pdf, "(Cover) Tj"));
}

/// The y position of the first `(text) Tj` in a PDF (PDF space: larger is higher on the page).
fn text_y(pdf: &[u8], text: &str) -> Option<f32> {
    let s = String::from_utf8_lossy(pdf);
    let before = &s[..s.find(&format!("({text}) Tj"))?];
    let tm = before.rfind(" Tm")?;
    before[..tm].rsplit([' ', '\n']).next()?.parse().ok()
}

/// The x position and font size of the first `(text) Tj` in a PDF.
fn text_at(pdf: &[u8], text: &str) -> Option<(f32, f32)> {
    let s = String::from_utf8_lossy(pdf);
    let before = &s[..s.find(&format!("({text}) Tj"))?];
    let tf = before.rfind(" Tf")?;
    let size = before[..tf].rsplit(' ').next()?.parse().ok()?;
    let tm = before.rfind(" Tm")?;
    let mut nums = before[..tm].rsplit([' ', '\n']);
    let _y = nums.next()?;
    let x = nums.next()?.parse().ok()?;
    Some((x, size))
}

#[test]
fn headers_scale_with_the_sheet_and_align_with_its_margins_unless_turned_off() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"scale": 50, "left": 1.5, "right": 1.5})).unwrap();
    s.execute("pageLayout.headerFooter", json!({"header": "&LLeft&C&14Middle"})).unwrap();
    // Both on (the default): the text prints at half size, from the 1.5-inch left margin.
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(text_at(&pdf, "Left"), Some((108.0, 5.0)));
    assert_eq!(text_at(&pdf, "Middle").map(|t| t.1), Some(7.0));
    let r = s.execute("pageLayout.headerFooter", json!({"scaleWithDoc": false, "alignWithMargins": false})).unwrap();
    assert_eq!((&r["scaleWithDoc"], &r["alignWithMargins"]), (&json!(false), &json!(false)));
    // Both off: full size, 0.7 inch from the paper's left edge.
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(text_at(&pdf, "Left"), Some((50.4, 10.0)));
    assert_eq!(text_at(&pdf, "Middle").map(|t| t.1), Some(14.0));
    s.execute("edit.undo", json!({})).unwrap();
    let pr = &s.doc().unwrap().wb.sheet(0).unwrap().print;
    assert!(pr.hf_scale_with_doc && pr.hf_align_with_margins);
}

#[test]
fn pdf_prints_cjk_text_instead_of_question_marks() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["签字清单", 2]]})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(!contains(&pdf, "(????) Tj"), "CJK cell printed as (????) Tj");
    assert!(contains(&pdf, "<7B7E5B576E055355> Tj"));
    assert!(contains(&pdf, "(2) Tj"));
}

#[test]
fn pdf_contains_text_and_header_codes_expand() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarterly Report", null], ["Total", 1234.5]]})).unwrap();
    s.execute("home.bold", json!({"range": "A1"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"header": "&LLeft &A&CMiddle&RPage &P of &N", "footer": "&C&F", "gridlines": true, "headings": true}))
        .unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "(Quarterly Report) Tj"));
    assert!(contains(&pdf, "(1234.5) Tj"));
    assert!(contains(&pdf, "(Left Sheet1) Tj"));
    assert!(contains(&pdf, "(Page 1 of 1) Tj"));
    assert!(contains(&pdf, "(Book1) Tj"));
    assert!(contains(&pdf, "/Helvetica-Bold"));
    let cx = HfContext {
        page: 3,
        pages: 9,
        sheet: "Data".into(),
        file: "b.xlsx".into(),
        date: "1/2/2026".into(),
        time: "9:00 AM".into(),
        ..Default::default()
    };
    let [l, c, r] = expand_header_footer("&L&\"Arial,Bold\"&A &D&C&14&BTitle && more&RP&P+1/&N &T", &cx);
    assert_eq!(l.text, "Data 1/2/2026");
    assert!(l.bold);
    assert_eq!(c.text, "Title & more");
    assert!(c.bold);
    assert_eq!(c.size, Some(14.0));
    assert_eq!(r.text, "P4/9 9:00 AM");
    assert_eq!(expand_header_footer("plain", &cx)[1].text, "plain");
    assert_eq!(expand_header_footer("&", &cx)[1].text, "");
    // A megabyte sheet name repeated by 5,000 `&A` codes stops at the section's 64 KiB.
    let long = HfContext { sheet: "S".repeat(1024 * 1024), ..cx };
    let [_, c, _] = expand_header_footer(&"&A".repeat(5_000), &long);
    assert!(c.text.is_empty(), "the name alone is over the limit");
    let short = HfContext { sheet: "S".repeat(1000), ..Default::default() };
    assert_eq!(expand_header_footer(&"&A".repeat(5_000), &short)[1].text.len(), 65_000);
}

#[test]
fn conditional_number_format_prints() {
    // #1163: a rule's number format replaces the cell's own, whether that is General or not;
    // cells the rule doesn't match keep theirs.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [3], [4]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A3", "code": "0.0"})).unwrap();
    let rule = json!({"type": "cellIs", "operator": "greater", "value": "2", "style": {"num_fmt": "0.00"}});
    s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": rule})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "(1) Tj"), "an unmatched cell keeps General");
    assert!(contains(&pdf, "(3.00) Tj") && !contains(&pdf, "(3) Tj"), "General cell under the rule");
    assert!(contains(&pdf, "(4.00) Tj") && !contains(&pdf, "(4.0) Tj"), "formatted cell under the rule");
}

#[test]
fn pdf_uses_indexed_number_format_palette_color() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "42"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "format": "[Color4]0"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "0 1 0 rg"), "expected indexed Color4 green in PDF text stream");
}

#[test]
fn export_writes_file() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "B2", "input": "hello"})).unwrap();
    let dir = std::env::temp_dir().join(format!("gridcraft-print-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.pdf");
    let r = s.execute("file.exportPdf", json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!(r["pages"], 1);
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(contains(&bytes, "(hello) Tj"));
    let _ = std::fs::remove_dir_all(&dir);
    let r = s.execute("file.print", json!({})).unwrap();
    assert!(r["base64"].as_str().unwrap().len() > 100);
}

#[test]
fn save_as_pdf_writes_a_pdf_and_keeps_the_workbook_file() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "B2", "input": "hello"})).unwrap();
    let dir = std::env::temp_dir().join(format!("gridcraft-save-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Out.PDF");
    let r = s.execute("file.saveAs", json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!(r["pages"], 1);
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(contains(&bytes, "(hello) Tj"));
    // The PDF is a print, not the workbook's file: Save still asks where to put the workbook.
    let d = s.doc().unwrap();
    assert!(d.path.is_none() && d.is_dirty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rich_sheet_renders() {
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["A long piece of text that overflows into neighbours"]]})).unwrap();
    s.execute("cell.set", json!({"cell": "H3", "input": "Wrapped text across several lines in a narrow cell"})).unwrap();
    s.execute("home.wrapText", json!({"range": "H3"})).unwrap();
    s.execute("selection.set", json!({"range": "J5:K6"})).unwrap();
    s.execute("home.mergeCenter", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "J5", "input": "Merged"})).unwrap();
    s.execute("home.borders", json!({"range": "J5:K6", "preset": "outside", "style": "thick"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert!(pages >= 1);
    assert!(contains(&pdf, "(Merged) Tj"));
    assert!(contains(&pdf, "(A long piece of text that overflows into neighbours) Tj"));
}

#[test]
fn charts_and_images_are_drawn() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Qty"], ["Apples", 3], ["Pears", 5]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "type": "pie"})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3"})).unwrap();
    // A 2×2 PNG with transparency.
    let mut png = Vec::new();
    let img = image::RgbaImage::from_raw(2, 2, vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 0, 0, 0, 0]).unwrap();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    let id = wb.next_object_id();
    wb.sheet_mut(0).unwrap().images.push(Image {
        id,
        anchor: Anchor { cell: CellRef::new(5, 5), dx: 0.0, dy: 0.0, width: 40.0, height: 40.0, mode: gridcraft_model::AnchorMode::MoveAndSize },
        data: png.into(),
        mime: "image/png".into(),
        alt: String::new(),
    });
    let charts = s.doc().unwrap().wb.active().unwrap().charts.len();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "/Subtype /Image"));
    assert!(contains(&pdf, "/SMask"));
    if charts > 0 {
        assert!(contains(&pdf, "(Apples) Tj") || contains(&pdf, "(Qty) Tj"));
    }
}

#[test]
fn floating_rectangle_in_an_autofit_row_survives_pdf_export() {
    let mut wb = Workbook::new();
    let font = gridcraft_model::Font { size: 72.0, ..Default::default() };
    let font_only = wb.styles.intern(Style { font, ..Style::default() });
    let sh = wb.sheet_mut(0).unwrap();
    sh.default_row_height = 20.0;
    sh.rows.entry(0).or_default().style = Some(font_only);
    let cell = CellRef::new(0, 1);
    sh.shapes.push(gridcraft_model::Shape {
        id: 1,
        kind: ShapeKind::Rectangle,
        anchor: Anchor { cell, dx: 0.0, dy: 30.0, width: 24.0, height: 10.0, mode: gridcraft_model::AnchorMode::MoveAndSize },
        fill: Color::Rgb(0xFF0000),
        line: Color::Auto,
        text: String::new(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    });

    let lays = layouts(&wb, &PrintOptions::default());
    assert_eq!(lays[0].area, RangeRef::cell(cell));
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let text = String::from_utf8_lossy(&pdf);
    assert!(
        text.lines().zip(text.lines().skip(1)).any(|(color, path)| color == "1 0 0 rg" && path.ends_with(" h f")),
        "the B1 rectangle must be drawn, not clipped out by a row-2 print block"
    );
}

/// Bytes of pixel data the pages of a PDF hold: 3 per RGB pixel plus 1 per soft-mask pixel, for
/// every image each page references. The writer shares identical images across pages, but each
/// page kept its own copy while the document was built, so a shared image counts once per page.
fn image_bytes(pdf: &[u8]) -> u64 {
    let text = String::from_utf8_lossy(pdf);
    let num_after = |s: &str, key: &str| -> u64 {
        let at = s.find(key).unwrap() + key.len();
        s[at..].split_whitespace().next().unwrap().parse().unwrap()
    };
    // Object id → (pixel bytes, soft mask id).
    let mut images = std::collections::HashMap::new();
    let mut pages = vec![];
    for obj in text.split("endobj").filter(|o| o.contains(" 0 obj")) {
        let head = &obj[..obj.find(" 0 obj").unwrap()];
        let id: u64 = head.split_whitespace().last().unwrap().parse().unwrap();
        let dict = &obj[..obj.find(">>").unwrap_or(obj.len())];
        if dict.contains("/Subtype /Image") {
            let bytes = num_after(dict, "/Width ") * num_after(dict, "/Height ") * if dict.contains("/DeviceRGB") { 3 } else { 1 };
            let smask = dict.contains("/SMask ").then(|| num_after(dict, "/SMask "));
            images.insert(id, (bytes, smask));
        } else if obj.contains("/Type /Page /Parent") {
            pages.push(obj);
        }
    }
    let with_mask = |id: u64| -> u64 {
        let (bytes, smask) = images[&id];
        bytes + smask.map_or(0, |m| images[&m].0)
    };
    pages
        .iter()
        .filter_map(|page| page.find("/XObject << ").map(|at| &page[at + "/XObject << ".len()..]))
        .map(|refs| {
            let refs = &refs[..refs.find(">>").unwrap()];
            let tokens: Vec<&str> = refs.split_whitespace().collect();
            tokens.chunks(4).map(|c| with_mask(c[1].parse().unwrap())).sum::<u64>()
        })
        .sum()
}

/// A picture anchored across many pages keeps no more copies in the PDF than the image budget
/// allows, and the export still succeeds.
#[test]
fn picture_copies_across_pages_stay_within_the_image_budget() {
    // Each page a picture overlaps kept its own decoded copy in the PDF with no document-wide
    // bound: a 3 KB workbook with one tall picture reached 2 GiB before running out of pages.
    let mut s = s();
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 120, 200, 255]));
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Title"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"titleRows": "1:1"})).unwrap();
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    let id = wb.next_object_id();
    let sh = wb.sheet_mut(0).unwrap();
    // A floating picture over some 20 pages, and a cell picture in the title row on every page.
    sh.images.push(Image {
        id,
        anchor: Anchor { cell: CellRef::new(1, 1), dx: 0.0, dy: 0.0, width: 200.0, height: 19_990.0, mode: gridcraft_model::AnchorMode::MoveAndSize },
        data: std::sync::Arc::new(png.clone()),
        mime: "image/png".into(),
        alt: String::new(),
    });
    // `set_picture` gives C1 the cell value `draw_block` needs to reach the picture at all.
    sh.set_picture(CellRef::new(0, 2), std::sync::Arc::new(CellPicture { data: png, mime: "image/png".into(), alt: String::new() }));
    let d = s.doc().unwrap();
    let lays = layouts(&d.wb, &PrintOptions::from_params(&json!({}), "file.exportPdf").unwrap());

    let RenderedPdf { bytes: full, pages, .. } = render_pdf(&d.wb, &lays, "t", "").unwrap();
    assert!(pages >= 15, "{pages} pages");
    // Within the default budget every page draws (and holds while the PDF is built) its own copy.
    // Identical copies are written to the file once, so the draws are what to count.
    let draws = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches(" Do Q").count();
    let full_draws = draws(&full);
    // The cell picture, on its own: the same render without it draws one picture fewer per page.
    let mut floating_only = (*d.wb).clone();
    floating_only.sheet_mut(0).unwrap().cell_pictures.clear();
    let floating_draws = draws(&render_pdf(&floating_only, &lays, "t", "").unwrap().bytes);
    assert!(floating_draws >= pages - 1, "{floating_draws} floating picture draws on {pages} pages");
    assert_eq!(full_draws - floating_draws, pages, "the title-row cell picture draws once on each of {pages} pages");

    // 64×64 RGB is 12,288 bytes: a 64 KiB budget holds a handful of page copies, not one per page.
    let budget = 64 * 1024;
    let RenderedPdf { bytes: capped, pages: capped_pages, .. } = render_pdf_with_image_budget(&d.wb, &lays, "t", "", budget).unwrap();
    assert_eq!(capped_pages, pages, "pages past the budget still print, without the pictures");
    let capped_draws = draws(&capped);
    assert!((1..full_draws / 2).contains(&capped_draws), "{capped_draws} of {full_draws} picture draws kept with a {budget}-byte budget");
    let kept = image_bytes(&capped);
    assert!((1..=budget).contains(&kept), "{kept} bytes of images kept with a {budget}-byte budget");
    assert!(contains(&capped, "%%EOF"));
}

#[test]
fn page_setup_edits_settings() {
    let mut s = s();
    let r = s
        .execute(
            "pageLayout.pageSetup",
            json!({"paper": "A4", "orientation": "landscape", "margins": {"left": 1, "top": 0.5}, "right": 0.25, "centerH": true, "printArea": "A1:D20", "titleRows": "1:2", "titleCols": "A:A", "colBreaks": ["C"]}),
        )
        .unwrap();
    assert_eq!(r["paper"], "A4");
    assert_eq!(r["orientation"], "Landscape");
    assert_eq!(r["margins"][0], 1.0);
    assert_eq!(r["margins"][1], 0.25);
    assert_eq!(r["margins"][2], 0.5);
    assert_eq!(r["center_h"], true);
    assert_eq!(r["title_rows"], json!([0, 1]));
    assert_eq!(r["col_breaks"], json!([2]));
    let sh = s.doc().unwrap().wb.active().unwrap().print.clone();
    assert_eq!(sh.print_area, RangeRef::parse("A1:D20"));
    s.execute("pageLayout.pageSetup", json!({"printArea": ""})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.print_area, None);
    assert!(s.execute("pageLayout.pageSetup", json!({"paper": "Napkin"})).is_err());
    assert!(s.execute("pageLayout.pageSetup", json!({"orientation": "sideways"})).is_err());
    // Undoable as one step.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().print.print_area.is_some());
}

#[test]
fn page_setup_keeps_explicit_fit_dimensions_when_enabled() {
    let mut s = s();
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true, "fitWidth": 1, "fitHeight": 0})).unwrap();
    assert_eq!(settings["fit_to"], json!([1, 0]));

    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(reopened.active().unwrap().print.fit_to, Some((1, 0)));

    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true, "fitWidth": 2})).unwrap();
    assert_eq!(settings["fit_to"], json!([2, 0]));
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true})).unwrap();
    assert_eq!(settings["fit_to"], json!([1, 1]));
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": false, "fitHeight": 0})).unwrap();
    assert!(settings["fit_to"].is_null());
}

/// The Japanese paper sizes are the JIS ones: `B4`/`B5`/`B6` changed meaning from ISO, and the
/// ISO B series stays reachable by name. The postcards and envelopes are the JIS sizes too.
#[test]
fn japanese_paper_sizes_are_jis() {
    for (name, w, h) in [
        ("A4", 595.28, 841.89), // unchanged
        ("A2", 1190.55, 1683.78),
        ("a1", 1683.78, 2383.94),
        ("A0", 2383.94, 3370.39),
        ("B4", 728.50, 1031.81),
        ("B5", 515.91, 728.50),
        ("B6", 362.83, 515.91),
        ("B4 (JIS)", 728.50, 1031.81),
        ("b5-jis", 515.91, 728.50),
        ("B4 (ISO)", 708.66, 1000.63),
        ("B5 (ISO)", 498.90, 708.66),
        ("B6 (ISO)", 354.33, 498.90),
        ("A6", 297.64, 419.53),
        ("Japanese Postcard", 283.46, 419.53),
        ("japanese double postcard", 419.53, 566.93),
        ("Japanese Envelope #3", 340.16, 666.14),
        ("chou #4", 255.12, 581.10),
        ("Japanese Envelope Kaku #2", 680.31, 941.10),
        ("kaku #3", 612.28, 785.20),
    ] {
        let got = paper_size(name);
        assert!((got.0 - w).abs() < 0.01 && (got.1 - h).abs() < 0.01, "{name}: {got:?}");
    }
    // 長形4号 is 90×205 mm (90×225 mm is 長形40号), so its height is 205 mm = 581.10 pt — not the
    // 225 mm it once had.
    let chou4 = paper_size("Japanese Envelope #4");
    assert_eq!((chou4.0, chou4.1), (255.12, 581.10));
    assert_eq!(chou4, paper_size("chou #4"));
    // Unknown names keep the old Letter fallback.
    assert_eq!(paper_size("Napkin"), (612.0, 792.0));
}

/// Page Setup's paper reaches the PDF page: the MediaBox is the paper's, A4 is unchanged, B5 is
/// JIS B5, and the Japanese postcard prints at 283.46×419.53 pt. Landscape swaps the sides and
/// fit-to-page keeps the paper size.
#[test]
fn page_setup_paper_sizes_reach_the_pdf_page() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["x"]]})).unwrap();
    let close = |v: &Json, want: f64| (v.as_f64().unwrap() - want).abs() < 0.01;
    for (paper, w, h) in [
        ("A4", 595.28f64, 841.89f64),
        ("B5", 515.91, 728.50),
        ("Japanese Postcard", 283.46, 419.53),
        ("Japanese Double Postcard", 419.53, 566.93),
        ("Japanese Envelope Kaku #2", 680.31, 941.10),
    ] {
        s.execute("pageLayout.pageSetup", json!({"paper": paper, "orientation": "portrait"})).unwrap();
        let pv = s.execute("file.printPreview", json!({})).unwrap();
        let page = &pv["pageList"][0];
        assert_eq!(page["paper"], paper);
        assert!(close(&page["width"], w) && close(&page["height"], h), "{paper}: {page}");
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        assert_eq!(pages, 1);
        let want = format!("/MediaBox [0 0 {w} {h}]");
        assert!(contains(&pdf, &want), "{paper}: wanted {want}");
    }
    // Landscape swaps the sides, and fit-to-page does not change the paper.
    s.execute("pageLayout.pageSetup", json!({"paper": "B5", "orientation": "landscape"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "/MediaBox [0 0 728.5 515.91]"));
    s.execute("pageLayout.pageSetup", json!({"paper": "B5", "orientation": "portrait"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert!(contains(&pdf, "/MediaBox [0 0 515.91 728.5]"));
    // `pageLayout.size` still takes any name, and an unknown one prints on Letter as before.
    s.execute("pageLayout.size", json!({"paper": "Napkin"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(close(&pv["pageList"][0]["width"], 612.0) && close(&pv["pageList"][0]["height"], 792.0));
    // Page Setup refuses an unknown name.
    assert!(s.execute("pageLayout.pageSetup", json!({"paper": "Napkin"})).is_err());
}

/// An empty paper name means no paper is stated; it prints on Letter.
#[test]
fn an_unstated_paper_prints_on_letter() {
    let mut wb = gridcraft_model::Workbook::new();
    std::sync::Arc::make_mut(&mut wb.sheets[0]).set_value(CellRef::new(0, 0), gridcraft_core::Value::Text("x".into()));
    std::sync::Arc::make_mut(&mut wb.sheets[0]).print.paper = String::new();
    let layouts = super::layout::layouts(&wb, &super::layout::PrintOptions::default());
    let l = &layouts[0];
    assert_eq!((l.page_w, l.page_h), (612.0, 792.0));
    assert_eq!(paper_size(""), (612.0, 792.0));
}

/// Both commands that set the paper store a known one under its table name, so every file
/// format finds it.
#[test]
fn paper_size_commands_store_the_table_name() {
    let mut s = s();
    s.execute("pageLayout.size", json!({"paper": "b5-jis"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, "B5");
    s.execute("pageLayout.pageSetup", json!({"paper": "11x17"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, "Tabloid");
    // Statement and the envelopes XLSX names are accepted by both commands (Page Setup refused
    // them before), stored under their table name and printed on their own size.
    s.execute("range.setValues", json!({"range": "A1", "values": [["x"]]})).unwrap();
    let close = |v: &Json, want: f64| (v.as_f64().unwrap() - want).abs() < 0.01;
    for (cmd, given, stored, w, h) in [
        ("pageLayout.pageSetup", "statement", "Statement", 396.0, 612.0),
        ("pageLayout.pageSetup", "envelope #10", "Envelope #10", 297.0, 684.0),
        ("pageLayout.pageSetup", "Envelope-DL", "Envelope DL", 311.81, 623.62),
        ("pageLayout.size", "Statement", "Statement", 396.0, 612.0),
        ("pageLayout.size", "envelope dl", "Envelope DL", 311.81, 623.62),
    ] {
        s.execute(cmd, json!({"paper": given})).unwrap();
        assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, stored, "{cmd} {given}");
        let pv = s.execute("file.printPreview", json!({})).unwrap();
        let page = &pv["pageList"][0];
        assert!(close(&page["width"], w) && close(&page["height"], h), "{cmd} {given}: {page}");
    }
    // A new workbook still prints on Letter.
    assert_eq!(gridcraft_model::Workbook::new().sheets[0].print.paper, "Letter");
}

#[test]
fn hostile_settings_never_panic_and_cap_pages() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "XFD1048576", "input": "far"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "near"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"scale": 400, "margins": {"left": 20, "right": 20, "top": 20, "bottom": 20}})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(pv["pages"].as_u64().unwrap() <= MAX_PAGES as u64);
    assert_eq!(pv["pages"].as_u64().unwrap(), MAX_PAGES as u64);
    let r = s.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(r["pages"], MAX_PAGES);
    // Over, then down stops at the cap as well, along the first row of pages.
    s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pages"].as_u64().unwrap(), MAX_PAGES as u64);
    assert_eq!(pv["pageList"][1]["rows"], pv["pageList"][0]["rows"], "the second page is beside the first");
    s.execute("pageLayout.pageSetup", json!({"fitWidth": 1, "fitHeight": 1, "titleRows": "1:1048576", "titleCols": "A:XFD", "headings": true}))
        .unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(pv["pages"].as_u64().unwrap() <= MAX_PAGES as u64);
    assert!(s.execute("file.exportPdf", json!({"range": "A1:C3"})).is_ok());
    assert!(s.execute("file.exportPdf", json!({"range": "nope"})).is_err());
    assert!(s.execute("file.exportPdf", json!({"sheets": "some"})).is_err());
    // Empty workbook still prints one blank page.
    let mut e = Session::new();
    e.new_workbook();
    let r = e.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(r["pages"], 1);
    let r = e.execute("file.exportPdf", json!({"sheets": "all"})).unwrap();
    assert_eq!(r["pages"], 1);
    // Weird row sizes and huge fonts.
    s.execute("pageLayout.pageSetup", json!({"fitToPage": false, "scale": 10, "printArea": "A1:B3", "titleRows": "", "titleCols": ""})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1", "size": 409})).unwrap();
    assert!(s.execute("file.exportPdf", json!({})).is_ok());
}

#[test]
fn export_pdf_without_a_path_returns_bytes_and_never_opens_a_dialog() {
    let mut s = s();
    for params in [json!({}), json!({"path": ""}), json!({"path": null})] {
        let r = s.execute("file.exportPdf", params).unwrap();
        assert!(r.get("path").is_none(), "no file is written without a path");
        let bytes = crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
    }
    assert!(s.take_ui_requests().is_empty(), "a programmatic call never queues a dialog");
    // Headless callers (CLI, MCP) get the same bytes, not an error.
    assert!(s.execute_headless("file.exportPdf", json!({})).is_ok());
    // With no workbook open it is a clear error, not a panic.
    let mut none = Session::new();
    assert!(none.execute("file.exportPdf", json!({})).is_err());
}

#[test]
fn bands_unit() {
    let b = bands(0, 9, |_| 10.0, |_| 35.0, &[], 100);
    assert_eq!(b, vec![(0, 2), (3, 5), (6, 8), (9, 9)]);
    let b = bands(0, 9, |_| 10.0, |_| 35.0, &[5], 100);
    assert_eq!(b, vec![(0, 2), (3, 4), (5, 7), (8, 9)]);
    // A line larger than the page gets its own band.
    let b = bands(0, 2, |r| if r == 1 { 100.0 } else { 10.0 }, |_| 35.0, &[], 100);
    assert_eq!(b, vec![(0, 0), (1, 1), (2, 2)]);
    assert_eq!(bands(0, 1_000_000, |_| 10.0, |_| 5.0, &[], 3).len(), 3);
    let w = wrap_lines("the quick brown fox jumps", Font::Helvetica, 10.0, 50.0, TextDirection::Auto);
    assert!(w.len() >= 2);
    assert!(w.iter().all(|l| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, &l.text, l.direction) <= 50.0 || !l.text.contains(' ')));
    let w = wrap_lines("Supercalifragilistic", Font::Helvetica, 10.0, 20.0, TextDirection::Auto);
    assert!(w.len() > 2);
    let long = "abcdefghij".repeat(300);
    let w = wrap_lines(&long, Font::Helvetica, 10.0, 50.0, TextDirection::Auto);
    assert_eq!(w.iter().map(|l| l.text.as_str()).collect::<String>(), long);
    assert!(w.iter().all(|l| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, &l.text, l.direction) <= 50.0));
    let mut at = 0;
    for l in &w[..w.len() - 1] {
        let one_more = &long[at..at + l.text.len() + 1];
        assert!(gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, one_more, l.direction) > 50.0, "each split is as long as fits");
        at += l.text.len();
    }
}

fn wrapped_text(text: &str, font: Font, size: f32, width: f32) -> Vec<String> {
    wrap_lines(text, font, size, width, TextDirection::Auto).into_iter().map(|line| line.text).collect()
}

#[test]
fn wrapping_ignores_the_width_of_undrawn_bidi_marks() {
    let word = "i\u{200e}".repeat(20);
    assert!(gridcraft_pdf::text_width(Font::Helvetica, 10.0, &word) <= 50.0);
    assert_eq!(wrapped_text(&word, Font::Helvetica, 10.0, 50.0), vec![word.clone()]);
}

/// The wrapper `wrap_lines` replaced, re-measuring strings, as the reference for its lines.
fn wrap_lines_remeasuring(text: &str, font: Font, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if line.is_empty() || gridcraft_pdf::text_width(font, size, &cand) <= width {
                line = cand;
            } else {
                out.push(std::mem::take(&mut line));
                line = word.to_string();
            }
            while gridcraft_pdf::text_width(font, size, &line) > width && line.chars().count() > 1 {
                let chars: Vec<char> = line.chars().collect();
                let (mut lo, mut hi) = (1usize, chars.len());
                while lo < hi {
                    let mid = lo + (hi - lo).div_ceil(2);
                    let cut: String = chars[..mid].iter().collect();
                    if gridcraft_pdf::text_width(font, size, &cut) <= width {
                        lo = mid;
                    } else {
                        hi = mid - 1;
                    }
                }
                if lo == chars.len() {
                    break;
                }
                out.push(chars[..lo].iter().collect());
                line = chars[lo..].iter().collect();
            }
            if out.len() > 2000 {
                return out;
            }
        }
        out.push(line);
    }
    out
}

#[test]
fn wrap_lines_matches_the_remeasuring_wrapper() {
    let texts = [
        "the quick brown fox jumps",
        "Supercalifragilistic",
        "a  b   c\n\nverylongwordthatneedsbreaking short\nend ",
        "Wide WWWWWWWWWW words, iiiiiiii narrow ones; mixed MMMMiiiiMMMM",
        "€ ü ß — unicode Ünïcödé text",
        "",
        " ",
    ];
    for text in texts {
        for font in [Font::Helvetica, Font::HelveticaBold, Font::Courier] {
            for (size, width) in [(10.0, 50.0), (10.0, 20.0), (11.0, 1.0), (8.0, 300.0), (12.0, 0.0)] {
                assert_eq!(
                    wrapped_text(text, font, size, width),
                    wrap_lines_remeasuring(text, font, size, width),
                    "{text:?} {font:?} {size} {width}"
                );
            }
        }
    }
}

#[test]
fn wrapping_a_long_word_in_a_narrow_box_stops_at_the_line_limit() {
    // One character per line: the old wrapper re-measured and copied the rest of the word for
    // each of the 100,000 lines before checking the limit.
    let word = "w".repeat(100_000);
    let lines = wrapped_text(&word, Font::Helvetica, 10.0, 1.0);
    assert!(lines.len() <= 2002, "{}", lines.len());
    assert!(lines.iter().all(|l| l == "w"));
    // A long paragraph in a very wide box is one line.
    let para = vec!["word"; 50_000].join(" ");
    assert_eq!(wrapped_text(&para, Font::Helvetica, 10.0, 1.0e9), vec![para.clone()]);
}

#[test]
fn wrapping_a_long_arabic_word_measures_pieces_not_the_rest_of_the_word() {
    let word = "مرحبا".repeat(10_000);
    if !arabic_face_available() {
        return;
    }
    let lines = wrapped_text(&word, Font::Helvetica, 10.0, 20.0);
    assert!(lines.len() > 2000 && lines.len() <= 2002, "{}", lines.len());
    assert!(lines.iter().take(2000).all(|line| gridcraft_pdf::text_width(Font::Helvetica, 10.0, line) <= 20.0));
    assert!(word.starts_with(&lines.concat()));
}

#[test]
fn center_across_spans_following_empty_center_across_cells() {
    let mut styles = StyleTable::default();
    let across = styles.intern(Style { align: Alignment { h: HAlign::CenterAcross, ..Alignment::default() }, ..Style::default() });
    let mut sh = Sheet::new("S");
    for col in 0..3 {
        sh.set_style(CellRef::new(0, col), across);
    }
    sh.set_value(CellRef::new(0, 0), Value::Text("Title".into()));
    let a1 = CellRef::new(0, 0);
    assert_eq!(center_across_width(&styles, &sh, a1, &[]), sh.col_width(1) + sh.col_width(2));
    sh.set_value(CellRef::new(0, 2), Value::Text("x".into()));
    assert_eq!(center_across_width(&styles, &sh, a1, &[]), sh.col_width(1));
    let merged = [RangeRef::new(CellRef::new(0, 1), CellRef::new(1, 1))];
    assert_eq!(center_across_width(&styles, &sh, a1, &merged), 0.0);
}

#[test]
fn rotated_wrapped_text_prints_rotated() {
    // Upright headers over narrow columns (mark sheets) combine rotation with Wrap Text.
    let mut s = s();
    let header = "Term 1 : Drama : Continuous Assessment";
    s.execute("range.setValues", json!({"range": "A1", "values": [[header, header]]})).unwrap();
    s.execute("home.wrapText", json!({"range": "A1:B1", "on": true})).unwrap();
    s.execute("home.orientation", json!({"range": "A1", "angle": "up"})).unwrap();
    s.execute("home.orientation", json!({"range": "B1", "angle": "down"})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "chars": 6})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    let pdf = String::from_utf8_lossy(&pdf);
    // The page holds only these two cells, so every text block on it is a piece of a header.
    let blocks: Vec<&str> = pdf.split("BT\n").skip(1).filter(|b| b.contains(" Tj")).collect();
    let up = blocks.iter().filter(|b| b.contains("\n0 1 -1 0 ")).count();
    let down = blocks.iter().filter(|b| b.contains("\n0 -1 1 0 ")).count();
    // Every piece of both headers is rotated, each wrapped along the row height into a few long lines.
    assert_eq!(up + down, blocks.len(), "a header line printed flat: {blocks:?}");
    assert!((1..=3).contains(&up) && (1..=3).contains(&down), "up {up}, down {down}: {blocks:?}");
}

#[test]
fn checkbox_cells_print_as_boxes_not_true_false() {
    // #2972: a checkbox cell printed its value as TRUE or FALSE.
    let mut s = s();
    s.execute("insert.checkbox", json!({"range": "A1:A2"})).unwrap();
    s.execute("cell.toggleCheckbox", json!({"cell": "A2"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "TRUE"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(!contains(&pdf, "(FALSE) Tj"), "the unchecked box printed as FALSE");
    // Only the plain TRUE in C1 prints as text; the checked box is a filled box.
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("(TRUE) Tj").count(), 1, "the checked box printed as TRUE");
    assert!(contains(&pdf, "0.063 0.486 0.255 rg"), "the checked box is not filled");
    assert!(contains(&pdf, "0.431 0.431 0.431 RG"), "the unchecked box is not outlined");
}

#[test]
fn an_equation_without_a_layout_prints_its_source_one_line_per_line() {
    use super::objects::{MAX_FALLBACK_LINES, fallback_lines};
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    // A file can carry a source the layout engine refuses: two lines here, in a frame 100 px
    // (75 pt) tall, which holds six 12 pt lines.
    let with_source = |text: &str| {
        let mut wb = (*s.doc().unwrap().wb).clone();
        if let Some(sh) = wb.sheet_mut(0) {
            for x in sh.shapes.iter_mut() {
                x.text = text.into();
                x.anchor.height = 100.0;
            }
        }
        let mut t = Session::new();
        t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
        pdf_of(&mut t, json!({})).0
    };
    let pdf = with_source("frac{\nsecond line");
    assert!(contains(&pdf, "(frac{) Tj"), "the first line is its own text run");
    assert!(contains(&pdf, "(second line) Tj"), "and so is the second");
    assert!(!contains(&pdf, "(frac{?second line) Tj"), "the newline is not printed as ?");
    let (y1, y2) = (text_y(&pdf, "frac{").unwrap(), text_y(&pdf, "second line").unwrap());
    assert!(y1 > y2 && y1 - y2 < 13.0, "the second line sits one line below the first: {y1} {y2}");
    // Lines the frame cannot hold are not printed.
    let pdf = with_source(&"l\n".repeat(10_000));
    assert_eq!(String::from_utf8_lossy(&pdf).matches("(l) Tj").count(), 6);
    // Whatever the frame, the count is capped; a frame too low for one line still shows the first.
    let tall = "l\n".repeat(10_000);
    assert_eq!(fallback_lines(&tall, f32::INFINITY, 12.0).count(), MAX_FALLBACK_LINES);
    assert_eq!(fallback_lines(&tall, 1.0e9, 12.0).count(), MAX_FALLBACK_LINES);
    assert_eq!(fallback_lines("a\nb\nc", 30.0, 12.0).count(), 2);
    assert_eq!(fallback_lines("a\nb", 0.0, 12.0).count(), 1);
    assert_eq!(fallback_lines("a\nb", f32::NAN, 12.0).count(), 1);
}

#[test]
fn the_fallback_text_is_clipped_to_the_equation_frame() {
    // A long line of a source that does not lay out, in a narrow frame (40 by 100 px, 30 by
    // 75 pt): the lines are drawn inside a clip of the frame, nested in the block's, so they
    // cannot run over neighbours, and the clip is lifted again before the next object (a text
    // box below the equation in the same block) is drawn.
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    s.execute("insert.textBox", json!({"at": "B12", "text": "later box"})).unwrap();
    let mut wb = (*s.doc().unwrap().wb).clone();
    if let Some(sh) = wb.sheet_mut(0) {
        for x in sh.shapes.iter_mut().filter(|x| x.kind == gridcraft_model::ShapeKind::Equation) {
            x.text = format!("frac{{{}", "l".repeat(200));
            x.anchor.width = 40.0;
            x.anchor.height = 100.0;
        }
    }
    let mut t = Session::new();
    t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
    let (pdf, _) = pdf_of(&mut t, json!({}));
    let text = String::from_utf8_lossy(&pdf);
    let clip = text.find("30 75 re W n").expect("a clip the size of the frame");
    let run = text.find("(frac{llll").expect("the source line");
    let later = text.find("(later box) Tj").expect("the text box after the equation");
    assert!(clip < run && run < later, "clip, then the text, then the later object");
    // The net number of saved graphics states (`q` less `Q`) before an operator.
    let depth = |at: usize| text[..at].lines().filter(|l| *l == "q").count() as i64 - text[..at].lines().filter(|l| *l == "Q").count() as i64;
    assert_eq!(depth(run), depth(clip), "the text is drawn under the frame's clip");
    assert_eq!(depth(later), depth(clip) - 1, "the later object is drawn with the frame's state restored");
}

#[test]
#[allow(clippy::disallowed_methods)] // tests run only off wasm, where the clock exists
fn an_equation_source_of_a_megabyte_prints_a_bounded_excerpt() {
    // A file can carry a source far past `MAX_SOURCE_BYTES` (the drawing part may be 512 MiB). It
    // never lays out, so the fallback prints the first 4,096 bytes and does no work on the rest:
    // the PDF holds one run of that length, not the megabyte, and export takes bounded time.
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    let mut wb = (*s.doc().unwrap().wb).clone();
    if let Some(sh) = wb.sheet_mut(0) {
        for x in sh.shapes.iter_mut() {
            x.text = "l".repeat(1 << 20);
        }
    }
    let mut t = Session::new();
    t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
    let start = std::time::Instant::now();
    let (pdf, _) = pdf_of(&mut t, json!({}));
    let took = start.elapsed();
    let text = String::from_utf8_lossy(&pdf);
    let longest = text.split(|c| c != 'l').map(str::len).max().unwrap_or(0);
    assert_eq!(longest, gridcraft_math::MAX_SOURCE_BYTES, "the run is the excerpt and no more");
    assert!(pdf.len() < 64 * 1024, "the PDF holds the excerpt, not the megabyte: {} bytes", pdf.len());
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
}

#[test]
fn equations_print_with_the_symbol_font() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("insert.equation", json!({"latex": "\\sum_{i=1}^{n} \\alpha_i \\le \\infty \\pm \\sqrt{x} \\times \\partial y", "cell": "B2"}))
        .unwrap();
    s.execute("insert.equation", json!({"latex": "\\mathbb{R} \\oplus \\text{\u{4E2D}}", "cell": "B8"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "/BaseFont /Symbol >>"), "maths symbols use the Symbol font");
    assert!(contains(&pdf, "/BaseFont /Times-Italic"), "variables are italic");
    // The summation (0xE5) and alpha (0x61) codes in Symbol.
    assert!(contains(&pdf, "(\\345) Tj") && contains(&pdf, "(a) Tj"));
    // A glyph no standard font has is a [?] box.
    assert!(contains(&pdf, "(?) Tj"));
}

/// Printing the workbook leaves out sheets marked not to print, unless every sheet is.
#[test]
fn workbook_printing_skips_excluded_sheets() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    for name in ["One", "Two"] {
        let mut sh = gridcraft_model::Sheet::new(name);
        sh.set_value(CellRef::new(0, 0), Value::Text(name.into()));
        wb.sheets.push(std::sync::Arc::new(sh));
    }
    let all = super::layout::PrintOptions { all_sheets: true, ..Default::default() };
    let printed = |wb: &gridcraft_model::Workbook| super::layout::layouts(wb, &all).iter().map(|l| l.sheet).collect::<Vec<_>>();
    assert_eq!(printed(&wb), vec![0, 1]);
    std::sync::Arc::make_mut(&mut wb.sheets[0]).print.excluded = true;
    assert_eq!(printed(&wb), vec![1]);
    // Printing the active sheet alone still prints it.
    let active = super::layout::PrintOptions::default();
    assert_eq!(super::layout::layouts(&wb, &active).iter().map(|l| l.sheet).collect::<Vec<_>>(), vec![0]);
    std::sync::Arc::make_mut(&mut wb.sheets[1]).print.excluded = true;
    assert_eq!(printed(&wb), vec![0, 1]);
}

/// Page Setup's `excluded` marks the sheet; whole-workbook PDF export then skips it.
#[test]
fn page_setup_excluded_leaves_the_sheet_out_of_workbook_export() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "one"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "two"})).unwrap();
    let (_, both) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert_eq!(both, 2);
    assert!(s.execute("pageLayout.pageSetup", json!({})).unwrap().get("excluded").is_none());
    let r = s.execute("pageLayout.pageSetup", json!({"sheet": "Two", "excluded": true})).unwrap();
    assert_eq!(r["excluded"], true);
    let (pdf, one) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert_eq!(one, 1);
    assert!(contains(&pdf, "(one) Tj") && !contains(&pdf, "(two) Tj"));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({"sheets": "all"})).1, 2);
}

/// Workbook printing never falls back to an excluded sheet when every other sheet is empty, and a
/// range given for an excluded active sheet still prints.
#[test]
fn excluded_active_sheet_is_not_the_empty_fallback_but_prints_an_explicit_range() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    let mut one = gridcraft_model::Sheet::new("One");
    one.set_value(CellRef::new(0, 0), Value::Text("One".into()));
    one.print.excluded = true;
    wb.sheets.push(std::sync::Arc::new(one));
    wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Two")));
    assert_eq!(wb.active_sheet(), 0);
    let sheets_of = |opts: &super::layout::PrintOptions| super::layout::layouts(&wb, opts).iter().map(|l| l.sheet).collect::<Vec<_>>();
    // One is excluded, Two is blank: Two's blank page, not One.
    let all = super::layout::PrintOptions { all_sheets: true, ..Default::default() };
    assert_eq!(sheets_of(&all), vec![1]);
    // An explicit range for the (excluded) active sheet prints it.
    let ranged = super::layout::PrintOptions {
        all_sheets: true,
        ranges: gridcraft_core::RangeRef::parse("A1:B2").into_iter().collect(),
        ..Default::default()
    };
    let lays = super::layout::layouts(&wb, &ranged);
    assert_eq!(lays.iter().map(|l| (l.sheet, l.area)).collect::<Vec<_>>(), vec![(0, gridcraft_core::RangeRef::parse("A1:B2").unwrap())]);
}

/// When every visible sheet is excluded they all print, with or without a range for the active one.
#[test]
fn every_sheet_excluded_prints_them_all_also_with_a_range() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    for name in ["One", "Two"] {
        let mut sh = gridcraft_model::Sheet::new(name);
        sh.set_value(CellRef::new(0, 0), Value::Text(name.into()));
        sh.print.excluded = true;
        wb.sheets.push(std::sync::Arc::new(sh));
    }
    let sheets_of = |opts: &super::layout::PrintOptions| super::layout::layouts(&wb, opts).iter().map(|l| l.sheet).collect::<Vec<_>>();
    assert_eq!(sheets_of(&super::layout::PrintOptions { all_sheets: true, ..Default::default() }), vec![0, 1]);
    let ranged = super::layout::PrintOptions {
        all_sheets: true,
        ranges: gridcraft_core::RangeRef::parse("A1:B2").into_iter().collect(),
        ..Default::default()
    };
    assert_eq!(sheets_of(&ranged), vec![0, 1]);
}

#[test]
fn chart_budget_counts_path_points_and_drops_charts_that_do_not_fit() {
    use gridcraft_chart::Prim;
    let line = |n: usize| Prim::Line { pts: vec![[0.0, 0.0]; n], color: [0, 0, 0, 255], width: 1.0, dash: false };
    // A smoothed line is its points, not one unit.
    assert_eq!(chart_cost(&[line(4000), Prim::Circle { cx: 0.0, cy: 0.0, r: 1.0, fill: None, stroke: None }]), 4002);
    // Room for exactly two copies of a 1,000-point chart.
    let mut pics = PicCache::default();
    pics.chart_prims = MAX_CHART_PRIMS - 2002;
    let mut renders = 0;
    for expect in [true, true, false, false] {
        let got = pics.chart((0, 0), || {
            renders += 1;
            vec![line(1000)]
        });
        assert_eq!(got.is_some(), expect);
    }
    assert_eq!(renders, 1, "a rejected chart is not rendered again");
    assert!(pics.charts.is_empty(), "and its primitives are not kept");
    // A chart too big for what is left is dropped without being cached at all.
    let mut pics = PicCache::default();
    pics.chart_prims = MAX_CHART_PRIMS - 10;
    assert!(pics.chart((0, 1), || vec![line(1000)]).is_none());
    assert!(pics.charts.is_empty() && pics.rejected_charts.contains(&(0, 1)));
}

/// Saving as .xlsx, which can't hold the `excluded` mark, says so in the result; the format that
/// keeps it, a plain copy, and a workbook without the mark save quietly.
#[test]
fn saving_reports_an_excluded_mark_the_format_drops() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-losses-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let excluded = |path: &str| {
        let mut s = Session::new();
        s.execute("file.open", json!({"path": path})).unwrap();
        s.doc().unwrap().wb.sheets.iter().any(|sh| sh.print.excluded)
    };
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "one"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    for r in [s.execute("file.saveAs", json!({"path": at("plain.xlsx")})), s.execute("file.save", json!({})), s.execute("file.saveBytes", json!({}))]
    {
        assert!(r.unwrap().get("warnings").is_none(), "nothing is lost");
    }
    s.execute("pageLayout.pageSetup", json!({"sheet": "Two", "excluded": true})).unwrap();
    let saved = s.execute("file.save", json!({})).unwrap();
    assert!(saved["warnings"][0].as_str().is_some_and(|w| w.contains("Two")), "{saved}");
    assert!(!excluded(&at("plain.xlsx")), "the mark is gone once the file is reopened");
    for r in [
        s.execute("file.saveAs", json!({"path": at("marked.xlsm")})),
        s.execute("file.saveBytes", json!({"format": "xlsx"})),
        s.execute_headless("file.save", json!({"path": at("headless.xlsx")})),
    ] {
        assert!(r.unwrap()["warnings"][0].as_str().is_some_and(|w| w.contains("Two")));
    }
    assert!(s.take_ui_requests().is_empty(), "a programmatic save never asks");
    assert!(s.execute("file.saveAs", json!({"path": at("copy.csv")})).unwrap().get("warnings").is_none());
    assert!(s.execute("file.saveAs", json!({"path": at("kept.json")})).unwrap().get("warnings").is_none());
    assert!(excluded(&at("kept.json")), "GridCraft's own format keeps it");
    let _ = std::fs::remove_dir_all(&dir);
}

fn preview_ranges(s: &mut Session, p: Json) -> Vec<String> {
    let r = s.execute("file.printPreview", p).unwrap();
    r["pageList"].as_array().unwrap().iter().map(|pg| pg["range"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_range_prints_instead_of_the_print_area_and_each_area_gets_its_own_pages() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("cell.set", json!({"cell": "H20", "input": "y"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"printArea": "F10:H20"})).unwrap();
    assert_eq!(preview_ranges(&mut s, json!({})), ["F10:H20"]);
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2"})), ["A1:B2"]);
    // Several areas, like a multi-area selection: one run of pages each, in the order given.
    assert_eq!(preview_ranges(&mut s, json!({"range": "D4:E5,A1:B2"})), ["D4:E5", "A1:B2"]);
    assert_eq!(preview_ranges(&mut s, json!({"range": "Sheet1!A1:B2, D4:E5"})), ["A1:B2", "D4:E5"]);
    let (_, pages) = pdf_of(&mut s, json!({"range": "A1:B2,D4:E5"}));
    assert_eq!(pages, 2);
    for bad in ["A1:B2,", "A1:B2,nope", ","] {
        assert!(s.execute("file.printPreview", json!({"range": bad})).is_err(), "{bad}");
    }
}

#[test]
fn a_sheet_qualifier_on_a_later_area_does_not_swallow_the_earlier_ones() {
    let mut s = s();
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2,Sheet1!D4:E5"})), ["A1:B2", "D4:E5"]);
    assert_eq!(preview_ranges(&mut s, json!({"range": "Sheet1!A1:B2,Sheet1!D4:E5"})), ["A1:B2", "D4:E5"]);
    // A comma inside a quoted sheet name is not an area separator.
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2,'a,b'!D4:E5"})), ["A1:B2", "D4:E5"]);
}

/// XLSX id 34 is ISO B5 (176 × 250 mm), not the Letter fallback of the old name.
#[test]
fn imported_xlsx_b5_envelope_uses_iso_b5_print_dimensions() {
    use std::io::{Cursor, Read, Write};
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), gridcraft_core::Value::Text("x".into()));
    wb.sheet_mut(0).unwrap().print.paper = "Legal".into();
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut part = input.by_index(i).unwrap();
        let mut data = Vec::new();
        part.read_to_end(&mut data).unwrap();
        let name = part.name().unwrap().to_string();
        if name == "xl/worksheets/sheet1.xml" {
            let xml = String::from_utf8(data).unwrap();
            assert!(xml.contains(r#"paperSize="5""#));
            // Set the input id independently of the shared paper-name mapping under test.
            data = xml.replace(r#"paperSize="5""#, r#"paperSize="34""#).into_bytes();
        }
        output.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        output.write_all(&data).unwrap();
    }
    let bytes = output.finish().unwrap().into_inner();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "iso-b5.xlsx", "base64": crate::io::base64_encode(&bytes)})).unwrap();
    let preview = s.execute("file.printPreview", json!({})).unwrap();
    let page = &preview["pageList"][0];
    assert!((page["width"].as_f64().unwrap() - 498.90).abs() < 0.01, "{page}");
    assert!((page["height"].as_f64().unwrap() - 708.66).abs() < 0.01, "{page}");
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "/MediaBox [0 0 498.9 708.66]"));
}

#[test]
fn printed_cells_are_formatted_once_with_the_same_text() {
    // A non-General cell was formatted for its colour and again for its text.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1.5, 45000, "text", 7, -2, 12]]})).unwrap();
    let codes = ["0.00", "m/d/yyyy", "@", "0.0 \"kg\"", "[Red]0.0;[Blue]-0.0", "0*-"];
    for (col, code) in ["A1", "B1", "C1", "D1", "E1", "F1"].iter().zip(codes) {
        s.execute("home.numberFormat", json!({"range": col, "code": code})).unwrap();
    }
    super::text::FORMAT_CALLS.with(|n| n.set(0));
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(super::text::FORMAT_CALLS.with(std::cell::Cell::get), codes.len());
    let wb = &s.doc().unwrap().wb;
    for (col, code) in codes.iter().enumerate() {
        let v = wb.active().unwrap().value(CellRef::new(0, col as u32));
        let shown = crate::display::value_text_as(wb, &v, code);
        assert!(contains(&pdf, &format!("({shown}) Tj")), "{code} prints as {shown}");
    }
}

#[test]
fn empty_invisibly_styled_cells_do_not_blow_up_pagination() {
    let mut wb = Workbook::new();
    let mut invisible = Style::default();
    invisible.font.bold = true;
    invisible.num_fmt = gridcraft_model::NumFmt::new("0.00");
    let invisible_id = wb.styles.intern(invisible);

    let mut filled = Style::default();
    filled.fill.pattern = PatternType::Solid;
    filled.fill.fg = Color::Rgb(0x336699);
    let filled_id = wb.styles.intern(filled);

    let mut bordered = Style::default();
    bordered.borders.bottom = BorderLine { style: BorderStyle::Thin, color: Color::Rgb(0x000000) };
    let bordered_id = wb.styles.intern(bordered);

    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text("Title"));
    sh.set_value(CellRef::new(4, 2), Value::Number(42.0));
    // 1000 rows × 20 columns of empty cells with invisible (font/numfmt-only) styling.
    for r in 5..1000 {
        for c in 0..20 {
            sh.cells.set(CellRef::new(r, c), gridcraft_model::Cell::styled(Value::Empty, invisible_id));
        }
    }
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(4, 2)));
    assert_eq!(lay.pages.len(), 1);

    // Adding a visible fill or visible border extends the print range to include it.
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(CellRef::new(6, 4), gridcraft_model::Cell::styled(Value::Empty, filled_id));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(6, 4)));

    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(CellRef::new(8, 5), gridcraft_model::Cell::styled(Value::Empty, bordered_id));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(8, 5)));
}

#[test]
fn blank_trailing_pages_are_trimmed_on_sparse_l_shaped_sheet() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    // Tall column A spanning 2 vertical pages (60 rows), plus a wide header in row 1 spanning 2 horizontal pages (12 cols).
    // Page grid is 2×2 in DownThenOver order: (r0,c0) data, (r1,c0) data, (r0,c1) header, (r1,c1) completely blank trailing page.
    for r in 0..60 {
        sh.set_value(CellRef::new(r, 0), Value::Number(r as f64));
    }
    sh.set_value(CellRef::new(0, 11), Value::text("Wide header"));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.row_bands.len(), 2);
    assert_eq!(lay.col_bands.len(), 2);
    assert_eq!(lay.pages, vec![(0, 0), (1, 0), (0, 1)], "trailing blank page (1, 1) must be omitted");
}

#[test]
fn column_width_geometry_matches_excel_normal_font_pagination() {
    // Reproduces horizontal page-break geometry with Arial 10pt Normal font on Letter portrait
    // (0.7" side margins => 511.2 pt printable width):
    // cols A,B = 178 px (25.5 chars), col C = 213 px (30.5 chars), col D = 101 px (14.5 chars).
    // At legacy 0.75 pt/px all 4 columns summed to 502.5 pt and leaked col D onto page 1;
    // with modeled 600-dpi Arial 10pt MDW (46 dots = 5.52 pt/char), A..C = 448.7 pt and A..D = 528.3 pt > 511.2 pt,
    // so col D cleanly breaks to page 2.
    let mut normal = Style::default();
    normal.font.name = "Arial".into();
    normal.font.size = 10.0;
    let mut wb = Workbook::new();
    wb.styles = StyleTable::with_default(normal);
    let sh = wb.sheet_mut(0).unwrap();
    for (c, w) in [(0, 178.0), (1, 178.0), (2, 213.0), (3, 101.0)] {
        sh.cols.entry(c).or_default().size = Some(w);
        sh.set_value(CellRef::new(0, c), Value::text(format!("Col{c}")));
    }
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.col_bands, vec![(0, 2), (3, 3)]);
}

#[test]
fn contiguous_solid_fill_banner_coalesces_into_one_rect_without_seams() {
    let mut wb = Workbook::new();
    let mut banner = Style::default();
    banner.fill.pattern = PatternType::Solid;
    banner.fill.fg = Color::Rgb(0x336699);
    let banner_id = wb.styles.intern(banner);

    let sh = wb.sheet_mut(0).unwrap();
    for c in 0..4 {
        sh.cells.set(CellRef::new(0, c), gridcraft_model::Cell::styled(Value::Empty, banner_id));
    }
    sh.set_value(CellRef::new(0, 0), Value::text("Banner"));

    let lays = layouts(&wb, &PrintOptions::default());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let stream = String::from_utf8_lossy(&pdf);
    let fill_ops: Vec<&str> = stream.lines().filter(|l| l.ends_with(" re f")).collect();
    assert_eq!(fill_ops.len(), 1, "4 contiguous same-colour cells must emit one coalesced fill rect, got: {fill_ops:?}");
}

#[test]
fn unwrapped_text_overflows_across_empty_and_hidden_neighbours_at_print_column_scale() {
    let mut normal = Style::default();
    normal.font.name = "Arial".into();
    normal.font.size = 10.0;
    let mut wb = Workbook::new();
    wb.styles = StyleTable::with_default(normal);

    let mut title_style = Style::default();
    title_style.font.name = "Arial".into();
    title_style.font.size = 18.0;
    let title_id = wb.styles.intern(title_style);

    let sh = wb.sheet_mut(0).unwrap();
    for (c, w) in [(0, 178.0), (1, 178.0), (2, 213.0)] {
        sh.cols.entry(c).or_default().size = Some(w);
    }
    let title = "Long Report Header Title Spanning Columns";
    sh.cells.set(CellRef::new(0, 0), gridcraft_model::Cell::styled(Value::text(title), title_id));
    // Col B is empty (allows overflow), Col C is populated (stops overflow).
    sh.set_value(CellRef::new(0, 2), Value::text("Date"));

    let lays = layouts(&wb, &PrintOptions::default());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let stream = String::from_utf8_lossy(&pdf);
    let title_pos = stream.find(&format!("({title}) Tj")).expect("title text in PDF");
    let clip_line = stream[..title_pos].lines().rev().find(|l| l.ends_with(" re W n")).expect("clip rect before title");
    let parts: Vec<f32> = clip_line.split_whitespace().take(4).filter_map(|t| t.parse().ok()).collect();
    let clip_w = parts[2];
    let expected_ab_w = (178.0 + 178.0) * lays[0].col_px_to_pt;
    assert!((clip_w - expected_ab_w).abs() < 0.2, "overflow clip width {clip_w} should span A+B ({expected_ab_w})");
}

#[test]
fn range_override_and_print_titles_suppress_blank_trailing_page_trimming() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for r in 0..60 {
        sh.set_value(CellRef::new(r, 0), Value::Number(r as f64));
    }
    sh.set_value(CellRef::new(0, 11), Value::text("Wide header"));

    // Explicit range override keeps all 4 pages, including blank trailing (1, 1).
    let ovr = RangeRef::new(CellRef::new(0, 0), CellRef::new(59, 11));
    let lay_ovr = layout_sheet(&wb, 0, &PrintOptions::default(), Some(ovr)).unwrap();
    assert_eq!(lay_ovr.pages.len(), 4);

    // Repeated title rows/cols keep trailing pages because titles print on them.
    wb.sheet_mut(0).unwrap().print.title_rows = Some((0, 0));
    let lay_titles = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay_titles.pages.len(), 4);
}

#[test]
fn visible_conditional_formatting_expands_print_range_and_prevents_trimming() {
    let mut wb = Workbook::new();
    let fill_style = Style { fill: gridcraft_model::Fill::solid(Color::Rgb(0xDCE6F1)), ..Style::default() };
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text("Top"));
    sh.cond_formats.push(gridcraft_model::CondFormat {
        ranges: vec![RangeRef::new(CellRef::new(55, 11), CellRef::new(55, 11))],
        rule: gridcraft_model::CfRule::Blanks { style: Box::new(fill_style) },
        priority: 1,
        stop_if_true: false,
    });
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(55, 11)));
    assert_eq!(lay.pages.len(), 4, "trailing page (1, 1) holds visible CF fill and must not be trimmed");
}

#[test]
fn absolute_anchor_keeps_physical_position_and_size_under_column_scaling() {
    let mut normal = Style::default();
    normal.font.name = "Arial".into();
    normal.font.size = 10.0;
    let mut wb = Workbook::new();
    wb.styles = StyleTable::with_default(normal);
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text("A"));
    sh.shapes.push(gridcraft_model::Shape {
        id: 1,
        kind: ShapeKind::Rectangle,
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 100.0, dy: 40.0, width: 80.0, height: 40.0, mode: gridcraft_model::AnchorMode::Absolute },
        fill: Color::Rgb(0xFF0000),
        line: Color::Auto,
        text: String::new(),
        format: gridcraft_model::ShapeFormat::default(),
        rotation: 0.0,
        math: gridcraft_model::EquationCache::default(),
    });
    let lays = layouts(&wb, &PrintOptions::default());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let stream = String::from_utf8_lossy(&pdf);
    // Red polygon vertices must use physical 0.75 pt/px (dx=75pt, width=60pt), not col_px_to_pt (~0.7886).
    let expected_x0 = lays[0].margins[0] + layout::GRID_EDGE_INSET_PT + 100.0 * PX_TO_PT;
    let expected_x1 = expected_x0 + 80.0 * PX_TO_PT;
    assert!(
        stream.contains(&format!("{expected_x0:.2} ")) || stream.contains(&format!("{expected_x0:.1} ")),
        "expected physical x0={expected_x0:.2} in stream"
    );
    assert!(
        stream.contains(&format!("{expected_x1:.2} ")) || stream.contains(&format!("{expected_x1:.1} ")),
        "expected physical x1={expected_x1:.2} in stream"
    );
}

#[test]
fn vertical_row_scaling_and_non_custom_font_autofit_match_excel_geometry() {
    let mut normal = Style::default();
    normal.font.name = "Arial".into();
    normal.font.size = 10.0;
    let mut wb = Workbook::new();
    wb.styles = StyleTable::with_default(normal);
    let mut segoe11 = Style::default();
    segoe11.font.name = "Segoe UI".into();
    segoe11.font.size = 11.0;
    let segoe11_id = wb.styles.intern(segoe11);

    let sh = wb.sheet_mut(0).unwrap();
    // Row 0: explicit customHeight=25.5pt (34 px); Row 1: non-custom ht=16pt (21.33 px) with Segoe UI 11.
    sh.rows.insert(0, gridcraft_model::LineInfo { size: Some(34.0), custom: true, ..Default::default() });
    sh.rows.insert(1, gridcraft_model::LineInfo { size: Some(16.0 * 4.0 / 3.0), custom: false, ..Default::default() });
    sh.cells.set(CellRef::new(0, 0), gridcraft_model::Cell::styled(Value::text("Banner"), segoe11_id));
    sh.cells.set(CellRef::new(1, 0), gridcraft_model::Cell::styled(Value::text("Data"), segoe11_id));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    // Custom row stays at 34 px and scales by ~0.726 pt/px (~24.7pt); non-custom Segoe UI 11 auto-fits to 22 px (~15.97pt).
    let r0_pt = lay.row_height(wb.sheet(0).unwrap(), 0) * lay.ky();
    let r1_pt = lay.row_height(wb.sheet(0).unwrap(), 1) * lay.ky();
    assert!((r0_pt - 24.7).abs() < 0.15, "row 0 height {r0_pt}pt");
    assert!((r1_pt - 15.97).abs() < 0.15, "row 1 height {r1_pt}pt");
}

#[test]
fn unwrapped_text_overflowing_past_right_edge_expands_print_range_and_survives_trim() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for c in 0..8 {
        sh.cols.entry(c).or_default().size = Some(80.0);
    }
    // Last populated column H (col 7) sits near right edge of page 1; long unwrapped text overflows into col I/J (page 2).
    sh.set_value(CellRef::new(0, 0), Value::text("Start"));
    sh.set_value(CellRef::new(0, 7), Value::text("This unwrapped description clearly overflows into adjacent empty columns on page two"));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert!(lay.area.end.col > 7, "overflow should expand area past col H, got {:?}", lay.area);
    assert_eq!(lay.pages.len(), 2, "overflow page must not be trimmed as blank");
}

#[test]
fn absolute_anchor_on_page_two_below_autofit_delta_row_is_drawn_at_exact_coords() {
    let mut wb = Workbook::new();
    let big_font = wb.styles.intern(Style { font: gridcraft_model::Font { size: 36.0, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    // Row 2 has a 36pt font without customHeight, creating a large auto-fit row delta on page 1.
    for r in 0..70 {
        sh.set_value(CellRef::new(r, 0), Value::Number(r as f64));
    }
    sh.set_style(CellRef::new(2, 0), big_font);
    let lays0 = layouts(&wb, &PrintOptions::default());
    assert!(!lays0[0].row_deltas.is_empty(), "expected auto-fit delta on page 1");
    assert!(lays0[0].row_bands.len() >= 2, "expected at least 2 vertical pages");
    let p2_first_row = lays0[0].row_bands[1].0;

    // Place an Absolute-anchored red rectangle right at the top of page 2 (row = p2_first_row).
    let dx = 24.0_f32;
    let dy = 8.0_f32;
    let w = 80.0_f32;
    let h = 20.0_f32;
    wb.sheet_mut(0).unwrap().shapes.push(gridcraft_model::Shape {
        id: 7,
        kind: ShapeKind::Rectangle,
        anchor: Anchor { cell: CellRef::new(p2_first_row, 0), dx, dy, width: w, height: h, mode: gridcraft_model::AnchorMode::Absolute },
        fill: Color::Rgb(0xFF0000),
        line: Color::Auto,
        text: String::new(),
        format: gridcraft_model::ShapeFormat::default(),
        rotation: 0.0,
        math: gridcraft_model::EquationCache::default(),
    });

    let lays = layouts(&wb, &PrintOptions::default());
    assert_eq!(lays[0].pages.len(), 2);
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let doc = String::from_utf8_lossy(&pdf);
    // Extract each page's content stream (`stream\n...\nendstream`).
    let streams: Vec<&str> = doc.split("\nstream\n").skip(1).filter_map(|s| s.split("\nendstream").next()).collect();
    assert_eq!(streams.len(), 2, "expected 2 page content streams");
    fn find_red_poly(stream: &str) -> Option<&str> {
        let lines: Vec<&str> = stream.lines().collect();
        lines.windows(2).find_map(|w| (w[0] == "1 0 0 rg" && w[1].ends_with(" h f")).then_some(w[1]))
    }
    assert!(find_red_poly(streams[0]).is_none(), "page-2 Absolute shape must not leak onto page 1");
    let poly_line = find_red_poly(streams[1]).expect("page-2 Absolute shape must emit a filled red polygon path on page 2");
    // Parse `x0 y0 m x1 y1 l x2 y2 l x3 y3 l h f` directly.
    let tokens: Vec<&str> = poly_line.split_whitespace().collect();
    assert_eq!(tokens.len(), 14, "unexpected polygon operator: {poly_line}");
    assert_eq!((tokens[2], tokens[5], tokens[8], tokens[11], tokens[12], tokens[13]), ("m", "l", "l", "l", "h", "f"));
    let x0: f32 = tokens[0].parse().unwrap();
    let y0_pdf: f32 = tokens[1].parse().unwrap();
    let x1: f32 = tokens[3].parse().unwrap();
    let y2_pdf: f32 = tokens[7].parse().unwrap();

    let lay = &lays[0];
    let expected_x0 = lay.margins[0] + layout::GRID_EDGE_INSET_PT + dx * PX_TO_PT * lay.scale;
    let expected_x1 = expected_x0 + w * PX_TO_PT * lay.scale;
    let expected_y0 = lay.margins[2] + layout::GRID_EDGE_INSET_PT + dy * PX_TO_PT * lay.scale;
    let expected_y1 = expected_y0 + h * PX_TO_PT * lay.scale;
    // PDF y-axis is bottom-up (`page_h - y`).
    let expected_y0_pdf = lay.page_h - expected_y0;
    let expected_y1_pdf = lay.page_h - expected_y1;
    assert!((x0 - expected_x0).abs() < 0.05, "x0={x0} vs expected {expected_x0} in `{poly_line}`");
    assert!((x1 - expected_x1).abs() < 0.05, "x1={x1} vs expected {expected_x1} in `{poly_line}`");
    assert!((y0_pdf - expected_y0_pdf).abs() < 0.05, "y0_pdf={y0_pdf} vs expected {expected_y0_pdf} in `{poly_line}`");
    assert!((y2_pdf - expected_y1_pdf).abs() < 0.05, "y2_pdf={y2_pdf} vs expected {expected_y1_pdf} in `{poly_line}`");
}

#[test]
fn overflowing_text_with_columns_hidden_to_xfd_terminates_fast_with_exact_bounds() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    // Hide every column from E (col 4) through XFD (MAX_COLS - 1), except col 10,000 is left visible on one test below.
    for c in 4..MAX_COLS {
        sh.cols.insert(c, gridcraft_model::LineInfo { hidden: true, ..Default::default() });
    }
    // Add many overflowing text rows in col D (col 3) + many unrelated merges to exercise indexed merge lookup.
    let long_text = "Long overflowing text that would otherwise scan 16,380 hidden columns out to XFD";
    for r in 0..400 {
        sh.set_value(CellRef::new(r, 3), Value::text(long_text));
        sh.merges.push(RangeRef::new(CellRef::new(r, 0), CellRef::new(r, 1)));
    }
    let lays = layouts(&wb, &PrintOptions::default());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    assert!(pdf.starts_with(b"%PDF-"));
    assert_eq!(lays[0].hidden_col_runs, vec![(4, MAX_COLS - 1)]);
    assert_eq!(layout::next_visible_col(&lays[0].hidden_col_runs, 4), None);
    assert_eq!(lays[0].area.end.col, 3, "hidden columns E..=XFD must not expand print bounds");

    // Unhide a single distant column (col 10,000) and verify overflow jumps straight to it cleanly.
    wb.sheet_mut(0).unwrap().cols.remove(&10_000);
    let lay_gap = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(layout::next_visible_col(&lay_gap.hidden_col_runs, 4), Some(10_000));
    assert_eq!(lay_gap.area.end.col, 10_000, "overflow must jump past hidden run 4..=9999 into visible col 10,000");
}

#[test]
fn center_across_title_extends_print_range_and_retains_spanned_pages() {
    let mut wb = Workbook::new();
    let center_across =
        wb.styles.intern(Style { align: gridcraft_model::Alignment { h: HAlign::CenterAcross, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text("Title"));
    for c in 0..=5 {
        sh.set_style(CellRef::new(0, c), center_across);
    }
    // Unrelated empty CenterAcross cells on a blank row without a leading content cell must not expand bounds.
    for c in 0..=10 {
        sh.set_style(CellRef::new(15, c), center_across);
    }
    for r in 1..10 {
        for c in 0..=2 {
            sh.set_value(CellRef::new(r, c), Value::Number((r * 10 + c) as f64));
        }
    }
    let range = layout::sheet_print_range(&wb, 0, wb.sheet(0).unwrap()).unwrap();
    assert_eq!(range, RangeRef::new(CellRef::new(0, 0), CellRef::new(9, 5)), "CenterAcross A1:F1 must extend print range to A1:F10");
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(9, 5)));

    // Now span a CenterAcross title across a horizontal page break (A1:L1) over 2-page-tall A2:C60 data:
    // page (0, 1) holds part of the centered title span and must be kept, while blank trailing (1, 1) is trimmed.
    let mut wb2 = Workbook::new();
    let ca2 = wb2.styles.intern(Style { align: gridcraft_model::Alignment { h: HAlign::CenterAcross, ..Default::default() }, ..Default::default() });
    let sh2 = wb2.sheet_mut(0).unwrap();
    sh2.set_value(CellRef::new(0, 0), Value::text("Wide Centered Report Title"));
    for c in 0..=11 {
        sh2.set_style(CellRef::new(0, c), ca2);
    }
    for r in 1..60 {
        for c in 0..=2 {
            sh2.set_value(CellRef::new(r, c), Value::Number(r as f64));
        }
    }
    let lay2 = layout_sheet(&wb2, 0, &PrintOptions::default(), None).unwrap();
    assert_eq!(lay2.area, RangeRef::new(CellRef::new(0, 0), CellRef::new(59, 11)));
    assert_eq!(lay2.row_bands.len(), 2);
    assert_eq!(lay2.col_bands.len(), 2);
    assert_eq!(lay2.pages, vec![(0, 0), (1, 0), (0, 1)], "page (0, 1) holding CenterAcross span must be kept; blank (1, 1) trimmed");
}

#[test]
fn short_indented_text_triggers_overflow_beyond_column_width() {
    let mut wb = Workbook::new();
    let indented = wb.styles.intern(Style { align: gridcraft_model::Alignment { indent: 8, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    // Default col width is 64px (~46-48 pt). "Hi" has len*size*0.85 = 2*11*0.85 = 18.7 pt <= cell_w,
    // but with indent=8 (54 pt) + padding (3 pt) + text_width, it clearly overflows into col B.
    sh.cells.set(CellRef::new(0, 0), gridcraft_model::Cell::styled(Value::text("Hi"), indented));
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert!(lay.area.end.col >= 1, "indented short text must overflow past col A, got {:?}", lay.area);
}

#[test]
fn overflowing_text_draws_continuation_on_adjacent_horizontal_pages() {
    let mut wb = Workbook::new();
    let right_align = wb.styles.intern(Style { align: Alignment { h: HAlign::Right, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    for c in 0..10 {
        sh.cols.entry(c).or_default().size = Some(80.0);
    }
    let right_msg = "OverflowRightContinuationMarker across page break into column H and I";
    // Row 0: G1 (col 6, last col on page 1) overflows rightward onto an otherwise-empty page 2 (cols H..).
    sh.set_value(CellRef::new(0, 0), Value::text("Start"));
    sh.set_value(CellRef::new(0, 6), Value::text(right_msg));

    let lays_right = layouts(&wb, &PrintOptions::default());
    assert_eq!(lays_right[0].col_bands.len(), 2, "expected 2 horizontal pages, got {:?}", lays_right[0].col_bands);
    assert_eq!(lays_right[0].col_bands[0].1, 6, "G (col 6) must be the last column on page 1");
    assert_eq!(lays_right[0].col_bands[1].0, 7, "H (col 7) must be the first column on page 2");
    assert_eq!(lays_right[0].pages.len(), 2, "overflow-only page 2 must be retained");
    let pdf_right = render_pdf(&wb, &lays_right, "", "").unwrap().bytes;
    let doc_right = String::from_utf8_lossy(&pdf_right);
    let streams_right: Vec<&str> = doc_right.split("\nstream\n").skip(1).filter_map(|s| s.split("\nendstream").next()).collect();
    assert_eq!(streams_right.len(), 2, "expected 2 page content streams");
    assert!(streams_right[0].contains("OverflowRightContinuationMarker"), "page 1 must draw rightward overflow source G1");
    assert!(streams_right[1].contains("OverflowRightContinuationMarker"), "page 2 must draw rightward overflow continuation from G1");

    // Row 2: H3 (col 7, first col on page 2) is right-aligned and overflows leftward into G3/F3 (page 1).
    let left_msg = "OverflowLeftContinuationMarker across page break into column G and F";
    wb.sheet_mut(0).unwrap().cells.set(CellRef::new(2, 7), gridcraft_model::Cell::styled(Value::text(left_msg), right_align));
    let lays = layouts(&wb, &PrintOptions::default());
    assert_eq!(lays[0].col_bands.len(), 2);
    assert_eq!(lays[0].pages.len(), 2);
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let doc = String::from_utf8_lossy(&pdf);
    let streams: Vec<&str> = doc.split("\nstream\n").skip(1).filter_map(|s| s.split("\nendstream").next()).collect();
    assert_eq!(streams.len(), 2);
    assert!(streams[0].contains("OverflowRightContinuationMarker"), "page 1 must draw rightward overflow source G1");
    assert!(streams[1].contains("OverflowRightContinuationMarker"), "page 2 must draw rightward overflow continuation from G1");
    assert!(streams[1].contains("OverflowLeftContinuationMarker"), "page 2 must draw leftward overflow source H3");
    assert!(streams[0].contains("OverflowLeftContinuationMarker"), "page 1 must draw leftward overflow continuation from H3");
}

#[test]
fn center_across_title_draws_continuation_on_second_horizontal_page() {
    // 1. Short banner centered across A1:L1 sits entirely on page 1 (midpoint around col F/G,
    // page break after col I): page 2 must NOT emit an invisible clipped copy of the text.
    let mut wb_short = Workbook::new();
    let ca_short = wb_short.styles.intern(Style { align: Alignment { h: HAlign::CenterAcross, ..Default::default() }, ..Default::default() });
    let sh_short = wb_short.sheet_mut(0).unwrap();
    sh_short.set_value(CellRef::new(0, 0), Value::text("ShortCenterAcrossBanner"));
    for c in 0..=11 {
        sh_short.set_style(CellRef::new(0, c), ca_short);
    }
    let lays_short = layouts(&wb_short, &PrintOptions::default());
    assert_eq!(lays_short[0].col_bands.len(), 2);
    assert_eq!(lays_short[0].pages.len(), 2);
    let pdf_short = render_pdf(&wb_short, &lays_short, "", "").unwrap().bytes;
    let doc_short = String::from_utf8_lossy(&pdf_short);
    let streams_short: Vec<&str> = doc_short.split("\nstream\n").skip(1).filter_map(|s| s.split("\nendstream").next()).collect();
    assert_eq!(streams_short.len(), 2);
    assert!(streams_short[0].contains("ShortCenterAcrossBanner"), "page 1 must draw short CenterAcross title");
    assert!(
        !streams_short[1].contains("ShortCenterAcrossBanner"),
        "page 2 must not emit invisible clipped copy of CenterAcross title that does not reach page 2"
    );

    // 2. Banner centered across A1:R1 (18 equal columns, 9 on page 1 and 9 on page 2) has its
    // center right on the page 1 / page 2 break, so it visibly crosses onto page 2.
    let mut wb = Workbook::new();
    let ca = wb.styles.intern(Style { align: Alignment { h: HAlign::CenterAcross, ..Default::default() }, ..Default::default() });
    let banner = "CenterAcrossPageBreakBanner";
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text(banner));
    for c in 0..=17 {
        sh.set_style(CellRef::new(0, c), ca);
    }
    let lays = layouts(&wb, &PrintOptions::default());
    let lay = &lays[0];
    assert_eq!(lay.col_bands.len(), 2, "expected 2 horizontal pages, got {:?}", lay.col_bands);
    assert_eq!(lay.pages.len(), 2);
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let doc = String::from_utf8_lossy(&pdf);
    let streams: Vec<&str> = doc.split("\nstream\n").skip(1).filter_map(|s| s.split("\nendstream").next()).collect();
    assert_eq!(streams.len(), 2);
    assert!(streams[0].contains(banner), "page 1 must draw CenterAcross title");
    assert!(streams[1].contains(banner), "page 2 must draw visible CenterAcross title continuation");

    // Verify the banner's exact horizontal placement on page 2 crosses page 2's left clip edge.
    let p2_lines: Vec<&str> = streams[1].lines().collect();
    let tj_idx = p2_lines.iter().position(|l| l.contains(banner)).expect("page 2 banner Tj line");
    let tm_line = p2_lines[..tj_idx].iter().rev().find(|l| l.ends_with(" Tm")).expect("page 2 banner Tm line");
    let tokens: Vec<&str> = tm_line.split_whitespace().collect();
    assert_eq!(tokens.len(), 7, "unexpected Tm operator: {tm_line}");
    let tx_p2: f32 = tokens[4].parse().unwrap();
    let sh = wb.sheet(0).unwrap();
    let st = wb.styles.get(ca);
    let font = Font::styled(Font::family_for(&st.font.name), st.font.bold, st.font.italic);
    let size = st.font.size * lay.scale;
    let tw = gridcraft_pdf::text_width(font, size, banner);
    let kx = lay.col_px_to_pt * lay.scale;
    let page2_clip_l = lay.margins[0] + layout::GRID_EDGE_INSET_PT;
    let a1_x_on_p2 = page2_clip_l + (sh.col_left(0) - sh.col_left(lay.col_bands[1].0)) as f32 * kx;
    let span_w = (sh.col_left(18) - sh.col_left(0)) as f32 * kx;
    let expected_tx_p2 = a1_x_on_p2 + (span_w - tw) / 2.0;
    assert!((tx_p2 - expected_tx_p2).abs() < 0.05, "page 2 banner x={tx_p2} vs expected {expected_tx_p2} (Tm: `{tm_line}`)");
    assert!(tx_p2 < page2_clip_l && tx_p2 + tw > page2_clip_l, "banner [{tx_p2}, {}] must straddle page 2 left edge {page2_clip_l}", tx_p2 + tw);
}

#[test]
fn explicit_print_area_excludes_overflow_from_outside_cells() {
    let mut wb = Workbook::new();
    let right_align = wb.styles.intern(Style { align: Alignment { h: HAlign::Right, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    sh.print.print_area = Some(RangeRef::parse("C1:F20").unwrap());
    sh.set_value(CellRef::new(0, 1), Value::text("OutsideLeftOverflowMarker extending well into C1 and D1"));
    sh.cells
        .set(CellRef::new(0, 6), gridcraft_model::Cell::styled(Value::text("OutsideRightOverflowMarker extending well into F1 and E1"), right_align));
    sh.set_value(CellRef::new(1, 3), Value::text("InsidePrintAreaMarker"));

    let lays = layouts(&wb, &PrintOptions::default());
    assert_eq!(lays[0].area, RangeRef::parse("C1:F20").unwrap());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let doc = String::from_utf8_lossy(&pdf);
    assert!(doc.contains("InsidePrintAreaMarker"), "printed area cell must appear in PDF");
    assert!(!doc.contains("OutsideLeftOverflowMarker"), "cell B1 outside print_area must not overflow into C1");
    assert!(!doc.contains("OutsideRightOverflowMarker"), "cell G1 outside print_area must not overflow into F1");
}

#[test]
fn range_override_excludes_overflow_from_outside_cells() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(1, 1), Value::text("OutsideSelectionOverflowMarker extending well into C2 and D2"));
    sh.set_value(CellRef::new(2, 3), Value::text("InsideSelectionMarker"));

    let opts = PrintOptions { ranges: vec![RangeRef::parse("C2:F10").unwrap()], ..Default::default() };
    let lays = layouts(&wb, &opts);
    assert_eq!(lays[0].area, RangeRef::parse("C2:F10").unwrap());
    let pdf = render_pdf(&wb, &lays, "", "").unwrap().bytes;
    let doc = String::from_utf8_lossy(&pdf);
    assert!(doc.contains("InsideSelectionMarker"), "selected cell must appear in PDF");
    assert!(!doc.contains("OutsideSelectionOverflowMarker"), "cell B2 outside range_override must not overflow into C2");
}

#[test]
fn leftward_text_overflow_widens_print_range_min_col() {
    let mut wb = Workbook::new();
    let right_align = wb.styles.intern(Style { align: Alignment { h: HAlign::Right, ..Default::default() }, ..Default::default() });
    let center_align = wb.styles.intern(Style { align: Alignment { h: HAlign::Center, ..Default::default() }, ..Default::default() });
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(
        CellRef::new(0, 3),
        gridcraft_model::Cell::styled(Value::text("Long right-aligned text overflowing leftward across C1 and B1"), right_align),
    );
    let range = layout::sheet_print_range(&wb, 0, wb.sheet(0).unwrap()).unwrap();
    assert!(range.start.col < 3, "right-aligned overflow from D1 must widen print range leftward, got {range:?}");
    assert_eq!(range.end.col, 3);

    // Centered text in D3 with empty neighbours widens both start.col and end.col.
    wb.sheet_mut(0).unwrap().cells.set(
        CellRef::new(2, 3),
        gridcraft_model::Cell::styled(Value::text("Long centered text overflowing both leftward and rightward across columns"), center_align),
    );
    let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert!(lay.area.start.col < 3, "centered overflow must widen min_col leftward, got {:?}", lay.area);
    assert!(lay.area.end.col > 3, "centered overflow must widen max_col rightward, got {:?}", lay.area);
}
