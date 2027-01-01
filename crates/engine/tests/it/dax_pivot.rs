//! `dataModel.createPivot`: a model-backed PivotTable written as a worksheet PivotTable — the
//! report cells, the conversion to the pivot-cache spec, and the pivot parts in the saved package.

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_engine::{EngineError, Session};
use gridcraft_xlsx::read_model_pivots;
use serde_json::{Value as Json, json};

const MODEL: &str = r##"{
    "tables": [{"name":"Sales",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Category","data_type":"String"},
                           {"name":"Channel","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East","A","Web",10],["East","B","Web",20],["West","A","Store",30],["West","B","Store",40]]}],
    "relationships": [],
    "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales","format":"#,##0.00"}]
}"##;

/// A model whose explicit measure takes `Sum of Amount`, so the implicit measure over `Amount`
/// is named `Sum of Amount2` — the same caption an implicit measure over `Amount2` would get.
const AMBIGUOUS_IMPLICIT: &str = r##"{
    "tables": [{"name":"Sales",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Amount2","data_type":"Double"}],
                "rows":[["East",10,100],["East",20,200],["West",30,300],["West",40,400]]}],
    "relationships": [],
    "measures": [{"name":"Sum of Amount","formula":"1","table":"Sales"}]
}"##;

fn load() -> Session {
    load_json(MODEL)
}

/// A session holding `model` (the same JSON `dataModel.load` takes).
fn load_json(model: &str) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("dataModel.load", json!({"json": model})).expect("load model");
    s
}

fn create(s: &mut Session, params: Json) -> Json {
    s.execute("dataModel.createPivot", params).expect("create pivot")
}

fn cell(s: &Session, row: u32, col: u32) -> String {
    s.doc().expect("doc").wb.sheet(0).expect("sheet").value(CellRef::new(row, col)).display()
}

/// The sheet as a grid of display strings, `rows` by `cols`, from `(row, col)`.
fn grid(s: &Session, row: u32, col: u32, rows: u32, cols: u32) -> Vec<Vec<String>> {
    (0..rows).map(|r| (0..cols).map(|c| cell(s, row + r, col + c)).collect()).collect()
}

/// A report rectangle: its top-left cell, rows and columns.
type Rect = (CellRef, u32, u32);

/// Every non-empty cell of the `old` rectangle that the `new` one does not cover: after a re-apply a
/// report of another shape must leave nothing of the previous one behind.
fn stale_cells(s: &Session, old: Rect, new: Rect) -> Vec<String> {
    let end = |(at, rows, cols): Rect| CellRef::new(at.row + rows - 1, at.col + cols - 1);
    let (old_at, new_at) = (old.0, new.0);
    let covered = RangeRef::new(new_at, end(new));
    let mut stale = Vec::new();
    for row in old_at.row..=end(old).row {
        for col in old_at.col..=end(old).col {
            let at = CellRef::new(row, col);
            let text = cell(s, row, col);
            if !covered.contains(at) && !text.is_empty() {
                stale.push(format!("{}={text}", at.a1()));
            }
        }
    }
    stale
}

#[test]
fn a_row_field_a_column_field_a_filter_and_totals_write_the_report_grid() {
    let mut s = load();
    let reply = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]"],
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web"]}],
            "grand_totals": true,
            "layout": "tabular",
            "at": "H3",
        }),
    );
    assert_eq!(reply["name"], json!("ModelPivot1"));
    assert_eq!(reply["sheet"], json!("Sheet1"));
    assert_eq!(reply["at"], json!("H3"), "the pivot starts at the requested cell");
    assert_eq!(reply["rows"], json!(3), "one header row and two report rows");
    assert_eq!(reply["columns"], json!(4));
    assert_eq!(reply["values"], json!(["Total Sales"]));
    assert_eq!(reply["cached"], json!(true), "the workbook now carries the pivot parts");

    // The page field takes two rows above the body: its caption, then the selected item.
    assert_eq!(grid(&s, 2, 7, 2, 1), vec![vec!["Channel"], vec!["Web"]]);
    // The body: the label column, the two column groups and the grand total. The filter leaves
    // the East rows only.
    let body = grid(&s, 4, 7, 3, 4);
    assert_eq!(body, vec![vec!["Region", "A", "B", "Grand Total"], vec!["East", "10", "20", "30"], vec!["Grand Total", "10", "20", "30"],]);
    // The value columns carry the measure's number format; the header and labels don't.
    let wb = &s.doc().expect("doc").wb;
    let sheet = wb.sheet(0).expect("sheet");
    let format = |row: u32, col: u32| wb.styles.get(sheet.style_id(CellRef::new(row, col))).num_fmt.as_str().to_string();
    assert_eq!(format(5, 8), "#,##0.00");
    assert_eq!(format(5, 9), "#,##0.00");
    assert_eq!(format(4, 7), "General", "the header keeps the sheet style");
}

#[test]
fn two_row_fields_write_subtotal_and_grand_total_rows() {
    let mut s = load();
    let reply = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]", "Sales[Category]"],
            "row_subtotals": true,
            "grand_totals": true,
            "layout": "outline",
        }),
    );
    assert_eq!(reply["at"], json!("A3"), "A3 is the default location");
    assert_eq!(reply["rows"], json!(8));
    assert_eq!(reply["columns"], json!(3));
    let body = grid(&s, 2, 0, 8, 3);
    assert_eq!(
        body,
        vec![
            vec!["Region", "Category", "Total Sales"],
            vec!["East", "A", "10"],
            vec!["", "B", "20"],
            vec!["East Total", "", "30"],
            vec!["West", "A", "30"],
            vec!["", "B", "40"],
            vec!["West Total", "", "70"],
            vec!["Grand Total", "", "100"],
        ]
    );
}

#[allow(clippy::cognitive_complexity)] // Asserts every part and slot the written package must carry.
#[test]
fn the_package_carries_the_pivot_table_and_cache_definitions() {
    let mut s = load();
    let params = json!({
        "measure": "Total Sales",
        "row_fields": ["Sales[Region]"],
        "column_fields": ["Sales[Category]"],
        "filters": [{"field": "Sales[Channel]", "allowed": ["Web", "Store"], "include_blank": true}],
        "column_subtotals": false,
        "grand_totals": true,
        "name": "By Region",
        "at": "H3",
    });
    let (reply, package) = gridcraft_engine::cmd::dax_pivot::write_pivot(&mut s, &params).expect("write pivot");
    assert_eq!(reply["name"], json!("By Region"));
    let package = package.expect("the pivot parts are written");

    // The workbook itself keeps the parts, so an ordinary save writes them too.
    let kept: Vec<String> = s
        .doc()
        .expect("doc")
        .wb
        .preserved
        .as_ref()
        .map(|preserved| preserved.parts.iter().map(|part| part.name.clone()).collect())
        .unwrap_or_default();
    assert!(kept.iter().any(|name| name.starts_with("xl/pivotTables/pivotTable")), "{kept:?}");
    assert!(kept.iter().any(|name| name.starts_with("xl/pivotCache/pivotCacheDefinition")), "{kept:?}");

    // The package holds the two definitions Excel needs, their relationships and the model
    // connection, and the workbook declares the cache.
    let names: Vec<String> = {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package.clone())).expect("zip");
        (0..archive.len()).map(|i| archive.by_index(i).expect("entry").name().expect("entry name").to_string()).collect()
    };
    assert!(names.iter().any(|name| name.starts_with("xl/pivotTables/pivotTable")), "{names:?}");
    assert!(names.iter().any(|name| name.starts_with("xl/pivotCache/pivotCacheDefinition")), "{names:?}");
    assert!(names.iter().any(|name| name == "xl/connections.xml"), "{names:?}");
    assert!(names.iter().any(|name| name.starts_with("xl/pivotTables/_rels/")), "{names:?}");
    let workbook = {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package.clone())).expect("zip");
        let mut file = archive.by_name("xl/workbook.xml").expect("workbook part");
        let mut text = String::new();
        std::io::Read::read_to_string(&mut file, &mut text).expect("workbook xml");
        text
    };
    assert!(workbook.contains("<pivotCaches>"), "the workbook declares the cache: {workbook}");
    // The model extension is only written when a table resolves to a worksheet connection; this
    // workbook has none, and Excel refuses an extension whose connections are empty, so it is
    // omitted rather than emitted blank.
    assert!(!workbook.contains("connection=\"\""), "no empty connection attribute: {workbook}");
    assert!(!workbook.contains("x15:modelTables"), "no model tables without a connection: {workbook}");

    // Reading the package back gives the same pivot: the axes, the filter with blank, the value
    // and the totals the command was asked for.
    let (parts, report) = read_model_pivots(&package).expect("read model pivots");
    assert_eq!(parts.len(), 1);
    assert!(
        report.warnings.iter().any(|warning| warning.contains("measure formulas were not read")),
        "the reader says the formulas live in the model database: {:?}",
        report.warnings
    );
    let part = &parts[0];
    assert_eq!(part.sheet, "Sheet1");
    assert_eq!(part.location, CellRef::new(4, 7), "the body sits below the page field");
    assert_eq!(part.spec.name, "By Region");
    assert_eq!(part.spec.cache_id, 1);
    assert_eq!(part.spec.row_fields.len(), 1);
    assert_eq!(part.spec.row_fields[0].column, "Region");
    assert_eq!(part.spec.column_fields.len(), 1);
    assert_eq!(part.spec.column_fields[0].column, "Category");
    assert_eq!(part.spec.values.len(), 1);
    assert_eq!(part.spec.values[0].measure, "Total Sales");
    // The cache writer stores `numFmtId="0"` for every field, so the format the engine passed in
    // the spec does not survive a read; the report cells carry it (the grid test checks that).
    assert_eq!(part.spec.filters.len(), 1);
    assert!(part.spec.filters[0].include_blank, "the blank shared item becomes include_blank");
    assert_eq!(part.spec.filters[0].allowed.len(), 2, "the two values; blank is reported by include_blank");
    assert!(part.spec.grand_totals);
    assert_eq!(part.spec.measures.len(), 1);
    assert_eq!(part.spec.measures[0].name, "Total Sales", "the cache names the measure; its formula lives in the model database");
    assert_eq!(part.spec.tables.len(), 1);
    assert_eq!(part.spec.tables[0].columns.len(), 4, "every model column is declared, used or not");
}

#[test]
fn a_second_pivot_gets_its_own_name_and_cache() {
    let mut s = load();
    let first = create(&mut s, json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"], "at": "A1"}));
    let second = create(&mut s, json!({"measure": "Total Sales", "column_fields": ["Sales[Category]"], "at": "F1"}));
    assert_eq!(first["name"], json!("ModelPivot1"));
    assert_eq!(second["name"], json!("ModelPivot2"), "the first pivot's name is taken");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().expect("doc").wb).expect("save");
    let (parts, _) = read_model_pivots(&bytes).expect("read model pivots");
    assert_eq!(parts.len(), 2);
    assert_ne!(parts[0].spec.cache_id, parts[1].spec.cache_id, "each PivotTable has its own cache");
    assert_ne!(parts[0].spec.name, parts[1].spec.name);
}

#[test]
fn the_edit_is_one_undo_step() {
    let mut s = load();
    create(&mut s, json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"]}));
    assert_eq!(s.doc().expect("doc").undo.len(), 1);
    assert_eq!(cell(&s, 2, 0), "Row Labels");
    s.execute("edit.undo", json!({})).expect("undo");
    assert_eq!(cell(&s, 2, 0), "", "undo takes the report away");
    assert!(s.doc().expect("doc").wb.preserved.is_none(), "undo takes the pivot parts away with the report");
}

#[test]
fn unknown_names_are_engine_errors() {
    let mut s = load();
    let cases = [
        (json!({"measure": "Nope"}), "no measure named `Nope`"),
        (json!({"measure": "Total Sales", "row_fields": ["Sales[Nope]"]}), "unknown column `Nope` in table `Sales`"),
        (json!({"measure": "Total Sales", "row_fields": ["Nope[Region]"]}), "unknown table `Nope`"),
        (json!({"measure": "Total Sales", "filters": [{"field": "Sales[Nope]", "allowed": ["A"]}]}), "unknown column `Nope` in table `Sales`"),
        (json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"], "column_fields": ["Sales[Region]"]}), "both the row and column axes"),
        (json!({"measure": "Total Sales", "sheet": "Nope"}), "no sheet named `Nope`"),
        (json!({"measure": "Total Sales", "at": "Sheet2!B2"}), "names a sheet other than"),
        (json!({"measure": "Total Sales", "layout": "wide"}), "unknown layout `wide`"),
    ];
    for (params, expected) in cases {
        let error = s.execute("dataModel.createPivot", params.clone()).expect_err(&format!("{params} must fail"));
        assert!(error.to_string().contains(expected), "{params}: {error}");
    }
    // A field that does not parse as `Table[Column]` is refused too.
    let malformed = json!({"measure": "Total Sales", "row_fields": ["Sales[Amount"]});
    assert!(s.execute("dataModel.createPivot", malformed).is_err(), "an unparsable field is refused");
    // A failed call leaves the workbook alone: no cells, no undo step.
    assert_eq!(cell(&s, 0, 0), "");
    assert!(s.doc().expect("doc").undo.is_empty());
}

#[test]
fn an_empty_model_reports_the_missing_measure() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("dataModel.load", json!({"json": r#"{"tables":[],"relationships":[],"measures":[]}"#})).expect("load");
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales"})).expect_err("empty model");
    assert!(error.to_string().contains("no measure named `Total Sales`"), "{error}");
}

#[test]
fn hostile_parameters_never_panic() {
    let mut s = load();
    let huge: Vec<String> = (0..1_000).map(|i| format!("Sales[Region{i}]")).collect();
    let cases = [
        (json!({"measure": 42}), "`measure` must be a string"),
        (json!({"measure": null}), "a PivotTable needs `measure` or a column in `values`"),
        (json!({"measure": "Total Sales", "row_fields": {"a": 1}}), "`row_fields` must be a list of field names"),
        (json!({"measure": "Total Sales", "row_fields": huge}), "`row_fields` accepts at most 64 fields"),
        (json!({"measure": "Total Sales", "column_fields": [1, 2]}), "`column_fields` must be a list of field names"),
        (json!({"measure": "Total Sales", "layout": true}), "`layout` must be a string"),
        (json!({"measure": "Total Sales", "grand_totals": "yes"}), "`grand_totals` must be true or false"),
        (json!({"measure": "Total Sales", "filters": [1, 2]}), "a filter needs `field`"),
        (
            json!({"measure": "Total Sales", "filters": [{"field": "Sales[Region]", "allowed": {"a": 1}}]}),
            "`filters` must be a list of {field, allowed} objects",
        ),
        (json!({"measure": "Total Sales", "filters": [{"allowed": ["A"]}]}), "a filter needs `field`"),
        (json!({"measure": "Total Sales", "at": "not a cell"}), "not a cell: `not a cell`"),
        (json!({"measure": "Total Sales", "at": "A1048576"}), "The PivotTable report will not fit on the sheet"),
        (json!({"measure": "Total Sales", "name": 7}), "`name` must be a string"),
        (json!({"measure": "Total Sales", "sheet": []}), "`sheet` must be a string"),
    ];
    for (params, expected) in cases {
        let error = s.execute("dataModel.createPivot", params.clone()).expect_err(&format!("{params} must be refused"));
        assert!(!matches!(error, EngineError::Internal(..)), "{params} was refused by a caught panic: {error}");
        assert!(error.to_string().contains(expected), "{params}: expected `{expected}` in `{error}`");
        assert_eq!(cell(&s, 0, 0), "", "{params} wrote nothing");
    }
    assert!(s.doc().expect("doc").undo.is_empty(), "no failed call records an undo step");
}

#[test]
fn the_commands_are_disabled_without_a_model() {
    let s = Session::new();
    for id in ["dataModel.createPivot", "insert.modelPivotTable"] {
        assert!(s.commands().iter().any(|command| command.id == id && !command.enabled), "{id} is greyed out until a model loads");
    }
    let mut s = load();
    for id in ["dataModel.createPivot", "insert.modelPivotTable"] {
        assert!(s.commands().iter().any(|command| command.id == id && command.enabled), "{id} is live with a model");
    }
    // The Insert command is the same command under another id.
    let reply = s.execute("insert.modelPivotTable", json!({"measure": "Total Sales", "at": "F1"})).expect("insert");
    assert_eq!(reply["at"], json!("F1"));
}

/// `dataModel.pivotFields` on a session holding `s`.
fn fields(s: &mut Session, params: Json) -> Json {
    s.execute("dataModel.pivotFields", params).expect("pivot fields")
}

#[test]
fn the_field_list_is_disabled_without_a_model() {
    let mut s = Session::new();
    assert!(
        s.commands().iter().any(|command| command.id == "dataModel.pivotFields" && !command.enabled),
        "the field list is greyed out until a model loads"
    );
    // The command itself refuses without a model, with the same message as its siblings.
    let error = s.execute("dataModel.pivotFields", json!({})).expect_err("no model");
    assert!(error.to_string().contains("no data model loaded"), "{error}");
    let s = load();
    assert!(s.commands().iter().any(|command| command.id == "dataModel.pivotFields" && command.enabled), "the field list is live with a model");
}

#[test]
fn the_field_list_reports_the_model_with_no_pivot() {
    let mut s = load();
    let reply = fields(&mut s, json!({}));
    assert_eq!(reply["pivots"], json!([]), "a workbook with no model PivotTable lists none");
    assert!(reply["selected"].is_null(), "no `name`, no selection");
    let model = &reply["model"];
    assert_eq!(model["tables"].as_array().map(Vec::len), Some(1));
    assert_eq!(model["tables"][0]["name"], json!("Sales"));
    assert_eq!(
        model["tables"][0]["columns"],
        json!([
            {"name": "Region", "type": "String"},
            {"name": "Category", "type": "String"},
            {"name": "Channel", "type": "String"},
            {"name": "Amount", "type": "Double"},
        ])
    );
    assert_eq!(model["measures"], json!([{"name": "Total Sales", "table": "Sales", "format": "#,##0.00"}]));
    assert_eq!(model["relationships"], json!([]));
}

#[test]
fn the_field_list_reports_the_created_pivot() {
    let mut s = load();
    let created = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]"],
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web", null]}],
            "layout": "tabular",
            "grand_totals": true,
        }),
    );
    assert_eq!(created["name"], json!("ModelPivot1"));
    let undo = s.doc().expect("doc").undo.len();
    let reply = fields(&mut s, json!({"name": "ModelPivot1"}));
    assert_eq!(s.doc().expect("doc").undo.len(), undo, "the field list records no undo step");
    // One page field takes two rows above the body, so the body starts at A5 while the command's
    // `at` (the pivot's top-left, page fields included) was A3. The range covers the whole report,
    // page rows included, so the pane can tell whether the active cell is inside it.
    assert_eq!(reply["pivots"], json!([{"name": "ModelPivot1", "sheet": "Sheet1", "at": "A5", "range": "A3:D7"}]));
    assert_eq!(
        reply["selected"],
        json!({
            "name": "ModelPivot1",
            "sheet": "Sheet1",
            "at": "A5",
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]"],
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web", null]}],
            "values": ["Total Sales"],
            "layout": "tabular",
            "row_subtotals": false,
            "column_subtotals": false,
            "grand_totals": true,
        })
    );
    // The pane round-trips: the axes and the filter of `selected` are what `createPivot` takes back.
    let again = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": reply["selected"]["row_fields"].clone(),
            "column_fields": reply["selected"]["column_fields"].clone(),
            "filters": reply["selected"]["filters"].clone(),
            "layout": reply["selected"]["layout"].clone(),
            "grand_totals": reply["selected"]["grand_totals"].clone(),
            "at": "J1",
        }),
    );
    assert_eq!(again["name"], json!("ModelPivot2"));
    let edits = s.doc().expect("doc").undo.len();
    assert_eq!(edits, 2, "each create is one edit");
    let both = fields(&mut s, json!({}));
    assert_eq!(both["pivots"].as_array().map(Vec::len), Some(2), "every model PivotTable is listed");
    assert!(both["selected"].is_null(), "without `name` nothing is selected");
    // The command is a query: it writes nothing and records no undo step.
    assert_eq!(s.doc().expect("doc").undo.len(), edits, "the field list records no undo step");
    assert_eq!(cell(&s, 0, 0), "", "the field list wrote no cell");
}

#[test]
fn a_values_area_lists_every_measure() {
    let mut s = load();
    s.execute("dataModel.addMeasure", json!({"name": "Total Qty", "formula": "SUM(Sales[Amount])", "table": "Sales", "format": "#,##0"}))
        .expect("add measure");
    let reply = create(&mut s, json!({"measure": "Total Sales", "values": ["Total Sales", "Total Qty"], "row_fields": ["Sales[Region]"]}));
    assert_eq!(reply["values"], json!(["Total Sales", "Total Qty"]));
    assert_eq!(reply["columns"], json!(3), "a label column and one column per value measure");
    let reply = fields(&mut s, json!({"name": "ModelPivot1"}));
    assert_eq!(reply["selected"]["values"], json!(["Total Sales", "Total Qty"]));
    // Both measures are in the model the pane gets, so it can draw them as available fields.
    let measures = reply["model"]["measures"].as_array().expect("measures");
    assert_eq!(measures.len(), 2);
    assert_eq!(measures[1]["name"], json!("Total Qty"));
    assert_eq!(measures[1]["format"], json!("#,##0"));
    // An absent `values` keeps the single-measure pivot.
    let single = create(&mut s, json!({"measure": "Total Sales", "at": "J1"}));
    assert_eq!(single["values"], json!(["Total Sales"]));
    // An unknown measure in the values area is refused like an unknown `measure`.
    for params in [json!({"measure": "Total Sales", "values": ["Nope"]}), json!({"measure": "Total Sales", "values": ["Total Sales", "Nope"]})] {
        let error = s.execute("dataModel.createPivot", params.clone()).expect_err("unknown value measure");
        assert!(error.to_string().contains("no measure named `Nope`"), "{params}: {error}");
    }
}

#[test]
fn an_unknown_pivot_name_selects_nothing() {
    let mut s = load();
    create(&mut s, json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"]}));
    let reply = fields(&mut s, json!({"name": "NoSuchPivot"}));
    assert!(reply["selected"].is_null(), "a name the workbook does not carry selects nothing");
    assert_eq!(reply["pivots"].as_array().map(Vec::len), Some(1), "the carried pivots are still listed");
    // The name is matched case-insensitively, as Excel names are.
    let reply = fields(&mut s, json!({"name": " modelpivot1 "}));
    assert_eq!(reply["selected"]["name"], json!("ModelPivot1"));
}

#[test]
fn the_field_list_survives_hostile_parameters() {
    let mut s = load();
    create(&mut s, json!({"measure": "Total Sales", "at": "H1"}));
    let huge: Vec<String> = (0..1_000).map(|i| format!("Measure {i}")).collect();
    for params in [json!({"name": 42}), json!({"name": {"a": 1}}), json!({"name": [1, 2]})] {
        let error = s.execute("dataModel.pivotFields", params.clone()).expect_err("a non-string name");
        assert!(error.to_string().contains("`name` must be a string"), "{params}: {error}");
    }
    // An empty name is no name, not an error.
    assert!(fields(&mut s, json!({"name": ""}))["selected"].is_null());
    for params in [
        json!({"measure": "Total Sales", "values": {"a": 1}}),
        json!({"measure": "Total Sales", "values": [1, 2]}),
        json!({"measure": "Total Sales", "values": huge}),
    ] {
        assert!(s.execute("dataModel.createPivot", params.clone()).is_err(), "{params} must be refused");
    }
    // A single measure string is accepted like a one-item list.
    let reply = create(&mut s, json!({"measure": "Total Sales", "values": "Total Sales", "at": "H20"}));
    assert_eq!(reply["values"], json!(["Total Sales"]));
    // No refused call wrote a cell or recorded an edit; the two successful creates are the only ones.
    assert_eq!(s.doc().expect("doc").undo.len(), 2);
    assert_eq!(cell(&s, 0, 0), "");
}

#[test]
fn a_taken_name_and_a_busy_area_are_refused_without_replace() {
    let mut s = load();
    create(&mut s, json!({"measure": "Total Sales", "name": "Mine", "at": "H1"}));
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales", "name": "Mine"})).expect_err("duplicate name");
    assert!(error.to_string().contains("already exists"), "{error}");
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales", "at": "H1"})).expect_err("busy area");
    assert!(error.to_string().contains("There's already data in Sheet1!H1"), "{error}");
    // A replacement overwrites only the cells of the PivotTable's own previous report, so retrying
    // with `replace: true` would fail the same way: the message says what does work instead.
    assert!(!error.to_string().contains("replace: true"), "{error}");
    // `replace` names the PivotTable it rewrites: `attach_model_pivot` finds the part by name, so
    // an unnamed replacement would add a second PivotTable on the same cells.
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales", "at": "H1", "replace": true})).expect_err("unnamed replace");
    assert!(error.to_string().contains("`name` is required when `replace` is true"), "{error}");
    let reply = create(&mut s, json!({"measure": "Total Sales", "at": "H1", "replace": true, "name": "Mine"}));
    assert_eq!(reply["at"], json!("H1"));
    let listing = fields(&mut s, json!({}));
    assert_eq!(listing["pivots"].as_array().map(Vec::len), Some(1), "one PivotTable at H1, not two");
}

#[test]
fn a_destination_inside_another_reports_blank_cells_is_refused() {
    let mut s = load_json(
        r##"{
        "tables": [{"name":"Sales",
                    "columns":[{"name":"Region","data_type":"String"},{"name":"Category","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                    "rows":[["East","A",10],["North","B",20],["West","C",30]]}],
        "relationships": [],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"##,
    );
    create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]"],
            "name": "First",
            "at": "A3",
        }),
    );
    // D4:D5 are blank result cells inside First's report body (category C for East and North).
    assert_eq!(cell(&s, 3, 3), "", "the first cell chosen for the second report is blank");
    assert_eq!(cell(&s, 4, 3), "", "the second cell chosen for the second report is blank");
    let before = grid(&s, 2, 0, 4, 4);
    let error = s
        .execute("dataModel.createPivot", json!({"measure": "Total Sales", "name": "Second", "at": "D4", "layout": "tabular"}))
        .expect_err("a second PivotTable may not anchor inside the first report");
    assert!(error.to_string().contains("overlap") && error.to_string().contains("`First`"), "{error}");
    assert_eq!(grid(&s, 2, 0, 4, 4), before, "the first report is untouched");
    assert_eq!(fields(&mut s, json!({}))["pivots"].as_array().map(Vec::len), Some(1), "no second PivotTable was attached");
}

#[test]
fn a_model_pivot_refuses_an_ordinary_pivots_report_area() {
    let mut s = load();
    s.execute("range.setValues", json!({"range": "H1", "values": [["k", "v"], ["x", "1"], ["y", "2"]]})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$H$1:$I$3", "destination": "Sheet1!D3", "filters": ["k"], "values": ["v"]})).unwrap();
    // The ordinary report owns its area even where its cells are blank, so the model report
    // must not be attached over it.
    let error = s
        .execute("dataModel.createPivot", json!({"measure": "Total Sales", "at": "D3"}))
        .expect_err("the model report must not overwrite the ordinary report");
    assert!(error.to_string().contains("overlap"), "{error}");
}

#[test]
fn a_reports_grouping_source_survives_readback_and_replace() {
    let mut s = load_json(
        r##"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],"rows":[["East",10],["West",20]]},
            {"name":"Targets","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[1]]}
        ],
        "relationships": [],
        "measures": [
            {"name":"Sales Total","formula":"SUM(Sales[Amount])","table":"Sales"},
            {"name":"Target Count","formula":"COUNTROWS(Targets)","table":"Targets"}
        ]
    }"##,
    );
    create(
        &mut s,
        json!({
            "measure": "Sales Total",
            "values": ["Target Count"],
            "row_fields": ["Sales[Region]"],
            "name": "Mine",
            "at": "H1",
        }),
    );
    let selected = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(selected["selected"]["measure"], json!("Sales Total"), "the grouping source is reported");
    assert_eq!(selected["selected"]["values"], json!(["Target Count"]), "the values list stays distinct from the source");
    // Applying with the reported source keeps grouping by Sales through the Targets measure.
    let applied = create(
        &mut s,
        json!({
            "measure": "Sales Total",
            "values": ["Target Count"],
            "row_fields": ["Sales[Region]"],
            "name": "Mine",
            "at": "H1",
            "replace": true,
        }),
    );
    assert_eq!(applied["name"], json!("Mine"));
    // Applying an existing report without `measure` retains its stored grouping source instead of
    // inferring Targets from the first value.
    let retained = create(
        &mut s,
        json!({
            "values": ["Target Count"],
            "row_fields": ["Sales[Region]"],
            "name": "Mine",
            "at": "H1",
            "replace": true,
        }),
    );
    assert_eq!(retained["name"], json!("Mine"));
    let selected = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(selected["selected"]["measure"], json!("Sales Total"));
    assert_eq!(selected["selected"]["row_fields"], json!(["Sales[Region]"]));
    assert_eq!(selected["pivots"].as_array().map(Vec::len), Some(1));

    // A report grouped from a summarized column has no session measure to replay: its source is
    // the empty string, telling the pane to group from the first Values entry's table again.
    create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "Implicit",
            "at": "H10",
        }),
    );
    let implicit = fields(&mut s, json!({"name": "Implicit"}));
    assert_eq!(implicit["selected"]["measure"], json!(""), "{implicit}");
}

#[test]
fn replace_re_applies_a_kept_pivot_under_its_own_name() {
    let mut s = load();
    create(&mut s, json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"], "name": "Mine", "at": "H1"}));
    // The field-list pane's Apply: the same name with `replace` rewrites that pivot, so the workbook
    // still carries one PivotTable under the name and it has the axes that were just applied.
    let reply = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]"],
            "grand_totals": true,
            "name": "Mine",
            "at": "H1",
            "replace": true,
        }),
    );
    assert_eq!(reply["name"], json!("Mine"));
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(listing["pivots"].as_array().map(Vec::len), Some(1), "one pivot under the name, not two");
    assert_eq!(listing["selected"]["column_fields"], json!(["Sales[Category]"]), "the applied axes are the pivot's");
    assert_eq!(listing["selected"]["grand_totals"], json!(true), "the applied totals are the pivot's");
}

#[test]
fn replace_clears_the_previous_report_when_the_shape_changes() {
    let mut s = load();
    // Two row fields and one column field: 5 rows by 3 columns at A3 (A3:C7).
    let first = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]", "Sales[Category]"],
            "column_fields": ["Sales[Channel]"],
            "name": "Mine",
        }),
    );
    assert_eq!((first["at"].as_str(), first["rows"].as_u64(), first["columns"].as_u64()), (Some("A3"), Some(5), Some(3)));
    // One row field and two column fields: 3 rows by 5 columns at A3 (A3:E5). The previous report
    // ran two rows further down, and Excel fails to refresh the pivot while those cells stay.
    let second = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]", "Sales[Channel]"],
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!((second["at"].as_str(), second["rows"].as_u64(), second["columns"].as_u64()), (Some("A3"), Some(3), Some(5)));
    assert_eq!(
        stale_cells(&s, (CellRef::new(2, 0), 5, 3), (CellRef::new(2, 0), 3, 5)),
        Vec::<String>::new(),
        "no cell of the old report is left behind"
    );
    // Still one pivot under the name, with the applied axes.
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(listing["pivots"].as_array().map(Vec::len), Some(1));
    assert_eq!(listing["selected"]["row_fields"], json!(["Sales[Region]"]));
}

#[test]
fn replace_refuses_to_clear_a_cell_edited_in_the_previous_report() {
    let mut s = load();
    // 5 rows by 3 columns at A3 (A3:C7).
    let first = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]", "Sales[Category]"],
            "column_fields": ["Sales[Channel]"],
            "name": "Mine",
        }),
    );
    assert_eq!((first["rows"].as_u64(), first["columns"].as_u64()), (Some(5), Some(3)));
    // The user types into a cell of the old report that the smaller replacement (A3:E5) would clear.
    s.execute("cell.set", json!({"cell": "C7", "input": "keep me"})).expect("edit");
    let before = grid(&s, 2, 0, 5, 3);
    let error = s
        .execute(
            "dataModel.createPivot",
            json!({
                "measure": "Total Sales",
                "row_fields": ["Sales[Region]"],
                "column_fields": ["Sales[Category]", "Sales[Channel]"],
                "name": "Mine",
                "replace": true,
            }),
        )
        .expect_err("an edited cell outside the new destination is not the report's to clear");
    assert!(error.to_string().contains("changed since it was written"), "{error}");
    assert_eq!(cell(&s, 6, 2), "keep me", "the edited cell is untouched");
    assert_eq!(grid(&s, 2, 0, 5, 3), before, "the previous report is untouched");
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(listing["selected"]["column_fields"], json!(["Sales[Channel]"]), "the pivot keeps its previous settings");
}

#[test]
fn replace_refuses_to_overwrite_a_cell_edited_inside_the_overlap() {
    let mut s = load();
    let reply = json!({
        "measure": "Total Sales",
        "row_fields": ["Sales[Region]"],
        "column_fields": ["Sales[Channel]"],
        "name": "Mine",
    });
    create(&mut s, reply.clone());
    s.execute("cell.set", json!({"cell": "B4", "input": "9999"})).expect("edit inside the report");
    let error = s
        .execute(
            "dataModel.createPivot",
            json!({
                "measure": "Total Sales",
                "row_fields": ["Sales[Region]"],
                "column_fields": ["Sales[Channel]"],
                "name": "Mine",
                "replace": true,
            }),
        )
        .expect_err("an edited cell inside the new footprint is not the report's to overwrite");
    assert!(error.to_string().contains("changed since it was written"), "{error}");
    assert_eq!(cell(&s, 3, 1), "9999", "the person's literal is preserved");
}

#[test]
fn replace_leaves_a_cell_beside_the_page_rows_alone() {
    let mut s = load();
    create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web"]}, {"field": "Sales[Region]", "allowed": ["East"]}],
            "name": "Mine",
        }),
    );
    // Page captions are one column wide: B3 lies in the stored rectangle but belongs to neither the
    // old nor the new report, so an unchanged Apply must leave it untouched.
    s.execute("cell.set", json!({"cell": "B3", "input": "keep me"})).expect("edit");
    let reply = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web"]}, {"field": "Sales[Region]", "allowed": ["East"]}],
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!(reply["name"], json!("Mine"));
    assert_eq!(cell(&s, 2, 1), "keep me", "a cell beside the page captions is not the report's to clear");
    assert_eq!(cell(&s, 3, 0), "Web", "the page caption is still rewritten");
}

#[test]
fn replace_never_clears_a_legacy_array_in_the_previous_report() {
    let mut s = load();
    // Page fields sit on A3:A4 and the body on A5:B6, so the stored report rectangle is A3:B6.
    create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web"]}],
            "name": "Mine",
        }),
    );
    // A cell beside the one-column page rows is in that rectangle but was never written by the
    // report; a legacy array there still owns it, and a moved report must not clear it.
    s.execute("range.setValues", json!({"range": "D2", "values": [[1], [2]]})).expect("values");
    s.execute("selection.set", json!({"range": "B3:B4"})).expect("selection");
    s.execute("cell.set", json!({"cell": "B3", "input": "=D2:D3*2", "array": true})).expect("array");
    let error = s
        .execute("dataModel.createPivot", json!({"measure": "Total Sales", "name": "Mine", "at": "H1", "replace": true}))
        .expect_err("an array in the previous report is not the report's to clear");
    assert!(error.to_string().contains("part of an array"), "{error}");
    assert_eq!(cell(&s, 2, 1), "2", "the array anchor is intact");
    assert_eq!(cell(&s, 3, 1), "4", "the array's spilled value is intact");
}

#[test]
fn replace_clears_a_previous_report_that_was_bigger_in_both_directions() {
    let mut s = load();
    // One row field and two column fields: 3 rows by 5 columns at A3 (A3:E5).
    let first = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "row_fields": ["Sales[Region]"],
            "column_fields": ["Sales[Category]", "Sales[Channel]"],
            "name": "Mine",
        }),
    );
    assert_eq!((first["rows"].as_u64(), first["columns"].as_u64()), (Some(3), Some(5)));
    // A page filter and no axis at all: the report keeps its `Row Labels` column, so 2 rows by 2
    // columns, its page fields on A3:A4 and its body on A5:A6. The old report's columns C:E must go,
    // and so must its body rows inside the new area.
    let second = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "filters": [{"field": "Sales[Channel]", "allowed": ["Web"]}],
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!((second["at"].as_str(), second["rows"].as_u64(), second["columns"].as_u64()), (Some("A3"), Some(2), Some(2)));
    // The new pivot occupies A3:A6 (two page rows, then the report); the old A3:E5 must hold nothing
    // else.
    assert_eq!(
        stale_cells(&s, (CellRef::new(2, 0), 3, 5), (CellRef::new(2, 0), 4, 2)),
        Vec::<String>::new(),
        "the smaller report leaves nothing behind"
    );
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(listing["selected"]["row_fields"], json!([]), "the applied report has no row fields");
    assert_eq!(listing["selected"]["column_fields"], json!([]), "the applied report has no column fields");
    assert_eq!(listing["selected"]["filters"], json!([{"field": "Sales[Channel]", "allowed": ["Web"]}]));
}

// ---------------------------------------------------------------- columns in the values area

/// A model with no measures at all: what a workbook analysed straight from its tables looks like.
const NO_MEASURES: &str = r##"{
    "tables": [{"name":"Sales",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East",10],["West",30],["East",20]]}],
    "relationships": [],
    "measures": []
}"##;

/// A model whose text column has a blank: `COUNT` and `COUNTROWS` disagree on it.
const SPARSE_TEXT: &str = r##"{
    "tables": [{"name":"Sales",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Note","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East","x",1],["East",null,2],["West","y",3],["West","y",4]]}],
    "relationships": [],
    "measures": []
}"##;

/// Two tables that both have an `Amount` column: the implicit measure name `Sum of Amount` would
/// be the same for either, which is the collision the kept-name check prevents.
const TWO_TABLES: &str = r##"{
    "tables": [{"name":"Sales",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East",10],["West",30]]},
               {"name":"Returns",
                "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East",5],["West",7]]}],
    "relationships": [],
    "measures": []
}"##;

#[test]
fn a_numeric_column_in_values_sums_averages_and_takes_extremes() {
    for (aggregate, east, west) in [("Sum", "30", "70"), ("Average", "15", "35"), ("Min", "10", "30"), ("Max", "20", "40")] {
        let mut s = load();
        let reply = create(
            &mut s,
            json!({
                "measure": "Total Sales",
                "values": [{"column": "Sales[Amount]", "aggregate": aggregate}],
                "row_fields": ["Sales[Region]"],
            }),
        );
        let caption = format!("{aggregate} of Amount");
        assert_eq!(reply["values"], json!([caption.clone()]), "{aggregate}");
        let expected = vec![
            vec!["Row Labels".to_string(), caption.clone()],
            vec!["East".to_string(), east.to_string()],
            vec!["West".to_string(), west.to_string()],
        ];
        assert_eq!(grid(&s, 2, 0, 3, 2), expected, "{aggregate} summarizes the column the way Excel does");
        // The implicit measure is not added to the model the pane shows.
        let listing = fields(&mut s, json!({"name": reply["name"].as_str().unwrap_or_default()}));
        assert_eq!(listing["model"]["measures"].as_array().map(Vec::len), Some(1), "{aggregate} left the model alone");
        // The implicit measure lives only in the cache; the field list reports the column and its
        // aggregation so the pivot can be re-applied from the pane.
        assert_eq!(listing["selected"]["values"], json!([{"column": "Sales[Amount]", "aggregate": aggregate}]), "{aggregate} is the pivot's value");
    }
}

#[test]
fn count_summarizes_a_text_column_by_its_non_blank_values() {
    let mut s = load_json(SPARSE_TEXT);
    let reply = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Note]", "aggregate": "Count"}],
            "row_fields": ["Sales[Region]"],
            "grand_totals": true,
        }),
    );
    assert_eq!(reply["values"], json!(["Count of Note"]));
    // East has one blank note and one text: `COUNT` is 1, while the two rows would be 2.
    let expected = vec![
        vec!["Row Labels".to_string(), "Count of Note".to_string()],
        vec!["East".to_string(), "1".to_string()],
        vec!["West".to_string(), "2".to_string()],
        vec!["Grand Total".to_string(), "3".to_string()],
    ];
    assert_eq!(grid(&s, 2, 0, 4, 2), expected);
}

#[test]
fn a_column_in_values_needs_no_measure_at_all() {
    let mut s = load_json(NO_MEASURES);
    let reply = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "grand_totals": true,
        }),
    );
    assert_eq!(reply["values"], json!(["Sum of Amount"]));
    // Without `measure`, the implicit value supplies the grouping table.
    let expected = vec![
        vec!["Row Labels".to_string(), "Sum of Amount".to_string()],
        vec!["East".to_string(), "30".to_string()],
        vec!["West".to_string(), "30".to_string()],
        vec!["Grand Total".to_string(), "60".to_string()],
    ];
    assert_eq!(grid(&s, 2, 0, 4, 2), expected);
    // Neither a measure nor a values field is nothing to group by.
    let error = s.execute("dataModel.createPivot", json!({"at": "H1"})).expect_err("no field at all");
    assert!(error.to_string().contains("needs `measure` or a column in `values`"), "{error}");
    assert_eq!(s.doc().expect("doc").undo.len(), 1, "the refused call wrote nothing");
}

#[test]
fn a_values_entry_is_validated_before_anything_is_written() {
    let mut s = load();
    let cases = [
        (json!({"column": "Sales[Nope]", "aggregate": "Sum"}), "unknown column `Nope` in table `Sales`"),
        (json!({"column": "Nope[Amount]", "aggregate": "Sum"}), "unknown table `Nope`"),
        (json!({"column": "Sales[Region]", "aggregate": "Sum"}), "`Sales[Region]` is not a numeric column"),
        (json!({"column": "Sales[Amount]", "aggregate": "Median"}), "unknown summarization `Median`"),
        (json!({"column": "Sales[Amount]", "aggregate": 3}), "`aggregate` must be a summarization name"),
        (json!({"column": 42}), "needs `column`"),
        (json!({}), "needs `column`"),
        (json!(7), "must be a list of measure names"),
        (json!([1]), "must be a list of measure names"),
    ];
    for (entry, expected) in cases {
        let error = s
            .execute("dataModel.createPivot", json!({"measure": "Total Sales", "values": [entry.clone()]}))
            .expect_err(&format!("values entry {entry} must be refused"));
        assert!(error.to_string().contains(expected), "{entry}: {error}");
    }
    // The values area keeps its bound.
    let many: Vec<Json> = (0..1_000).map(|_| json!({"column": "Sales[Amount]", "aggregate": "Sum"})).collect();
    let error = s.execute("dataModel.createPivot", json!({"values": many})).expect_err("too many values");
    assert!(error.to_string().contains("at most 64"), "{error}");
    assert!(s.doc().expect("doc").undo.is_empty(), "no refused call records an edit");
    assert_eq!(cell(&s, 0, 0), "", "no refused call wrote a cell");

    // An absent `aggregate` takes the column's default summarization: numbers sum, text counts.
    let reply = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]"}, {"column": "Sales[Region]"}],
            "row_fields": ["Sales[Region]"],
        }),
    );
    assert_eq!(reply["values"], json!(["Sum of Amount", "Count of Region"]));
}

#[test]
fn an_implicit_value_is_declared_in_the_pivot_cache_and_not_in_the_model() {
    let mut s = load();
    let (reply, package) = gridcraft_engine::cmd::dax_pivot::write_pivot(
        &mut s,
        &json!({
            "measure": "Total Sales",
            "values": [{"column": "Sales[Amount]", "aggregate": "Average"}],
            "row_fields": ["Sales[Region]"],
            "name": "By Region",
        }),
    )
    .expect("write pivot");
    assert_eq!(reply["values"], json!(["Average of Amount"]));
    // The cache declares the measure it evaluates: Excel reads the value field from there.
    let package = package.expect("the pivot parts are written");
    let (parts, _) = read_model_pivots(&package).expect("read the parts back");
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].spec.values.len(), 1);
    assert_eq!(parts[0].spec.values[0].measure, "Average of Amount");
    assert!(
        parts[0].spec.measures.iter().any(|measure| measure.name == "Average of Amount"),
        "the cache lists the implicit measure: {:?}",
        parts[0].spec.measures
    );
    // The session model still holds only the measure the user made.
    let listing = fields(&mut s, json!({"name": "By Region"}));
    assert_eq!(listing["model"]["measures"].as_array().map(Vec::len), Some(1));
}

#[test]
fn an_implicit_value_does_not_collide_with_an_existing_measure() {
    let mut s = load();
    // A user measure with the name Excel would pick: the implicit one takes a suffix, so the value
    // cells carry the column's sum and not the other measure's 1.
    s.execute("dataModel.addMeasure", json!({"name": "Sum of Amount", "formula": "1", "table": "Sales"})).expect("add measure");
    let reply = create(&mut s, json!({"values": [{"column": "Sales[Amount]", "aggregate": "Sum"}], "row_fields": ["Sales[Region]"]}));
    assert_eq!(reply["values"], json!(["Sum of Amount2"]));
    let expected = vec![
        vec!["Row Labels".to_string(), "Sum of Amount2".to_string()],
        vec!["East".to_string(), "30".to_string()],
        vec!["West".to_string(), "70".to_string()],
    ];
    assert_eq!(grid(&s, 2, 0, 3, 2), expected);
}

#[test]
fn an_implicit_value_over_another_table_does_not_take_a_kept_pivots_name() {
    // Two tables with a same-named column: Excel names both implicit measures `Sum of Amount`, so
    // the second pivot must not reuse the name the first pivot's cache already declares.
    let mut s = load_json(TWO_TABLES);
    let first = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "Sales by Region",
        }),
    );
    assert_eq!(first["values"], json!(["Sum of Amount"]));
    let second = create(
        &mut s,
        json!({
            "values": [{"column": "Returns[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Returns[Region]"],
            "name": "Returns by Region",
            "at": "H1",
        }),
    );
    // A same-named measure over another table is taken, so the new pivot gets a free name: had it
    // reused `Sum of Amount`, `xl/model/item.data` would be rewritten with Returns' formula and the
    // first pivot would evaluate the wrong table.
    assert_eq!(second["values"], json!(["Sum of Amount2"]));
    assert_ne!(second["values"], first["values"]);
    // The first pivot's kept definition still names its own measure, over its own table.
    let (parts, _) = gridcraft_xlsx::read_kept_model_pivots(&s.doc().expect("doc").wb).expect("read kept pivots");
    let part = |name: &str| parts.iter().find(|part| part.spec.name == name).unwrap_or_else(|| panic!("no pivot `{name}`"));
    let sales = part("Sales by Region");
    assert_eq!(sales.spec.values.iter().map(|value| value.measure.as_str()).collect::<Vec<_>>(), ["Sum of Amount"]);
    let kept = sales
        .spec
        .measures
        .iter()
        .find(|measure| measure.name == "Sum of Amount")
        .unwrap_or_else(|| panic!("the first pivot's implicit measure is still declared"));
    assert_eq!(kept.table, "Sales");
    let returns = part("Returns by Region");
    assert_eq!(returns.spec.values.iter().map(|value| value.measure.as_str()).collect::<Vec<_>>(), ["Sum of Amount2"]);
    assert!(returns.spec.measures.iter().all(|measure| measure.name != "Sum of Amount"));
}

#[test]
fn an_explicit_null_allowed_list_is_the_all_page_field() {
    // JSON `null` means "absent" for every other parameter, so it must mean `(All)` here too: the
    // page field keeps every row instead of hiding all of them.
    let mut s = load();
    let plain = create(&mut s, json!({"measure": "Total Sales", "grand_totals": true, "at": "H1"}));
    let reply = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "filters": [{"field": "Sales[Channel]", "allowed": null}],
            "grand_totals": true,
        }),
    );
    assert_eq!(reply["rows"], plain["rows"], "the report keeps every row, exactly as with no page filter");
    assert_eq!(reply["columns"], plain["columns"]);
    let listing = fields(&mut s, json!({"name": reply["name"].as_str().unwrap_or_default()}));
    assert_eq!(listing["selected"]["filters"], json!([{"field": "Sales[Channel]"}]), "the all page field has no `allowed` list");
}

#[test]
fn a_column_value_round_trips_through_the_field_list() {
    let mut s = load();
    let first = create(&mut s, json!({"values": [{"column": "Sales[Amount]", "aggregate": "Sum"}], "row_fields": ["Sales[Region]"], "name": "Mine"}));
    assert_eq!(first["values"], json!(["Sum of Amount"]));
    let listing = fields(&mut s, json!({"name": "Mine"}));
    // The implicit measure lives only in the pivot cache, so the field list reports the column and
    // its aggregation, which is what `createPivot.values` takes back.
    assert_eq!(listing["selected"]["values"], json!([{"column": "Sales[Amount]", "aggregate": "Sum"}]));
    let again = create(
        &mut s,
        json!({
            "measure": "Total Sales",
            "values": listing["selected"]["values"].clone(),
            "row_fields": ["Sales[Region]"],
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!(again["values"], json!(["Sum of Amount"]));
}

#[test]
fn an_implicit_measure_round_trips_even_when_its_caption_is_ambiguous() {
    // `Sum of Amount` is taken by an explicit measure, so the implicit measure over `Amount` is
    // called `Sum of Amount2`. A column named `Amount2` too makes the caption ambiguous; the
    // metadata stored in the pivot cache extension names `Amount`, so readback and an unchanged
    // Apply keep it.
    let mut s = load_json(AMBIGUOUS_IMPLICIT);
    let reply = create(&mut s, json!({"values": [{"column": "Sales[Amount]", "aggregate": "Sum"}], "row_fields": ["Sales[Region]"], "name": "Mine"}));
    assert_eq!(reply["values"], json!(["Sum of Amount2"]));
    assert_eq!(
        grid(&s, 2, 0, 3, 2),
        vec![
            vec!["Row Labels".to_string(), "Sum of Amount2".to_string()],
            vec!["East".to_string(), "30".to_string()],
            vec!["West".to_string(), "70".to_string()],
        ],
        "the report sums Amount, not Amount2"
    );
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(
        listing["selected"]["values"],
        json!([{"column": "Sales[Amount]", "aggregate": "Sum"}]),
        "the cache's extension metadata disambiguates the caption and keeps the source column"
    );
    let again = create(
        &mut s,
        json!({
            "measure": "",
            "values": listing["selected"]["values"].clone(),
            "row_fields": listing["selected"]["row_fields"].clone(),
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!(again["values"], json!(["Sum of Amount2"]));
    assert_eq!(grid(&s, 2, 0, 3, 2)[1][1], "30", "the unchanged Apply still sums Amount");
}

#[test]
fn a_pivot_cache_without_measure_metadata_never_guesses_an_ambiguous_column() {
    let mut s = load_json(AMBIGUOUS_IMPLICIT);
    create(&mut s, json!({"values": [{"column": "Sales[Amount]", "aggregate": "Sum"}], "row_fields": ["Sales[Region]"], "name": "Mine"}));
    // A foreign or Excel-written cache carries no measure-formula extension: with two columns
    // fitting the caption, the field list reports the measure name instead of guessing a column.
    {
        let doc = s.doc_mut().expect("doc");
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        let preserved = std::sync::Arc::make_mut(wb.preserved.as_mut().expect("kept parts"));
        for part in &mut preserved.parts {
            if !part.name.to_ascii_lowercase().contains("pivotcachedefinition") {
                continue;
            }
            let Ok(xml) = std::str::from_utf8(&part.data) else { continue };
            let mut cleaned = xml.to_string();
            while let Some(at) = cleaned.find("xmlns:gc=\"https://gridcraft.app/xml/pivot-cache/measures\"") {
                let start = cleaned[..at].rfind("<ext ").unwrap_or(at);
                let end = cleaned[at..].find("</ext>").map_or(cleaned.len(), |offset| at + offset + "</ext>".len());
                cleaned.replace_range(start..end, "");
            }
            part.data = std::sync::Arc::from(cleaned.into_bytes());
        }
    }
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(
        listing["selected"]["values"],
        json!(["Sum of Amount2"]),
        "without the stored metadata an ambiguous caption is not resolved to a column"
    );
}

#[test]
fn two_pivots_with_the_same_implicit_caption_keep_their_own_columns() {
    // `Sum of Amount` is an explicit measure, so the first pivot's implicit measure over `Amount`
    // is `Sum of Amount2`. A column named `Amount2` makes the second pivot's caption `Sum of
    // Amount2` too, but its formula sums a different column: it must take its own name rather
    // than reuse the first pivot's formula. Each pivot's readback comes from its own cache, not
    // from a workbook-wide merge where the first formula wins for both.
    let mut s = load_json(AMBIGUOUS_IMPLICIT);
    let first = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "First",
            "at": "H1",
        }),
    );
    assert_eq!(first["values"], json!(["Sum of Amount2"]));
    let second = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount2]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "Second",
            "at": "H8",
        }),
    );
    assert_eq!(second["values"], json!(["Sum of Amount22"]), "a different formula gets its own name instead of reusing Sum of Amount2");
    let first_listing = fields(&mut s, json!({"name": "First"}));
    assert_eq!(first_listing["selected"]["values"], json!([{"column": "Sales[Amount]", "aggregate": "Sum"}]), "the first pivot's cache names Amount");
    let second_listing = fields(&mut s, json!({"name": "Second"}));
    assert_eq!(
        second_listing["selected"]["values"],
        json!([{"column": "Sales[Amount2]", "aggregate": "Sum"}]),
        "the second pivot's cache names Amount2"
    );
    let reapplied_first = create(
        &mut s,
        json!({
            "measure": "",
            "values": first_listing["selected"]["values"].clone(),
            "row_fields": first_listing["selected"]["row_fields"].clone(),
            "name": "First",
            "at": "H1",
            "replace": true,
        }),
    );
    assert_eq!(reapplied_first["values"], json!(["Sum of Amount2"]));
    assert_eq!(grid(&s, 0, 7, 3, 2)[1][1], "30", "the first report still sums Amount after an unchanged Apply");
    let second_listing = fields(&mut s, json!({"name": "Second"}));
    assert_eq!(
        second_listing["selected"]["values"],
        json!([{"column": "Sales[Amount2]", "aggregate": "Sum"}]),
        "reapplying the first pivot left the second pivot's cache metadata alone"
    );
    let reapplied_second = create(
        &mut s,
        json!({
            "measure": "",
            "values": second_listing["selected"]["values"].clone(),
            "row_fields": second_listing["selected"]["row_fields"].clone(),
            "name": "Second",
            "at": "H8",
            "replace": true,
        }),
    );
    assert_eq!(reapplied_second["values"], json!(["Sum of Amount22"]));
    assert_eq!(grid(&s, 7, 7, 3, 2)[1][1], "300", "the second report still sums Amount2 after an unchanged Apply");
    assert_eq!(grid(&s, 0, 7, 3, 2)[1][1], "30", "the first report is still Amount's");
}

/// A minimal valid `xl/model/item.data` holding a one-table model with no rows: enough for
/// `gridcraft_dax::model_file::read_model`/`write_measures` to read the model and rewrite its
/// measures. It is the documented Spreadsheet Data Model stream: one page-aligned header, the
/// files section (`PARTITIONS`, the backup log, the table metadata and an MdxScript with no
/// measures), and the page-aligned virtual directory.
fn embedded_model_file() -> Vec<u8> {
    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in bytes {
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
            }
        }
        crc ^ 0xFFFF_FFFF
    }
    // One stored file: UTF-16 documents stay raw after their BOM; other content is framed as
    // verbatim (uncompressed == compressed) xpress8 chunks. Every file ends with its CRC-32.
    fn file_blob(content: &[u8], raw: bool) -> Vec<u8> {
        let mut blob = Vec::new();
        if raw {
            blob.extend_from_slice(content);
        } else {
            for chunk in content.chunks(4096) {
                let length = u16::try_from(chunk.len()).unwrap_or(4096);
                blob.extend_from_slice(&length.to_le_bytes());
                blob.extend_from_slice(&length.to_le_bytes());
                blob.extend_from_slice(chunk);
            }
        }
        blob.extend_from_slice(&crc32(&blob).to_le_bytes());
        blob
    }
    fn column_xml(name: &str, db_type: i32, xm_type: i32) -> String {
        format!(
            "<XMObject class=\"XMRawColumn\" name=\"{name}\"><Members><Member><Name>ColumnStats</Name><XMObject><Properties><RowCount>0</RowCount><DistinctStates>0</DistinctStates><MaxDataID>2</MaxDataID><DBType>{db_type}</DBType><XMType>{xm_type}</XMType></Properties></XMObject></Member></Members></XMObject>"
        )
    }
    let table_xml = format!(
        "<Table name=\"Sales\"><Collections><Collection><Name>Columns</Name>{}{}{}</Collection></Collections></Table>",
        column_xml("Region", 130, 2),
        column_xml("Amount", 5, 1),
        column_xml("Amount2", 5, 1),
    );
    let script_xml = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
    let with_bom = |text: &str| {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(utf16(text));
        bytes
    };
    let entries = [
        ("PARTITIONS", file_blob(&with_bom("<Partitions></Partitions>"), true)),
        ("LOG", file_blob(&with_bom("<BackupLog><CompressionFlag>true</CompressionFlag><FileGroups></FileGroups></BackupLog>"), true)),
        ("Sales.tbl.xml", file_blob(table_xml.as_bytes(), false)),
        ("MdxScript.1.scr.xml", file_blob(script_xml.as_bytes(), false)),
    ];
    let mut offset = 4096usize;
    let mut vdir_xml = String::from("<VirtualDirectory>");
    for (path, blob) in &entries {
        vdir_xml.push_str(&format!(
            "<BackupFile><Path>{path}</Path><Size>{}</Size><m_cbOffsetHeader>{offset}</m_cbOffsetHeader><Delete>false</Delete><CreatedTimestamp>0</CreatedTimestamp><Access>0</Access><LastWriteTime>0</LastWriteTime></BackupFile>",
            blob.len()
        ));
        offset += blob.len();
    }
    vdir_xml.push_str("</VirtualDirectory>");
    let vdir = utf16(&vdir_xml);
    let vdir_offset = offset.div_ceil(4096) * 4096;
    let header_xml = format!(
        "<BackupLog><ErrorCode>true</ErrorCode><ApplyCompression>true</ApplyCompression><m_cbOffsetHeader>{vdir_offset}</m_cbOffsetHeader><DataSize>{}</DataSize><Files>{}</Files><m_cbOffsetData>4096</m_cbOffsetData></BackupLog>",
        vdir.len(),
        entries.len()
    );
    let mut out = vec![0xFF, 0xFE];
    out.extend(utf16("STREAM_STORAGE_SIGNATURE_)!@#$%^&*("));
    out.extend(utf16(&header_xml));
    out.resize(4096, 0);
    for (_, blob) in &entries {
        out.extend_from_slice(blob);
    }
    out.resize(vdir_offset, 0);
    out.extend_from_slice(&vdir);
    let total = out.len().div_ceil(4096) * 4096;
    out.resize(total, 0);
    out
}

/// The measures `xl/model/item.data` holds, as the model-file reader sees them.
fn embedded_measures(s: &Session) -> Vec<gridcraft_dax::model_file::ModelMeasure> {
    let doc = s.doc().expect("doc");
    let part = doc
        .wb
        .preserved
        .as_ref()
        .and_then(|preserved| preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case("xl/model/item.data")))
        .expect("the workbook carries the embedded model");
    gridcraft_dax::model_file::read_measures(&part.data).expect("read the embedded model's measures")
}

#[test]
fn a_kept_pivot_with_no_known_formula_still_reserves_its_implicit_name() {
    // A foreign or Excel-written cache can declare an implicit measure without the cache extension
    // or a model database formula. Its name is still taken: an unknown formula must never be
    // assumed to match another column's formula.
    let mut s = load_json(AMBIGUOUS_IMPLICIT);
    let first = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "First",
        }),
    );
    assert_eq!(first["values"], json!(["Sum of Amount2"]));
    {
        let doc = s.doc_mut().expect("doc");
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        let preserved = std::sync::Arc::make_mut(wb.preserved.as_mut().expect("kept parts"));
        for part in &mut preserved.parts {
            if !part.name.to_ascii_lowercase().contains("pivotcachedefinition") {
                continue;
            }
            let Ok(xml) = std::str::from_utf8(&part.data) else { continue };
            let mut cleaned = xml.to_string();
            while let Some(at) = cleaned.find("xmlns:gc=\"https://gridcraft.app/xml/pivot-cache/measures\"") {
                let start = cleaned[..at].rfind("<ext ").unwrap_or(at);
                let end = cleaned[at..].find("</ext>").map_or(cleaned.len(), |offset| at + offset + "</ext>".len());
                cleaned.replace_range(start..end, "");
            }
            part.data = std::sync::Arc::from(cleaned.into_bytes());
        }
    }
    let second = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount2]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "Second",
            "at": "H8",
        }),
    );
    assert_eq!(second["values"], json!(["Sum of Amount22"]), "the unknown kept formula reserves `Sum of Amount2`");
    let listing = fields(&mut s, json!({"name": "First"}));
    assert_eq!(listing["selected"]["values"], json!(["Sum of Amount2"]), "the first pivot keeps its declared measure name");
}

#[test]
fn a_valid_embedded_model_keeps_both_pivots_implicit_formulas() {
    // With a real `xl/model/item.data`, the second pivot's implicit measure over `Amount2` would
    // have reused the first pivot's `Sum of Amount2` (same table) and rewritten its formula in
    // the model database. It must get its own name so both definitions stay in the workbook.
    let model_json = r##"{
        "tables": [{"name":"Sales",
                    "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Amount2","data_type":"Double"}],
                    "rows":[]}],
        "relationships": [],
        "measures": [{"name":"Sum of Amount","formula":"1","table":"Sales"}]
    }"##;
    let mut s = load_json(model_json);
    {
        let embedded = gridcraft_dax::model_file::write_measures(
            &embedded_model_file(),
            &[gridcraft_dax::model_file::ModelMeasure {
                table: "Sales".into(),
                name: "Sum of Amount".into(),
                formula: "1".into(),
                format: String::new(),
            }],
        )
        .expect("the embedded model carries the session measure");
        let doc = s.doc_mut().expect("doc");
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        wb.preserved = Some(std::sync::Arc::new(gridcraft_engine::model::Preserved {
            parts: vec![gridcraft_engine::model::PreservedPart {
                name: "xl/model/item.data".into(),
                data: std::sync::Arc::from(embedded),
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    let first = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "name": "First",
            "at": "H1",
        }),
    );
    assert_eq!(first["values"], json!(["Sum of Amount2"]));
    let second = create(
        &mut s,
        json!({
            "values": [{"column": "Sales[Amount2]", "aggregate": "Sum"}],
            "name": "Second",
            "at": "H8",
        }),
    );
    assert_eq!(second["values"], json!(["Sum of Amount22"]), "the second formula gets its own name");
    let formula = |s: &Session, name: &str| embedded_measures(s).into_iter().find(|measure| measure.name == name).map(|measure| measure.formula);
    assert_eq!(formula(&s, "Sum of Amount2").as_deref(), Some("SUM(Sales[Amount])"), "the first pivot's embedded formula survives");
    assert_eq!(formula(&s, "Sum of Amount22").as_deref(), Some("SUM(Sales[Amount2])"), "the second pivot's formula is added beside it");
    // Reloading the original JSON must still bind: the extra embedded measures are exactly the
    // generated implicit ones the kept pivots declare, not unrelated definitions.
    s.execute("dataModel.load", json!({"json": model_json})).expect("reload the original model");
    // Re-applying each pivot from its field list keeps both embedded definitions.
    let first_listing = fields(&mut s, json!({"name": "First"}));
    assert_eq!(first_listing["selected"]["values"], json!([{"column": "Sales[Amount]", "aggregate": "Sum"}]));
    let second_listing = fields(&mut s, json!({"name": "Second"}));
    assert_eq!(second_listing["selected"]["values"], json!([{"column": "Sales[Amount2]", "aggregate": "Sum"}]));
    let reapplied_first = create(
        &mut s,
        json!({
            "measure": "",
            "values": first_listing["selected"]["values"].clone(),
            "name": "First",
            "at": "H1",
            "replace": true,
        }),
    );
    assert_eq!(reapplied_first["values"], json!(["Sum of Amount2"]));
    let reapplied_second = create(
        &mut s,
        json!({
            "measure": "",
            "values": second_listing["selected"]["values"].clone(),
            "name": "Second",
            "at": "H8",
            "replace": true,
        }),
    );
    assert_eq!(reapplied_second["values"], json!(["Sum of Amount22"]));
    assert_eq!(formula(&s, "Sum of Amount2").as_deref(), Some("SUM(Sales[Amount])"), "re-applying First left its formula alone");
    assert_eq!(formula(&s, "Sum of Amount22").as_deref(), Some("SUM(Sales[Amount2])"), "re-applying Second left its formula alone");
}

#[test]
fn an_embedded_model_with_identical_rows_but_other_measures_is_not_rewritten() {
    // Two unrelated models can share identical tables, columns and row data. Without an explicit
    // binding established against the workbook's own measures, creating a PivotTable would rewrite
    // the embedded measures with the unrelated model's.
    let mut s = load_json(
        r##"{
        "tables": [{"name":"Sales",
                    "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Amount2","data_type":"Double"}],
                    "rows":[]}],
        "relationships": [],
        "measures": [{"name":"Sum of Amount","formula":"1","table":"Sales"}]
    }"##,
    );
    let embedded = gridcraft_dax::model_file::write_measures(
        &embedded_model_file(),
        &[gridcraft_dax::model_file::ModelMeasure {
            table: "Sales".into(),
            name: "Other Measure".into(),
            formula: "2".into(),
            format: String::new(),
        }],
    )
    .expect("the embedded model carries a different measure");
    {
        let doc = s.doc_mut().expect("doc");
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        wb.preserved = Some(std::sync::Arc::new(gridcraft_engine::model::Preserved {
            parts: vec![gridcraft_engine::model::PreservedPart {
                name: "xl/model/item.data".into(),
                data: std::sync::Arc::from(embedded.clone()),
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    let error = s
        .execute("dataModel.createPivot", json!({"values": [{"column": "Sales[Amount]", "aggregate": "Sum"}], "name": "Mine"}))
        .expect_err("an unrelated model with the same rows is not bound to the workbook");
    assert!(error.to_string().contains("measures do not match"), "{error}");
    assert_eq!(cell(&s, 0, 0), "", "nothing was written");
    assert!(s.doc().expect("doc").undo.is_empty(), "no undo step was recorded");
    let part = s
        .doc()
        .expect("doc")
        .wb
        .preserved
        .as_ref()
        .and_then(|preserved| preserved.parts.iter().find(|part| part.name == "xl/model/item.data"))
        .expect("the embedded model part");
    assert_eq!(part.data.as_ref(), embedded.as_slice(), "the embedded model's measures are untouched");
}

#[test]
fn the_implicit_measure_formula_is_in_the_cache_extension_not_a_cache_field_attribute() {
    // The data model cache is OLAP-backed, and Office forbids `cacheField/@formula` on OLAP
    // PivotCaches (MS-OI29500 §18.10.1.3 note j): the formula lives in the cache definition's
    // extension list, in the serialized package as well as the in-memory parts.
    let mut s = load_json(AMBIGUOUS_IMPLICIT);
    let (reply, package) = gridcraft_engine::cmd::dax_pivot::write_pivot(
        &mut s,
        &json!({
            "values": [{"column": "Sales[Amount]", "aggregate": "Sum"}],
            "row_fields": ["Sales[Region]"],
            "name": "Mine",
        }),
    )
    .expect("write pivot");
    assert_eq!(reply["values"], json!(["Sum of Amount2"]));
    let package = package.expect("the pivot parts are written");
    let cache_xml = {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package.clone())).expect("zip");
        let name = (0..archive.len())
            .map(|i| archive.by_index(i).expect("entry").name().expect("entry name").to_string())
            .find(|name| {
                let lower = name.to_ascii_lowercase();
                lower.starts_with("xl/pivotcache/") && lower.contains("pivotcachedefinition") && lower.ends_with(".xml")
            })
            .expect("the cache definition part");
        let mut file = archive.by_name(&name).expect("cache definition");
        let mut text = String::new();
        std::io::Read::read_to_string(&mut file, &mut text).expect("cache xml");
        text
    };
    let fields_start = cache_xml.find("<cacheFields").expect("cache fields");
    let fields_end = cache_xml.find("</cacheFields>").expect("cache fields end");
    assert!(
        !cache_xml[fields_start..fields_end].contains("formula="),
        "an OLAP cache field carries no formula attribute: {}",
        &cache_xml[fields_start..fields_end]
    );
    assert!(
        cache_xml.contains(r#"<gc:measure name="Sum of Amount2" formula="SUM(Sales[Amount])"/>"#),
        "the cache extension carries the implicit measure: {cache_xml}"
    );
    // The field list reads the same metadata back from the kept cache definition and still knows
    // which column `Sum of Amount2` summarizes.
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(
        listing["selected"]["values"],
        json!([{"column": "Sales[Amount]", "aggregate": "Sum"}]),
        "the cache extension disambiguates the caption"
    );
}

#[test]
fn a_pivot_report_never_writes_into_a_legacy_array() {
    let mut s = load();
    s.execute("range.setValues", json!({"range": "C2", "values": [[1], [2]]})).expect("values");
    s.execute("selection.set", json!({"range": "H2:H3"})).expect("selection");
    s.execute("cell.set", json!({"cell": "H2", "input": "=C2:C3*2", "array": true})).expect("array");
    // H2 is the array's anchor (a stored formula) and H3 is its spilled child (no stored cell):
    // neither a report starting at H2 nor one starting at H3 may be written over the array.
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales", "at": "H2"})).expect_err("array anchor");
    assert!(error.to_string().contains("part of an array"), "{error}");
    let error = s.execute("dataModel.createPivot", json!({"measure": "Total Sales", "at": "H3"})).expect_err("array spill child");
    assert!(error.to_string().contains("part of an array"), "{error}");
    assert!(s.doc().expect("doc").wb.preserved.is_none(), "a refused call attaches no pivot parts");
    assert_eq!(cell(&s, 1, 7), "2", "the array's anchor value is intact");
    assert_eq!(cell(&s, 2, 7), "4", "the array's spilled value is intact");
    // A report clear of the array still writes.
    let reply = create(&mut s, json!({"measure": "Total Sales", "at": "J10"}));
    assert_eq!(reply["at"], json!("J10"));
}

#[test]
fn a_workbook_model_that_is_not_the_session_model_is_not_rewritten() {
    let mut s = load();
    // A workbook carrying an embedded model part that is not the loaded JSON model: the command
    // must refuse before it rewrites the workbook's measures or writes any report cell.
    {
        let doc = s.doc_mut().expect("doc");
        let wb = std::sync::Arc::make_mut(&mut doc.wb);
        wb.preserved = Some(std::sync::Arc::new(gridcraft_engine::model::Preserved {
            parts: vec![gridcraft_engine::model::PreservedPart {
                name: "xl/model/item.data".into(),
                data: std::sync::Arc::from(&b"not the loaded model"[..]),
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    let error = s
        .execute("dataModel.createPivot", json!({"measure": "Total Sales", "row_fields": ["Sales[Region]"], "at": "F1"}))
        .expect_err("the workbook's embedded model is not the loaded model");
    assert!(error.to_string().contains("embedded data model"), "{error}");
    assert_eq!(cell(&s, 0, 0), "", "nothing was written");
    assert!(s.doc().expect("doc").undo.is_empty(), "no undo step was recorded");
    let part =
        s.doc().expect("doc").wb.preserved.as_ref().and_then(|preserved| preserved.parts.iter().find(|part| part.name == "xl/model/item.data"));
    assert_eq!(part.map(|part| part.data.as_ref()), Some(&b"not the loaded model"[..]), "the embedded model part is untouched");
}

#[test]
fn a_reserved_table_name_reads_back_as_dax() {
    let mut s = load_json(
        r##"{
        "tables": [{"name":"In",
                    "columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                    "rows":[["East",10],["West",20]]}],
        "relationships": [],
        "measures": [{"name":"Total","formula":"SUM('In'[Amount])","table":"In"}]
    }"##,
    );
    create(&mut s, json!({"measure": "Total", "row_fields": ["'In'[Region]"], "name": "Mine"}));
    let listing = fields(&mut s, json!({"name": "Mine"}));
    // `In` is a reserved word: the readback keeps the quoting `pivot_fields` needs, so the pane's
    // Apply parses the text it was handed.
    assert_eq!(listing["selected"]["row_fields"], json!(["'In'[Region]"]));
    let again = create(
        &mut s,
        json!({
            "measure": "Total",
            "row_fields": listing["selected"]["row_fields"].clone(),
            "name": "Mine",
            "replace": true,
        }),
    );
    assert_eq!(again["name"], json!("Mine"));
}

#[test]
fn a_filter_that_selects_nothing_is_refused_before_anything_is_written() {
    let mut s = load();
    let undo = s.doc().expect("doc").undo.len();
    // An empty selection has no persisted form: the cache writer rejects a page field with no
    // member, no blank and no `(All)`, so the command refuses it here instead of staging a report
    // it then has to roll back.
    let error = s
        .execute("dataModel.createPivot", json!({"measure": "Total Sales", "filters": [{"field": "Sales[Channel]", "allowed": []}]}))
        .expect_err("an empty selection");
    assert!(error.to_string().contains("selects no value"), "{error}");
    assert_eq!(s.doc().expect("doc").undo.len(), undo, "nothing was written");
}

#[test]
fn an_empty_allowed_list_with_include_blank_selects_just_the_blank() {
    let mut s = load();
    let reply = create(
        &mut s,
        json!({"measure": "Total Sales", "filters": [{"field": "Sales[Channel]", "allowed": [], "include_blank": true}], "name": "Mine"}),
    );
    assert_eq!(reply["name"], json!("Mine"), "the blank member is a selection the writer supports");
    let listing = fields(&mut s, json!({"name": "Mine"}));
    assert_eq!(listing["selected"]["filters"], json!([{"field": "Sales[Channel]", "allowed": [null]}]), "the readback keeps the blank member");
}

#[test]
fn a_blank_counts_toward_the_filter_limit() {
    let mut s = load();
    let values: Vec<Json> = (0..10_000).map(|index| json!(format!("C{index}"))).collect();
    // 10,000 members are the limit and the values alone pass it; the blank the caller asked for
    // makes 10,001, which the readback refuses, so Apply would reject the pivot its own create made.
    let error = s
        .execute(
            "dataModel.createPivot",
            json!({"measure": "Total Sales", "filters": [{"field": "Sales[Channel]", "allowed": values, "include_blank": true}]}),
        )
        .expect_err("10,001 members");
    assert!(error.to_string().contains("at most 10000 values"), "{error}");
}
