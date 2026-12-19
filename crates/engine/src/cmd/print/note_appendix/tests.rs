use gridcraft_model::{Comment, NotePrintMode, Sheet, Workbook};

use super::super::{CellRef, MAX_PAGES, PrintOptions, RangeRef, Value, layouts, render_pdf};
use super::{PdfDoc, append};

fn note(text: &str, visible: bool) -> Comment {
    Comment {
        uid: Default::default(),
        author: "Writer".into(),
        text: text.into(),
        replies: vec![],
        other_threads: vec![],
        threaded: false,
        resolved: false,
        visible,
        dates: vec![],
        note_box: None,
        preserved_note_text: None,
    }
}

fn sheet_with_notes(wb: &mut Workbook, sheet: usize, notes: &[(&str, &str, bool)]) {
    let sh = wb.sheet_mut(sheet).unwrap();
    sh.print.note_print_mode = Some(NotePrintMode::AtEnd);
    for &(cell, text, visible) in notes {
        let cell = CellRef::parse(cell).unwrap();
        sh.set_value(cell, Value::text("Body"));
        sh.comments.insert(cell, note(text, visible));
    }
}

fn pdf(wb: &Workbook, options: &PrintOptions) -> (usize, String) {
    let pages = layouts(wb, options);
    let rendered = render_pdf(wb, &pages, "Book", "").unwrap();
    (rendered.pages, String::from_utf8_lossy(&rendered.bytes).into_owned())
}

#[test]
fn at_end_prints_visible_and_hidden_legacy_notes_after_the_sheet() {
    let mut wb = Workbook::new();
    sheet_with_notes(&mut wb, 0, &[("A2", "Hidden note 907", false), ("A1", "Visible note 402", true)]);
    let sh = wb.sheet_mut(0).unwrap();
    let mut threaded = note("Thread only", true);
    threaded.threaded = true;
    let a3 = CellRef::parse("A3").unwrap();
    sh.set_value(a3, Value::text("ThirdBody"));
    sh.comments.insert(a3, threaded);
    let (pages, output) = pdf(&wb, &PrintOptions::default());
    assert!(output.contains("(ThirdBody) Tj"));
    assert!(!output.contains("Thread only"));
    assert_eq!(pages, 2);
    let a1 = output.find("(Cell: A1) Tj").unwrap();
    let visible = output.find("(Note: Visible note 402) Tj").unwrap();
    let a2 = output.find("(Cell: A2) Tj").unwrap();
    let hidden = output.find("(Note: Hidden note 907) Tj").unwrap();
    assert!(a1 < visible && visible < a2 && a2 < hidden);
    for mode in [None, Some(NotePrintMode::None), Some(NotePrintMode::AsDisplayed)] {
        wb.sheet_mut(0).unwrap().print.note_print_mode = mode;
        let (pages, output) = pdf(&wb, &PrintOptions::default());
        assert_eq!(pages, 1);
        assert!(!output.contains("(Cell: A1) Tj") && !output.contains("(Cell: A2) Tj"));
    }
}

#[test]
fn disjoint_selections_append_once_per_printed_sheet_and_exclude_other_notes() {
    let mut wb = Workbook::new();
    sheet_with_notes(&mut wb, 0, &[("A1", "First note", false), ("B1", "Outside note", true), ("C1", "Third note", true)]);
    wb.sheets.push(std::sync::Arc::new(Sheet::new("Second")));
    sheet_with_notes(&mut wb, 1, &[("A1", "Second sheet note", false)]);
    wb.sheet_mut(0).unwrap().set_value(CellRef::parse("A1").unwrap(), Value::text("One"));
    wb.sheet_mut(0).unwrap().set_value(CellRef::parse("C1").unwrap(), Value::text("Three"));
    wb.sheet_mut(1).unwrap().set_value(CellRef::parse("A1").unwrap(), Value::text("SecondBody"));
    let opts = PrintOptions {
        all_sheets: true,
        ranges: vec![RangeRef::parse("A1").unwrap(), RangeRef::parse("C1").unwrap(), RangeRef::parse("A1").unwrap()],
        fit_to_page: None,
    };
    let (pages, output) = pdf(&wb, &opts);
    // Three requested areas on the first sheet, one on the second, and two appendices.
    assert_eq!(pages, 6);
    let first_body = output.find("(One) Tj").unwrap();
    let third_body = output.find("(Three) Tj").unwrap();
    let first_note = output.find("(Note: First note) Tj").unwrap();
    let second_body = output.find("(SecondBody) Tj").unwrap();
    assert!(first_body < third_body && third_body < first_note && first_note < second_body);
    assert_eq!(output.matches("(Note: First note) Tj").count(), 1);
    assert_eq!(output.matches("(Note: Third note) Tj").count(), 1);
    assert!(!output.contains("Outside note"));
    assert!(output.find("(Note: Third note) Tj").unwrap() < output.find("(Note: Second sheet note) Tj").unwrap());

    let lays = layouts(&wb, &opts);
    let mut doc = PdfDoc::new();
    let mut extra = 0;
    let block = super::PrintedBlock { page: 0, sheet: 0, rows: (0, 0), cols: (0, 0), x: 0.0, y: 0.0, k: 1.0, mirror_axis: None };
    assert!(append(&mut doc, wb.sheet(0).unwrap(), &[block], &lays[0], MAX_PAGES, &mut extra).is_err());
    assert_eq!(extra, 0);
}

#[test]
fn at_end_omits_hidden_rows_filtered_rows_and_columns() {
    use gridcraft_model::{AutoFilter, FilterCriterion, LineInfo};

    let mut wb = Workbook::new();
    sheet_with_notes(
        &mut wb,
        0,
        &[
            ("A1", "Visible cell", false),
            ("A2", "Hidden row", true),
            ("A3", "Filtered row", false),
            ("B1", "Hidden column", false),
            ("A4", "Zero height", false),
        ],
    );
    let sh = wb.sheet_mut(0).unwrap();
    let hidden = LineInfo { hidden: true, ..Default::default() };
    sh.rows.insert(1, hidden);
    sh.rows.insert(2, hidden);
    sh.rows.insert(3, LineInfo { size: Some(0.0), ..Default::default() });
    sh.cols.insert(1, hidden);
    sh.autofilter = Some(AutoFilter {
        range: RangeRef::parse("A2:A3").unwrap(),
        criteria: vec![(0, FilterCriterion::Values { values: vec!["keep".into()], blanks: false, identities: vec![] })],
    });
    assert!(!sh.is_row_filtered(1) && sh.is_row_filtered(2));
    let opts = PrintOptions { ranges: vec![RangeRef::parse("A1:B4").unwrap()], ..Default::default() };
    let (pages, output) = pdf(&wb, &opts);
    assert_eq!(pages, 2);
    assert!(output.contains("(Note: Visible cell) Tj"));
    for hidden in ["Hidden row", "Filtered row", "Hidden column", "Zero height"] {
        assert!(!output.contains(hidden), "{hidden}");
    }
}
