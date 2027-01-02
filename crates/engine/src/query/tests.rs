//! Get & Transform: sources (files in a folder of their own, inline text, tables), every applied
//! step, loading, and what a refresh keeps.

use gridcraft_core::{CellRef, Value};
use gridcraft_model::query::{ColType, QuerySource, StepOp};
use serde_json::{Value as Json, json};

use super::{QTable, sources};
use crate::Session;

/// A folder for one test, removed when it ends.
struct Dir(tempfile::TempDir);

impl Dir {
    fn new() -> Dir {
        Dir(tempfile::tempdir().unwrap())
    }
    fn path(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().to_string()
    }
    fn write(&self, name: &str, body: &str) -> String {
        let p = self.path(name);
        std::fs::create_dir_all(std::path::Path::new(&p).parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }
}

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn run(s: &mut Session, id: &str, p: Json) -> Json {
    s.execute(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn error(s: &mut Session, id: &str, p: Json) -> String {
    let before = s.doc().unwrap().wb.clone();
    let e = s.execute(id, p).unwrap_err();
    assert!(!matches!(e, crate::EngineError::Internal(..)), "{id}: {e}");
    let e = e.to_string();
    assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().wb), "{id} failed and changed the workbook");
    e
}

fn cell(s: &Session, sheet: &str, a1: &str) -> Value {
    let wb = &s.doc().unwrap().wb;
    let si = wb.sheet_index(sheet).unwrap_or_else(|| panic!("no sheet {sheet}"));
    wb.sheet(si).unwrap().value(CellRef::parse(a1).unwrap())
}

fn set(s: &mut Session, a1: &str, input: &str) {
    run(s, "cell.set", json!({"cell": a1, "input": input}));
}

fn table(s: &Session, name: &str) -> gridcraft_model::Table {
    let wb = &s.doc().unwrap().wb;
    let (si, ti) = wb.table(name).unwrap_or_else(|| panic!("no table {name}"));
    wb.sheets[si].tables[ti].clone()
}

fn text(csv: &str) -> Json {
    json!({"kind": "text", "text": csv})
}

/// The preview of inline CSV text after `steps`.
fn preview(s: &mut Session, csv: &str, steps: Json) -> Json {
    run(s, "query.preview", json!({"source": text(csv), "steps": steps}))
}

fn preview_error(s: &mut Session, csv: &str, steps: Json) -> String {
    error(s, "query.preview", json!({"source": text(csv), "steps": steps}))
}

fn rows(p: &Json) -> Vec<Vec<Json>> {
    p["rows"].as_array().unwrap().iter().map(|r| r.as_array().unwrap().clone()).collect()
}

fn cols(p: &Json) -> Vec<String> {
    p["columns"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect()
}

#[test]
fn a_csv_file_loads_as_a_table_with_headers_and_types() {
    let dir = Dir::new();
    let path = dir.write("sales.csv", "Region,Units,Code,Date\nNorth,10.5,0301,2026-01-05\nSouth,7,0412,2026-01-06\n");
    let mut s = session();
    let r = run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": path}}));
    assert_eq!((&r["query"], &r["sheet"], &r["table"], &r["range"]), (&json!("sales"), &json!("sales"), &json!("sales"), &json!("A1:D3")));
    assert_eq!(cell(&s, "sales", "A1"), Value::text("Region"));
    assert_eq!(cell(&s, "sales", "B2"), Value::number(10.5));
    assert_eq!(cell(&s, "sales", "C2"), Value::text("0301"), "a code keeps its leading zero");
    assert!(matches!(cell(&s, "sales", "D2"), Value::Number(_)));
    let wb = &s.doc().unwrap().wb;
    let sh = wb.sheet(wb.sheet_index("sales").unwrap()).unwrap();
    assert!(wb.styles.get(sh.style_id(CellRef::parse("D2").unwrap())).num_fmt.as_str().contains('y'), "dates look like dates");
    // One undo takes back the query, the sheet and the table.
    run(&mut s, "edit.undo", json!({}));
    let wb = &s.doc().unwrap().wb;
    assert!(wb.queries.is_empty() && wb.sheet_index("sales").is_none());
}

#[test]
fn text_is_read_by_the_conventions_of_the_region() {
    let mut s = session();
    run(&mut s, "app.region", json!({"region": "es-ES"}));
    let r = run(&mut s, "query.create", json!({"source": text("Fecha;Importe\n31/12/2026;1.234,50\n"), "name": "Ventas"}));
    assert_eq!(r["rows"], 1);
    assert_eq!(cell(&s, "Ventas", "B2"), Value::number(1234.5));
    let date = cell(&s, "Ventas", "A2");
    assert!(matches!(date, Value::Number(_)));
    // The query keeps the region it was made in: a refresh elsewhere reads the same.
    run(&mut s, "app.region", json!({"region": "en-US"}));
    run(&mut s, "query.refresh", json!({"name": "Ventas"}));
    assert_eq!((cell(&s, "Ventas", "A2"), cell(&s, "Ventas", "B2")), (date, Value::number(1234.5)));
}

#[test]
fn a_decimal_point_is_read_as_one_where_the_region_writes_a_comma() {
    let mut s = session();
    run(&mut s, "app.region", json!({"region": "es-ES"}));
    for (name, source) in [
        ("Some", "Fecha;Importe\n31/12/2026;12.5\n01/02/2026;1.250\n"),
        ("Commas", "Fecha,Importe\n31/12/2026,12.500\n01/02/2026,1.25\n"),
        ("Three", "Fecha,Importe\n31/12/2026,12.500\n01/02/2026,1.250\n"),
    ] {
        run(&mut s, "query.create", json!({"source": text(source), "name": name}));
        assert_eq!((cell(&s, name, "B2"), cell(&s, name, "B3")), (Value::number(12.5), Value::number(1.25)), "{name}");
        assert!(matches!(cell(&s, name, "A2"), Value::Number(_)), "the day still comes first");
    }
    // Text that mixes both is the region's.
    run(&mut s, "query.create", json!({"source": text("Importe;Otro\n1.250;12,5\n"), "name": "Region"}));
    assert_eq!(cell(&s, "Region", "A2"), Value::number(1250.0));
}

#[test]
fn a_folder_puts_its_files_together_and_a_refresh_takes_in_new_ones() {
    let dir = Dir::new();
    dir.write("2026-01.csv", "Customer,Amount\nAnn,10\n,\nBob,20\n");
    // Its columns come in another order, with one more.
    dir.write("2026-02.CSV", "Amount,Customer,Note\n5,Ann,late\n");
    dir.write("notes.txt", "not data");
    dir.write("~$2026-02.csv", "left by an open file");
    dir.write("old/2025-12.csv", "Customer,Amount\nCy,1\n");
    let mut s = session();
    let r = run(&mut s, "query.create", json!({"source": {"kind": "folder", "path": dir.path("")}, "name": "All"}));
    assert_eq!((&r["rows"], &r["cols"]), (&json!(4), &json!(4)));
    let row = |s: &Session, r: u32| ["A", "B", "C", "D"].map(|c| cell(s, "All", &format!("{c}{r}")));
    assert_eq!(row(&s, 1), ["Source.Name", "Customer", "Amount", "Note"].map(Value::text));
    assert_eq!(row(&s, 4), [Value::text("2026-02.CSV"), Value::text("Ann"), Value::number(5.0), Value::text("late")]);
    assert_eq!(cell(&s, "All", "A5"), Value::text("2025-12.csv"));
    dir.write("2026-03.csv", "Customer,Amount\nDee,7.5\n");
    assert_eq!(run(&mut s, "data.refreshAll", json!({}))["queries"][0]["rows"], 5);
    assert_eq!(cell(&s, "All", "C5"), Value::number(7.5));
    // A folder without such files is an error, not an empty table over the data.
    let e = error(&mut s, "query.edit", json!({"name": "All", "source": {"kind": "folder", "path": dir.path(""), "extension": "tsv"}}));
    assert!(e.contains(".tsv"), "{e}");
}

#[test]
fn a_folder_of_workbooks_leaves_out_the_one_with_the_query() {
    let dir = Dir::new();
    for (name, amount) in [("jan", 3), ("feb", 4)] {
        let mut s = session();
        run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Customer", "Amount"], [name, amount]]}));
        run(&mut s, "file.saveAs", json!({"path": dir.path(&format!("{name}.xlsx"))}));
    }
    let mut s = session();
    run(&mut s, "file.saveAs", json!({"path": dir.path("summary.xlsx")}));
    let source = json!({"kind": "folder", "path": dir.path(""), "extension": "xlsx"});
    run(&mut s, "query.create", json!({"source": source, "name": "All"}));
    run(&mut s, "file.save", json!({}));
    assert_eq!(run(&mut s, "query.refresh", json!({"name": "All"}))["rows"], 2);
    assert_eq!((cell(&s, "All", "B2"), cell(&s, "All", "C2")), (Value::text("feb"), Value::number(4.0)));
    // One sheet, table or name of one workbook.
    let book = json!({"kind": "workbook", "path": dir.path("jan.xlsx")});
    let items = run(&mut s, "query.items", json!({"source": book}));
    assert_eq!(items["items"][0]["name"], "Sheet1");
    let r = run(&mut s, "query.create", json!({"source": {"kind": "workbook", "path": dir.path("jan.xlsx"), "item": "Sheet1"}, "name": "Jan"}));
    assert_eq!((&r["rows"], &r["cols"]), (&json!(1), &json!(2)));
}

#[test]
fn dates_in_a_workbook_stay_dates() {
    let dir = Dir::new();
    let mut s = session();
    run(
        &mut s,
        "range.setValues",
        json!({"range": "A1", "values": [["Day", "Share", "Hours", "Sold"], [46023, 0.5, 1.5, 3], [46024, 0.25, 0.5, 4]]}),
    );
    for (range, code) in [("A2:A3", "dd/mm/yyyy"), ("B2:B3", "0%"), ("C2:C3", "[h]:mm")] {
        run(&mut s, "home.numberFormat", json!({"range": range, "code": code}));
    }
    run(&mut s, "file.saveAs", json!({"path": dir.path("days.xlsx")}));
    for (name, source) in [
        ("Book", json!({"kind": "workbook", "path": dir.path("days.xlsx"), "item": "Sheet1"})),
        ("Books", json!({"kind": "folder", "path": dir.path(""), "extension": "xlsx"})),
    ] {
        let mut s = session();
        // This workbook counts its days from 1904.
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).date_system = gridcraft_core::DateSystem::D1904;
        run(&mut s, "query.create", json!({"source": source, "name": name}));
        let first = if name == "Books" { ["B2", "C2", "D2", "E2"] } else { ["A2", "B2", "C2", "D2"] };
        assert_eq!(first.map(|a1| cell(&s, name, a1)), [46023.0 - 1462.0, 0.5, 1.5, 3.0].map(Value::number), "{name}");
        let wb = &s.doc().unwrap().wb;
        let sh = wb.sheet(wb.sheet_index(name).unwrap()).unwrap();
        let shown = first.map(|a1| wb.styles.get(sh.style_id(CellRef::parse(a1).unwrap())).num_fmt.as_str().to_string());
        assert!(shown[0].contains('y') && shown[1].ends_with('%') && !shown[2].contains('y') && shown[3] == "General", "{name}: {shown:?}");
    }
}

const DATA: &str = "Name,City,Sales\nAnn,Berlin,10\nBob,Paris,\nAnn,Berlin,10\nCy,,5\n,,\n";

/// `extra` after the steps that give [`DATA`] its headers and a number column.
fn with(extra: Json) -> Json {
    let mut steps = vec![json!({"op": "promoteHeaders"}), json!({"op": "changeType", "columns": [{"column": "Sales", "type": "number"}]})];
    steps.extend(extra.as_array().unwrap().iter().cloned());
    Json::Array(steps)
}

#[test]
fn steps_that_choose_columns() {
    let mut s = session();
    // Remove / choose / rename / reorder / duplicate columns.
    let p = preview(&mut s, DATA, with(json!([{"op": "removeColumns", "columns": ["City"]}])));
    assert_eq!(cols(&p), vec!["Name", "Sales"]);
    let p = preview(&mut s, DATA, with(json!([{"op": "chooseColumns", "columns": ["Sales", "Name"]}])));
    assert_eq!(cols(&p), vec!["Sales", "Name"]);
    let p = preview(&mut s, DATA, with(json!([{"op": "renameColumns", "renames": [{"from": "City", "to": "Town"}]}])));
    assert_eq!(cols(&p), vec!["Name", "Town", "Sales"]);
    let e = preview_error(&mut s, DATA, with(json!([{"op": "renameColumns", "renames": [{"from": "City", "to": "Name"}]}])));
    assert!(e.contains("already exists"), "{e}");
    let p = preview(&mut s, DATA, with(json!([{"op": "reorderColumns", "columns": ["Sales"]}])));
    assert_eq!(cols(&p), vec!["Sales", "Name", "City"]);
    let p = preview(&mut s, DATA, with(json!([{"op": "duplicateColumn", "column": "Name"}])));
    assert_eq!(cols(&p)[3], "Name - Copy");
    let e = preview_error(&mut s, DATA, with(json!([{"op": "removeColumns", "columns": ["Nope"]}])));
    assert!(e.contains("Removed Columns: The column 'Nope'"), "{e}");
}

#[test]
fn steps_that_choose_rows() {
    let mut s = session();
    // Keep / remove rows.
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "keepTopRows", "count": 2}])))["rowCount"], 2);
    assert_eq!(rows(&preview(&mut s, DATA, with(json!([{"op": "keepBottomRows", "count": 1}]))))[0][0], "");
    assert_eq!(rows(&preview(&mut s, DATA, with(json!([{"op": "keepRange", "first": 2, "count": 1}]))))[0][0], "Bob");
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "removeTopRows", "count": 4}])))["rowCount"], 1);
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "removeBottomRows", "count": 99}])))["rowCount"], 0);
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "removeDuplicates"}])))["rowCount"], 4);
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "removeDuplicates", "columns": ["Name"]}])))["rowCount"], 4);
    assert_eq!(preview(&mut s, DATA, with(json!([{"op": "removeBlankRows"}])))["rowCount"], 4);
    let errs = "A\nx\n1\n";
    let p = preview(
        &mut s,
        errs,
        json!([{"op": "promoteHeaders"}, {"op": "changeType", "columns": [{"column": "A", "type": "whole"}]}, {"op": "removeErrors"}]),
    );
    assert_eq!(rows(&p), vec![vec![json!(1.0)]]);
    // Filter: a value list (with null), conditions joined by and / or.
    let p = preview(&mut s, DATA, with(json!([{"op": "filterRows", "column": "Name", "values": ["Ann", null]}])));
    assert_eq!(p["rowCount"], 3);
    let p = preview(&mut s, DATA, with(json!([{"op": "filterRows", "column": "Sales", "conditions": [{"op": "greaterThan", "value": 6}]}])));
    assert_eq!(p["rowCount"], 2);
    let p = preview(
        &mut s,
        DATA,
        with(
            json!([{"op": "filterRows", "column": "City", "conditions": [{"op": "beginsWith", "value": "Be"}, {"op": "equals", "value": "Paris"}], "or": true}]),
        ),
    );
    assert_eq!(p["rowCount"], 3);
    let p = preview(&mut s, DATA, with(json!([{"op": "filterRows", "column": "Sales", "conditions": [{"op": "isNull"}]}])));
    assert_eq!(p["rowCount"], 2);
    // Sort: null first ascending; descending on a second key.
    let p = preview(&mut s, DATA, with(json!([{"op": "sort", "keys": [{"column": "Name"}, {"column": "Sales", "descending": true}]}])));
    assert_eq!(rows(&p).iter().map(|r| r[0].clone()).collect::<Vec<_>>(), vec![json!(""), json!("Ann"), json!("Ann"), json!("Bob"), json!("Cy")]);
}

#[test]
fn steps_that_change_values() {
    let mut s = session();
    // Replace text inside values, and whole values.
    let p = preview(&mut s, DATA, with(json!([{"op": "replaceValues", "columns": ["City"], "find": "er", "replace": "ER"}])));
    assert_eq!(rows(&p)[0][1], "BERlin");
    let p = preview(&mut s, DATA, with(json!([{"op": "replaceValues", "columns": ["Sales"], "find": null, "replace": 0}])));
    assert_eq!(rows(&p)[1][2], 0.0);
    // Split by delimiter (each, left-most, right-most).
    let parts = "Full\na-b-c\nd\n";
    let p = preview(&mut s, parts, json!([{"op": "promoteHeaders"}, {"op": "splitColumn", "column": "Full", "delimiter": "-"}]));
    assert_eq!(cols(&p), vec!["Full.1", "Full.2", "Full.3"]);
    assert_eq!(rows(&p)[1], vec![json!("d"), Json::Null, Json::Null]);
    let p = preview(&mut s, parts, json!([{"op": "promoteHeaders"}, {"op": "splitColumn", "column": "Full", "delimiter": "-", "mode": "rightMost"}]));
    assert_eq!(rows(&p)[0], vec![json!("a-b"), json!("c")]);
    let p = preview(&mut s, parts, json!([{"op": "promoteHeaders"}, {"op": "splitColumn", "column": "Full", "delimiter": "-", "mode": "leftMost"}]));
    assert_eq!(rows(&p)[0], vec![json!("a"), json!("b-c")]);
    // Text transforms.
    let words = "T\n  hello WORLD  \n";
    for (f, want) in [("upper", "  HELLO WORLD  "), ("lower", "  hello world  "), ("proper", "  Hello World  "), ("trim", "hello WORLD")] {
        let p = preview(&mut s, words, json!([{"op": "promoteHeaders"}, {"op": "transformText", "columns": ["T"], "function": f}]));
        assert_eq!(rows(&p)[0][0], want, "{f}");
    }
    let p = preview(&mut s, "T\n\"a\u{7}b\"\n", json!([{"op": "promoteHeaders"}, {"op": "transformText", "columns": ["T"], "function": "clean"}]));
    assert_eq!(rows(&p)[0][0], "ab");
    // Fill down / up.
    let gaps = "A\n1\n\n\n2\n";
    let p = preview(
        &mut s,
        gaps,
        json!([{"op": "promoteHeaders"}, {"op": "replaceValues", "columns": ["A"], "find": "", "replace": null, "whole": true}, {"op": "fillDown", "columns": ["A"]}]),
    );
    assert_eq!(rows(&p).iter().map(|r| r[0].clone()).collect::<Vec<_>>(), vec![json!("1"), json!("1"), json!("1"), json!("2")]);
    let p = preview(
        &mut s,
        gaps,
        json!([{"op": "promoteHeaders"}, {"op": "replaceValues", "columns": ["A"], "find": "", "replace": null, "whole": true}, {"op": "fillUp", "columns": ["A"]}]),
    );
    assert_eq!(rows(&p)[1][0], "2");
}

#[test]
fn steps_that_reshape() {
    let mut s = session();
    // Group By.
    let p = preview(
        &mut s,
        DATA,
        with(json!([{"op": "removeBlankRows"}, {"op": "groupBy", "keys": ["Name"], "aggregations": [
            {"name": "Rows", "op": "count"}, {"name": "Total", "op": "sum", "column": "Sales"},
            {"name": "Avg", "op": "average", "column": "Sales"}, {"name": "Max", "op": "max", "column": "Sales"},
            {"name": "Cities", "op": "countDistinct", "column": "City"}]}])),
    );
    assert_eq!(cols(&p), vec!["Name", "Rows", "Total", "Avg", "Max", "Cities"]);
    assert_eq!(rows(&p)[0], vec![json!("Ann"), json!(2.0), json!(20.0), json!(10.0), json!(10.0), json!(1.0)]);
    // Unpivot drops nulls; transpose; demote headers.
    let wide = "Id,Q1,Q2\n1,5,\n2,6,7\n";
    let p = preview(
        &mut s,
        wide,
        json!([{"op": "promoteHeaders"}, {"op": "changeType", "columns": [{"column": "Q1", "type": "whole"}, {"column": "Q2", "type": "whole"}]}, {"op": "unpivot", "columns": ["Q1", "Q2"]}]),
    );
    assert_eq!(cols(&p), vec!["Id", "Attribute", "Value"]);
    assert_eq!(p["rowCount"], 3);
    let p = preview(&mut s, wide, json!([{"op": "promoteHeaders"}, {"op": "transpose"}]));
    assert_eq!(cols(&p), vec!["Column1", "Column2"]);
    assert_eq!(rows(&p)[1], vec![json!("5"), json!("6")]);
    let p = preview(&mut s, wide, json!([{"op": "promoteHeaders"}, {"op": "demoteHeaders"}]));
    assert_eq!(rows(&p)[0][1], "Q1");
}

#[test]
fn steps_that_add_columns_and_convert() {
    let mut s = session();
    // Index and conditional columns.
    let p = preview(&mut s, DATA, with(json!([{"op": "addIndexColumn", "start": 1}])));
    assert_eq!(rows(&p).iter().map(|r| r[3].clone()).collect::<Vec<_>>(), vec![json!(1.0), json!(2.0), json!(3.0), json!(4.0), json!(5.0)]);
    let p = preview(
        &mut s,
        DATA,
        with(json!([{"op": "addConditionalColumn", "newColumn": "Size", "rules": [
            {"column": "Sales", "op": "greaterOrEqual", "value": 10, "output": {"value": "big"}},
            {"column": "City", "op": "equals", "value": "Paris", "output": {"column": "Name"}}],
            "otherwise": {"value": "small"}}])),
    );
    assert_eq!(
        rows(&p).iter().map(|r| r[3].clone()).collect::<Vec<_>>(),
        vec![json!("big"), json!("Bob"), json!("big"), json!("small"), json!("small")]
    );
    // Change type with a locale.
    let de = "N;D\n1.234,5;31.12.2026\n";
    let p = preview(
        &mut s,
        de,
        json!([{"op": "promoteHeaders"}, {"op": "changeType", "locale": "de-DE", "columns": [{"column": "N", "type": "number"}, {"column": "D", "type": "date"}]}]),
    );
    assert_eq!(rows(&p)[0], vec![json!(1234.5), json!(46387.0)]);
    // Date filters take dates as typed.
    let dated = "D\n2026-01-05\n2026-02-01\n3/1/2026\n";
    let p = preview(
        &mut s,
        dated,
        json!([{"op": "promoteHeaders"}, {"op": "changeType", "columns": [{"column": "D", "type": "date"}]}, {"op": "filterRows", "column": "D", "conditions": [{"op": "greaterThan", "value": "2026-01-31"}]}]),
    );
    assert_eq!(p["rowCount"], 2);
    // The table as an earlier step leaves it.
    let q = json!({"source": {"kind": "text", "text": DATA}, "steps": with(json!([])), "step": 0});
    assert_eq!(cols(&s.execute("query.preview", q).unwrap()), vec!["Column1", "Column2", "Column3"]);
}

#[test]
fn queries_merge_and_append() {
    let mut s = session();
    for (name, csv) in [("Orders", "Id,Cust\n1,a\n2,b\n3,z\n"), ("Customers", "Cust,Name\na,Ann\nb,Bob\nc,Cy\n")] {
        run(&mut s, "query.create", json!({"name": name, "source": text(csv), "load": "connectionOnly"}));
    }
    let orders = json!({"kind": "query", "name": "Orders"});
    let merge = |join: &str| json!([{"op": "mergeQueries", "query": "Customers", "left": ["Cust"], "right": ["Cust"], "join": join, "columns": ["Name"], "prefix": "Customers"}]);
    let mut count = |join: &str| run(&mut s, "query.preview", json!({"source": orders, "steps": merge(join)}));
    let p = count("leftOuter");
    assert_eq!(cols(&p), vec!["Id", "Cust", "Customers.Name"]);
    assert_eq!(rows(&p)[2], vec![json!(3.0), json!("z"), Json::Null]);
    for (join, n) in [("inner", 2), ("rightOuter", 3), ("fullOuter", 4), ("leftAnti", 1), ("rightAnti", 1)] {
        assert_eq!(count(join)["rowCount"], n, "{join}");
    }
    let r = run(&mut s, "query.create", json!({"source": orders, "steps": merge("inner"), "name": "Both"}));
    assert_eq!(r["rows"], 2);
    let r = run(&mut s, "query.create", json!({"source": orders, "steps": [{"op": "appendQueries", "queries": ["Customers"]}], "name": "Stacked"}));
    assert_eq!((&r["rows"], &r["cols"]), (&json!(6), &json!(3)));
    // Queries that read a renamed one follow.
    run(&mut s, "query.edit", json!({"name": "Customers", "newName": "Clients"}));
    let q = s.doc().unwrap().wb.queries.iter().find(|q| q.name == "Both").unwrap().clone();
    assert!(matches!(&q.steps[0].op, StepOp::MergeQueries { query, .. } if query == "Clients"));
    // One that would read itself is refused, not a hang.
    let e = error(&mut s, "query.edit", json!({"name": "Orders", "source": {"kind": "query", "name": "Both"}}));
    assert!(e.contains("cyclic"), "{e}");
}

/// Each query reads the one before twice: read again every time, the last would take 2^30 reads.
#[test]
fn a_chain_of_queries_reads_each_one_once() {
    let mut s = session();
    run(&mut s, "query.create", json!({"name": "Q0", "source": text("A\n1\n"), "load": "connectionOnly"}));
    for i in 1..30 {
        let before = format!("Q{}", i - 1);
        let steps = json!([{"op": "appendQueries", "queries": [before]}, {"op": "keepTopRows", "count": 1}]);
        run(
            &mut s,
            "query.create",
            json!({"name": format!("Q{i}"), "source": {"kind": "query", "name": before}, "steps": steps, "load": "connectionOnly"}),
        );
    }
    assert_eq!(s.doc().unwrap().wb.queries.len(), 30);
}

#[test]
fn a_refresh_keeps_what_the_user_did_to_the_table() {
    let dir = Dir::new();
    let path = dir.write("a.csv", "Item,Price\nx,1\ny,20\n");
    let mut s = session();
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": path}, "name": "Q"}));
    // A calculated column of the user's, a totals row, a format and a filter.
    set(&mut s, "C1", "Double");
    set(&mut s, "C2", "=[@Price]*2");
    set(&mut s, "C3", "=[@Price]*2");
    run(&mut s, "home.numberFormat", json!({"range": "B2:B3", "code": "0.00"}));
    run(&mut s, "table.totalRow", json!({"table": "Q", "on": true}));
    run(&mut s, "table.totalFunction", json!({"table": "Q", "column": "Price", "function": "sum"}));
    run(&mut s, "selection.set", json!({"range": "B2"}));
    run(&mut s, "data.filterBy", json!({"column": "B", "custom": {"op": ">", "value": "5"}}));
    let hidden = |s: &Session, row: u32| {
        let wb = &s.doc().unwrap().wb;
        wb.sheet(wb.sheet_index("Q").unwrap()).unwrap().is_row_hidden(row - 1)
    };
    assert!(hidden(&s, 2) && !hidden(&s, 3), "the filter works before the refresh");

    dir.write("a.csv", "Item,Price\nx,30\ny,2\nz,40\nw,3\n");
    run(&mut s, "query.refresh", json!({"name": "Q"}));
    assert_eq!(table(&s, "Q").range.a1(), "A1:C6");
    assert_eq!(cell(&s, "Q", "C5"), Value::number(6.0), "the user's formula fills the new rows");
    assert_eq!([2, 3, 4, 5, 6].map(|r| hidden(&s, r)), [false, true, false, true, false], "the filter judges the new values");
    assert_eq!(cell(&s, "Q", "B6"), Value::number(70.0), "the total covers the new rows it shows");
    let wb = &s.doc().unwrap().wb;
    let sh = wb.sheet(wb.sheet_index("Q").unwrap()).unwrap();
    let style = |a1: &str| sh.style_id(CellRef::parse(a1).unwrap());
    assert_eq!(style("B5"), style("B2"), "new rows look like the others");

    // And it shrinks again, leaving nothing behind.
    dir.write("a.csv", "Item,Price\nx,9\n");
    run(&mut s, "query.refresh", json!({"name": "Q"}));
    assert_eq!(table(&s, "Q").range.a1(), "A1:C3");
    assert_eq!((cell(&s, "Q", "B3"), cell(&s, "Q", "B4"), cell(&s, "Q", "B6")), (Value::number(9.0), Value::Empty, Value::Empty));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(table(&s, "Q").range.a1(), "A1:C6");
}

#[test]
fn a_refresh_never_overwrites_data_that_is_not_the_querys() {
    let mut s = session();
    run(&mut s, "query.create", json!({"source": text("A\n1\n"), "name": "Q", "sheet": "Sheet1", "cell": "B2"}));
    assert_eq!(cell(&s, "Sheet1", "B3"), Value::number(1.0));
    set(&mut s, "B5", "keep");
    let longer = json!({"name": "Q", "source": text("A\n1\n2\n3\n4\n")});
    assert!(error(&mut s, "query.edit", longer.clone()).contains("overwrite"));
    // Renaming its table keeps it the query's.
    run(&mut s, "table.rename", json!({"table": "Q", "name": "Mine"}));
    set(&mut s, "B5", "");
    run(&mut s, "query.edit", longer);
    assert_eq!(cell(&s, "Sheet1", "B6"), Value::number(4.0));
    // A table made later under that name isn't.
    run(&mut s, "table.convertToRange", json!({"table": "Mine"}));
    run(&mut s, "home.insertSheet", json!({"name": "Other"}));
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Precious"], [1]]}));
    run(&mut s, "insert.table", json!({"range": "A1:A2", "header": true}));
    let other = s.doc().unwrap().wb.active().unwrap().tables[0].name.clone();
    run(&mut s, "table.rename", json!({"table": other, "name": "Mine"}));
    assert!(error(&mut s, "query.refresh", json!({"name": "Q"})).contains("gone"));
}

#[test]
fn a_query_loads_where_it_is_told() {
    let mut s = session();
    let r = run(&mut s, "query.create", json!({"source": text("A\n1\n"), "name": "Q", "load": "connectionOnly"}));
    assert!(r.get("table").is_none() && s.doc().unwrap().wb.sheets.len() == 1);
    run(&mut s, "query.load", json!({"name": "Q"}));
    assert_eq!(cell(&s, "Q", "A2"), Value::number(1.0));
    // Moving the table empties the place it leaves.
    run(&mut s, "query.load", json!({"name": "Q", "sheet": "Sheet1", "cell": "D4"}));
    assert_eq!((cell(&s, "Q", "A2"), cell(&s, "Sheet1", "D5")), (Value::Empty, Value::number(1.0)));
    run(&mut s, "query.load", json!({"name": "Q", "to": "connectionOnly"}));
    assert_eq!(cell(&s, "Sheet1", "D5"), Value::Empty);
    run(&mut s, "review.protectSheet", json!({"sheet": "Sheet1"}));
    assert!(error(&mut s, "query.load", json!({"name": "Q", "sheet": "Sheet1"})).contains("protected"));
}

/// Refresh All goes from the file to the PivotTable: a table with a formula column of the user's,
/// the query that reads it, and the report.
#[test]
fn refresh_all_follows_the_data_and_reports_what_fails() {
    let dir = Dir::new();
    let path = dir.write("a.csv", "Item,Price\nx,1\n");
    let broken = dir.write("b.csv", "K\n1\n");
    let mut s = session();
    // Made first, and it reads what the other loads.
    run(&mut s, "query.create", json!({"source": {"kind": "blank"}, "name": "Reader", "load": "connectionOnly"}));
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": path}, "name": "Data"}));
    set(&mut s, "C1", "Double");
    set(&mut s, "C2", "=[@Price]*2");
    run(&mut s, "query.edit", json!({"name": "Reader", "source": {"kind": "currentWorkbook", "name": "Data"}}));
    run(&mut s, "query.load", json!({"name": "Reader"}));
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": broken}, "name": "Broken"}));
    dir.write("a.csv", "Item,Price\nx,1\ny,5\n");
    std::fs::remove_file(&broken).unwrap();
    let undo = s.doc().unwrap().undo.len();
    let r = run(&mut s, "data.refreshAll", json!({}));
    assert_eq!(cell(&s, "Reader", "C3"), Value::number(10.0), "{r}");
    assert_eq!(r["errors"].as_array().unwrap().len(), 1);
    assert_eq!(r["errors"][0]["query"], "Broken");
    assert!(s.take_ui_requests().iter().any(|u| matches!(u, crate::UiRequest::Message(m) if m.contains("Broken"))), "the window says so too");
    assert_eq!(cell(&s, "Broken", "A2"), Value::number(1.0), "its last data stays");
    assert_eq!(s.doc().unwrap().undo.len(), undo + 1);
}

#[test]
fn an_opened_workbook_reads_files_only_when_allowed() {
    let dir = Dir::new();
    let csv = dir.write("a.csv", "K\n1\n");
    let book = dir.path("book.xlsx");
    let mut s = session();
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": csv}, "name": "Q"}));
    run(&mut s, "file.saveAs", json!({"path": book}));
    let mut s = Session::new();
    run(&mut s, "file.open", json!({"path": book}));
    dir.write("a.csv", "K\n2\n");
    let listed = run(&mut s, "query.list", json!({}));
    assert_eq!((&listed[0]["blocked"], &listed[0]["file"]), (&json!(true), &json!(csv)));
    assert!(error(&mut s, "query.refresh", json!({"name": "Q"})).contains("query.allow"));
    assert_eq!(run(&mut s, "data.refreshAll", json!({}))["errors"][0]["query"], "Q");
    assert_eq!(cell(&s, "Q", "A2"), Value::number(1.0));
    // A macro or a script can't give the consent.
    let script = json!({"commands": [{"command": "query.allow", "params": {}}]});
    assert!(s.execute("automate.runScript", script).is_err());
    assert!(!s.doc().unwrap().queries_allowed);
    run(&mut s, "query.allow", json!({}));
    run(&mut s, "query.refresh", json!({"name": "Q"}));
    assert_eq!(cell(&s, "Q", "A2"), Value::number(2.0));
}

/// The path is inside `source`, where the checks on a command's `path` don't look.
#[test]
fn scripts_and_automation_roots_confine_queries() {
    let dir = Dir::new();
    let outside = dir.write("secret.csv", "K\n1\n");
    let inside = dir.write("in/a.csv", "K\n1\n");
    let mut s = session();
    for source in [json!({"kind": "csv", "path": outside}), json!({"kind": "folder", "path": dir.path("")})] {
        let step = json!({"commands": [{"command": "query.create", "params": {"source": source}}]});
        let e = s.execute("automate.runScript", step).unwrap_err().to_string();
        assert!(!e.contains("missing"), "{e}");
        let roots = crate::file_access::AutomationRoots::new(Some(&dir.0.path().join("in")), None).unwrap().unwrap();
        crate::file_access::confine(Some(&roots), || {
            let e = error(&mut s, "query.create", json!({"source": source}));
            assert!(e.contains("read root"), "{e}");
        });
    }
    let roots = crate::file_access::AutomationRoots::new(Some(&dir.0.path().join("in")), None).unwrap().unwrap();
    crate::file_access::confine(Some(&roots), || {
        run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": inside}}));
        run(&mut s, "query.create", json!({"source": {"kind": "folder", "path": dir.path("in")}}));
    });
}

/// A table on Sheet1 from A1: `a` and `b` of the query, then the user's `mine` = `=B2*10`.
fn with_a_column_of_the_users(source: &str) -> Session {
    let mut s = session();
    run(&mut s, "query.create", json!({"source": text(source), "name": "Q", "sheet": "Sheet1"}));
    set(&mut s, "C1", "mine");
    for r in 2..=3 {
        set(&mut s, &format!("C{r}"), &format!("=B{r}*10"));
    }
    s
}

/// Query `Q` with other data: a row of names over rows of numbers.
fn with_data(csv: &str) -> Json {
    let names = csv.lines().next().unwrap().split(',');
    let types: Vec<Json> = names.map(|n| json!({"column": n, "type": "number"})).collect();
    json!({"name": "Q", "source": text(csv), "steps": [{"op": "promoteHeaders"}, {"op": "changeType", "columns": types}]})
}

fn headers(s: &Session) -> Vec<String> {
    table(s, "Q").columns.iter().map(|c| c.name.clone()).collect()
}

#[test]
fn what_points_at_a_column_follows_it_when_a_refresh_moves_it() {
    let mut s = with_a_column_of_the_users("a,b\n1,2\n3,4");
    set(&mut s, "H1", "=SUM(C2:C3)");
    set(&mut s, "H2", "=SUM(A2:A3)");
    run(&mut s, "data.validation", json!({"range": "B2:C3", "type": "whole", "operator": "greaterThan", "formula1": "0"}));
    // `new` comes in before the user's column.
    run(&mut s, "query.edit", with_data("a,b,new\n1,2,7\n3,4,8"));
    assert_eq!(headers(&s), ["a", "b", "new", "mine"]);
    assert!(s.doc().unwrap().wb.sheets[0].cols.get(&2).is_some_and(|c| c.size.is_some()), "a column that comes later is fitted too");
    assert_eq!((cell(&s, "Sheet1", "D3"), cell(&s, "Sheet1", "H1")), (Value::number(40.0), Value::number(60.0)));
    let covered = |s: &Session, a1: &str| {
        let sh = &s.doc().unwrap().wb.sheets[0];
        sh.validations.iter().flat_map(|v| &v.ranges).any(|r| r.contains(CellRef::parse(a1).unwrap()))
    };
    assert!(covered(&s, "B3") && !covered(&s, "C2") && covered(&s, "D3"));
    // `a` goes: the others move left, and what read it says so.
    run(&mut s, "query.edit", with_data("b,new\n2,7\n4,8"));
    assert_eq!(headers(&s), ["b", "new", "mine"]);
    assert_eq!((cell(&s, "Sheet1", "C3"), cell(&s, "Sheet1", "H1")), (Value::number(40.0), Value::number(60.0)));
    assert_eq!(cell(&s, "Sheet1", "H2"), Value::Error(gridcraft_core::CellError::Ref));
}

#[test]
fn ranges_over_a_tables_columns_follow_them() {
    let formula = |s: &Session, a1: &str| {
        let sh = &s.doc().unwrap().wb.sheets[0];
        sh.cell(CellRef::parse(a1).unwrap()).unwrap().formula.as_ref().unwrap().text.to_string()
    };
    let was = ["SUM(B2:C3)", "SUM(C2:C50)", "SUM(C:C)", "SUM(A:C)", "SUM(D2:D3)", "SUM(K2:K3)", "SUM(A2:K3)", "SUM(A2:A3)", "XFD2"];
    let begin = || {
        let mut s = with_a_column_of_the_users("a,b\n1,2\n3,4");
        for (r, f) in was.iter().enumerate() {
            set(&mut s, &format!("M{}", r + 1), &format!("={f}"));
        }
        s
    };
    let all = |s: &Session| (1..=was.len()).map(|r| formula(s, &format!("M{r}"))).collect::<Vec<_>>();
    let mut s = begin();
    run(&mut s, "query.edit", with_data("a,b,new,more\n1,2,7,9\n3,4,8,9"));
    let wider = ["SUM(B2:E3)", "SUM(E2:E50)", "SUM(E:E)", "SUM(A:E)", "SUM(D2:D3)", "SUM(K2:K3)", "SUM(A2:K3)", "SUM(A2:A3)", "XFD2"];
    assert_eq!(all(&s), wider);
    // And back when the query loses them, but for what came to point at one of them.
    run(&mut s, "query.edit", with_data("a,b\n1,2\n3,4"));
    let back: Vec<&str> = was.iter().map(|f| if *f == "SUM(D2:D3)" { "SUM(#REF!)" } else { f }).collect();
    assert_eq!(all(&s), back);
    // One goes and two come.
    run(&mut s, "query.edit", with_data("b,x,y\n2,7,9\n4,8,9"));
    let moved = ["SUM(A2:D3)", "SUM(D2:D50)", "SUM(D:D)", "SUM(A:D)"];
    assert_eq!(all(&s)[..4], moved);
    assert_eq!(all(&s)[5..], ["SUM(K2:K3)", "SUM(A2:K3)", "SUM(#REF!)", "XFD2"]);
    // With something else under the table, what goes past its rows stays, as in Excel.
    let mut s = begin();
    set(&mut s, "C9", "5");
    run(&mut s, "query.edit", with_data("a,b,new,more\n1,2,7,9\n3,4,8,9"));
    assert_eq!(all(&s)[..4], ["SUM(B2:E3)", "SUM(C2:C50)", "SUM(C:C)", "SUM(A:C)"]);
}

#[test]
fn formulas_follow_a_header_that_a_refresh_gives_back() {
    let mut s = with_a_column_of_the_users("a,b\n1,2\n3,4");
    set(&mut s, "C2", "=[@b]*10");
    set(&mut s, "C3", "=[@b]*10");
    set(&mut s, "H1", "=SUM(Q[b])");
    // Each under the header the other had.
    set(&mut s, "A1", "z");
    set(&mut s, "B1", "a");
    set(&mut s, "A1", "b");
    run(&mut s, "query.edit", with_data("a,b\n1,2\n3,4\n5,6"));
    assert_eq!(headers(&s), ["a", "b", "mine"]);
    assert_eq!((cell(&s, "Sheet1", "H1"), cell(&s, "Sheet1", "C4")), (Value::number(12.0), Value::number(60.0)));
}

#[test]
fn a_new_column_of_the_query_gives_way_to_the_users() {
    let mut s = with_a_column_of_the_users("a,b\n1,2\n3,4");
    set(&mut s, "H1", "=SUM(Q[mine])");
    run(&mut s, "query.edit", with_data("a,b,Mine\n1,2,7\n3,4,8"));
    for _ in 0..2 {
        run(&mut s, "query.refresh", json!({"name": "Q"}));
        assert_eq!(headers(&s), ["a", "b", "Mine2", "mine"]);
        assert_eq!((cell(&s, "Sheet1", "C2"), cell(&s, "Sheet1", "H1")), (Value::number(7.0), Value::number(60.0)));
    }
}

#[test]
fn a_query_knows_its_table_and_columns_whatever_they_are_called() {
    let dir = Dir::new();
    let book = dir.path("book.xlsx");
    let mut s = with_a_column_of_the_users("a,b\n1,2\n3,4");
    // Every header typed over, before and after saving, and the data all new.
    set(&mut s, "A1", "first");
    set(&mut s, "B1", "second");
    run(&mut s, "file.saveAs", json!({"path": book}));
    let mut s = Session::new();
    run(&mut s, "file.open", json!({"path": book}));
    run(&mut s, "query.edit", with_data("a,b\n5,6\n7,8"));
    assert_eq!(headers(&s), ["a", "b", "mine"]);
    assert_eq!((cell(&s, "Sheet1", "A3"), cell(&s, "Sheet1", "C3")), (Value::number(7.0), Value::number(80.0)));
    // A column moved by hand is still the query's.
    run(&mut s, "sheet.moveColumns", json!({"cols": "A:A", "before": 2}));
    run(&mut s, "query.edit", with_data("a,b\n9,1\n9,2"));
    assert_eq!(headers(&s), ["b", "a", "mine"]);
    assert_eq!(cell(&s, "Sheet1", "B2"), Value::number(9.0));
    // A result with nothing the table shows changes nothing.
    run(&mut s, "selection.set", json!({"range": "B1:B3"}));
    run(&mut s, "home.deleteCells", json!({"range": "B1:B3", "shift": "left"}));
    run(&mut s, "query.refresh", json!({"name": "Q"}));
    assert!(error(&mut s, "query.edit", with_data("a\n5")).contains("none of the columns"));
    // Another table put under its name isn't the query's to write over or to delete.
    run(&mut s, "table.convertToRange", json!({"table": "Q"}));
    run(&mut s, "insert.table", json!({"range": "A1:B3", "name": "Q", "header": true}));
    assert!(error(&mut s, "query.refresh", json!({"name": "Q"})).contains("is gone"));
    run(&mut s, "query.delete", json!({"name": "Q", "deleteTable": true}));
    assert_eq!(headers(&s), ["b", "mine"]);
}

#[test]
fn refresh_all_follows_formulas_and_names() {
    let dir = Dir::new();
    let path = dir.write("a.csv", "K\n1\n");
    let mut s = session();
    // The reader of each is made first, so the order of the queries isn't the one that works.
    run(&mut s, "query.create", json!({"source": text("x"), "name": "ByFormula", "load": "connectionOnly"}));
    run(&mut s, "query.create", json!({"source": text("x"), "name": "ByName", "load": "connectionOnly"}));
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": path}, "name": "Data", "sheet": "Sheet1"}));
    run(&mut s, "sheet.activate", json!({"sheet": 0}));
    set(&mut s, "D1", "Double");
    set(&mut s, "D2", "=F2*2");
    set(&mut s, "F2", "=A2");
    run(&mut s, "insert.table", json!({"range": "D1:D2", "name": "Derived", "header": true}));
    run(&mut s, "formulas.defineName", json!({"name": "Area", "refersTo": "=Sheet1!$A$1:$A$2"}));
    run(&mut s, "query.edit", json!({"name": "ByFormula", "steps": [], "source": {"kind": "currentWorkbook", "name": "Derived"}}));
    run(&mut s, "query.load", json!({"name": "ByFormula"}));
    run(&mut s, "query.edit", json!({"name": "ByName", "steps": [], "source": {"kind": "currentWorkbook", "name": "Area"}}));
    run(&mut s, "query.load", json!({"name": "ByName"}));
    dir.write("a.csv", "K\n5\n");
    run(&mut s, "data.refreshAll", json!({}));
    assert_eq!((cell(&s, "ByFormula", "A2"), cell(&s, "ByName", "A2")), (Value::number(10.0), Value::number(5.0)));
    // A cell the table only comes to hold when it grows.
    run(&mut s, "sheet.activate", json!({"sheet": 0}));
    set(&mut s, "F2", "=A3");
    dir.write("a.csv", "K\n5\n7\n");
    run(&mut s, "data.refreshAll", json!({}));
    assert_eq!(cell(&s, "ByFormula", "A2"), Value::number(14.0));
}

/// A total over a column with a value that couldn't be read says so, whichever the total.
#[test]
fn a_total_does_not_leave_an_error_out() {
    let mut s = session();
    for op in ["sum", "average", "median", "min", "max"] {
        let steps = json!([
            {"op": "promoteHeaders"},
            {"op": "changeType", "columns": [{"column": "v", "type": "number"}]},
            {"op": "groupBy", "keys": ["k"], "aggregations": [{"name": "t", "op": op, "column": "v"}]},
        ]);
        let p = json!({"source": text("k,v\na,10\na,oops\nb,3"), "steps": steps, "name": op});
        let made = run(&mut s, "query.create", p);
        assert_eq!(made["errors"], json!(1), "{op}: {made}");
        assert_eq!((cell(&s, op, "B2"), cell(&s, op, "B3")), (Value::Empty, Value::number(3.0)), "{op}");
    }
}

#[test]
fn a_columns_id_is_never_anothers() {
    let mut s = session();
    run(&mut s, "insert.table", json!({"range": "H1:H2", "name": "Other"}));
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().tables[0].columns[0].query_field_id = Some(u32::MAX);
    run(&mut s, "query.create", json!({"source": text("a,b\n1,2"), "name": "Q", "sheet": "Sheet1", "cell": "A1"}));
    run(&mut s, "query.edit", with_data("b,a\n4,3"));
    assert_eq!(headers(&s), ["a", "b"]);
    assert_eq!((cell(&s, "Sheet1", "A2"), cell(&s, "Sheet1", "B2")), (Value::number(3.0), Value::number(4.0)));
}

#[test]
fn a_renamed_query_cant_come_to_read_itself() {
    let mut s = session();
    run(&mut s, "query.create", json!({"source": text("a\n1"), "name": "Q"}));
    run(&mut s, "query.create", json!({"source": {"kind": "query", "name": "Q"}, "name": "Next"}));
    for of in ["Q", "Next"] {
        let p = json!({"name": "Q", "newName": "R", "source": {"kind": "query", "name": of}});
        assert!(error(&mut s, "query.edit", p).contains("cyclic"), "{of}");
    }
}

#[test]
fn rows_that_dont_fit_are_an_error() {
    use super::{MAX_ROWS, QTable};
    let wb = gridcraft_model::Workbook::new();
    let mut cx = super::EvalCx::new(&wb, Ok(()));
    let mut apply = |t: QTable, op: Json| super::steps::apply(&mut cx, t, &serde_json::from_value(op).unwrap());
    let rows = |n: usize| {
        let mut t = QTable::with_columns(vec!["a".into(), "b".into()]);
        t.rows = vec![vec![Value::number(1.0); 2]; n];
        t
    };
    assert!(apply(rows(MAX_ROWS), json!({"op": "demoteHeaders"})).is_err());
    assert!(apply(rows(MAX_ROWS / 2 + 1), json!({"op": "unpivot", "columns": ["a", "b"]})).is_err());
}

#[test]
fn hostile_parameters_are_errors_not_panics() {
    let mut s = session();
    let dir = Dir::new();
    let empty = dir.write("empty.csv", "");
    for (id, p) in [
        ("query.create", json!({})),
        ("query.create", json!({"source": {"kind": "nope"}})),
        ("query.create", json!({"source": {"kind": "csv", "path": dir.path("missing.csv")}})),
        ("query.create", json!({"source": {"kind": "csv", "path": dir.path("")}})),
        ("query.create", json!({"source": {"kind": "folder", "path": empty}})),
        ("query.create", json!({"source": {"kind": "text", "text": "a", "delimiter": "toolong"}})),
        ("query.create", json!({"source": text("a"), "cell": "A1"})),
        ("query.create", json!({"source": text("a"), "sheet": "Sheet1", "cell": "XFE1"})),
        ("query.create", json!({"source": text("a"), "sheet": "Sheet1", "cell": "A1048576"})),
        ("query.create", json!({"source": text("a"), "name": "x".repeat(500)})),
        ("query.edit", json!({"name": "none"})),
        ("query.load", json!({})),
        ("query.refresh", json!({})),
    ] {
        error(&mut s, id, p);
    }
    let big = u64::MAX;
    for step in [
        json!({"op": "keepRange", "first": big, "count": big}),
        json!({"op": "removeTopRows", "count": big}),
        json!({"op": "addIndexColumn", "start": i64::MAX, "step": i64::MAX}),
        json!({"op": "splitColumn", "column": "Column1", "delimiter": ""}),
        json!({"op": "splitColumn", "column": "Column1", "delimiter": ",", "count": u32::MAX}),
        json!({"op": "groupBy", "keys": [], "aggregations": []}),
        json!({"op": "transpose"}),
        json!({"op": "chooseColumns", "columns": []}),
    ] {
        let r = s.execute("query.preview", json!({"source": text("a\nb"), "steps": [step], "step": big}));
        assert!(!matches!(r, Err(crate::EngineError::Internal(..))), "{r:?}");
    }
    // A file with nothing in it loads as an empty table.
    run(&mut s, "query.create", json!({"source": {"kind": "csv", "path": empty}}));
    assert!(matches!(&s.doc().unwrap().wb.queries[0].source, QuerySource::Csv { .. }));
}

#[test]
fn a_value_that_cant_be_read_is_left_empty_and_a_deleted_column_stays_out() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({}));
    let steps = json!([{"op": "promoteHeaders"}, {"op": "changeType", "columns": [{"column": "A", "type": "whole"}]}]);
    let source = json!({"kind": "text", "text": "A,B,C\n1,x,y\nTotal,z,w\n"});
    let made = run(&mut s, "query.create", json!({"name": "q", "source": source, "steps": steps, "sheet": "Sheet1", "cell": "A1"}));
    assert_eq!(made["errors"], 1, "{made}");
    assert_eq!((cell(&s, "Sheet1", "A2"), cell(&s, "Sheet1", "A3")), (Value::number(1.0), Value::Empty));
    run(&mut s, "home.deleteColumns", json!({"range": "B:B"}));
    let again = run(&mut s, "query.refresh", json!({"name": "q"}));
    assert_eq!((&again["range"], cell(&s, "Sheet1", "B1")), (&json!("A1:B3"), Value::text("C")));
}

/// What the texts among a workbook's numbers and dates, and its errors, do to the types of a query.
#[test]
fn a_text_or_an_error_among_a_workbooks_numbers_does_not_make_texts_of_them() {
    let source = QuerySource::CurrentWorkbook { name: "T".into() };
    let mut raw = QTable::with_columns(["Error", "Mixed", "Date", "Written"].map(String::from).to_vec());
    raw.types[2] = ColType::Date;
    let error = Value::Error(gridcraft_core::CellError::NA);
    raw.push_row(vec![Value::number(1.5), Value::number(2.5), Value::number(46056.0), Value::number(1.0)]);
    raw.push_row(vec![error, Value::text("pending"), Value::text("no date"), Value::text("2")]);
    let steps = sources::auto_steps(&source, &raw, gridcraft_core::region::lookup("es-ES"), gridcraft_core::DateSystem::D1900);
    let typed: Vec<(String, ColType)> = steps
        .iter()
        .flat_map(|s| match &s.op {
            StepOp::ChangeType { columns, .. } => columns.iter().map(|c| (c.column.clone(), c.col_type)).collect(),
            _ => vec![],
        })
        .collect();
    assert_eq!(typed, [("Error".to_string(), ColType::Number), ("Written".to_string(), ColType::Number)]);
}
