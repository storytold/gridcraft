use gridcraft_engine::Session;
use serde_json::json;

fn col_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().wb.active().unwrap().tables.iter().flat_map(|t| t.columns.iter().map(|c| c.name.clone())).collect()
}

// #6149: `insert.table` used `to_ascii_lowercase` to make header names unique, so two headers that
// differ only in the case of a *non-ASCII* letter (é vs É) were not detected as duplicates and both
// survived. The other places that make names unique (tables.rs) already use full `to_lowercase`.
#[test]
fn insert_table_renames_columns_that_differ_only_in_case_of_a_non_ascii_letter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({ "range": "A1", "values": [["Année", "ANNÉE"], [1, 2]] })).unwrap();
    s.execute("insert.table", json!({ "range": "A1:B2", "header": true, "name": "T" })).unwrap();
    assert_eq!(col_names(&s), ["Année".to_string(), "ANNÉE2".to_string()]);
}

// `Annee` (plain e) and `Année` (é) differ in a letter, not just in case — both stay.
#[test]
fn insert_table_keeps_columns_that_differ_beyond_case() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({ "range": "A1", "values": [["Année", "Annee"], [1, 2]] })).unwrap();
    s.execute("insert.table", json!({ "range": "A1:B2", "header": true, "name": "T" })).unwrap();
    assert_eq!(col_names(&s), ["Année".to_string(), "Annee".to_string()]);
}
