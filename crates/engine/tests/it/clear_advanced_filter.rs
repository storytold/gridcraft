//! Data ▸ Clear shows the rows an in-place Advanced Filter hid.

use gridcraft_engine::{Session, core::CellRef, core::Value, model::Sheet};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, id: &str, p: Json) {
    s.execute(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
}

/// Amounts 10, 20, 30, 40 in A2:A5 with the criteria `>15` in D1:D2, and visible-row sums in F1:F2.
fn amounts() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Amount"], [10], [20], [30], [40]]}));
    run(&mut s, "range.setValues", json!({"range": "D1", "values": [["Amount"], [">15"]]}));
    run(&mut s, "cell.set", json!({"cell": "F1", "input": "=SUBTOTAL(109,A2:A5)"}));
    run(&mut s, "cell.set", json!({"cell": "F2", "input": "=SUBTOTAL(9,A2:A5)"}));
    s
}

fn advanced_filter(s: &mut Session, range: &str) {
    run(s, "data.advancedFilter", json!({"range": range, "criteria": "D1:D2"}));
}

fn clear(s: &mut Session) {
    run(s, "data.clearFilter", json!({}));
}

fn sheet(s: &Session) -> &Sheet {
    s.doc().unwrap().wb.active().unwrap()
}

/// The hidden rows, numbered as on screen.
fn hidden(s: &Session) -> Vec<u32> {
    let sh = sheet(s);
    sh.rows.keys().filter(|r| sh.is_row_hidden(**r)).map(|r| r + 1).collect()
}

fn number(s: &Session, at: &str) -> Value {
    sheet(s).value(CellRef::parse(at).unwrap())
}

fn reopen(s: &mut Session) -> Session {
    let saved = s.execute("file.saveBytes", json!({"name": "t.xlsx"})).unwrap();
    let mut back = Session::new();
    run(&mut back, "file.open", json!({"name": "t.xlsx", "base64": saved["base64"]}));
    back
}

/// `xl/workbook.xml` of the saved file.
fn workbook_part(s: &Session) -> String {
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    std::io::read_to_string(zip.by_name("xl/workbook.xml").unwrap()).unwrap()
}

#[test]
fn clear_shows_the_rows_and_undo_hides_them_again() {
    let mut s = amounts();
    advanced_filter(&mut s, "A1:A5");
    assert_eq!(hidden(&s), [2]);
    assert_eq!((number(&s, "F1"), number(&s, "F2")), (Value::Number(90.0), Value::Number(90.0)));
    clear(&mut s);
    assert!(hidden(&s).is_empty());
    assert_eq!((number(&s, "F1"), number(&s, "F2")), (Value::Number(100.0), Value::Number(100.0)));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(hidden(&s), [2]);
    clear(&mut s);
    assert!(hidden(&s).is_empty());
}

#[test]
fn clear_leaves_rows_hidden_by_hand_outside_the_list() {
    let mut s = amounts();
    run(&mut s, "home.hideRows", json!({"rows": "8:8"}));
    advanced_filter(&mut s, "A1:A5");
    clear(&mut s);
    assert_eq!(hidden(&s), [8]);
    // The filter is gone, so a row hidden by hand in the list is not its business any more.
    run(&mut s, "home.hideRows", json!({"rows": "3:3"}));
    clear(&mut s);
    assert_eq!(hidden(&s), [3, 8]);
}

#[test]
fn clear_works_after_save_and_reopen() {
    for buttons in [false, true] {
        let mut s = amounts();
        run(&mut s, "sheet.rename", json!({"sheet": 0, "name": "Sales, 'May' & June"}));
        if buttons {
            run(&mut s, "data.filter", json!({"range": "A1:A5"}));
        }
        advanced_filter(&mut s, "A1:A5");
        let mut back = reopen(&mut s);
        assert_eq!(hidden(&back), [2], "filter buttons: {buttons}");
        assert_eq!(sheet(&back).advanced_filter, sheet(&s).advanced_filter);
        clear(&mut back);
        assert!(hidden(&back).is_empty(), "filter buttons: {buttons}");
        assert_eq!(sheet(&reopen(&mut back)).advanced_filter, None);
    }
}

#[test]
fn clear_follows_rows_and_cells_inserted_and_deleted() {
    let edits: [(&str, Json, &[u32]); 9] = [
        ("home.insertRows", json!({"rows": "1:2"}), &[4]),
        ("home.deleteRows", json!({"rows": "3:3"}), &[2]),
        ("home.insertColumns", json!({"cols": "A:A"}), &[2]),
        ("home.insertCells", json!({"range": "A1:B1", "shift": "right"}), &[2]),
        // The hidden rows stay where they are when only cells move or the list goes away.
        ("home.insertCells", json!({"range": "A1", "shift": "down"}), &[2]),
        ("home.deleteCells", json!({"range": "A2:A5", "shift": "up"}), &[2]),
        ("home.deleteRows", json!({"rows": "1:1"}), &[1]),
        ("home.deleteRows", json!({"rows": "3:5"}), &[2]),
        ("home.deleteColumns", json!({"cols": "A:A"}), &[2]),
    ];
    for (id, p, still_hidden) in edits {
        let mut s = amounts();
        advanced_filter(&mut s, "A1:A5");
        run(&mut s, id, p);
        assert_eq!(hidden(&s), still_hidden, "{id}");
        clear(&mut s);
        assert!(hidden(&s).is_empty(), "{id}");
    }
}

#[test]
fn deleting_every_filtered_row_ends_the_filter() {
    let mut s = amounts();
    run(&mut s, "home.hideRows", json!({"rows": "8:8"}));
    advanced_filter(&mut s, "A1:A5");
    run(&mut s, "home.deleteRows", json!({"rows": "2:5"}));
    assert_eq!(sheet(&s).advanced_filter, None);
    clear(&mut s);
    assert_eq!(hidden(&s), [4]);
}

#[test]
fn a_second_advanced_filter_replaces_the_first() {
    let mut s = amounts();
    run(&mut s, "range.setValues", json!({"range": "A10", "values": [["Amount"], [5], [50]]}));
    advanced_filter(&mut s, "A1:A5");
    advanced_filter(&mut s, "A10:A12");
    assert_eq!(hidden(&s), [11]);
    clear(&mut s);
    assert!(hidden(&s).is_empty());
}

/// `amounts` beside a table whose saved filter hides row 4, as in a reopened file.
fn amounts_beside_a_filtered_table() -> Session {
    let mut s = amounts();
    run(&mut s, "range.setValues", json!({"range": "H1", "values": [["Kind"], ["a"], ["a"], ["b"], ["a"]]}));
    run(&mut s, "insert.table", json!({"range": "H1:H5", "header": true}));
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let sh = wb.sheet_mut(0).unwrap();
    let criterion = gridcraft_engine::model::FilterCriterion::Values { values: vec!["a".into()], blanks: false, identities: vec![] };
    sh.tables[0].filter = vec![(0, criterion)];
    sh.rows.entry(3).or_default().hidden = true;
    s
}

#[test]
fn a_table_filter_keeps_its_rows_hidden() {
    let mut s = amounts_beside_a_filtered_table();
    for (list, filtered) in [("A1:A3", vec![2, 4]), ("A1:A5", vec![2, 4])] {
        advanced_filter(&mut s, list);
        assert_eq!(hidden(&s), filtered, "{list}");
        clear(&mut s);
        assert_eq!(hidden(&s), [4], "{list}");
    }
    run(&mut s, "data.filter", json!({"range": "A1:A5"}));
    clear(&mut s);
    assert_eq!(hidden(&s), [4], "an AutoFilter without criteria");
}

#[test]
fn the_list_is_saved_under_one_name() {
    let mut s = amounts();
    run(&mut s, "formulas.defineName", json!({"name": "_xlnm._FilterDatabase", "refersTo": "=Sheet1!$A$1:$A$2", "scope": "Sheet1"}));
    advanced_filter(&mut s, "A1:A5");
    let mut back = reopen(&mut s);
    clear(&mut back);
    assert!(hidden(&back).is_empty());
    let names = workbook_part(&s);
    assert_eq!(names.matches("_FilterDatabase").count(), 1, "{names}");
}

#[test]
fn an_autofilter_over_the_list_takes_over() {
    let mut s = amounts();
    advanced_filter(&mut s, "A1:A5");
    run(&mut s, "data.filter", json!({"range": "A1:A5"}));
    run(&mut s, "data.filterBy", json!({"column": "A", "values": ["10"]}));
    assert_eq!(hidden(&s), [3, 4, 5]);
    clear(&mut s);
    assert!(hidden(&s).is_empty());
    run(&mut s, "home.hideRows", json!({"rows": "3:3"}));
    run(&mut s, "data.filter", json!({}));
    assert_eq!(hidden(&s), [3], "no filter hid this row");
}

#[test]
fn turning_off_another_filter_keeps_the_advanced_filter() {
    let mut s = amounts();
    run(&mut s, "range.setValues", json!({"range": "H10", "values": [["Kind"], ["a"], ["b"]]}));
    run(&mut s, "data.filter", json!({"range": "H10:H12"}));
    run(&mut s, "data.filterBy", json!({"column": "H", "values": ["a"]}));
    advanced_filter(&mut s, "A1:A5");
    assert_eq!(hidden(&s), [2, 12]);
    run(&mut s, "data.filter", json!({}));
    assert_eq!(hidden(&s), [2]);
    clear(&mut s);
    assert!(hidden(&s).is_empty());
}

#[test]
fn turning_off_a_filter_beside_the_list_ends_the_advanced_filter() {
    let mut s = amounts();
    run(&mut s, "data.filter", json!({"range": "A1:A5"}));
    run(&mut s, "data.filterBy", json!({"column": "A", "values": ["10", "20", "30"]}));
    advanced_filter(&mut s, "A1:A5");
    run(&mut s, "data.filter", json!({}));
    assert!(hidden(&s).is_empty());
    assert_eq!(sheet(&s).advanced_filter, None);
    run(&mut s, "home.hideRows", json!({"rows": "4:4"}));
    assert_eq!(number(&s, "F2"), Value::Number(100.0), "a row hidden by hand still counts");
    clear(&mut s);
    assert_eq!(hidden(&s), [4]);
}

#[test]
fn a_filtered_table_does_not_keep_the_advanced_filter_out_of_the_file() {
    let mut s = amounts();
    run(&mut s, "range.setValues", json!({"range": "H10", "values": [["Kind"], ["a"], ["b"]]}));
    run(&mut s, "insert.table", json!({"range": "H10:H12", "header": true}));
    run(&mut s, "selection.set", json!({"range": "H11"}));
    run(&mut s, "data.filterBy", json!({"column": "H", "values": ["a"]}));
    advanced_filter(&mut s, "A1:A5");
    let mut back = reopen(&mut s);
    assert_eq!(hidden(&back), [2, 12]);
    assert_eq!(number(&back, "F2"), Value::Number(90.0));
    clear(&mut back);
    assert!(!hidden(&back).contains(&2));
}
