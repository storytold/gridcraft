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

/// A sheet shaped like #3544's workbook: a numeric header row over text, an AutoFilter on
/// A1:E9, and the active cell at J16, outside the data, as the file was saved.
fn numeric_header_filter_sheet() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([[1, 2, 3, 4, 5], ["d", 4], ["z", 26], ["a", 1], ["n", 14], ["b", 2], ["g", 7], ["c", 3], ["f", 6]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("data.filter", json!({"range": "A1:E9"})).unwrap();
    s.execute("selection.set", json!({"range": "J16"})).unwrap();
    s
}

fn column_text(s: &Session, col: &str, rows: std::ops::RangeInclusive<u32>) -> Vec<String> {
    let sh = s.doc().unwrap().wb.active().unwrap();
    rows.map(|r| sh.value(CellRef::parse(&format!("{col}{r}")).unwrap()).display()).collect()
}

fn autofilter_a1(s: &Session) -> Option<String> {
    s.doc().unwrap().wb.active().unwrap().autofilter.as_ref().map(|a| a.range.a1())
}

#[test]
fn filter_menu_sort_sorts_the_autofilter_range_whatever_the_active_cell() {
    // #3544: with the cursor outside the data, the drop-down's sort sorted the cursor's cell.
    let mut s = numeric_header_filter_sheet();
    s.execute("data.sortAscending", json!({"column": "A", "filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 2..=9), ["a", "b", "c", "d", "f", "g", "n", "z"]);
    // Whole rows move: each letter keeps its number.
    assert_eq!(column_text(&s, "B", 2..=9), ["1", "2", "3", "4", "6", "7", "14", "26"]);
    s.execute("data.sortDescending", json!({"column": "A", "filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 2..=9), ["z", "n", "g", "f", "d", "c", "b", "a"]);
    // As in Excel, the active cell does not move.
    assert_eq!(s.doc().unwrap().selection.active, CellRef::parse("J16").unwrap());
}

#[test]
fn filter_menu_sort_descending_keeps_a_numeric_header_row_in_place() {
    // #3544: the header guess saw numbers over text, called row 1 data, and Sort Descending
    // dragged it to the bottom. The cursor sits inside the data so the old range was right and
    // only the header decision is under test.
    let mut s = numeric_header_filter_sheet();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("data.sortDescending", json!({"column": "A", "filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 1..=9), ["1", "z", "n", "g", "f", "d", "c", "b", "a"]);
    assert_eq!(column_text(&s, "E", 1..=1), ["5"]);
    assert_eq!(autofilter_a1(&s), Some("A1:E9".to_string()));
}

#[test]
fn filter_menu_sort_includes_a_row_appended_below_the_filter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["d", 4], ["b", 2], ["c", 3]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B4"})).unwrap();
    s.execute("range.setValues", json!({"range": "A5", "values": [["a", 1]]})).unwrap();
    assert_eq!(autofilter_a1(&s), Some("A1:B5".to_string()));
    // A selection still on the original block: the sort follows the filter, not the selection.
    s.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
    s.execute("data.sortAscending", json!({"column": "A", "filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 1..=5), ["Name", "a", "b", "c", "d"]);
    assert_eq!(column_text(&s, "B", 2..=5), ["1", "2", "3", "4"]);
}

#[test]
fn sorts_outside_the_filter_menu_still_guess_the_header() {
    // Only the drop-down's sort pins the filter's header; the ribbon's buttons keep sorting the
    // region at the cursor and guessing, even on a sheet that has an AutoFilter.
    let mut s = numeric_header_filter_sheet();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("data.sortDescending", json!({"column": "A"})).unwrap();
    assert_eq!(column_text(&s, "A", 1..=9), ["z", "n", "g", "f", "d", "c", "b", "a", "1"], "numbers over text: no header");
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["b", 2], ["a", 1]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("data.sortAscending", json!({"column": "A"})).unwrap();
    assert_eq!(column_text(&s, "A", 1..=3), ["Name", "a", "b"], "text over numbers: a header");
}

#[test]
fn filter_menu_sort_without_an_autofilter_is_an_error_and_changes_nothing() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name"], ["b"], ["a"]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    let undo_before = s.doc().unwrap().undo.len();
    assert!(s.execute("data.sortAscending", json!({"column": "A", "filter": true})).is_err());
    assert!(s.execute("data.sortAscending", json!({"column": "A", "filter": true, "range": "A1:A3"})).is_err());
    assert_eq!(column_text(&s, "A", 1..=3), ["Name", "b", "a"]);
    // The refusal happens before anything is touched: no undo step, same selection, no filter.
    assert_eq!(s.doc().unwrap().undo.len(), undo_before);
    assert_eq!(s.doc().unwrap().selection.active.a1(), "A1");
    assert_eq!(autofilter_a1(&s), None);
}

#[test]
fn filter_menu_sort_with_a_range_is_an_error_even_with_a_filter() {
    // The `range` guard, not the missing filter, must be what refuses this call: on a sheet
    // with a filter it is the only error left, and it changes nothing either.
    let mut s = numeric_header_filter_sheet();
    let undo_before = s.doc().unwrap().undo.len();
    assert!(s.execute("data.sortAscending", json!({"column": "A", "filter": true, "range": "A1:E9"})).is_err());
    assert_eq!(column_text(&s, "A", 1..=9), ["1", "d", "z", "a", "n", "b", "g", "c", "f"]);
    assert_eq!(autofilter_a1(&s).as_deref(), Some("A1:E9"));
    assert_eq!(s.doc().unwrap().undo.len(), undo_before);
    assert_eq!(s.doc().unwrap().selection.active.a1(), "J16");
}

#[test]
fn filter_menu_sort_without_a_column_sorts_by_the_filters_first_column() {
    // No column named: the filter's first column drives, not the active cell clamped into the
    // filter (J16 would clamp to E, whose data cells are all empty and would sort nothing).
    let mut s = numeric_header_filter_sheet();
    s.execute("data.sortAscending", json!({"filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 2..=9), ["a", "b", "c", "d", "f", "g", "n", "z"]);
}

#[test]
fn filter_menu_sort_on_a_table_keeps_the_totals_row_and_uses_the_tables_header_flag() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["zzz", "Qty"], ["b", 2], ["a", 1], ["c", 3]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B5"})).unwrap();
    let made = s.execute("home.formatAsTable", json!({"range": "A1:B4"})).unwrap();
    let tname = made["table"].as_str().unwrap().to_string();
    s.execute("table.totalRow", json!({"table": tname, "on": true})).unwrap();
    // The table now spans A1:B5, the same range as the filter, with a totals row at the bottom.
    let totals_row = column_text(&s, "A", 5..=5);
    s.execute("selection.set", json!({"range": "J16"})).unwrap();
    s.execute("data.sortAscending", json!({"column": "A", "filter": true})).unwrap();
    // The table's header row stays on top and the totals row at the bottom; the data sorts.
    assert_eq!(column_text(&s, "A", 1..=4), ["zzz", "a", "b", "c"]);
    assert_eq!(column_text(&s, "A", 5..=5), totals_row);
    // With the table's header row off, the first row is data and sorts with the rest.
    s.execute("table.headerRow", json!({"table": tname, "on": false})).unwrap();
    s.execute("data.sortAscending", json!({"column": "A", "filter": true})).unwrap();
    assert_eq!(column_text(&s, "A", 1..=4), ["a", "b", "c", "zzz"]);
    assert_eq!(column_text(&s, "A", 5..=5), totals_row);
}

fn hidden_rows(s: &Session) -> Vec<u32> {
    let sh = s.doc().unwrap().wb.active().unwrap();
    sh.rows.iter().filter(|(_, row)| row.hidden).map(|(row, _)| *row).collect()
}

#[test]
fn filter_menu_sort_recomputes_hidden_rows_on_a_table_with_a_totals_row() {
    // FredApps on #3620 asked for this PR and #3946 in one case: the filter drop-down's
    // sort sorts the filter's own range (#3544), and the sort recomputes which rows the
    // active criterion hides (#3946) — with a criterion active, the cursor outside the
    // filter, and a totals row on the table. The AutoFilter covers the table's header
    // and data, as a saved file has it; the totals row sits below it.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["ID", "Group", "Amount"], ["R01", "Keep", 30], ["R02", "Hide", 10], ["R03", "Keep", 40], ["R04", "Hide", 20], ["R05", "Keep", 5]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:C6", "header": true, "name": "Orders"})).unwrap();
    s.execute("table.totalRow", json!({"table": "Orders", "on": true})).unwrap();
    s.execute("data.filter", json!({"range": "A1:C6"})).unwrap();
    // An active criterion: only "Keep" rows show. Rows are 0-based, so R02 (2) and R04 (4)
    // are the hidden ones before the sort.
    let r = s.execute("data.filterBy", json!({"column": "B", "values": ["Keep"]})).unwrap();
    assert_eq!(r["hiddenRows"], json!(2));
    assert_eq!(hidden_rows(&s), vec![2, 4]);
    let totals_a = column_text(&s, "A", 7..=7);
    let totals_c = column_text(&s, "C", 7..=7);
    // The cursor sits outside the filter when the drop-down's sort is invoked.
    s.execute("selection.set", json!({"range": "J16"})).unwrap();
    s.execute("data.sortAscending", json!({"column": "C", "filter": true})).unwrap();
    // The filter's own range sorted by Amount, whole rows together: header on top, the
    // totals row untouched at the bottom.
    assert_eq!(column_text(&s, "A", 1..=6), ["ID", "R05", "R02", "R04", "R01", "R03"]);
    assert_eq!(column_text(&s, "B", 2..=6), ["Keep", "Hide", "Hide", "Keep", "Keep"]);
    assert_eq!(column_text(&s, "C", 2..=6), ["5", "10", "20", "30", "40"]);
    assert_eq!(column_text(&s, "A", 7..=7), totals_a);
    assert_eq!(column_text(&s, "C", 7..=7), totals_c);
    // The hidden rows were recomputed against the sorted values, not left at the positions
    // they held before it: R04 moved up to 0-based row 3 and is hidden there, and 0-based
    // row 4, hidden before the sort, now holds R01 and shows.
    assert_eq!(hidden_rows(&s), vec![2, 3]);
    // Row by row: a data row is hidden exactly when its Group fails the criterion.
    let sh = s.doc().unwrap().wb.active().unwrap();
    for r in 1..=5u32 {
        let keep = sh.value(CellRef::new(r, 1)) == Value::from("Keep");
        let hidden = sh.rows.get(&r).is_some_and(|row| row.hidden);
        assert_eq!(hidden, !keep, "row {r} must follow the criterion after the sort");
    }
    // As in Excel, the active cell does not move.
    assert_eq!(s.doc().unwrap().selection.active, CellRef::parse("J16").unwrap());
}

#[test]
fn filter_menu_sort_from_a_second_table_sorts_that_table_not_the_sheet_filter() {
    let mut s = Session::new();
    s.new_workbook();
    // A filtered block at the top of the sheet, and a separate table below it whose header
    // cells carry their own filter buttons.
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["z", 9], ["y", 8], ["x", 7]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B4"})).unwrap();
    s.execute("range.setValues", json!({"range": "A7", "values": [["Item", "Qty"], ["b", 2], ["a", 1], ["c", 3]]})).unwrap();
    let made = s.execute("home.formatAsTable", json!({"range": "A7:B10"})).unwrap();
    let tname = made["table"].as_str().unwrap().to_string();
    s.execute("table.totalRow", json!({"table": tname, "on": true})).unwrap();
    // The table now spans A7:B11 with a totals row at the bottom; its filter menu names that
    // range (`tableRange`), as the menu knows which table header opened it.
    let totals_row = column_text(&s, "A", 11..=11);
    s.execute("selection.set", json!({"range": "J16"})).unwrap();
    s.execute("data.sortAscending", json!({"column": "A", "filter": true, "tableRange": "A7:B11"})).unwrap();
    // The clicked table sorted — its header stays on top and its totals row at the bottom —
    // and the sheet's filtered block is untouched.
    assert_eq!(column_text(&s, "A", 7..=10), ["Item", "a", "b", "c"]);
    assert_eq!(column_text(&s, "A", 11..=11), totals_row);
    assert_eq!(column_text(&s, "A", 1..=4), ["Name", "z", "y", "x"]);
    // A `tableRange` naming no table on the sheet is refused and changes nothing.
    let undo_before = s.doc().unwrap().undo.len();
    assert!(s.execute("data.sortAscending", json!({"column": "A", "filter": true, "tableRange": "A20:B22"})).is_err());
    assert_eq!(s.doc().unwrap().undo.len(), undo_before);
    // A `tableRange` of the wrong JSON type is refused too: it must not be read as
    // "no table named" and fall back to sorting the sheet's AutoFilter.
    for wrong in [json!(42), json!(null), json!(true)] {
        let undo_before = s.doc().unwrap().undo.len();
        assert!(
            s.execute("data.sortAscending", json!({"column": "A", "filter": true, "tableRange": wrong})).is_err(),
            "tableRange {wrong} must be refused"
        );
        assert_eq!(s.doc().unwrap().undo.len(), undo_before);
        assert_eq!(column_text(&s, "A", 1..=4), ["Name", "z", "y", "x"], "the filtered block must not move");
        assert_eq!(column_text(&s, "A", 7..=10), ["Item", "a", "b", "c"], "the table must not move");
        assert_eq!(column_text(&s, "A", 11..=11), totals_row);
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
