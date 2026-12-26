use super::*;

#[test]
fn go_to_special_filters_constants_and_formulas_by_value_type() {
    let mut s = Session::new();
    s.new_workbook();
    for (cell, input) in [
        ("A1", "17"),
        ("A2", "hello"),
        ("A3", "TRUE"),
        ("A4", "#N/A"),
        ("B1", "=17"),
        ("B2", "=\"hello\""),
        ("B3", "=TRUE()"),
        ("B4", "=NA()"),
        ("B5", "=\"\""),
    ] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    for (kind, types, expected, count) in [
        ("constants", json!(["numbers"]), "A1", 1),
        ("constants", json!(["text"]), "A2", 1),
        ("constants", json!(["logicals", "errors"]), "A3:A4", 2),
        ("formulas", json!(["numbers", "errors"]), "B1,B4", 2),
        ("formulas", json!(["logicals"]), "B3", 1),
        ("formulas", json!(["text", "text"]), "B2,B5", 2),
        ("constants", Json::Null, "A1:A4", 4),
        ("formulas", Json::Null, "B1:B5", 5),
        ("numbers", Json::Null, "A1,B1", 2),
        ("text", Json::Null, "A2,B2,B5", 3),
        ("errors", Json::Null, "A4,B4", 2),
        ("blanks", Json::Null, "A5,C1:C5", 6),
    ] {
        s.execute("selection.set", json!({"range": "A1:C5"})).unwrap();
        let mut params = json!({"kind": kind});
        if !types.is_null() {
            params["valueTypes"] = types;
        }
        assert_eq!(s.execute("edit.goToSpecial", params).unwrap(), json!({"selection": expected, "count": count}), "{kind}",);
    }

    s.execute("selection.set", json!({"range":"A1:C5"})).unwrap();
    let selection = s.doc().unwrap().selection.a1();
    for (kind, value_types, message) in [
        ("constants", json!([]), "No cells were found"),
        ("formulas", json!("numbers"), "must be an array"),
        ("formulas", json!(["blanks"]), "entries must be"),
        ("text", json!(["text"]), "only to constants or formulas"),
    ] {
        let error = s.execute("edit.goToSpecial", json!({"kind":kind, "valueTypes":value_types})).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        assert_eq!(s.doc().unwrap().selection.a1(), selection);
    }
}

#[test]
fn go_to_special_all_four_types_include_blank_formula_results_like_omission() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:C3", "values": [["a", "x", 1], ["b", "x", 2], ["a", "y", 3]]})).unwrap();
    for (cell, input) in [("K1", "=PIVOTBY(A1:A3,B1:B3,C1:C3,LAMBDA(x,SUM(x)))"), ("K8", "=17"), ("K9", "=\"\"")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    let sheet = s.doc().unwrap().wb.active().unwrap();
    let blank = CellRef::parse("K1").unwrap();
    assert!(sheet.cell(blank).unwrap().formula.is_some());
    assert_eq!(sheet.value(blank), Value::Empty);

    let scope = json!({"range": "K1:K9"});
    s.execute("selection.set", scope.clone()).unwrap();
    let omitted = s.execute("edit.goToSpecial", json!({"kind": "formulas"})).unwrap();
    assert_eq!(omitted, json!({"selection": "K1,K8:K9", "count": 3}));

    s.execute("selection.set", scope.clone()).unwrap();
    let all = json!({"kind": "formulas", "valueTypes": ["errors", "numbers", "text", "logicals"]});
    assert_eq!(s.execute("edit.goToSpecial", all).unwrap(), omitted);

    s.execute("selection.set", scope.clone()).unwrap();
    assert_eq!(s.execute("edit.goToSpecial", json!({"kind": "formulas", "valueTypes": ["text"]})).unwrap(), json!({"selection": "K9", "count": 1}));

    s.execute("selection.set", scope).unwrap();
    let selection = s.doc().unwrap().selection.clone();
    let error = s.execute("edit.goToSpecial", json!({"kind": "formulas", "valueTypes": []})).unwrap_err();
    assert!(error.to_string().contains("No cells were found."), "{error}");
    assert_eq!(s.doc().unwrap().selection, selection);

    assert_eq!(s.execute("edit.goToSpecial", json!({"kind": "formulas", "valueTypes": null})).unwrap(), omitted);
    s.execute("selection.set", json!({"range": "K1:K9"})).unwrap();
    assert!(s.execute("edit.goToSpecial", json!({"kind": "blanks", "valueTypes": null})).is_ok());
}

#[test]
fn markdown_copy_preserves_table_shape_and_workbook_history() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "parse": false, "values": [["Name|Role", "Notes"], ["Ada", "first\r\nsecond\nthird\rfourth"], ["Eli", null]]}),
    )
    .unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "unrelated edit"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B3"})).unwrap();
    let regular = s.execute("edit.copy", json!({"html": true})).unwrap();
    let history = s.execute("history.list", json!({})).unwrap();

    let markdown = s.execute("edit.copyMarkdown", json!({})).unwrap();
    assert_eq!(
        markdown,
        json!({"range": "A1:B3", "text": "| Name\\|Role | Notes |\n| --- | --- |\n| Ada | first<br>second<br>third<br>fourth |\n| Eli |  |\n"})
    );
    for (range, expected) in [("A1:B1", "| Name\\|Role | Notes |\n| --- | --- |\n"), ("A1:A3", "| Name\\|Role |\n| --- |\n| Ada |\n| Eli |\n")] {
        assert_eq!(s.execute("edit.copyMarkdown", json!({"range": range})).unwrap()["text"], expected);
    }
    assert_eq!(s.clipboard.as_ref().unwrap().text, regular["text"].as_str().unwrap());
    assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
    assert_eq!(s.execute("edit.copy", json!({"html": true})).unwrap(), regular);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.execute("cell.get", json!({"cell": "D1"})).unwrap()["value"].is_null());
    s.execute("home.hideRows", json!({"rows": "1:1"})).unwrap();
    let visible = s.execute("edit.copyMarkdown", json!({"range": "A1:A3"})).unwrap();
    assert_eq!(visible["text"], "| Ada |\n| --- |\n| Eli |\n");
}

#[test]
fn markdown_copy_requires_one_range_and_refuses_truncation() {
    let mut s = Session::new();
    s.new_workbook();
    let err = s.execute("edit.copyMarkdown", json!({"range": "A1,C3"})).unwrap_err();
    assert!(err.to_string().contains("Select one range"));
    let err = s.execute("edit.copyMarkdown", json!({"range": "A1:RC10000"})).unwrap_err();
    assert!(err.to_string().contains("too large"));
}

/// Sheet1 and Sheet2 with a workbook range name, a name scoped to each sheet, a constant, a
/// formula and a hidden name.
fn go_to_workbook() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    s.execute("selection.set", json!({"sheet": 0})).unwrap();
    let define = |s: &mut Session, name: &str, refers: &str, scope: &str| {
        s.execute("formulas.defineName", json!({"name": name, "refersTo": refers, "scope": scope})).unwrap();
    };
    define(&mut s, "Price", "=Sheet1!$B$2:$B$5", "Workbook");
    define(&mut s, "type", "=Sheet1!$D$2:$D$5", "Workbook");
    define(&mut s, "Areas", "=Sheet1!$A$1,Sheet1!$C$3:$C$4", "Workbook");
    define(&mut s, "Local", "=Sheet2!$C$3", "Sheet2");
    define(&mut s, "Own", "=Sheet1!$E$1", "Sheet1");
    define(&mut s, "Rate", "=0.07", "Workbook");
    define(&mut s, "Total", "=SUM(Sheet1!$B$2:$B$5)", "Workbook");
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.names_mut().push(gridcraft_model::DefinedName {
        name: "Secret".into(),
        scope: None,
        formula: "Sheet1!$Z$9".into(),
        comment: String::new(),
        hidden: true,
    });
    s
}

/// "The Go to popup window shows named ranges on every worksheet in your workbook." Names
/// that are not ranges, and hidden names, are not listed.
#[test]
fn go_to_lists_the_named_ranges_of_every_sheet() {
    let mut s = go_to_workbook();
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    assert_eq!(list["names"], json!(["Areas", "Own", "Price", "Sheet2!Local", "type"]), "{list}");
    assert_eq!(list["recent"], json!([]), "{list}");
    // Seen from Sheet2, its own name is bare and Sheet1's is qualified.
    s.execute("selection.set", json!({"sheet": 1})).unwrap();
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    assert_eq!(list["names"], json!(["Areas", "Local", "Price", "Sheet1!Own", "type"]), "{list}");
}

/// Thousands of names that alias other names are listed with one lookup per alias, not a scan of
/// every name for each; aliases resolve through the chain like a single name does.
#[test]
fn go_to_lists_many_aliases_and_follows_them() {
    let mut s = go_to_workbook();
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let alias = |name: String, formula: String| gridcraft_model::DefinedName { name, scope: None, formula, comment: String::new(), hidden: false };
    wb.names_mut().push(alias("Chain0".into(), "Areas".into()));
    wb.names_mut().extend((1..20_000).map(|i| alias(format!("Chain{i}"), format!("Chain{},price", i - 1))));
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    let names: Vec<&str> = list["names"].as_array().unwrap().iter().filter_map(|n| n.as_str()).collect();
    // Chain0..Chain6 are within the name depth Go To follows; longer chains are not ranges.
    for i in 0..7 {
        assert!(names.contains(&format!("Chain{i}").as_str()), "Chain{i} in {names:?}");
    }
    assert!(!names.contains(&"Chain7"), "{names:?}");
    let out = s.execute("edit.goTo", json!({"reference": "chain1"})).unwrap();
    assert_eq!(out["selection"], "A1,C3:C4,B2:B5", "{out}");
}

#[test]
fn go_to_a_name_scoped_to_another_sheet_goes_to_that_sheet() {
    let mut s = go_to_workbook();
    let out = s.execute("edit.goTo", json!({"reference": "Sheet2!Local"})).unwrap();
    assert_eq!(out["selection"], "C3", "{out}");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 1);
    // A name of several areas selects all of them.
    let out = s.execute("edit.goTo", json!({"reference": "Areas"})).unwrap();
    assert_eq!(out["selection"], "A1,C3:C4", "{out}");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
}

/// A name matches in any case and any script, as a formula matches it.
#[test]
fn go_to_matches_a_sheet_name_in_any_case() {
    let mut s = go_to_workbook();
    s.execute("formulas.defineName", json!({"name": "Größe", "refersTo": "=Sheet2!$D$4", "scope": "Sheet2"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "GRÖSSE", "refersTo": "=Sheet1!$F$6", "scope": "Workbook"})).unwrap();
    let out = s.execute("edit.goTo", json!({"reference": "Sheet2!GRÖSSE"})).unwrap();
    assert_eq!(out["selection"], "D4", "{out}");
    // Seen from Sheet2, its own name hides the workbook name it shares.
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    assert_eq!(list["names"], json!(["Areas", "Größe", "Local", "Price", "Sheet1!Own", "type"]), "{list}");
}

/// "You can enter multiple named ranges or cell references in the Reference box. Separating
/// each with a comma ... Excel will highlight all the ranges."
#[test]
fn go_to_selects_every_reference_and_name_in_a_list() {
    let mut s = go_to_workbook();
    let out = s.execute("edit.goTo", json!({"reference": "B14:C22,F19:G30,H21:H29"})).unwrap();
    assert_eq!(out["selection"], "B14:C22,F19:G30,H21:H29", "{out}");
    let out = s.execute("edit.goTo", json!({"reference": "Price, Type"})).unwrap();
    assert_eq!(out["selection"], "B2:B5,D2:D5", "{out}");
    let out = s.execute("edit.goTo", json!({"reference": "Sheet2!$A$1,Sheet2!B2"})).unwrap();
    assert_eq!(out["selection"], "A1,B2", "{out}");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 1);
    // Areas on two sheets, and a part that is not a reference, leave the selection alone.
    for bad in ["A1,Sheet1!B2", "A1,Rate", "A1,", "Total"] {
        assert!(s.execute("edit.goTo", json!({"reference": bad})).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().selection.a1(), "A1,B2", "{bad}");
    }
}

#[test]
fn go_to_reads_the_parts_of_a_long_reference_one_at_a_time() {
    let mut parts = reference_parts("A1, 'Q1, Q2'!B2,SUM(C3,D4)");
    assert_eq!(parts.next(), Some("A1"));
    assert_eq!(parts.next(), Some("'Q1, Q2'!B2"));
    assert_eq!(parts.next(), Some("SUM(C3,D4)"));
    assert_eq!(parts.next(), None);
    assert_eq!(reference_parts("").collect::<Vec<_>>(), vec![""]);
    let mut s = go_to_workbook();
    let err = s.execute("edit.goTo", json!({"reference": "A1,".repeat(GO_TO_MAX_AREAS + 1)})).unwrap_err();
    assert!(err.to_string().contains("at most"), "{err}");
    let bad = format!("Total{}", ",".repeat(1_000_000));
    assert!(s.execute("edit.goTo", json!({"reference": bad})).is_err());
}

/// "The Go to box keeps track of ranges as you enter them, and you can return to any of them."
#[test]
fn go_to_keeps_the_references_entered_newest_first() {
    let mut s = go_to_workbook();
    s.execute("edit.goTo", json!({"reference": "B14:C22,F19:G30", "record": true})).unwrap();
    s.execute("edit.goTo", json!({"reference": "Sheet2!A5", "record": true})).unwrap();
    // Names are listed already; a call without `record` (the Name Box) is not kept.
    s.execute("edit.goTo", json!({"reference": "Price", "record": true})).unwrap();
    s.execute("edit.goTo", json!({"reference": "Z9"})).unwrap();
    s.execute("edit.goTo", json!({"reference": "b14:c22,f19:g30", "record": true})).unwrap();
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    assert_eq!(list["recent"], json!(["Sheet1!B14:C22,Sheet1!F19:G30", "Sheet2!A5"]), "{list}");
    // Going back from Sheet2 to a recent reference returns to its sheet.
    s.execute("selection.set", json!({"sheet": 1})).unwrap();
    let out = s.execute("edit.goTo", json!({"reference": "Sheet1!B14:C22,Sheet1!F19:G30", "record": true})).unwrap();
    assert_eq!(out["selection"], "B14:C22,F19:G30", "{out}");
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    for i in 0..GO_TO_RECENT + 2 {
        s.execute("edit.goTo", json!({"reference": format!("A{}", i + 1), "record": true})).unwrap();
    }
    let list = s.execute("edit.goTo", json!({"list": true})).unwrap();
    assert_eq!(list["recent"].as_array().map(Vec::len), Some(GO_TO_RECENT), "{list}");
    assert_eq!(list["recent"][0], format!("Sheet1!A{}", GO_TO_RECENT + 2), "{list}");
}

#[test]
fn cell_set_cuts_text_to_32767_characters() {
    // Excel cuts a 40,000-character entry to 32,767; a formula is left alone.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "é".repeat(40_000)})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "=LEN(A1)"})).unwrap();
    // An apostrophe prefix isn't text, and a text-formatted cell takes `=` as text.
    s.execute("cell.set", json!({"cell": "B1", "input": format!("'{}", "x".repeat(40_000))})).unwrap();
    s.execute("home.numberFormat", json!({"range": "C1", "code": "@"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": format!("={}", "x".repeat(40_000))})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["value"].clone();
    for at in ["B1", "C1"] {
        assert_eq!(get(&mut s, at).as_str().map(|t| t.chars().count()), Some(32_767), "{at}");
    }
    assert_eq!(get(&mut s, "A1").as_str().map(|t| t.chars().count()), Some(32_767));
    assert_eq!(get(&mut s, "A2"), json!(32767.0));
    s.execute("cell.set", json!({"cell": "D1", "input": "😀".repeat(16_384)})).unwrap();
    assert_eq!(get(&mut s, "D1").as_str().map(|t| t.encode_utf16().count()), Some(32_766));
}

#[test]
fn cell_set_takes_numbers_for_input_and_value() {
    // #697: a JSON number for `input` used to clear the cell instead of entering it.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": 123.5})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "value": 77})).unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": true})).unwrap();
    s.execute("cell.set", json!({"cell": "A4", "input": "=A1+A2"})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], json!(123.5));
    assert_eq!(get(&mut s, "A2")["value"], json!(77.0));
    assert_eq!(get(&mut s, "A3")["value"], json!(true));
    assert_eq!(get(&mut s, "A4")["value"], json!(200.5));
    assert!(s.execute("cell.set", json!({"cell": "A5"})).is_err());
}

/// Every string in `values` went through typed input, read with en-US rules, in silence: a
/// caller sending "05.04.2026" from a dd.mm.yyyy export stored 4 May, "2.500" became 2.5 and
/// "4.25 %" became a percentage (#2255). `parse: false` stores a string as the text it is.
#[test]
fn set_values_can_store_strings_as_the_text_they_are() {
    let mut s = Session::new();
    s.new_workbook();
    let strings = ["05.04.2026", "02/11/2026", "2.500", "4.25 %", "=1+1", "'keep"];
    let row: Vec<Json> = strings.iter().map(|v| json!(v)).collect();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();

    // The default is unchanged: the dates swap, the thousands separator is a decimal point.
    s.execute("range.setValues", json!({"range": "A1", "values": [row.clone()]})).unwrap();
    assert_eq!(get(&mut s, "A1")["text"], "5/4/2026", "dd.mm.yyyy read as mm.dd.yyyy");
    assert_eq!(get(&mut s, "C1")["value"], json!(2.5), "\"2.500\" read as a decimal");
    assert_eq!(get(&mut s, "D1")["value"], json!(0.0425), "\"4.25 %\" read as a percentage");

    // With `parse: false` each string is the text it was given, and a formula is still a
    // formula.
    s.execute("range.setValues", json!({"range": "A3", "parse": false, "values": [row.clone()]})).unwrap();
    for (i, want) in strings.iter().enumerate() {
        let cell = format!("{}3", (b'A' + i as u8) as char);
        let got = get(&mut s, &cell);
        if *want == "=1+1" {
            assert_eq!(got["value"], json!(2.0), "{cell} is still a formula: {got}");
            assert_eq!(got["formula"], "=1+1", "{got}");
        } else {
            assert_eq!(got["value"], json!(*want), "{cell} is the text it was given: {got}");
            assert!(got["formula"].is_null(), "{cell} is not a formula: {got}");
        }
    }
    // Numbers and booleans are untouched either way.
    s.execute("range.setValues", json!({"range": "A5", "parse": false, "values": [[12.5, true, null]]})).unwrap();
    assert_eq!(get(&mut s, "A5")["value"], json!(12.5));
    assert_eq!(get(&mut s, "B5")["value"], json!(true));
    assert_eq!(get(&mut s, "C5")["text"], "");
    // `parse` is a flag, and anything else is a usage error rather than a quiet default.
    s.execute("range.setValues", json!({"range": "A7", "parse": true, "values": [["2.500"]]})).unwrap();
    assert_eq!(get(&mut s, "A7")["value"], json!(2.5));
    assert!(s.execute("range.setValues", json!({"range": "A8", "parse": "no", "values": [["x"]]})).is_err());
    assert!(s.execute("range.setValues", json!({"range": "A8", "parse": 0, "values": [["x"]]})).is_err());
    // A line break still turns on Wrap Text.
    s.execute("range.setValues", json!({"range": "A9", "parse": false, "values": [["one\ntwo"]]})).unwrap();
    // Text stored as given still stops at Excel's 32,767-character cell limit.
    let long = "x".repeat(40_000);
    s.execute("range.setValues", json!({"range": "A10", "parse": false, "values": [[long]]})).unwrap();
    let len = s.doc().unwrap().wb.active().unwrap().cell(CellRef::parse("A10").unwrap()).map(|c| c.value.as_text().map(|t| t.chars().count()));
    assert_eq!(len.flatten(), Some(32_767));
    s.execute("range.setValues", json!({"range": "B10", "parse": false, "values": [["😀".repeat(16_384)]]})).unwrap();
    let emoji_len =
        s.doc().unwrap().wb.active().unwrap().cell(CellRef::parse("B10").unwrap()).map(|c| c.value.as_text().map(|t| t.encode_utf16().count()));
    assert_eq!(emoji_len.flatten(), Some(32_766));
    assert_eq!(get(&mut s, "A9")["value"], json!("one\ntwo"));
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert!(d.wb.styles.get(sh.style_id(CellRef::parse("A9").unwrap())).align.wrap);
}

/// The result names the strings typed input read as something else, so a script notices without
/// reading the file back (#2255). A formula and a leading apostrophe are not conversions.
#[test]
fn set_values_reports_the_strings_typed_input_read() {
    let mut s = Session::new();
    s.new_workbook();
    let row = json!(["05.04.2026", "02/11/2026", "2.500", "4.25 %", "=1+1", "'keep"]);
    let r = s.execute("range.setValues", json!({"range": "A1", "values": [row.clone()]})).unwrap();
    assert_eq!(r["cells"], 6, "{r}");
    assert_eq!(r["convertedCount"], 4, "{r}");
    assert_eq!(r["converted"][0], json!({"cell": "A1", "input": "05.04.2026", "stored": "5/4/2026"}), "{r}");
    assert_eq!(r["converted"][1], json!({"cell": "B1", "input": "02/11/2026", "stored": "2/11/2026"}), "{r}");
    assert_eq!(r["converted"][2], json!({"cell": "C1", "input": "2.500", "stored": "2.5"}), "{r}");
    assert_eq!(r["converted"][3], json!({"cell": "D1", "input": "4.25 %", "stored": "4.25%"}), "{r}");
    // The report is a diagnostic, not a second copy of the data: a long input is cut.
    let long = s.execute("range.setValues", json!({"range": "J1", "values": [["9".repeat(100)]]})).unwrap();
    assert_eq!(long["convertedCount"], 1, "{long}");
    let input = long["converted"][0]["input"].as_str().unwrap_or_default();
    assert_eq!(input.chars().count(), 33, "32 characters and the ellipsis: {input}");
    assert!(input.ends_with('…'), "{input}");
    // Nothing is read with `parse: false`, so nothing is reported.
    let verbatim = s.execute("range.setValues", json!({"range": "A3", "parse": false, "values": [row]})).unwrap();
    assert_eq!(verbatim["convertedCount"], 0, "{verbatim}");
    assert_eq!(verbatim["converted"], json!([]), "{verbatim}");
}

/// An empty string clears the cell with `parse: false` too, as `null` and the default path do: a
/// script clearing cells with "" must not leave cells `COUNTA` counts.
#[test]
fn set_values_parse_false_clears_an_empty_string() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:B1", "values": [["keep", "keep"]]})).unwrap();
    s.execute("home.bold", json!({"range": "A1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "parse": false, "values": [["", ""]]})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["type"], "empty");
    assert_eq!(get(&mut s, "B1")["type"], "empty");
    let d = s.doc().unwrap();
    let sh = d.wb.sheet(0).unwrap();
    assert!(d.wb.styles.get(sh.style_id(CellRef::parse("A1").unwrap())).font.bold, "clearing with \"\" keeps the formatting");
    assert_eq!(s.execute("formulas.evaluate", json!({"formula": "=COUNTA(A1:B1)"})).unwrap(), json!(0.0));
}

/// The text `parse: false` stores is still text after the workbook is saved and reopened, and the
/// default's reading of a date survives as a date (#2255).
#[test]
fn set_values_text_survives_an_xlsx_roundtrip() {
    let mut s = Session::new();
    s.new_workbook();
    let values = json!([["05.04.2026", "2.500", "4.25 %", "=1+1", 3, true]]);
    s.execute("range.setValues", json!({"range": "A1", "parse": false, "values": values})).unwrap();
    s.execute("range.setValues", json!({"range": "A3", "values": [["05.04.2026"]]})).unwrap();
    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "book.xlsx").unwrap();
    let (wb, _) = crate::io::open_bytes("book.xlsx", &bytes).unwrap();
    let sh = wb.sheet(0).unwrap();
    for (col, want) in [(0, "05.04.2026"), (1, "2.500"), (2, "4.25 %")] {
        assert_eq!(sh.value(CellRef::new(0, col)), Value::text(want), "column {col} is the text it was given");
    }
    assert_eq!(sh.value(CellRef::new(0, 3)), Value::number(2.0), "=1+1 is still a formula");
    assert_eq!(sh.value(CellRef::new(0, 4)), Value::number(3.0));
    assert_eq!(sh.value(CellRef::new(0, 5)), Value::Bool(true));
    // The default read the date, and the file keeps it as one.
    let at = CellRef::new(2, 0);
    assert_eq!(crate::display::cell_text(&wb, sh, at), "5/4/2026");
    assert_eq!(wb.styles.get(sh.style_id(at)).num_fmt.as_str(), "m/d/yyyy");
}

#[test]
fn legacy_array_entry() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "B2", "values": [[1], [2]]})).unwrap();
    s.execute("cell.set", json!({"cell": "C4", "input": "old"})).unwrap();
    s.execute("selection.set", json!({"range": "C2:C4"})).unwrap();
    s.execute("cell.set", json!({"cell": "C2", "input": "=B2:B3*2", "array": true})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "C3")["value"], json!(4.0));
    // Past the result Excel shows #N/A; the old content of the range is replaced.
    assert_eq!(get(&mut s, "C4")["text"], "#N/A");
    let bar = s.doc().unwrap().wb.active().unwrap().cell(CellRef::parse("C2").unwrap()).map(|c| c.bar_text());
    assert_eq!(bar.as_deref(), Some("{=B2:B3*2}"));
}

#[test]
fn an_array_entered_outside_the_selection_covers_only_its_cell() {
    // Found by the command-sequence fuzzer: the array took the selection's range even with
    // `cell` elsewhere (or on another sheet), so its formula sat outside its own range and the
    // selected cells were wiped.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "K20", "input": "keep"})).unwrap();
    s.execute("selection.set", json!({"range": "K20:K22"})).unwrap();
    s.execute("cell.set", json!({"cell": "H5", "input": "=1+1", "array": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    let f = sh.cell(CellRef::parse("H5").unwrap()).and_then(|c| c.formula.clone()).unwrap();
    assert_eq!(f.array, Some(RangeRef::parse("H5").unwrap()));
    assert_eq!(sh.value(CellRef::parse("K20").unwrap()), Value::text("keep"));
}

/// The value a full recalculation from scratch gives `a1` on the active sheet.
fn fully_recalculated(s: &Session, a1: &str) -> Value {
    let mut fresh = (*s.doc().unwrap().wb).clone();
    gridcraft_calc::Calc::new().recalc_all(&mut fresh);
    fresh.active().unwrap().value(CellRef::parse(a1).unwrap())
}

#[test]
fn array_entering_a_constant_recalculates_readers_of_the_cells_it_fills() {
    // Found by the command-sequence fuzzer (seeds 4, 1213): only the array's first cell was
    // marked changed, so formulas reading the cells it cleared kept their old values.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[5, 6, "=B1+1"]]})).unwrap();
    s.execute("selection.set", json!({"active": "A1", "range": "A1:B1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "7", "array": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    // Excel fills both cells with the constant and forms no array.
    for a in ["A1", "B1"] {
        let c = sh.cell(CellRef::parse(a).unwrap()).unwrap();
        assert_eq!(c.value, Value::number(7.0));
        assert!(c.formula.is_none());
    }
    assert_eq!(sh.value(CellRef::parse("C1").unwrap()), Value::number(8.0));

    // The fuzzer's minimal repro on the budget sample.
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "budget"})).unwrap();
    s.execute("selection.set", json!({"active": "C5", "range": "C5:D5"})).unwrap();
    s.execute("cell.set", json!({"array": true, "cell": "C5", "input": "7"})).unwrap();
    let in_memory = s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("D15").unwrap());
    assert_eq!(in_memory, fully_recalculated(&s, "D15"));
}

#[test]
fn array_entering_a_constant_grows_an_autofilter_below_it() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:B3", "values": [["Name", "Qty"], ["a", 1], ["b", 2]]})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B3"})).unwrap();
    s.execute("selection.set", json!({"range": "A4:A5"})).unwrap();
    s.execute("cell.set", json!({"cell": "A4", "input": "new", "array": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.autofilter.as_ref().map(|f| f.range.a1()), Some("A1:B5".to_string()));
}

#[test]
fn current_array_selects_the_legacy_range_containing_the_active_cell() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "C1:C3"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "=SEQUENCE(3,1,20,20)", "array": true})).unwrap();
    s.execute("cell.set", json!({"cell": "E1", "input": "=SEQUENCE(3,1,20,20)"})).unwrap();
    s.execute("cell.set", json!({"cell": "H5", "input": "Outside"})).unwrap();
    let book = s.execute("document.inspect", json!({})).unwrap();
    for cell in ["C1", "C2", "C3"] {
        s.execute("selection.set", json!({"cell": cell})).unwrap();
        let selected = s.execute("edit.goToSpecial", json!({"kind": "currentArray"})).unwrap();
        assert_eq!(selected["selection"], "C1:C3");
        assert_eq!(selected["active"], cell);
    }
    let values = s.execute("sheet.read", json!({"range": "C1:E3"})).unwrap();
    assert_eq!(values["values"], json!([[20.0, null, 20.0], [40.0, null, 40.0], [60.0, null, 60.0]]));
    for active in ["E1", "E2", "H5"] {
        // Even when another area overlaps the array, lookup starts from the active cell.
        s.execute("selection.set", json!({"range": format!("C1:C3,{active}"), "active": active})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        let err = s.execute("edit.goToSpecial", json!({"kind": "currentArray"})).unwrap_err();
        assert_eq!(err.to_string(), "No cells were found.");
        assert_eq!(s.doc().unwrap().selection, before);
    }
    let after = s.execute("document.inspect", json!({})).unwrap();
    for key in ["dirty", "undo", "redo"] {
        assert_eq!(book[key], after[key]);
    }
}

#[test]
fn current_array_selects_the_realized_legacy_spill_when_an_overlap_is_blocked() {
    use gridcraft_model::{Cell, Formula, Workbook};

    let at = |name| CellRef::parse(name).unwrap();
    let mut wb = Workbook::new();
    let mut owner = Formula::new("=SEQUENCE(1,3,10,10)");
    owner.array = RangeRef::parse("B2:D2");
    wb.sheet_mut(0).unwrap().cells.set(at("B2"), Cell::formula(owner));
    // Establish B2's spill first, as in a workbook that already showed this array.
    gridcraft_calc::Calc::new().recalc_all(&mut wb);
    let mut blocked = Formula::new("=SEQUENCE(3,1,100,100)");
    blocked.array = RangeRef::parse("C1:C3");
    wb.sheet_mut(0).unwrap().cells.set(at("C1"), Cell::formula(blocked));

    let mut s = Session::new();
    s.add_document(crate::DocState::new(wb, None, "Overlap".into(), crate::Trust::FromFile));
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(at("C1")), Value::Error(gridcraft_core::CellError::Spill));
    assert_eq!(sh.value(at("C2")), Value::number(20.0));
    assert_eq!(sh.spill_anchor(at("C2")), Some(at("B2")));
    assert!(!sh.spill_ranges.contains_key(&at("C1")));
    s.execute("selection.set", json!({"cell": "C2"})).unwrap();
    let result = s.execute("edit.goToSpecial", json!({"kind": "currentArray"})).unwrap();
    assert_eq!(result["selection"], "B2:D2");
    assert_eq!(result["active"], "C2");
}

#[test]
fn current_array_ignores_malformed_anchor_metadata_and_keeps_a_single_cell_array() {
    use gridcraft_model::{Cell, Formula, Workbook};

    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for (cell, range) in [("A1", "B1:B2"), ("E1", "E1")] {
        let mut formula = Formula::new("=2+3");
        formula.array = RangeRef::parse(range);
        sh.cells.set(CellRef::parse(cell).unwrap(), Cell::formula(formula));
    }

    let mut s = Session::new();
    s.add_document(crate::DocState::new(wb, None, "Misanchored".into(), crate::Trust::FromFile));
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.spill_anchor(CellRef::parse("A2").unwrap()), CellRef::parse("A1"));
    for active in ["A1", "A2", "B1"] {
        s.execute("selection.set", json!({"range": format!("{active},H5"), "active": active})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        let err = s.execute("edit.goToSpecial", json!({"kind": "currentArray"})).unwrap_err();
        assert_eq!(err.to_string(), "No cells were found.");
        assert_eq!(s.doc().unwrap().selection, before);
    }
    s.execute("selection.set", json!({"cell": "E1"})).unwrap();
    let result = s.execute("edit.goToSpecial", json!({"kind": "currentArray"})).unwrap();
    assert_eq!(result["selection"], "E1");
    assert_eq!(result["active"], "E1");
}

#[test]
fn array_entering_a_formula_fills_every_cell_as_an_array() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A2", "input": "5"})).unwrap();
    for (input, want) in [("=1", 1.0), ("=A2", 5.0)] {
        s.execute("selection.set", json!({"active": "A1", "range": "A1:B1"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": input, "array": true})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        for a in ["A1", "B1"] {
            assert_eq!(sh.value(CellRef::parse(a).unwrap()), Value::number(want), "{input} {a}");
        }
        let f = sh.cell(CellRef::parse("A1").unwrap()).and_then(|c| c.formula.clone()).unwrap();
        assert_eq!(f.array, Some(RangeRef::parse("A1:B1").unwrap()));
    }
}

#[test]
fn readers_of_an_empty_array_result_cell_see_its_result() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "D1", "input": "=B1+1"})).unwrap();
    s.execute("selection.set", json!({"active": "A1", "range": "A1:B1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "=5", "array": true})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("D1").unwrap()), Value::number(6.0));
    assert_eq!(fully_recalculated(&s, "D1"), Value::number(6.0));
}

#[test]
fn a_whole_column_constant_fills_its_whole_area() {
    // The loop stopped after a million addresses, so cells further down the column kept
    // their old content (and their readers weren't recalculated).
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "D1048000", "input": "41"})).unwrap();
    s.execute("cell.set", json!({"cell": "F1", "input": "=D1048000+1"})).unwrap();
    s.execute("selection.set", json!({"active": "D1", "range": "D:D"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "1", "array": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("D1048000").unwrap()), Value::number(1.0));
    assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::number(2.0));
    assert_eq!(fully_recalculated(&s, "F1"), Value::number(2.0));
}

#[test]
fn clearing_more_than_a_million_cells_recalculates_readers_of_all_of_them() {
    // Clear marked only the first million addresses of the range as changed, so formulas
    // reading a cleared cell further down kept its old value.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "D1", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1048000", "input": "41"})).unwrap();
    s.execute("cell.set", json!({"cell": "F1", "input": "=D1048000+1"})).unwrap();
    s.execute("edit.clearContents", json!({"range": "D:D"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("D1048000").unwrap()), Value::Empty);
    assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::number(1.0));
}

#[test]
fn clearing_a_spill_recalculates_readers_of_its_spilled_cells() {
    // Clear marks only the cells the sheet holds; a spill's other cells go with its anchor.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=SEQUENCE(5)"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "=A3+1"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("C1").unwrap()), Value::number(4.0));
    s.execute("edit.clearContents", json!({"range": "A1:A5"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("C1").unwrap()), Value::number(1.0));
    assert_eq!(fully_recalculated(&s, "C1"), Value::number(1.0));
}

#[test]
fn readers_of_an_array_formulas_cells_see_its_results() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "B2", "values": [[1], [2]]})).unwrap();
    s.execute("cell.set", json!({"cell": "C3", "input": "100"})).unwrap();
    s.execute("cell.set", json!({"cell": "E1", "input": "=C3+C4+1"})).unwrap();
    s.execute("selection.set", json!({"range": "C2:C4"})).unwrap();
    s.execute("cell.set", json!({"cell": "C2", "input": "=B2:B3*2", "array": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("E1").unwrap()), fully_recalculated(&s, "E1"));
}

#[test]
fn wildcards() {
    assert!(wildcard("hello", "h*o"));
    assert!(wildcard("hello", "h?llo"));
    assert!(!wildcard("hello", "h?lo"));
    assert!(wildcard("a*b", "a~*b"));
    assert!(!wildcard("axb", "a~*b"));
    assert!(wildcard("", "*"));
}

/// The backtracking matcher `wildcard` replaced, as the reference for its results.
fn wildcard_backtracking(text: &str, pat: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let mut p: Vec<(char, bool)> = Vec::new();
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        if c == '~' {
            if let Some(n) = it.next() {
                p.push((n, true));
            }
        } else {
            p.push((c, false));
        }
    }
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == ('?', false) || (p[pi].0 == t[ti] && p[pi] != ('*', false))) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == ('*', false) {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == ('*', false) {
        pi += 1;
    }
    pi == p.len()
}

#[test]
fn wildcard_agrees_with_backtracking() {
    // Every text up to 5 characters over a small alphabet against every pattern up to 4 items.
    let alphabet = ['a', 'b', '*', '?', '~'];
    let all = |n: usize, chars: &[char]| -> Vec<String> {
        let mut out = vec![String::new()];
        let mut level = vec![String::new()];
        for _ in 0..n {
            level = level.iter().flat_map(|s| chars.iter().map(move |c| format!("{s}{c}"))).collect();
            out.extend(level.iter().cloned());
        }
        out
    };
    let texts = all(5, &['a', 'b', '*']);
    for pat in all(4, &alphabet) {
        for text in &texts {
            assert_eq!(wildcard(text, &pat), wildcard_backtracking(text, &pat), "{text:?} ~ {pat:?}");
        }
    }
    // Patterns longer than one 64-bit word.
    let long = format!("*{}*b?", "a".repeat(70));
    for text in [format!("x{}yb1", "a".repeat(70)), format!("{}b", "a".repeat(71)), "a".repeat(200)] {
        assert_eq!(wildcard(&text, &long), wildcard_backtracking(&text, &long), "{text}");
    }
}

#[test]
fn wildcard_with_many_distinct_literals_agrees_with_backtracking() {
    // 600 distinct characters in the pattern: more than the masks kept, so the rest are rebuilt.
    let chars: Vec<char> = (0x4E00u32..0x4E00 + 600).filter_map(char::from_u32).collect();
    let word: String = chars.iter().collect();
    let pat = format!("*{word}?{}", chars[3]);
    for text in [format!("x{word}yq{}", chars[3]), word.clone(), format!("{word}{word}"), chars.iter().rev().collect::<String>()] {
        assert_eq!(wildcard(&text, &pat), wildcard_backtracking(&text, &pat), "{} chars", text.chars().count());
    }
    assert!(wildcard(&format!("{word}zz{}", chars[3]).replace("zz", "z"), &pat));
}

#[test]
fn wildcard_keeps_masks_of_frequent_literals_past_the_cache_limit() {
    // 300 distinct characters come before the repeated `a`: past the cached masks, `a` (5,000 positions)
    // still has to be read from a kept mask, or it is rebuilt for each of the 20,000 `a` in the text.
    let rare: String = (0x4E00u32..0x4E00 + 300).filter_map(char::from_u32).collect();
    let pat = format!("*{rare}{}b", "a".repeat(5_000));
    let text = "a".repeat(20_000);
    assert!(!wildcard(&text, &pat));
    assert!(wildcard(&format!("{rare}{}b", "a".repeat(5_000)), &pat));
    assert!(!wildcard(&format!("{rare}{}", "a".repeat(5_000)), &pat));
}

#[test]
fn wildcard_on_long_repetitive_text_is_linear() {
    // The backtracking matcher compared about text × pattern characters here (10^8).
    let text = "a".repeat(20_000);
    let pat = format!("*{}b", "a".repeat(5_000));
    assert!(!wildcard(&text, &pat));
    assert!(wildcard(&format!("{text}b"), &pat));
}

#[test]
fn tsv() {
    assert_eq!(parse_tsv("a\tb\n1\t2\n"), vec![vec!["a", "b"], vec!["1", "2"]]);
    assert_eq!(parse_tsv("\"x\ty\"\tz"), vec![vec!["x\ty", "z"]]);
    assert_eq!(parse_tsv("\"he said \"\"hi\"\"\""), vec![vec!["he said \"hi\""]]);
    // #2225: a quote that doesn't close the field leaves it as written, as Excel pastes it.
    assert_eq!(parse_tsv("\"hi\" there\tx\n"), vec![vec!["\"hi\" there", "x"]]);
    assert_eq!(parse_tsv("say \"hi\"\n"), vec![vec!["say \"hi\""]]);
}

#[test]
fn paste_special_operations_keep_text_errors_and_formulas() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [["'123", "Total", "=NA()", "=B3*2", 5], [1, null, null, null, null], [null, 4, null, null, null]]}),
    )
    .unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], "123");
    s.execute("edit.copy", json!({"range": "A2"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:E1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "values", "operation": "multiply"})).unwrap();
    assert_eq!(get(&mut s, "A1")["value"], json!(123.0));
    assert_eq!(get(&mut s, "B1")["value"], "Total");
    assert_eq!(get(&mut s, "C1")["value"]["error"], "#N/A");
    assert_eq!(get(&mut s, "D1")["formula"], "=(B3*2)*1");
    assert_eq!(get(&mut s, "D1")["value"], json!(8.0));
    assert_eq!(get(&mut s, "E1")["value"], json!(5.0));
}

#[test]
fn cut_paste_that_overflows_the_grid_moves_nothing() {
    // #997: the source was emptied first and the cells that fell off the grid were skipped.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2]]})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    s.execute("edit.cut", json!({"range": "A1:A2"})).unwrap();
    // Transposed, the 2 rows become 2 columns and the second one is past XFD.
    assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true, "at": "XFD1"})).is_err());
    assert_eq!(get(&mut s, "A1")["value"], json!(1.0));
    assert_eq!(get(&mut s, "A2")["value"], json!(2.0));
    // Not transposed, the second row would be past the last row.
    assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "at": "A1048576"})).is_err());
    assert_eq!(get(&mut s, "A1")["value"], json!(1.0));
    assert_eq!(get(&mut s, "A2")["value"], json!(2.0));
    // Not transposed it still fits in column XFD.
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": "XFD1"})).unwrap();
    assert_eq!(get(&mut s, "XFD1")["value"], json!(1.0));
    assert_eq!(get(&mut s, "XFD2")["value"], json!(2.0));
}

#[test]
fn transposed_paste_turns_the_formula_with_the_cell_that_carries_it() {
    // #2450: the values moved but the formula kept the offset it had in the source column,
    // so it read the cell above instead of the cell to its left.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A3", "input": "2025-10-31"})).unwrap();
    s.execute("cell.set", json!({"cell": "A4", "input": "=A3+1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A3:A4"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true, "at": "C3"})).unwrap();
    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
    let date = get(&mut s, "C3")["value"].as_f64().expect("the date pastes as its serial");
    assert_eq!(date, get(&mut s, "A3")["value"].as_f64().unwrap());
    assert_eq!(get(&mut s, "D3")["formula"], "=C3+1", "the formula reads the cell to its left, as Excel's does");
    assert_eq!(get(&mut s, "D3")["value"].as_f64().unwrap(), date + 1.0, "and shows the day after it");
}

#[test]
fn transposed_paste_turns_every_kind_of_reference_the_way_excel_does() {
    // Observed from Excel 16: relative parts turn a quarter turn, a reference pinned with $
    // is left standing, and a whole column comes back as a range open to the sheet's edge.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["=B1+1"], ["=$B$1"], ["=SUM(B1:C3)"], ["=SUM(B:D)"]]})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:A4"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true, "at": "C10"})).unwrap();
    let formula = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["formula"].clone();
    assert_eq!(formula(&mut s, "C10"), "=C11+1");
    assert_eq!(formula(&mut s, "D10"), "=$B$1");
    assert_eq!(formula(&mut s, "E10"), "=SUM(C11:E12)");
    assert_eq!(formula(&mut s, "F10"), "=SUM($C11:$XFD13)");
}

#[test]
fn drag_and_drop_asks_before_replacing_data() {
    // #3136: dragging column B's border onto column A replaced A without asking.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:B3", "values": [["Apple", "Kiwi"], ["Pear", "Plum"], ["Fig", "Lime"]]})).unwrap();
    s.execute("edit.copy", json!({"range": "D9"})).unwrap();
    let text = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["input"].clone();
    let r = s.execute("range.move", json!({"range": "B:B", "to": "A1"}));
    let Err(EngineError::Confirm(q)) = r else { panic!("{r:?}") };
    assert_eq!(q, "There's already data here. Do you want to replace it?");
    // Nothing moved, and the copy made before is still on the clipboard.
    assert_eq!(text(&mut s, "A1"), json!("Apple"));
    assert_eq!(text(&mut s, "B1"), json!("Kiwi"));
    assert!(s.clipboard.as_ref().is_some_and(|c| !c.cut && c.range.a1() == "D9"));
    // Confirmed, column B replaces column A.
    s.execute("range.move", json!({"range": "B:B", "to": "A1", "overwrite": true})).unwrap();
    assert_eq!(text(&mut s, "A1"), json!("Kiwi"));
    assert_eq!(text(&mut s, "A3"), json!("Lime"));
    assert_eq!(text(&mut s, "B1"), json!(""));
    // Onto empty cells, or overlapping only the moved cells themselves, nothing is asked.
    s.execute("range.move", json!({"range": "A1:A3", "to": "A2"})).unwrap();
    assert_eq!(text(&mut s, "A4"), json!("Lime"));
    s.execute("range.move", json!({"range": "A2:A4", "to": "C2"})).unwrap();
    assert_eq!(text(&mut s, "C2"), json!("Kiwi"));
    assert!(s.execute("range.move", json!({"range": "C2"})).is_err(), "`to` is required");
}

#[test]
fn drag_and_drop_asks_before_replacing_spilled_values() {
    // Cells showing a dynamic array's spilled values hold no cell of their own, but they are data.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=SEQUENCE(3)"})).unwrap();
    s.execute("range.setValues", json!({"range": "C2:C3", "values": [["Kiwi"], ["Plum"]]})).unwrap();
    let r = s.execute("range.move", json!({"range": "C2:C3", "to": "A2"}));
    let Err(EngineError::Confirm(q)) = r else { panic!("{r:?}") };
    assert_eq!(q, "There's already data here. Do you want to replace it?");
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(2, 2)), Value::text("Plum"));
    s.execute("range.move", json!({"range": "C2:C3", "to": "A2", "overwrite": true})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(1, 0)), Value::text("Kiwi"));
}

#[test]
fn drag_and_drop_on_another_sheet_stays_on_that_sheet() {
    // The move was checked on the range's sheet but pasted on the active one, replacing its data
    // without asking.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("range.setValues", json!({"range": "B1:B2", "values": [["Kiwi"], ["Plum"]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Keep"})).unwrap();
    s.execute("selection.set", json!({"range": "C5"})).unwrap();
    s.execute("range.move", json!({"range": "Two!B1:B2", "to": "A1"})).unwrap();
    // Sheet1 stays active with its own selection; the moved cells are on Two.
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(s.doc().unwrap().selection.a1(), "C5");
    let wb = &s.doc().unwrap().wb;
    let two = wb.sheet_index("Two").unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(0, 0)), Value::text("Keep"));
    assert_eq!(wb.sheet(two).unwrap().value(CellRef::new(0, 0)), Value::text("Kiwi"));
    assert_eq!(wb.sheet(two).unwrap().value(CellRef::new(1, 0)), Value::text("Plum"));
    assert_eq!(wb.sheet(two).unwrap().value(CellRef::new(0, 1)), Value::Empty);
}

#[test]
fn replace_refuses_text_that_would_grow_past_a_cell() {
    // 10,000 matches × a 1,000-character replacement would make a 10 MB cell (and a few such
    // cells gigabytes); the replacement is refused before that text is built.
    let mut s = Session::new();
    s.new_workbook();
    let long = "a".repeat(10_000);
    s.execute("range.setValues", json!({"range": "A1", "values": [[long.clone()], ["abc"]]})).unwrap();
    for case in [false, true] {
        let err = s.execute("edit.replace", json!({"what": "a", "with": "x".repeat(1_000), "matchCase": case})).expect_err("too long");
        assert!(err.to_string().contains("too long"), "{err}");
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["value"], json!(long));
        assert_eq!(s.execute("cell.get", json!({"cell": "A2"})).unwrap()["value"], json!("abc"));
    }
    // A replacement that stays within a cell's limit still happens.
    s.execute("edit.replace", json!({"what": "b", "with": "x".repeat(100)})).unwrap();
    assert_eq!(s.execute("cell.get", json!({"cell": "A2"})).unwrap()["value"], json!(format!("a{}c", "x".repeat(100))));
}

#[test]
fn replace_refuses_a_result_past_the_character_limit_though_it_fits_the_byte_limit() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["z"]]})).unwrap();
    for whole in [false, true] {
        let err = s.execute("edit.replace", json!({"what": "z", "with": "x".repeat(32_768), "wholeCell": whole})).expect_err("32,768 characters");
        assert!(err.to_string().contains("too long"), "{err}");
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["value"], json!("z"));
    }
    s.execute("edit.replace", json!({"what": "z", "with": "x".repeat(32_767)})).unwrap();
    assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["value"], json!("x".repeat(32_767)));
}

#[test]
fn bounded_replace_stops_at_its_limit() {
    use super::find::{replace_ci_within, replace_cs_within};
    assert_eq!(replace_cs_within("abab", "a", "xy", 6).as_deref(), Some("xybxyb"));
    assert_eq!(replace_cs_within("abab", "a", "xy", 5), None);
    assert_eq!(replace_ci_within("AbAb", "a", "xy", 6).as_deref(), Some("xybxyb"));
    assert_eq!(replace_ci_within("AbAb", "a", "xy", 5), None);
    assert_eq!(replace_cs_within("abc", "z", "", 3).as_deref(), Some("abc"));
    assert_eq!(replace_cs_within("abc", "z", "", 2), None);
}

#[test]
fn replace_case_insensitive() {
    assert_eq!(replace_ci("Apple apple APPLE", "apple", "pear"), "pear pear pear");
}

#[test]
fn replace_case_insensitive_keeps_text_when_folding_moves_boundaries() {
    // U+212A KELVIN SIGN folds to `k` (3→1 bytes) while U+0130 folds to `i` plus a
    // combining dot (2→3 bytes): the folded text is the same length but its byte positions
    // no longer line up with the original, and the old slicing dropped the tail.
    let mut s = Session::new();
    s.new_workbook();
    let text = "\u{212A}\u{0130}\u{0130}";
    s.execute("cell.set", json!({"cell": "A1", "input": text})).unwrap();
    s.execute("edit.replace", json!({"what": "k", "with": "x"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(0, 0)), Value::text(text));
}

#[test]
fn next_corner_of_selection_goes_clockwise_and_anchors_there() {
    // #1442, as Excel does it: B2 → D2 → D4 → B4 → B2, the area stays selected, and Shift+arrows
    // then move the corner opposite the new active cell.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "B2:D4", "active": "B2"})).unwrap();
    let mut seen = Vec::new();
    for _ in 0..4 {
        let r = s.execute("selection.nextCorner", json!({})).unwrap();
        assert_eq!(r["selection"], "B2:D4");
        seen.push(r["active"].as_str().unwrap().to_string());
    }
    assert_eq!(seen, ["D2", "D4", "B4", "B2"]);
    s.execute("selection.nextCorner", json!({})).unwrap();
    s.execute("selection.nextCorner", json!({})).unwrap();
    s.execute("selection.move", json!({"dr": 0, "dc": 1, "extend": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.current().a1(), "C2:D4");
    // One row goes end to end; a single cell stays.
    s.execute("selection.set", json!({"range": "B2:D2", "active": "B2"})).unwrap();
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "D2");
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "B2");
    s.execute("selection.set", json!({"range": "C5"})).unwrap();
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "C5");
}

#[test]
fn next_corner_skips_corners_the_sheet_protection_does_not_let_you_select() {
    // With locked cells unselectable, Ctrl+. goes on to the next corner it may select.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.lockCell", json!({"range": "B2:C3", "on": false})).unwrap();
    s.execute("selection.set", json!({"range": "B2:D3", "active": "B2"})).unwrap();
    s.execute("review.protectSheet", json!({"selectLockedCells": false})).unwrap();
    let r = s.execute("selection.nextCorner", json!({})).unwrap();
    assert_eq!((r["active"].as_str(), r["selection"].as_str()), (Some("B3"), Some("B2:D3")), "D2 and D3 are locked");
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "B2");
}

#[test]
fn a_refused_cross_sheet_selection_preserves_both_sheets_selections() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Source"})).unwrap();
    s.execute("home.lockCell", json!({"range": "D4:E4", "on": false})).unwrap();
    s.execute("selection.set", json!({"range": "D4:E4"})).unwrap();
    s.execute("review.protectSheet", json!({"selectLockedCells": false})).unwrap();
    s.execute("selection.set", json!({"cell": "Sheet1!C3"})).unwrap();
    let current = s.doc().unwrap().selection.clone();
    let remembered = s.doc().unwrap().sheet_selections.clone();

    let e = s.execute("selection.set", json!({"cell": "Source!B14"})).unwrap_err();
    assert!(e.to_string().contains("does not allow selecting"));
    let d = s.doc().unwrap();
    assert_eq!(d.wb.active_sheet(), 0);
    assert_eq!(d.selection, current);
    assert_eq!(d.sheet_selections, remembered);

    // An omitted range still uses the destination's remembered range, and a qualified active cell works there.
    let r = s.execute("selection.set", json!({"sheet": "Source", "active": "Source!E4"})).unwrap();
    assert_eq!(r, json!({"selection": "D4:E4", "active": "E4"}));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 1);
}

#[test]
fn an_empty_precedent_selection_is_silent_only_when_requested() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=1+2"})).unwrap();
    s.execute("selection.set", json!({"cell": "A1"})).unwrap();
    assert!(matches!(s.execute("formulas.selectPrecedents", json!({})), Err(EngineError::BadParams { msg, .. }) if msg == "No precedent cells."));
    assert_eq!(s.execute("formulas.selectPrecedents", json!({"allowEmpty": true})).unwrap(), Json::Null);
    assert_eq!(s.doc().unwrap().selection.active.a1(), "A1");
    assert!(s.execute("formulas.selectPrecedents", json!({"cell": "?", "allowEmpty": true})).is_err());
}

#[test]
fn next_corner_stops_once_on_a_merged_corner_at_its_top_left_cell() {
    // A corner inside a merged cell is that merged cell, whose active cell is its top-left one.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.mergeCells", json!({"range": "C2:D2"})).unwrap();
    s.execute("selection.set", json!({"range": "B2:D3", "active": "B2"})).unwrap();
    let seen: Vec<String> = (0..4).map(|_| s.execute("selection.nextCorner", json!({})).unwrap()["active"].as_str().unwrap().to_string()).collect();
    assert_eq!(seen, ["C2", "D3", "B3", "B2"]);
    // A selection that is one merged cell has no other corner.
    s.execute("selection.set", json!({"range": "C2:D2", "active": "C2"})).unwrap();
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "C2");
}

#[test]
fn next_corner_skips_hidden_corners_and_stays_inside_the_selected_area() {
    // A corner in a hidden column is passed over, as keyboard moves pass over hidden cells.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.hideColumns", json!({"cols": "D:D"})).unwrap();
    s.execute("selection.set", json!({"range": "B2:D3", "active": "B2"})).unwrap();
    assert_eq!(s.execute("selection.nextCorner", json!({})).unwrap()["active"], "B3");
    // Column C selected with B1:C1 merged: its top corner's merged cell starts in column B,
    // outside the selection, so the active cell doesn't go there.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.mergeCells", json!({"range": "B1:C1"})).unwrap();
    s.execute("selection.set", json!({"cell": "C5"})).unwrap();
    s.execute("selection.column", json!({})).unwrap();
    let r = s.execute("selection.nextCorner", json!({})).unwrap();
    assert_eq!((r["active"].as_str(), r["selection"].as_str()), (Some("C1048576"), Some("C:C")));
}

#[test]
fn copy_quotes_only_cells_with_tabs_or_line_breaks() {
    // #2225: a cell holding a quote was wrapped in quotes on copy; Excel quotes only text with a
    // tab or line break, and pastes the result back as the same cells.
    let mut s = Session::new();
    s.new_workbook();
    for (cell, input) in [("A1", "say \"hi\""), ("A2", "plain"), ("A3", "\"hi\" there"), ("A4", "x \"q\"\ny"), ("A5", "tab\tinside")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    let text = s.execute("edit.copy", json!({"range": "A1:A5"})).unwrap()["text"].as_str().unwrap().to_string();
    assert_eq!(text, "say \"hi\"\nplain\n\"hi\" there\n\"x \"\"q\"\"\ny\"\n\"tab\tinside\"\n");
    let rows = parse_tsv(&text);
    let cells: Vec<&str> = rows.iter().map(|r| r[0].as_str()).collect();
    assert_eq!(cells, ["say \"hi\"", "plain", "\"hi\" there", "x \"q\"\ny", "tab\tinside"]);
}

#[test]
fn a_field_that_is_not_really_quoted_keeps_its_separators() {
    // A field opening with a quote is quoted only if a closing quote ends it; when it doesn't (or
    // never closes), the text is read as written, and the tabs and line breaks inside it still
    // separate cells, as they would have without the leading quote.
    assert_eq!(parse_tsv("\"a\tb\"x\tc"), vec![vec!["\"a", "b\"x", "c"]]);
    assert_eq!(parse_tsv("\"a\tb\nc"), vec![vec!["\"a", "b"], vec!["c"]]);
    assert_eq!(parse_tsv("\"a\tb\tc\n"), vec![vec!["\"a", "b", "c"]]);
    // Cells copied without quotes (they hold no tab or line break) read back as the same cells.
    let mut s = Session::new();
    s.new_workbook();
    for (cell, input) in [("A1", "'\"a"), ("B1", "b\"x"), ("C1", "c")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    let text = s.execute("edit.copy", json!({"range": "A1:C1"})).unwrap()["text"].as_str().unwrap().to_string();
    assert_eq!(parse_tsv(&text), vec![vec!["\"a", "b\"x", "c"]], "{text:?}");
    // Many fields that only look quoted: each is replayed at most once (the replay budget is the
    // input's length), and every one is still its own cell.
    let hostile = "\"x\t".repeat(50_000);
    assert_eq!(parse_tsv(&hostile).first().map(Vec::len), Some(50_001));
}

/// `within: selection` searches only the selected cells, as Excel does with a range selected
/// (#3224): Find All lists them, Find Next moves the active cell through them and keeps the range
/// selected, and Replace changes only them.
#[test]
fn find_and_replace_within_the_selection() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:B4", "values": [["pear", "pear"], ["plum", "pear"], ["pear", "fig"], ["pear", "pear"]]}))
        .unwrap();
    s.execute("selection.set", json!({"range": "B1:B4"})).unwrap();
    let all = s.execute("edit.find", json!({"what": "pear", "all": true, "within": "selection"})).unwrap();
    let cells: Vec<&str> = all["results"].as_array().unwrap().iter().filter_map(|r| r["cell"].as_str()).collect();
    assert_eq!(cells, ["B1", "B2", "B4"], "only column B");
    assert_eq!(s.execute("edit.find", json!({"what": "pear", "within": "selection"})).unwrap()["cell"], "B2");
    assert_eq!(s.execute("edit.find", json!({"what": "pear", "within": "selection"})).unwrap()["cell"], "B4");
    assert_eq!(s.execute("edit.find", json!({"what": "pear", "within": "selection"})).unwrap()["cell"], "B1", "wraps inside the range");
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.a1(), sel.active.a1()), ("B1:B4".to_string(), "B1".to_string()), "the range stays selected");
    assert!(s.execute("edit.find", json!({"what": "plum", "within": "selection"})).is_err(), "A2 is outside the range");
    assert_eq!(s.execute("edit.replace", json!({"what": "pear", "with": "kiwi", "within": "selection"})).unwrap()["replaced"], 3);
    let sh = s.doc().unwrap().wb.active().unwrap();
    let at = |a: &str| sh.value(CellRef::parse(a).unwrap());
    assert_eq!((at("A1"), at("B1"), at("B4"), at("A4")), (Value::text("pear"), Value::text("kiwi"), Value::text("kiwi"), Value::text("pear")));
    // The sheet scope is unchanged.
    let all = s.execute("edit.find", json!({"what": "pear", "all": true})).unwrap();
    assert_eq!(all["count"], 3, "A1, A3 and A4 on the whole sheet");
}

/// The value at `a` on the active sheet.
fn value_at(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}

/// Copies `copy` and pastes it with `edit.paste` over the selection `target`.
fn paste_over(s: &mut Session, copy: &str, target: &str) -> Result<Json> {
    s.execute("edit.copy", json!({"range": copy})).unwrap();
    s.execute("selection.set", json!({"range": target})).unwrap();
    s.execute("edit.paste", json!({}))
}

#[test]
fn paste_tiles_exact_multiples_of_a_mid_grid_selection() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]})).unwrap();
    paste_over(&mut s, "A1:B2", "D1:G4").unwrap();
    for (a, n) in [("D1", 1.0), ("E1", 2.0), ("F1", 1.0), ("G2", 4.0), ("D3", 1.0), ("F4", 3.0), ("G4", 4.0)] {
        assert_eq!(value_at(&s, a), Value::Number(n), "{a}");
    }
    assert_eq!(value_at(&s, "H1"), Value::Empty);
    assert_eq!(value_at(&s, "D5"), Value::Empty);
    assert_eq!(s.doc().unwrap().selection.a1(), "D1:G4");
    // Not a multiple: the block lands once.
    paste_over(&mut s, "A1:B2", "D10:F12").unwrap();
    assert_eq!(value_at(&s, "D10"), Value::Number(1.0));
    assert_eq!(value_at(&s, "E11"), Value::Number(4.0));
    assert_eq!(value_at(&s, "F10"), Value::Empty);
    assert_eq!(value_at(&s, "D12"), Value::Empty);
}

#[test]
fn whole_column_paste_repeats_across_not_down() {
    // #3370: values in A1:A4, copy A:A, select B:F, paste.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2], [3], [4]]})).unwrap();
    paste_over(&mut s, "A:A", "B:F").unwrap();
    for col in ["B", "C", "D", "E", "F"] {
        for row in 1..=4 {
            assert_eq!(value_at(&s, &format!("{col}{row}")), Value::Number(f64::from(row)), "{col}{row}");
        }
        assert_eq!(value_at(&s, &format!("{col}5")), Value::Empty, "{col}5 is blank below the copy");
        assert_eq!(value_at(&s, &format!("{col}1000000")), Value::Empty, "{col}1000000: nothing stamped down the column");
    }
    assert_eq!(value_at(&s, "G1"), Value::Empty);
    assert_eq!(s.doc().unwrap().selection.current(), RangeRef::cols(1, 5), "the columns stay selected");
    // A mid-grid block pasted over whole columns lands once at the top of each.
    s.execute("range.setValues", json!({"range": "H1", "values": [["x"], ["y"]]})).unwrap();
    paste_over(&mut s, "H1:H2", "J:K").unwrap();
    assert_eq!((value_at(&s, "J1"), value_at(&s, "K2")), (Value::text("x"), Value::text("y")));
    assert_eq!((value_at(&s, "J3"), value_at(&s, "L1")), (Value::Empty, Value::Empty));
}

#[test]
fn whole_column_paste_repeats_at_the_width_copied() {
    // A:D holds data only in A:B, so the copy is trimmed to A1:B1; it still repeats every 4 columns.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    paste_over(&mut s, "A:D", "E:L").unwrap();
    let row: Vec<Value> = ["E1", "F1", "G1", "H1", "I1", "J1", "K1", "L1", "M1"].iter().map(|a| value_at(&s, a)).collect();
    let (one, two, none) = (Value::Number(1.0), Value::Number(2.0), Value::Empty);
    assert_eq!(row, vec![one.clone(), two.clone(), none.clone(), none.clone(), one, two, none.clone(), none.clone(), none]);
    // The whole sheet copied over the whole sheet lands once, where it was.
    paste_over(&mut s, "A1:XFD1048576", "A1:XFD1048576").unwrap();
    assert_eq!(value_at(&s, "A1"), Value::Number(1.0));
    assert_eq!(value_at(&s, "I1"), Value::Number(1.0));
    assert_eq!(value_at(&s, "N1"), Value::Empty, "no second copy of the used range");
}

#[test]
fn whole_row_paste_repeats_down_not_across() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3]]})).unwrap();
    paste_over(&mut s, "1:1", "2:5").unwrap();
    for row in 2..=5 {
        for (col, n) in [("A", 1.0), ("B", 2.0), ("C", 3.0)] {
            assert_eq!(value_at(&s, &format!("{col}{row}")), Value::Number(n), "{col}{row}");
        }
        assert_eq!(value_at(&s, &format!("D{row}")), Value::Empty);
        assert_eq!(value_at(&s, &format!("XFD{row}")), Value::Empty, "nothing stamped along the row");
    }
    assert_eq!(value_at(&s, "A6"), Value::Empty);
    assert_eq!(s.doc().unwrap().selection.current(), RangeRef::rows(1, 4), "the rows stay selected");
}

#[test]
fn paste_tiles_a_selection_over_four_million_cells_within_the_bound() {
    // #3370: the old cap counted the selection (4,000,000 cells); the bound is on cells written,
    // and this paste writes exactly MAX_TILED_PASTE_CELLS.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    let pasted = paste_over(&mut s, "A1", "B1:F1000000").unwrap();
    assert_eq!(pasted["pasted"], "B1:F1000000");
    for a in ["B1", "F1", "C500000", "B1000000", "F1000000"] {
        assert_eq!(value_at(&s, a), Value::Number(7.0), "{a}");
    }
    assert_eq!(value_at(&s, "B1000001"), Value::Empty);
}

#[test]
fn paste_writing_more_than_the_bound_is_refused_and_writes_nothing() {
    let mut s = Session::new();
    s.new_workbook();
    // Column A holds 1,000 values and row 1 five (A1:E1): the used range is A1:E1000.
    let column: Vec<Vec<u32>> = (1..=1000).map(|n| vec![n]).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": column})).unwrap();
    s.execute("range.setValues", json!({"range": "B1", "values": [[2, 3, 4, 5]]})).unwrap();
    let before = s.doc().unwrap().wb.active().unwrap().cells.clone();
    let undo = s.doc().unwrap().undo.len();
    // Mid-grid: 5 × 1,000,001 one-cell tiles, 5 cells over the bound.
    let err = paste_over(&mut s, "A1", "G1:K1000001").unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
    // Whole columns: 16,383 tiles of the 1,000-cell column A1:A1000.
    assert!(paste_over(&mut s, "A:A", "B:XFD").is_err());
    // Whole rows: 1,048,575 tiles of the 5-cell row A1:E1.
    assert!(paste_over(&mut s, "1:1", "2:1048576").is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().cells, before, "the refused pastes wrote nothing");
    assert_eq!(s.doc().unwrap().undo.len(), undo, "and left no undo step");
    for a in ["G1", "F1", "B1001", "A2"] {
        let expected = if a == "A2" { Value::Number(2.0) } else { Value::Empty };
        assert_eq!(value_at(&s, a), expected, "{a}");
    }
}

#[test]
fn tiled_paste_bound_counts_a_destination_holding_a_cell_and_a_picture_once() {
    // A cell picture lives on a stored cell (`set_picture` writes both), so the destination
    // scan behind the tiled-paste bound must list that coordinate once, not once per map:
    // charged twice, a paste at the bound would be refused for cells it changes once.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["x"]]})).unwrap();
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    wb.sheet_mut(0).unwrap().set_picture(
        CellRef::new(0, 2),
        std::sync::Arc::new(gridcraft_model::CellPicture { data: vec![1, 2, 3], mime: "image/png".into(), alt: String::new() }),
    );
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    let held: Vec<CellRef> = super::paste_special::held_coords(sh, RangeRef::new(CellRef::new(0, 0), CellRef::new(0, 2))).collect();
    assert_eq!(held.len(), 2, "A1's value cell and C1's cell+picture, each listed once: {held:?}");
    assert_eq!(held.iter().filter(|c| **c == CellRef::new(0, 2)).count(), 1, "C1 holds a cell and a picture but is one destination");
}

#[test]
fn tiled_paste_replicates_merged_areas_at_every_tile() {
    // #3370 review: the copied block's merged areas travel with the cells, tile by tile.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    paste_over(&mut s, "A1:B1", "C1:F1").unwrap();
    assert_eq!(value_at(&s, "C1"), Value::Number(1.0));
    assert_eq!(value_at(&s, "E1"), Value::Number(1.0));
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    for want in ["A1:B1", "C1:D1", "E1:F1"] {
        assert!(merges.contains(&RangeRef::parse(want).unwrap()), "merge {want} in {merges:?}");
    }
}

#[test]
fn tiled_paste_over_filtered_rows_leaves_their_merges_alone() {
    // CodeRabbit on #4425: a one-row tiled paste skips the rows a filter hides for its
    // cells and validations, but copy_merges_tiled did not receive skip_rows, so it
    // still created a merge on each hidden row and displaced the merges already there.
    let mut s = Session::new();
    s.new_workbook();
    let mut rows = vec![json!(["Val", "Tag"])];
    for i in 2..=11 {
        rows.push(json!([format!("v{i}"), if [3, 5, 7, 9].contains(&i) { "hide" } else { "keep" }]));
    }
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("range.setValues", json!({"range": "E1", "values": [["X", "W"]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    s.execute("data.filter", json!({})).unwrap();
    assert_eq!(s.execute("data.filterBy", json!({"column": "B", "values": ["keep"]})).unwrap()["hiddenRows"], 4);
    s.execute("home.mergeCells", json!({"range": "E1:F1"})).unwrap();
    paste_over(&mut s, "E1:F1", "A2:B11").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    for want in ["E1:F1", "A2:B2", "A4:B4", "A11:B11"] {
        assert!(merges.contains(&RangeRef::parse(want).unwrap()), "merge {want} in {merges:?}");
    }
    for hidden in ["A3:B3", "A5:B5", "A7:B7", "A9:B9"] {
        assert!(!merges.contains(&RangeRef::parse(hidden).unwrap()), "no merge on hidden row {hidden}: {merges:?}");
    }
}

#[test]
fn tiled_paste_over_filtered_rows_refuses_to_unmerge_a_hidden_row() {
    // #4425 review (CodeRabbit, 2026-11-30): the paste leaves the rows a filter hides alone, but
    // the merge A3:A4 reaches into hidden row 3, and the tile on row 4 displaced it, unmerging
    // the hidden row. The paste is refused before anything changes.
    let mut s = Session::new();
    s.new_workbook();
    let mut rows = vec![json!(["Val", "Tag"])];
    for i in 2..=11 {
        rows.push(json!([format!("v{i}"), if [3, 5, 7, 9].contains(&i) { "hide" } else { "keep" }]));
    }
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("range.setValues", json!({"range": "E1", "values": [["X", "W"]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "E1:F1"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A3:A4"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    s.execute("data.filter", json!({})).unwrap();
    assert_eq!(s.execute("data.filterBy", json!({"column": "B", "values": ["keep"]})).unwrap()["hiddenRows"], 4);
    let merged = |s: &Session, r: &str| s.doc().unwrap().wb.sheet(0).unwrap().merges.contains(&RangeRef::parse(r).unwrap());
    assert!(merged(&s, "A3:A4"));
    let undo = s.doc().unwrap().undo.len();
    let err = paste_over(&mut s, "E1:F1", "A2:B11").unwrap_err();
    assert!(err.to_string().contains("filter hides"), "{err}");
    assert_eq!(s.doc().unwrap().undo.len(), undo, "the refused paste left no undo step");
    assert!(merged(&s, "A3:A4"), "the merge across the hidden row stays");
    assert!(!merged(&s, "A2:B2"), "nothing was merged");
    assert_eq!(value_at(&s, "A2"), Value::Text("v2".into()), "nothing was written");
}

#[test]
fn tiled_paste_drops_only_the_destination_merges_it_displaces() {
    // #3370 review: a later tile displaces an existing merge just as the first does.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "D1:E1"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "H1:I1"})).unwrap();
    paste_over(&mut s, "A1:B1", "C1:F1").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    assert_eq!(merges.len(), 4, "{merges:?}");
    for want in ["A1:B1", "C1:D1", "E1:F1", "H1:I1"] {
        assert!(merges.contains(&RangeRef::parse(want).unwrap()), "merge {want} in {merges:?}");
    }
    assert!(!merges.contains(&RangeRef::parse("D1:E1").unwrap()), "the displaced merge is gone: {merges:?}");
}

#[test]
fn tiled_paste_replicates_merges_over_many_tiles() {
    // #3370 review: tiling down a tall selection lands a merge per tile, without the
    // destination list being rescanned per tile.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    paste_over(&mut s, "A1:B1", "C1:D2000").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    assert_eq!(merges.len(), 2001, "the original plus one per tile row");
    assert!(merges.contains(&RangeRef::parse("C2000:D2000").unwrap()));
}

#[test]
fn paste_displacing_a_merge_unblocks_the_spill_it_covered() {
    // #3370 review: =SEQUENCE(2) at G2 spills into G3, but the merge E3:G3 covers G3, so
    // it sits at #SPILL!. Pasting a block whose own merge overlaps only the blocking
    // merge's left edge displaces it, and the spill is evaluated again even though its
    // anchor was never written.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "B1:C1"})).unwrap();
    s.execute("cell.set", json!({"cell": "G2", "input": "=SEQUENCE(2)"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "E3:G3"})).unwrap();
    assert_eq!(value_at(&s, "G2"), gridcraft_core::Value::Error(gridcraft_core::CellError::Spill), "the merge blocks the spill");
    paste_over(&mut s, "A1:C1", "C3:G3").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    assert!(merges.contains(&RangeRef::parse("D3:E3").unwrap()), "the tile's merge landed: {merges:?}");
    assert!(!merges.contains(&RangeRef::parse("E3:G3").unwrap()), "the blocking merge was displaced: {merges:?}");
    assert_eq!(value_at(&s, "G2"), Value::Number(1.0), "the spill flows once its merge is displaced");
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(2, 6)), Value::Number(2.0), "the second value lands in G3");
}

#[test]
fn repeating_a_tiled_merge_paste_over_itself_keeps_one_merge_per_tile() {
    // #3370 review: pasting the same merged block over an area that already holds its
    // merges displaces each old merge with the identical new one — the count stays one
    // per tile, and the lookup must not rescan every existing merge per tile.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    paste_over(&mut s, "A1:B1", "C1:D2000").unwrap();
    paste_over(&mut s, "A1:B1", "C1:D2000").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    assert_eq!(merges.len(), 2001, "the original plus one per tile row, replaced not duplicated");
    assert!(merges.contains(&RangeRef::parse("C2000:D2000").unwrap()));
    assert_eq!(value_at(&s, "C2000"), Value::Number(1.0));
}

#[test]
fn repeating_a_wide_tiled_merge_paste_over_itself_keeps_one_merge_per_tile() {
    // #3370 review: a wide tiled paste puts thousands of merges on a single row;
    // pasting it again must displace each with the identical new one — the count
    // stays one per tile — and the candidate lookup must prune by column as well
    // as row, or the repeat checks every merge on the row against every other.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    paste_over(&mut s, "A1:B1", "C1:XFD1").unwrap();
    paste_over(&mut s, "A1:B1", "C1:XFD1").unwrap();
    let merges = &s.doc().unwrap().wb.sheet(0).unwrap().merges;
    assert_eq!(merges.len(), 8192, "the original plus one per tile across the row, replaced not duplicated");
    assert!(merges.contains(&RangeRef::parse("XFC1:XFD1").unwrap()));
    assert_eq!(value_at(&s, "XFC1"), Value::Number(1.0));
}

#[test]
fn a_cut_is_not_repeated_over_a_larger_selection() {
    // #4425 review: a cut moves its block once. Tiled, every tile kept the block's formulas
    // unshifted and the one move that follows pointed them all at the first tile (G1 read
    // =D1*10 where a copy gives =F1*10). The paste is refused before anything moves.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=A1*10"})).unwrap();
    s.execute("edit.cut", json!({"range": "A1:B1"})).unwrap();
    let undo = s.doc().unwrap().undo.len();
    s.execute("selection.set", json!({"range": "D1:G2"})).unwrap();
    let err = s.execute("edit.paste", json!({})).unwrap_err();
    assert!(err.to_string().contains("cut"), "{err}");
    assert_eq!((value_at(&s, "A1"), value_at(&s, "B1")), (Value::Number(1.0), Value::Number(10.0)), "the cut block stays put");
    for a in ["D1", "E1", "F1", "G1", "D2"] {
        assert_eq!(value_at(&s, a), Value::Empty, "{a}");
    }
    assert_eq!(s.doc().unwrap().undo.len(), undo, "the refused paste left no undo step");
    // The cut is still on the clipboard and moves once onto a selection of its own size.
    s.execute("selection.set", json!({"range": "D1:E1"})).unwrap();
    s.execute("edit.paste", json!({})).unwrap();
    let formula = s.doc().unwrap().wb.active().unwrap().cell(CellRef::parse("E1").unwrap()).and_then(|c| c.formula.clone()).unwrap();
    assert_eq!(formula.text.trim_start_matches('='), "D1*10");
    assert_eq!((value_at(&s, "D1"), value_at(&s, "E1")), (Value::Number(1.0), Value::Number(10.0)));
    assert_eq!((value_at(&s, "A1"), value_at(&s, "B1")), (Value::Empty, Value::Empty), "the source was emptied");
}

#[test]
fn a_tall_merge_does_not_make_merge_lookups_walk_every_earlier_row() {
    // #4425 review: the lookup used one row window for every query, as tall as the tallest
    // range, so a single merge 20,000 rows tall made each query visit every earlier start
    // row. A repeat paste of A1:E20000 holding that merge took about 29 s (14 ms without it).
    let mut ranges = vec![RangeRef::parse("A1:A20000").unwrap()];
    ranges.extend((1..=20_000).map(|r| RangeRef::parse(&format!("C{r}:D{r}")).unwrap()));
    let index = super::paste_special::RangeIndex::new(ranges);
    let (hit, visited) = index.search(&RangeRef::parse("H19991:I19991").unwrap());
    assert!(!hit);
    assert!(visited <= 4, "visited {visited} start rows for one query");
    assert!(index.search(&RangeRef::parse("D19991:E19991").unwrap()).0, "the row's own merge is found");
    assert!(index.search(&RangeRef::parse("A19991").unwrap()).0, "the tall merge is found far below its start");
}

#[test]
fn range_index_agrees_with_checking_every_range() {
    // A small deterministic generator: mixed short, wide and tall ranges against many queries.
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |bound: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % u64::from(bound)) as u32
    };
    let mut ranges = Vec::new();
    for _ in 0..400 {
        let (r, c) = (next(200), next(60));
        let (h, w) = match next(10) {
            0 => (next(150), 0),
            1 => (0, next(40)),
            _ => (next(3), next(3)),
        };
        ranges.push(RangeRef::new(CellRef::new(r, c), CellRef::new(r + h, c + w)));
    }
    let index = super::paste_special::RangeIndex::new(ranges.clone());
    for _ in 0..4000 {
        let (r, c, h, w) = (next(260), next(80), next(6), next(6));
        let q = RangeRef::new(CellRef::new(r, c), CellRef::new(r + h, c + w));
        assert_eq!(index.search(&q).0, ranges.iter().any(|x| x.intersects(&q)), "{q:?}");
    }
}

#[test]
fn a_tiled_whole_column_paste_counts_the_cells_it_clears() {
    // #4425 review: whole columns paste whole, so every cell the destination columns hold is
    // cleared or rewritten, but the bound counted only the copy's used cells. Five columns
    // holding a million values each, under a one-cell copy of column A, would have been five
    // million cells changed with nothing refused.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    paste_over(&mut s, "A1", "B1:F1000000").unwrap();
    // B1:F1 lie under the copy's used cell A1 in each tile and count once; the other 4,999,995
    // held cells, one more below them, and the 5 written cells make the bound plus one.
    s.execute("cell.set", json!({"cell": "B1000001", "input": "7"})).unwrap();
    let undo = s.doc().unwrap().undo.len();
    let err = paste_over(&mut s, "A:A", "B:F").unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
    assert_eq!(s.doc().unwrap().undo.len(), undo, "the refused paste left no undo step");
    for a in ["B2", "F1000000"] {
        assert_eq!(value_at(&s, a), Value::Number(7.0), "{a} keeps its value");
    }
}

#[test]
fn a_tiled_whole_column_paste_with_skip_blanks_does_not_count_the_cells_it_leaves() {
    // #4425 re-review: the destination-only count included the cells below the copy's used
    // part even with skipBlanks, although the write loop leaves every one of them unchanged
    // (their source cells are blank). The same setup that is refused without skipBlanks is
    // a five-cell paste with it.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    paste_over(&mut s, "A1", "B1:F1000000").unwrap();
    s.execute("cell.set", json!({"cell": "B1000001", "input": "7"})).unwrap();
    // A new value in the copied cell, so the cells it lands on show that the paste happened.
    s.execute("cell.set", json!({"cell": "A1", "input": "8"})).unwrap();
    s.execute("edit.copy", json!({"range": "A:A"})).unwrap();
    s.execute("selection.set", json!({"range": "B:F"})).unwrap();
    super::paste_special::VISITED.with(|n| n.set(0));
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    for a in ["B1", "F1"] {
        assert_eq!(value_at(&s, a), Value::Number(8.0), "{a} gets the new value");
    }
    for a in ["B2", "F1000000", "B1000001"] {
        assert_eq!(value_at(&s, a), Value::Number(7.0), "{a} keeps its value");
    }
    // #4425 review (CodeRabbit, 2026-11-30): under skipBlanks a destination cell whose source is
    // blank is left alone, so the paste visits only the five cells it writes, not the 5,000,001
    // the destination holds.
    assert_eq!(super::paste_special::VISITED.with(|n| n.get()), 5, "only the written cells are visited");
}

#[test]
fn a_tiled_skip_blanks_paste_counts_spilled_cells_toward_the_bound() {
    // #4425 round 3: spilled results hold no cell of their own, so the skipBlanks count
    // saw only the SEQUENCE anchor (1 cell) while the write loop writes all 1,000
    // spilled values at every tile: 5,005 tiles would write 5,005,000 cells, past the
    // bound, so the paste is refused and nothing lands.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=SEQUENCE(1000)"})).unwrap();
    assert_eq!(value_at(&s, "A1000"), Value::Number(1000.0));
    s.execute("edit.copy", json!({"range": "A1:A1000"})).unwrap();
    s.execute("selection.set", json!({"range": "C1:G1001000"})).unwrap();
    assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).is_err(), "the spilled cells count toward the bound");
    assert_eq!(value_at(&s, "C1"), Value::Empty, "nothing was pasted");
}

#[test]
fn a_tiled_skip_blanks_paste_of_a_blank_copy_over_a_huge_selection_is_refused() {
    // #4425 round 3: an empty copy counted as zero written cells, so the size check
    // accepted it and the tile loops still walked every tile of the selection
    // (about 17 billion here). The area bound refuses it before anything is walked.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("selection.set", json!({"range": "B2:XFD1048576"})).unwrap();
    assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).is_err(), "an empty paste cannot walk the whole selection");
}

#[test]
fn a_tiled_skip_blanks_paste_walks_only_the_cells_it_writes() {
    // #4425 round 4: the skipBlanks bound counts only the non-blank source cells, but every
    // tile still walked every cell the copy holds, blanks included. One value above 999
    // formatted blanks, tiled over 100 columns, passed the bound as 100,000 writes and then
    // walked 100 million cells to make them.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    s.execute("home.bold", json!({"range": "A2:A1000"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:A1000"})).unwrap();
    s.execute("selection.set", json!({"range": "B1:CW1000000"})).unwrap();
    super::paste_special::VISITED.with(|n| n.set(0));
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    for a in ["B1", "B1001", "CW1", "CW999001"] {
        assert_eq!(value_at(&s, a), Value::Number(7.0), "{a} gets the value");
    }
    assert_eq!(value_at(&s, "B2"), Value::Empty, "a blank source cell writes nothing");
    // One visit per tile (the value), not 1,000: the visits are counted rather than timed, so a
    // slow machine can't fail the test and a fast one can't hide the walk (#4425 review,
    // CodeRabbit, 2026-11-30).
    assert_eq!(super::paste_special::VISITED.with(|n| n.get()), 100_000, "every tile visits only its one value");
}

#[test]
fn a_tiled_skip_blanks_paste_bounds_its_written_and_merged_cells_together() {
    // #4425 review (CodeRabbit, 2026-11-30): the written cells and the merged cells were each
    // held to the bound on their own, so a paste could change nearly twice the bound. Each tile
    // here writes six values and merges 45 cells; A2 is both, so a tile changes 50 cells.
    let copied = || {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2, 3, 4, 5]]})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "6"})).unwrap();
        s.execute("home.mergeCells", json!({"range": "A2:E10"})).unwrap();
        s.execute("edit.copy", json!({"range": "A1:E10"})).unwrap();
        s
    };
    let merge_count = |s: &Session| s.doc().unwrap().wb.sheet(0).unwrap().merges.len();
    // 100,001 tiles change 5,000,050 cells: one tile past the bound.
    let mut s = copied();
    s.execute("selection.set", json!({"range": "G1:K1000010"})).unwrap();
    let err = s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
    assert_eq!(value_at(&s, "G1"), Value::Empty, "nothing was written");
    assert_eq!(merge_count(&s), 1, "nothing was merged");
    // 100,000 tiles change exactly 5,000,000 cells, which the bound allows.
    let mut s = copied();
    s.execute("selection.set", json!({"range": "G1:K1000000"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    assert_eq!(value_at(&s, "K999991"), Value::Number(5.0));
    assert_eq!(value_at(&s, "G999992"), Value::Number(6.0));
    assert_eq!(merge_count(&s), 100_001);
}

#[test]
fn a_tiled_skip_blanks_paste_bounds_the_merged_areas_it_copies() {
    // #4425 review (CodeRabbit, 2026-11-23): the skipBlanks bound counts only the non-blank
    // source cells, but every tile still gets every merged area in the copy. One value beside
    // merged rows passed as a few thousand writes and then built hundreds of thousands of
    // merges (millions, at the size the review gave), enough to run out of memory.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    for r in 1..=100 {
        s.execute("home.mergeCells", json!({"range": format!("B{r}:J{r}")})).unwrap();
    }
    let merge_count = |s: &Session| s.doc().unwrap().wb.sheet(0).unwrap().merges.len();
    // A small merged paste still lands its merges at every tile.
    s.execute("edit.copy", json!({"range": "A1:J100"})).unwrap();
    s.execute("selection.set", json!({"range": "L1:U1000"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    assert_eq!(value_at(&s, "L901"), Value::Number(7.0));
    assert_eq!(merge_count(&s), 1100);
    // 6,000 tiles of 900 merged cells each is past the write bound, though only 6,000 cells get values.
    s.execute("edit.copy", json!({"range": "A1:J100"})).unwrap();
    s.execute("selection.set", json!({"range": "L1:U600000"})).unwrap();
    let err = s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true}));
    assert!(err.is_err(), "the paste would build 600,000 merges");
    assert_eq!(merge_count(&s), 1100, "nothing was merged");
    assert_eq!(value_at(&s, "L1001"), Value::Empty, "nothing was written");

    // The review's own case: A1 and 999 merged rows, over 100,000 tiles.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    for r in 2..=1000 {
        s.execute("home.mergeCells", json!({"range": format!("A{r}:B{r}")})).unwrap();
    }
    s.execute("edit.copy", json!({"range": "A1:B1000"})).unwrap();
    s.execute("selection.set", json!({"range": "D1:GU1000000"})).unwrap();
    assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).is_err());
    assert_eq!(merge_count(&s), 999, "nothing was merged");
    assert_eq!(value_at(&s, "D1"), Value::Empty, "nothing was written");
}

#[test]
fn paste_all_clears_destination_note_and_hyperlink_when_source_has_none() {
    let setup = || {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "D1", "input": "old record"})).unwrap();
        s.execute("review.newNote", json!({"cell": "D1", "text": "Note for OLD RECORD"})).unwrap();
        s.execute("insert.link", json!({"cell": "D1", "target": "https://example.com/old", "text": "old record"})).unwrap();
        s
    };

    // Copy unannotated nonblank cell -> ordinary paste clears old note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "new value"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.paste", json!({"at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], "new value");
    assert!(d1["comment"].is_null(), "expected D1 note cleared, got {d1}");
    assert!(d1["hyperlink"].is_null(), "expected D1 hyperlink cleared, got {d1}");

    // Copy unannotated nonblank cell -> Paste Special All clears old note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "new value"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], "new value");
    assert!(d1["comment"].is_null(), "expected D1 note cleared, got {d1}");
    assert!(d1["hyperlink"].is_null(), "expected D1 hyperlink cleared, got {d1}");

    // Cut unannotated cell -> ordinary paste clears old note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "new value"})).unwrap();
    s.execute("edit.cut", json!({"range": "A1"})).unwrap();
    s.execute("edit.paste", json!({"at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], "new value");
    assert!(d1["comment"].is_null(), "expected D1 note cleared, got {d1}");
    assert!(d1["hyperlink"].is_null(), "expected D1 hyperlink cleared, got {d1}");

    // Copy blank cell -> Paste Special All clears old value, note and hyperlink.
    let mut s = setup();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert!(d1["value"].is_null(), "expected D1 value cleared, got {d1}");
    assert!(d1["comment"].is_null(), "expected D1 note cleared, got {d1}");
    assert!(d1["hyperlink"].is_null(), "expected D1 hyperlink cleared, got {d1}");

    // Copy blank cell -> Paste Special All clears a destination cell that only holds a note.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("review.newNote", json!({"cell": "D1", "text": "Only a note"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert!(d1["comment"].is_null(), "expected D1 note cleared, got {d1}");

    // Copy annotated cell -> Paste All replaces both note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "new value"})).unwrap();
    s.execute("review.newNote", json!({"cell": "A1", "text": "Note for NEW"})).unwrap();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://example.com/new", "text": "new value"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.paste", json!({"at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["comment"]["text"], "Note for NEW");
    assert_eq!(d1["hyperlink"]["target"], "https://example.com/new");

    // Paste Special Values retains old note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "new value"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "values", "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], "new value");
    assert_eq!(d1["comment"]["text"], "Note for OLD RECORD");
    assert_eq!(d1["hyperlink"]["target"], "https://example.com/old");

    // Blank source with All + Skip Blanks retains old value, note and hyperlink.
    let mut s = setup();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true, "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], "old record");
    assert_eq!(d1["comment"]["text"], "Note for OLD RECORD");
    assert_eq!(d1["hyperlink"]["target"], "https://example.com/old");
}

#[test]
fn paste_link_and_operations_keep_destination_note_and_hyperlink() {
    let setup = || {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("review.newNote", json!({"cell": "D1", "text": "Kept"})).unwrap();
        s.execute("insert.link", json!({"cell": "D1", "target": "https://example.com/kept"})).unwrap();
        s
    };

    // Paste Link writes a reference and keeps the destination's note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "link": true, "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["formula"], "=A1", "got {d1}");
    assert_eq!(d1["comment"]["text"], "Kept");
    assert_eq!(d1["hyperlink"]["target"], "https://example.com/kept");

    // A blank source pasted with an operation leaves a cell holding only a note empty.
    for what in ["all", "values", "formulas", "valuesAndNumberFormats"] {
        for op in ["add", "subtract", "multiply", "divide"] {
            let mut s = Session::new();
            s.new_workbook();
            s.execute("review.newNote", json!({"cell": "D1", "text": "Kept"})).unwrap();
            s.execute("edit.copy", json!({"range": "A1:A2"})).unwrap();
            s.execute("edit.pasteSpecial", json!({"what": what, "operation": op, "at": "D1"})).unwrap();
            let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
            assert!(d1["value"].is_null(), "{what} {op}: expected D1 empty, got {d1}");
            assert_eq!(d1["comment"]["text"], "Kept", "{what} {op}");
        }
    }

    // Paste All with an operation keeps the destination's note and hyperlink.
    let mut s = setup();
    s.execute("cell.set", json!({"cell": "D1", "input": "2"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "3"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "operation": "multiply", "at": "D1"})).unwrap();
    let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
    assert_eq!(d1["value"], 6.0, "got {d1}");
    assert_eq!(d1["comment"]["text"], "Kept");
    assert_eq!(d1["hyperlink"]["target"], "https://example.com/kept");
}

#[test]
fn paste_all_does_not_remove_notes_from_locked_cells_on_a_protected_sheet() {
    for source in [None, Some("same")] {
        let mut s = Session::new();
        s.new_workbook();
        if let Some(v) = source {
            s.execute("cell.set", json!({"cell": "A1", "input": v})).unwrap();
            s.execute("cell.set", json!({"cell": "D1", "input": v})).unwrap();
            s.execute("cell.set", json!({"cell": "D2", "input": v})).unwrap();
        }
        s.execute("review.newNote", json!({"cell": "D1", "text": "Locked note"})).unwrap();
        s.execute("insert.link", json!({"cell": "D2", "target": "https://example.com/locked"})).unwrap();
        s.execute("review.protectSheet", json!({})).unwrap();
        s.execute("edit.copy", json!({"range": "A1"})).unwrap();
        assert!(s.execute("edit.pasteSpecial", json!({"what": "all", "at": "D1"})).is_err(), "{source:?}: pasting over D1's note");
        assert!(s.execute("edit.paste", json!({"at": "D2"})).is_err(), "{source:?}: pasting over D2's link");
        let d1 = s.execute("cell.get", json!({"cell": "D1"})).unwrap();
        assert_eq!(d1["comment"]["text"], "Locked note", "{source:?}");
        let d2 = s.execute("cell.get", json!({"cell": "D2"})).unwrap();
        assert_eq!(d2["hyperlink"]["target"], "https://example.com/locked", "{source:?}");
    }

    // An unlocked cell on the protected sheet still takes the paste.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("review.newNote", json!({"cell": "D1", "text": "Unlocked note"})).unwrap();
    s.execute("home.lockCell", json!({"range": "D1", "on": false})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.paste", json!({"at": "D1"})).unwrap();
    assert!(s.execute("cell.get", json!({"cell": "D1"})).unwrap()["comment"].is_null());
}

#[test]
fn paste_special_skip_blanks_copies_notes_from_empty_cells() {
    // #3893: Skip Blanks must still copy a source note when the source cell has no value,
    // while preserving the destination cell's existing value.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("review.newNote", json!({"cell": "A1", "text": "SOURCE NOTE"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "777"})).unwrap();
    s.execute("cell.set", json!({"cell": "D2", "input": "888"})).unwrap();
    s.execute("review.newNote", json!({"cell": "D2", "text": "OLD NOTE"})).unwrap();
    s.execute("cell.set", json!({"cell": "D3", "input": "999"})).unwrap();
    s.execute("review.newNote", json!({"cell": "D3", "text": "OLD NOTE"})).unwrap();
    s.execute("cell.set", json!({"cell": "D4", "input": "555"})).unwrap();
    s.execute("review.newNote", json!({"cell": "D4", "text": "KEEP NOTE"})).unwrap();

    let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();

    // Comments + Skip Blanks onto unnoted destination.
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("selection.set", json!({"range": "D1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "comments", "skipBlanks": true})).unwrap();
    assert_eq!(get(&mut s, "D1")["value"], json!(777.0));
    assert_eq!(get(&mut s, "D1")["comment"]["text"], "SOURCE NOTE");

    // Comments + Skip Blanks onto noted destination replaces the old note.
    s.execute("selection.set", json!({"range": "D2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "comments", "skipBlanks": true})).unwrap();
    assert_eq!(get(&mut s, "D2")["value"], json!(888.0));
    assert_eq!(get(&mut s, "D2")["comment"]["text"], "SOURCE NOTE");

    // All + Skip Blanks copies the note while preserving the destination value.
    s.execute("selection.set", json!({"range": "D3"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    assert_eq!(get(&mut s, "D3")["value"], json!(999.0));
    assert_eq!(get(&mut s, "D3")["comment"]["text"], "SOURCE NOTE");

    // Truly blank source without a note leaves the destination note intact.
    s.execute("edit.copy", json!({"range": "B1"})).unwrap();
    s.execute("selection.set", json!({"range": "D4"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "comments", "skipBlanks": true})).unwrap();
    assert_eq!(get(&mut s, "D4")["value"], json!(555.0));
    assert_eq!(get(&mut s, "D4")["comment"]["text"], "KEEP NOTE");
}

#[test]
fn paste_special_notes_respect_sheet_protection() {
    // #5392: pastes that add or replace a note are refused on a protected destination sheet.
    let setup = |protect: bool| {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("review.newNote", json!({"cell": "A1", "text": "New"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "plain"})).unwrap();
        s.execute("review.newNote", json!({"cell": "C1", "text": "Original"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Open"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        if protect {
            s.execute("review.protectSheet", json!({})).unwrap();
        }
        s
    };
    let note = |s: &Session, a: &str| s.doc().unwrap().wb.sheet(0).unwrap().comments.get(&CellRef::parse(a).unwrap()).map(|c| c.text.clone());
    let routes = [json!({"what": "comments"}), json!({"what": "comments", "skipBlanks": true}), json!({"what": "all", "skipBlanks": true})];

    for params in routes {
        let mut s = setup(true);
        s.execute("edit.copy", json!({"range": "A1"})).unwrap();
        let (before, undo) = (s.doc().unwrap().wb.clone(), s.doc().unwrap().undo.len());
        let mut p = params.clone();
        p["at"] = json!("C1");
        assert!(s.execute("edit.pasteSpecial", p).is_err(), "{params}");
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().wb, &before));
        assert_eq!(s.doc().unwrap().undo.len(), undo);
        assert_eq!(note(&s, "C1").as_deref(), Some("Original"));

        // Same paste on an unprotected sheet still replaces the note.
        let mut s = setup(false);
        s.execute("edit.copy", json!({"range": "A1"})).unwrap();
        let mut p = params.clone();
        p["at"] = json!("C1");
        s.execute("edit.pasteSpecial", p).unwrap();
        assert_eq!(note(&s, "C1").as_deref(), Some("New"));
    }

    // Protection of the destination decides, not the source or active sheet: paste from the
    // protected sheet into an unprotected one works; a note-free comments paste still succeeds.
    let mut s = setup(true);
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "comments", "sheet": "Open", "at": "C1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "comments", "at": "C1"})).unwrap();
    assert_eq!(note(&s, "C1").as_deref(), Some("Original"));
}

#[test]
fn a_tiled_skip_blanks_paste_counts_note_only_cells_toward_the_bound() {
    // Under Skip Blanks, blank cells carrying notes still paste in Comments and All modes, so
    // they must count toward MAX_TILED_PASTE_CELLS while staying excluded in value-only modes.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
    s.execute("review.newNote", json!({"cell": "A1", "text": "n1"})).unwrap();
    for r in 2..=100 {
        s.execute("review.newNote", json!({"cell": format!("A{r}"), "text": format!("n{r}")})).unwrap();
    }
    s.execute("edit.copy", json!({"range": "A1:A100"})).unwrap();

    // 50,005 tiles × 100 cells (1 value + 99 note-only cells) = 5,000,500 > MAX_TILED_PASTE_CELLS:
    // refused in both All and Comments modes, writing nothing.
    s.execute("selection.set", json!({"range": "C1:G1000100"})).unwrap();
    for what in ["all", "comments"] {
        let err = s.execute("edit.pasteSpecial", json!({"what": what, "skipBlanks": true})).unwrap_err();
        assert!(err.to_string().contains("too large"), "{what}: {err}");
        assert_eq!(value_at(&s, "C1"), Value::Empty, "{what}: nothing was pasted");
        assert!(!s.doc().unwrap().wb.sheet(0).unwrap().comments.contains_key(&CellRef::parse("C2").unwrap()), "{what}: no note landed");
    }

    // In Values mode notes do not paste, so only the 1 non-blank cell per tile counts and is visited.
    super::paste_special::VISITED.with(|n| n.set(0));
    s.execute("edit.pasteSpecial", json!({"what": "values", "skipBlanks": true})).unwrap();
    assert_eq!(super::paste_special::VISITED.with(|n| n.get()), 50_005, "only the one value per tile is visited");
    assert_eq!(value_at(&s, "C1"), Value::Number(7.0));
    assert!(!s.doc().unwrap().wb.sheet(0).unwrap().comments.contains_key(&CellRef::parse("C2").unwrap()));

    // On a small tiled selection, All + skipBlanks visits all 100 cells per tile (4 × 100) and
    // pastes every note while preserving existing destination values under note-only source cells.
    s.execute("cell.set", json!({"cell": "I2", "input": "99"})).unwrap();
    s.execute("selection.set", json!({"range": "I1:J200"})).unwrap();
    super::paste_special::VISITED.with(|n| n.set(0));
    s.execute("edit.pasteSpecial", json!({"what": "all", "skipBlanks": true})).unwrap();
    assert_eq!(super::paste_special::VISITED.with(|n| n.get()), 400, "each tile visits its value and 99 note-only cells");
    assert_eq!(value_at(&s, "I2"), Value::Number(99.0), "destination value under a note-only source cell stays");
    let note = |a: &str| s.doc().unwrap().wb.sheet(0).unwrap().comments.get(&CellRef::parse(a).unwrap()).map(|c| c.text.as_str());
    assert_eq!(note("I2"), Some("n2"));
    assert_eq!(note("J200"), Some("n100"));
}
