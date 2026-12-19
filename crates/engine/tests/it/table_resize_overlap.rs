use gridcraft_engine::Session;
use serde_json::json;

fn table() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1", "values":[["Item", "Qty"], ["x", "7"]]})).unwrap();
    s.execute("insert.table", json!({"range":"A1:B2", "header":true, "name":"T"})).unwrap();
    s
}

fn table_range(s: &Session) -> String {
    s.doc().unwrap().wb.active().unwrap().tables[0].range.a1()
}

#[test]
fn resize_to_disjoint_range_is_rejected_and_keeps_table() {
    let mut s = table();
    assert!(s.execute("table.resize", json!({"table":"T", "range":"D1:E2"})).is_err());
    assert_eq!(table_range(&s), "A1:B2");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().tables[0].columns[1].name, "Qty");
}

#[test]
fn resize_to_overlapping_range_still_works() {
    let mut s = table();
    s.execute("table.resize", json!({"table":"T", "range":"B1:C2"})).unwrap();
    assert_eq!(table_range(&s), "B1:C2");
}

fn two_tables() -> Session {
    let mut s = table();
    s.execute("range.setValues", json!({"range":"D1", "values":[["P", "Q"], ["y", "8"]]})).unwrap();
    s.execute("insert.table", json!({"range":"D1:E2", "header":true, "name":"U"})).unwrap();
    s
}

fn ranges(s: &Session) -> Vec<String> {
    s.doc().unwrap().wb.active().unwrap().tables.iter().map(|t| t.range.a1()).collect()
}

#[test]
fn resize_over_another_table_is_rejected() {
    let mut s = two_tables();
    assert!(s.execute("table.resize", json!({"table":"T", "range":"A1:E2"})).is_err());
    assert_eq!(ranges(&s), ["A1:B2", "D1:E2"]);
    assert!(s.execute("table.resize", json!({"table":"U", "range":"A1:E2"})).is_err());
    assert_eq!(ranges(&s), ["A1:B2", "D1:E2"]);
}

#[test]
fn resize_next_to_another_table_still_works() {
    let mut s = two_tables();
    s.execute("table.resize", json!({"table":"T", "range":"A1:C3"})).unwrap();
    assert_eq!(ranges(&s), ["A1:C3", "D1:E2"]);
}

#[test]
fn resize_keeps_a_renamed_column_query_field() {
    let mut s = table();
    let d = s.doc_mut().unwrap();
    let si = d.wb.active_sheet();
    std::sync::Arc::make_mut(&mut d.wb).sheet_mut(si).unwrap().tables[0].columns[1].query_field_id = Some(7);
    s.execute("range.setValues", json!({"range":"B1", "values":[["Amount"]]})).unwrap();
    s.execute("table.resize", json!({"table":"T", "range":"A1:B3"})).unwrap();
    let col = &s.doc().unwrap().wb.active().unwrap().tables[0].columns[1];
    assert_eq!((col.name.as_str(), col.query_field_id), ("Amount", Some(7)));
}

#[test]
fn resize_preserves_query_fields_only_for_surviving_addresses() {
    let mut s = table();
    let d = s.doc_mut().unwrap();
    let si = d.wb.active_sheet();
    let columns = &mut std::sync::Arc::make_mut(&mut d.wb).sheet_mut(si).unwrap().tables[0].columns;
    columns[0].query_field_id = Some(3);
    columns[1].query_field_id = Some(7);
    s.execute("table.resize", json!({"table":"T", "range":"B1:C3"})).unwrap();
    let cols = &s.doc().unwrap().wb.active().unwrap().tables[0].columns;
    assert_eq!(cols.iter().map(|c| c.query_field_id).collect::<Vec<_>>(), [Some(7), None]);
}

fn sheet(s: &Session) -> &gridcraft_engine::model::Sheet {
    s.doc().unwrap().wb.active().unwrap()
}

fn names(s: &Session, table: usize) -> Vec<String> {
    sheet(s).tables[table].columns.iter().map(|c| c.name.clone()).collect()
}

fn headers(s: &Session, table: usize) -> Vec<String> {
    let sh = sheet(s);
    let r = sh.tables[table].range;
    (r.start.col..=r.end.col).map(|c| sh.value(gridcraft_core::CellRef::new(r.start.row, c)).display()).collect()
}

fn with_headers(range: &str, row: &[&str]) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = vec![row.iter().map(|h| json!(h)).collect::<Vec<_>>(), row.iter().map(|_| json!(1)).collect(), row.iter().map(|_| json!(2)).collect()];
    s.execute("range.setValues", json!({"range": range, "values": rows})).unwrap();
    s.execute("insert.table", json!({"range": range, "header": true, "name": "T"})).unwrap();
    s
}

#[test]
fn resize_onto_another_table_is_rejected() {
    // From the sales sample, growing Table2 over Table1 used to leave two overlapping tables.
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "sales"})).unwrap();
    s.execute("insert.table", json!({"header": true, "range": "M2:N5"})).unwrap();
    s.execute("insert.table", json!({"header": true, "range": "P2:Q5"})).unwrap();
    let e = s.execute("table.resize", json!({"range": "M2:Q5", "table": "Table2"})).unwrap_err().to_string();
    assert!(e.contains("overlap another table"), "{e}");
    let ranges: Vec<String> = sheet(&s).tables.iter().map(|t| t.range.a1()).collect();
    assert!(ranges.contains(&"M2:N5".to_string()) && ranges.contains(&"P2:Q5".to_string()), "{ranges:?}");
    // Down over a table below, or around a whole table, is refused too; next to it is fine.
    let mut s = table();
    s.execute("range.setValues", json!({"range": "A5", "values": [["c"], ["1"]]})).unwrap();
    s.execute("insert.table", json!({"range": "A5:A6", "header": true, "name": "U"})).unwrap();
    assert!(s.execute("table.resize", json!({"table": "T", "range": "A1:B5"})).is_err());
    assert!(s.execute("table.resize", json!({"table": "T", "range": "A1:C9"})).is_err());
    s.execute("table.resize", json!({"table": "T", "range": "A1:B4"})).unwrap();
    assert_eq!(table_range(&s), "A1:B4");
}

#[test]
fn resize_onto_merged_cells_pivot_or_array_is_rejected() {
    let mut s = table();
    s.execute("home.mergeCenter", json!({"range": "D2:E2"})).unwrap();
    let e = s.execute("table.resize", json!({"table": "T", "range": "A1:D2"})).unwrap_err().to_string();
    assert!(e.contains("merged"), "{e}");
    assert_eq!(table_range(&s), "A1:B2");

    let mut s = table();
    s.execute("selection.set", json!({"range": "D1:D2"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "=ROW(1:2)", "array": true})).unwrap();
    let e = s.execute("table.resize", json!({"table": "T", "range": "A1:D2"})).unwrap_err().to_string();
    assert!(e.contains("array"), "{e}");
    assert_eq!(table_range(&s), "A1:B2");

    let mut s = table();
    s.execute("range.setValues", json!({"range": "H1", "values": [["k", "v"], ["x", "1"], ["y", "2"]]})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$H$1:$I$3", "destination": "Sheet1!D3", "filters": ["k"], "values": ["v"]})).unwrap();
    assert!(!sheet(&s).pivots.is_empty());
    let e = s.execute("table.resize", json!({"table": "T", "range": "A1:E2"})).unwrap_err().to_string();
    assert!(e.contains("PivotTable"), "{e}");
    assert_eq!(table_range(&s), "A1:B2");
}

#[test]
fn resize_onto_a_spill_is_allowed() {
    // Excel lets a table take in a spilled formula (the spill then shows #SPILL!).
    let mut s = table();
    s.execute("cell.set", json!({"cell": "D2", "input": "=SEQUENCE(1,2)"})).unwrap();
    s.execute("table.resize", json!({"table": "T", "range": "A1:D2"})).unwrap();
    assert_eq!(table_range(&s), "A1:D2");
}

#[test]
fn resized_in_columns_get_excel_names_written_into_the_header_row() {
    // A resize whose new columns repeated a name left the header row and the column
    // names out of step ("Column3" in memory, "Column32" after reopening).
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "grades"})).unwrap();
    s.execute("home.formatAsTable", json!({"header": "x", "range": "I3:K9", "style": false})).unwrap();
    s.execute("table.resize", json!({"range": "K3:N7", "table": "Table1"})).unwrap();
    let ti = sheet(&s).tables.iter().position(|t| t.name == "Table1").unwrap();
    assert_eq!(names(&s, ti), headers(&s, ti));
    let mut seen = std::collections::HashSet::new();
    assert!(names(&s, ti).iter().all(|n| seen.insert(n.to_lowercase())), "{:?}", names(&s, ti));
    let bytes = gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "t.xlsx").unwrap();
    let (back, _) = gridcraft_engine::io::open_bytes("t.xlsx", &bytes).unwrap();
    let t = back.active().unwrap().tables.iter().find(|t| t.name == "Table1").unwrap();
    assert_eq!(t.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), names(&s, ti));

    // Names Excel gives (observed): an empty header continues a ColumnN on its left, else takes
    // the lowest free ColumnN; a repeated header gets the next free suffix.
    let cases: [(&str, &[&str], &str, &[&str]); 5] = [
        ("A1:B3", &["a", "b"], "A1:E3", &["a", "b", "Column1", "Column2", "Column3"]),
        ("A1:C3", &["Column2", "b", "c"], "A1:F3", &["Column2", "b", "c", "Column1", "Column12", "Column13"]),
        ("A1:B3", &["Column3", "b"], "A1:E3", &["Column3", "b", "Column1", "Column2", "Column22"]),
        ("A1:B3", &["Column1", "b"], "A1:D3", &["Column1", "b", "Column2", "Column3"]),
        ("A1:C3", &["Column1", "Column2", "Column3"], "C1:F3", &["Column3", "Column4", "Column5", "Column6"]),
    ];
    for (range, row, to, want) in cases {
        let mut s = with_headers(range, row);
        s.execute("table.resize", json!({"table": "T", "range": to})).unwrap();
        assert_eq!(names(&s, 0), want.iter().map(|w| w.to_string()).collect::<Vec<_>>(), "{row:?} -> {to}");
        assert_eq!(headers(&s, 0), names(&s, 0), "{row:?} -> {to}");
    }

    // Headers already in the new columns are kept, made unique and turned into text.
    let mut s = with_headers("A1:B3", &["x", "y"]);
    s.execute("range.setValues", json!({"range": "C1", "values": [["X", "x", 5]]})).unwrap();
    s.execute("cell.set", json!({"cell": "F1", "input": "=1+1"})).unwrap();
    s.execute("table.resize", json!({"table": "T", "range": "A1:F3"})).unwrap();
    assert_eq!(names(&s, 0), ["x", "y", "X2", "x3", "5", "2"]);
    assert_eq!(headers(&s, 0), names(&s, 0));
    assert!(sheet(&s).cell(gridcraft_core::CellRef::new(0, 5)).is_some_and(|c| c.formula.is_none()));
}

#[test]
fn resizing_a_table_without_a_header_row_keeps_its_names_and_data() {
    let mut s = with_headers("A1:B3", &["a", "b"]);
    // As a file can have it: the table starts at its first data row (A2:B3), with no header row.
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let t = &mut std::sync::Arc::make_mut(&mut wb.sheets[0]).tables[0];
        t.header_row = false;
        t.range.start.row = 1;
    }
    let r = sheet(&s).tables[0].range;
    assert!(!sheet(&s).tables[0].header_row);
    let to = gridcraft_core::RangeRef::new(r.start, gridcraft_core::CellRef::new(r.end.row, r.end.col + 1));
    let first = sheet(&s).value(r.start).display();
    s.execute("table.resize", json!({"table": "T", "range": to.a1()})).unwrap();
    assert_eq!(names(&s, 0), ["a", "b", "Column1"]);
    assert_eq!(sheet(&s).value(r.start).display(), first);
}

#[test]
fn resized_formula_header_is_named_by_its_value_when_formulas_show() {
    // The formula goes in D1, not next to the table, so entering it doesn't grow the table and
    // the header is named by Resize Table itself.
    let mut s = with_headers("A1:B3", &["x", "y"]);
    s.execute("cell.set", json!({"cell": "D1", "input": "=1+1"})).unwrap();
    assert_eq!(sheet(&s).tables[0].range.a1(), "A1:B3");
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        std::sync::Arc::make_mut(&mut wb.sheets[0]).show_formulas = true;
    }
    s.execute("table.resize", json!({"table": "T", "range": "A1:D3"})).unwrap();
    assert_eq!(names(&s, 0).last().map(String::as_str), Some("2"));
    assert_eq!(headers(&s, 0), names(&s, 0));
}

#[test]
fn resized_picture_header_is_replaced_and_its_picture_removed() {
    let mut s = with_headers("A1:B3", &["x", "y"]);
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let picture = gridcraft_engine::model::CellPicture { data: vec![1, 2, 3], mime: "image/png".into(), alt: String::new() };
        std::sync::Arc::make_mut(&mut wb.sheets[0]).set_picture(gridcraft_core::CellRef::new(0, 2), std::sync::Arc::new(picture));
    }
    s.execute("table.resize", json!({"table": "T", "range": "A1:C3"})).unwrap();
    assert!(!sheet(&s).cell_pictures.contains_key(&gridcraft_core::CellRef::new(0, 2)));
    assert_eq!(headers(&s, 0), names(&s, 0));
}

/// A three-column table whose Status column is filtered to keep, hiding rows 3 and 5 (0-based 2
/// and 4). The criteria live in the sheet AutoFilter, as a filter set in this session does.
fn filtered_table() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [
            ["Item", "Qty", "Status"],
            ["a", 1, "keep"],
            ["b", 2, "drop"],
            ["c", 3, "keep"],
            ["d", 4, "drop"],
        ]}),
    )
    .unwrap();
    s.execute("insert.table", json!({"range": "A1:C5", "header": true, "name": "T"})).unwrap();
    s.execute("selection.set", json!({"cell": "A1"})).unwrap();
    s.execute("data.filterBy", json!({"column": "C", "values": ["keep"]})).unwrap();
    s
}

fn hidden(s: &Session, rows: &[u32]) -> Vec<bool> {
    rows.iter().map(|&r| sheet(s).is_row_hidden(r)).collect()
}

#[test]
fn shrinking_a_filtered_table_drops_removed_column_criteria_and_shows_their_rows() {
    let mut s = filtered_table();
    assert_eq!(hidden(&s, &[2, 4]), [true, true], "the Status filter hides its rows");
    assert_eq!(sheet(&s).autofilter.as_ref().expect("the filter is installed").range.a1(), "A1:C5");

    s.execute("table.resize", json!({"table": "T", "range": "A1:B5"})).unwrap();

    let sh = sheet(&s);
    assert_eq!(sh.tables[0].range.a1(), "A1:B5");
    let af = sh.autofilter.as_ref().expect("the filter stays installed");
    assert_eq!(af.range.a1(), "A1:B5", "the filter follows the table's new width");
    assert!(af.criteria.is_empty(), "the criterion on the removed Status column is dropped");
    assert_eq!(hidden(&s, &[2, 4]), [false, false], "rows only that criterion hid are shown again");
}

#[test]
fn shrinking_a_table_with_saved_criteria_drops_removed_columns_and_shows_their_rows() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [
            ["Item", "Qty", "Status"],
            ["a", 1, "keep"],
            ["b", 2, "drop"],
            ["c", 3, "keep"],
            ["d", 4, "drop"],
        ]}),
    )
    .unwrap();
    s.execute("insert.table", json!({"range": "A1:C5", "header": true, "name": "T"})).unwrap();
    // As a file stores a table filter: the criteria on the table, no sheet AutoFilter, and the
    // rows they hid saved as hidden.
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let sh = std::sync::Arc::make_mut(&mut wb.sheets[0]);
        sh.tables[0].filter =
            vec![(2, gridcraft_engine::model::FilterCriterion::Values { values: vec!["keep".into()], blanks: false, identities: vec![] })];
        for row in [2, 4] {
            sh.rows.entry(row).or_default().hidden = true;
        }
    }

    s.execute("table.resize", json!({"table": "T", "range": "A1:B5"})).unwrap();

    let sh = sheet(&s);
    assert!(sh.tables[0].filter.is_empty(), "the criterion on the removed column is gone");
    let af = sh.autofilter.as_ref().expect("the filter is re-applied with what is left");
    assert!(af.criteria.is_empty());
    assert_eq!(hidden(&s, &[2, 4]), [false, false], "rows only that criterion hid are shown again");
}

#[test]
fn stretching_a_filtered_table_keeps_its_criterion_and_hidden_rows() {
    let mut s = filtered_table();
    s.execute("table.resize", json!({"table": "T", "range": "A1:D5"})).unwrap();

    let sh = sheet(&s);
    let af = sh.autofilter.as_ref().expect("the filter is installed");
    assert_eq!(af.range.a1(), "A1:D5", "the filter grows with the table");
    assert!(af.criteria.iter().any(|(off, _)| *off == 2), "the Status criterion stays on column C");
    assert_eq!(hidden(&s, &[2, 4]), [true, true], "the filter keeps hiding its rows");
}

#[test]
fn resizing_an_xml_table_keeps_bindings_and_leaves_new_columns_unmapped() {
    let mut s = with_headers("A1:B3", &["Name", "Amount"]);
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let t = &mut std::sync::Arc::make_mut(&mut wb.sheets[0]).tables[0];
        t.table_type = Some("xml".into());
        t.columns[0].unique_name = Some("Name".into());
        t.columns[0].xml = Some(gridcraft_engine::model::XmlColumnPr {
            map_id: 7,
            xpath: "/ns:root/ns:name".into(),
            data_type: "string".into(),
            denormalized: false,
        });
        t.columns[1].query_field_id = Some(3);
        t.columns[1].xml = Some(gridcraft_engine::model::XmlColumnPr {
            map_id: 7,
            xpath: "/ns:root/ns:amount".into(),
            data_type: "double".into(),
            denormalized: true,
        });
    }

    s.execute("table.resize", json!({"table": "T", "range": "A1:C3"})).unwrap();
    let t = &sheet(&s).tables[0];
    assert_eq!(t.table_type.as_deref(), Some("xml"));
    assert!(t.columns[0].xml.is_some() && t.columns[1].xml.is_some(), "surviving columns keep their XML bindings");
    assert_eq!(t.columns[0].unique_name.as_deref(), Some("Name"));
    assert_eq!(t.columns[1].query_field_id, Some(3));
    assert!(t.columns[2].xml.is_none() && t.columns[2].unique_name.is_none(), "a column added by the resize is unmapped");

    let bytes = gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "t.xlsx").unwrap();
    let (back, _) = gridcraft_engine::io::open_bytes("t.xlsx", &bytes).unwrap();
    let t = back.active().unwrap().tables.iter().find(|t| t.name == "T").expect("the table round-trips");
    assert_eq!(t.table_type.as_deref(), Some("xml"));
    assert!(t.columns[0].xml.is_some() && t.columns[1].xml.is_some(), "the bindings survive the file");
    assert_eq!(t.columns[0].unique_name.as_deref(), Some("Name"));
    assert!(t.columns[2].xml.is_none(), "the unmapped column stays unmapped in the file");
}

#[test]
fn resizing_a_table_with_a_totals_row_moves_the_totals_row() {
    let mut s = with_headers("A1:B3", &["Item", "Qty"]);
    s.execute("table.totalRow", json!({"on": true})).unwrap();
    assert_eq!(sheet(&s).tables[0].range.a1(), "A1:B4");

    let formula = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["formula"].as_str().map(str::to_string);
    let label = |s: &Session, a: &str| sheet(s).value(gridcraft_core::CellRef::parse(a).unwrap()).display();
    assert!(formula(&mut s, "B4").is_some_and(|f| f.contains("SUBTOTAL")), "the totals formula starts at the table's end");
    assert_eq!(label(&s, "A4"), "Total");

    s.execute("table.resize", json!({"table": "T", "range": "A1:B6"})).unwrap();
    assert_eq!(sheet(&s).tables[0].range.a1(), "A1:B6");
    assert_eq!(formula(&mut s, "B4"), None, "the old totals cell is cleared, not left as data");
    assert!(formula(&mut s, "B6").is_some_and(|f| f.contains("SUBTOTAL")), "the totals formula moves to the new bottom row");
    assert_eq!(label(&s, "A6"), "Total");
    assert_eq!(label(&s, "A4"), "");

    s.execute("table.resize", json!({"table": "T", "range": "A1:B3"})).unwrap();
    assert_eq!(sheet(&s).tables[0].range.a1(), "A1:B3");
    assert_eq!(formula(&mut s, "B6"), None, "the totals row moved up and the old row is gone");
    assert!(formula(&mut s, "B3").is_some_and(|f| f.contains("SUBTOTAL")), "the totals formula is at the new bottom row");
    assert_eq!(label(&s, "A3"), "Total");
}
