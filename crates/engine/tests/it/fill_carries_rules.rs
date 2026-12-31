//! Fills take conditional formats along with the other formats: the filled cells join the rules of
//! the cells they repeat (#1164).

use gridcraft_engine::Session;
use gridcraft_engine::cf::CfCache;
use gridcraft_engine::core::CellRef;
use serde_json::{Value, json};

fn run(s: &mut Session, cmd: &str, params: Value) {
    s.execute(cmd, params).unwrap_or_else(|e| panic!("{cmd}: {e}"));
}

/// The numbers 1 to 10 in A1:A10 and in B1:B10, and `rule` on `range`.
fn book(range: &str, rule: Value) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows: Vec<Value> = (1..=10).map(|n| json!([n, n])).collect();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": rows}));
    run(&mut s, "home.conditionalFormat", json!({"range": range, "rule": rule}));
    s
}

fn above_five() -> Value {
    json!({"type": "cellIs", "operator": "greater", "value": "5", "preset": "redText"})
}

fn formula(f: &str) -> Value {
    json!({"type": "expression", "formula": f, "preset": "redText"})
}

/// The ranges of every rule, rules separated by ` / `.
fn ranges(s: &Session) -> String {
    let sheet = s.doc().unwrap().wb.sheet(0).unwrap();
    let of = |r: &[gridcraft_engine::core::RangeRef]| r.iter().map(|r| r.a1()).collect::<Vec<_>>().join(",");
    sheet.cond_formats.iter().map(|c| of(&c.ranges)).collect::<Vec<_>>().join(" / ")
}

/// Which of `cells` a rule formats.
fn formatted<const N: usize>(s: &Session, cells: [&str; N]) -> [bool; N] {
    let wb = &s.doc().unwrap().wb;
    let mut cache = CfCache::new();
    cells.map(|c| cache.look(wb, 0, CellRef::parse(c).unwrap()).and_then(|l| l.style).is_some())
}

#[test]
fn a_fill_widens_the_rule_it_starts_from() {
    // The cases measured in #1164, each from one rule on A1:A10.
    let down = |range: &str| ("edit.fillDown", json!({"range": range}));
    let auto = |target: &str| ("edit.autoFill", json!({"source": "A1:A10", "target": target}));
    for ((cmd, params), expected) in [(down("A10:A14"), "A1:A14"), (down("A4:A6"), "A1:A10"), (auto("A1:A15"), "A1:A15"), (auto("A1:C10"), "A1:C10")]
    {
        for rule in [above_five(), formula("=A1>5")] {
            let mut s = book("A1:A10", rule);
            let before = s.doc().unwrap().wb.sheet(0).unwrap().cond_formats.clone();
            run(&mut s, cmd, params.clone());
            assert_eq!(ranges(&s), expected, "{cmd} {params}");
            assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().cond_formats[0].rule, before[0].rule, "{cmd} {params}: written for A1 as before");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().cond_formats, before, "{cmd} {params}: one undo step");
        }
    }
    // A filled copy of the 10 is formatted by the widened rule.
    let mut s = book("A1:A10", formula("=A1>5"));
    run(&mut s, "edit.fillDown", json!({"range": "A10:A14"}));
    assert_eq!(formatted(&s, ["A5", "A6", "A14", "A15"]), [false, true, true, false]);
}

#[test]
fn a_fill_up_or_left_rewrites_the_relative_formula_for_the_new_first_cell() {
    // Each cell of A5:A10 looks at B in its own row; filling up makes A2 the rule's first cell.
    let mut s = book("A5:A10", formula("=B5>5"));
    run(&mut s, "cell.set", json!({"cell": "B3", "input": "9"}));
    let old = ["A5", "A6", "A7", "A10"];
    let before = formatted(&s, old);
    assert_eq!(before, [false, true, true, true]);
    run(&mut s, "edit.fillUp", json!({"range": "A2:A5"}));
    assert_eq!(ranges(&s), "A2:A10");
    assert_eq!(formatted(&s, old), before, "the cells that had the rule keep their results");
    assert_eq!(formatted(&s, ["A2", "A3", "A4"]), [false, true, false], "the filled cells look at their own row");

    // `=A4>5` on A5:A10 looks one row up, which row 1 doesn't have: written for A1 the formula
    // would be an error in every cell, so the rule stays on its cells. So does one that holds the
    // error's name as a text, or as the name of a sheet, or that gets too long with it.
    let long = format!("=A4<>\"{}\"", "x".repeat(8_186));
    for (rule, before) in [("=A4>5", [false, true, true]), ("=A4<>\"#REF!\"", [true; 3]), ("='#REF!'!A4<5", [true; 3]), (&long, [true; 3])] {
        let mut s = book("A5:A10", formula(rule));
        run(&mut s, "home.insertSheet", json!({"name": "#REF!"}));
        run(&mut s, "sheet.activate", json!({"sheet": 0}));
        assert_eq!(formatted(&s, ["A6", "A7", "A10"]), before, "{rule}");
        run(&mut s, "edit.fillUp", json!({"range": "A1:A5"}));
        assert_eq!((ranges(&s).as_str(), formatted(&s, ["A6", "A7", "A10"])), ("A5:A10", before), "{rule}");
    }
}

#[test]
fn rows_a_filter_hides_do_not_get_the_rule() {
    let mut s = Session::new();
    s.new_workbook();
    let rows: Vec<Value> = ["Tag", "keep", "keep", "hide", "keep", "hide", "keep"].iter().map(|t| json!([7, t])).collect();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": rows}));
    run(&mut s, "home.conditionalFormat", json!({"range": "A2", "rule": above_five()}));
    run(&mut s, "selection.set", json!({"range": "A1:B1"}));
    run(&mut s, "data.filter", json!({}));
    run(&mut s, "data.filterBy", json!({"column": "B", "values": ["keep"]}));
    run(&mut s, "edit.fillDown", json!({"range": "A2:A7"}));
    assert_eq!(formatted(&s, ["A2", "A3", "A4", "A5", "A6", "A7", "A8"]), [true, true, false, true, false, true, false], "{}", ranges(&s));
    assert_eq!(ranges(&s), "A2:A3,A5,A7");
}

#[test]
fn a_rule_on_part_of_the_source_repeats_with_the_source() {
    // Two source rows, the rule on the first: every other filled row repeats it.
    let mut s = book("A1", above_five());
    run(&mut s, "edit.autoFill", json!({"source": "A1:B2", "target": "A1:B7"}));
    assert_eq!(ranges(&s), "A1,A3,A5,A7");
    // Upwards the source repeats from its last row.
    let mut s = book("A9", above_five());
    run(&mut s, "edit.autoFill", json!({"source": "A9:A10", "target": "A4:A10"}));
    assert_eq!(ranges(&s), "A9,A7,A5");

    // A rule on the whole source stays one range however long the fill is, and one on part of it
    // does not grow by a range for each of tens of thousands of repeats.
    let mut s = book("A1:A2", above_five());
    run(&mut s, "home.conditionalFormat", json!({"range": "B1", "rule": above_five()}));
    run(&mut s, "edit.autoFill", json!({"source": "A1:B2", "target": "A1:B30000", "mode": "copy"}));
    let rules = &s.doc().unwrap().wb.sheet(0).unwrap().cond_formats;
    assert_eq!(rules[1].ranges.iter().map(|r| r.a1()).collect::<Vec<_>>(), ["A1:A30000"]);
    assert!((1_000..=10_001).contains(&rules[0].ranges.len()), "{}", rules[0].ranges.len());
}

#[test]
fn a_rule_follows_the_fills_that_carry_formats() {
    for (mode, expected) in [("copy", "A1:A15"), ("series", "A1:A15"), ("formats", "A1:A15"), ("values", "A1:A10")] {
        let mut s = book("A1:A10", above_five());
        run(&mut s, "edit.autoFill", json!({"source": "A1:A10", "target": "A1:A15", "mode": mode}));
        assert_eq!(ranges(&s), expected, "{mode}");
    }
    // Filling from cells without a rule leaves the rules of the filled cells alone.
    let mut s = book("A1:A10", above_five());
    run(&mut s, "edit.fillLeft", json!({"range": "A3:B4"}));
    assert_eq!(ranges(&s), "A1:A10");
}
