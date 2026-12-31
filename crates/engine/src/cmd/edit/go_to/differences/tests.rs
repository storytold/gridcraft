use gridcraft_model::{Cell, PyCode};

use super::*;
use crate::cmd::edit::json;

const ROWS: &str = "rowDifferences";
const COLUMNS: &str = "columnDifferences";

fn book(cells: &[(&str, &str)]) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for (cell, input) in cells {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s
}

fn select(s: &mut Session, range: &str, active: &str) {
    s.execute("selection.set", json!({"range": range, "active": active})).unwrap();
}

/// The cells found, or `""` when there are none; the selection must then be as it was.
fn found(s: &mut Session, kind: &str, range: &str, active: &str) -> String {
    select(s, range, active);
    let before = s.doc().unwrap().selection.clone();
    match s.execute("edit.goToSpecial", json!({"kind": kind})) {
        Ok(r) => r["selection"].as_str().unwrap().to_owned(),
        Err(e) => {
            assert_eq!(e.to_string(), "No cells were found.");
            assert_eq!(s.doc().unwrap().selection, before);
            String::new()
        }
    }
}

fn change_sheet(s: &mut Session, change: impl FnOnce(&mut Sheet)) {
    let d = s.doc_mut().unwrap();
    let mut wb = (*d.wb).clone();
    change(wb.sheet_mut(0).unwrap());
    d.wb = Arc::new(wb);
}

fn at(cell: &str) -> CellRef {
    CellRef::parse(cell).unwrap()
}

#[test]
fn the_typed_cell_in_a_column_or_row_of_formulas_is_found() {
    // D4 is typed and shows the same value as the formula it replaced.
    let mut s = book(&[("B2", "2"), ("C2", "3"), ("B3", "4"), ("C3", "5"), ("B4", "6"), ("C4", "7")]);
    for (cell, input) in [("D2", "=B2*C2"), ("D3", "=B3*C3"), ("D4", "42"), ("D5", "=B5*C5"), ("D6", "=$B$2*C6")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    for active in ["D2", "D3", "D5"] {
        assert_eq!(found(&mut s, COLUMNS, "D2:D6", active), "D4,D6", "{active}");
        let selection = &s.doc().unwrap().selection;
        assert_eq!((selection.active, selection.anchor), (at("D4"), at("D4")));
    }
    assert_eq!(found(&mut s, COLUMNS, "D2:D3", "D3"), "");

    let mut s = book(&[("A3", "=A1+A2"), ("B3", "=B1+B2"), ("C3", "0"), ("D3", "=D1+D2"), ("E3", "=E2+E1")]);
    assert_eq!(found(&mut s, ROWS, "A3:E3", "B3"), "C3,E3");
}

#[test]
fn every_line_is_compared_with_its_own_cell_beside_the_active_cell() {
    let mut s = book(&[]);
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 1], [5, 5, 6], [7, 7, 7]]})).unwrap();
    for (kind, active, expected) in [
        (ROWS, "A1", "B1,C2"),
        (ROWS, "C3", "A2,B1:B2"),
        (ROWS, "B2", "A1,C1:C2"),
        (COLUMNS, "A1", "A2:A3,B2:B3,C2:C3"),
        (COLUMNS, "B3", "A1:A2,B1:B2,C1:C2"),
    ] {
        assert_eq!(found(&mut s, kind, "A1:C3", active), expected, "{kind} {active}");
    }
}

#[test]
fn contents_are_compared_by_kind_and_value() {
    let same = [
        ("1", "1.0"),
        ("abc", "abc"),
        ("TRUE", "true"),
        ("#N/A", "#N/A"),
        ("", ""),
        ("=sum(a9:b9)", "=SUM(A9:B9)"),
        ("=SHEET2!A$1", "=Sheet2!A$1"),
        ("=Rate*2", "=RATE*2"),
        ("=\"\"", "=\"\""),
    ];
    let different = [
        ("1", "2"),
        ("1", "'1"),
        ("1", "TRUE"),
        ("abc", "ABC"),
        ("abc", "abc "),
        ("", "0"),
        ("", "=\"\""),
        ("5", "=5"),
        ("=\"a\"", "=\"A\""),
        ("=A9", "=$A9"),
        ("=Sheet2!A9", "=A9"),
        ("=SUM(A9:B9)", "=SUM(A9:.B9)"),
        ("#N/A", "#REF!"),
    ];
    let pairs = same.iter().map(|p| (p, "")).chain(different.iter().map(|p| (p, "B2")));
    for ((left, right), expected) in pairs {
        // C2 keeps the row in use when both cells are blank.
        let mut s = book(&[("C2", "used")]);
        s.execute("home.insertSheet", json!({})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        for (cell, input) in [("A2", left), ("B2", right)] {
            // The right formula is written one column on, as filling would.
            let input = if cell == "B2" { shifted(input) } else { (*input).to_owned() };
            s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        assert_eq!(found(&mut s, ROWS, "A2:B2", "A2"), expected, "{left:?} against {right:?}");
    }
}

/// `input` as it reads after filling it one column to the right.
fn shifted(input: &str) -> String {
    let Some(formula) = input.strip_prefix('=') else { return input.to_owned() };
    let e = gridcraft_formula::parse(formula).unwrap();
    format!("={}", gridcraft_formula::print(&gridcraft_formula::adjust::shift_relative(e, 0, 1)))
}

#[test]
fn only_selected_cells_count_with_several_areas() {
    let mut s = book(&[]);
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3, 4], [1, 1, 1, 9], [1, 5, 1, 1]]})).unwrap();
    for (kind, range, active, expected) in [
        // Column B lies between the areas and is not selected.
        (ROWS, "A1:A3,C1:D3", "A1", "C1,D1:D2"),
        // The comparison cell is in the active cell's column, also for an area without it.
        (ROWS, "A1,B2:D3", "A1", "B3,D2"),
        (COLUMNS, "A1:B1,C3:D3", "A1", "C3,D3"),
        // Overlapping areas give each cell once.
        (ROWS, "A1:C1,B1:D1", "A1", "B1,C1,D1"),
    ] {
        assert_eq!(found(&mut s, kind, range, active), expected, "{kind} {range}");
    }
    select(&mut s, "A1:C1,B1:D1", "A1");
    assert_eq!(s.execute("edit.goToSpecial", json!({"kind": ROWS})).unwrap()["count"], 3);
}

#[test]
fn one_selected_cell_stands_for_the_used_range() {
    let mut s = book(&[("B2", "1"), ("C2", "1"), ("B3", "1"), ("C3", "2")]);
    assert_eq!(found(&mut s, ROWS, "B2", "B2"), "C3");
    // Outside the used range the comparison cells are blank.
    assert_eq!(found(&mut s, COLUMNS, "E9", "E9"), "B2:B3,C2:C3");
    s.execute("selection.set", json!({"range": "E9:F10"})).unwrap();
    s.execute("home.mergeCells", json!({})).unwrap();
    assert_eq!(found(&mut s, COLUMNS, "E9:F10", "E9"), "B2:B3,C2:C3");
    assert_eq!(found(&mut book(&[]), ROWS, "A1", "A1"), "");
}

#[test]
fn whole_columns_and_rows_end_with_the_used_cells() {
    let mut s = book(&[("A1", "=B1"), ("A2", "=B2"), ("A3", "3"), ("A5", "=B5"), ("C5", "x")]);
    assert_eq!(found(&mut s, COLUMNS, "A:A", "A1"), "A3:A4");
    assert_eq!(found(&mut s, COLUMNS, "A2:A1048576", "A2"), "A3:A4");
    assert_eq!(found(&mut s, COLUMNS, "A:Z", "A5"), "A3:A4,C1:C4");
    assert_eq!(found(&mut s, ROWS, "5:5", "A5"), "B5,C5");
    assert_eq!(found(&mut s, ROWS, "A1:XFD1048576", "B1"), "A1:A3,A5,C5");
    assert_eq!(found(&mut s, ROWS, "XFD:XFD", "XFD1"), "");
    // An area with an end of its own is compared in full.
    assert_eq!(found(&mut s, COLUMNS, "A5:A8", "A5"), "A6:A8");
}

#[test]
fn a_spilled_value_counts_as_its_array_formula() {
    let mut s = book(&[("A1", "=SEQUENCE(3,2)"), ("A4", "4"), ("D1", "=SEQUENCE(3)")]);
    assert_eq!(found(&mut s, COLUMNS, "A1:A4", "A2"), "A4");
    assert_eq!(found(&mut s, ROWS, "A1:D3", "B3"), "C1:C3,D1:D3");
    // An array formula differs from the same formula entered plainly.
    select(&mut s, "F1", "F1");
    s.execute("cell.set", json!({"cell": "F1", "input": "=1+1", "array": true})).unwrap();
    s.execute("cell.set", json!({"cell": "F2", "input": "=1+1"})).unwrap();
    assert_eq!(found(&mut s, COLUMNS, "F1:F2", "F1"), "F2");
}

#[test]
fn python_cells_are_compared_by_code_not_by_result() {
    let mut s = book(&[("A1", "1"), ("A5", "=1")]);
    change_sheet(&mut s, |sheet| {
        for (cell, code, object) in [("A2", "1", false), ("A3", "1", false), ("A4", "2 - 1", false), ("A6", "1", true)] {
            let py = PyCode { object, ..PyCode::new(code) };
            sheet.set_cell(at(cell), Cell { py: Some(Arc::new(py)), ..Cell::value(Value::Number(1.0)) });
        }
    });
    assert_eq!(found(&mut s, COLUMNS, "A1:A6", "A2"), "A1,A4:A6");
}

#[test]
fn hidden_formulas_of_a_protected_sheet_are_compared_by_value() {
    let mut s = book(&[("A1", "=1+1"), ("A2", "=2"), ("A3", "=3"), ("A4", "2"), ("C1", "=SEQUENCE(3)*0"), ("D1", "=SEQUENCE(3)")]);
    change_sheet(&mut s, |sheet| {
        for (cell, code) in [("B1", "1"), ("B2", "2 - 1")] {
            sheet.set_cell(at(cell), Cell { py: Some(Arc::new(PyCode::new(code))), ..Cell::value(Value::Number(1.0)) });
        }
    });
    let hidden = json!({"range": "A1:D4", "style": {"protection": {"locked": true, "hidden": true}}});
    s.execute("home.formatCells", hidden).unwrap();
    let differences = [("A1:A4", "A2:A4"), ("B1:B2", "B2"), ("C1:C3", ""), ("D1:D3", "")];
    let shown_differences = [("A1:A4", "A3"), ("B1:B2", ""), ("C1:C3", ""), ("D1:D3", "D2:D3")];
    for (range, expected) in differences {
        assert_eq!(found(&mut s, COLUMNS, range, &range[..2]), expected, "{range}");
    }
    s.execute("review.protectSheet", json!({})).unwrap();
    for (range, expected) in shown_differences {
        assert_eq!(found(&mut s, COLUMNS, range, &range[..2]), expected, "{range} on a protected sheet");
    }
}

/// The result must not tell whether the hidden formula is the one in view.
#[test]
fn a_hidden_formula_differs_from_a_visible_one_even_when_they_match() {
    let mut s = book(&[("A1", "=1+1"), ("A2", "=1+1"), ("A3", "=1+1"), ("A4", "=2")]);
    s.execute("home.formatCells", json!({"range": "A2", "style": {"protection": {"locked": true, "hidden": true}}})).unwrap();
    assert_eq!(found(&mut s, COLUMNS, "A1:A4", "A1"), "A4");
    s.execute("review.protectSheet", json!({})).unwrap();
    for (active, expected) in [("A1", "A2,A4"), ("A2", "A1,A3:A4")] {
        assert_eq!(found(&mut s, COLUMNS, "A1:A4", active), expected, "compared with {active} on a protected sheet");
    }
}

#[test]
fn hidden_and_merged_cells_are_compared_as_stored() {
    let mut s = book(&[("A1", "1"), ("B1", "1"), ("A2", "1"), ("B2", "2"), ("A3", "1")]);
    change_sheet(&mut s, |sheet| {
        sheet.rows.entry(1).or_default().hidden = true;
        sheet.merges.push(RangeRef::parse("B2:C3").unwrap());
    });
    assert_eq!(found(&mut s, ROWS, "A1:C3", "A1"), "B2:B3,C1:C3");
}

#[test]
fn a_formula_that_does_not_parse_is_compared_by_its_text() {
    let mut s = book(&[]);
    change_sheet(&mut s, |sheet| {
        for (cell, text) in [("A1", "SUM(("), ("A2", "SUM(("), ("A3", "SUM(")] {
            sheet.set_cell(at(cell), Cell::formula(Formula::new(text)));
        }
    });
    assert_eq!(found(&mut s, COLUMNS, "A1:A3", "A1"), "A3");
}

#[test]
fn too_many_used_cells_are_refused_and_value_types_do_not_apply() {
    let mut s = book(&[("A1", "1"), ("XFD1048576", "1")]);
    for params in [json!({"kind": ROWS}), json!({"kind": COLUMNS})] {
        select(&mut s, "A1", "A1");
        assert!(s.execute("edit.goToSpecial", params).unwrap_err().to_string().contains("range too large"));
    }
    let error = s.execute("edit.goToSpecial", json!({"kind": ROWS, "valueTypes": ["text"]})).unwrap_err();
    assert!(error.to_string().contains("only to constants or formulas"), "{error}");
}

#[test]
fn pictures_in_cells_are_compared_by_image() {
    let mut s = book(&[]);
    change_sheet(&mut s, |sheet| {
        for (cell, data) in [("A1", [1]), ("A2", [1]), ("A3", [2])] {
            sheet.set_picture(at(cell), Arc::new(CellPicture { data: data.to_vec(), mime: "image/png".into(), alt: String::new() }));
        }
    });
    assert_eq!(found(&mut s, COLUMNS, "A1:A3", "A1"), "A3");
}

#[test]
fn the_active_cell_is_in_the_selection_past_the_limit_on_areas() {
    let mut s = book(&[]);
    let rows: Vec<_> = (0..6000).map(|row| json!([row % 2, if row == 1 { 9 } else { 7 }])).collect();
    s.execute("range.setValues", json!({"range": "A2", "values": rows})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [[0, 7]]})).unwrap();
    found(&mut s, COLUMNS, "A1:B6001", "A1");
    let selection = &s.doc().unwrap().selection;
    assert!(selection.ranges.iter().any(|range| range.contains(selection.active)), "{:?}", selection.active);
}
