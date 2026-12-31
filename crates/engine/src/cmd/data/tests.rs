use super::*;

#[test]
fn filter_blanks_include_empty_text_and_formula_results() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["id", "f"], ["e", null], ["ef", "=\"\""], ["sp", " "], ["z", 0]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B5"})).unwrap();
    let r = s.execute("data.filterBy", json!({"column": "B", "values": [], "blanks": true})).unwrap();
    assert_eq!(r["hiddenRows"], json!(1));
    let vals = filter_values(&s.doc().unwrap().wb, 0, 1);
    // The `=""` result joins (Blanks) instead of showing as its own empty entry.
    assert!(!vals.iter().any(|(t, _)| t.is_empty()), "{vals:?}");
    let blanks: Vec<_> = vals.into_iter().filter(|(t, _)| t == "(Blanks)").collect();
    assert_eq!(blanks, vec![("(Blanks)".to_string(), true)]);
}

#[test]
fn subtotal_honours_header_false() {
    // #131: with header:false the first data row was treated as a header and left out of its
    // group's subtotal and the grand total.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["East", 10], ["East", 20], ["West", 30], ["West", 40]]})).unwrap();
    s.execute("data.subtotal", json!({"range": "A1:B4", "groupBy": "A", "function": "sum", "columns": ["B"], "header": false})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], json!("East"));
    assert_eq!(get(&mut s, "A3")["text"], json!("East Total"));
    assert_eq!(get(&mut s, "B3")["value"], json!(30.0), "East's subtotal counts both East rows");
    assert_eq!(get(&mut s, "A7")["text"], json!("Grand Total"));
    assert_eq!(get(&mut s, "B7")["value"], json!(100.0), "the grand total counts every data row");
}

#[test]
fn subtotal_of_the_grouping_field_keeps_its_captions() {
    // #4264: counting the grouping field wrote its formulas over the "A Count", "B Count" and
    // "Grand Count" captions. Excel inserts a caption column and shifts the list right instead.
    for columns in [json!(["A", "B"]), json!(["A"])] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Group", "Amount"], ["A", 10], ["A", 20], ["B", 30]]})).unwrap();
        s.execute("data.subtotal", json!({"range": "A1:B4", "groupBy": "A", "columns": columns, "function": "count"})).unwrap();
        let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
        assert_eq!(get(&mut s, "A4")["text"], json!("A Count"), "{columns}");
        assert_eq!(get(&mut s, "A6")["text"], json!("B Count"), "{columns}");
        assert_eq!(get(&mut s, "A7")["text"], json!("Grand Count"), "{columns}");
        assert_eq!(get(&mut s, "B1")["value"], json!("Group"), "{columns}");
        assert_eq!(get(&mut s, "B2")["value"], json!("A"), "{columns}");
        assert_eq!(get(&mut s, "C2")["value"], json!(10.0), "{columns}");
        assert_eq!(get(&mut s, "B4")["formula"], json!("=SUBTOTAL(3,B2:B3)"), "{columns}");
        assert_eq!(get(&mut s, "B4")["value"], json!(2.0), "{columns}");
        assert_eq!(get(&mut s, "B6")["value"], json!(1.0), "{columns}");
        assert_eq!(get(&mut s, "B7")["value"], json!(3.0), "{columns}");
        let amount = |s: &mut Session, a: &str| get(s, a)["value"].clone();
        if columns.as_array().is_some_and(|c| c.len() == 2) {
            assert_eq!(amount(&mut s, "C4"), json!(2.0));
            assert_eq!(amount(&mut s, "C6"), json!(1.0));
            assert_eq!(amount(&mut s, "C7"), json!(3.0));
        } else {
            assert_eq!(amount(&mut s, "C4"), json!(null), "Amount is not summarised");
        }
        // One undo takes the caption column back out with the subtotals.
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(get(&mut s, "A4")["value"], json!("B"), "{columns}");
        assert_eq!(get(&mut s, "B4")["value"], json!(30.0), "{columns}");
    }
}

#[test]
fn subtotal_rolls_back_caption_column_when_row_insert_is_refused() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Group", "Amount"], ["A", 10], ["A", 20], ["B", 30]]})).unwrap();
    s.execute("review.protectSheet", json!({"insertColumns": true, "insertRows": false})).unwrap();
    let undo_before = s.doc().unwrap().undo.len();
    let err = s.execute("data.subtotal", json!({"range": "A1:B4", "groupBy": "A", "columns": ["A", "B"], "function": "count"})).unwrap_err();
    assert!(!err.to_string().is_empty());
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], json!("Group"), "caption column must be rolled back");
    assert_eq!(get(&mut s, "B1")["value"], json!("Amount"));
    assert_eq!(s.doc().unwrap().undo.len(), undo_before, "failed subtotal must not add an undo step");
}

#[test]
fn subtotal_shifts_only_columns_at_or_after_range_start() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Code", "Group", "Amount"], [1, "A", 10], [2, "A", 20], [3, "B", 30]]})).unwrap();
    s.execute("data.subtotal", json!({"range": "B1:C4", "groupBy": "B", "columns": ["A", "B"], "function": "sum"})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "B4")["text"], json!("A Total"));
    assert_eq!(get(&mut s, "B6")["text"], json!("B Total"));
    assert_eq!(get(&mut s, "B7")["text"], json!("Grand Total"));
    assert_eq!(get(&mut s, "A4")["formula"], json!("=SUBTOTAL(9,A2:A3)"));
    assert_eq!(get(&mut s, "A4")["value"], json!(3.0));
    assert_eq!(get(&mut s, "A6")["value"], json!(3.0));
    assert_eq!(get(&mut s, "A7")["value"], json!(6.0));
    assert_eq!(get(&mut s, "C1")["value"], json!("Group"));
    assert_eq!(get(&mut s, "D1")["value"], json!("Amount"));
}

#[test]
fn subtotal_clamps_bold_endpoint_at_last_column_and_keeps_overflow_refusal() {
    for range in ["A1:XFD4", "1:4"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Group", "Amount"], ["A", 10], ["A", 20], ["B", 30]]})).unwrap();
        s.execute("data.subtotal", json!({"range": range, "groupBy": "A", "columns": ["A"], "function": "count"})).unwrap();
        let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
        assert_eq!(get(&mut s, "A4")["text"], json!("A Count"), "{range}");
        assert_eq!(get(&mut s, "A6")["text"], json!("B Count"), "{range}");
        assert_eq!(get(&mut s, "A7")["text"], json!("Grand Count"), "{range}");
        assert_eq!(get(&mut s, "B1")["value"], json!("Group"), "{range}");
        assert_eq!(get(&mut s, "C2")["value"], json!(10.0), "{range}");
        assert_eq!(get(&mut s, "B4")["formula"], json!("=SUBTOTAL(3,B2:B3)"), "{range}");
        assert_eq!(get(&mut s, "B4")["value"], json!(2.0), "{range}");
        assert_eq!(get(&mut s, "B6")["value"], json!(1.0), "{range}");
        assert_eq!(get(&mut s, "B7")["value"], json!(3.0), "{range}");
        let wb = &s.doc().unwrap().wb;
        let sh = wb.active().unwrap();
        for cell in ["A4", "B4", "A6", "B6"] {
            let at = CellRef::parse(cell).unwrap();
            assert!(wb.styles.get(sh.style_id(at)).font.bold, "{range}: {cell} should be bold");
        }
    }

    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Group", "Amount"], ["A", 10], ["A", 20], ["B", 30]]})).unwrap();
    s.execute("cell.set", json!({"cell": "XFD1", "input": "edge"})).unwrap();
    let undo_before = s.doc().unwrap().undo.len();
    let err = s.execute("data.subtotal", json!({"range": "A1:XFD4", "groupBy": "A", "columns": ["A"], "function": "count"})).unwrap_err();
    assert!(err.to_string().contains("shift nonblank cells off of the worksheet"), "{err}");
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], json!("Group"));
    assert_eq!(get(&mut s, "B1")["value"], json!("Amount"));
    assert_eq!(get(&mut s, "XFD1")["value"], json!("edge"));
    assert_eq!(s.doc().unwrap().undo.len(), undo_before);
}

#[test]
fn subtotal_puts_summary_rows_below_their_detail() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["East", 20], ["West", 30]]})).unwrap();
    s.execute("data.outlineSettings", json!({"summaryBelow": false})).unwrap();
    s.execute("data.subtotal", json!({"range": "A1:B4", "groupBy": "A", "columns": ["B"]})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap().clone();
    assert!(sh.summary_below, "the totals sit below their groups");
    // East's detail is rows 2–3 and its total row 4: showing level 2 keeps the total showing.
    s.execute("data.showLevels", json!({"rows": 2})).unwrap();
    let hidden = |s: &Session, row: u32| s.doc().unwrap().wb.active().unwrap().is_row_hidden(row);
    assert!(hidden(&s, 1) && hidden(&s, 2), "East's detail rows are hidden");
    assert!(!hidden(&s, 3), "East Total stays visible");
    // One undo takes the subtotals and the setting back.
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(!sh.summary_below);
    assert_eq!(sh.value(CellRef::new(3, 0)).display(), "West");
}

#[test]
fn subtotal_that_fails_part_way_changes_nothing() {
    // The grand total's row pushes the marker past the last row, after the group total went in.
    // The failed command must leave the sheet as it was and journal nothing.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["East", 20]]})).unwrap();
    s.execute("cell.set", json!({"cell": "Z1048575", "input": "marker"})).unwrap();
    let journal = s.journal.len();
    assert!(s.execute("data.subtotal", json!({"range": "A1:B3", "groupBy": "A", "columns": ["B"]})).is_err());
    let sh = s.doc().unwrap().wb.active().unwrap().clone();
    assert_eq!(sh.value(CellRef::new(3, 0)).display(), "", "no group total was left behind");
    assert_eq!(sh.value(CellRef::new(1048574, 25)).display(), "marker");
    assert_eq!(s.journal.len(), journal);
}

/// A list of three groups over two amount columns, unsorted by its second label.
fn subtotal_list() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    // Something far below the list, in a column of its own.
    s.execute("cell.set", json!({"cell": "K30", "input": "far"})).unwrap();
    let rows = json!([["Group", "Kind", "Amount", "Tax"], ["a", "x", 10, 1], ["a", "y", 20, 2], ["b", "y", 30, 3], ["c", "y", 40, 4]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s
}

fn run_subtotal(s: &mut Session, range: &str, group: &str, function: &str, columns: &[&str]) -> Json {
    s.execute("data.subtotal", json!({"range": range, "groupBy": group, "function": function, "columns": columns})).unwrap()
}

/// Each used row's outline level, whether it is hidden, and the text of its cells.
fn outlined_rows(s: &Session) -> Vec<(u8, bool, Vec<String>)> {
    let sh = s.doc().unwrap().wb.active().unwrap();
    let end = sh.used_range().unwrap().end;
    let texts = |row| (0..=end.col).map(|col| sh.input_text(CellRef::new(row, col))).collect();
    (0..=end.row).map(|row| (sh.rows.get(&row).map_or(0, |l| l.outline), sh.is_row_hidden(row), texts(row))).collect()
}

fn reopened(s: &mut Session) -> Session {
    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "list.xlsx", "base64": saved["base64"]})).unwrap();
    s
}

fn cell_value(s: &mut Session, cell: &str) -> Json {
    s.execute("cell.get", json!({"cell": cell})).unwrap()["value"].clone()
}

#[test]
fn subtotal_again_replaces_the_earlier_totals() {
    // #3790: the earlier totals were taken for records ("a Total Total", "Grand Total Total").
    // Whatever ran before, the list ends as if only the last Subtotal had run on the records.
    let runs = [("A", "sum", vec!["C"]), ("A", "count", vec!["C"]), ("A", "sum", vec!["C", "D"]), ("A", "max", vec!["D"]), ("B", "sum", vec!["C"])];
    for (last_group, last_function, last_columns) in &runs {
        let mut once = subtotal_list();
        let expected = run_subtotal(&mut once, "A1:D5", last_group, last_function, last_columns);
        for (group, function, columns) in &runs {
            // The whole list, the rows it had before its totals, the list without its grand total, and spare rows.
            for range in ["whole", "A1:D5", "A1:D8", "A1:D20", "A:D"] {
                for reopen in [false, true] {
                    let case =
                        format!("{group} {function} {columns:?}, then {last_group} {last_function} {last_columns:?} on {range}, reopened: {reopen}");
                    let mut s = subtotal_list();
                    let groups = run_subtotal(&mut s, "A1:D5", group, function, columns)["groups"].as_u64().unwrap();
                    let whole = format!("A1:D{}", 6 + groups);
                    run_subtotal(&mut s, &whole, group, function, columns);
                    if reopen {
                        s = reopened(&mut s);
                    }
                    let range = if range == "whole" { &whole } else { range };
                    let result = run_subtotal(&mut s, range, last_group, last_function, last_columns);
                    assert_eq!(result, expected, "{case}");
                    assert_eq!(outlined_rows(&s), outlined_rows(&once), "{case}");
                }
            }
        }
    }
}

#[test]
fn subtotal_again_is_one_undo_step() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
    let (once, depth) = (s.doc().unwrap().wb.clone(), s.doc().unwrap().undo.len());
    run_subtotal(&mut s, "A1:D9", "A", "count", &["D"]);
    let twice = s.doc().unwrap().wb.clone();
    assert_eq!(s.doc().unwrap().undo.len(), depth + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb, once);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb, twice);
}

#[test]
fn subtotal_again_reads_the_selection_and_a_sheet_prefix() {
    let mut once = subtotal_list();
    run_subtotal(&mut once, "A1:D5", "A", "sum", &["C"]);
    let mut s = subtotal_list();
    for _ in 0..3 {
        s.execute("selection.set", json!({"cell": "B2"})).unwrap();
        s.execute("data.subtotal", json!({"groupBy": "A", "columns": ["C"]})).unwrap();
        assert_eq!(outlined_rows(&s), outlined_rows(&once));
    }
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    run_subtotal(&mut s, "Sheet1!A1:D9", "A", "sum", &["C"]);
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    assert_eq!(outlined_rows(&s), outlined_rows(&once));
}

#[test]
fn subtotal_again_without_a_header_and_with_blank_rows() {
    let list = || {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["a", 1], [null, null], ["Net Total", 2], ["2024", 3]]})).unwrap();
        s.execute("data.subtotal", json!({"range": "A1:B4", "groupBy": "A", "columns": ["B"], "header": false})).unwrap();
        s
    };
    let once = list();
    for range in ["A1:B9", "A1:B4"] {
        let mut s = list();
        s.execute("data.subtotal", json!({"range": range, "groupBy": "A", "columns": ["B"], "header": false})).unwrap();
        assert_eq!(outlined_rows(&s), outlined_rows(&once), "{range}");
    }
}

#[test]
fn subtotal_again_of_the_grouping_field_keeps_one_caption_column() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "count", &["A", "C"]);
    let once = outlined_rows(&s);
    for _ in 0..2 {
        run_subtotal(&mut s, "A1:E9", "B", "count", &["B", "D"]);
        assert_eq!(outlined_rows(&s), once);
    }
    // A caption column left out of the range is beside the list.
    let without = json!({"range": "B1:E9", "groupBy": "B", "columns": ["B"]});
    assert!(s.execute("data.subtotal", without).unwrap_err().to_string().contains("the entry in A4"));
}

#[test]
fn subtotal_again_shows_collapsed_groups_but_not_filtered_rows() {
    let mut once = subtotal_list();
    run_subtotal(&mut once, "A1:D5", "A", "sum", &["C"]);
    for (level, summary_below) in [(1, true), (2, true), (1, false), (2, false)] {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        s.execute("data.showLevels", json!({"rows": level})).unwrap();
        s.execute("data.outlineSettings", json!({"summaryBelow": summary_below})).unwrap();
        run_subtotal(&mut s, "A1:D9", "A", "sum", &["C"]);
        assert_eq!(outlined_rows(&s), outlined_rows(&once), "level {level}, summary below: {summary_below}");
        assert!(s.doc().unwrap().wb.active().unwrap().rows.values().all(|line| !line.collapsed));
    }

    let filtered = || {
        let mut s = subtotal_list();
        s.execute("data.filter", json!({"range": "A1:D5"})).unwrap();
        s.execute("data.filterBy", json!({"column": "B", "values": ["x"]})).unwrap();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        s
    };
    let once = filtered();
    for collapse in [false, true] {
        let mut s = filtered();
        if collapse {
            s.execute("data.showLevels", json!({"rows": 1})).unwrap();
        }
        run_subtotal(&mut s, "A1:D9", "A", "sum", &["C"]);
        assert_eq!(outlined_rows(&s), outlined_rows(&once), "collapsed: {collapse}");
        assert_eq!(cell_value(&mut s, "C9"), json!(10.0), "the grand total counts the shown record");
    }
}

#[test]
fn subtotal_again_keeps_the_outline_the_user_made() {
    let grouped = |times: usize| {
        let mut s = subtotal_list();
        s.execute("data.group", json!({"rows": "2:3"})).unwrap();
        for range in ["A1:D5", "A1:D9"].iter().take(times) {
            run_subtotal(&mut s, range, "A", "sum", &["C"]);
        }
        outlined_rows(&s)
    };
    assert_eq!(grouped(2), grouped(1));
}

#[test]
fn subtotal_again_after_records_were_added_and_deleted() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
    // A record between the last "a" and its total, and "b" (row 6 after that) gone.
    s.execute("home.insertRows", json!({"rows": "4:4"})).unwrap();
    s.execute("range.setValues", json!({"range": "A4", "values": [["a", "z", 5, 0]]})).unwrap();
    s.execute("home.deleteRows", json!({"rows": "6:6"})).unwrap();
    let r = run_subtotal(&mut s, "A1:D9", "A", "sum", &["C"]);
    assert_eq!(r["groups"], json!(2));
    let labels: Vec<Json> = (1..=9).map(|row| cell_value(&mut s, &format!("A{row}"))).collect();
    assert_eq!(json!(labels), json!(["Group", "a", "a", "a", "a Total", "c", "c Total", "Grand Total", null]));
    assert_eq!(cell_value(&mut s, "C5"), json!(35.0));
    assert_eq!(cell_value(&mut s, "C8"), json!(75.0));
}

#[test]
fn subtotal_again_without_an_outline() {
    // As other programs may write it: no outline, a cleared caption, a grand total that ends at the last record.
    let records = json!([["Group", "Amount"], ["a", 10], ["b", 20]]);
    let plain = json!([
        ["Group", "Amount"],
        ["a", 10],
        ["a Total", "=SUBTOTAL(9,B2:B2)"],
        ["b", 20],
        [null, "=SUBTOTAL(9,B4)"],
        ["Grand Total", "=SUBTOTAL(9,B2:B4)"]
    ]);
    let subtotalled = |rows: &Json| {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
        run_subtotal(&mut s, &format!("A1:B{}", rows.as_array().unwrap().len()), "A", "sum", &["B"]);
        outlined_rows(&s)
    };
    assert_eq!(subtotalled(&plain), subtotalled(&records));
}

#[test]
fn subtotal_keeps_the_users_own_rows() {
    // Each last row is a record: it isn't made like a total of the rows above it.
    for (row, why) in [
        (json!(["Grand Total", 5, 7]), "only its label looks like a total"),
        (json!(["b", "=SUBTOTAL(9,C2:C4)", null]), "it adds up another column"),
        (json!(["b", "=SUBTOTAL(9,B2:B3)", null]), "the rows it adds up aren't right above it"),
        (json!(["b", "=SUBTOTAL(9,Sheet2!B2:B4)", null]), "it adds up another sheet"),
        (json!(["b", "=SUBTOTAL(9,B2:B4)*2", null]), "it is more than a SUBTOTAL"),
        (json!(["b", "=SUM(B2:B4)", null]), "it is a plain sum"),
    ] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Group", "Amount", "Rest"], ["a", 1, 1], ["a", 2, 2], ["a", 3, 3], row]}))
            .unwrap();
        let label = cell_value(&mut s, "A5");
        assert_eq!(run_subtotal(&mut s, "A1:C5", "A", "sum", &["B"])["groups"], json!(2), "{why}");
        assert_eq!(cell_value(&mut s, "A6"), label, "{why}");
        // The second run keeps the row too, or refuses when the row adds up others.
        match s.execute("data.subtotal", json!({"range": "A1:C8", "groupBy": "A", "columns": ["B"]})) {
            Ok(_) => assert_eq!(cell_value(&mut s, "A6"), label, "{why}"),
            Err(e) => assert!(e.to_string().contains("row 6 holds a total"), "{why}: {e}"),
        }
    }
}

#[test]
fn subtotal_leaves_a_users_total_below_the_range() {
    let mut s = subtotal_list();
    s.execute("range.setValues", json!({"range": "A6", "values": [["Year Total", null, "=SUBTOTAL(9,C2:C5)"]]})).unwrap();
    s.execute("data.group", json!({"rows": "2:5"})).unwrap();
    // The first run, the whole list again, and the rows the list had at first.
    for range in ["A1:D5", "A1:D9", "A1:D5"] {
        run_subtotal(&mut s, range, "A", "sum", &["C"]);
        assert_eq!(cell_value(&mut s, "A9"), json!("Grand Total"), "{range}");
        assert_eq!(cell_value(&mut s, "A10"), json!("Year Total"), "{range}");
        assert_eq!(cell_value(&mut s, "C10"), json!(100.0), "{range}");
    }
}

#[test]
fn subtotal_again_keeps_what_refers_to_the_grand_total() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
    s.execute("range.setValues", json!({"range": "K1", "values": [["=C9", "=total", "=VLOOKUP(\"Grand Total\",A1:C9,3,FALSE)"]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "total", "refersTo": "=Sheet1!$C$9"})).unwrap();
    s.execute("pageLayout.printArea", json!({"range": "A1:D9"})).unwrap();
    s.execute("review.newNote", json!({"cell": "C9", "text": "checked"})).unwrap();
    s.execute("cell.set", json!({"cell": "H9", "input": "beside"})).unwrap();
    // Grouped by the second column there are two groups, so the grand total is in row 8.
    for (range, group, grand) in [("A1:D9", "A", 9), ("A1:D5", "B", 8), ("A1:D20", "A", 9)] {
        run_subtotal(&mut s, range, group, "sum", &["C"]);
        // By the second column the caption isn't in the column that M1 searches.
        for cell in ["K1", "L1", "M1"].iter().take(if group == "A" { 3 } else { 2 }) {
            assert_eq!(cell_value(&mut s, cell), json!(100.0), "{cell} after {range} by {group}");
        }
        assert_eq!(cell_value(&mut s, &format!("H{grand}")), json!("beside"));
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.print.print_area.unwrap().end.row + 1, grand);
        assert!(sh.comments.contains_key(&CellRef::new(grand - 1, 2)));
    }
}

#[test]
fn subtotal_again_keeps_formulas_that_read_the_records() {
    let mut s = subtotal_list();
    s.execute("cell.set", json!({"cell": "H1", "input": "=SUM(C2:C5)&\" \"&C5"})).unwrap();
    for range in ["A1:D5", "A1:D9"] {
        run_subtotal(&mut s, range, "A", "sum", &["D"]);
        assert_eq!(cell_value(&mut s, "H1"), json!("100 40"), "{range}");
    }
}

#[test]
fn subtotal_again_that_is_refused_changes_nothing() {
    type Setup = fn(&mut Session);
    let cases: [(&str, Setup, &str); 5] = [
        ("a note beside a total", |s| drop(s.execute("cell.set", json!({"cell": "H4", "input": "note"})).unwrap()), "H4"),
        ("a formula beside a total", |s| drop(s.execute("cell.set", json!({"cell": "H4", "input": "=C4"})).unwrap()), "H4"),
        ("rows can't be deleted", |s| drop(s.execute("review.protectSheet", json!({"insertRows": true, "formatRows": true})).unwrap()), "protected"),
        (
            "rows can't be grouped",
            |s| {
                s.execute("home.lockCell", json!({"range": "1:20", "on": false})).unwrap();
                s.execute("review.protectSheet", json!({"insertRows": true, "deleteRows": true, "formatCells": true})).unwrap();
            },
            "Formatting rows",
        ),
        (
            "no records are left",
            |s| {
                s.execute("home.deleteRows", json!({"rows": "2:3,5:5,7:7"})).unwrap();
            },
            "no rows of data",
        ),
    ];
    for (case, setup, message) in cases {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        s.execute("data.showLevels", json!({"rows": 2})).unwrap();
        setup(&mut s);
        let range = format!("A1:D{}", outlined_rows(&s).len().min(9));
        assert_refused(&mut s, &range, message, case);
    }
}

#[test]
fn subtotal_again_never_deletes_what_the_user_added() {
    let set = |cell: &str, input: &str| ("cell.set", json!({"cell": cell, "input": input}));
    let shape = json!({"kind": "rect", "at": "H4", "width": 60, "height": 10});
    // Rows 4, 6 and 8 hold the totals of the groups.
    let cases = [
        ("a caption cleared, a text beside the list", vec![set("A4", ""), set("H4", "check with Bob")], "the entry in H4"),
        ("a caption cleared, a text in the list", vec![set("A4", ""), set("B4", "check with Bob")], "the entry in B4"),
        ("a caption typed over", vec![set("A4", "a, all of it")], "the entry in A4"),
        ("a caption that is a formula", vec![set("A4", "=A3&\" Total\"")], "the entry in A4"),
        ("a formula on a total row", vec![set("D4", "=C4*1.2")], "the entry in D4"),
        ("another function on a total row", vec![set("D4", "=SUBTOTAL(1,D2:D3)")], "the entry in D4"),
        ("a number on a total row", vec![set("D6", "7")], "the entry in D6"),
        ("a formula on the grand total's row", vec![set("D9", "=C9*1.2")], "the entry in D9"),
        ("a note on a total", vec![("review.newNote", json!({"cell": "C4", "text": "n"}))], "the comment in C4"),
        ("a comment beside the list", vec![("review.newComment", json!({"cell": "H8", "text": "n"}))], "the comment in H8"),
        ("a sparkline", vec![("insert.sparkline", json!({"range": "C2:C3", "location": "B4"}))], "the sparkline in B4"),
        ("a link", vec![("insert.link", json!({"cell": "H4", "target": "https://e.example"})), set("H4", "")], "the link in H4"),
        ("a validation", vec![("data.validation", json!({"range": "H4", "type": "list", "formula1": "a,b"}))], "the data validation in H4"),
        (
            "a rule on every total",
            vec![("data.validation", json!({"range": "D4,D6,D8,D9", "type": "list", "formula1": "a,b"}))],
            "the data validation in D4",
        ),
        ("merged cells", vec![("home.mergeCells", json!({"range": "G4:H4"}))], "the merged cells in G4"),
        ("a shape", vec![("insert.shape", shape)], "part of the object in H4"),
        (
            "a table's only row",
            vec![
                ("range.setValues", json!({"range": "H3", "values": [["h", "i"]]})),
                ("insert.table", json!({"range": "H3:I4"})),
                ("selection.set", json!({"cell": "H4"})),
                ("table.totalRow", json!({})),
            ],
            "the table row in H4",
        ),
        ("a second list below", vec![set("A12", "Group"), set("C13", "5")], "row 10 is blank"),
    ];
    for (case, steps, message) in cases {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        for (command, params) in steps {
            s.execute(command, params).unwrap();
        }
        let range = if message.starts_with("row") { "A:D" } else { "A1:D9" };
        assert_refused(&mut s, range, message, case);
    }
}

#[test]
fn subtotal_again_refuses_to_shrink_an_object_whether_groups_are_collapsed_or_not() {
    // The shape ends in row 4, a total. With the records hidden it reaches further down.
    let shape = json!({"kind": "rect", "at": "H2", "width": 60, "height": 45});
    for level in [3, 2, 1] {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        s.execute("insert.shape", shape.clone()).unwrap();
        s.execute("data.showLevels", json!({"rows": level})).unwrap();
        assert_refused(&mut s, "A1:D9", "part of the object in H2", &format!("level {level}"));
    }
}

#[test]
fn subtotal_keeps_total_rows_the_user_typed() {
    // Without a grand total nothing was subtotalled yet, grouped or not: these rows are records.
    let blocks = json!([["Item", "Amount"], ["Rent", 10], ["Food", 20], ["Home Total", "=SUBTOTAL(9,B2:B3)"], ["Car", 5]]);
    for grouped in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": blocks})).unwrap();
        if grouped {
            s.execute("data.group", json!({"rows": "2:3"})).unwrap();
        }
        run_subtotal(&mut s, "A1:B5", "A", "sum", &["B"]);
        assert_eq!(cell_value(&mut s, "A6"), json!("Home Total"), "grouped: {grouped}");
    }
}

#[test]
fn subtotal_refuses_totals_labelled_in_another_language() {
    let labels = [["a Ergebnis", "b Ergebnis", "c Ergebnis", "Gesamtergebnis"], ["Total a", "Total b", "Total c", "Total général"]];
    for [a, b, c, grand] in labels {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        for (cell, label) in [("A4", a), ("A6", b), ("A8", c), ("A9", grand)] {
            s.execute("cell.set", json!({"cell": cell, "input": label})).unwrap();
        }
        let mut s = reopened(&mut s);
        for range in ["A1:D9", "A1:D5", "A:D"] {
            assert_refused(&mut s, range, "row 4 holds an earlier subtotal under a label", grand);
        }
        // Without the total rows it is a plain list again.
        s.execute("home.deleteRows", json!({"rows": "4:4,6:6,8:9"})).unwrap();
        assert_eq!(run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"])["groups"], json!(3), "{grand}");
    }
}

#[test]
fn subtotal_ignores_a_grand_total_typed_below_the_range() {
    for row in [6, 8] {
        let mut s = subtotal_list();
        s.execute("range.setValues", json!({"range": format!("A{row}"), "values": [["Grand Total", null, "=SUBTOTAL(9,C2:C5)"]]})).unwrap();
        assert_eq!(run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"])["groups"], json!(3));
        assert_eq!(cell_value(&mut s, &format!("A{}", row + 4)), json!("Grand Total"));
    }
}

#[test]
fn subtotal_refuses_sections_the_user_totalled_by_hand() {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([
        ["Item", "Kind", "Amount"],
        ["Rent", "x", 10],
        ["Food", "x", 20],
        ["Home Total", null, "=SUBTOTAL(9,C2:C3)"],
        ["Car", "y", 5],
        ["Travel Total", null, "=SUBTOTAL(9,C5:C5)"],
        ["Grand Total", null, "=SUBTOTAL(9,C2:C6)"]
    ]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    assert_refused(&mut s, "A1:C7", "row 4 holds a total", "a budget");
}

#[test]
fn subtotal_again_shows_rows_collapsed_after_a_record_was_added() {
    for level in [1, 2] {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        s.execute("home.insertRows", json!({"rows": "4:4"})).unwrap();
        s.execute("range.setValues", json!({"range": "A4", "values": [["a", "z", 5, 0]]})).unwrap();
        s.execute("data.showLevels", json!({"rows": level})).unwrap();
        run_subtotal(&mut s, "A1:D10", "A", "sum", &["C"]);
        assert!(outlined_rows(&s).iter().all(|(_, hidden, _)| !hidden), "level {level}");
        assert!(s.doc().unwrap().wb.active().unwrap().rows.values().all(|line| !line.collapsed), "level {level}");
    }
}

#[test]
fn subtotal_again_refuses_a_list_it_did_not_leave_so() {
    let typed_at = |row: u32, label: &str, formula: &str| {
        let (label, formula) = (label.to_string(), formula.to_string());
        move |s: &mut Session| {
            s.execute("home.insertRows", json!({"rows": format!("{row}:{row}")})).unwrap();
            s.execute("range.setValues", json!({"range": format!("A{row}"), "values": [[label, null, formula]]})).unwrap();
        }
    };
    let sorted = |column: &'static str, order: &'static str| {
        move |s: &mut Session| {
            let keys = json!([{"column": column, "order": order}]);
            s.execute("data.sort", json!({"range": "A1:D9", "keys": keys, "header": true})).unwrap();
        }
    };
    type Change = Box<dyn Fn(&mut Session)>;
    let cases: Vec<(&str, Change, &str, &str)> = vec![
        ("a total typed above a group's", Box::new(typed_at(4, "Budget Total", "=SUBTOTAL(9,C2:C3)")), "A1:D10", "row 5 holds a total"),
        ("a total typed below a group's", Box::new(typed_at(5, "Budget Total", "=SUBTOTAL(9,C2:C3)")), "A1:D10", "row 5 holds a total"),
        ("a total typed above the grand total", Box::new(typed_at(9, "Budget Total", "=SUBTOTAL(9,C2:C8)")), "A1:D10", "row 9 holds a total"),
        ("a total typed below the grand total", Box::new(typed_at(10, "Budget Total", "=SUBTOTAL(9,C2:C8)")), "A1:D10", "row 10 is below"),
        ("a record below the grand total", Box::new(typed_at(10, "d", "5")), "A1:D10", "row 10 is below"),
        (
            "the grand total deleted",
            Box::new(|s| drop(s.execute("home.deleteRows", json!({"rows": "9:9"})).unwrap())),
            "A1:D8",
            "row 4 holds an earlier",
        ),
        ("the list and its totals sorted", Box::new(sorted("C", "desc")), "A1:D9", "row"),
        ("the totals sorted below the records", Box::new(sorted("B", "asc")), "A1:D9", "row"),
    ];
    for (case, change, range, message) in cases {
        let mut s = subtotal_list();
        run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
        change(&mut s);
        assert_refused(&mut s, range, message, case);
    }
}

#[test]
fn subtotal_again_refuses_totals_beside_the_range() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "sum", &["D"]);
    assert_refused(&mut s, "A1:C9", "the entry in D4", "the total column left out");
}

#[test]
fn subtotal_again_after_a_group_was_renamed() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D5", "A", "sum", &["C"]);
    s.execute("home.insertRows", json!({"rows": "4:4"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2", "values": [["Alpha"], ["Alpha"], ["Alpha"]]})).unwrap();
    run_subtotal(&mut s, "A1:D10", "A", "sum", &["C"]);
    let labels: Vec<Json> = (2..=10).map(|row| cell_value(&mut s, &format!("A{row}"))).collect();
    assert_eq!(json!(labels), json!(["Alpha", "Alpha", "Alpha", "Alpha Total", "b", "b Total", "c", "c Total", "Grand Total"]));
}

#[test]
fn subtotal_again_of_one_group_needs_its_totals_in_the_range() {
    let mut s = subtotal_list();
    run_subtotal(&mut s, "A1:D3", "A", "sum", &["C"]);
    let once = outlined_rows(&s);
    assert_refused(&mut s, "A1:D3", "the rows below the range", "only the records");
    for range in ["A1:D4", "A1:D5"] {
        run_subtotal(&mut s, range, "A", "sum", &["C"]);
        assert_eq!(outlined_rows(&s), once, "{range}");
    }
}

#[test]
fn subtotal_refuses_a_range_that_reaches_a_subtotalled_list_below() {
    let mut s = subtotal_list();
    s.execute("range.setValues", json!({"range": "A8", "values": [["Team", "Kind", "Cost"], ["p", "x", 1], ["q", "x", 2]]})).unwrap();
    run_subtotal(&mut s, "A8:D10", "A", "sum", &["C"]);
    for range in ["A:D", "A1:D13"] {
        assert_refused(&mut s, range, "row 6 is blank", range);
    }
}

fn add_subtotal(s: &mut Session, range: &str, group: &str, function: &str, columns: &[&str]) {
    let params = json!({"range": range, "groupBy": group, "function": function, "columns": columns, "replace": false});
    s.execute("data.subtotal", params).unwrap();
}

/// Regions, then items: the last region has one item, which the next list row repeats.
fn two_level_list() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Region", "Item", "Cost"], ["East", "Food", 10], ["East", "Food", 20], ["East", "Fuel", 6], ["West", "Fuel", 8]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s
}

/// Each row's outline level, and its label and cost as shown.
fn levels_and_costs(s: &mut Session) -> Vec<String> {
    let rows = outlined_rows(s);
    let texts = |s: &mut Session, row: usize| ["A", "B", "C"].map(|col| cell_value(s, &format!("{col}{}", row + 1)));
    let shown = |v: &Json| v.as_str().map_or_else(|| if v.is_null() { "-".into() } else { v.to_string() }, str::to_string);
    rows.iter()
        .enumerate()
        .skip(1)
        .map(|(row, (level, ..))| format!("{level} {}", texts(s, row).iter().map(shown).collect::<Vec<_>>().join(" ")))
        .collect()
}

#[test]
fn subtotal_can_keep_the_earlier_totals_of_the_same_groups() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Item", "Cost"], ["Food", 10], ["Food", 5], ["Travel", 7]]})).unwrap();
    run_subtotal(&mut s, "A1:B4", "A", "sum", &["B"]);
    let depth = s.doc().unwrap().undo.len();
    add_subtotal(&mut s, "A1:B7", "A", "count", &["B"]);
    assert_eq!(s.doc().unwrap().undo.len(), depth + 1);
    let expected = [
        "2 Food 10.0 -",
        "2 Food 5.0 -",
        "1 Food Count 2.0 -",
        "1 Food Total 15.0 -",
        "2 Travel 7.0 -",
        "1 Travel Count 1.0 -",
        "1 Travel Total 7.0 -",
        "0 Grand Count 3.0 -",
        "0 Grand Total 22.0 -",
    ];
    assert_eq!(levels_and_costs(&mut s), expected);
}

#[test]
fn subtotal_can_add_a_level_inside_the_earlier_groups() {
    let mut s = two_level_list();
    run_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
    add_subtotal(&mut s, "A1:C8", "B", "average", &["C"]);
    // The outer groups keep room for another total of their own.
    add_subtotal(&mut s, "A1:C12", "A", "count", &["C"]);
    let expected = [
        "3 East Food 10.0",
        "3 East Food 20.0",
        "2 - Food Average 15.0",
        "3 East Fuel 6.0",
        "2 - Fuel Average 6.0",
        "1 East Count - 3.0",
        "1 East Total - 36.0",
        "3 West Fuel 8.0",
        "2 - Fuel Average 8.0",
        "1 West Count - 1.0",
        "1 West Total - 8.0",
        "0 Grand Count - 4.0",
        "0 - Grand Average 11.0",
        "0 Grand Total - 44.0",
    ];
    assert_eq!(levels_and_costs(&mut s), expected);
}

#[test]
fn subtotal_can_start_with_replace_off() {
    let (mut kept, mut plain) = (two_level_list(), two_level_list());
    add_subtotal(&mut kept, "A1:C5", "A", "sum", &["C"]);
    run_subtotal(&mut plain, "A1:C5", "A", "sum", &["C"]);
    assert_eq!(outlined_rows(&kept), outlined_rows(&plain));
}

fn used_range(s: &Session) -> String {
    s.doc().unwrap().wb.active().unwrap().used_range().unwrap().a1()
}

#[test]
fn subtotal_kept_totals_are_all_replaced_by_the_next_plain_run() {
    let runs = [("A", "sum"), ("A", "count"), ("B", "average"), ("B", "sum")];
    let mut once = two_level_list();
    run_subtotal(&mut once, "A1:C5", "A", "min", &["C"]);
    let plan = |code: usize| [code % 4, code / 4 % 4, code / 16 % 4].map(|run| runs[run]);
    for (code, reopen) in (0..64).flat_map(|code| [(code, false), (code, true)]) {
        let mut s = two_level_list();
        for (nth, (group, function)) in plan(code).into_iter().enumerate() {
            let range = used_range(&s);
            add_subtotal(&mut s, &range, group, function, &["C"]);
            // No total counts another, whatever is kept.
            let grand = levels_and_costs(&mut s).iter().filter(|row| row.contains("Grand Total")).all(|row| row.ends_with(" 44.0"));
            assert!(grand, "{:?}, run {nth}", plan(code));
        }
        if reopen {
            s = reopened(&mut s);
        }
        let range = used_range(&s);
        run_subtotal(&mut s, &range, "A", "min", &["C"]);
        assert_eq!(outlined_rows(&s), outlined_rows(&once), "{:?}, reopened: {reopen}", plan(code));
    }
}

fn insert_record(s: &mut Session, row: u32, region: &str, cost: f64) {
    s.execute("home.insertRows", json!({"rows": format!("{row}:{row}")})).unwrap();
    s.execute("range.setValues", json!({"range": format!("A{row}"), "values": [[region, "Tea", cost]]})).unwrap();
}

#[test]
fn subtotal_keeps_totals_around_records_added_inside_a_group() {
    for (group, function, deepest) in [("A", "count", 2), ("B", "sum", 3)] {
        let mut s = two_level_list();
        run_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
        insert_record(&mut s, 3, "East", 1.0);
        add_subtotal(&mut s, "A1:C20", group, function, &["C"]);
        let mut added_first = two_level_list();
        insert_record(&mut added_first, 3, "East", 1.0);
        run_subtotal(&mut added_first, "A1:C6", "A", "sum", &["C"]);
        add_subtotal(&mut added_first, "A1:C20", group, function, &["C"]);
        assert_eq!(outlined_rows(&s), outlined_rows(&added_first), "{function} by {group}");
        assert!(outlined_rows(&s).iter().skip(1).all(|(level, _, cells)| (*level == deepest) != cells[2].starts_with('=')));
    }
}

#[test]
fn subtotal_refuses_to_keep_totals_that_leave_out_a_record() {
    // On top of a group, at its end, and a group of its own.
    for (row, label, message) in [
        (2, "East", "the total in row 6 leaves out row 2"),
        (5, "East", "the total in row 6 leaves out row 5"),
        (6, "West", "the total in row 8 leaves out row 6"),
        (7, "West", "the total in row 8 leaves out row 7"),
        (6, "North", "the total in row 8 leaves out row 6"),
        (8, "North", "the total in row 9 leaves out row 8"),
    ] {
        for (group, function) in [("A", "count"), ("B", "sum")] {
            let case = format!("{label} in row {row}, then {function} by {group}");
            let mut s = two_level_list();
            run_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
            insert_record(&mut s, row, label, 1.0);
            let (before, undo) = (s.doc().unwrap().wb.clone(), s.doc().unwrap().undo.len());
            let params = json!({"range": "A1:C20", "groupBy": group, "function": function, "columns": ["C"], "replace": false});
            let err = s.execute("data.subtotal", params.clone()).unwrap_err().to_string();
            assert!(err.contains(message), "{case}: {err}");
            assert_eq!((&s.doc().unwrap().wb, s.doc().unwrap().undo.len()), (&before, undo), "{case}");
            // As the message says, a plain run puts it right.
            run_subtotal(&mut s, "A1:C20", "A", "sum", &["C"]);
            s.execute("data.subtotal", params).unwrap();
            let grand = levels_and_costs(&mut s).into_iter().rfind(|row| row.contains("Grand Total")).unwrap();
            assert!(grand.ends_with(" 45.0"), "{case}: {grand}");
        }
    }
}

#[test]
fn subtotal_checks_every_column_of_a_kept_total() {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Region", "Quantity", "Cost"], ["East", 1, 10], ["East", 2, 20], ["West", 3, 5]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    run_subtotal(&mut s, "A1:C4", "A", "sum", &["B", "C"]);
    // A formula of the user's own beside the list is no total of it.
    s.execute("cell.set", json!({"cell": "H4", "input": "=SUBTOTAL(9,H3:H3)"})).unwrap();
    let params = json!({"range": "A1:C7", "groupBy": "A", "function": "count", "columns": ["C"], "replace": false});
    s.execute("data.subtotal", params.clone()).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "C4", "input": "=SUBTOTAL(1,C3:C3)"})).unwrap();
    let err = s.execute("data.subtotal", params).unwrap_err().to_string();
    assert!(err.contains("the total in row 4 leaves out row 2"), "{err}");
}

#[test]
fn subtotal_joins_the_total_of_a_group_named_grand() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Item", "Cost"], ["Grand", 10], ["Grand", 5]]})).unwrap();
    run_subtotal(&mut s, "A1:B3", "A", "sum", &["B"]);
    add_subtotal(&mut s, "A1:B5", "A", "count", &["B"]);
    let expected = ["2 Grand 10.0 -", "2 Grand 5.0 -", "1 Grand Count 2.0 -", "1 Grand Total 15.0 -", "0 Grand Count 2.0 -", "0 Grand Total 15.0 -"];
    assert_eq!(levels_and_costs(&mut s), expected);
}

#[test]
fn subtotal_tells_a_group_from_an_outer_one_of_the_same_name() {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Region", "Item", "Cost"], ["Other", "Food", 3], ["Other", "Other", 4], ["Grand", "Food", 5]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    for (range, group, function) in [("A1:C4", "A", "sum"), ("A1:C7", "B", "sum"), ("A1:C20", "A", "count")] {
        add_subtotal(&mut s, range, group, function, &["C"]);
    }
    let expected = [
        "3 Other Food 3.0",
        "2 - Food Total 3.0",
        "3 Other Other 4.0",
        "2 - Other Total 4.0",
        "1 Other Count - 2.0",
        "1 Other Total - 7.0",
        "3 Grand Food 5.0",
        "2 - Food Total 5.0",
        "1 Grand Count - 1.0",
        "1 Grand Total - 5.0",
        "0 Grand Count - 3.0",
        "0 - Grand Total 12.0",
        "0 Grand Total - 12.0",
    ];
    assert_eq!(levels_and_costs(&mut s)[..expected.len()], expected);
}

#[test]
fn subtotal_refuses_a_count_that_would_include_labels() {
    let refused = |s: &mut Session, group: &str, function: &str, column: &str| {
        let before = s.doc().unwrap().wb.clone();
        let params = json!({"range": "A1:C20", "groupBy": group, "function": function, "columns": [column], "replace": false});
        let err = s.execute("data.subtotal", params).unwrap_err().to_string();
        assert!(err.contains("would include the labels"), "{err}");
        assert_eq!(s.doc().unwrap().wb, before);
    };
    let mut s = two_level_list();
    run_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
    refused(&mut s, "A", "count", "A"); // the region captions
    add_subtotal(&mut s, "A1:C20", "A", "count", &["B"]);
    refused(&mut s, "B", "sum", "C"); // new captions in the counted column
    for row in 1..=s.doc().unwrap().wb.active().unwrap().used_range().unwrap().end.row {
        let formula = s.doc().unwrap().wb.active().unwrap().input_text(CellRef::new(row, 1));
        if formula.contains("(3,") {
            s.execute("cell.set", json!({"cell": CellRef::new(row, 1).a1(), "input": formula.replace("(3,", "(103,")})).unwrap();
        }
    }
    refused(&mut s, "B", "sum", "C"); // a count of the visible rows takes in captions too
}

#[test]
fn subtotal_stops_before_the_outline_runs_out_of_levels() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a", "b", "c", "d", "e", "f", "g", 1]]})).unwrap();
    let mut add = |col: &str| {
        let range = used_range(&s);
        let params = json!({"range": range, "groupBy": col, "columns": ["H"], "header": false, "replace": false});
        s.execute("data.subtotal", params).map_err(|e| e.to_string())
    };
    for col in ["A", "B", "C", "D", "E", "F"] {
        add(col).unwrap();
    }
    assert!(add("G").unwrap_err().contains("no level left"));
    s.execute("data.subtotal", json!({"range": "A1:H20", "groupBy": "A", "columns": ["H"], "header": false})).unwrap();
    assert_eq!(outlined_rows(&s).iter().map(|(level, ..)| *level).collect::<Vec<_>>(), [2, 1, 0]);
}

#[test]
fn subtotal_kept_totals_use_one_caption_column() {
    let mut s = two_level_list();
    run_subtotal(&mut s, "A1:C5", "A", "count", &["A"]);
    add_subtotal(&mut s, "A1:D8", "B", "count", &["B", "D"]);
    let captions: Vec<Json> = (1..=9).map(|row| cell_value(&mut s, &format!("A{row}"))).collect();
    assert_eq!(json!(captions), json!([null, null, null, null, "East Count", "East Count", null, "West Count", "West Count"]));
    assert_eq!(cell_value(&mut s, "D5"), json!(3.0));
}

#[test]
fn subtotal_kept_totals_show_again_when_collapsed() {
    let mut s = two_level_list();
    add_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
    s.execute("data.showLevels", json!({"rows": 1})).unwrap();
    add_subtotal(&mut s, "A1:C8", "A", "count", &["C"]);
    assert!(outlined_rows(&s).iter().all(|(_, hidden, _)| !hidden));
    assert!(s.doc().unwrap().wb.active().unwrap().rows.values().all(|line| !line.collapsed));
}

#[test]
fn subtotal_keeping_totals_refuses_a_list_it_did_not_leave_so() {
    let mut s = two_level_list();
    run_subtotal(&mut s, "A1:C5", "A", "sum", &["C"]);
    s.execute("home.deleteRows", json!({"rows": "8:8"})).unwrap();
    let before = s.doc().unwrap().wb.clone();
    let params = json!({"range": "A1:C7", "groupBy": "A", "columns": ["C"], "replace": false});
    let err = s.execute("data.subtotal", params).unwrap_err().to_string();
    assert!(err.contains("row 5 holds an earlier subtotal"), "{err}");
    assert_eq!(s.doc().unwrap().wb, before);
}

fn assert_refused(s: &mut Session, range: &str, message: &str, case: &str) {
    let (wb, undo, journal) = (s.doc().unwrap().wb.clone(), s.doc().unwrap().undo.len(), s.journal.len());
    let err = s.execute("data.subtotal", json!({"range": range, "groupBy": "A", "columns": ["C"]})).unwrap_err().to_string();
    assert!(err.contains(message), "{case}: {err}");
    assert_eq!(s.doc().unwrap().wb, wb, "{case}");
    assert_eq!((s.doc().unwrap().undo.len(), s.journal.len()), (undo, journal), "{case}");
}

#[test]
fn filter_list_orders_arabic_like_sort() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["H"], ["بج"], ["بُت"], ["\u{200F}بب"]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:A4"})).unwrap();
    let doc = s.doc().unwrap();
    let list: Vec<String> = filter_values(&doc.wb, 0, 0).into_iter().map(|(t, _)| t).collect();
    assert_eq!(list, ["\u{200F}بب", "بُت", "بج"]);
}

#[test]
fn filter_by_huge_numeric_column_is_rejected_not_overflowed() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "B1", "values": [["Name", "Qty"], ["a", 1], ["b", 2]]})).unwrap();
    s.execute("data.filter", json!({"range": "B1:C3"})).unwrap();
    for col in [json!(2), json!(u64::from(u32::MAX)), json!(u64::MAX)] {
        let err = s.execute("data.filterBy", json!({"column": col, "values": ["a"]})).unwrap_err();
        assert!(err.to_string().contains("column outside the filter range"), "{col}: {err}");
    }
    let ok = s.execute("data.filterBy", json!({"column": 0, "values": ["a"]})).unwrap();
    assert_eq!(ok["hiddenRows"], json!(1));
}

#[test]
fn filter_by_inside_a_table_installs_the_autofilter_and_keeps_the_button() {
    for sel in [json!({"cell": "A1"}), json!({"cell": "A2"}), json!({"range": "A1:A3"})] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["H"], ["a"], ["b"]]})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A3", "header": true})).unwrap();
        s.execute("selection.set", sel.clone()).unwrap();
        s.execute("data.filterBy", json!({"column": "A", "values": ["a"]})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.autofilter.as_ref().map(|a| a.range.a1()), Some("A1:A3".to_string()), "{sel}");
        assert!(sh.tables[0].filter_button, "{sel}");
        assert!(!sh.is_row_hidden(1), "{sel}");
        assert!(sh.is_row_hidden(2), "{sel}");
        assert_eq!(sh.value(CellRef::new(2, 0)).display(), "b", "{sel}");
    }
}

#[test]
fn autofilter_range_grows_when_a_value_is_entered_in_the_row_below() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["d", 4], ["b", 2]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B3"})).unwrap();
    let range = |s: &Session| s.doc().unwrap().wb.active().unwrap().autofilter.as_ref().map(|a| a.range.a1());
    s.execute("cell.set", json!({"cell": "A4", "input": "e"})).unwrap();
    assert_eq!(range(&s), Some("A1:B4".to_string()));
    s.execute("range.setValues", json!({"range": "A5", "values": [["f", 6]]})).unwrap();
    assert_eq!(range(&s), Some("A1:B5".to_string()));
    // A row typed after a blank row does not grow it.
    s.execute("cell.set", json!({"cell": "A7", "input": "x"})).unwrap();
    assert_eq!(range(&s), Some("A1:B5".to_string()));
    // A cell outside the filter's columns does not either.
    s.execute("cell.set", json!({"cell": "C6", "input": "x"})).unwrap();
    assert_eq!(range(&s), Some("A1:B5".to_string()));
    // Empty text is a blank entry, not a value.
    s.execute("range.setValues", json!({"range": "A6", "parse": false, "values": [[""]]})).unwrap();
    assert_eq!(range(&s), Some("A1:B5".to_string()));
    // A formula and Ctrl+Enter (range.fill) are entries too.
    s.execute("cell.set", json!({"cell": "B6", "input": "=1+1"})).unwrap();
    assert_eq!(range(&s), Some("A1:B6".to_string()));
    s.execute("range.fill", json!({"range": "A7:B7", "input": "g"})).unwrap();
    assert_eq!(range(&s), Some("A1:B7".to_string()));
}

#[test]
fn list_validation_without_formula1_is_an_error() {
    let mut s = Session::new();
    s.new_workbook();
    assert!(s.execute("data.validation", json!({"range": "A1:A3", "type": "list", "source": "\"a,b,c\""})).is_err());
    assert!(s.execute("data.validation", json!({"range": "A1:A3", "type": "list"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().validations.is_empty());
    s.execute("data.validation", json!({"range": "A1:A3", "type": "list", "formula1": "\"a,b,c\""})).unwrap();
    assert_eq!(s.execute("data.validate", json!({"cell": "A1", "input": "a"})).unwrap()["ok"], json!(true));
}

#[test]
fn incomplete_list_source_leaves_new_and_existing_rules_untouched() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2", "values": [["Pine"], ["Birch"], ["Maple"]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Trees", "refersTo": "=Sheet1!$A$2:$A$4"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "LastTree", "refersTo": "=Sheet1!$A$4"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Target"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2", "values": [["Spruce"]]})).unwrap();
    s.execute("cell.set", json!({"cell": "D2", "input": "=SEQUENCE(2)"})).unwrap();
    let rule = |range: &str, source: &str| json!({"range": range, "type": "list", "formula1": source});
    let incomplete = "=Sheet1!$A$2:$A";
    for source in [incomplete, "Sheet1!$A$2:$A", "=$A:$A$2", "=$A$2:$4"] {
        let error = s.execute("data.validation", rule("F3", source)).unwrap_err();
        assert!(error.to_string().contains("complete cell reference"), "{source}: {error}");
    }
    assert!(s.doc().unwrap().wb.active().unwrap().validations.is_empty());

    s.execute("data.validation", rule("F4:F5", "=Sheet1!$A$2:$A$100")).unwrap();
    let before = s.doc().unwrap().wb.clone();
    assert!(s.execute("data.validation", rule("F4", incomplete)).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().validations, before.active().unwrap().validations);

    let controls = [
        ("F6", "=$A$2:$A$100", "Spruce"),
        ("F7", "=Trees", "Birch"),
        ("F8", "=D2#", "2"),
        ("F9", r#""$A$2:$A,Pine""#, "$A$2:$A"),
        ("F10", "=OFFSET(Sheet1!$A$2,0,0,3,1)", "Pine"),
        ("F11", "=Sheet1!$A$2:LastTree", "Maple"),
    ];
    for (cell, source, _) in controls {
        s.execute("data.validation", rule(cell, source)).unwrap();
    }
    s.execute("data.validation", rule("F12", "=$A:$A")).unwrap();
    let verify = |s: &mut Session, expected_source: &str| {
        let sh = s.doc().unwrap().wb.active().unwrap();
        let kept = sh.validations.iter().find(|dv| dv.ranges == [RangeRef::parse("F4:F5").unwrap()]).unwrap();
        assert_eq!(kept.f1, expected_source);
        let validate = |s: &mut Session, cell: &str, input: &str| {
            s.execute("data.validate", json!({"cell": cell, "input": input})).unwrap()["ok"].as_bool().unwrap()
        };
        assert!(s.execute("data.validationList", json!({"cell": "F3"})).is_err());
        for (cell, item) in [("F4", "Pine"), ("F5", "Pine")].into_iter().chain(controls.map(|(cell, _, item)| (cell, item))) {
            assert!(validate(s, cell, item), "{cell} rejected {item}");
            assert!(!validate(s, cell, "Cedar"), "{cell} accepted Cedar");
        }
        assert_eq!(s.execute("data.validationList", json!({"cell": "F12"})).unwrap()["items"], json!(["Spruce"]));
    };
    verify(&mut s, "Sheet1!$A$2:$A$100");

    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name": "list-source.xlsx", "base64": saved["base64"]})).unwrap();
    reopened.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    // The XLSX reader restores the leading '=' for a list formula.
    verify(&mut reopened, "=Sheet1!$A$2:$A$100");
}

#[test]
fn partial_validation_edits_keep_the_rest_of_the_old_rule() {
    let mut s = Session::new();
    s.new_workbook();
    let rule = |range: &str, lo: &str, hi: &str| json!({"range": range, "type": "whole", "operator": "between", "formula1": lo, "formula2": hi});
    let ok =
        |s: &mut Session, cell: &str, input: &str| s.execute("data.validate", json!({"cell": cell, "input": input})).unwrap()["ok"] == json!(true);
    s.execute("data.validation", rule("B1:B3", "1", "10")).unwrap();
    s.execute("data.validation", json!({"range": "B2", "clear": true})).unwrap();
    assert!(ok(&mut s, "B2", "999"));
    assert!(!ok(&mut s, "B1", "999"));
    assert!(!ok(&mut s, "B3", "999"));
    s.execute("data.validation", rule("B2:B4", "100", "200")).unwrap();
    for cell in ["B2", "B3", "B4"] {
        assert!(ok(&mut s, cell, "150"), "{cell}");
        assert!(!ok(&mut s, cell, "5"), "{cell}");
    }
    assert!(ok(&mut s, "B1", "5"));
    assert!(!ok(&mut s, "B1", "150"));
}

#[test]
fn showing_detail_gives_zero_width_columns_their_width_back() {
    // #1714: templates hide grouped columns as `width="0" hidden="1"`; + must show them.
    let mut s = Session::new();
    s.new_workbook();
    let hidden = LineInfo { size: Some(0.0), hidden: true, outline: 1, ..LineInfo::default() };
    let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
    for c in 2..=4 {
        sh.cols.insert(c, hidden);
    }
    sh.cols.insert(5, LineInfo { collapsed: true, ..LineInfo::default() });
    s.execute("data.showDetail", json!({"cols": "C:E", "level": 1})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    for c in 2..=4 {
        assert_eq!(sh.col_width(c), sh.default_col_width, "column {c}");
    }
    // Hiding again hides them; the level buttons show zero-width columns too.
    s.execute("data.hideDetail", json!({"cols": "C:E", "level": 1})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().col_width(2), 0.0);
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().cols.insert(3, hidden);
    s.execute("data.showLevels", json!({"cols": 2})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!((sh.col_width(2), sh.col_width(3)), (sh.default_col_width, sh.default_col_width));
}

#[test]
fn removing_an_autofilter_keeps_manually_hidden_and_collapsed_rows() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["H"], ["a"], ["b"], ["c"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "A10", "values": [["z"]]})).unwrap();
    s.execute("data.group", json!({"rows": "2:4"})).unwrap();
    s.execute("data.hideDetail", json!({"rows": "2:4"})).unwrap();
    s.execute("home.hideRows", json!({"rows": "10:10"})).unwrap();
    let hidden = |s: &Session| -> Vec<u32> {
        let sh = s.doc().unwrap().wb.active().unwrap();
        sh.rows.iter().filter(|(_, l)| l.hidden).map(|(r, _)| *r).collect()
    };
    let before = hidden(&s);
    assert_eq!(before, [1, 2, 3, 9]);
    s.execute("data.filter", json!({"range": "A1:A4"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:A4"})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().autofilter.is_none());
    assert_eq!(hidden(&s), before);
    assert_eq!(row_state(&s, 4..=4), [(false, true)]);
}

#[test]
fn table_dropdown_setup_outside_the_table_keeps_manually_hidden_rows() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["H"], ["a"], ["b"], ["c"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "A10", "values": [["z"]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:A4", "header": true})).unwrap();
    s.execute("home.hideRows", json!({"rows": "3:3"})).unwrap();
    s.execute("home.hideRows", json!({"rows": "10:10"})).unwrap();
    s.execute("selection.set", json!({"range": "E1"})).unwrap();
    // The table filter dropdown installs an AutoFilter on demand by toggling `data.filter` twice.
    s.execute("data.filter", json!({"range": "A1:A4"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:A4"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.rows.iter().filter(|(_, l)| l.hidden).map(|(r, _)| *r).collect::<Vec<_>>(), [2, 9]);
}

/// Rows 5:8 grouped, with 6:7 grouped again inside (0-based 4..=7 and 5..=6).
fn nested_rows() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("data.group", json!({"rows": "5:8"})).unwrap();
    s.execute("data.group", json!({"rows": "6:7"})).unwrap();
    s
}

/// (hidden, collapsed) of 0-based rows.
fn row_state(s: &Session, rows: std::ops::RangeInclusive<u32>) -> Vec<(bool, bool)> {
    let sh = s.doc().unwrap().wb.active().unwrap();
    rows.map(|r| sh.rows.get(&r).map(|l| (l.hidden, l.collapsed)).unwrap_or_default()).collect()
}

#[test]
fn hide_detail_marks_the_summary_collapsed_and_show_detail_keeps_inner_groups_collapsed() {
    let mut s = nested_rows();
    s.execute("data.hideDetail", json!({"rows": "6:7", "level": 2})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(false, false), (true, false), (true, false), (false, true), (false, false)]);
    s.execute("data.hideDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(true, false), (true, false), (true, false), (true, true), (false, true)]);
    s.execute("data.showDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(false, false), (true, false), (true, false), (false, true), (false, false)]);
    s.execute("data.showDetail", json!({"rows": "6:7", "level": 2})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(false, false); 5]);
    // Each step is one undoable command.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(row_state(&s, 5..=7), [(true, false), (true, false), (false, true)]);
}

#[test]
fn hide_detail_on_the_summary_row_collapses_the_group_above_it() {
    let mut s = nested_rows();
    s.execute("data.hideDetail", json!({"rows": "9:9"})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(true, false), (true, false), (true, false), (true, false), (false, true)]);
}

#[test]
fn show_levels_collapses_and_expands_to_a_level() {
    let mut s = nested_rows();
    s.execute("data.showLevels", json!({"rows": 1})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(true, false), (true, false), (true, false), (true, true), (false, true)]);
    s.execute("data.showLevels", json!({"rows": 2})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(false, false), (true, false), (true, false), (false, true), (false, false)]);
    s.execute("data.showLevels", json!({"rows": 3})).unwrap();
    assert_eq!(row_state(&s, 4..=8), [(false, false); 5]);
    // Columns are separate; no level at all is an error rather than a guess.
    s.execute("data.group", json!({"cols": "C:E"})).unwrap();
    s.execute("data.showLevels", json!({"cols": 1})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!((2..=4).all(|c| sh.cols.get(&c).is_some_and(|l| l.hidden)));
    assert!(sh.cols.get(&5).is_some_and(|l| l.collapsed));
    assert_eq!(row_state(&s, 4..=4), [(false, false)]);
    assert!(s.execute("data.showLevels", json!({})).is_err());
}

#[test]
fn group_by_columns_for_a_block_of_cells() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "B2:C5"})).unwrap();
    s.execute("data.group", json!({"by": "cols"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!((1..=2).all(|c| sh.cols.get(&c).is_some_and(|l| l.outline == 1)));
    assert!(sh.rows.values().all(|l| l.outline == 0));
}

#[test]
fn group_shortcuts_are_the_windows_ones() {
    let sc = |id: &str| specs().into_iter().find(|c| c.id == id).and_then(|c| c.shortcut);
    assert_eq!(sc("data.group"), Some("Alt+Shift+Right"));
    assert_eq!(sc("data.ungroup"), Some("Alt+Shift+Left"));
}

#[test]
fn summary_rows_above_the_detail_take_the_collapsed_mark() {
    let mut s = nested_rows();
    let r = s.execute("data.outlineSettings", json!({"summaryBelow": false})).unwrap();
    assert_eq!(r, json!({"summaryBelow": false, "summaryRight": true}));
    // Row 4 (index 3) is the outer group's summary, row 5 the inner one's.
    s.execute("data.hideDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, true), (true, false), (true, false), (true, false), (true, false), (false, false)]);
    s.execute("data.showDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, false); 6]);
    // Hide Detail on the summary row collapses the group below it.
    s.execute("data.hideDetail", json!({"rows": "4:4"})).unwrap();
    assert_eq!(row_state(&s, 3..=4), [(false, true), (true, false)]);
    s.execute("data.showLevels", json!({"rows": 1})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, true), (true, true), (true, false), (true, false), (true, false), (false, false)]);
    // Ungrouping the outer group clears its mark on the row above.
    s.execute("data.showLevels", json!({"rows": 3})).unwrap();
    s.execute("data.hideDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    s.execute("data.ungroup", json!({"rows": "5:8"})).unwrap();
    assert_eq!(row_state(&s, 3..=3), [(false, false)]);
}

#[test]
fn changing_the_summary_direction_moves_collapsed_marks() {
    let mut s = nested_rows();
    s.execute("data.group", json!({"cols": "C:E"})).unwrap();
    s.execute("data.hideDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    s.execute("data.hideDetail", json!({"cols": "C:E"})).unwrap();
    s.execute("data.outlineSettings", json!({"summaryBelow": false, "summaryRight": false})).unwrap();
    let col_marked = |s: &Session, c: u32| s.doc().unwrap().wb.active().unwrap().cols.get(&c).is_some_and(|l| l.collapsed);
    assert_eq!(row_state(&s, 3..=8).iter().map(|r| r.1).collect::<Vec<_>>(), [true, false, false, false, false, false]);
    assert!(col_marked(&s, 1) && !col_marked(&s, 5));
    s.execute("data.outlineSettings", json!({"summaryBelow": true})).unwrap();
    assert_eq!(row_state(&s, 3..=8).iter().map(|r| r.1).collect::<Vec<_>>(), [false, false, false, false, false, true]);
    assert!(col_marked(&s, 1), "columns keep their direction");
    // One undo step per change; no params leaves the settings as they are.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(row_state(&s, 3..=3)[0].1);
    assert_eq!(s.execute("data.outlineSettings", json!({})).unwrap(), json!({"summaryBelow": false, "summaryRight": false}));
    // Nested groups that end on one row share its mark: it moves to the outer group only.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("data.group", json!({"rows": "5:8"})).unwrap();
    s.execute("data.group", json!({"rows": "6:8"})).unwrap();
    s.execute("data.showLevels", json!({"rows": 1})).unwrap();
    s.execute("data.outlineSettings", json!({"summaryBelow": false})).unwrap();
    assert_eq!(row_state(&s, 3..=8).iter().map(|r| r.1).collect::<Vec<_>>(), [true, false, false, false, false, false]);
    s.execute("data.showDetail", json!({"rows": "4:4"})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, false); 6]);
    // With only the inner group collapsed, its mark goes to row 5, and the outer group's
    // Hide and Show Detail keep it collapsed.
    s.execute("data.outlineSettings", json!({"summaryBelow": true})).unwrap();
    s.execute("data.hideDetail", json!({"rows": "6:8", "level": 2})).unwrap();
    s.execute("data.outlineSettings", json!({"summaryBelow": false})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, false), (false, true), (true, false), (true, false), (true, false), (false, false)]);
    s.execute("data.hideDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    s.execute("data.showDetail", json!({"rows": "5:8", "level": 1})).unwrap();
    assert_eq!(row_state(&s, 3..=8), [(false, false), (false, true), (true, false), (true, false), (true, false), (false, false)]);
    // A group on the first row has no row above it to mark.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("data.group", json!({"rows": "1:3"})).unwrap();
    s.execute("data.outlineSettings", json!({"summaryBelow": false})).unwrap();
    s.execute("data.hideDetail", json!({"rows": "1:3"})).unwrap();
    assert_eq!(row_state(&s, 0..=3), [(true, false), (true, false), (true, false), (false, false)]);
}

#[test]
fn column_sort_rejects_row_key_zero_without_panicking() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "2"})).unwrap();
    for row in [0u64, 1 << 32] {
        let params = json!({"range": "A1:B2", "header": false, "orientation": "columns", "keys": [{"row": row}]});
        let err = s.execute("data.sort", params).unwrap_err();
        assert!(matches!(err, EngineError::BadParams { .. }), "row {row}: {err:?}");
    }
}

#[test]
fn single_row_and_column_parameters() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]})).unwrap();
    s.execute("home.insertRows", json!({"rows": "2"})).unwrap();
    s.execute("home.insertColumns", json!({"cols": "B"})).unwrap();
    let v = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["value"].clone();
    assert_eq!(v(&mut s, "C3"), json!(4.0));
    s.execute("home.hideRows", json!({"rows": "1"})).unwrap();
    s.execute("data.group", json!({"cols": "C"})).unwrap();
    assert!(s.execute("home.deleteRows", json!({"rows": "0"})).is_err());
    s.execute("home.deleteRows", json!({"rows": "2"})).unwrap();
    s.execute("home.deleteColumns", json!({"cols": "B"})).unwrap();
    assert_eq!(v(&mut s, "B2"), json!(4.0));
}

#[test]
fn t2c_fixed_widths_are_positions_in_any_order_without_duplicates() {
    let cases: [(Json, [&str; 4]); 5] = [
        (json!([6, 3]), ["abc", "def", "ghij", ""]),
        (json!([3, 3]), ["abc", "defghij", "", ""]),
        (json!([0]), ["abcdefghij", "", "", ""]),
        (json!([20]), ["abcdefghij", "", "", ""]),
        (json!([7, 0, 3, 7, 10]), ["abc", "defg", "hij", ""]),
    ];
    for (widths, want) in cases {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "abcdefghij"})).unwrap();
        s.execute("data.textToColumns", json!({"range": "A1:A1", "fixedWidths": widths})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        let got: Vec<String> = (0..4).map(|c| sh.value(CellRef::new(0, c)).display()).collect();
        assert_eq!(got, want, "{widths}");
    }
}

#[test]
fn split() {
    assert_eq!(split_delimited("a,b,,c", &[','], false, '"'), ["a", "b", "", "c"]);
    assert_eq!(split_delimited("a,b,,c", &[','], true, '"'), ["a", "b", "c"]);
    assert_eq!(split_delimited("\"x,y\",z", &[','], false, '"'), ["x,y", "z"]);
}

#[test]
fn remove_duplicates_without_a_valid_column_is_refused() {
    // `columns: []` (or only unusable names) used to compare nothing and delete every row
    // but the first.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a"], ["b"], ["c"]]})).unwrap();
    for columns in [json!([]), json!(["ZZZ"])] {
        let err = s.execute("data.removeDuplicates", json!({"range": "A1:A3", "columns": columns})).unwrap_err();
        assert!(err.to_string().contains("columns"), "{err}");
    }
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(0, 0)), Value::text("a"));
    assert_eq!(sh.value(CellRef::new(2, 0)), Value::text("c"));
}

#[test]
fn a_list_typed_without_quotes_is_saved_as_a_quoted_list() {
    // In a file an inline list is a string literal (`"a,b"`); unquoted it reads as a formula.
    // References, names and formulas stay unquoted, and every rule survives a save and reopen.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "K1:K3", "values": [["Red"], ["Green"], ["Blue"]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Colors", "refersTo": "=Sheet1!$K$1:$K$3"})).unwrap();
    let rules = [
        ("A1", "Open,In progress,Closed", r#""Open,In progress,Closed""#),
        ("B1", r#""Open,In progress,Closed""#, r#""Open,In progress,Closed""#),
        ("C1", " 1,2,3 ", r#""1,2,3""#),
        ("D1", r#"Say "hi",Bye"#, r#""Say ""hi"",Bye""#),
        ("E1", "=$K$1:$K$3", "$K$1:$K$3"),
        ("F1", "$K$1:$K$3", "$K$1:$K$3"),
        ("G1", "=Colors", "Colors"),
        ("H1", "Sheet1!$K$1:$K$3", "Sheet1!$K$1:$K$3"),
        ("I1", "=OFFSET($K$1,0,0,3,1)", "OFFSET($K$1,0,0,3,1)"),
    ];
    for (cell, source, _) in rules {
        s.execute("data.validation", json!({"range": cell, "type": "list", "formula1": source})).unwrap();
    }
    let accepted = [
        ("A1", "In progress"),
        ("B1", "Closed"),
        ("C1", "2"),
        ("D1", r#"Say "hi""#),
        ("E1", "Green"),
        ("F1", "Blue"),
        ("G1", "Red"),
        ("H1", "Green"),
    ];
    let check = |wb: &Workbook| {
        for (cell, input) in accepted {
            let at = CellRef::parse(cell).unwrap();
            assert!(check_validation(wb, 0, at, input).is_none(), "{cell} refuses {input}");
            assert!(check_validation(wb, 0, at, "Pending").is_some(), "{cell} accepts Pending");
        }
    };
    let wb = s.doc().unwrap().wb.clone();
    check(&wb);

    let sheet_xml = |wb: &Workbook| {
        let bytes = gridcraft_xlsx::write_xlsx(wb).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut xml).unwrap();
        xml
    };
    let xml = sheet_xml(&wb);
    for (cell, _, saved) in rules {
        assert!(xml.contains(&format!(r#"sqref="{cell}"><formula1>{saved}</formula1>"#)), "{cell}: {saved} missing from {xml}");
    }
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    check(&reopened);
    assert_eq!(sheet_xml(&reopened), xml, "a second save writes the same rules");
}

#[test]
fn spill_validation_lists_update_and_survive_xlsx_reopen() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "3"})).unwrap();
    s.execute("cell.set", json!({"cell": "F6", "input": "=SEQUENCE(A1)"})).unwrap();
    s.execute("data.validation", json!({"range": "H6", "type": "list", "formula1": "=F6#"})).unwrap();
    let items = |s: &mut Session| s.execute("data.validationList", json!({"cell": "H6"})).unwrap()["items"].clone();
    assert_eq!(items(&mut s), json!(["1", "2", "3"]));
    s.execute("cell.set", json!({"cell": "A1", "input": "2"})).unwrap();
    assert_eq!(items(&mut s), json!(["1", "2"]));
    let at = CellRef::parse("H6").unwrap();
    assert!(check_validation(&s.doc().unwrap().wb, 0, at, "2").is_none());
    assert!(check_validation(&s.doc().unwrap().wb, 0, at, "3").is_some());

    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name": "spill-list.xlsx", "base64": saved["base64"]})).unwrap();
    assert_eq!(reopened.doc().unwrap().wb.active().unwrap().validations[0].f1, "=F6#");
    assert_eq!(items(&mut reopened), json!(["1", "2"]));
    reopened.execute("cell.set", json!({"cell": "A1", "input": "4"})).unwrap();
    assert_eq!(items(&mut reopened), json!(["1", "2", "3", "4"]));
}

#[test]
fn a_relative_list_source_is_read_from_the_cell_being_checked() {
    // As in Excel, `=$B1:$B2` on A3:A4,A1:A2 is written for A1 (the top-left cell of all the
    // areas) and lists B4:B5 at A4. It used to list B1:B2 in every cell.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "B1:B5", "values": [["a"], ["b"], ["c"], ["d"], ["e"]]})).unwrap();
    s.execute("data.validation", json!({"range": "A3:A4,A1:A2", "type": "list", "formula1": "=$B1:$B2"})).unwrap();
    let wb = s.doc().unwrap().wb.clone();
    let dv = wb.active().unwrap().validations[0].clone();
    for (cell, items) in [("A1", ["a", "b"]), ("A2", ["b", "c"]), ("A3", ["c", "d"]), ("A4", ["d", "e"])] {
        let at = CellRef::parse(cell).unwrap();
        assert_eq!(list_items(&wb, 0, at, &dv), items, "{cell}");
        for v in ["a", "b", "c", "d", "e"] {
            assert_eq!(check_validation(&wb, 0, at, v).is_none(), items.contains(&v), "{cell} with {v}");
        }
    }
}

#[test]
fn a_list_source_that_takes_in_the_cell_does_not_list_the_value_being_typed() {
    // `=$A1:$A2` on A2:A3 is A1:A2 at A2 and A2:A3 at A3. The list is the one before the entry, as
    // in Excel; a new value used to land in its own source and pass.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:A2", "values": [["x"], ["y"]]})).unwrap();
    s.execute("data.validation", json!({"range": "A2:A3", "type": "list", "formula1": "=$A1:$A2"})).unwrap();
    let wb = &s.doc().unwrap().wb;
    for (cell, accepted, refused) in [("A2", &["x", "y"][..], &["new"][..]), ("A3", &["y"], &["x", "new"])] {
        let at = CellRef::parse(cell).unwrap();
        for v in accepted {
            assert!(check_validation(wb, 0, at, v).is_none(), "{cell} refuses {v}");
        }
        for v in refused {
            assert!(check_validation(wb, 0, at, v).is_some(), "{cell} accepts {v}");
        }
    }
}

#[test]
fn a_rule_with_an_unknown_type_operator_or_error_style_is_refused() {
    // A typo used to give a rule that validates nothing (`type="none"`) or the wrong check,
    // with no error.
    let mut s = Session::new();
    s.new_workbook();
    for params in [
        json!({"range": "A1", "type": "lst", "formula1": "\"a,b\""}),
        json!({"range": "A1", "type": "whole", "operator": "greaterthan", "formula1": "1"}),
        json!({"range": "A1", "type": "whole", "operator": ">", "formula1": "1"}),
        json!({"range": "A1", "type": "list", "formula1": "\"a,b\"", "errorStyle": "warn"}),
    ] {
        let e = s.execute("data.validation", params.clone()).unwrap_err().to_string();
        assert!(e.contains("unknown"), "{params}: {e}");
    }
    assert!(s.doc().unwrap().wb.active().unwrap().validations.is_empty());
    for params in [
        json!({"range": "A1", "type": "any"}),
        json!({"range": "A2", "type": "whole", "operator": "greaterThan", "formula1": "1"}),
        json!({"range": "A3", "type": "list", "formula1": "\"a,b\"", "errorStyle": "warning"}),
    ] {
        s.execute("data.validation", params).unwrap();
    }
    let sh = s.doc().unwrap().wb.active().unwrap().clone();
    assert_eq!(sh.validations.len(), 3);
    assert!(check_validation(&s.doc().unwrap().wb, 0, CellRef::parse("A2").unwrap(), "0").is_some());
}
/// Excel AutoFilter ignores surrounding spaces when matching text values.
#[test]
fn autofilter_value_lists_and_equality_ignore_surrounding_spaces() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range": "A1",
            "parse": false,
            "values": [
                ["Name"],
                ["Card"],
                ["Card "],
                [" Card"],
                ["  Card  "],
                ["card"],
                ["CARD"],
                ["Cardx"],
                ["Ca rd"],
                [" "],
                [""]
            ]
        }),
    )
    .unwrap();
    s.execute("data.filter", json!({"range": "A1:A11"})).unwrap();

    let assert_rows = |session: &Session| {
        let sh = session.doc().unwrap().wb.active().unwrap();
        for row in 1..=6 {
            assert!(!sh.is_row_hidden(row), "row {row} should be visible");
        }
        for row in 7..=10 {
            assert!(sh.is_row_hidden(row), "row {row} should be hidden");
        }
    };

    for value in ["Card", " Card"] {
        let result = s.execute("data.filterBy", json!({"column": "A", "values": [value]})).unwrap();
        assert_eq!(result["hiddenRows"], json!(4), "{value:?}");
        assert_rows(&s);

        let choices = filter_values(&s.doc().unwrap().wb, 0, 0);
        let card_entries: Vec<_> = choices.iter().filter(|(text, _)| text.trim().eq_ignore_ascii_case("Card")).collect();
        assert_eq!(card_entries.len(), 1, "{choices:?}");
        assert!(card_entries[0].1, "{choices:?}");
        assert!(!choices.iter().any(|(text, _)| text.trim().is_empty()), "{choices:?}");
        assert_eq!(choices.iter().filter(|(text, _)| text == "(Blanks)").count(), 1, "{choices:?}");
        assert!(choices.iter().any(|(text, on)| text == "(Blanks)" && !on), "{choices:?}");
    }

    for value in ["Card", " Card"] {
        let result = s.execute("data.filterBy", json!({"column": "A", "custom": {"op": "=", "value": value}})).unwrap();
        assert_eq!(result["hiddenRows"], json!(4));
        assert_rows(&s);
    }
}

fn finds(item: &str, typed: &str) -> bool {
    search_matches(&search_fold(item), &search_term(typed))
}

#[test]
fn list_search_matches_from_a_word_start() {
    let la = "Los Angeles - United States of America";
    for ok in ["Los an", " Los an", "Ange", "United St", "united st", "of America", "- United", "", "L"] {
        assert!(finds(la, ok), "{ok:?} should match");
    }
    for bad in ["United Amer", "geles", "os", "States America", "Los Angeles  -"] {
        assert!(!finds(la, bad), "{bad:?} should not match");
    }
    // A word start can hide behind an earlier, overlapping occurrence.
    assert!(finds("xa-a-a", "a-a"));
    assert!(finds("(USA)", "usa"));
    assert!(finds("2024 report", "202"));
}

#[test]
fn list_search_ignores_case_and_accents() {
    assert!(finds("États-Unis", "etats"));
    assert!(finds("États-Unis", "UNIS"));
    assert!(finds("Etats-Unis", "États"));
    assert!(finds("Straße", "strasse"));
    assert!(finds("Œuvre", "oe"));
    assert!(finds("Łódź", "lodz"));
    // Decomposed accents (e + combining acute) fold the same and don't start a word.
    assert!(finds("Cafe\u{301} noir", "café n"));
    assert!(!finds("Cafe\u{301}s", "s"));
    assert!(finds("東京", "東"));
    // Vietnamese (Latin Extended Additional, with ơ/ư from Latin Extended-B), any case.
    assert!(finds("Hà Nội - Vietnam", "ha noi"));
    assert!(finds("Đà Nẵng", "da nang"));
    assert!(finds("Thừa Thiên Huế", "thua thien hue"));
    assert!(finds("HỒ CHÍ MINH", "ho chi"));
    assert!(finds("Hồ Chí Minh", "HỒ CHÍ"));
    assert!(finds("Phường Bến Nghé", "phuong ben"));
    // Pinyin tone marks, transliterations with dots below.
    assert!(finds("Běijīng", "beijing"));
    assert!(finds("Lǜ", "lu"));
    assert!(finds("Ḥaifa", "haifa"));
    assert_eq!(search_fold("ỆỢỰẠẞ"), "eouass");
}

#[test]
fn filter_list_items_keeps_order_and_cap() {
    let items: Vec<String> = ["Dubai - United Arab Emirates", "Paris - France", "London - United Kingdom", "Boston - United States"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(filter_list_items(&items, "United", 100), [0, 2, 3]);
    assert_eq!(filter_list_items(&items, "United St", 100), [3]);
    assert_eq!(filter_list_items(&items, "United", 2), [0, 2]);
    assert!(filter_list_items(&items, "zzz", 100).is_empty());
}

#[test]
fn validation_list_command_returns_filtered_items() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "E1", "values": [["Paris - France"], ["Dubai - United Arab Emirates"], ["New York - United States"]]}),
    )
    .unwrap();
    s.execute("data.validation", json!({"range": "B2:B5", "type": "list", "formula1": "=$E$1:$E$3"})).unwrap();
    let all = s.execute("data.validationList", json!({"cell": "B3"})).unwrap();
    assert_eq!(all["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(all["truncated"], json!(false));
    let some = s.execute("data.validationList", json!({"cell": "B3", "search": "united s"})).unwrap();
    assert_eq!(some["items"], json!(["New York - United States"]));
    assert!(s.execute("data.validationList", json!({"cell": "A1"})).is_err(), "no list validation on A1");
    s.execute("data.validation", json!({"range": "C1", "type": "list", "formula1": "\"Été,Hiver\""})).unwrap();
    let lit = s.execute("data.validationList", json!({"cell": "C1", "search": "ete"})).unwrap();
    assert_eq!(lit["items"], json!(["Été"]));
}

#[test]
fn validation_list_search_reads_a_huge_source_within_its_budget() {
    // A list from a whole column used far past the source budget: a search with no match must
    // stop at the budget (and say so) rather than read and fold every cell first.
    let mut s = Session::new();
    s.new_workbook();
    let rows = LIST_SOURCE_BUDGET + 5_000;
    {
        let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
        for r in 0..rows {
            sh.cells.set(CellRef::new(r as u32, 4), Cell::value(Value::Text(format!("Item {r}").into())));
        }
    }
    s.execute("data.validation", json!({"range": "B2", "type": "list", "formula1": "=$E:$E"})).unwrap();
    let none = s.execute("data.validationList", json!({"cell": "B2", "search": "zzz"})).unwrap();
    assert_eq!(none["items"], json!([]));
    assert_eq!(none["truncated"], json!(true), "the source was not read to its end");
    let first = s.execute("data.validationList", json!({"cell": "B2", "search": "item 1"})).unwrap();
    assert_eq!(first["items"][0], json!("Item 1"));

    let wb = s.doc().unwrap().wb.clone();
    let dv = wb.active().unwrap().validations[0].clone();
    let src = list_search_source(&wb, 0, CellRef::new(1, 1), &dv, LIST_SOURCE_BUDGET);
    assert!(src.truncated);
    assert_eq!(src.items.len(), LIST_SOURCE_BUDGET, "exactly the budget's worth of cells read");
    // The membership check still sees the whole column.
    let last = format!("Item {}", rows - 1);
    assert!(check_validation(&wb, 0, CellRef::new(1, 1), &last).is_none(), "{last} is in the list");
    // A computed source (a name for a formula) over the same column runs out of formula work instead.
    s.execute("formulas.defineName", json!({"name": "Sorted", "refersTo": "=SORT(Sheet1!$E:$E)"})).unwrap();
    s.execute("data.validation", json!({"range": "C2", "type": "list", "formula1": "=Sorted"})).unwrap();
    let sorted = s.execute("data.validationList", json!({"cell": "C2", "search": "zzz"})).unwrap();
    assert_eq!(sorted["truncated"], json!(true));
}

#[test]
fn list_search_source_matches_list_items_within_budget() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "B1:B5", "values": [["a"], [null], ["c"], ["d"], ["e"]]})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "=SEQUENCE(4)"})).unwrap();
    s.execute("data.validation", json!({"range": "A1:A2", "type": "list", "formula1": "=$B1:$B4"})).unwrap();
    s.execute("data.validation", json!({"range": "C1", "type": "list", "formula1": "=$D$1:$D$9"})).unwrap();
    s.execute("data.validation", json!({"range": "F1", "type": "list", "formula1": "\"x,y,z\""})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Upper", "refersTo": "=UPPER(Sheet1!$B$1:$B$5)"})).unwrap();
    s.execute("data.validation", json!({"range": "G1", "type": "list", "formula1": "=Upper"})).unwrap();
    let wb = s.doc().unwrap().wb.clone();
    let rules = wb.active().unwrap().validations.clone();
    for (dv, cell) in rules.iter().zip(["A2", "C1", "F1", "G1"]) {
        let at = CellRef::parse(cell).unwrap();
        let full = list_items(&wb, 0, at, dv);
        assert!(!full.is_empty(), "{cell}");
        let src = list_search_source(&wb, 0, at, dv, LIST_SOURCE_BUDGET);
        assert_eq!(src, ListSource { items: full.clone(), truncated: false }, "{cell}");
        // A tiny budget keeps the beginning and says the rest was not read.
        let cut = list_search_source(&wb, 0, at, dv, 1);
        assert!(cut.truncated, "{cell}: {cut:?}");
        assert!(full.starts_with(&cut.items), "{cell}: {cut:?}");
    }
    // The spilled SEQUENCE is read cell by cell like stored values.
    assert_eq!(list_search_source(&wb, 0, CellRef::new(0, 2), &rules[1], 100).items, ["1", "2", "3", "4"]);
}
