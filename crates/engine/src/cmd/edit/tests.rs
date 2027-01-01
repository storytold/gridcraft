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

#[test]
fn paste_special_transpose_preserves_merged_cells() {
    let merge_of = |s: &mut Session, cell: &str| s.execute("cell.get", json!({"cell": cell})).unwrap()["merge"].clone();
    let val_of = |s: &mut Session, cell: &str| s.execute("cell.get", json!({"cell": cell})).unwrap()["value"].clone();

    // Horizontal A1:B1 merge, All + Transpose -> D1:D2 merged, value 10.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B1"})).unwrap();
    s.execute("selection.set", json!({"range": "D1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true})).unwrap();
    assert_eq!(val_of(&mut s, "D1"), json!(10.0));
    assert_eq!(merge_of(&mut s, "D1"), json!("D1:D2"));
    assert_eq!(merge_of(&mut s, "D2"), json!("D1:D2"));

    // Vertical A1:A2 merge, All + Transpose -> D1:E1 merged, value 10.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:A2"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:A2"})).unwrap();
    s.execute("selection.set", json!({"range": "D1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true})).unwrap();
    assert_eq!(val_of(&mut s, "D1"), json!(10.0));
    assert_eq!(merge_of(&mut s, "D1"), json!("D1:E1"));
    assert_eq!(merge_of(&mut s, "E1"), json!("D1:E1"));

    // Horizontal merge, Formats + Transpose over destination value 777 -> D1:D2 merged, value 777 preserved.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "777"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B1"})).unwrap();
    s.execute("selection.set", json!({"range": "D1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "formats", "transpose": true})).unwrap();
    assert_eq!(val_of(&mut s, "D1"), json!(777.0));
    assert_eq!(merge_of(&mut s, "D1"), json!("D1:D2"));
    assert_eq!(merge_of(&mut s, "D2"), json!("D1:D2"));

    // 2x2 source with A1:B1 merged (10) and A2=30, B2=40 -> D1:D2 merged, E1=30, E2=40.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "30"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "40"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B2"})).unwrap();
    s.execute("selection.set", json!({"range": "D1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true})).unwrap();
    assert_eq!(val_of(&mut s, "D1"), json!(10.0));
    assert_eq!(val_of(&mut s, "E1"), json!(30.0));
    assert_eq!(val_of(&mut s, "E2"), json!(40.0));
    assert_eq!(merge_of(&mut s, "D1"), json!("D1:D2"));
    assert_eq!(merge_of(&mut s, "D2"), json!("D1:D2"));
    assert_eq!(merge_of(&mut s, "E1"), json!(null));
    assert_eq!(merge_of(&mut s, "E2"), json!(null));

    // Tiled: a vertical A1:A2 merge pasted transposed over D1:G1 merges both tiles.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:A2"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:A2"})).unwrap();
    s.execute("selection.set", json!({"range": "D1:G1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true})).unwrap();
    assert_eq!(merge_of(&mut s, "E1"), json!("D1:E1"));
    assert_eq!(merge_of(&mut s, "F1"), json!("F1:G1"));
    assert_eq!(merge_of(&mut s, "G1"), json!("F1:G1"));
}

/// A filter hides destination rows: the tiles that land on them take no cells, so they take no
/// merged area either.
#[test]
fn paste_special_transpose_skips_filtered_rows_for_merges() {
    let merge_of = |s: &mut Session, cell: &str| s.execute("cell.get", json!({"cell": cell})).unwrap()["merge"].clone();
    let mut s = Session::new();
    s.new_workbook();
    // A filter over A1:B11 hides rows 3, 5, 7 and 9.
    let mut rows = vec![json!(["Val", "Tag"])];
    for i in 2..=11 {
        rows.push(json!([format!("v{i}"), if [3, 5, 7, 9].contains(&i) { "hide" } else { "keep" }]));
    }
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    s.execute("data.filter", json!({})).unwrap();
    assert_eq!(s.execute("data.filterBy", json!({"column": "B", "values": ["keep"]})).unwrap()["hiddenRows"], 4);
    // A vertical G1:G2 merge pasted transposed tiles down one row at a time over D2:E5, so the
    // tiles on rows 3 and 5 are the hidden ones.
    s.execute("cell.set", json!({"cell": "G1", "input": "10"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "G1:G2"})).unwrap();
    s.execute("edit.copy", json!({"range": "G1:G2"})).unwrap();
    s.execute("selection.set", json!({"range": "D2:E5"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true})).unwrap();
    assert_eq!(merge_of(&mut s, "D2"), json!("D2:E2"));
    assert_eq!(merge_of(&mut s, "D3"), json!(null));
    assert_eq!(merge_of(&mut s, "D4"), json!("D4:E4"));
    assert_eq!(merge_of(&mut s, "D5"), json!(null));
}

#[test]
fn paste_special_merge_blocks_the_spill_it_covers() {
    let val = |s: &mut Session, c: &str| s.execute("cell.get", json!({"cell": c})).unwrap()["value"].clone();
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "D1", "input": "=SEQUENCE(3)"})).unwrap();
    assert_eq!(val(&mut s, "D2"), json!(2.0));
    // An empty merged source block: pasting it writes no cell, so only the merge blocks the spill.
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B1"})).unwrap();
    s.execute("selection.set", json!({"range": "D2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all"})).unwrap();
    assert_eq!(val(&mut s, "D1"), json!({"error": "#SPILL!"}), "the merge over the spill blocks it");
    assert_eq!(val(&mut s, "D2"), json!(null), "the spilled values under the merge are gone");
    assert_eq!(val(&mut s, "D3"), json!(null));
}

#[test]
fn paste_special_merge_replacing_a_blocking_merge_unblocks_the_spill() {
    let val = |s: &mut Session, c: &str| s.execute("cell.get", json!({"cell": c})).unwrap()["value"].clone();
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "D1", "input": "=SEQUENCE(3)"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "D3:E3"})).unwrap();
    assert_eq!(val(&mut s, "D1"), json!({"error": "#SPILL!"}), "the merge blocks the spill");
    // The pasted E3:E4 merge replaces D3:E3 and leaves the spill's cells free.
    s.execute("home.mergeCells", json!({"range": "A1:B1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true, "at": "E3"})).unwrap();
    assert_ne!(val(&mut s, "D1"), json!({"error": "#SPILL!"}), "the spill is no longer blocked");
    assert_eq!(val(&mut s, "D3"), json!(3.0));
}

/// A spill a pasted merge covers is only evaluated again: its formula, just below a table, is not
/// an entry and doesn't grow the table over its row.
#[test]
fn paste_special_merge_over_a_spill_below_a_table_does_not_grow_it() {
    let tables = |s: &Session| s.doc().unwrap().wb.active().unwrap().tables.iter().map(|t| t.range.a1()).collect::<Vec<_>>();
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A4", "input": "=SEQUENCE(3)"})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "header": true})).unwrap();
    assert_eq!(tables(&s), vec!["A1:B3".to_string()]);
    s.execute("cell.set", json!({"cell": "D1", "input": "5"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "D1:D2"})).unwrap();
    s.execute("edit.copy", json!({"range": "D1:D2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": "A6"})).unwrap();
    assert_eq!(s.execute("cell.get", json!({"cell": "A4"})).unwrap()["value"], json!({"error": "#SPILL!"}), "the merge blocks the spill");
    assert_eq!(tables(&s), vec!["A1:B3".to_string()], "the re-evaluated spill is not an entry");
}

/// Tiled merges pasted next to, then over, earlier tiled merges replace exactly the ones they meet.
#[test]
fn paste_special_tiled_merges_pasted_twice_replace_only_what_they_meet() {
    let merges = |s: &Session| s.doc().unwrap().wb.active().unwrap().merges.len();
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "A1:A2"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:A2"})).unwrap();
    for target in ["D1:E2000", "G1:H2000"] {
        s.execute("selection.set", json!({"range": target})).unwrap();
        s.execute("edit.pasteSpecial", json!({"what": "formats", "transpose": true})).unwrap();
    }
    assert_eq!(merges(&s), 1 + 2 * 2000);
    // The same paste again over D1:E2000 replaces its 2,000 merges and keeps G:H's.
    s.execute("selection.set", json!({"range": "D1:E2000"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "formats", "transpose": true})).unwrap();
    assert_eq!(merges(&s), 1 + 2 * 2000);
    let get = |s: &mut Session, c: &str| s.execute("cell.get", json!({"cell": c})).unwrap()["merge"].clone();
    assert_eq!(get(&mut s, "D2000"), json!("D2000:E2000"));
    assert_eq!(get(&mut s, "H1"), json!("G1:H1"));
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
fn row_copy_paste_duplicates_chart_respects_anchor_mode_and_undoes() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    let c1 = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2", "title": "Row Chart"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    let c_move_only = s.execute("insert.chart", json!({"range": "A2:D2", "type": "line", "at": "J2", "anchorMode": "moveOnly"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    let c_abs = s.execute("insert.chart", json!({"range": "A2:D2", "type": "pie", "at": "N2", "anchorMode": "absolute"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;

    // Copy whole row 2 and paste directly below onto row 3.
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("edit.paste", json!({"at": "A3"})).unwrap();

    let charts = &s.doc().unwrap().wb.active().unwrap().charts;
    assert_eq!(charts.len(), 5, "MoveAndSize and MoveOnly duplicate; Absolute stays put");
    let orig = charts.iter().find(|c| c.id == c1).unwrap();
    let copy = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
    assert_ne!(copy.id, c1);
    assert_ne!(copy.id, c_move_only);
    assert_ne!(copy.id, c_abs);
    assert_eq!(copy.kind, orig.kind);
    assert_eq!(copy.title, orig.title);
    assert_eq!(copy.anchor.width, orig.anchor.width);
    assert_eq!(copy.anchor.height, orig.anchor.height);
    // Series created by `insert.chart` use `$`-locked refs, so both series and source stay in sync.
    assert_eq!(copy.series[0].values, "Sheet1!$B$2:$D$2");
    assert_eq!(copy.series[0].name.as_deref(), Some("Sheet1!$A$2"));
    assert_eq!(copy.source.as_deref(), Some("Sheet1!A2:D2"));

    let move_only_copy = charts.iter().find(|c| c.anchor.cell == CellRef::parse("J3").unwrap()).unwrap();
    assert_ne!(move_only_copy.id, c_move_only);
    assert!(charts.iter().all(|c| c.anchor.cell != CellRef::parse("N3").unwrap()));

    // Undo removes the duplicated charts alongside the pasted cells; redo restores them.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 3);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 5);
}

#[test]
fn insert_copied_cells_at_same_row_and_paste_after_delete_duplicate_chart() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    let orig_id = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap()["chart"].as_u64().unwrap() as u32;

    // Insert Copied Cells at A2 shifts the original chart down to F3 and pastes a copy onto F2
    // even though the paste lands at the original row (dr == 0, dc == 0).
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("home.insertCopiedCells", json!({"at": "A2"})).unwrap();
    {
        let charts = &s.doc().unwrap().wb.active().unwrap().charts;
        assert_eq!(charts.len(), 2);
        let shifted_orig = charts.iter().find(|c| c.id == orig_id).unwrap();
        let inserted_copy = charts.iter().find(|c| c.id != orig_id).unwrap();
        assert_eq!(shifted_orig.anchor.cell, CellRef::parse("F3").unwrap());
        assert_eq!(shifted_orig.series[0].values, "Sheet1!$B$3:$D$3");
        assert_eq!(inserted_copy.anchor.cell, CellRef::parse("F2").unwrap());
        assert_eq!(inserted_copy.series[0].values, "Sheet1!$B$3:$D$3");
    }

    // Copy row 2, delete its chart, then paste back onto A2 restores the copied chart.
    let copy_id = s.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id != orig_id).unwrap().id;
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("object.delete", json!({"kind": "chart", "id": copy_id})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 1);
    s.execute("edit.paste", json!({"at": "A2"})).unwrap();
    let charts = &s.doc().unwrap().wb.active().unwrap().charts;
    assert_eq!(charts.len(), 2);
    assert!(charts.iter().any(|c| c.anchor.cell == CellRef::parse("F2").unwrap() && c.id != orig_id));
}

#[test]
fn row_copy_paste_shifts_relative_chart_refs_respects_locks_and_tiles() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:G2", "values": [["Item", "Jan", "Feb", "Mar", "S1", "S2", "S3"], ["Alpha", 1, 2, 3, 4, 5, 6]]}))
        .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "bubble", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.source = Some("Sheet1!A2:D2".into());
        ch.series[0].name = Some("Sheet1!A2".into());
        ch.series[0].values = "=Sheet1!$B2:$D2".into();
        ch.series[0].categories = Some("Sheet1!B1:D1".into());
        ch.series[0].bubble_sizes = Some("Sheet1!E2:G2".into());
        // A second series with a literal label `"Q1"` (must not shift to `"Q2"`) and relative values.
        ch.series.push(gridcraft_model::Series {
            name: Some("Q1".into()),
            categories: Some("Sheet1!B1:D1".into()),
            values: "B2:D2".into(),
            ..Default::default()
        });
    }

    // Copy A2:G2 and tile across A2:G4: row 2 keeps its single original chart, rows 3 and 4 get shifted copies.
    s.execute("edit.copy", json!({"range": "A2:G2"})).unwrap();
    s.execute("selection.set", json!({"range": "A2:G4"})).unwrap();
    s.execute("edit.paste", json!({})).unwrap();

    let charts = &s.doc().unwrap().wb.active().unwrap().charts;
    assert_eq!(charts.len(), 3, "no duplicate stacked on row 2; copies placed on rows 3 and 4");
    let row3 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
    let row4 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F4").unwrap()).unwrap();
    assert_eq!(row3.series[0].name.as_deref(), Some("Sheet1!A3"));
    assert_eq!(row3.series[0].values, "=Sheet1!$B3:$D3");
    assert_eq!(row3.series[0].categories.as_deref(), Some("Sheet1!B2:D2"));
    assert_eq!(row3.series[0].bubble_sizes.as_deref(), Some("Sheet1!E3:G3"));
    assert_eq!(row3.series[1].name.as_deref(), Some("Q1"), "literal label must not shift as a cell");
    assert_eq!(row3.series[1].values, "B3:D3");
    assert_eq!(row3.source.as_deref(), Some("Sheet1!A3:D3"));

    assert_eq!(row4.series[0].values, "=Sheet1!$B4:$D4");
    assert_eq!(row4.series[0].bubble_sizes.as_deref(), Some("Sheet1!E4:G4"));
    assert_eq!(row4.source.as_deref(), Some("Sheet1!A4:D4"));

    // Mixed pinned + relative series drops rectangular `source` when only part of the series moves.
    let mut s2 = Session::new();
    s2.new_workbook();
    s2.execute("range.setValues", json!({"range": "A1:D2", "values": [["", "Jan", "Feb", "Mar"], ["Alpha", 1, 2, 3]]})).unwrap();
    s2.execute("insert.chart", json!({"range": "A1:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s2.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "Sheet1!B2:D2".into();
        ch.series[0].categories = Some("Sheet1!$B$1:$D$1".into());
        ch.series[0].name = Some("Sheet1!A2".into());
    }
    s2.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s2.execute("edit.paste", json!({"at": "A3"})).unwrap();
    let copy = s2.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
    assert_eq!(copy.series[0].values, "Sheet1!B3:D3");
    assert_eq!(copy.series[0].name.as_deref(), Some("Sheet1!A3"));
    assert_eq!(copy.series[0].categories.as_deref(), Some("Sheet1!$B$1:$D$1"));
    assert_eq!(copy.source, None);
}

#[test]
fn cut_paste_moves_chart_and_rewrites_refs_same_and_cross_sheet() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:D2", "values": [["Item", "Jan", "Feb", "Mar"], ["Alpha", 10, 20, 30]]})).unwrap();
    let id = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap()["chart"].as_u64().unwrap() as u32;
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].categories = Some("Sheet1!$B$1:$D$1".into());
    }

    // Same-sheet cut + paste moves the chart (no duplicate), shifts its anchor, and rewrites refs in `src`.
    s.execute("edit.cut", json!({"range": "2:2"})).unwrap();
    s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    {
        let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].id, id);
        assert_eq!(charts[0].anchor.cell, CellRef::parse("F5").unwrap());
        assert_eq!(charts[0].series[0].values, "Sheet1!$B$5:$D$5");
        assert_eq!(charts[0].series[0].name.as_deref(), Some("Sheet1!$A$5"));
        assert_eq!(charts[0].series[0].categories.as_deref(), Some("Sheet1!$B$1:$D$1"));
        assert_eq!(charts[0].source.as_deref(), Some("Sheet1!A5:D5"));
    }

    // Undo brings the chart back to row 2 with its original references.
    s.execute("edit.undo", json!({})).unwrap();
    {
        let ch = &s.doc().unwrap().wb.sheet(0).unwrap().charts[0];
        assert_eq!(ch.anchor.cell, CellRef::parse("F2").unwrap());
        assert_eq!(ch.series[0].values, "Sheet1!$B$2:$D$2");
    }

    // Cross-sheet cut + paste moves the chart to Sheet2 and rewrites moved refs to Sheet2 while
    // keeping external refs (row 1 categories) pointing at Sheet1.
    s.execute("home.insertSheet", json!({"name": "Target"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        // Unqualified ref outside `src` should qualify to Sheet1 and stay on Sheet1.
        wb.sheet_mut(0).unwrap().charts[0].series[0].categories = Some("$B$1:$D$1".into());
    }
    s.execute("edit.cut", json!({"range": "2:2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    s.execute("edit.paste", json!({"at": "A4"})).unwrap();
    assert!(s.doc().unwrap().wb.sheet(0).unwrap().charts.is_empty());
    let moved = &s.doc().unwrap().wb.sheet(1).unwrap().charts;
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].id, id);
    assert_eq!(moved[0].anchor.cell, CellRef::parse("F4").unwrap());
    assert_eq!(moved[0].series[0].values, "Target!$B$4:$D$4");
    assert_eq!(moved[0].series[0].name.as_deref(), Some("Target!$A$4"));
    assert_eq!(moved[0].series[0].categories.as_deref(), Some("Sheet1!$B$1:$D$1"));
    assert_eq!(moved[0].source.as_deref(), Some("Target!A4:D4"));

    // Undo restores the chart to Sheet1.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts.len(), 1);
    assert!(s.doc().unwrap().wb.sheet(1).unwrap().charts.is_empty());
}

#[test]
fn paste_special_non_all_skips_charts_cross_sheet_copy_and_protection() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    let orig_id = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap()["chart"].as_u64().unwrap() as u32;
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "B2:D2".into();
        wb.sheet_mut(0).unwrap().charts[0].series[0].name = Some("Sheet1!A2".into());
    }

    // Paste Values, Formulas, Formats, Link, and Transpose do NOT duplicate charts.
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    for params in [
        json!({"what": "values", "at": "A3"}),
        json!({"what": "formulas", "at": "A4"}),
        json!({"what": "formats", "at": "A5"}),
        json!({"what": "all", "link": true, "at": "A6"}),
        json!({"what": "all", "skipBlanks": true, "at": "A7"}),
    ] {
        s.execute("edit.pasteSpecial", params.clone()).unwrap();
        assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts.len(), 1, "{params} must not duplicate charts");
    }
    s.execute("edit.copy", json!({"range": "A2:G2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "transpose": true, "at": "A10"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts.len(), 1, "transpose must not duplicate charts");

    // Cross-sheet copy + paste duplicates chart onto Sheet2 with a fresh id and shifted relative refs.
    s.execute("home.insertSheet", json!({"name": "CopySheet"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "CopySheet"})).unwrap();
    s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    let dst_charts = &s.doc().unwrap().wb.sheet(1).unwrap().charts;
    assert_eq!(dst_charts.len(), 1);
    assert_ne!(dst_charts[0].id, orig_id);
    assert_eq!(dst_charts[0].anchor.cell, CellRef::parse("F5").unwrap());
    assert_eq!(dst_charts[0].series[0].values, "B5:D5");
    assert_eq!(dst_charts[0].series[0].name.as_deref(), Some("Sheet1!A5"));

    // Protected destination sheet with default `editObjects: false`: unlocked cells still paste,
    // while charts are skipped with a warning; with `editObjects: true`, charts paste too.
    s.execute("home.insertSheet", json!({"name": "Locked"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1:Z10", "style": {"protection": {"locked": false}}})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A2:G2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Locked"})).unwrap();
    let res = s.execute("edit.paste", json!({"at": "A2"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(2).unwrap().value(CellRef::parse("A2").unwrap()), Value::Text("Alpha".into()));
    assert!(s.doc().unwrap().wb.sheet(2).unwrap().charts.is_empty(), "chart skipped when editObjects is false");
    assert!(
        res["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("editing objects")))),
        "expected object protection warning, got {res}"
    );
    // Locked cells still refuse the entire paste.
    assert!(s.execute("edit.paste", json!({"at": "A20"})).is_err());

    // When `editObjects: true` is enabled on the protected sheet, unlocked paste duplicates charts.
    s.execute("review.unprotectSheet", json!({})).unwrap();
    s.execute("review.protectSheet", json!({"editObjects": true})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A2:G2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Locked"})).unwrap();
    let res_allowed = s.execute("edit.paste", json!({"at": "A4"})).unwrap();
    assert!(res_allowed.get("warnings").is_none(), "no warning when editObjects is true: {res_allowed}");
    assert_eq!(s.doc().unwrap().wb.sheet(2).unwrap().charts.len(), 1);
    assert_eq!(s.doc().unwrap().wb.sheet(2).unwrap().charts[0].anchor.cell, CellRef::parse("F4").unwrap());
}

#[test]
fn chart_copy_paste_detaches_cross_workbook_pivot_and_handles_non_cell_and_partial_lock_refs() {
    // 1. Cross-workbook copy detaches `pivot` while same-workbook copy keeps `pivot` and does not
    // shift series refs off its PivotTable.
    let mut s = Session::new();
    let doc1 = s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.pivot = Some("Sheet1!PivotTable1".into());
        ch.series[0].values = "Sheet1!B2:D2".into();
        ch.series[0].name = Some("Sheet1!A2".into());
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    // Same-workbook copy keeps the pivot link intact and leaves PivotTable series unshifted.
    s.execute("edit.paste", json!({"at": "A3"})).unwrap();
    let same_doc_copy = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
    assert_eq!(same_doc_copy.pivot.as_deref(), Some("Sheet1!PivotTable1"));
    assert_eq!(same_doc_copy.series[0].values, "Sheet1!B2:D2");
    assert_eq!(same_doc_copy.series[0].name.as_deref(), Some("Sheet1!A2"));

    // Cross-workbook copy clears `pivot` (and shifts relative refs on the detached copy).
    let doc2 = s.new_workbook();
    assert_ne!(doc1, doc2);
    s.execute("edit.paste", json!({"at": "A3"})).unwrap();
    let other_doc_charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(other_doc_charts.len(), 1);
    assert_eq!(other_doc_charts[0].anchor.cell, CellRef::parse("F3").unwrap());
    assert_eq!(other_doc_charts[0].pivot, None);
    assert_eq!(other_doc_charts[0].series[0].values, "Sheet1!B3:D3");

    // 2. Literal series names with `!` or quotes do not drop `source` when series shift.
    for literal_name in ["Growth!", "\"Sheet1!A2\""] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
        {
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
            ch.source = Some("Sheet1!A2:D2".into());
            ch.series[0].name = Some(literal_name.into());
            ch.series[0].values = "Sheet1!B2:D2".into();
        }
        s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
        s.execute("edit.paste", json!({"at": "A3"})).unwrap();
        let copy = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
        assert_eq!(copy.series[0].name.as_deref(), Some(literal_name));
        assert_eq!(copy.series[0].values, "Sheet1!B3:D3");
        assert_eq!(copy.source.as_deref(), Some("Sheet1!A3:D3"), "literal name `{literal_name}` must not drop source");
    }

    // 3. Locked or partially-locked `source` is dropped when relative series shift.
    for locked_source in ["Sheet1!$A$2:$D$2", "Sheet1!$A$2:$D2"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
        {
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
            ch.source = Some(locked_source.into());
            ch.series[0].name = None;
            ch.series[0].values = "Sheet1!B2:D2".into();
        }
        s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
        s.execute("edit.paste", json!({"at": "A3"})).unwrap();
        let copy = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
        assert_eq!(copy.series[0].values, "Sheet1!B3:D3");
        assert_eq!(copy.source, None, "locked source `{locked_source}` must drop when series shift");
    }

    // 2. Non-cell-ref series (defined names, structured table refs, array literals) keep `source` unshifted.
    for values_expr in ["=SalesRange", "Table1[Sales]", "{10,20,30}"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
        {
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
            ch.source = Some("Sheet1!A2:D2".into());
            ch.series[0].name = None;
            ch.series[0].values = values_expr.into();
        }
        s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
        s.execute("edit.paste", json!({"at": "A3"})).unwrap();
        let copy = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
        assert_eq!(copy.series[0].values, values_expr);
        assert_eq!(copy.source.as_deref(), Some("Sheet1!A2:D2"), "source must not drift for `{values_expr}`");
    }

    // 3. Partially-locked single expression (`$B$2:$D2` or union `(B2:D2,$F$2:$H$2)`) drops `source`.
    for (expr, expected) in [("Sheet1!$B$2:$D2", "Sheet1!$B$2:$D3"), ("(Sheet1!B2:D2,Sheet1!$F$2:$H$2)", "(Sheet1!B3:D3,Sheet1!$F$2:$H$2)")] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
        {
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
            ch.source = Some("Sheet1!A2:D2".into());
            ch.series[0].name = None;
            ch.series[0].values = expr.into();
        }
        s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
        s.execute("edit.paste", json!({"at": "A3"})).unwrap();
        let copy = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
        assert_eq!(copy.series[0].values, expected);
        assert_eq!(copy.source, None, "partially-locked `{expr}` must drop mismatched source");
    }
}

#[test]
fn filtered_row_copy_packs_visible_charts_and_skips_hidden_rows() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D4", "values": [["Group", "Jan", "Feb", "Mar"], ["Keep", 10, 20, 30], ["Hide", 40, 50, 60], ["Keep", 70, 80, 90]]}),
    )
    .unwrap();
    let c_row2 = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2", "title": "Row2"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    let c_row3 = s.execute("insert.chart", json!({"range": "A3:D3", "type": "column", "at": "F3", "title": "HiddenRow3"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    let c_row4 = s.execute("insert.chart", json!({"range": "A4:D4", "type": "column", "at": "F4", "title": "Row4"})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let charts = &mut wb.sheet_mut(0).unwrap().charts;
        charts.iter_mut().find(|c| c.id == c_row2).unwrap().series[0].values = "Sheet1!B2:D2".into();
        charts.iter_mut().find(|c| c.id == c_row2).unwrap().series[0].name = Some("Sheet1!A2".into());
        charts.iter_mut().find(|c| c.id == c_row4).unwrap().series[0].values = "Sheet1!B4:D4".into();
        charts.iter_mut().find(|c| c.id == c_row4).unwrap().series[0].name = Some("Sheet1!A4".into());
    }
    // Filter out row 3 ("Hide"), leaving rows 2 and 4 visible.
    s.execute("data.filter", json!({"range": "A1:D4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();

    s.execute("edit.copy", json!({"range": "2:4"})).unwrap();
    s.execute("edit.paste", json!({"at": "A6"})).unwrap();

    let charts = &s.doc().unwrap().wb.active().unwrap().charts;
    assert_eq!(charts.len(), 5, "rows 2 and 4 duplicate; hidden row 3 chart is skipped");
    assert!(charts.iter().filter(|c| c.title.as_deref() == Some("HiddenRow3")).count() == 1);
    let pasted_r2 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F6").unwrap()).unwrap();
    let pasted_r4 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F7").unwrap()).unwrap();
    assert_ne!(pasted_r2.id, c_row2);
    assert_ne!(pasted_r4.id, c_row4);
    assert_ne!(pasted_r4.id, c_row3);
    assert_eq!(pasted_r2.title.as_deref(), Some("Row2"));
    assert_eq!(pasted_r2.series[0].values, "Sheet1!B6:D6");
    assert_eq!(pasted_r4.title.as_deref(), Some("Row4"));
    assert_eq!(pasted_r4.series[0].values, "Sheet1!B7:D7");
}

#[test]
fn chart_copy_paste_remaps_sheet_renamed_after_copy() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Lookup"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "line", "at": "J2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].categories = Some("Lookup!$B$1:$D$1".into());
        wb.sheet_mut(0).unwrap().charts[1].pivot = Some("Sheet1!PivotTable1".into());
    }

    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    // Rename both sheets (including swapping names via a temporary) to verify `SheetUid::get()`
    // distinguishes sheets accurately without colliding or double-renaming.
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Data"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": "Lookup", "name": "Sheet1"})).unwrap();
    s.execute("edit.paste", json!({"at": "A3"})).unwrap();

    let charts = &s.doc().unwrap().wb.active().unwrap().charts;
    assert_eq!(charts.len(), 4);
    let copied = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F3").unwrap()).unwrap();
    assert_eq!(copied.series[0].values, "Data!$B$2:$D$2");
    assert_eq!(copied.series[0].name.as_deref(), Some("Data!$A$2"));
    assert_eq!(copied.series[0].categories.as_deref(), Some("Sheet1!$B$1:$D$1"));
    assert_eq!(copied.source.as_deref(), Some("Data!A2:D2"));

    let copied_pivot = charts.iter().find(|c| c.anchor.cell == CellRef::parse("J3").unwrap()).unwrap();
    assert_eq!(copied_pivot.pivot.as_deref(), Some("Data!PivotTable1"));
    assert_eq!(copied_pivot.series[0].values, "Data!$B$2:$D$2");
}

#[test]
fn cross_workbook_copy_rebases_locked_refs_and_snapshots_external_refs() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Other", "range": "B1:F1", "values": [[5, 6, 7, 8, 9]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:D2", "values": [["Item", "Jan", "Feb", "Mar"], ["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("home.numberFormat", json!({"sheet": "Other", "range": "B1:F1", "format": "$#,##0"})).unwrap();

    // Chart 1: default `$`-locked series inside row 2 from `insert.chart`.
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    // Chart 2: values inside row 2, categories outside row 2 (row 1).
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "line", "at": "J2"})).unwrap();
    // Chart 3: values on a different sheet (`Other`) via a multi-area union (which `evaluate`
    // alone would turn into `#VALUE!`), plus an external name cell.
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "bar", "at": "N2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let charts = &mut wb.sheet_mut(0).unwrap().charts;
        charts[1].series[0].categories = Some("Sales!$B$1:$D$1".into());
        charts[2].series[0].values = "(Other!$B$1:$C$1,Other!$E$1:$F$1)".into();
        charts[2].series[0].name = Some("Sales!$A$1".into());
        charts[2].series.push(gridcraft_model::Series { values: "Other!$B$1:$D$1".into(), ..Default::default() });
    }

    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();

    // Destination workbook has a different active sheet ("Summary") AND an unrelated "Sales" sheet
    // with bogus values to prove the pasted chart is never hijacked by an unrelated sheet name.
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Sales", "range": "A2:D2", "values": [["Wrong", 999, 999, 999]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "A5"})).unwrap();

    let wb = &s.doc().unwrap().wb;
    let charts = &wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 3);

    let c1 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F5").unwrap()).unwrap();
    assert_eq!(c1.series[0].values, "Summary!$B$5:$D$5");
    assert_eq!(c1.series[0].name.as_deref(), Some("Summary!$A$5"));
    assert_eq!(c1.source.as_deref(), Some("Summary!A5:D5"));
    let r1 = gridcraft_chart::resolve(wb, 0, c1);
    assert_eq!(r1.series[0].name, "Alpha");
    assert_eq!(r1.series[0].values, vec![Some(10.0), Some(20.0), Some(30.0)]);

    let c2 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("J5").unwrap()).unwrap();
    assert_eq!(c2.series[0].values, "Summary!$B$5:$D$5");
    assert_eq!(c2.series[0].categories.as_deref(), Some("{\"Jan\",\"Feb\",\"Mar\"}"));
    assert_eq!(c2.source, None);
    let r2 = gridcraft_chart::resolve(wb, 0, c2);
    assert_eq!(r2.categories, vec!["Jan", "Feb", "Mar"]);
    assert_eq!(r2.series[0].values, vec![Some(10.0), Some(20.0), Some(30.0)]);

    let c3 = charts.iter().find(|c| c.anchor.cell == CellRef::parse("N5").unwrap()).unwrap();
    assert_eq!(c3.series[0].values, "{5,6,8,9}");
    assert_eq!(c3.series[0].name.as_deref(), Some("\"Item\""));
    assert_eq!(c3.series[1].values, "{5,6,7}");
    assert_eq!(c3.series[1].number_format.as_deref(), Some("$#,##0"));
    assert_eq!(c3.source, None);
    let r3 = gridcraft_chart::resolve(wb, 0, c3);
    assert_eq!(r3.series[0].name, "Item");
    assert_eq!(r3.series[0].values, vec![Some(5.0), Some(6.0), Some(8.0), Some(9.0)]);
    assert_eq!(r3.series[1].values, vec![Some(5.0), Some(6.0), Some(7.0)]);
}

#[test]
fn insert_copied_cells_above_source_adjusts_locked_chart_refs_off_shifted_headers() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:D2", "values": [["Header", 100, 200, 300], ["Alpha", 10, 20, 30]]})).unwrap();
    let c_locked = s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let c_rel = s.execute("insert.chart", json!({"range": "A2:D2", "type": "line", "at": "J2"})).unwrap()["chart"].as_u64().unwrap() as u32;
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = wb.sheet_mut(0).unwrap().charts.iter_mut().find(|c| c.id == c_rel).unwrap();
        ch.series[0].values = "Sheet1!B2:D2".into();
        ch.series[0].name = Some("Sheet1!A2".into());
        ch.series[0].categories = Some("Sheet1!$B$1:$D$1".into());
    }

    // Copy row 2 and insert above row 1: row 1 becomes copied "Alpha", row 2 becomes shifted
    // "Header", row 3 becomes original "Alpha".
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("home.insertCopiedCells", json!({"at": "A1"})).unwrap();

    let wb = &s.doc().unwrap().wb;
    let charts = &wb.active().unwrap().charts;
    assert_eq!(charts.len(), 4);

    let copy_locked = charts.iter().find(|c| c.anchor.cell == CellRef::parse("F1").unwrap()).unwrap();
    assert_ne!(copy_locked.id, c_locked);
    assert_eq!(copy_locked.series[0].values, "Sheet1!$B$3:$D$3", "must follow shifted original data, never row 2 headers");
    assert_eq!(copy_locked.series[0].name.as_deref(), Some("Sheet1!$A$3"));
    assert_eq!(copy_locked.source.as_deref(), Some("Sheet1!A3:D3"));
    let rl = gridcraft_chart::resolve(wb, 0, copy_locked);
    assert_eq!(rl.series[0].values, vec![Some(10.0), Some(20.0), Some(30.0)]);

    let copy_rel = charts.iter().find(|c| c.anchor.cell == CellRef::parse("J1").unwrap()).unwrap();
    assert_ne!(copy_rel.id, c_rel);
    assert_eq!(copy_rel.series[0].values, "Sheet1!B1:D1", "relative series follows newly inserted row 1");
    assert_eq!(copy_rel.series[0].name.as_deref(), Some("Sheet1!A1"));
    assert_eq!(copy_rel.series[0].categories.as_deref(), Some("Sheet1!$B$2:$D$2"), "locked categories follow shifted header row 2");
}

#[test]
fn cross_workbook_snapshot_edge_cases_and_insert_copied_renamed_sheet_isolation() {
    // 1. Scatter missing X point serializes as `#N/A` (preserving numeric X axis), and
    // multi-series external categories snapshot each series's own labels (not series 0's).
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Other", "range": "A1:C1", "values": [["X", "Y", "Z"]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:D2", "values": [["Item", 10, null, 30], ["Alpha", 1, 2, 3]]})).unwrap();
    s.execute("range.setValues", json!({"range": "A3:D3", "values": [["Cats", "Jan", "Feb", "Mar"]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "scatter", "at": "F2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "J2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let charts = &mut wb.sheet_mut(0).unwrap().charts;
        charts[0].series[0].categories = Some("Sales!$B$1:$D$1".into());
        charts[0].series[0].values = "Sales!$B$2:$D$2".into();
        charts[1].series[0].categories = Some("Sales!$B$3:$D$3".into());
        charts[1].series.push(gridcraft_model::Series {
            name: Some("S2".into()),
            categories: Some("Other!$A$1:$C$1".into()),
            values: "Sales!$B$2:$D$2".into(),
            ..Default::default()
        });
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let sc = wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F5").unwrap()).unwrap();
    assert_eq!(sc.series[0].categories.as_deref(), Some("{10,#N/A,30}"));
    let rsc = gridcraft_chart::resolve(wb, 0, sc);
    assert_eq!(rsc.series[0].x, Some(vec![Some(10.0), None, Some(30.0)]));

    let mc = wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("J5").unwrap()).unwrap();
    assert_eq!(mc.series[0].categories.as_deref(), Some("{\"Jan\",\"Feb\",\"Mar\"}"));
    assert_eq!(mc.series[1].categories.as_deref(), Some("{\"X\",\"Y\",\"Z\"}"));

    // 2. Filtered cross-workbook copy snapshots hidden rows from the unmutated pre-pack workbook.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D4", "values": [["Group", "Jan", "Feb", "Mar"], ["Keep", 10, 20, 30], ["Hide", 40, 50, 60], ["Keep", 70, 80, 90]]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "Sales!$B$3:$D$3".into();
    }
    s.execute("data.filter", json!({"range": "A1:D4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("edit.copy", json!({"range": "2:4"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "A6"})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let fc = wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F6").unwrap()).unwrap();
    assert_eq!(fc.series[0].values, "{40,50,60}", "must read hidden row 3 from pre-pack workbook, not packed row 4");

    // 3. `home.insertCopiedCells` on a new sheet reusing the old name of a renamed source sheet
    // must NOT shift the renamed sheet's locked chart references.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Data"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Sheet1"})).unwrap();
    s.execute("home.insertCopiedCells", json!({"at": "A1", "sheet": "Sheet1"})).unwrap();
    let new_sh = s.doc().unwrap().wb.sheet(s.doc().unwrap().wb.sheet_index("Sheet1").unwrap()).unwrap();
    assert_eq!(new_sh.charts.len(), 1);
    assert_eq!(new_sh.charts[0].series[0].values, "Data!$B$2:$D$2", "insertion on new Sheet1 must not shift Data's rows");

    // 4. Multi-area full-column copy `A:A,C:C` copies a chart at `C10` below `used_range()` both
    // within the same workbook and across workbooks (rebasing col-C refs).
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:C3", "values": [["A", "B", "C"], [1, 2, 3], [4, 5, 6]]})).unwrap();
    s.execute("insert.chart", json!({"range": "C1:C3", "type": "column", "at": "C10"})).unwrap();
    s.execute("edit.copy", json!({"range": "A:A,C:C"})).unwrap();
    s.execute("edit.paste", json!({"at": "E1"})).unwrap();
    {
        let charts = &s.doc().unwrap().wb.active().unwrap().charts;
        assert_eq!(charts.len(), 2, "C10 below used_range must duplicate for A:A,C:C");
        assert!(charts.iter().any(|c| c.anchor.cell == CellRef::parse("F10").unwrap()));
    }
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "E1"})).unwrap();
    {
        let wb = &s.doc().unwrap().wb;
        let charts = &wb.sheet(0).unwrap().charts;
        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].anchor.cell, CellRef::parse("F10").unwrap());
        assert_eq!(charts[0].series[0].values, "Summary!$F$2:$F$3");
        assert_eq!(charts[0].series[0].name.as_deref(), Some("Summary!$F$1"));
    }

    // 5. Mixed selection `2:2,A4:D4` does NOT falsely treat `A4:D4` as a full row during
    // cross-workbook rebasing: with `used_range` ending at D4, a ref to `F4:G4` outside `A4:D4`
    // snapshots instead of rebasing onto `Summary!$F$7:$G$7`.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:D4", "values": [["H1", "H2", "H3", "H4"], [1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]]}))
        .unwrap();
    s.execute("insert.chart", json!({"range": "A4:D4", "type": "column", "at": "B4"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "Sales!$F$4:$G$4".into();
        wb.sheet_mut(0).unwrap().charts[0].series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "2:2,A4:D4"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "A6"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].anchor.cell, CellRef::parse("B7").unwrap());
    assert_eq!(charts[0].series[0].values, "{#N/A,#N/A}", "A4:D4 in mixed 2:2,A4:D4 must not expand to 4:4");

    // 6. Filtered whole-sheet copy (`1:1048576`) keeps charts on visible rows to the right of
    // `used_range()` (where both `is_full_rows()` and `is_full_cols()` are true).
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D4", "values": [["Group", "Jan", "Feb", "Mar"], ["Keep", 10, 20, 30], ["Hide", 40, 50, 60], ["Keep", 70, 80, 90]]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("edit.copy", json!({"range": "1:1048576"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Dest"})).unwrap();
    s.execute("edit.paste", json!({"sheet": "Dest", "at": "A1"})).unwrap();
    let dest = s.doc().unwrap().wb.sheet(s.doc().unwrap().wb.sheet_index("Dest").unwrap()).unwrap();
    assert_eq!(dest.charts.len(), 1, "filtered whole-sheet copy must keep F2 right of used_range");
    assert_eq!(dest.charts[0].anchor.cell, CellRef::parse("F2").unwrap());
}

#[test]
fn chart_paste_cross_workbook_safety_limits_and_ast_guards() {
    // 1. Cross-workbook snapshot exceeding `MAX_FORMULA_LEN` (8,192 chars) skips the chart with a
    // warning instead of silently truncating or emitting an unparseable `{...}` literal.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "BigData"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let big = wb.sheet_mut(1).unwrap();
        for r in 0..5_000u32 {
            big.set_cell(CellRef::new(r, 0), Cell::value(Value::Number(f64::from(r + 1))));
        }
        wb.sheet_mut(0).unwrap().set_cell(CellRef::parse("A2").unwrap(), Cell::value(Value::Text("Keep".into())));
    }
    s.execute("sheet.activate", json!({"sheet": "Sales"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:B2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "BigData!$A$1:$A$5000".into();
        ch.series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.new_workbook();
    s.take_ui_requests();
    let res = s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse("A5").unwrap()), Value::Text("Keep".into()));
    assert!(s.doc().unwrap().wb.sheet(0).unwrap().charts.is_empty(), "oversized external series must not be silently truncated");
    assert!(
        res["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("8,192")))),
        "expected formula-limit warning, got {res}"
    );
    assert!(s.take_ui_requests().iter().any(|r| matches!(r, crate::UiRequest::Message(m) if m.contains("8,192"))));

    // 2. Cross-workbook formulas containing defined names (`Expr::Name`) or dynamic functions
    // (`OFFSET`) snapshot from the source workbook instead of binding to the destination workbook.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "ExchangeRate", "refersTo": "=2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "=Sales!$B$2:$D$2*ExchangeRate".into();
        let mut dyn_series = ch.series[0].clone();
        dyn_series.name = Some("Dyn".into());
        dyn_series.values = "=OFFSET(Sales!$B$2,0,0,1,3)".into();
        dyn_series.categories = None;
        ch.series.push(dyn_series);
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "ExchangeRate", "refersTo": "=100"})).unwrap();
    s.execute("edit.paste", json!({"at": "A6"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].series[0].values, "{20,40,60}", "must snapshot with source ExchangeRate=2, not destination 100");
    assert_eq!(charts[0].series[1].values, "{10,20,30}", "OFFSET formula must snapshot instead of rebasing");

    // 3. Packed multi-area full-column copy `A:A,C:C` only rebases refs inside actually-pasted
    // trimmed cell rectangles (`C1:C3`), snapshotting `C2:C5` so destination rows `F4:F5` aren't read.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:C3", "values": [["A", "B", "C"], [1, 2, 3], [4, 5, 6]]})).unwrap();
    s.execute("insert.chart", json!({"range": "C1:C3", "type": "column", "at": "C10"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "Sales!$C$2:$C$5".into();
    }
    s.execute("edit.copy", json!({"range": "A:A,C:C"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("range.setValues", json!({"range": "F4:F5", "values": [[999], [888]]})).unwrap();
    s.execute("edit.paste", json!({"at": "E1"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].series[0].values, "{3,6,#N/A,#N/A}", "must snapshot C2:C5 rather than rebasing onto destination F4:F5");

    // 4. Cross-workbook tiled paste reuses cached source snapshots cleanly across tiles.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "External"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "External", "range": "A1:C1", "values": [[5, 10, 15]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1", "type": "column", "at": "A1"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "External!$A$1:$C$1".into();
        ch.series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "A1:A10"})).unwrap();
    s.execute("edit.paste", json!({})).unwrap();
    let tiled = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(tiled.len(), 10);
    assert!(tiled.iter().all(|c| c.series[0].values == "{5,10,15}"));
}

#[test]
fn chart_paste_sheet_delete_names_packing_and_notice_edge_cases() {
    // 1. Deleting a referenced sheet and creating a new sheet with the same name rewrites copied
    // chart refs to `#REF!` and clears `ch.pivot` rather than hijacking the replacement sheet.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Lookup"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Lookup", "range": "B2:D2", "values": [[10, 20, 30]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2", "values": [["Row"]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:B2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.source = Some("Lookup!A1:D2".into());
        ch.series[0].values = "Lookup!$B$2:$D$2".into();
        ch.pivot = Some("Lookup!PivotTable1".into());
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("home.deleteSheet", json!({"sheet": "Lookup"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Lookup"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.paste", json!({"at": "A4"})).unwrap();
    let pasted = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F4").unwrap()).unwrap();
    assert_eq!(pasted.series[0].values, "#REF!", "deleted sheet ref must become #REF!, not hijack new Lookup");
    assert_eq!(pasted.source, None, "deleted sheet ref must clear ch.source like Workbook::rewrite_references");
    assert_eq!(pasted.pivot, None, "deleted PivotTable sheet must clear ch.pivot");

    // 2. Sheet-qualified defined names (`Expr::Name` like `Sales!SeriesVals`) remap on sheet rename
    // and become `#REF!` on sheet delete.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "SeriesVals", "refersTo": "=Sales!$B$2:$D$2", "scope": "Sales"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "SeriesTitle", "refersTo": "=Sales!$A$2", "scope": "Sales"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "Sales!SeriesVals".into();
        ch.series[0].name = Some("Sales!SeriesTitle".into());
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": "Sales", "name": "Rev2026"})).unwrap();
    s.execute("edit.paste", json!({"at": "A4"})).unwrap();
    let renamed = s.doc().unwrap().wb.sheet(0).unwrap().charts.iter().find(|c| c.anchor.cell == CellRef::parse("F4").unwrap()).unwrap();
    assert_eq!(renamed.series[0].values, "'Rev2026'!SeriesVals");
    assert_eq!(renamed.series[0].name.as_deref(), Some("'Rev2026'!SeriesTitle"));

    // 3. Cross-sheet Cut+Paste qualifies locally-scoped defined names (`LocalVals` -> `Sheet1!LocalVals`)
    // so they don't silently rebind to a name with the same spelling on the destination sheet.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Target"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "LocalVals", "refersTo": "=Sheet1!$B$2:$D$2", "scope": "Sheet1"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "LocalVals", "refersTo": "=Target!$B$9:$D$9", "scope": "Target"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "LocalVals".into();
    }
    s.execute("edit.cut", json!({"range": "A2:G2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    s.execute("edit.paste", json!({"at": "A2"})).unwrap();
    let target = s.doc().unwrap().wb.sheet(s.doc().unwrap().wb.sheet_index("Target").unwrap()).unwrap();
    assert_eq!(target.charts.len(), 1);
    assert_eq!(target.charts[0].series[0].values, "Sheet1!LocalVals");

    // 4. Mixed selection `2:2,A4:D4` keeps movable chart at `F2` (on full row 2) while skipping `F4`.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:D4", "values": [["H1", "H2", "H3", "H4"], [1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]]}))
        .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A4:D4", "type": "column", "at": "F4"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:2,A4:D4"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Dest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let dest = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(dest.charts.len(), 1, "F2 on full row 2 must copy while F4 outside A4:D4 is skipped");
    assert_eq!(dest.charts[0].anchor.cell, CellRef::parse("F1").unwrap());

    // 5. Fully-filtered single-range copy (`3:3` with row 3 hidden) copies zero charts, and
    // multi-area copy (`2:3,4:4` with row 3 hidden) skips row 3's chart while keeping rows 2 and 4.
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D4", "values": [["Group", "Jan", "Feb", "Mar"], ["Keep", 10, 20, 30], ["Hide", 40, 50, 60], ["Keep", 70, 80, 90]]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A3:D3", "type": "column", "at": "F3"})).unwrap();
    s.execute("insert.chart", json!({"range": "A4:D4", "type": "column", "at": "F4"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Dest1"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Dest2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "3:3"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Dest1"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    assert!(s.doc().unwrap().wb.sheet(1).unwrap().charts.is_empty(), "fully-filtered 3:3 must not copy hidden chart");
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:3,4:4"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Dest2"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let dest2 = s.doc().unwrap().wb.sheet(2).unwrap();
    assert_eq!(dest2.charts.len(), 2, "multi-area 2:3,4:4 must skip hidden row 3 chart");
    assert!(dest2.charts.iter().any(|c| c.anchor.cell == CellRef::parse("F1").unwrap()));
    assert!(dest2.charts.iter().any(|c| c.anchor.cell == CellRef::parse("F2").unwrap()));

    // 6. Off-sheet packed chart is skipped with a warning rather than silently dropped.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:C3", "values": [["A", "B", "C"], [1, 2, 3], [4, 5, 6]]})).unwrap();
    s.execute("insert.chart", json!({"range": "C1:C3", "type": "column", "at": "C20"})).unwrap();
    s.execute("edit.copy", json!({"range": "A:A,C:C"})).unwrap();
    let off = s.execute("edit.paste", json!({"at": "E1048570"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts.len(), 1, "off-sheet chart copy must be skipped");
    assert!(
        off["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("outside the sheet")))),
        "expected off-sheet warning, got {off}"
    );

    // 7. Tiling 1 cell with an anchored chart over >1,000 rows completes cell paste for all 1,050
    // rows, caps chart copies at 1,000, and surfaces a warning.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[42]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1", "type": "column", "at": "A1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("selection.set", json!({"range": "B1:B1050"})).unwrap();
    let tiled = s.execute("edit.paste", json!({})).unwrap();
    let sh = s.doc().unwrap().wb.sheet(0).unwrap();
    assert_eq!(sh.value(CellRef::parse("B1050").unwrap()), Value::Number(42.0), "all 1,050 cells must paste");
    assert_eq!(sh.charts.len(), 1_001, "1 original + 1,000 capped copies");
    assert!(
        tiled["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("1,000")))),
        "expected chart-cap warning, got {tiled}"
    );

    // 8. Multi-area (`2:3,8:10`) and filtered (`2:12` with row 3 hidden) whole-row copies keep a
    // movable chart anchored below `used_range()` (`D9`, with data ending at row 6).
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range": "A1:D6",
            "values": [
                ["Group", "Jan", "Feb", "Mar"],
                ["Keep", 1, 2, 3],
                ["Hide", 4, 5, 6],
                ["Keep", 7, 8, 9],
                ["Keep", 10, 11, 12],
                ["Keep", 13, 14, 15]
            ]
        }),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "D9"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "MultiDest"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "FilterDest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:3,8:10"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "MultiDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let multi_dest = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(multi_dest.charts.len(), 1, "multi-area 2:3,8:10 must keep D9 below used_range");
    assert_eq!(multi_dest.charts[0].anchor.cell, CellRef::parse("D4").unwrap());

    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D6"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("edit.copy", json!({"range": "2:12"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "FilterDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let filter_dest = s.doc().unwrap().wb.sheet(2).unwrap();
    assert_eq!(filter_dest.charts.len(), 1, "filtered 2:12 must keep D9 below used_range");
    assert_eq!(filter_dest.charts[0].anchor.cell, CellRef::parse("D7").unwrap());

    // 9. Multi-area copy `2:2,5:10` when AutoFilter hides row 6 (the last row of `5:10`'s
    // trimmed block) still preserves movable chart `D9` below `used_range()`, shifting past row 6.
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range": "A1:D6",
            "values": [
                ["Group", "Jan", "Feb", "Mar"],
                ["Keep", 1, 2, 3],
                ["Keep", 4, 5, 6],
                ["Keep", 7, 8, 9],
                ["Keep", 10, 11, 12],
                ["Hide", 13, 14, 15]
            ]
        }),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "D9"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D6"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("home.insertSheet", json!({"name": "TailHiddenDest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:2,5:10"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "TailHiddenDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let tail_dest = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(tail_dest.charts.len(), 1, "multi-area 2:2,5:10 with hidden tail row 6 must keep D9");
    assert_eq!(tail_dest.charts[0].anchor.cell, CellRef::parse("D5").unwrap());
}

#[test]
fn chart_paste_lambda_filtered_cells_formula_len_categories_and_below_used_packing() {
    // PA-1a: Cross-workbook chart calling a named LAMBDA (`=ScaleAmount(Sales!$B$2:$D$2)`)
    // snapshots from the source workbook instead of binding to the destination workbook's LAMBDA.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["Alpha", 10, 20, 30]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "ScaleAmount", "refersTo": "=LAMBDA(x,x*2)"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "=ScaleAmount(Sales!$B$2:$D$2)".into();
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "ScaleAmount", "refersTo": "=LAMBDA(x,x*100)"})).unwrap();
    s.execute("edit.paste", json!({"at": "A6"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].series[0].values, "{20,40,60}", "named LAMBDA must snapshot using source workbook definition");

    // PA-1b: Cross-sheet Cut+Paste qualifies locally-scoped named LAMBDA calls (`=LocalScale(B2)`
    // -> `=(Sheet1!LocalScale)(Target!B2)`) so they parse and evaluate with Sheet1's LAMBDA.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Target"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:B2", "values": [["Alpha", 10]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "LocalScale", "refersTo": "=LAMBDA(x,x*3)", "scope": "Sheet1"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "LocalScale", "refersTo": "=LAMBDA(x,x*99)", "scope": "Target"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:B2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "=LocalScale(B2)".into();
    }
    s.execute("edit.cut", json!({"range": "A2:G2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    s.execute("edit.paste", json!({"at": "A2"})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let target_idx = wb.sheet_index("Target").unwrap();
    let target = wb.sheet(target_idx).unwrap();
    assert_eq!(target.charts.len(), 1);
    let vals_formula = &target.charts[0].series[0].values;
    assert!(vals_formula.contains("Sheet1!"), "must qualify local LAMBDA to Sheet1: {vals_formula}");
    let resolved = gridcraft_chart::resolve(wb, target_idx, &target.charts[0]);
    assert_eq!(resolved.series[0].values, vec![Some(30.0)], "qualified LAMBDA must evaluate with Sheet1's x*3");

    // PA-3: Filtered vertical multi-area copy collapsing to 1 visible area (`A2:A2,A4:A4` with row
    // 4 hidden) strips formulas (pastes plain values) just like `slide_together`.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:B4", "values": [["K", "V"], ["Keep", 10], ["Keep", 20], ["Hide", 30]]})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "value": "=10+1"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:B4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("edit.copy", json!({"range": "B2:B2,B4:B4"})).unwrap();
    s.execute("edit.paste", json!({"at": "D5"})).unwrap();
    let sh = s.doc().unwrap().wb.sheet(0).unwrap();
    assert_eq!(sh.value(CellRef::parse("D5").unwrap()), Value::Number(11.0));
    assert!(sh.cell(CellRef::parse("D5").unwrap()).and_then(|c| c.formula.as_ref()).is_none(), "multi-area copy must paste values, not live formula");

    // PA-4a: Fully-filtered single-range copy (`3:3` with row 3 hidden) preserves Excel-compatible
    // cell-copy fallback while still skipping charts anchored on the hidden row.
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D4", "values": [["Group", "Jan", "Feb", "Mar"], ["Keep", 10, 20, 30], ["Hide", 40, 50, 60], ["Keep", 70, 80, 90]]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A3:D3", "type": "column", "at": "F3"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Dest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "3:3"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Dest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let dest = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(dest.value(CellRef::parse("A1").unwrap()), Value::Text("Hide".into()), "cell-copy fallback preserves selected cells");
    assert!(dest.charts.is_empty(), "hidden row 3 chart must still be skipped");

    // PA-4b: Horizontal multi-area copy (`A2:A4,C2:C4` with row 3 hidden) excludes hidden row 3's
    // cells AND hidden row 3's chart consistently.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1:C4", "values": [["Group", "Skip", "Val"], ["Keep", 1, 10], ["Hide", 2, 20], ["Keep", 3, 30]]}))
        .unwrap();
    s.execute("insert.chart", json!({"range": "C2:C2", "type": "column", "at": "C2"})).unwrap();
    s.execute("insert.chart", json!({"range": "C3:C3", "type": "column", "at": "C3"})).unwrap();
    s.execute("insert.chart", json!({"range": "C4:C4", "type": "column", "at": "C4"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:C4"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("home.insertSheet", json!({"name": "HorizDest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "A2:A4,C2:C4"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "HorizDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let hdest = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(hdest.value(CellRef::parse("B1").unwrap()), Value::Number(10.0));
    assert_eq!(hdest.value(CellRef::parse("B2").unwrap()), Value::Number(30.0));
    assert_eq!(hdest.value(CellRef::parse("B3").unwrap()), Value::Empty, "hidden row 3 must not paste in horizontal multi-area copy");
    assert_eq!(hdest.charts.len(), 2, "only visible row 2 and row 4 charts must paste");
    assert!(hdest.charts.iter().any(|c| c.anchor.cell == CellRef::parse("B1").unwrap()));
    assert!(hdest.charts.iter().any(|c| c.anchor.cell == CellRef::parse("B2").unwrap()));

    // PA-5: Rewriting a chart formula to a much longer sheet name that exceeds `MAX_FORMULA_LEN`
    // (8,192 chars) skips the chart with a warning on same-workbook rename and falls back to
    // snapshotting on cross-workbook rebase instead of writing an unparseable formula.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "A"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:B2", "values": [[1, 2], [3, 4]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B2", "type": "column", "at": "F2"})).unwrap();
    let long_formula = format!("={}", vec!["A!$A$1"; 260].join("+"));
    assert!(long_formula.len() < gridcraft_formula::MAX_FORMULA_LEN);
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = long_formula;
        wb.sheet_mut(0).unwrap().charts[0].series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    let long_sheet = "VeryLongDestinationSheetName123"; // 31 chars: 260 * ~39 > 10,000 > 8,192
    // Cross-workbook paste: rebase exceeds 8,192, so falls back cleanly to snapshot `{260}`.
    let wb2 = s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": long_sheet})).unwrap();
    s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts[0].series[0].values, "{260}");
    // Same-workbook rename exceeding 8,192: skips chart with explicit formula-limit warning.
    s.execute("window.activate", json!({"index": 0})).unwrap();
    assert_ne!(wb2, 0);
    s.execute("sheet.rename", json!({"sheet": "A", "name": long_sheet})).unwrap();
    let rename_res = s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().charts.len(), 1, "unparseable >8192 rewritten chart must be skipped");
    assert!(
        rename_res["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("8,192")))),
        "expected formula-limit warning on rename overflow, got {rename_res}"
    );

    // PA-6 / Opus N5: Cross-workbook category snapshotting preserves >255-char single-level labels
    // untruncated, and skips multi-level category charts with an explicit warning.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Cats"})).unwrap();
    let long_label = "L".repeat(300);
    s.execute("range.setValues", json!({"sheet": "Cats", "range": "A1:B1", "values": [[long_label, "Short"]]})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Cats", "range": "C1:D3", "values": [["2024", "Jan"], ["2024", "Feb"], ["2025", "Jan"]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:C2", "values": [[10, 20, 30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:B2", "type": "column", "at": "F2"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:C2", "type": "column", "at": "H2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.charts[0].series[0].values = "Sheet1!$A$2:$B$2".into();
        sh.charts[0].series[0].categories = Some("Cats!$A$1:$B$1".into());
        sh.charts[0].series[0].name = None;
        sh.charts[1].series[0].values = "Sheet1!$A$2:$C$2".into();
        sh.charts[1].series[0].categories = Some("Cats!$C$1:$D$3".into());
        sh.charts[1].series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    s.new_workbook();
    let cat_res = s.execute("edit.paste", json!({"at": "A5"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1, "single-level >255 chart pastes while multi-level category chart is skipped: {cat_res}");
    assert_eq!(charts[0].series[0].categories.as_deref(), Some(format!("{{\"{}\",\"Short\"}}", "L".repeat(300)).as_str()));
    assert!(
        cat_res["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains("multi-level")))),
        "expected multi-level category warning, got {cat_res}"
    );

    // PA-7a: Multi-area `2:3,8:10,12:14` (data in rows 1–6) advances chart packing by raw visible
    // height so `D9` and `D12` never collide onto the same row (`D4` vs `D6`).
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1:D6", "values": [["G", "J", "F", "M"], ["K", 1, 2, 3], ["K", 4, 5, 6], ["K", 7, 8, 9], ["K", 10, 11, 12], ["H", 13, 14, 15]]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "D9"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "D12"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "NonCollideDest"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "FilteredEmptyHeadDest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("edit.copy", json!({"range": "2:3,8:10,12:14"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "NonCollideDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let nc = s.doc().unwrap().wb.sheet(1).unwrap();
    assert_eq!(nc.charts.len(), 2);
    assert!(nc.charts.iter().any(|c| c.anchor.cell == CellRef::parse("D4").unwrap()));
    assert!(nc.charts.iter().any(|c| c.anchor.cell == CellRef::parse("D6").unwrap()));

    // PA-7b: Multi-area `2:2,6:10` with AutoFilter hiding row 6 (making trimmed `A6:D6` have 0
    // visible runs) still preserves visible chart `D9` at `D4`.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("data.filter", json!({"range": "A1:D6"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["K"]})).unwrap();
    s.execute("edit.copy", json!({"range": "2:2,6:10"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "FilteredEmptyHeadDest"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let feh = s.doc().unwrap().wb.sheet(2).unwrap();
    assert_eq!(feh.charts.len(), 1, "2:2,6:10 with hidden row 6 must still keep visible D9");
    assert_eq!(feh.charts[0].anchor.cell, CellRef::parse("D4").unwrap());
}

#[test]
fn chart_paste_empty_filtered_innermost_defined_categories_and_special_functions() {
    // #132-1 / #139-1: Cross-workbook copy (`3:4` with row 3 hidden and chart on visible row 4
    // below `used_range`) pastes the selected row fallback onto `Summary!10:10`, keeps the visible
    // chart on row 4, resolves its values faithfully (`40, 50, 60`), and propagates workbook trust.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:D3", "values": [["G", "J", "F", "M"], ["Keep", 1, 2, 3], ["Hide", 40, 50, 60]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F4"})).unwrap();
    {
        let doc = s.active_mut().unwrap();
        doc.trust = crate::Trust::FromFile;
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        wb.sheet_mut(0).unwrap().charts[0].series[0].values = "Sales!$B$3:$D$3".into();
        wb.sheet_mut(0).unwrap().charts[0].series[0].name = None;
    }
    s.execute("data.filter", json!({"range": "A1:D3"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["Keep"]})).unwrap();
    s.execute("edit.copy", json!({"range": "3:4"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("range.setValues", json!({"range": "B10:D10", "values": [[999, 888, 777]]})).unwrap();
    s.execute("edit.paste", json!({"at": "A10"})).unwrap();
    let dest_doc = s.doc().unwrap();
    assert_eq!(dest_doc.trust, crate::Trust::FromFile, "cross-wb chart paste must propagate trust");
    let charts = &dest_doc.wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    let resolved = gridcraft_chart::resolve(&dest_doc.wb, 0, &charts[0]);
    assert_eq!(resolved.series[0].values, vec![Some(40.0), Some(50.0), Some(60.0)]);

    // #132-2a & #132-2b: Cross-workbook category snapshot handles `innermost_categories: true` on
    // a 2D range (extracting strictly the innermost column and clearing `innermost_categories`)
    // AND preserves cell date formatting through a defined-name category range.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "External"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "External", "range": "A1:B3", "values": [["2024", "Jan"], ["2024", "Feb"], ["2025", "Mar"]]}))
        .unwrap();
    s.execute("range.setValues", json!({"sheet": "External", "range": "D1:D3", "values": [[45292], [45293], [45294]]})).unwrap();
    s.execute("home.numberFormat", json!({"sheet": "External", "range": "D1:D3", "format": "yyyy-mm-dd"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "CatDates", "refersTo": "=External!$D$1:$D$3"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:A3", "values": [[10], [20], [30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:A3", "type": "column", "at": "B1"})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:A3", "type": "column", "at": "B2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.charts[0].series[0].values = "Sheet1!$A$1:$A$3".into();
        sh.charts[0].series[0].categories = Some("External!$A$1:$B$3".into());
        sh.charts[0].series[0].innermost_categories = true;
        sh.charts[0].series[0].name = None;
        sh.charts[1].series[0].values = "Sheet1!$A$1:$A$3".into();
        sh.charts[1].series[0].categories = Some("CatDates".into());
        sh.charts[1].series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "A1:C3"})).unwrap();
    s.new_workbook();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 2);
    assert_eq!(charts[0].series[0].categories.as_deref(), Some("{\"Jan\",\"Feb\",\"Mar\"}"), "innermost_categories must not interleave outer column");
    assert!(!charts[0].series[0].innermost_categories);
    assert_eq!(
        charts[1].series[0].categories.as_deref(),
        Some("{\"2024-01-01\",\"2024-01-02\",\"2024-01-03\"}"),
        "defined-name date categories must keep yyyy-mm-dd formatting"
    );

    // #132-3a & #132-3b: `is_known_function` keeps special built-in `=ROWS(B2:D2)` from being
    // hijacked by a colliding local name on cross-sheet cut, and blocks undefined `DestOnlyLambda`
    // from rebasing onto a destination workbook's LAMBDA.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Target"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A2:D2", "values": [["A", 10, 20, 30]]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "ROWS", "refersTo": "=LAMBDA(x,999)", "scope": "Sheet1"})).unwrap();
    s.execute("insert.chart", json!({"range": "A2:D2", "type": "column", "at": "F2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "=ROWS(B2:D2)".into();
        let mut s2 = ch.series[0].clone();
        s2.values = "=DestOnlyLambda(Sheet1!$B$2:$D$2)".into();
        s2.name = None;
        ch.series.push(s2);
    }
    s.execute("edit.copy", json!({"range": "2:2"})).unwrap();
    let wb_dest = s.new_workbook();
    assert_ne!(wb_dest, 0);
    s.execute("formulas.defineName", json!({"name": "DestOnlyLambda", "refersTo": "=LAMBDA(x,x*50)"})).unwrap();
    s.execute("edit.paste", json!({"at": "A4"})).unwrap();
    let xwb = &s.doc().unwrap().wb.sheet(0).unwrap().charts[0];
    assert_eq!(xwb.series[1].values, "{#N/A}", "undefined call in src_wb must snapshot missing value, not bind to dest workbook's LAMBDA");

    s.execute("window.activate", json!({"index": 0})).unwrap();
    s.execute("edit.cut", json!({"range": "A2:G2"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Target"})).unwrap();
    s.execute("edit.paste", json!({"at": "A2"})).unwrap();
    let target = s.doc().unwrap().wb.sheet(s.doc().unwrap().wb.sheet_index("Target").unwrap()).unwrap();
    assert_eq!(target.charts[0].series[0].values, "=ROWS(Target!B2:D2)", "special built-in ROWS must not be qualified as Sheet1!ROWS");

    // #139-4: Whole-column category ref (`Cats!A:A`) with leading blank rows 1–2 preserves the
    // leading blank entries (`{"","","Jan","Feb","Mar"}`) matching `resolve.rs`.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Cats"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Cats", "range": "A3:A5", "values": [["Jan"], ["Feb"], ["Mar"]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1:A5", "values": [[1], [2], [10], [20], [30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:A5", "type": "column", "at": "B1"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "Sheet1!$A$1:$A$5".into();
        ch.series[0].categories = Some("Cats!A:A".into());
        ch.series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "A1:C5"})).unwrap();
    s.new_workbook();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(
        charts[0].series[0].categories.as_deref(),
        Some("{\"\",\"\",\"Jan\",\"Feb\",\"Mar\"}"),
        "whole-column category snapshot must preserve leading blank rows 1–2"
    );

    // #139-5: Parenthesized range operator `=(Sales!$B$2):(Sales!$D$2)` on multi-area copy
    // `B2,D2` (skipping `C2`) snapshots `{10,20,30}` instead of rebasing endpoints and dropping C2.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "B2:D2", "values": [[10, 20, 30]]})).unwrap();
    s.execute("insert.chart", json!({"range": "B2:D2", "type": "column", "at": "B2"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.series[0].values = "=(Sales!$B$2):(Sales!$D$2)".into();
        ch.series[0].name = None;
    }
    s.execute("edit.copy", json!({"range": "B2,D2"})).unwrap();
    s.new_workbook();
    s.execute("sheet.rename", json!({"sheet": "Sheet1", "name": "Summary"})).unwrap();
    s.execute("edit.paste", json!({"at": "A1"})).unwrap();
    let charts = &s.doc().unwrap().wb.sheet(0).unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].series[0].values, "{10,20,30}", "parenthesized range operator must snapshot C2 rather than dropping it");
}
