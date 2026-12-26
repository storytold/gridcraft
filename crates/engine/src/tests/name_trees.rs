//! Defined names are parsed when they are written: after every kind of write, each stored tree
//! is the parse of its definition's present text.

use super::*;

/// Asserts that every name's stored tree is the parse of its text, and that some name has one.
fn trees_follow_texts(wb: &gridcraft_model::Workbook, step: &str) {
    for (position, n) in wb.names.iter().enumerate() {
        let parsed = gridcraft_formula::parse_name(&n.formula).ok();
        assert_eq!(wb.names.parsed(position).map(|e| &**e), parsed.as_ref(), "{step}: the tree of '{}' is that of '{}'", n.name, n.formula);
    }
    assert!((0..wb.names.len()).any(|position| wb.names.parsed(position).is_some()), "{step}: some name has a tree");
}

fn formula_of(s: &Session, name: &str) -> String {
    s.doc().unwrap().wb.names.iter().find(|n| n.name == name).map(|n| n.formula.clone()).unwrap_or_default()
}

fn sheet_index(s: &Session, name: &str) -> usize {
    s.doc().unwrap().wb.sheet_index(name).unwrap()
}

#[test]
fn every_write_to_the_names_leaves_each_tree_the_parse_of_its_text() {
    let mut s = s();
    s.execute("home.insertSheet", json!({"name": "Spare", "before": 1})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Prices", "before": 2})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Prices"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "4"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let step = |s: &Session, step: &str| trees_follow_texts(&s.doc().unwrap().wb, step);

    // Define: three shapes of definition, and one scoped to a sheet that is deleted below.
    for (name, refers, scope) in [
        ("unit_price", "=Prices!$B$2", None),
        ("rate_card", "=0.2", None),
        ("doubled_total", "=unit_price*2+rate_card", None),
        ("spare_note", "=Spare!$C$3", Some("Spare")),
        ("price_local", "=SUM(Prices!$B$1:$B$3)", Some("Prices")),
    ] {
        let mut params = json!({"name": name, "refersTo": refers});
        if let Some(scope) = scope {
            params["scope"] = json!(scope);
        }
        s.execute("formulas.defineName", params).unwrap();
    }
    s.execute("cell.set", json!({"cell": "B1", "input": "=doubled_total"})).unwrap();
    step(&s, "define");
    assert!((v(&s, "B1").as_f64().unwrap() - 8.2).abs() < 1e-9, "{:?}", v(&s, "B1"));

    // Edit.
    s.execute("formulas.defineName", json!({"name": "rate_card", "refersTo": "=0.35", "oldName": "rate_card"})).unwrap();
    assert_eq!(formula_of(&s, "rate_card"), "0.35");
    step(&s, "edit");
    assert!((v(&s, "B1").as_f64().unwrap() - 8.35).abs() < 1e-9, "{:?}", v(&s, "B1"));

    // Delete, then undo and redo it, and undo it again.
    s.execute("formulas.deleteName", json!({"name": "rate_card"})).unwrap();
    step(&s, "delete");
    assert_eq!(v(&s, "B1"), Value::Error(gridcraft_core::CellError::Name));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(formula_of(&s, "rate_card"), "0.35");
    step(&s, "undo");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(formula_of(&s, "rate_card"), "");
    step(&s, "redo");
    s.execute("edit.undo", json!({})).unwrap();
    step(&s, "undo again");

    // Rename a sheet: the definitions on it are rewritten.
    s.execute("sheet.rename", json!({"sheet": sheet_index(&s, "Prices"), "name": "Costs"})).unwrap();
    assert_eq!(formula_of(&s, "unit_price"), "Costs!$B$2");
    step(&s, "rename a sheet");

    // Delete a sheet before another: its name goes and the later sheet's name shifts its scope.
    let costs = sheet_index(&s, "Costs");
    s.execute("home.deleteSheet", json!({"sheet": sheet_index(&s, "Spare")})).unwrap();
    let wb = &s.doc().unwrap().wb;
    assert!(wb.names.iter().all(|n| n.name != "spare_note"));
    assert!(wb.names.iter().any(|n| n.name == "price_local" && n.scope == Some(costs - 1)));
    step(&s, "delete a sheet");
    assert!((v(&s, "B1").as_f64().unwrap() - 8.35).abs() < 1e-9, "{:?}", v(&s, "B1"));

    // Load from the app's own format and from xlsx.
    for file in ["book.json", "book.xlsx"] {
        let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, file).unwrap();
        let (back, _) = crate::io::open_bytes(file, &bytes).unwrap();
        assert!(back.names.iter().any(|n| n.name == "doubled_total"), "{file}");
        trees_follow_texts(&back, file);
    }
}

// End of File //
