//! Trace Error takes a formula's references in reading order from the formula itself, so the cell
//! it finds doesn't depend on how the dependency graph orders or merges the formula's areas: the
//! graph keeps a range ending in a function's result (`D4:INDEX(A1:A4,4)`) as one box, which a
//! scan row by row would enter at another error cell. Trace Error scans the references written in
//! the formula, in reading order, first, and only then its other precedents in the graph, the cells
//! the names it reads among them, wherever the name is written (`=Spot+E2` finds E2 before Spot's
//! cell). Excel's order through names is not compared here.

use gridcraft_engine::Session;
use serde_json::json;

/// A new workbook with `names` defined, then `inputs` entered.
fn session(inputs: &[(&str, &str)], names: &[(&str, &str)]) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for (name, refers_to) in names {
        s.execute("formulas.defineName", json!({"name": name, "refersTo": refers_to})).unwrap();
    }
    for (cell, input) in inputs {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s
}

/// The cell Trace Error from `cell` finds the error starting in.
fn source(s: &mut Session, cell: &str) -> String {
    let traced = s.execute("formulas.traceError", json!({"cell": cell})).unwrap();
    traced["source"]["cell"].as_str().unwrap().to_string()
}

#[test]
fn trace_error_takes_the_references_in_reading_order_before_a_ranges_box() {
    // SUM reads A4:D4 and its error comes from D4; B2, inside the box A1:D4, isn't read.
    let mut given = session(&[("D4", "=NA()"), ("B2", "=NA()"), ("F1", "=SUM(D4:INDEX(A1:A4,4))")], &[]);
    assert_eq!(source(&mut given, "F1"), "D4");
    // Three error cells at irregular places, one typed, one reached through a name; operands in
    // other orders. The source found is the first of the formula's own written references, in
    // reading order, that shows the error, and only after them a cell a name reads (H2 finds E2,
    // though Spot is written first); H5 reads the error only through the name (before this change a
    // name gave no precedents, and the search stopped at H5).
    let mut varied = session(
        &[
            ("B3", "#N/A"),
            ("C7", "=NA()"),
            ("E2", "=NA()"),
            ("A5", "4"),
            ("H1", "=SUM(INDEX(A1:A9,7):C7,E2,Spot)"),
            ("H2", "=Spot+E2+C7"),
            ("H3", "=SUM(C7:INDEX(A1:E9,2,5))"),
            ("H4", "=COUNT(A5)+SUM(Spot,INDEX(A1:A9,9):E2)"),
            ("H5", "=SUM(Spot)"),
        ],
        &[("Spot", "=Sheet1!$B$3")],
    );
    for (cell, expected) in [("H1", "C7"), ("H2", "E2"), ("H3", "C7"), ("H4", "E2"), ("H5", "B3")] {
        assert_eq!(source(&mut varied, cell), expected, "from {cell}");
    }
}

#[test]
fn trace_error_takes_the_resized_sum_range_ahead_of_the_criteria_range() {
    // SUMIF and AVERAGEIF read the sum range resized to the criteria range, so the error comes from
    // the cell past the one-cell sum range written; an error in a criteria cell doesn't propagate,
    // and an untaken branch's reference comes after the call. Spelled with a prefix the parser
    // leaves (`_xlws._xlfn.SUMIF`), the evaluator reads the sum range as written, and so does Trace
    // Error.
    for (case, inputs, expected) in [
        ("sum range below the written cell", &[("A1", "#N/A"), ("B2", "#N/A"), ("A2", "1"), ("F1", "=SUMIF(A1:A2,1,B1)")][..], "B2"),
        (
            "an untaken branch after the call",
            &[("A1", "0"), ("A2", "1"), ("B2", "#N/A"), ("D1", "#N/A"), ("F1", "=SUMIF(A1:A2,1,B1)+IF(FALSE,D1,0)")][..],
            "B2",
        ),
        (
            "AVERAGEIF over four rows, the error in the last matching row",
            &[("A3", "#N/A"), ("A4", "x"), ("A5", "y"), ("A6", "y"), ("C4", "7"), ("C6", "#N/A"), ("F1", "=AVERAGEIF(A3:A6,\"y\",C3)")][..],
            "C6",
        ),
        ("a plain SUM, in written order", &[("A1", "#N/A"), ("B2", "#N/A"), ("F1", "=SUM(B2,A1)")][..], "B2"),
        (
            "a prefixed SUMIF, which reads its sum range as written",
            &[("A1", "1"), ("A2", "1"), ("B1", "5"), ("B2", "#N/A"), ("D1", "#N/A"), ("F1", "=_xlws._xlfn.SUMIF(A1:A2,1,B1)+D1")][..],
            "D1",
        ),
    ] {
        let mut s = session(inputs, &[]);
        assert_eq!(source(&mut s, "F1"), expected, "{case}");
    }
}
