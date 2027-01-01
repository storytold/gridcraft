use gridcraft_core::{CellError, CellRef, RangeRef, Value};
use gridcraft_model::{PivotLayout, PivotSort};
use serde_json::{Value as Json, json};

use crate::Session;

mod index_readers;

/// Region, Product, Date, Units, Sales — 12 records over 2026.
fn sales() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([
        ["Region", "Product", "Date", "Units", "Sales"],
        ["East", "Apples", "1/15/2026", 10, 100],
        ["West", "Apples", "2/10/2026", 5, 50],
        ["East", "Pears", "3/3/2026", 8, 120],
        ["North", "Pears", "4/20/2026", 2, 30],
        ["West", "Plums", "5/5/2026", 7, 70],
        ["East", "Plums", "6/30/2026", 4, 60],
        ["North", "Apples", "7/4/2026", 9, 90],
        ["West", "Pears", "8/8/2026", 3, 45],
        ["East", "Apples", "9/9/2026", 6, 60],
        ["North", "Plums", "10/10/2026", 1, 15],
        ["West", "Apples", "11/11/2026", 12, 120],
        ["East", "Pears", "12/12/2026", 5, 75]
    ]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s
}
const TOTAL: f64 = 835.0;

fn val(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn text(s: &Session, a: &str) -> String {
    val(s, a).display()
}
fn pt(s: &Session) -> gridcraft_model::PivotTable {
    s.doc().unwrap().wb.active().unwrap().pivots.last().unwrap().clone()
}
/// Finds the row (0-based) whose first report column holds `label`.
fn find_row(s: &Session, label: &str) -> Option<u32> {
    let p = pt(s);
    let r = p.last_range.unwrap();
    (r.start.row..=r.end.row).find(|row| val(s, &CellRef::new(*row, r.start.col).a1()).display() == label)
}

#[test]
fn insert_creates_placeholder_on_new_sheet() {
    let mut s = sales();
    let r = s.execute("insert.pivotTable", json!({})).unwrap();
    assert_eq!(r["name"], "PivotTable1");
    assert_eq!(r["anchor"], "A3");
    assert_eq!(r["fields"], json!(["Region", "Product", "Date", "Units", "Sales"]));
    let d = s.doc().unwrap();
    assert_eq!(d.wb.sheets.len(), 2);
    assert_eq!(d.wb.active_sheet(), 0, "new sheet goes before the current one");
    assert_eq!(d.wb.active().unwrap().name, "Sheet2");
    assert!(text(&s, "A3").starts_with("PivotTable1"));
    assert_eq!(pt(&s).source, "Sheet1!$A$1:$E$13");
    // One undo step removes it.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
}

fn store_sales() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Store", "Sales"], ["Cedar", 10], ["Maple", 20], ["Oak", 30]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s
}

#[test]
fn implicit_pivot_body_selection_includes_its_header_and_all_records_after_xlsx_reopen() {
    // Synthetic worksheet for #4834, authored directly with the engine's commands.
    let mut s = store_sales();
    s.execute("selection.set", json!({"range": "A2:B4"})).unwrap();
    let result = s.execute("insert.pivotTable", json!({"destination": "E1", "rows": ["Store"], "values": ["Sales"]})).unwrap();
    assert_eq!(result["source"], "Sheet1!$A$1:$B$4");
    assert_eq!(result["fields"], json!(["Store", "Sales"]));

    let assert_records = |s: &Session| {
        for (store, sales) in [("Cedar", 10.0), ("Maple", 20.0), ("Oak", 30.0)] {
            let row = find_row(s, store).expect("each store must appear as a report record");
            assert_eq!(val(s, &format!("F{}", row + 1)), Value::Number(sales), "{store}");
        }
    };
    assert_records(&s);

    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "stores.xlsx").unwrap();
    let mut back = Session::new();
    back.execute("file.open", json!({"name": "stores.xlsx", "base64": crate::io::base64_encode(&bytes)})).unwrap();
    let (sheet, source) = crate::pivot::resolve_source(&back.doc().unwrap().wb, &pt(&back).source, 0).unwrap();
    assert_eq!(sheet, 0);
    assert_eq!(source.a1(), "A1:B4");
    back.execute("pivot.refresh", json!({"pivot": "PivotTable1"})).unwrap();
    assert_records(&back);
}

#[test]
fn pivot_header_inference_preserves_explicit_ranges_complete_selections_and_tables() {
    for (selection, params, expected_source, expected_fields) in [
        ("A2:B4", json!({"source": "Sheet1!A2:B4", "destination": "E1"}), "Sheet1!A2:B4", json!(["Cedar", "10"])),
        ("A2:B4", json!({"range": "A2:B4", "destination": "E1"}), "Sheet1!$A$2:$B$4", json!(["Cedar", "10"])),
        ("A1:B4", json!({"destination": "E1"}), "Sheet1!$A$1:$B$4", json!(["Store", "Sales"])),
        ("A2", json!({"destination": "E1"}), "Sheet1!$A$1:$B$4", json!(["Store", "Sales"])),
    ] {
        let mut s = store_sales();
        s.execute("selection.set", json!({"range": selection})).unwrap();
        let result = s.execute("insert.pivotTable", params).unwrap();
        assert_eq!(result["source"], expected_source, "{selection}");
        assert_eq!(result["fields"], expected_fields, "{selection}");
    }

    let mut s = store_sales();
    s.execute("insert.table", json!({"range": "A1:B4", "name": "SalesData", "header": true})).unwrap();
    s.execute("selection.set", json!({"range": "A2:B4"})).unwrap();
    let result = s.execute("insert.pivotTable", json!({"destination": "E1"})).unwrap();
    assert_eq!(result["source"], "SalesData");
    assert_eq!(result["fields"], json!(["Store", "Sales"]));
}

#[test]
fn pivot_header_inference_uses_the_first_nonblank_source_parameter() {
    for (source, range, expected_source, expected_fields) in [
        ("", "A2:B4", "Sheet1!$A$2:$B$4", json!(["Cedar", "10"])),
        (" \t", " A2:B4 ", "Sheet1!$A$2:$B$4", json!(["Cedar", "10"])),
        (" A2:B4 ", "A1:B4", "Sheet1!$A$2:$B$4", json!(["Cedar", "10"])),
        (" \t", " ", "Sheet1!$A$1:$B$4", json!(["Store", "Sales"])),
    ] {
        let mut s = store_sales();
        s.execute("selection.set", json!({"range": "A2:B4"})).unwrap();
        let result = s.execute("insert.pivotTable", json!({"source": source, "range": range, "destination": "E1"})).unwrap();
        assert_eq!(result["source"], expected_source, "source {source:?}, range {range:?}");
        assert_eq!(result["fields"], expected_fields, "source {source:?}, range {range:?}");
    }
}

#[test]
fn pivot_header_inference_respects_selection_and_header_boundaries() {
    for (selection, expected_source, expected_fields) in [
        ("A2:A4", "Sheet1!$A$2:$A$4", json!(["Cedar"])),
        ("A2:B3", "Sheet1!$A$2:$B$3", json!(["Cedar", "10"])),
        ("A3:B4", "Sheet1!$A$3:$B$4", json!(["Maple", "20"])),
        ("A1,A2:B4", "Sheet1!$A$2:$B$4", json!(["Cedar", "10"])),
    ] {
        let mut s = store_sales();
        s.execute("selection.set", json!({"range": selection})).unwrap();
        let result = s.execute("insert.pivotTable", json!({"destination": "E1"})).unwrap();
        assert_eq!(result["source"], expected_source, "{selection}");
        assert_eq!(result["fields"], expected_fields, "{selection}");
    }

    let mut s = store_sales();
    s.execute("cell.set", json!({"cell": "B1", "input": ""})).unwrap();
    s.execute("selection.set", json!({"range": "A2:B4"})).unwrap();
    let result = s.execute("insert.pivotTable", json!({"destination": "E1"})).unwrap();
    assert_eq!(result["source"], "Sheet1!$A$2:$B$4");
    assert_eq!(result["fields"], json!(["Cedar", "10"]));
}

#[test]
fn region_by_product_sum_of_sales() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({})).unwrap();
    s.execute("pivot.addField", json!({"field": "region", "area": "rows"})).unwrap();
    s.execute("pivot.addField", json!({"field": "Product", "area": "columns"})).unwrap();
    let r = s.execute("pivot.addField", json!({"field": "Sales", "area": "values"})).unwrap();
    assert_eq!(r["range"], "A3:E8");
    assert_eq!(text(&s, "A3"), "Sum of Sales");
    assert_eq!(text(&s, "B3"), "Column Labels");
    assert_eq!(text(&s, "A4"), "Row Labels");
    assert_eq!(text(&s, "B4"), "Apples");
    assert_eq!(text(&s, "C4"), "Pears");
    assert_eq!(text(&s, "D4"), "Plums");
    assert_eq!(text(&s, "E4"), "Grand Total");
    assert_eq!(text(&s, "A5"), "East");
    assert_eq!(text(&s, "A6"), "North");
    assert_eq!(text(&s, "A7"), "West");
    assert_eq!(text(&s, "A8"), "Grand Total");
    assert_eq!(val(&s, "B5"), Value::Number(160.0));
    assert_eq!(val(&s, "C5"), Value::Number(195.0));
    assert_eq!(val(&s, "E5"), Value::Number(415.0));
    assert_eq!(val(&s, "E8"), Value::Number(TOTAL));
    // Column grand totals add up too.
    let sum: f64 = ["B8", "C8", "D8"].iter().map(|a| val(&s, a).as_f64().unwrap()).sum();
    assert_eq!(sum, TOTAL);
    let rows: f64 = ["E5", "E6", "E7"].iter().map(|a| val(&s, a).as_f64().unwrap()).sum();
    assert_eq!(rows, TOTAL);
    // Styles: header bold, grand total bold with a top border.
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert!(d.wb.styles.get(sh.style_id(CellRef::parse("A4").unwrap())).font.bold);
    let g = d.wb.styles.get(sh.style_id(CellRef::parse("B8").unwrap()));
    assert!(g.font.bold && !g.borders.top.is_none());
    // Listing.
    let l = s.execute("pivot.list", json!({})).unwrap();
    assert_eq!(l[0]["values"][0]["name"], "Sum of Sales");
}

#[test]
fn multiple_value_fields_make_a_values_dimension() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales", {"field": "Units", "func": "average"}]})).unwrap();
    assert_eq!(text(&s, "A3"), "Row Labels");
    assert_eq!(text(&s, "B3"), "Sum of Sales");
    assert_eq!(text(&s, "C3"), "Average of Units");
    assert_eq!(text(&s, "A7"), "Grand Total");
    assert_eq!(val(&s, "B7"), Value::Number(TOTAL));
    assert_eq!(val(&s, "C7"), Value::Number(72.0 / 12.0));
    // With a column field the values become the innermost column level.
    s.execute("pivot.addField", json!({"field": "Product", "area": "columns"})).unwrap();
    assert_eq!(text(&s, "B4"), "Apples");
    assert_eq!(text(&s, "B5"), "Sum of Sales");
    assert_eq!(text(&s, "C5"), "Average of Units");
    assert_eq!(text(&s, "D4"), "Pears");
    assert_eq!(text(&s, "H4"), "Total Sum of Sales");
    assert_eq!(text(&s, "I4"), "Total Average of Units");
    let last = pt(&s).last_range.unwrap();
    assert_eq!(val(&s, &CellRef::new(last.end.row, 7).a1()), Value::Number(TOTAL));
}

#[test]
fn date_grouping_by_quarter_and_month() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Date"], "values": ["Sales"]})).unwrap();
    // Ungrouped: one row per date, shown with the source date format.
    assert_eq!(pt(&s).last_range.unwrap().height(), 14);
    s.execute("pivot.group", json!({"field": "Date", "by": "quarters"})).unwrap();
    assert_eq!(text(&s, "A4"), "Qtr1");
    assert_eq!(text(&s, "A7"), "Qtr4");
    assert_eq!(val(&s, "B4"), Value::Number(270.0));
    assert_eq!(val(&s, "B5"), Value::Number(160.0));
    assert_eq!(val(&s, "B8"), Value::Number(TOTAL));
    s.execute("pivot.group", json!({"field": "Date", "by": "months"})).unwrap();
    assert_eq!(text(&s, "A4"), "Jan");
    assert_eq!(text(&s, "A15"), "Dec");
    s.execute("pivot.group", json!({"field": "Date", "by": "years"})).unwrap();
    assert_eq!(text(&s, "A4"), "2026");
    assert!(s.execute("pivot.group", json!({"field": "Region", "by": "years"})).is_err());
}

#[test]
fn filters_and_report_filter_rows() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Product"], "values": ["Sales"], "filters": ["Region"]})).unwrap();
    // Report filter above the body; the body stays at A3.
    assert_eq!(text(&s, "A1"), "Region");
    assert_eq!(text(&s, "B1"), "(All)");
    assert_eq!(text(&s, "A3"), "Row Labels");
    s.execute("pivot.filter", json!({"field": "Region", "selected": ["East"]})).unwrap();
    assert_eq!(text(&s, "B1"), "East");
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(415.0));
    s.execute("pivot.filter", json!({"field": "Region", "selected": ["East", "west"]})).unwrap();
    assert_eq!(text(&s, "B1"), "(Multiple Items)");
    s.execute("pivot.filter", json!({"field": "Region", "selected": null})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(TOTAL));
    // Hidden items on a row field.
    s.execute("pivot.filter", json!({"field": "Product", "selected": ["Apples"]})).unwrap();
    assert_eq!(text(&s, "A4"), "Apples");
    assert_eq!(text(&s, "A5"), "Grand Total");
    assert_eq!(val(&s, "B5"), Value::Number(420.0));
    assert!(s.execute("pivot.filter", json!({"field": "Product", "selected": []})).is_err());
}

/// A selection of the most labels allowed (100,000) is looked up once per record, not scanned: the
/// report still filters case-insensitively.
#[test]
fn a_huge_filter_selection_is_matched_through_a_set() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Product"], "values": ["Sales"], "filters": ["Region"]})).unwrap();
    let mut selected: Vec<String> = (0..99_999).map(|i| format!("Region {i}")).collect();
    selected.push("EAST".into());
    s.execute("pivot.filter", json!({"field": "Region", "selected": selected})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(415.0));
}

#[test]
fn show_values_as() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.valueSettings", json!({"field": "Sum of Sales", "showAs": "percentOfGrandTotal"})).unwrap();
    let east = val(&s, "B4").as_f64().unwrap();
    assert!((east - 415.0 / TOTAL).abs() < 1e-12);
    assert_eq!(val(&s, "B7"), Value::Number(1.0));
    assert_eq!(text(&s, "B7"), "1");
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert_eq!(d.wb.styles.get(sh.style_id(CellRef::parse("B4").unwrap())).num_fmt.as_str(), "0.00%");
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "runningTotal"})).unwrap();
    assert_eq!(val(&s, "B4"), Value::Number(415.0));
    assert_eq!(val(&s, "B5"), Value::Number(415.0 + 135.0));
    assert_eq!(val(&s, "B6"), Value::Number(TOTAL));
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "rank"})).unwrap();
    assert_eq!(val(&s, "B4"), Value::Number(1.0));
    assert_eq!(val(&s, "B5"), Value::Number(3.0));
    assert_eq!(val(&s, "B6"), Value::Number(2.0));
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "normal", "func": "max", "numberFormat": "#,##0"})).unwrap();
    assert_eq!(text(&s, "B3"), "Max of Sales");
    assert_eq!(val(&s, "B4"), Value::Number(120.0));
    assert!(s.execute("pivot.valueSettings", json!({"index": 0, "name": "Sales"})).is_err());
    s.execute("pivot.valueSettings", json!({"index": 0, "name": "Biggest sale"})).unwrap();
    assert_eq!(text(&s, "B3"), "Biggest sale");
}

/// Running Total over nested rows adds up each child's value across the top-level items, in the
/// order they appear: the same value as summing the plain values of the earlier items' rows.
#[test]
fn running_total_over_nested_rows_adds_up_across_the_top_level_items() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales"]})).unwrap();
    let r = pt(&s).last_range.unwrap();
    let rows: Vec<u32> = (r.start.row + 1..r.end.row).collect();
    let read = |s: &Session| -> Vec<(String, f64)> {
        rows.iter().map(|row| (text(s, &CellRef::new(*row, 0).a1()), val(s, &CellRef::new(*row, 1).a1()).as_f64().unwrap_or(0.0))).collect()
    };
    let before = read(&s);
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "runningTotal"})).unwrap();
    let after = read(&s);
    // Region rows carry the report's top-level items (not indented); the others are products.
    let indent = |s: &Session, row: u32| {
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(row, 0))).align.indent
    };
    let (mut regions, mut products) = (0.0, std::collections::HashMap::<String, f64>::new());
    for (i, row) in rows.iter().enumerate() {
        let name = &before[i].0;
        let total = if indent(&s, *row) == 0 {
            regions += before[i].1;
            regions
        } else {
            let t = products.entry(name.clone()).or_insert(0.0);
            *t += before[i].1;
            *t
        };
        assert!((after[i].1 - total).abs() < 1e-9, "row {name}: {} vs {total}", after[i].1);
    }
}

#[test]
fn compact_vs_tabular_shapes() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales"]})).unwrap();
    // Compact: one label column; parents carry subtotals at the top; children indented.
    let r = pt(&s).last_range.unwrap();
    assert_eq!(r.width(), 2);
    // header + 3 regions + 9 (region, product) pairs present + grand total
    assert_eq!(r.height(), 1 + 3 + 9 + 1);
    assert_eq!(text(&s, "A4"), "East");
    assert_eq!(val(&s, "B4"), Value::Number(415.0));
    assert_eq!(text(&s, "A5"), "Apples");
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert_eq!(d.wb.styles.get(sh.style_id(CellRef::parse("A5").unwrap())).align.indent, 1);
    assert!(d.wb.styles.get(sh.style_id(CellRef::parse("A4").unwrap())).font.bold);
    // Outline: one column per field.
    s.execute("pivot.layout", json!({"layout": "outline"})).unwrap();
    let r = pt(&s).last_range.unwrap();
    assert_eq!(r.width(), 3);
    assert_eq!(text(&s, "A3"), "Region");
    assert_eq!(text(&s, "B3"), "Product");
    assert_eq!(text(&s, "A4"), "East");
    assert_eq!(text(&s, "B5"), "Apples");
    // Tabular: first child on its parent's row; "East Total" rows below each group.
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    let r = pt(&s).last_range.unwrap();
    assert_eq!(r.width(), 3);
    assert_eq!(r.height(), 1 + 9 + 3 + 1);
    assert_eq!(text(&s, "A4"), "East");
    assert_eq!(text(&s, "B4"), "Apples");
    assert_eq!(text(&s, "A5"), "");
    assert_eq!(text(&s, "B5"), "Pears");
    assert_eq!(text(&s, "A7"), "East Total");
    assert_eq!(val(&s, "C7"), Value::Number(415.0));
    // No subtotals, no grand totals.
    s.execute("pivot.layout", json!({"subtotals": false, "grandTotalsCols": false})).unwrap();
    assert_eq!(pt(&s).last_range.unwrap().height(), 1 + 9);
    // Collapse East in compact layout: its children disappear.
    s.execute("pivot.layout", json!({"layout": "compact", "subtotals": "top"})).unwrap();
    s.execute("pivot.collapse", json!({"field": "Region", "items": ["East"]})).unwrap();
    assert_eq!(text(&s, "A4"), "East");
    assert_eq!(text(&s, "A5"), "North");
    s.execute("pivot.collapse", json!({"field": "Region", "collapse": false})).unwrap();
    assert_eq!(text(&s, "A5"), "Apples");
}

fn assert_values_on_rows_default(s: &Session) {
    let p = pt(s);
    assert!(p.values_on_rows);
    assert_eq!(p.values_position, None);
    let r = p.last_range.unwrap();
    assert_eq!(r.width(), 2);
    // header + 3 × (region + 2 values) + 2 grand totals
    assert_eq!(r.height(), 1 + 9 + 2);
    assert_eq!(text(s, "A4"), "East");
    assert_eq!(val(s, "B4"), Value::Empty);
    assert_eq!(text(s, "A5"), "Sum of Sales");
    assert_eq!(val(s, "B5"), Value::Number(415.0));
    assert_eq!(text(s, "A6"), "Sum of Units");
    assert_eq!(val(s, "B6"), Value::Number(33.0));
    assert_eq!(text(s, "A13"), "Total Sum of Sales");
    assert_eq!(val(s, "B13"), Value::Number(TOTAL));
    assert_eq!(text(s, "A14"), "Total Sum of Units");
    assert_eq!(val(s, "B14"), Value::Number(72.0));
}

fn assert_values_on_rows_tabular(s: &mut Session) {
    // Tabular, no column field: "Total" heads the data column, as Excel saves it.
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    assert_eq!(text(s, "A3"), "Region");
    assert_eq!(text(s, "B3"), "Values");
    assert_eq!(text(s, "C3"), "Total");
    // The Values field's caption heads its column, as in Excel's saved reports.
    edit_pt(s, |p| p.data_caption = Some("Data".into()));
    assert_eq!(text(s, "B3"), "Data");
    edit_pt(s, |p| p.data_caption = None);
}

fn assert_values_on_rows_position(s: &mut Session) {
    s.execute("pivot.layout", json!({"layout": "compact"})).unwrap();
    // Σ Values before Region: the value fields are the outer items.
    s.execute("pivot.moveField", json!({"field": "Values", "from": "rows", "to": "rows", "position": 0})).unwrap();
    assert_eq!(pt(s).values_position, Some(0));
    assert_eq!(text(s, "A4"), "Sum of Sales");
    assert_eq!(val(s, "B4"), Value::Empty);
    assert_eq!(text(s, "A5"), "East");
    assert_eq!(val(s, "B5"), Value::Number(415.0));
    assert_eq!(text(s, "A8"), "Sum of Units");
    assert_eq!(text(s, "A9"), "East");
    assert_eq!(val(s, "B9"), Value::Number(33.0));
    assert_eq!(text(s, "A12"), "Total Sum of Sales");
    assert_eq!(val(s, "B13"), Value::Number(72.0));
    // Adding a row field in front keeps Σ Values ahead of Region.
    s.execute("pivot.addField", json!({"field": "Product", "area": "rows", "position": 0})).unwrap();
    assert_eq!(pt(s).values_position, Some(1));
    s.execute("pivot.removeField", json!({"field": "Product", "area": "rows"})).unwrap();
    assert_eq!(pt(s).values_position, Some(0));
    // No row field: one line per value field and no grand total.
    s.execute("pivot.removeField", json!({"field": "Region", "area": "rows"})).unwrap();
    let r = pt(s).last_range.unwrap();
    assert_eq!(r.height(), 1 + 2);
    assert_eq!(text(s, "A4"), "Sum of Sales");
    assert_eq!(val(s, "B4"), Value::Number(TOTAL));
    assert_eq!(text(s, "A5"), "Sum of Units");
    assert_eq!(val(s, "B5"), Value::Number(72.0));
    // Back to Columns.
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "rows", "to": "columns"})).unwrap();
    assert!(!pt(s).values_on_rows);
    assert_eq!(text(s, "A3"), "Sum of Sales");
    assert_eq!(text(s, "B3"), "Sum of Units");
    assert!(s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "filters"})).is_err());
    assert!(s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "rows", "to": "columns"})).is_err());
}

#[test]
fn explicit_values_drop_position_is_atomic_and_validated() {
    for command in ["pivot.addField", "pivot.moveField"] {
        let mut s = sales();
        s.execute("insert.pivotTable", json!({"rows":["Region"],"columns":["Product"],"values":["Sales","Units"]})).unwrap();
        s.execute("pivot.moveField", json!({"field":"Σ Values","from":"columns","to":"rows","position":0})).unwrap();
        let before = serde_json::to_value(pt(&s)).unwrap();
        let undo = s.active().unwrap().undo.len();
        let params = json!({"field":"Product","area":"rows","from":"columns","to":"rows","position":0,"valuesPosition":0});
        for invalid in [json!(-1), json!(999), json!("0"), json!(null), json!(u64::MAX)] {
            let mut bad = params.clone();
            bad["valuesPosition"] = invalid;
            assert!(s.execute(command, bad).is_err());
            assert_eq!(serde_json::to_value(pt(&s)).unwrap(), before);
            assert_eq!(s.active().unwrap().undo.len(), undo);
        }
        let mut wrong_area = params.clone();
        wrong_area["area"] = json!("columns");
        wrong_area["to"] = json!("columns");
        assert!(s.execute(command, wrong_area).is_err());
        assert_eq!(serde_json::to_value(pt(&s)).unwrap(), before);
        assert_eq!(s.active().unwrap().undo.len(), undo);
        s.execute(command, params).unwrap();
        assert_eq!(pt(&s).values_position, Some(0));
        assert_eq!(pt(&s).rows.iter().map(|f| f.source_col.as_str()).collect::<Vec<_>>(), ["Product", "Region"]);
        assert_eq!(s.active().unwrap().undo.len(), undo + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(serde_json::to_value(pt(&s)).unwrap(), before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(pt(&s).values_position, Some(0));
    }
}

#[test]
fn values_on_rows_layouts() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales", "Units"]})).unwrap();
    assert_eq!(text(&s, "C3"), "Sum of Units");
    // Σ Values after Region: each region holds one line per value field.
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows"})).unwrap();
    assert_values_on_rows_default(&s);
    assert_values_on_rows_tabular(&mut s);
    assert_values_on_rows_position(&mut s);
}

#[test]
fn collapsed_item_puts_values_in_the_values_column() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales", "Units"]})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows"})).unwrap();
    s.execute("pivot.collapse", json!({"field": "Region", "items": ["East"]})).unwrap();
    for layout in ["tabular", "outline"] {
        s.execute("pivot.layout", json!({"layout": layout})).unwrap();
        assert_eq!(text(&s, "C3"), "Values", "{layout}");
        let east = (4..20).find(|r| text(&s, &format!("A{r}")) == "East").unwrap();
        let first = if layout == "tabular" { east } else { east + 1 };
        assert_eq!(text(&s, &format!("B{first}")), "", "{layout}");
        assert_eq!(text(&s, &format!("C{first}")), "Sum of Sales", "{layout}");
        assert_eq!(val(&s, &format!("D{first}")), Value::Number(415.0), "{layout}");
        assert_eq!(text(&s, &format!("C{}", first + 1)), "Sum of Units", "{layout}");
    }
}

#[test]
fn values_stay_last_in_columns() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Product"], "columns": ["Region"], "values": ["Sales", "Units"]})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "columns", "position": 0})).unwrap();
    let p = pt(&s);
    assert!(!p.values_on_rows);
    assert_eq!(p.values_position, None);
    // Σ Values to Rows and back with a position: still last in Columns.
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows"})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "rows", "to": "columns", "position": 0})).unwrap();
    assert_eq!(pt(&s).values_position, None);
    assert_eq!(text(&s, "B5"), "Sum of Sales");
    assert_eq!(text(&s, "C5"), "Sum of Units");
}

#[test]
fn change_source_keeps_values_ahead_of_its_field() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales", "Units"]})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows", "position": 1})).unwrap();
    // The new source has no Region: Σ Values stays ahead of Product.
    s.execute("pivot.changeSource", json!({"source": "Sheet1!B1:E13"})).unwrap();
    let p = pt(&s);
    assert_eq!(p.rows.len(), 1);
    assert_eq!(p.values_position, Some(0));
    assert_eq!(text(&s, "A4"), "Sum of Sales");
    assert_eq!(text(&s, "A5"), "Apples");
}

fn assert_values_between_compact_rows(s: &Session) {
    // Compact: East, then per value field its products, then per-value subtotals of East.
    assert_eq!(text(s, "A4"), "East");
    assert_eq!(text(s, "A5"), "Sum of Sales");
    assert_eq!(text(s, "A6"), "Apples");
    assert_eq!(val(s, "B6"), Value::Number(160.0));
    assert_eq!(text(s, "A9"), "Sum of Units");
    assert_eq!(text(s, "A10"), "Apples");
    assert_eq!(val(s, "B10"), Value::Number(16.0));
    assert_eq!(text(s, "A13"), "East Sum of Sales");
    assert_eq!(val(s, "B13"), Value::Number(415.0));
    assert_eq!(text(s, "A14"), "East Sum of Units");
    assert_eq!(val(s, "B14"), Value::Number(33.0));
    let d = s.doc().unwrap();
    let sh = d.wb.active().unwrap();
    assert_eq!(d.wb.styles.get(sh.style_id(CellRef::parse("A5").unwrap())).align.indent, 1);
    assert_eq!(d.wb.styles.get(sh.style_id(CellRef::parse("A6").unwrap())).align.indent, 2);
}

fn assert_values_between_outline(s: &mut Session) {
    // Outline: one column per level, "Values" heads the Σ Values column.
    s.execute("pivot.layout", json!({"layout": "outline"})).unwrap();
    assert_eq!(pt(s).last_range.unwrap().width(), 4);
    assert_eq!(text(s, "A3"), "Region");
    assert_eq!(text(s, "B3"), "Values");
    assert_eq!(text(s, "C3"), "Product");
    assert_eq!(text(s, "B5"), "Sum of Sales");
    assert_eq!(text(s, "C6"), "Apples");
    assert_eq!(val(s, "D6"), Value::Number(160.0));
}

fn assert_values_between_tabular(s: &mut Session) {
    // Tabular: labels start on their parent's row; totals per value field below each group.
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    assert_eq!(text(s, "A4"), "East");
    assert_eq!(text(s, "B4"), "Sum of Sales");
    assert_eq!(text(s, "C4"), "Apples");
    assert_eq!(val(s, "D4"), Value::Number(160.0));
    assert_eq!(text(s, "B7"), "Sum of Units");
    assert_eq!(text(s, "C7"), "Apples");
    assert_eq!(val(s, "D7"), Value::Number(16.0));
    assert_eq!(text(s, "A10"), "East Sum of Sales");
    assert_eq!(val(s, "D10"), Value::Number(415.0));
    assert_eq!(text(s, "A11"), "East Sum of Units");
    let r = pt(s).last_range.unwrap();
    let last = r.end.row + 1;
    assert_eq!(text(s, &format!("A{}", last - 1)), "Total Sum of Sales");
    assert_eq!(text(s, &format!("A{last}")), "Total Sum of Units");
    assert_eq!(val(s, &format!("D{last}")), Value::Number(72.0));
}

#[test]
fn values_on_rows_between_row_fields() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales", "Units"]})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows", "position": 1})).unwrap();
    assert_values_between_compact_rows(&s);
    assert_values_between_outline(&mut s);
    assert_values_between_tabular(&mut s);
}

#[test]
fn refresh_after_source_edits() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "1100"})).unwrap();
    // Refresh All picks the change up.
    let r = s.execute("data.refreshAll", json!({})).unwrap();
    assert_eq!(r["refreshed"], 1);
    let d = s.doc().unwrap();
    let si = d.wb.sheet_index("Sheet2").unwrap();
    let sh = d.wb.sheet(si).unwrap();
    assert_eq!(sh.value(CellRef::parse("B4").unwrap()), Value::Number(1415.0));
    assert_eq!(sh.value(CellRef::parse("B7").unwrap()), Value::Number(TOTAL + 1000.0));
    // pivot.refresh by name; change source to fewer rows.
    s.execute("pivot.changeSource", json!({"pivot": "PivotTable1", "source": "Sheet1!A1:E3"})).unwrap();
    let d = s.doc().unwrap();
    let sh = d.wb.sheet(si).unwrap();
    assert_eq!(sh.value(CellRef::parse("A6").unwrap()).display(), "Grand Total");
    assert_eq!(sh.value(CellRef::parse("B6").unwrap()), Value::Number(1150.0));
    // Old rows were cleared.
    assert_eq!(sh.value(CellRef::parse("A7").unwrap()), Value::Empty);
    s.execute("pivot.refresh", json!({"pivot": "PivotTable1"})).unwrap();
}

/// #3737: renaming the source table keeps a table-backed PivotTable working, before and after an
/// XLSX round trip.
#[test]
fn source_follows_a_renamed_table() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Amount"], ["East", 10], ["West", 20]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "header": true, "name": "Sales"})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"source": "Sales", "destination": "Sheet1!E1", "name": "RegionPivot", "rows": ["Region"], "values": [{"field": "Amount", "func": "sum"}]}),
    )
    .unwrap();
    s.execute("pivot.refresh", json!({"pivot": "RegionPivot"})).unwrap();
    let source = |s: &Session| s.doc().unwrap().wb.sheet(0).unwrap().pivots[0].source.clone();
    let total = |s: &Session| s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse("F4").unwrap());
    s.execute("table.rename", json!({"table": "Sales", "name": "RenamedSales"})).unwrap();
    assert_eq!(source(&s), "RenamedSales");
    // Undo restores the old source with the old table name.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(source(&s), "Sales");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(source(&s), "RenamedSales");
    s.execute("cell.set", json!({"cell": "B2", "input": "12"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "RegionPivot"})).unwrap();
    assert_eq!(total(&s), Value::Number(32.0));
    // The PivotTable is saved and still resolves after reopening.
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    let pts = &back.sheet(0).unwrap().pivots;
    assert_eq!(pts.len(), 1);
    assert!(crate::pivot::resolve_source(&back, &pts[0].source, 0).is_ok(), "{}", pts[0].source);
}

/// Edits the active sheet's last PivotTable in the model (settings only a file sets) and
/// refreshes it.
fn edit_pt(s: &mut Session, f: impl FnOnce(&mut gridcraft_model::PivotTable)) {
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    let si = wb.active_sheet();
    f(wb.sheet_mut(si).unwrap().pivots.last_mut().unwrap());
    s.execute("pivot.refresh", json!({})).unwrap();
}

#[test]
fn sort_by_value_within_each_parent() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    // East 415, West 285, North 135.
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc", "by": "Sum of Sales"})).unwrap();
    assert_eq!(pt(&s).rows[0].sort_by.as_deref(), Some("Sum of Sales"));
    assert_eq!([text(&s, "A4"), text(&s, "A5"), text(&s, "A6")], ["East", "West", "North"]);
    s.execute("pivot.sort", json!({"field": "Region", "order": "asc", "by": "Sales"})).unwrap();
    assert_eq!([text(&s, "A4"), text(&s, "A5"), text(&s, "A6")], ["North", "West", "East"]);
    assert!(s.execute("pivot.sort", json!({"field": "Region", "order": "asc", "by": "Nope"})).is_err());
    // The sort follows a renamed value field; sorting without `by` sorts by label again.
    s.execute("pivot.valueSettings", json!({"field": "Sum of Sales", "name": "Revenue"})).unwrap();
    assert_eq!(pt(&s).rows[0].sort_by.as_deref(), Some("Revenue"));
    assert_eq!(text(&s, "A4"), "North");
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc"})).unwrap();
    assert_eq!(pt(&s).rows[0].sort_by, None);
    assert_eq!(text(&s, "A4"), "West");
    // Inner items sort within their parent; subtotals stay with their group.
    s.execute("pivot.addField", json!({"field": "Product", "area": "rows"})).unwrap();
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc", "by": "Revenue"})).unwrap();
    s.execute("pivot.sort", json!({"field": "Product", "order": "desc", "by": "Revenue"})).unwrap();
    // East: Pears 195, Apples 160, Plums 60.
    assert_eq!([text(&s, "A4"), text(&s, "B4"), text(&s, "B5"), text(&s, "B6"), text(&s, "A7")], ["East", "Pears", "Apples", "Plums", "East Total"]);
    assert_eq!(val(&s, "C4"), Value::Number(195.0));
    // West: Apples 170, Plums 70, Pears 45.
    assert_eq!([text(&s, "A8"), text(&s, "B8"), text(&s, "B9"), text(&s, "B10")], ["West", "Apples", "Plums", "Pears"]);
    // Columns sort by their row totals.
    s.execute("pivot.moveField", json!({"field": "Region", "from": "rows", "to": "columns"})).unwrap();
    assert_eq!([text(&s, "B4"), text(&s, "C4"), text(&s, "D4")], ["East", "West", "North"]);
}

#[test]
fn captions_renamed_items_and_manual_order() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    edit_pt(&mut s, |p| {
        p.row_header_caption = Some("Area".into());
        p.col_header_caption = Some("Fruit".into());
        p.grand_total_caption = Some("Everything".into());
        p.rows[0].item_captions = vec![("East".into(), "Eastern".into())];
        p.columns[0].sort = PivotSort::None;
        p.columns[0].item_order = vec!["Plums".into(), "Pears".into()];
    });
    assert_eq!(text(&s, "A4"), "Area");
    assert_eq!(text(&s, "B3"), "Fruit");
    // Listed items first, the rest after.
    assert_eq!([text(&s, "B4"), text(&s, "C4"), text(&s, "D4"), text(&s, "E4")], ["Plums", "Pears", "Apples", "Everything"]);
    assert_eq!(text(&s, "A5"), "Eastern");
    assert_eq!(text(&s, "A8"), "Everything");
    // A renamed item sorts by its label still, and a filter still names it by its label.
    s.execute("pivot.filter", json!({"field": "Region", "selected": ["East"]})).unwrap();
    assert_eq!(text(&s, "A5"), "Eastern");
    assert_eq!(val(&s, "E5"), Value::Number(415.0));
    // Outline layout: the field's custom name heads its column.
    edit_pt(&mut s, |p| {
        p.layout = PivotLayout::Outline;
        p.rows[0].caption = Some("Sales area".into());
        p.columns[0].caption = Some("Kind".into());
    });
    assert_eq!(text(&s, "A4"), "Sales area");
    assert_eq!(text(&s, "B3"), "Kind");
}

#[test]
fn field_subtotals_repeat_labels_and_values_row() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    assert_eq!(text(&s, "A7"), "East Total");
    // Region without subtotals although the table has them; labels repeated on every row.
    edit_pt(&mut s, |p| {
        p.rows[0].subtotal = Some(false);
        p.rows[0].repeat_labels = true;
    });
    assert_eq!(pt(&s).last_range.unwrap().height(), 1 + 9 + 1);
    assert_eq!([text(&s, "A4"), text(&s, "A5"), text(&s, "A6"), text(&s, "A7")], ["East", "East", "East", "North"]);
    assert_eq!(text(&s, "B7"), "Apples");
    // Outline repeats the labels too.
    s.execute("pivot.layout", json!({"layout": "outline"})).unwrap();
    assert_eq!([text(&s, "A4"), text(&s, "B4"), text(&s, "A5"), text(&s, "B5")], ["East", "", "East", "Apples"]);
    // Two values without a column field: the Values row (Outline/Tabular) holds the caption.
    s.execute("pivot.removeField", json!({"field": "Product"})).unwrap();
    s.execute("pivot.addField", json!({"field": "Units", "area": "values"})).unwrap();
    assert_eq!(text(&s, "B3"), "Values");
    assert_eq!([text(&s, "A4"), text(&s, "B4"), text(&s, "C4")], ["Region", "Sum of Sales", "Sum of Units"]);
    edit_pt(&mut s, |p| p.data_caption = Some("Data".into()));
    assert_eq!(text(&s, "B3"), "Data");
    edit_pt(&mut s, |p| p.show_values_row = false);
    assert_eq!([text(&s, "A3"), text(&s, "B3")], ["Region", "Sum of Sales"]);
    // Compact layout never shows it.
    edit_pt(&mut s, |p| {
        p.show_values_row = true;
        p.layout = PivotLayout::Compact;
    });
    assert_eq!([text(&s, "A3"), text(&s, "B3")], ["Row Labels", "Sum of Sales"]);
}

#[test]
fn empty_cell_caption_classic_layout_and_date_order() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Units"], "values": ["Sales"]})).unwrap();
    // East has no record with 1 unit: blank, or the "For empty cells show" caption.
    assert_eq!([text(&s, "A5"), text(&s, "B4"), text(&s, "B5")], ["East", "1", ""]);
    edit_pt(&mut s, |p| p.empty_caption = Some("0".into()));
    assert_eq!(text(&s, "B5"), "0");
    // Classic layout, one value and no column field: the value caption above the row
    // headers and a "Total" column.
    s.execute("pivot.removeField", json!({"field": "Units"})).unwrap();
    edit_pt(&mut s, |p| {
        p.layout = PivotLayout::Tabular;
        p.classic_layout = true;
    });
    assert_eq!([text(&s, "A3"), text(&s, "A4"), text(&s, "B4"), text(&s, "A5")], ["Sum of Sales", "Region", "Total", "East"]);
    assert_eq!(pt(&s).last_range.unwrap().height(), 2 + 3 + 1);
    // A field number format applies to the item labels; date items sort after text, as in
    // Excel.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "C13", "input": "NA"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    s.execute("pivot.removeField", json!({"field": "Region"})).unwrap();
    s.execute("pivot.addField", json!({"field": "Date", "area": "rows"})).unwrap();
    edit_pt(&mut s, |p| p.rows[0].number_format = Some("m/d/yyyy".into()));
    assert_eq!(text(&s, "A5"), "NA");
}

#[test]
fn only_date_formatted_cells_sort_as_dates() {
    // The two mixed columns of ClosedXML's VariousDataTypesInTableColumns, in source order.
    // Excel caches each date-formatted cell as `<d>` and each General one as `<n>`, and its
    // saved items list numbers first and dates after errors, whatever the first cell is.
    let mixed = ["", "TRUE", "14.5", "10", "ABC", "=1/0", "8/10/2020", "16:30"];
    // 1 and 1.52… are 12/31/1899 and 12/31/1899 12:30, which typed input reads as text.
    let with_num = ["1", "1.5208333333333333", "12/24/2020", "16:30", "0.1", "45000", ""];
    let order = |inputs: &[&str], dates: Option<&str>| -> Vec<String> {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "K"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "V"})).unwrap();
        for (i, input) in inputs.iter().enumerate() {
            s.execute("cell.set", json!({"cell": format!("A{}", i + 2), "input": input})).unwrap();
            s.execute("cell.set", json!({"cell": format!("B{}", i + 2), "input": "1"})).unwrap();
        }
        if let Some(range) = dates {
            s.execute("home.formatCells", json!({"range": range, "style": {"num_fmt": "m/d/yyyy h:mm"}})).unwrap();
        }
        s.execute("selection.set", json!({"range": "A1"})).unwrap();
        s.execute("insert.pivotTable", json!({"rows": ["K"], "values": ["V"]})).unwrap();
        edit_pt(&mut s, |p| p.rows[0].sort = PivotSort::Asc);
        let wb = &s.doc().unwrap().wb;
        let si = wb.active_sheet();
        let out = crate::pivot::compute(wb, wb.sheet(si).unwrap().pivots.last().unwrap(), si).unwrap();
        out.grid.iter().skip(1).filter_map(|r| r.first().map(|c| c.value.display())).filter(|l| l != "Grand Total").collect()
    };
    // Excel's saved <items> order for each field.
    let excel_mixed = ["10", "14.5", "ABC", "TRUE", "#DIV/0!", "0.6875", "44053", "(blank)"];
    let excel_with_num = ["0.1", "45000", "0.6875", "1", "1.52083333333333", "44189", "(blank)"];
    assert_eq!(order(&mixed, None), excel_mixed);
    assert_eq!(order(&with_num, Some("A2:A3")), excel_with_num);
    // One number in a date cell and in a General cell is one item, which sorts as a number
    // whichever cell comes first.
    let number = ["5", "44053", "ABC"];
    assert_eq!(order(&["5", "8/10/2020", "44053", "ABC"], None), number);
    assert_eq!(order(&["5", "44053", "8/10/2020", "ABC"], None), number);
}

#[test]
fn a_general_cell_filtered_out_still_makes_its_number_sort_as_a_number() {
    // 3/15/2023 is 45000: the General 45000 in row 3 makes that item a number, as in Excel's
    // cache, even when the report filter leaves only the date cell.
    let order = |filter: bool| -> Vec<String> {
        let mut s = Session::new();
        s.new_workbook();
        for (cell, input) in [("A1", "K"), ("B1", "V"), ("C1", "R"), ("A2", "3/15/2023"), ("A3", "45000"), ("A4", "ABC")] {
            s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        for (row, r) in [(2, "a"), (3, "b"), (4, "a")] {
            s.execute("cell.set", json!({"cell": format!("B{row}"), "input": "1"})).unwrap();
            s.execute("cell.set", json!({"cell": format!("C{row}"), "input": r})).unwrap();
        }
        s.execute("selection.set", json!({"range": "A1"})).unwrap();
        s.execute("insert.pivotTable", json!({"rows": ["K"], "values": ["V"], "filters": ["R"]})).unwrap();
        s.execute("pivot.sort", json!({"field": "K", "order": "asc"})).unwrap();
        if filter {
            s.execute("pivot.filter", json!({"field": "R", "selected": ["a"]})).unwrap();
        }
        let wb = &s.doc().unwrap().wb;
        let si = wb.active_sheet();
        let out = crate::pivot::compute(wb, wb.sheet(si).unwrap().pivots.last().unwrap(), si).unwrap();
        out.grid.iter().filter_map(|r| r.first().map(|c| c.value.display())).filter(|l| l == "45000" || l == "ABC").collect()
    };
    assert_eq!(order(false), ["45000", "ABC"]);
    assert_eq!(order(true), ["45000", "ABC"]);
}

#[test]
fn dates_sort_after_logicals_and_errors() {
    // Excel's ascending item order: numbers, text, logicals, errors, dates, blanks.
    let mut s = sales();
    s.execute("cell.set", json!({"cell": "C11", "input": "TRUE"})).unwrap();
    s.execute("cell.set", json!({"cell": "C12", "input": "=1/0"})).unwrap();
    s.execute("cell.set", json!({"cell": "C13", "input": "NA"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Date"], "values": ["Sales"]})).unwrap();
    edit_pt(&mut s, |p| {
        p.rows[0].number_format = None;
        p.rows[0].sort = PivotSort::Asc;
    });
    let p = pt(&s);
    let r = p.last_range.unwrap();
    let labels: Vec<String> = (r.start.row + 1..=r.end.row).map(|row| text(&s, &CellRef::new(row, r.start.col).a1())).collect();
    // 46037 is 1/15/2026, the first date.
    assert_eq!(labels[..4], ["NA", "TRUE", "#DIV/0!", "46037"]);
}

fn pivot_chart(s: &Session) -> gridcraft_model::Chart {
    s.doc().unwrap().wb.active().unwrap().charts.last().unwrap().clone()
}
fn plotted(s: &Session) -> Vec<Vec<Option<f64>>> {
    let d = s.doc().unwrap();
    let data = gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), &pivot_chart(s));
    data.series.into_iter().map(|x| x.values).collect()
}

#[test]
fn pivot_chart_follows_the_report() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    // Any cell of the report picks the PivotTable.
    let r = s.execute("insert.pivotChart", json!({"pivot": "B5"})).unwrap();
    assert_eq!(r["series"], 1);
    let ch = pivot_chart(&s);
    assert_eq!(ch.pivot.as_deref(), Some("Sheet2!PivotTable1"));
    assert_eq!(ch.title.as_deref(), Some("Total"));
    assert_eq!(ch.series[0].values, "Sheet2!$B$4:$B$6");
    assert_eq!(ch.series[0].categories.as_deref(), Some("Sheet2!$A$4:$A$6"));
    assert_eq!(plotted(&s), vec![vec![Some(415.0), Some(135.0), Some(285.0)]]);
    // A column field: one series per item, rebound by the layout change.
    s.execute("pivot.addField", json!({"field": "Product", "area": "columns"})).unwrap();
    let ch = pivot_chart(&s);
    let names: Vec<_> = ch.series.iter().map(|x| x.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, vec!["\"Apples\"", "\"Pears\"", "\"Plums\""]);
    assert_eq!(plotted(&s)[0], vec![Some(160.0), Some(90.0), Some(170.0)]);
    // Nested row fields: the innermost items only, as a union around the parent rows.
    s.execute("pivot.moveField", json!({"field": "Product", "from": "columns", "to": "rows"})).unwrap();
    let ch = pivot_chart(&s);
    assert!(ch.series[0].values.starts_with('('), "{}", ch.series[0].values);
    let pts = plotted(&s);
    assert_eq!(pts[0].len(), 9);
    assert_eq!(pts[0].iter().flatten().sum::<f64>(), TOTAL);
    // Survives an XLSX round trip as a PivotChart.
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    let si = back.sheet_index("Sheet2").unwrap();
    assert_eq!(back.sheet(si).unwrap().charts.first().and_then(|c| c.pivot.clone()).as_deref(), Some("Sheet2!PivotTable1"));
    // Renaming the sheet keeps the link; a refresh still rebinds.
    s.execute("sheet.rename", json!({"name": "Report"})).unwrap();
    assert_eq!(pivot_chart(&s).pivot.as_deref(), Some("Report!PivotTable1"));
    s.execute("pivot.moveField", json!({"field": "Region", "from": "rows", "to": "columns"})).unwrap();
    assert_eq!(pivot_chart(&s).series.len(), 3);
    // Deleting the PivotTable leaves an ordinary chart.
    s.execute("pivot.delete", json!({})).unwrap();
    assert_eq!(pivot_chart(&s).pivot, None);
}

#[test]
fn pivot_chart_errors() {
    let mut s = sales();
    // No PivotTable yet.
    assert!(s.execute("insert.pivotChart", json!({})).is_err());
    s.execute("insert.pivotTable", json!({"rows": ["Region"]})).unwrap();
    // Not in the report; no values.
    assert!(s.execute("insert.pivotChart", json!({"pivot": "Z99"})).is_err());
    assert!(s.execute("insert.pivotChart", json!({})).unwrap_err().to_string().contains("Values"));
    s.execute("pivot.addField", json!({"field": "Units", "area": "values"})).unwrap();
    let r = s.execute("insert.pivotChart", json!({"pivot": "PivotTable1", "type": "line", "title": null})).unwrap();
    assert_eq!(r["series"], 1);
    let ch = pivot_chart(&s);
    assert_eq!(ch.kind, gridcraft_model::ChartKind::Line);
    assert_eq!(ch.title, None);
    // One undo step.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().charts.is_empty());
}

#[test]
fn a_calculated_field_cannot_use_distinct_count() {
    // It is computed from the report's totals, so there are no per-record values to count.
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.calculatedField", json!({"name": "Price", "formula": "Sales / Units"})).unwrap();
    assert_eq!(text(&s, "C3"), "Sum of Price");
    let before = s.doc().unwrap().wb.clone();
    let set = s.execute("pivot.valueSettings", json!({"field": "Price", "func": "distinctCount"}));
    assert!(set.unwrap_err().to_string().contains("Distinct Count"));
    assert_eq!(s.doc().unwrap().wb, before, "a rejected change leaves the workbook as it was");
    s.execute("pivot.removeField", json!({"field": "Price", "area": "values"})).unwrap();
    let add = s.execute("pivot.addField", json!({"field": "Price", "area": "values", "func": "distinctCount"}));
    assert!(add.unwrap_err().to_string().contains("Distinct Count"));
    // A source field still takes it, and a calculated field keeps its other functions.
    s.execute("pivot.addField", json!({"field": "Product", "area": "values", "func": "distinctCount"})).unwrap();
    s.execute("pivot.addField", json!({"field": "Price", "area": "values", "func": "sum"})).unwrap();
}

#[test]
fn calculated_field_on_sums() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    let r = s.execute("pivot.calculatedField", json!({"name": "Price", "formula": "Sales / Units"})).unwrap();
    assert_eq!(r["formula"], "=Sales / Units");
    assert_eq!(text(&s, "C3"), "Sum of Price");
    assert_eq!(text(&s, "A4"), "East");
    // East: 415 sales over 33 units, from the sums.
    let east = val(&s, "C4").as_f64().unwrap();
    assert!((east - 415.0 / 33.0).abs() < 1e-12, "{east}");
    // The grand total applies the formula to the totals, not the sum of the rows.
    assert_eq!(text(&s, "A7"), "Grand Total");
    let total = val(&s, "C7").as_f64().unwrap();
    assert!((total - TOTAL / 72.0).abs() < 1e-12, "{total}");
    // Quoted names, functions, and another calculated field.
    s.execute("pivot.calculatedField", json!({"name": "Rounded", "formula": "=ROUND('Price'*2,1)"})).unwrap();
    assert_eq!(val(&s, "D4"), Value::Number(25.2));
    // Division by zero shows #DIV/0! cells.
    s.execute("pivot.calculatedField", json!({"name": "Zero", "formula": "=Sales/(Units-Units)"})).unwrap();
    assert_eq!(val(&s, "E4"), Value::Error(CellError::Div0));
    // Change and delete.
    s.execute("pivot.calculatedField", json!({"name": "zero", "formula": "=Units*2"})).unwrap();
    assert_eq!(val(&s, "E4"), Value::Number(66.0));
    s.execute("pivot.calculatedField", json!({"name": "Zero", "delete": true})).unwrap();
    assert_eq!(pt(&s).values.len(), 3);
    assert_eq!(pt(&s).calculated_fields.len(), 2);
    // The field list shows calculated fields.
    let f = s.execute("pivot.fields", json!({})).unwrap();
    assert!(f["fields"].as_array().unwrap().iter().any(|x| x["name"] == "Price" && x["calculated"] == true));
}

#[test]
fn calculated_field_errors() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    let mut e = |p: Json| s.execute("pivot.calculatedField", p).unwrap_err().to_string();
    assert!(e(json!({"name": "Bad", "formula": "=Sales*Bogus"})).contains("Bogus"));
    assert!(e(json!({"name": "Bad", "formula": "=A1*2"})).contains("cells"));
    assert!(e(json!({"name": "Bad", "formula": "=Sales*("})).contains("error"));
    assert!(e(json!({"name": "Sales", "formula": "=1"})).contains("already exists"));
    assert!(e(json!({"name": "Bad"})).contains("formula"));
    assert!(e(json!({"name": "Gone", "delete": true})).contains("Gone"));
    // A cycle is refused.
    s.execute("pivot.calculatedField", json!({"name": "X", "formula": "=Sales"})).unwrap();
    s.execute("pivot.calculatedField", json!({"name": "Y", "formula": "=X*2"})).unwrap();
    let err = s.execute("pivot.calculatedField", json!({"name": "X", "formula": "=Y"})).unwrap_err().to_string();
    assert!(err.contains("itself"), "{err}");
    // Calculated fields only go to Values; nothing changed after the failures.
    assert!(s.execute("pivot.addField", json!({"field": "Y", "area": "rows"})).is_err());
    assert_eq!(pt(&s).calculated_fields.len(), 2);
    // Without a name the dialog opens (menu-style call).
    s.ui_requests.clear();
    s.execute("pivot.calculatedField", json!({})).unwrap();
    assert!(matches!(s.ui_requests.last(), Some(crate::UiRequest::Dialog(n, _)) if n == "pivotCalculatedField"));
}

#[test]
fn getpivotdata_reads_the_report() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    assert_eq!(pt(&s).last_range.unwrap().a1(), "A3:E8");
    let gp = |s: &mut Session, cell: &str, f: &str| {
        s.execute("cell.set", json!({"cell": cell, "input": f})).unwrap();
        val(s, cell)
    };
    // Item cell, row subtotal by any cell of the report, grand total; names and items ignore case.
    assert_eq!(gp(&mut s, "G1", r#"=GETPIVOTDATA("Sales",$A$3,"Region","East","Product","Apples")"#), Value::Number(160.0));
    assert_eq!(gp(&mut s, "G2", r#"=GETPIVOTDATA("sales",C6,"region","east")"#), Value::Number(415.0));
    assert_eq!(gp(&mut s, "G3", r#"=GETPIVOTDATA("Sum of Sales",A3)"#), Value::Number(TOTAL));
    assert_eq!(gp(&mut s, "G4", r#"=GETPIVOTDATA("Sales",A3,"Product","Pears")"#), Value::Number(270.0));
    // Not in the report: unknown item, value field, field, unpaired field, not a pivot cell.
    for (cell, f) in [
        ("H1", r#"=GETPIVOTDATA("Sales",A3,"Region","South")"#),
        ("H2", r#"=GETPIVOTDATA("Units",A3)"#),
        ("H3", r#"=GETPIVOTDATA("Sales",A3,"Date","East")"#),
        ("H4", r#"=GETPIVOTDATA("Sales",A3,"Region")"#),
        ("H5", r#"=GETPIVOTDATA("Sales",Z99)"#),
        ("H6", r#"=GETPIVOTDATA("Sales",A3,"Region","East","Region","East")"#),
    ] {
        assert_eq!(gp(&mut s, cell, f), Value::Error(CellError::Ref), "{f}");
    }
    assert_eq!(gp(&mut s, "H7", r#"=GETPIVOTDATA("Sales",A3,"Region",NA())"#), Value::Error(CellError::NA));
    // A refresh after a source edit updates the result.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "1100"})).unwrap();
    s.execute("data.refreshAll", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(val(&s, "G1"), Value::Number(1160.0));
    // Opening a saved workbook starts without an index (files don't carry it); the first
    // GETPIVOTDATA builds it.
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    s.add_document(crate::DocState::new(back, None, "Reopened".into(), crate::Trust::FromFile));
    let d = s.doc().unwrap();
    let sh = d.wb.sheet(d.wb.sheet_index("Sheet2").unwrap()).unwrap();
    assert!(sh.pivots.first().unwrap().data_index.cells().is_some());
    assert_eq!(sh.value(CellRef::parse("G1").unwrap()), Value::Number(1160.0));
    assert_eq!(sh.value(CellRef::parse("G3").unwrap()), Value::Number(TOTAL + 1000.0));
}

#[test]
fn getpivotdata_reads_the_displayed_report() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    // The source changes after the last refresh, then the workbook is saved and reopened:
    // the report still shows the old numbers, and the formula agrees with the cell.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "1100"})).unwrap();
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    s.add_document(crate::DocState::new(back, None, "Reopened".into(), crate::Trust::FromFile));
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    let r = pt(&s).last_range.unwrap();
    let at = r.start.a1();
    s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","East")"#)})).unwrap();
    let d = s.doc().unwrap();
    let sh = d.wb.sheet(d.wb.sheet_index("Sheet2").unwrap()).unwrap();
    let east = (r.start.row..=r.end.row).find(|row| sh.value(CellRef::new(*row, r.start.col)) == Value::Text("East".into())).unwrap();
    let shown = sh.value(CellRef::new(east, r.start.col + 1));
    assert_eq!(shown, Value::Number(415.0));
    assert_eq!(val(&s, "K1"), shown);
}

/// `=GETPIVOTDATA("Sales", <report>, "Region", <region>)` evaluated in K1 of the active sheet.
fn region_sales(s: &mut Session, region: &str) -> Value {
    let at = pt(s).last_range.unwrap().start.a1();
    s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","{region}")"#)})).unwrap();
    val(s, "K1")
}

fn reopen(s: &mut Session) {
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    s.add_document(crate::DocState::new(back, None, "Reopened".into(), crate::Trust::FromFile));
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
}

#[test]
fn getpivotdata_retries_after_a_lazy_build_fails() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    // A pivot read from a file carries no index, so the first lookup builds one.
    reopen(&mut s);
    assert!(pt(&s).data_index.cells().is_none());
    // The source changes, so the stored report is stale and the build finds nothing to trust.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "Alpha"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "West"), Value::Error(CellError::Ref));
    // A second reader, with a LET variable beside the call.
    let at = pt(&s).last_range.unwrap().start.a1();
    s.execute("cell.set", json!({"cell": "K2", "input": format!(r#"=LET(base,0,GETPIVOTDATA("Sales",{at},"Region","West")+base)"#)})).unwrap();
    assert_eq!(val(&s, "K2"), Value::Error(CellError::Ref));
    // A third, with a defined name beside the call.
    s.execute("formulas.defineName", json!({"name": "zero_offset", "refersTo": "=0"})).unwrap();
    s.execute("cell.set", json!({"cell": "K3", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","West")+zero_offset"#)})).unwrap();
    assert_eq!(val(&s, "K3"), Value::Error(CellError::Ref));
    assert!(pt(&s).data_index.cells().is_none(), "the failed build caches nothing");
    // The lookup is shared, so caching a failure as an empty index would leave every state that
    // shares it #REF! for good. Restoring the source lets the lookup build the index, and the
    // readers already there try again without being entered again: the source has no edge to them.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "East"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!([val(&s, "K1"), val(&s, "K2"), val(&s, "K3")], [Value::Number(285.0), Value::Number(285.0), Value::Number(285.0)]);
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    assert!(pt(&s).data_index.cells().is_some(), "the lookup rebuilt after the failure");
}

#[test]
fn getpivotdata_saves_no_index_when_the_lazy_build_fails() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    // A pivot read from a file carries no index; a source change makes the stored report stale,
    // so the lazy build fails and the lookup is #REF!.
    reopen(&mut s);
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "Alpha"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "West"), Value::Error(CellError::Ref));
    // Saving the pivot must save no index at all, not an empty one: restoring an empty index
    // would count as an index and lock the reopened pivot against the lazy rebuild.
    let json = serde_json::to_string(&pt(&s)).unwrap();
    let back: gridcraft_model::PivotTable = serde_json::from_str(&json).unwrap();
    assert!(json.contains(r#""data_index":null"#), "a failed build saves no index, not an empty one: {json}");
    assert!(back.data_index.cells().is_none());
    // Reopened with the source restored, the lookup builds the index.
    reopen(&mut s);
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "East"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
}

#[test]
fn getpivotdata_keeps_the_refreshed_report_when_an_item_is_inserted() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    // A new first item in the source shifts every item of a fresh report down one row.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "Alpha"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    // Before the refresh the report still shows the old items, and the lookup reads that report.
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    assert_eq!(region_sales(&mut s, "Alpha"), Value::Error(CellError::Ref));
    // Saved and reopened unrefreshed: the stored report no longer matches the source, so there
    // is no index to trust (never the shifted cell of a different item).
    reopen(&mut s);
    assert_eq!(region_sales(&mut s, "West"), Value::Error(CellError::Ref));
    assert_eq!(region_sales(&mut s, "Alpha"), Value::Error(CellError::Ref));
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("data.refreshAll", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "Alpha"), Value::Number(100.0));
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    assert_eq!(region_sales(&mut s, "East"), Value::Number(315.0));
}

#[test]
fn getpivotdata_keeps_the_refreshed_report_when_an_item_is_removed() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    assert_eq!(region_sales(&mut s, "North"), Value::Number(135.0));
    // Every North row becomes East: North leaves the report and West moves up.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    for a in ["A5", "A8", "A11"] {
        s.execute("cell.set", json!({"cell": a, "input": "East"})).unwrap();
    }
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "North"), Value::Number(135.0));
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    reopen(&mut s);
    assert_eq!(region_sales(&mut s, "North"), Value::Error(CellError::Ref));
    assert_eq!(region_sales(&mut s, "West"), Value::Error(CellError::Ref));
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("data.refreshAll", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(region_sales(&mut s, "North"), Value::Error(CellError::Ref));
    assert_eq!(region_sales(&mut s, "West"), Value::Number(285.0));
    assert_eq!(region_sales(&mut s, "East"), Value::Number(550.0));
}

#[test]
fn getpivotdata_index_is_saved_with_an_unrefreshed_pivot() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "Alpha"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    // The pivot as saved by the native format: the index of the stored report comes back with
    // it even though the source has since changed.
    let back: gridcraft_model::PivotTable = serde_json::from_str(&serde_json::to_string(&pt(&s)).unwrap()).unwrap();
    let cells = back.data_index.cells().expect("index saved");
    assert_eq!(cells, pt(&s).data_index.cells().unwrap());
    let west = back.data_index.find("Sales", &[("Region", "West", false)]).unwrap();
    assert_eq!((west.row, west.col), (3, 1));
}

#[test]
fn getpivotdata_calculated_field() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.calculatedField", json!({"name": "Double", "formula": "=Sales*2"})).unwrap();
    let at = pt(&s).last_range.unwrap().start.a1();
    s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Double",{at},"Region","East")"#)})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(830.0));
}

#[test]
fn getpivotdata_report_filter() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Product"], "values": ["Sales"], "filters": ["Region"]})).unwrap();
    let at = pt(&s).last_range.unwrap().start.a1();
    let f = |region: &str| format!(r#"=GETPIVOTDATA("Sales",{at},"Region","{region}","Product","Apples")"#);
    // With every item shown, naming the filter field is #REF!.
    s.execute("cell.set", json!({"cell": "H1", "input": f("East")})).unwrap();
    assert_eq!(val(&s, "H1"), Value::Error(CellError::Ref));
    // Filtered to East: East matches, West doesn't.
    s.execute("pivot.filter", json!({"field": "Region", "selected": ["East"]})).unwrap();
    assert_eq!(val(&s, "H1"), Value::Number(160.0));
    s.execute("cell.set", json!({"cell": "H2", "input": f("West")})).unwrap();
    assert_eq!(val(&s, "H2"), Value::Error(CellError::Ref));
}

/// A workbook whose Sheet1 holds `rows` under a two-column header, with a PivotTable of the first
/// column (rows) and the second (sum) on a new sheet; the report sheet is active.
fn two_column_pivot(header: [&str; 2], rows: Json, key_format: Option<&str>) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let n = rows.as_array().map_or(0, Vec::len);
    let mut all = vec![json!(header)];
    all.extend(rows.as_array().cloned().unwrap_or_default());
    s.execute("range.setValues", json!({"range": "A1", "values": all})).unwrap();
    if let Some(code) = key_format {
        s.execute("home.numberFormat", json!({"range": format!("A2:A{}", n + 1), "code": code})).unwrap();
    }
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": [header[0]], "values": [header[1]]})).unwrap();
    s
}

/// The value the report shows for the row item `label` (one value field: the report's last column).
fn shown(s: &Session, label: &str) -> Value {
    let r = pt(s).last_range.unwrap();
    let row = find_row(s, label).unwrap_or_else(|| panic!("{label} is not in the report"));
    val(s, &CellRef::new(row, r.end.col).a1())
}

/// Inserting or deleting rows or columns inside a report keeps GETPIVOTDATA on the requested
/// item's cell (the stored offsets move with the cells), and undo restores the old positions.
#[test]
fn getpivotdata_follows_rows_and_columns_edited_inside_the_report() {
    let mut s = two_column_pivot(["Region", "Sales"], json!([["East", 10], ["North", 30], ["West", 20]]), None);
    assert_eq!(pt(&s).last_range.unwrap().start.a1(), "A3");
    s.execute("cell.set", json!({"cell": "K1", "input": r#"=GETPIVOTDATA("Sales",A3,"Region","West")"#})).unwrap();
    s.execute("cell.set", json!({"cell": "K2", "input": r#"=GETPIVOTDATA("Sales",A3,"Region","North")"#})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(20.0));
    // Row 4 splits the header from the items; column B splits the labels from the values (and
    // moves the formulas from K to L).
    for (cmd, lines, west, north) in
        [("home.insertRows", json!({"rows": "4:4"}), "K1", "K2"), ("home.insertColumns", json!({"cols": "B:B"}), "L1", "L2")]
    {
        s.execute(cmd, lines).unwrap();
        assert_eq!(shown(&s, "West"), Value::Number(20.0), "{cmd}");
        assert_eq!(val(&s, west), shown(&s, "West"), "{cmd}");
        assert_eq!(val(&s, north), shown(&s, "North"), "{cmd}");
    }
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pt(&s).last_range.unwrap().start.a1(), "A3");
    s.execute("cell.set", json!({"cell": "K3", "input": r#"=GETPIVOTDATA("Sales",A3,"Region","West")"#})).unwrap();
    assert_eq!(val(&s, "K3"), Value::Number(20.0), "undo restores the report and its offsets");
    // Deleting North's row moves West up; North itself is gone from the report.
    let north = find_row(&s, "North").unwrap() + 1;
    s.execute("home.deleteRows", json!({"rows": format!("{north}:{north}")})).unwrap();
    s.execute("cell.set", json!({"cell": "K1", "input": r#"=GETPIVOTDATA("Sales",A3,"Region","West")"#})).unwrap();
    s.execute("cell.set", json!({"cell": "K2", "input": r#"=GETPIVOTDATA("Sales",A3,"Region","North")"#})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(20.0));
    assert_eq!(val(&s, "K1"), shown(&s, "West"));
    assert_eq!(val(&s, "K2"), Value::Error(CellError::Ref), "a deleted value cell is not read from its old place");
    // Lines inserted at the report's first line move the whole report, and lines right after it
    // leave it alone; either way the offsets stay what they were.
    for rows in ["3:3", "9:9"] {
        s.execute("home.insertRows", json!({"rows": rows})).unwrap();
        let at = pt(&s).last_range.unwrap().start.a1();
        s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","West")"#)})).unwrap();
        assert_eq!(val(&s, "K1"), Value::Number(20.0), "insert {rows}");
        assert_eq!(val(&s, "K1"), shown(&s, "West"), "insert {rows}");
    }
}

/// Numeric items whose formatted labels collide are told apart by value: an exact numeric item
/// wins over another item that only displays the same label.
#[test]
fn getpivotdata_matches_numeric_items_by_value_before_label() {
    let mut s = two_column_pivot(["Key", "Sales"], json!([[0.6, 10], [1, 20]]), Some("0"));
    let p = pt(&s);
    let labels: Vec<&str> = p.data_index.cells().unwrap().iter().flat_map(|c| c.items.iter().map(|i| i.label.as_str())).collect();
    assert_eq!(labels, ["1", "1"], "both items display as 1");
    s.execute("cell.set", json!({"cell": "K1", "input": r#"=GETPIVOTDATA("Sales",A3,"Key",1)"#})).unwrap();
    s.execute("cell.set", json!({"cell": "K2", "input": r#"=GETPIVOTDATA("Sales",A3,"Key",0.6)"#})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(20.0));
    assert_eq!(val(&s, "K2"), Value::Number(10.0));
    // Dates: two times on one day show the same date label; each serial finds its own item.
    let mut s = two_column_pivot(["Day", "Sales"], json!([[45000, 10], [45000.25, 20]]), Some("m/d/yyyy"));
    s.execute("cell.set", json!({"cell": "K1", "input": r#"=GETPIVOTDATA("Sales",A3,"Day",45000.25)"#})).unwrap();
    s.execute("cell.set", json!({"cell": "K2", "input": r#"=GETPIVOTDATA("Sales",A3,"Day",45000)"#})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(20.0));
    assert_eq!(val(&s, "K2"), Value::Number(10.0));
}

/// The static precedents of `formula` entered on sheet `sheet` of the session's workbook, and
/// whether it is dynamic.
fn walked(s: &Session, sheet: usize, formula: &str) -> (Vec<gridcraft_calc::Area>, bool) {
    let e = gridcraft_formula::parse(formula).unwrap();
    gridcraft_calc::eval::precedents(&s.doc().unwrap().wb, sheet, &e)
}

#[test]
fn getpivotdata_on_a_reference_into_a_report_depends_on_the_whole_report() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    let report_sheet = s.doc().unwrap().wb.sheet_index("Sheet2").unwrap();
    let area = |address: &str| gridcraft_calc::Area { sheet: report_sheet, range: gridcraft_core::RangeRef::parse(address).unwrap() };
    // From the report's sheet, and from another sheet naming it: the report, then the reference.
    for (sheet, formula, reference) in
        [(report_sheet, r#"=GETPIVOTDATA("Sales",$A$3,"Region","East")"#, "A3"), (0, r#"=GETPIVOTDATA("Sales",Sheet2!C6,"Region","East")"#, "C6")]
    {
        assert_eq!(walked(&s, sheet, formula), (vec![area("A3:E8"), area(reference)], false), "{formula}");
    }
    // The graph holds the report as the formula's precedent.
    s.execute("cell.set", json!({"cell": "G1", "input": r#"=GETPIVOTDATA("Sales",$A$3,"Region","East")"#})).unwrap();
    let d = s.doc().unwrap();
    assert!(d.calc.graph.precedents_of((report_sheet, CellRef::parse("G1").unwrap())).contains(&area("A3:E8")));
    assert_eq!(val(&s, "G1"), Value::Number(415.0));
}

#[test]
fn getpivotdata_without_a_plain_reference_into_a_report_is_dynamic() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "report_corner", "refersTo": "=Sheet2!$A$3"})).unwrap();
    let report_sheet = s.doc().unwrap().wb.sheet_index("Sheet2").unwrap();
    for formula in [
        // No report there, on the formula's sheet or on the sheet named.
        r#"=GETPIVOTDATA("Sales",Z99)"#,
        r#"=GETPIVOTDATA("Sales",Sheet1!$A$3)"#,
        // A defined name, and a LET variable, holding a reference into the report.
        r#"=GETPIVOTDATA("Sales",report_corner)"#,
        r#"=LET(corner,$A$3,GETPIVOTDATA("Sales",corner))"#,
    ] {
        assert!(walked(&s, report_sheet, formula).1, "{formula}");
    }
}

#[test]
fn getpivotdata_in_a_names_definition_makes_its_readers_dynamic() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "east_sales", "refersTo": r#"=GETPIVOTDATA("Sales",Sheet2!$A$3,"Region","East")"#})).unwrap();
    let report_sheet = s.doc().unwrap().wb.sheet_index("Sheet2").unwrap();
    assert!(walked(&s, report_sheet, "=east_sales").1);
    s.execute("cell.set", json!({"cell": "K1", "input": "=east_sales"})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(415.0));
    // A refresh after a source edit updates the reader.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "1100"})).unwrap();
    s.execute("data.refreshAll", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(1415.0));
}

#[test]
fn replace_protection() {
    let mut s = sales();
    s.execute("cell.set", json!({"cell": "H5", "input": "keep me"})).unwrap();
    let e = s.execute("insert.pivotTable", json!({"destination": "Sheet1!H3", "rows": ["Region"], "values": ["Sales"]})).unwrap_err().to_string();
    assert!(e.contains("There's already data in Sheet1!H5"), "{e}");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots.len(), 0);
    // Growing into data is refused as well.
    s.execute("insert.pivotTable", json!({"destination": "Sheet1!H3"})).unwrap();
    assert!(s.execute("pivot.addField", json!({"field": "Region", "area": "rows"})).is_err());
    s.execute("pivot.addField", json!({"field": "Region", "area": "rows", "replace": true})).unwrap();
    assert_eq!(text(&s, "H5"), "North");
    // A second pivot can't overlap the first.
    let e = s.execute("insert.pivotTable", json!({"source": "Sheet1!A1:E13", "destination": "Sheet1!H6", "replace": true})).unwrap_err().to_string();
    assert!(e.contains("overlap"), "{e}");
    // Nor its own source data.
    let e = s.execute("insert.pivotTable", json!({"source": "Sheet1!A1:E13", "destination": "Sheet1!B2", "replace": true})).unwrap_err().to_string();
    assert!(e.contains("source data"), "{e}");
    // Delete clears the report.
    s.execute("pivot.delete", json!({})).unwrap();
    assert_eq!(val(&s, "H5"), Value::Empty);
    assert!(s.doc().unwrap().wb.active().unwrap().pivots.is_empty());
}

#[test]
fn fields_move_remove_sort() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    let f = s.execute("pivot.fields", json!({})).unwrap();
    assert_eq!(f["fields"][0]["name"], "Region");
    assert_eq!(f["fields"][0]["samples"], json!(["East", "North", "West"]));
    assert_eq!(f["fields"][0]["areas"], json!(["rows"]));
    assert_eq!(f["fields"][4]["numeric"], true);
    assert_eq!(f["fields"][2]["date"], true);
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc"})).unwrap();
    assert_eq!(text(&s, "A4"), "West");
    s.execute("pivot.moveField", json!({"field": "Region", "from": "rows", "to": "columns"})).unwrap();
    assert_eq!(text(&s, "B4"), "West");
    s.execute("pivot.removeField", json!({"field": "Sum of Sales", "area": "values"})).unwrap();
    s.execute("pivot.addField", json!({"field": "Region", "area": "values"})).unwrap();
    assert_eq!(pt(&s).values[0].name, "Count of Region");
    s.execute("pivot.removeField", json!({"field": "Region"})).unwrap();
    assert!(pt(&s).columns.is_empty() && pt(&s).values.is_empty());
    assert!(text(&s, "A3").contains("choose fields"));
    assert!(s.execute("pivot.addField", json!({"field": "Nope", "area": "rows"})).is_err());
    assert!(s.execute("pivot.addField", json!({"field": "Region", "area": "sideways"})).is_err());
}

#[test]
fn recommended_and_summarize() {
    let mut s = sales();
    let r = s.execute("insert.recommendedPivotTables", json!({})).unwrap();
    let list = r["suggestions"].as_array().unwrap();
    assert!((3..=5).contains(&list.len()), "{list:?}");
    assert_eq!(list[0]["title"], "Sum of Units by Region");
    let r = s.execute("insert.recommendedPivotTables", json!({"apply": 2})).unwrap();
    assert!(r["suggestion"]["title"].as_str().unwrap().contains("quarters"));
    assert_eq!(text(&s, "A4"), "Qtr1");
    // From a table.
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("insert.table", json!({"range": "A1:E13"})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    let r = s.execute("table.summarizePivot", json!({"rows": ["Product"], "values": ["Units"]})).unwrap();
    assert_eq!(pt(&s).source, "Table1");
    assert_eq!(r["name"], "PivotTable2");
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(72.0));
}

#[test]
fn repeated_headers_get_numbered_names() {
    let mut s = Session::new();
    s.new_workbook();
    let mut header = vec![json!("a"), json!("A"), json!("a"), json!("a2")];
    // Thousands of equal headers (a row of check boxes, say) used to take cubic time; this would
    // hang rather than fail a wall-clock check, which is flaky on a loaded machine.
    header.extend((0..3000).map(|_| json!("x")));
    let data: Vec<_> = (0..header.len()).map(|i| json!(i)).collect();
    let end = CellRef::new(1, header.len() as u32 - 1).a1();
    s.execute("range.setValues", json!({"range": "A1", "values": [header, data]})).unwrap();
    let src = crate::pivot::read_source(&s.doc().unwrap().wb, &format!("Sheet1!A1:{end}"), 0).unwrap();
    assert_eq!(&src.headers[..4], ["a", "A2", "a3", "a22"]);
    assert_eq!(src.headers[4], "x");
    assert_eq!(src.headers.last().map(String::as_str), Some("x3000"));
    // Table column names follow the same rule.
    s.execute("insert.table", json!({"range": format!("A1:{end}"), "header": true})).unwrap();
    let text = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["text"].clone();
    assert_eq!(text(&mut s, "B1"), "A2");
    let last = CellRef::new(0, 3003).a1();
    assert_eq!(text(&mut s, &last), "x3000");
}

#[test]
fn hostile_params_never_panic() {
    let mut s = sales();
    let cmds = [
        "insert.pivotTable",
        "insert.recommendedPivotTables",
        "table.summarizePivot",
        "pivot.fields",
        "pivot.fieldList",
        "pivot.list",
        "pivot.addField",
        "pivot.removeField",
        "pivot.moveField",
        "pivot.valueSettings",
        "pivot.filter",
        "pivot.sort",
        "pivot.group",
        "pivot.collapse",
        "pivot.layout",
        "pivot.grandTotals",
        "pivot.subtotals",
        "pivot.reportLayout",
        "pivot.style",
        "pivot.refresh",
        "data.refreshAll",
        "pivot.changeSource",
        "pivot.delete",
        "pivot.showDetails",
        "pivot.options",
    ];
    let hostile = [
        json!({}),
        json!([1, 2]),
        json!({"pivot": 99999, "field": 5, "area": null}),
        json!({"source": "ZZZ999999999", "destination": "Nope!A1"}),
        json!({"source": "A:XFD", "destination": "Sheet1!XFD1048576"}),
        json!({"source": "''!A1", "destination": "!"}),
        json!({"field": "Sales", "area": "values", "func": "bogus", "position": 4294967295u64}),
        json!({"field": "Region", "selected": [null, 1, {"x": 1}], "index": 18446744073709551615u64, "showAs": "rank"}),
        json!({"apply": 99, "layout": "weird", "subtotals": 7, "style": "x".repeat(500)}),
        json!({"field": "Date", "by": "decades", "items": "nope", "order": "sideways"}),
    ];
    for c in cmds {
        for h in &hostile {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let spec = crate::find_command(c).unwrap();
                let _ = (spec.run)(&mut s, h);
            }));
            assert!(r.is_ok(), "{c} panicked on {h}");
        }
    }
    // And on a real pivot.
    s.execute("insert.pivotTable", json!({"source": "Sheet1!A1:E13", "rows": ["Region"], "values": ["Sales"]})).unwrap();
    for c in cmds {
        for h in &hostile {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let spec = crate::find_command(c).unwrap();
                let _ = (spec.run)(&mut s, h);
            }));
            assert!(r.is_ok(), "{c} panicked on {h}");
        }
    }
}

#[test]
fn empty_header_is_refused() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", ""], ["East", 1]]})).unwrap();
    let e = s.execute("insert.pivotTable", json!({"source": "A1:B2"})).unwrap_err().to_string();
    assert!(e.contains("field name is not valid"), "{e}");
    assert!(s.execute("insert.pivotTable", json!({"source": "NoSuchTable"})).is_err());
}

#[test]
fn too_many_value_columns_are_refused() {
    let mut s = Session::new();
    s.new_workbook();
    let mut records: Vec<Json> = vec![json!(["Cat", "Sub", "V"])];
    for r in 0..64 {
        for c in 0..64 {
            records.push(json!([format!("c{r}"), format!("s{c}"), 1.0]));
        }
    }
    s.execute("range.setValues", json!({"range": "A1", "values": records})).unwrap();
    let req = |n: usize| {
        let values: Vec<Json> = (0..n).map(|_| json!({"field": "V"})).collect();
        json!({"source": "A1:C4097", "rows": ["Cat"], "columns": ["Sub"], "values": values})
    };
    let e = s.execute("insert.pivotTable", req(256)).unwrap_err().to_string();
    assert!(e.contains("will not fit"), "{e}");
    assert!(s.execute("insert.pivotTable", req(128)).is_ok());
}

#[test]
fn collapsed_column_items_count_as_one_column_group() {
    let mut s = Session::new();
    s.new_workbook();
    let mut records: Vec<Json> = vec![json!(["Grp", "Sub", "V"])];
    records.extend((0..64).map(|c| json!(["g", format!("s{c}"), 1.0])));
    s.execute("range.setValues", json!({"range": "A1", "values": records})).unwrap();
    let values: Vec<Json> = (0..256).map(|_| json!({"field": "V"})).collect();
    s.execute("insert.pivotTable", json!({"source": "A1:C65", "columns": ["Grp"], "values": values})).unwrap();
    s.execute("pivot.collapse", json!({"field": "Grp"})).unwrap();
    // 64 Sub items under the collapsed "g" show as one column group: (1 + grand total) x 256 columns fit.
    s.execute("pivot.addField", json!({"field": "Sub", "area": "columns"})).unwrap();
}

#[test]
fn design_subtotals_replace_field_settings() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    // A file's field can override the table default (`defaultSubtotal`).
    edit_pt(&mut s, |p| {
        p.subtotals = false;
        p.rows[0].subtotal = Some(true);
    });
    assert!(find_row(&s, "East Total").is_some());
    // Design › Subtotals › Do Not Show Subtotals applies to every field.
    s.execute("pivot.subtotals", json!({"mode": "none"})).unwrap();
    assert!(pt(&s).rows.iter().all(|f| f.subtotal.is_none()));
    assert_eq!(find_row(&s, "East Total"), None);
    edit_pt(&mut s, |p| p.rows[0].subtotal = Some(false));
    s.execute("pivot.subtotals", json!({"mode": "bottom"})).unwrap();
    assert!(find_row(&s, "East Total").is_some());
}

#[test]
fn numeric_empty_cell_caption_is_a_number() {
    let mut s = sales();
    s.execute("range.setValues", json!({"range": "A14", "values": [["South", "Kiwis", "1/1/2026", 1, 10]]})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    // South has no Apples: the cell shows the caption, a number as Excel stores it.
    edit_pt(&mut s, |p| p.empty_caption = Some("0".into()));
    let south = find_row(&s, "South").unwrap();
    let apples = CellRef::new(south, 1);
    assert_eq!(text(&s, &CellRef::new(south - 3, 1).a1()), "Apples");
    assert_eq!(val(&s, &apples.a1()), Value::Number(0.0));
    edit_pt(&mut s, |p| p.empty_caption = Some("n/a".into()));
    assert_eq!(val(&s, &apples.a1()), Value::text("n/a"));
}

/// Saves the active workbook, applies `patch` to the first PivotTable part and reopens it.
fn reopen_patched(s: &Session, patch: impl Fn(&str) -> String) -> (gridcraft_model::Workbook, Vec<String>) {
    reopen_patched_part(s, "xl/pivotTables/pivotTable1.xml", patch)
}
/// Saves the active workbook, applies `patch` to `part` and reopens it.
fn reopen_patched_part(s: &Session, part: &str, patch: impl Fn(&str) -> String) -> (gridcraft_model::Workbook, Vec<String>) {
    use std::io::{Read, Write};
    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "t.xlsx").unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        if name == part {
            b = patch(&String::from_utf8(b).unwrap()).into_bytes();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&b).unwrap();
    }
    let bytes = out.finish().unwrap().into_inner();
    crate::io::open_bytes("t.xlsx", &bytes).unwrap()
}

#[test]
fn sort_by_value_in_a_column_keeps_its_scope() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc", "by": "Sum of Sales"})).unwrap();
    // Excel's "sort by the values in the Apples column": the scope also names Product's
    // item 0 (Apples). Apples: East 160, West 170, North 90; totals East 415, West 285.
    let one = "<references count=\"1\"><reference field=\"4294967294\" count=\"1\" selected=\"0\"><x v=\"0\"/></reference>";
    let values_ref = "<reference field=\"4294967294\" count=\"1\" selected=\"0\"><x v=\"0\"/></reference>";
    let two = format!("<references count=\"2\">{values_ref}<reference field=\"1\" count=\"1\" selected=\"0\"><x v=\"0\"/></reference>");
    let (wb, _) = reopen_patched(&s, |x| {
        assert!(x.contains(one), "{x}");
        x.replace(one, &two)
    });
    let si = wb.active_sheet();
    let p = wb.sheet(si).unwrap().pivots.last().unwrap();
    let apples = gridcraft_model::PivotScopeItem { source_col: "Product".into(), item: "Apples".into(), ..Default::default() };
    assert_eq!(p.rows[0].sort_scope, vec![apples]);
    let out = crate::pivot::compute(&wb, p, si).unwrap();
    let labels: Vec<String> = out.grid.iter().filter_map(|r| r.first()).map(|c| c.value.display()).collect();
    let order: Vec<&str> = labels.iter().map(String::as_str).filter(|l| ["East", "West", "North"].contains(l)).collect();
    assert_eq!(order, ["West", "East", "North"]);
    // Saving writes the scope back.
    let again = crate::io::save_bytes(&wb, "t.xlsx").unwrap();
    let (back, _) = crate::io::open_bytes("t.xlsx", &again).unwrap();
    assert_eq!(back.sheet(si).unwrap().pivots.last().unwrap().rows[0].sort_scope, p.rows[0].sort_scope);
    // A scope GridCraft can't represent (two Product items) loads as a sort by label, with
    // a warning, instead of as a sort by the grand total.
    let bad = format!("<references count=\"2\">{values_ref}<reference field=\"1\" count=\"2\" selected=\"0\"><x v=\"0\"/><x v=\"1\"/></reference>");
    let (wb2, warnings) = reopen_patched(&s, |x| x.replace(one, &bad));
    let p2 = wb2.sheet(wb2.active_sheet()).unwrap().pivots.last().unwrap();
    assert_eq!(p2.rows[0].sort_by, None);
    assert!(p2.rows[0].sort_scope.is_empty());
    assert!(warnings.iter().any(|w| w.contains("scope")), "{warnings:?}");
}

/// Saves and reopens a workbook.
fn reopen_wb(wb: &gridcraft_model::Workbook) -> gridcraft_model::Workbook {
    let bytes = crate::io::save_bytes(wb, "t.xlsx").unwrap();
    crate::io::open_bytes("t.xlsx", &bytes).unwrap().0
}
/// The labels in the report's first column, as computed from `wb`, keeping only `keep`.
fn first_col(wb: &gridcraft_model::Workbook, keep: &[&str]) -> Vec<String> {
    let si = wb.active_sheet();
    let p = wb.sheet(si).unwrap().pivots.last().unwrap();
    let out = crate::pivot::compute(wb, p, si).unwrap();
    out.grid.iter().filter_map(|r| r.first()).map(|c| c.value.display()).filter(|l| keep.contains(&l.as_str())).collect()
}
const VALUES_REF: &str = "<reference field=\"4294967294\" count=\"1\" selected=\"0\"><x v=\"0\"/></reference>";
/// The Values-only sort scope the writer emits, as a `<references>` opening.
fn values_only() -> String {
    format!("<references count=\"1\">{VALUES_REF}")
}

#[test]
fn sort_scope_tells_date_levels_of_one_column_apart() {
    use gridcraft_model::{PivotDateGroup, PivotField};
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Date"], "values": ["Sales"]})).unwrap();
    edit_pt(&mut s, |p| {
        let date = p.columns[0].clone();
        p.columns =
            vec![PivotField { date_group: PivotDateGroup::Years, ..date.clone() }, PivotField { date_group: PivotDateGroup::Quarters, ..date }];
    });
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc", "by": "Sum of Sales"})).unwrap();
    // Sort by the values in the 2026 › Qtr2 column: Years is cache field 5 (item 1 = 2026,
    // after "<1/15/2026"), Quarters the Date field 2 (item 2 = Qtr2). Qtr2 holds West 70,
    // East 60, North 30; the totals are East 415, West 285, North 135.
    let refs = format!(
        "<references count=\"3\">{VALUES_REF}<reference field=\"5\" count=\"1\" selected=\"0\"><x v=\"1\"/></reference><reference field=\"2\" count=\"1\" selected=\"0\"><x v=\"2\"/></reference>"
    );
    let (wb, _) = reopen_patched(&s, |x| {
        assert!(x.contains(&values_only()), "{x}");
        x.replace(&values_only(), &refs)
    });
    let regions = ["East", "West", "North"];
    assert_eq!(first_col(&wb, &regions), ["West", "East", "North"]);
    // Saving writes both references back.
    let back = reopen_wb(&wb);
    let scope = |wb: &gridcraft_model::Workbook| wb.sheet(wb.active_sheet()).unwrap().pivots.last().unwrap().rows[0].sort_scope.clone();
    assert_eq!(scope(&back).len(), 2);
    assert_eq!(scope(&back), scope(&wb));
    assert_eq!(first_col(&back, &regions), ["West", "East", "North"]);
}

#[test]
fn custom_subtotal_functions_keep_the_subtotal_rows() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Units"]})).unwrap();
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    // Field Settings › Subtotals › Custom (Sum and Count) on Product, as Excel stores it.
    let (wb, warnings) = reopen_patched(&s, |x| {
        let start = x.match_indices("<pivotField ").nth(1).unwrap().0;
        let end = start + x[start..].find("</pivotField>").unwrap();
        let field = x[start..end]
            .replacen("<pivotField ", "<pivotField defaultSubtotal=\"0\" sumSubtotal=\"1\" countSubtotal=\"1\" ", 1)
            .replace("<item t=\"default\"/>", "<item t=\"sum\"/><item t=\"count\"/>");
        assert!(field.contains("t=\"sum\""), "{field}");
        format!("{}{field}{}", &x[..start], &x[end..])
    });
    let p = wb.sheet(wb.active_sheet()).unwrap().pivots.last().unwrap();
    assert_ne!(p.rows[1].subtotal, Some(false));
    // Shown with the automatic subtotal, with a warning.
    let plain = reopen_wb(&s.doc().unwrap().wb);
    let all = |wb: &gridcraft_model::Workbook| {
        let si = wb.active_sheet();
        let out = crate::pivot::compute(wb, wb.sheet(si).unwrap().pivots.last().unwrap(), si).unwrap();
        out.grid.iter().map(|r| r.iter().map(|c| c.value.display()).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    assert_eq!(all(&wb), all(&plain));
    assert!(warnings.iter().any(|w| w.contains("subtotal")), "{warnings:?}");
}

#[test]
fn custom_subtotals_on_the_first_field_keep_the_table_default() {
    use std::io::Read;
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region", "Product"], "values": ["Units"]})).unwrap();
    s.execute("pivot.layout", json!({"layout": "tabular"})).unwrap();
    // Custom Sum subtotal on Region (cache field 0, the first axis field), no xpdl extension.
    let (wb, _) = reopen_patched(&s, |x| {
        assert!(!x.contains("pivotTableDefinition16"), "{x}");
        let start = x.find("<pivotField ").unwrap();
        let end = start + x[start..].find("</pivotField>").unwrap();
        let field = x[start..end]
            .replacen("<pivotField ", "<pivotField defaultSubtotal=\"0\" sumSubtotal=\"1\" ", 1)
            .replace("<item t=\"default\"/>", "<item t=\"sum\"/>");
        assert!(field.contains("t=\"sum\""), "{field}");
        format!("{}{field}{}", &x[..start], &x[end..])
    });
    let p = wb.sheet(wb.active_sheet()).unwrap().pivots.last().unwrap();
    assert!(p.subtotals);
    assert_eq!([p.rows[0].subtotal, p.rows[1].subtotal], [None, None]);
    // Saving doesn't add a table default of "off" the file never had.
    let bytes = crate::io::save_bytes(&wb, "t.xlsx").unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    z.by_name("xl/pivotTables/pivotTable1.xml").unwrap().read_to_string(&mut xml).unwrap();
    assert!(!xml.contains("EnabledSubtotalsDefault=\"0\""), "{xml}");
}

#[test]
fn sort_scope_on_a_vanished_item_sorts_as_after_saving() {
    let mut s = sales();
    s.execute("range.setValues", json!({"range": "A14", "values": [["South", "Kiwis", "1/1/2026", 1, 10]]})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.sort", json!({"field": "Region", "order": "desc", "by": "Sum of Sales"})).unwrap();
    // Sorted by the values in the Kiwis column (Product item 3)…
    let refs = format!("<references count=\"2\">{VALUES_REF}<reference field=\"1\" count=\"1\" selected=\"0\"><x v=\"3\"/></reference>");
    let (mut wb, _) = reopen_patched(&s, |x| x.replace(&values_only(), &refs));
    assert_eq!(wb.sheet(wb.active_sheet()).unwrap().pivots.last().unwrap().rows[0].sort_scope.len(), 1);
    // …then Kiwis leaves the source: the rows sort by the grand total, before and after saving.
    let src = wb.sheets.iter().position(|sh| sh.name == "Sheet1").unwrap();
    wb.sheet_mut(src).unwrap().set_value(CellRef::parse("B14").unwrap(), Value::text("Apples"));
    let regions = ["East", "West", "North", "South"];
    let total_order = ["East", "West", "North", "South"];
    assert_eq!(first_col(&wb, &regions), total_order);
    assert_eq!(first_col(&reopen_wb(&wb), &regions), total_order);
}

#[test]
fn date_groups_not_sorted_are_in_date_order() {
    let mut s = sales();
    // The first record is in Qtr4.
    s.execute("cell.set", json!({"cell": "C2", "input": "12/1/2026"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Date"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.group", json!({"field": "Date", "by": "quarters"})).unwrap();
    s.execute("pivot.sort", json!({"field": "Date", "order": "none"})).unwrap();
    let quarters = ["Qtr1", "Qtr2", "Qtr3", "Qtr4"];
    assert_eq!(first_col(&s.doc().unwrap().wb, &quarters), quarters);
    let back = reopen_wb(&s.doc().unwrap().wb);
    assert_eq!(first_col(&back, &quarters), quarters);
    // A reordered list still wins; items it doesn't name follow in date order.
    let mut wb = back;
    let si = wb.active_sheet();
    wb.sheet_mut(si).unwrap().pivots.last_mut().unwrap().rows[0].item_order = vec!["Qtr3".into()];
    assert_eq!(first_col(&wb, &quarters), ["Qtr3", "Qtr1", "Qtr2", "Qtr4"]);
    assert_eq!(first_col(&reopen_wb(&wb), &quarters), ["Qtr3", "Qtr1", "Qtr2", "Qtr4"]);
}

#[test]
fn manual_order_of_time_items_from_an_excel_cache() {
    // Excel caches times as `<d v="1899-12-30T08:00:00"/>`: those items must name the
    // report's 8:00 and 9:30, or a refresh puts the blank ahead of them.
    let mut s = Session::new();
    s.new_workbook();
    for (cell, input) in [("A1", "Shift"), ("B1", "Sales"), ("A2", "8:00"), ("B2", "10"), ("A3", "9:30"), ("B3", "20"), ("B4", "5")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Shift"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.sort", json!({"field": "Shift", "order": "none"})).unwrap();
    // The report's first column: times as minutes, and the blank item.
    let shifts = |wb: &gridcraft_model::Workbook| -> Vec<String> {
        let si = wb.active_sheet();
        let out = crate::pivot::compute(wb, wb.sheet(si).unwrap().pivots.last().unwrap(), si).unwrap();
        out.grid
            .iter()
            .filter_map(|r| match &r.first()?.value {
                Value::Number(n) => Some(format!("{}", (n * 1440.0).round())),
                v if v.display() == "(blank)" => Some(v.display()),
                _ => None,
            })
            .collect()
    };
    let order = ["480", "570", "(blank)"];
    assert_eq!(shifts(&s.doc().unwrap().wb), order);
    let excel_items = "<d v=\"1899-12-30T08:00:00\"/><d v=\"1899-12-30T09:30:00\"/><m/>";
    let (back, _) = reopen_patched_part(&s, "xl/pivotCache/pivotCacheDefinition1.xml", |x| {
        let ours = "<n v=\"0.3333333333333333\"/><n v=\"0.3958333333333333\"/><m/>";
        assert!(x.contains(ours), "{x}");
        x.replace(ours, excel_items)
    });
    assert_eq!(shifts(&back), order);
    // Saving writes that order back.
    assert_eq!(shifts(&reopen_wb(&back)), order);
}

#[test]
fn inserting_or_deleting_lines_moves_the_pivot_with_its_cells() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!A1:E13", "destination": "Sheet1!H10", "rows": ["Region"], "values": ["Sales"]})).unwrap();
    assert_eq!(pt(&s).last_range.unwrap().a1(), "H10:I14");
    s.execute("home.insertRows", json!({"rows": "16:17"})).unwrap();
    s.execute("home.insertRows", json!({"rows": "6:7"})).unwrap();
    assert_eq!(text(&s, "H12"), "Row Labels");
    let l = s.execute("pivot.list", json!({})).unwrap();
    assert_eq!(l[0]["anchor"], "H12");
    assert_eq!(l[0]["range"], "H12:I16");
    assert_eq!(l[0]["source"], "Sheet1!A1:E15");
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    let p = pt(&s);
    assert_eq!(p.source, "Sheet1!A2:E16");
    assert_eq!(p.anchor.a1(), "H13");
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!(pt(&s).last_range.unwrap().a1(), "H13:I17");
    assert_eq!(text(&s, "H13"), "Row Labels");
    assert_eq!(val(&s, "I17"), Value::Number(TOTAL));
    s.execute("home.deleteColumns", json!({"cols": "F:F"})).unwrap();
    let p = pt(&s);
    assert_eq!(p.anchor.a1(), "G13");
    assert_eq!(p.last_range.unwrap().a1(), "G13:H17");
    s.execute("home.deleteRows", json!({"rows": "1:1"})).unwrap();
    assert_eq!(pt(&s).source, "Sheet1!A1:E15");
    assert_eq!(pt(&s).anchor.a1(), "G12");
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!(text(&s, "G12"), "Row Labels");
    assert_eq!(val(&s, "H16"), Value::Number(TOTAL));
}

#[test]
fn inserting_rows_on_the_source_sheet_moves_another_sheets_pivot_source() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!A1:E13", "rows": ["Region"], "values": ["Sales"]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("home.insertRows", json!({"rows": "1:2"})).unwrap();
    let l = s.execute("pivot.list", json!({})).unwrap();
    assert_eq!(l[0]["source"], "Sheet1!A3:E15");
    assert_eq!(l[0]["anchor"], "A3");
    s.execute("pivot.refresh", json!({"pivot": "PivotTable1"})).unwrap();
}

/// The active sheet's first five columns as shown, down to the first blank row.
fn sheet_rows(s: &mut Session) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for r in 0..30u32 {
        let row: Vec<String> = (0..5)
            .map(|c| s.execute("cell.get", json!({"cell": CellRef::new(r, c).a1()})).unwrap()["text"].as_str().unwrap_or("").to_string())
            .collect();
        if row.iter().all(String::is_empty) {
            break;
        }
        out.push(row);
    }
    out
}

#[test]
fn show_details_lists_a_value_cells_records_on_a_new_sheet() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    // B5 is East × Apples (100 + 60); the active cell is the default.
    s.execute("selection.set", json!({"range": "B5"})).unwrap();
    let r = s.execute("pivot.showDetails", json!({})).unwrap();
    assert_eq!(r["records"], 2);
    let d = s.doc().unwrap();
    assert_eq!(d.wb.sheets.len(), 3);
    assert_eq!(d.wb.active_sheet(), 0, "the new sheet goes before the PivotTable's");
    assert_eq!(d.wb.active().unwrap().name, "Sheet3");
    assert_eq!(
        sheet_rows(&mut s),
        vec![
            vec!["Region", "Product", "Date", "Units", "Sales"],
            vec!["East", "Apples", "1/15/2026", "10", "100"],
            vec!["East", "Apples", "9/9/2026", "6", "60"],
        ]
    );
    // The dates fit their column instead of showing ####.
    let sh = s.doc().unwrap().wb.active().unwrap().clone();
    assert!(sh.col_width(2) > sh.col_width(5), "{} vs {}", sh.col_width(2), sh.col_width(5));
    // One undo step takes the sheet away.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
    assert_eq!(val(&s, "B5"), Value::Number(160.0));
}

#[test]
fn show_details_on_a_total_takes_every_record_it_adds_up() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    let records = |s: &mut Session, cell: &str| {
        let n = s.execute("pivot.showDetails", json!({"cell": cell})).unwrap()["records"].as_u64().unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        n
    };
    assert_eq!(records(&mut s, "E5"), 5, "East's row total");
    assert_eq!(records(&mut s, "C8"), 4, "Pears' column total");
    assert_eq!(records(&mut s, "E8"), 12, "the grand total");
    // A subtotal at the top of its group, in a two-level row axis.
    s.execute("pivot.moveField", json!({"field": "Product", "from": "columns", "to": "rows"})).unwrap();
    assert_eq!(text(&s, "A4"), "East");
    assert_eq!(records(&mut s, "B4"), 5);
    assert_eq!(text(&s, "A6"), "Pears");
    assert_eq!(records(&mut s, "B6"), 2);
}

#[test]
fn show_details_leaves_out_the_records_the_report_filters_out() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Product"], "values": ["Sales"], "filters": ["Region"]})).unwrap();
    s.execute("pivot.filter", json!({"field": "Region", "selected": ["East"]})).unwrap();
    s.execute("pivot.filter", json!({"field": "Product", "selected": ["Apples"]})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    let r = s.execute("pivot.showDetails", json!({"cell": CellRef::new(gt, 1).a1()})).unwrap();
    assert_eq!(r["records"], 2);
    let rows = sheet_rows(&mut s);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().skip(1).all(|row| row[0] == "East" && row[1] == "Apples"), "{rows:?}");
}

#[test]
fn show_details_refuses_a_report_its_source_has_moved_on_from() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    // B5 still shows East × Apples (160), but the first East record is now Central's.
    s.execute("range.setValues", json!({"range": "Sheet1!A2", "values": [["Central"]]})).unwrap();
    assert_eq!(val(&s, "B5"), Value::Number(160.0));
    let e = s.execute("pivot.showDetails", json!({"cell": "B5"})).unwrap_err().to_string();
    assert!(e.contains("out of date"), "{e}");
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
    // After a refresh East × Apples (now B6) has the one record left.
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!(text(&s, "A6"), "East");
    assert_eq!(s.execute("pivot.showDetails", json!({"cell": "B6"})).unwrap()["records"], 1);
}

#[test]
fn show_details_refuses_a_report_that_would_now_be_shorter() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    // North goes away: the source now gives one row fewer, so row 8 is no longer the Grand Total.
    s.execute("range.setValues", json!({"range": "Sheet1!A5", "values": [["East"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "Sheet1!A8", "values": [["East"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "Sheet1!A11", "values": [["East"]]})).unwrap();
    assert_eq!(text(&s, "A8"), "Grand Total");
    let e = s.execute("pivot.showDetails", json!({"cell": "E8"})).unwrap_err().to_string();
    assert!(e.contains("out of date"), "{e}");
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
}

#[test]
fn show_details_needs_a_value_cell() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    for cell in ["A3", "B3", "A4", "B4", "A5", "A8", "H20"] {
        assert!(s.execute("pivot.showDetails", json!({"cell": cell})).is_err(), "{cell}");
    }
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
}

#[test]
fn enable_show_details_off_stops_show_details() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    assert_eq!(s.execute("pivot.options", json!({})).unwrap()["enableShowDetails"], true);
    s.execute("pivot.options", json!({"enableShowDetails": false})).unwrap();
    assert!(!pt(&s).enable_show_details);
    assert_eq!(s.execute("pivot.fields", json!({})).unwrap()["enableShowDetails"], false);
    let e = s.execute("pivot.showDetails", json!({"cell": "B5"})).unwrap_err().to_string();
    assert_eq!(e, "Show Details is turned off for this PivotTable.");
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
    // A label still reports that it is not a value cell.
    let e = s.execute("pivot.showDetails", json!({"cell": "A5"})).unwrap_err().to_string();
    assert!(!e.contains("turned off"), "{e}");
    // Setting the same value again adds no undo step.
    let after = s.doc().unwrap().revision;
    s.execute("pivot.options", json!({"enableShowDetails": false})).unwrap();
    assert_eq!(s.doc().unwrap().revision, after);
    assert!(s.execute("pivot.options", json!({"enableShowDetails": "no"})).is_err());
    // One undo turns the option back on.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(pt(&s).enable_show_details);
    assert_eq!(s.execute("pivot.showDetails", json!({"cell": "B5"})).unwrap()["records"], 2);
}

#[test]
fn enable_show_details_off_is_reported_before_an_out_of_date_report() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    s.execute("pivot.options", json!({"enableShowDetails": false})).unwrap();
    // The source changes after the report was written, so the report is out of date.
    s.execute("range.setValues", json!({"range": "Sheet1!A2", "values": [["Central"]]})).unwrap();
    let e = s.execute("pivot.showDetails", json!({"cell": "B5"})).unwrap_err().to_string();
    assert!(e.contains("turned off") && !e.contains("out of date"), "{e}");
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
}

#[test]
fn detail_cells_are_the_cells_show_details_takes() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    for layout in 0..2 {
        if layout == 1 {
            // A two-level row axis, with subtotals at the top of each group.
            s.execute("pivot.moveField", json!({"field": "Product", "from": "columns", "to": "rows"})).unwrap();
        }
        let d = s.doc().unwrap();
        let si = d.wb.active_sheet();
        let pt = &d.wb.active().unwrap().pivots[0];
        let r = pt.last_range.unwrap();
        let cells = crate::pivot::detail_cells(&d.wb, pt, si).unwrap();
        let mut values = 0;
        for row in 0..r.height() {
            for col in 0..r.width() {
                let one = crate::pivot::detail_records(&d.wb, pt, si, row, col).unwrap();
                assert_eq!(cells.contains(&(row, col)), one.is_some(), "layout {layout}, cell ({row}, {col})");
                values += usize::from(one.is_some());
            }
        }
        assert!(values > 4, "layout {layout} has value cells");
    }
    // An out-of-date report answers as Show Details does.
    s.execute("range.setValues", json!({"range": "Sheet1!A2", "values": [["Central"]]})).unwrap();
    let d = s.doc().unwrap();
    let pt = &d.wb.active().unwrap().pivots[0];
    assert!(crate::pivot::detail_cells(&d.wb, pt, d.wb.active_sheet()).unwrap_err().contains("out of date"));
}

/// Measurement, not a check: `perf stat -e instructions:u` of this test with `PIVOT_BENCH_EDITS=0`
/// and `=20` (and `PIVOT_BENCH_REOPEN=0/1`) gives the cost of edits on the report's sheet and of
/// opening a saved workbook, with the setup subtracted. `PIVOT_BENCH_ROWS` is the source size.
#[test]
#[ignore = "measurement only"]
fn bench_edit_on_sheet_with_large_report() {
    let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (n, edits) = (env("PIVOT_BENCH_ROWS", 100_000), env("PIVOT_BENCH_EDITS", 0));
    let mut s = Session::new();
    s.new_workbook();
    let mut rows = vec![json!(["Id", "Product", "Sales"])];
    rows.extend((0..n).map(|i| {
        let (id, product) = (format!("id{i:07}"), ["Apples", "Pears", "Plums"][i % 3]);
        json!([id, product, i])
    }));
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Id"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    for i in 0..edits {
        s.execute("cell.set", json!({"cell": "K1", "input": i.to_string()})).unwrap();
    }
    if env("PIVOT_BENCH_REOPEN", 0) == 1 {
        let wb = (*s.doc().unwrap().wb).clone();
        let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
        s.add_document(crate::DocState::new(back, None, "Reopened".into(), crate::Trust::FromFile));
    }
}

#[test]
fn rank_ties_are_dense_and_count_numbers_is_captioned_count_of() {
    // #1448 items 10 and 12: Excel ranks 5, 4, 3, 3, 4 as 1, 2, 3, 3, 2 (GridCraft gave 1, 2, 4,
    // 4, 2), and captions a Count Numbers field "Count of Val".
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Key", "Val"], ["A", 5], ["B", 4], ["C", 3], ["D", 3], ["E", 4]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$A$1:$B$6", "destination": "Sheet1!D3", "rows": ["Key"], "values": ["Val"]})).unwrap();
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "rank"})).unwrap();
    let ranks: Vec<Value> = ["E4", "E5", "E6", "E7", "E8"].iter().map(|a| val(&s, a)).collect();
    assert_eq!(ranks, [1.0, 2.0, 3.0, 3.0, 2.0].map(Value::Number));
    s.execute("pivot.valueSettings", json!({"index": 0, "showAs": "normal", "func": "countNumbers"})).unwrap();
    assert_eq!(text(&s, "E3"), "Count of Val");
}

#[test]
fn legacy_count_numbers_caption_follows_the_function() {
    // Workbooks saved before Count Numbers was captioned "Count of" carry "Count Numbers of Val";
    // that is still an automatic caption, so it follows a new function. A custom name stays.
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Key", "Val"], ["A", 5], ["B", 4]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$A$1:$B$3", "destination": "Sheet1!D3", "rows": ["Key"], "values": ["Val"]})).unwrap();
    for (legacy, after) in [("Count Numbers of Val", "Sum of Val"), ("Count Numbers of Val2", "Sum of Val"), ("Numbers counted", "Numbers counted")] {
        s.execute("pivot.valueSettings", json!({"index": 0, "func": "countNumbers", "name": legacy})).unwrap();
        assert_eq!(text(&s, "E3"), legacy);
        s.execute("pivot.valueSettings", json!({"index": 0, "func": "sum"})).unwrap();
        assert_eq!(text(&s, "E3"), after, "{legacy}");
    }
}

#[test]
fn distinct_count_counts_each_different_value_once_per_cell_and_in_the_totals() {
    // #3336: Alice, Bob, Alice, Charlie is 3 distinct customers, where Count says 4. Case does not
    // make a name different, and an empty cell is not a value.
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([
        ["Region", "Customer"],
        ["East", "Alice"],
        ["East", "Bob"],
        ["East", "alice"],
        ["East", null],
        ["West", "Alice"],
        ["West", "Charlie"]
    ]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let make = json!({"source": "Sheet1!$A$1:$B$7", "destination": "Sheet1!D3", "rows": ["Region"], "values": ["Customer"]});
    s.execute("insert.pivotTable", make).unwrap();
    s.execute("pivot.valueSettings", json!({"index": 0, "func": "count"})).unwrap();
    let counts: Vec<Value> = ["E4", "E5", "E6"].iter().map(|a| val(&s, a)).collect();
    assert_eq!(counts, [3.0, 2.0, 5.0].map(Value::Number), "Count counts every non-empty cell");
    s.execute("pivot.valueSettings", json!({"index": 0, "func": "distinctCount"})).unwrap();
    assert_eq!(text(&s, "E3"), "Distinct Count of Customer");
    let distinct: Vec<Value> = ["E4", "E5", "E6"].iter().map(|a| val(&s, a)).collect();
    assert_eq!(distinct, [2.0, 2.0, 3.0].map(Value::Number), "East has Alice and Bob, West Alice and Charlie, 3 in all");
}

#[test]
fn distinct_count_survives_an_xlsx_round_trip_and_a_refresh() {
    // #3385: saving wrote Distinct Count as Count, so Alice, Bob, Alice became 3 after reopening
    // and refreshing. The sheet keeps the computed distinct counts for other readers too.
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Region", "Customer"], ["East", "Alice"], ["East", "Bob"], ["East", "alice"], ["West", "Alice"], ["West", "Charlie"]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let make = json!({"source": "Sheet1!$A$1:$B$6", "destination": "Sheet1!D3", "rows": ["Region"], "values": ["Customer"]});
    s.execute("insert.pivotTable", make).unwrap();
    s.execute("pivot.valueSettings", json!({"index": 0, "func": "distinctCount"})).unwrap();
    let cells = ["E4", "E5", "E6"];
    let expected = [2.0, 2.0, 3.0].map(Value::Number);
    assert_eq!(cells.map(|a| val(&s, a)), expected);
    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "book.xlsx").unwrap();

    // The written sheet holds the distinct counts, and the cache doesn't ask for a refresh on open.
    let (written, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sheet = written.sheet(0).unwrap();
    assert_eq!(cells.map(|a| sheet.value(CellRef::parse(a).unwrap())), expected);
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let mut cache = String::new();
    std::io::Read::read_to_string(&mut z.by_name("xl/pivotCache/pivotCacheDefinition1.xml").unwrap(), &mut cache).unwrap();
    assert!(!cache.contains("refreshOnLoad"), "{cache}");

    let mut back = Session::new();
    back.execute("file.open", json!({"name": "book.xlsx", "base64": crate::io::base64_encode(&bytes)})).unwrap();
    assert_eq!(pt(&back).values[0].func, gridcraft_model::PivotFunc::DistinctCount);
    back.execute("pivot.refresh", json!({"pivot": "PivotTable1"})).unwrap();
    assert_eq!(text(&back, "E3"), "Distinct Count of Customer");
    assert_eq!(cells.map(|a| val(&back, a)), expected, "a refresh after reopening still counts distinct customers");
}

#[test]
fn saving_a_distinct_count_pivot_as_xlsx_says_only_gridcraft_reads_it() {
    // #3385: the file stores a plain Count; Excel's Refresh turns it into a count, so the user is told.
    let notices =
        |s: &mut Session| s.take_ui_requests().iter().filter(|r| matches!(r, crate::UiRequest::Message(m) if m.contains("Distinct Count"))).count();
    let dir = std::env::temp_dir().join(format!("gridcraft-distinct-notice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Region", "Customer"], ["East", "Alice"], ["East", "Bob"], ["West", "Alice"]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let make = json!({"source": "Sheet1!$A$1:$B$4", "destination": "Sheet1!D3", "rows": ["Region"], "values": ["Customer"]});
    s.execute("insert.pivotTable", make).unwrap();
    s.take_ui_requests();

    s.execute("file.saveAs", json!({"path": dir.join("plain.xlsx")})).unwrap();
    assert_eq!(notices(&mut s), 0, "a plain Count is saved as it is");

    s.execute("pivot.valueSettings", json!({"index": 0, "func": "distinctCount"})).unwrap();
    s.execute("file.saveBytes", json!({"format": "csv"})).unwrap();
    s.execute("file.saveAs", json!({"path": dir.join("book.csv")})).unwrap();
    assert_eq!(notices(&mut s), 0, "only an .xlsx file stores the marker");
    s.execute("file.saveAs", json!({"path": dir.join("book.xlsx")})).unwrap();
    assert_eq!(notices(&mut s), 1);
    s.execute("file.save", json!({})).unwrap();
    assert_eq!(notices(&mut s), 0, "saving the same file again does not repeat it");
    // The path is known now, but a Distinct Count added later was never disclosed.
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$A$1:$B$4", "destination": "Sheet1!H3", "rows": ["Region"], "values": ["Customer"]}))
        .unwrap();
    s.execute("file.save", json!({})).unwrap();
    assert_eq!(notices(&mut s), 0, "a plain Count adds nothing to disclose");
    s.execute("pivot.valueSettings", json!({"index": 0, "func": "distinctCount"})).unwrap();
    s.execute("file.save", json!({})).unwrap();
    assert_eq!(notices(&mut s), 1, "a new Distinct Count field is disclosed on an ordinary Save to the same path");
    s.execute("file.save", json!({})).unwrap();
    assert_eq!(notices(&mut s), 0, "and only once");
    s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    assert_eq!(notices(&mut s), 1, "a download is an export too");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A defined name with a table's name doesn't stop a PivotTable's table source following a rename
/// of the table: a bare source binds to the table first.
#[test]
fn a_table_rename_moves_a_pivot_source_a_defined_name_shadows() {
    let mut s = sales();
    s.execute("insert.table", json!({"range": "A1:E13"})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s.execute("table.summarizePivot", json!({"rows": ["Product"], "values": ["Units"]})).unwrap();
    assert_eq!(pt(&s).source, "Table1");
    s.execute("formulas.defineName", json!({"name": "Table1", "refersTo": "=Sheet1!$A$1:$B$3"})).unwrap();
    s.execute("table.rename", json!({"table": "Table1", "name": "Data"})).unwrap();
    assert_eq!(pt(&s).source, "Data");
    s.execute("pivot.refresh", json!({})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(72.0));
}

/// A PivotTable source that is a table's name reads the table before a defined name of that name,
/// so renaming the defined name leaves it on the table; a source that is the defined name's own
/// follows the rename.
#[test]
fn renaming_a_defined_name_leaves_a_table_source_on_its_table() {
    let mut s = sales();
    s.execute("insert.table", json!({"range": "A1:E13", "name": "Data"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Data", "refersTo": "=Sheet1!$A$1:$E$3"})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s.execute("table.summarizePivot", json!({"rows": ["Product"], "values": ["Units"]})).unwrap();
    assert_eq!(pt(&s).source, "Data");
    s.execute("formulas.defineName", json!({"name": "Choices", "oldName": "Data", "refersTo": "=Sheet1!$A$1:$E$3"})).unwrap();
    assert_eq!(pt(&s).source, "Data");
    s.execute("pivot.refresh", json!({})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(72.0));
}

#[test]
fn a_scope_move_cannot_disconnect_a_pivottable_through_source_aliases() {
    let mut s = sales();
    let range = "=Sheet1!$A$1:$E$13";
    for (name, formula) in [("SalesData", range), ("MiddleSource", "=SalesData"), ("Alias", "=MiddleSource")] {
        s.execute("formulas.defineName", json!({"name": name, "refersTo": formula})).unwrap();
    }
    s.execute("insert.pivotTable", json!({"source": "Alias", "rows": ["Product"], "values": ["Units"]})).unwrap();
    let pivot_sheet = s.doc().unwrap().wb.active().unwrap().name.clone();
    assert_ne!(pivot_sheet, "Sheet1");
    assert_eq!(pt(&s).source, "Alias");
    s.execute("formulas.defineName", json!({"name": "ShadowedData", "scope": "Sheet1", "refersTo": "=Sheet1!$A$1:$E$3"})).unwrap();

    let before = s.doc().unwrap().wb.clone();
    for edit in [
        json!({"name": "SalesData", "oldName": "SalesData", "scope": pivot_sheet, "refersTo": range}),
        json!({"name": "ShadowedData", "oldName": "SalesData", "refersTo": range}),
    ] {
        let error = s.execute("formulas.defineName", edit).unwrap_err();
        assert!(error.to_string().contains(pt(&s).name.as_str()));
        assert_eq!(*s.doc().unwrap().wb, *before);
    }
    s.execute("formulas.defineName", json!({"name": "RenamedData", "oldName": "SalesData", "refersTo": range})).unwrap();
    assert_eq!(pt(&s).source, "Alias");
    s.execute("pivot.refresh", json!({})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(72.0));
}

#[test]
fn a_cyclic_pivottable_source_does_not_block_moving_an_alias() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"source": "Sheet1!$A$1:$E$13", "rows": ["Product"], "values": ["Units"]})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Broken", "refersTo": "=OtherBroken"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "OtherBroken", "refersTo": "=Broken"})).unwrap();
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let si = wb.active_sheet();
    let sheet = wb.sheet_mut(si).unwrap();
    sheet.pivots[0].source = "Broken".into();
    let pivot_sheet = sheet.name.clone();
    assert!(crate::pivot::resolve_source(wb, "Broken", si).is_err());

    s.execute("formulas.defineName", json!({"name": "OtherBroken", "oldName": "OtherBroken", "scope": pivot_sheet, "refersTo": "=Broken"})).unwrap();
    assert_eq!(pt(&s).source, "Broken");
}

#[test]
fn a_rename_cannot_disconnect_a_pivottable_from_its_named_source() {
    let mut s = sales();
    s.execute("formulas.defineName", json!({"name": "SalesData", "refersTo": "=Sheet1!$A$1:$E$13"})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "SalesData", "rows": ["Product"], "values": ["Units"]})).unwrap();
    let pivot_sheet = s.doc().unwrap().wb.active().unwrap().name.clone();
    s.execute("formulas.defineName", json!({"name": "RenamedData", "scope": pivot_sheet, "refersTo": "=Sheet1!$A$1:$E$3"})).unwrap();

    let before = s.doc().unwrap().wb.clone();
    let result = s.execute("formulas.defineName", json!({"name": "RenamedData", "oldName": "SalesData", "refersTo": "=Sheet1!$A$1:$E$13"}));
    assert!(result.unwrap_err().to_string().contains(pt(&s).name.as_str()));
    assert_eq!(*s.doc().unwrap().wb, *before);
    s.execute("pivot.refresh", json!({})).unwrap();
    let gt = find_row(&s, "Grand Total").unwrap();
    assert_eq!(val(&s, &CellRef::new(gt, 1).a1()), Value::Number(72.0));
}

/// #3738: renaming the source worksheet keeps a range-backed PivotTable working, before and after
/// an XLSX round trip.
#[test]
fn source_follows_a_renamed_sheet() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"name": "Source"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Amount"], ["East", 10], ["West", 20]]})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Report"})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"source": "Source!A1:B3", "destination": "Report!A1", "name": "RegionPivot", "rows": ["Region"], "values": [{"field": "Amount", "func": "sum"}]}),
    )
    .unwrap();
    let source = |s: &Session| {
        let d = s.doc().unwrap();
        let si = d.wb.sheet_index("Report").unwrap();
        d.wb.sheet(si).unwrap().pivots[0].source.clone()
    };
    let total = |s: &Session| {
        let d = s.doc().unwrap();
        let si = d.wb.sheet_index("Report").unwrap();
        d.wb.sheet(si).unwrap().value(CellRef::parse("B4").unwrap())
    };
    s.execute("sheet.rename", json!({"sheet": "Source", "name": "RenamedSource"})).unwrap();
    assert_eq!(source(&s), "RenamedSource!A1:B3");
    s.execute("cell.set", json!({"sheet": "RenamedSource", "cell": "B2", "input": "12"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot": "RegionPivot"})).unwrap();
    assert_eq!(total(&s), Value::Number(32.0));
    // A name that needs quotes is quoted.
    s.execute("sheet.rename", json!({"sheet": "RenamedSource", "name": "My Data"})).unwrap();
    assert_eq!(source(&s), "'My Data'!A1:B3");
    // Undo restores the source with the sheet name.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(source(&s), "RenamedSource!A1:B3");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(source(&s), "'My Data'!A1:B3");
    s.execute("pivot.refresh", json!({"pivot": "RegionPivot"})).unwrap();
    // The PivotTable is saved and still refreshes after reopening.
    let wb = (*s.doc().unwrap().wb).clone();
    let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
    let si = back.sheet_index("Report").unwrap();
    let pts = &back.sheet(si).unwrap().pivots;
    assert_eq!(pts.len(), 1);
    assert_eq!(crate::pivot::resolve_source(&back, &pts[0].source, si).map(|(i, _)| i), Ok(back.sheet_index("My Data").unwrap()));
}

#[test]
fn saving_before_refresh_preserves_value_field_after_header_rename() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("sheet.rename", json!({"name": "Source"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Amount"], ["East", 10], ["West", 20]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "header": true, "name": "Sales"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Report"})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "source": "Sales",
            "destination": "Report!A1",
            "name": "RegionPivot",
            "rows": ["Region"],
            "values": [{"field": "Amount", "func": "sum"}]
        }),
    )
    .unwrap();
    s.execute("cell.set", json!({"sheet": "Source", "cell": "B1", "input": "Net"})).unwrap();
    let before = s.execute("pivot.list", json!({})).unwrap();
    assert_eq!(before[0]["values"][0]["field"], "Amount");

    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut s2 = Session::new();
    s2.add_document(crate::DocState::new(wb, None, "renamed.xlsx".into(), crate::Trust::Local));

    let reopened = s2.execute("pivot.list", json!({})).unwrap();
    assert_eq!(reopened[0]["values"].as_array().map(Vec::len), Some(1), "reopened pivot.list: {reopened}");
    assert_eq!(reopened[0]["values"][0]["field"], "Amount");

    s2.execute("cell.set", json!({"sheet": "Source", "cell": "B1", "input": "Amount"})).unwrap();
    s2.execute("cell.set", json!({"sheet": "Source", "cell": "B2", "input": "12"})).unwrap();
    s2.execute("pivot.refresh", json!({"pivot": "RegionPivot"})).unwrap();
    let report = s2.execute("sheet.read", json!({"sheet": "Report", "range": "A1:B4"})).unwrap();
    assert_eq!(report["values"][3][1], json!(32.0), "report: {report}");
}

/// Number headers are matched by the text they show, which is what a refresh stores, so columns
/// swapped before a refresh keep their own names in the file.
#[test]
fn saving_before_refresh_follows_swapped_formatted_number_headers() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1.5, 2.5, "Region"], [10, 100, "East"], [20, 200, "West"]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1:B1", "format": "0.00"})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "source": "Sheet1!A1:C3",
            "destination": "Sheet1!F1",
            "name": "P",
            "rows": ["Region"],
            "values": [{"field": "1.50", "func": "sum"}]
        }),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [[2.5, 1.5], [100, 10], [200, 20]]})).unwrap();

    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "swapped.xlsx").unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!(pt.cache_fields, ["2.50", "1.50", "Region"]);
    assert_eq!(pt.values.len(), 1);
    assert_eq!(pt.values[0].source_col, "1.50");
}

/// Show Formulas changes how the sheet looks, not what its headers are: a refresh and a save read
/// the same header text, so a value field stays on its column when the columns are swapped.
#[test]
fn a_refresh_under_show_formulas_names_fields_by_the_header_values() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["=\"Am\"&\"ount\"", "Region"], [10, "East"], [20, "West"]]})).unwrap();
    s.execute("formulas.showFormulas", json!({"on": true})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "source": "Sheet1!A1:B3",
            "destination": "Sheet1!F1",
            "name": "P",
            "rows": ["Region"],
            "values": [{"field": "Amount", "func": "sum"}]
        }),
    )
    .unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().pivots[0].cache_fields, ["Amount", "Region"]);
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "=\"Am\"&\"ount\""], ["East", 10], ["West", 20]]})).unwrap();

    let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "swapped.xlsx").unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!(pt.cache_fields, ["Region", "Amount"]);
    assert_eq!(pt.values.len(), 1);
    assert_eq!(pt.values[0].source_col, "Amount");
}

fn pivot_count(s: &Session) -> usize {
    s.doc().unwrap().wb.active().unwrap().pivots.len()
}

/// Region by Sum of Sales on Sheet2; returns the report's area.
fn region_report(s: &mut Session) -> String {
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]})).unwrap();
    pt(s).last_range.unwrap().a1()
}

#[test]
fn clearing_a_whole_report_deletes_the_pivottable_in_one_undo_step() {
    let mut s = sales();
    let report = region_report(&mut s);
    let first = pt(&s).last_range.unwrap().start;
    s.execute("edit.clearContents", json!({"range": report})).unwrap();
    assert_eq!(pivot_count(&s), 0, "the PivotTable goes with its report");
    let sh = s.doc().unwrap().wb.active().unwrap().clone();
    assert!(sh.cells.iter_range(RangeRef::parse(&report).unwrap()).next().is_none(), "no report cell or format is left");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pivot_count(&s), 1);
    assert_eq!(pt(&s).last_range.unwrap().a1(), report);
    assert!(!val(&s, &first.a1()).is_empty());
    // A larger selection (here the whole sheet) takes the report with it as well.
    s.execute("edit.clearAll", json!({"range": "A1:XFD1048576"})).unwrap();
    assert_eq!(pivot_count(&s), 0);
}

#[test]
fn clearing_part_of_a_report_is_refused_and_clearing_formats_is_not() {
    let mut s = sales();
    let report = region_report(&mut s);
    let label = CellRef::new(pt(&s).last_range.unwrap().start.row + 1, pt(&s).last_range.unwrap().start.col).a1();
    let before = text(&s, &label);
    let err = s.execute("edit.clearContents", json!({"range": label})).unwrap_err().to_string();
    assert_eq!(err, crate::pivot::PARTIAL_REPORT);
    assert_eq!(text(&s, &label), before);
    // An area that overlaps the report's edge is part of it too.
    let r = RangeRef::parse(&report).unwrap();
    let overlap = RangeRef::new(CellRef::new(r.end.row, r.start.col), CellRef::new(r.end.row + 3, r.end.col + 3));
    assert!(s.execute("edit.clearAll", json!({"range": overlap.a1()})).is_err());
    // Formats aren't the report's contents: they clear on part or all of it, and the PivotTable stays.
    s.execute("edit.clearFormats", json!({"range": label})).unwrap();
    s.execute("edit.clearFormats", json!({"range": report})).unwrap();
    assert_eq!(pivot_count(&s), 1);
    assert_eq!(text(&s, &label), before);
}

#[test]
fn a_report_covered_by_several_areas_is_cleared_whole_only_without_gaps() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    let mid = r.start.row + 1;
    let top = RangeRef::new(r.start, CellRef::new(mid, r.end.col));
    // Left column below the split, then the right column: together every cell of the report.
    let left = RangeRef::new(CellRef::new(mid + 1, r.start.col), CellRef::new(r.end.row, r.start.col));
    let right = RangeRef::new(CellRef::new(mid + 1, r.start.col + 1), CellRef::new(r.end.row, r.end.col));
    let gap = RangeRef::new(CellRef::new(mid + 2, r.start.col), CellRef::new(r.end.row, r.end.col));
    let err = s.execute("edit.clearContents", json!({"range": format!("{},{}", top.a1(), gap.a1())})).unwrap_err().to_string();
    assert_eq!(err, crate::pivot::PARTIAL_REPORT, "a row between the areas is left out");
    assert_eq!(pivot_count(&s), 1);
    s.execute("edit.clearContents", json!({"range": format!("{},{},{}", top.a1(), right.a1(), left.a1())})).unwrap();
    assert_eq!(pivot_count(&s), 0);
}

#[test]
fn deleting_every_row_of_a_report_deletes_the_pivottable() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    // Rows through part of the report move its cells and keep the PivotTable.
    s.execute("home.deleteRows", json!({"rows": format!("{0}:{0}", r.start.row + 2)})).unwrap();
    assert_eq!(pivot_count(&s), 1);
    let r = pt(&s).last_range.unwrap();
    s.execute("home.deleteRows", json!({"rows": format!("{}:{}", r.start.row, r.end.row + 2)})).unwrap();
    assert_eq!(pivot_count(&s), 0, "no PivotTable is left without a report");
}

#[test]
fn shifting_cells_through_a_report_is_refused() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    let above = CellRef::new(r.start.row - 1, r.start.col).a1();
    let inside = CellRef::new(r.start.row + 1, r.start.col).a1();
    for (cmd, at, shift) in [("home.insertCells", &above, "down"), ("home.deleteCells", &inside, "left")] {
        let err = s.execute(cmd, json!({"range": at, "shift": shift})).unwrap_err().to_string();
        assert!(err.contains("PivotTable report"), "{cmd} {shift}: {err}");
    }
    assert_eq!(pt(&s).last_range, Some(r));
    // Cells beside the report shift as usual.
    let beside = CellRef::new(r.start.row - 1, r.end.col + 1).a1();
    s.execute("home.insertCells", json!({"range": beside, "shift": "down"})).unwrap();
    assert_eq!(pt(&s).last_range, Some(r));
}

/// A checked checkbox elsewhere in the selection makes Delete only uncheck boxes, but the other
/// cells it covers are emptied all the same, report cells among them.
#[test]
fn a_checked_box_in_the_selection_doesnt_let_part_of_a_report_be_cleared() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    s.execute("insert.checkbox", json!({"range": "H1"})).unwrap();
    s.execute("cell.set", json!({"cell": "H1", "input": "TRUE"})).unwrap();
    let label = CellRef::new(r.start.row + 1, r.start.col).a1();
    let before = text(&s, &label);
    let err = s.execute("edit.clearContents", json!({"range": format!("{label},H1")})).unwrap_err().to_string();
    assert_eq!(err, crate::pivot::PARTIAL_REPORT);
    assert_eq!(text(&s, &label), before);
    s.execute("edit.clearContents", json!({"range": format!("{},H1", r.a1())})).unwrap();
    assert_eq!(pivot_count(&s), 0);
}

/// Clearing skips the rows an applied filter hides, so a report with some rows hidden is only
/// partly cleared: refused, rather than deleting the PivotTable whose hidden rows stay.
#[test]
fn a_report_with_filtered_rows_isnt_cleared_whole() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"destination": "Sheet1!H3", "rows": ["Region"], "values": ["Sales"]})).unwrap();
    let r = pt(&s).last_range.unwrap();
    s.execute("data.filter", json!({"range": "A1:E13"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["East"]})).unwrap();
    let d = s.doc().unwrap();
    assert!((r.start.row..=r.end.row).any(|row| d.wb.active().unwrap().is_row_hidden(row)), "the filter hides a report row");
    let err = s.execute("edit.clearContents", json!({"range": r.a1()})).unwrap_err().to_string();
    assert_eq!(err, crate::pivot::PARTIAL_REPORT);
    assert_eq!(pivot_count(&s), 1);
    // A selection meeting only hidden report rows clears nothing of the report, and the rest of it.
    let hidden = (r.start.row..=r.end.row).find(|row| s.doc().unwrap().wb.active().unwrap().is_row_hidden(*row)).unwrap();
    s.execute("cell.set", json!({"cell": "K1", "input": "x"})).unwrap();
    s.execute("edit.clearContents", json!({"range": format!("{},K1", CellRef::new(hidden, r.start.col).a1())})).unwrap();
    assert_eq!((pivot_count(&s), text(&s, "K1")), (1, String::new()));
}

#[test]
fn cut_rows_holding_a_report_cant_be_inserted_elsewhere() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    s.execute("edit.cut", json!({"range": format!("{}:{}", r.start.row + 1, r.end.row + 1)})).unwrap();
    let err = s.execute("home.insertCopiedCells", json!({"at": CellRef::new(r.end.row + 5, 0).a1()})).unwrap_err().to_string();
    assert!(err.contains("PivotTable report"), "{err}");
    assert_eq!((pivot_count(&s), pt(&s).last_range), (1, Some(r)));
}

#[test]
fn clearing_all_over_a_report_removes_a_merge_inside_it() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    let header = RangeRef::new(r.start, CellRef::new(r.start.row, r.end.col));
    // Merging populated report headers is refused by report protection, so place the merge
    // directly (as a loaded workbook can carry) to verify Clear All removes it with the report.
    assert!(s.execute("home.mergeCells", json!({"range": header.a1()})).is_err());
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let si = wb.active_sheet();
        wb.sheet_mut(si).unwrap().merges.push(header);
    }
    assert_eq!(s.doc().unwrap().wb.active().unwrap().merges.len(), 1);
    s.execute("edit.clearAll", json!({"range": r.a1()})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.pivots.len(), 0);
    assert!(sh.merges.is_empty(), "Clear All removes merges inside the deleted report");
}

#[test]
fn deleting_a_table_body_beside_a_report_keeps_a_pivottable_on_the_retained_row() {
    let mut s = sales();
    let r = RangeRef::parse(&region_report(&mut s)).unwrap();
    let hdr_row = r.start.row.checked_sub(1).expect("report leaves room for a table header above");
    let tbl_range = RangeRef::new(CellRef::new(hdr_row, r.end.col + 2), CellRef::new(r.end.row, r.end.col + 3));
    let mut rows = vec![vec![json!("Item"), json!("Qty")]];
    for i in 0..r.height() {
        rows.push(vec![json!(format!("item{i}")), json!(i + 1)]);
    }
    s.execute("range.setValues", json!({"range": tbl_range.start.a1(), "values": rows})).unwrap();
    s.execute("insert.table", json!({"range": tbl_range.a1(), "name": "SideTbl"})).unwrap();
    s.execute("table.totalRow", json!({"table": "SideTbl", "on": true})).unwrap();
    // Deleting the table's body keeps its first row (r.start.row), so the neighboring PivotTable
    // is not fully covered by the rows actually removed and must survive.
    s.execute("home.deleteRows", json!({"rows": format!("{}:{}", r.start.row + 1, r.end.row + 1)})).unwrap();
    assert_eq!(pivot_count(&s), 1);
    let kept = pt(&s).last_range.unwrap();
    assert_eq!((kept.start, kept.end.row), (r.start, r.start.row), "the report keeps only its first row");
}

#[test]
fn clearing_all_removes_an_empty_merge_beyond_the_used_range() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.mergeCells", json!({"range": "M10:N11"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().merges.len(), 1);
    s.execute("edit.clearAll", json!({"range": "M10:N11"})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().merges.is_empty());
}

/// The report cell showing `shown` (first by row), as A1.
fn report_cell_showing(s: &Session, shown: &str) -> String {
    let r = pt(s).last_range.unwrap();
    r.iter().find(|c| text(s, &c.a1()) == shown).unwrap_or_else(|| panic!("no report cell shows {shown:?}")).a1()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().undo.len()
}

#[test]
fn typing_into_a_value_header_renames_its_value_field() {
    let mut s = sales();
    region_report(&mut s);
    let header = report_cell_showing(&s, "Sum of Sales");
    let undo = undo_len(&s);
    s.execute("cell.set", json!({"cell": header, "input": "Revenue"})).unwrap();
    assert_eq!(pt(&s).values[0].name, "Revenue");
    assert_eq!(text(&s, &header), "Revenue", "the report shows the new name");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    // Typing the name it already has changes nothing.
    s.execute("cell.set", json!({"cell": header, "input": "Revenue"})).unwrap();
    assert_eq!(undo_len(&s), undo + 1);
    // A source field's own name is taken; with a space after it, or a lone space, it isn't.
    let taken = s.execute("cell.set", json!({"cell": header, "input": "sales"})).unwrap_err().to_string();
    assert!(taken.contains("already exists"), "{taken}");
    assert!(s.execute("cell.set", json!({"cell": header, "input": ""})).is_err());
    for name in ["Sales ", " "] {
        s.execute("cell.set", json!({"cell": header, "input": name})).unwrap();
        assert_eq!(pt(&s).values[0].name, name);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pt(&s).values[0].name, "Sales ");
}

#[test]
fn typing_into_row_and_column_labels_sets_their_captions() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    let (rows, cols) = (report_cell_showing(&s, "Row Labels"), report_cell_showing(&s, "Column Labels"));
    s.execute("cell.set", json!({"cell": rows, "input": "Regions"})).unwrap();
    s.execute("cell.set", json!({"cell": cols, "input": "Fruit"})).unwrap();
    assert_eq!(pt(&s).row_header_caption.as_deref(), Some("Regions"));
    assert_eq!(pt(&s).col_header_caption.as_deref(), Some("Fruit"));
    // The captions are the PivotTable's: a refresh writes them again.
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!((text(&s, &rows), text(&s, &cols)), ("Regions".to_string(), "Fruit".to_string()));
    let blank = s.execute("cell.set", json!({"cell": rows, "input": "  "})).unwrap_err().to_string();
    assert!(blank.contains("can't be blank"), "{blank}");
    // null gives the default back.
    s.execute("pivot.layout", json!({"rowHeaderCaption": null})).unwrap();
    assert_eq!(text(&s, &rows), "Row Labels");
}

/// With Σ Values in Rows the value captions are row labels: those rename their value field, the
/// item labels around them don't, in Compact and in Tabular form with Σ Values first.
#[test]
fn value_captions_in_rows_rename_their_value_field() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales", "Units"]})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Σ Values", "from": "columns", "to": "rows"})).unwrap();
    s.execute("pivot.moveField", json!({"field": "Values", "from": "rows", "to": "rows", "position": 0})).unwrap();
    for (layout, name) in [("compact", "Volume"), ("tabular", "Amount")] {
        s.execute("pivot.layout", json!({"layout": layout})).unwrap();
        let caption = report_cell_showing(&s, &pt(&s).values[1].name.clone());
        s.execute("cell.set", json!({"cell": caption, "input": name})).unwrap();
        assert_eq!(pt(&s).values[1].name, name, "{layout}");
        assert_eq!(pt(&s).values[0].name, "Sum of Sales", "{layout}");
        // West is listed under both value fields; neither of its labels is a caption.
        let west = report_cell_showing(&s, "West");
        let err = s.execute("cell.set", json!({"cell": west, "input": "Westward"})).unwrap_err().to_string();
        assert!(err.contains("isn't supported yet"), "{layout}: {err}");
    }
}

#[test]
fn a_reports_cells_cant_be_overwritten_by_any_edit() {
    let mut s = sales();
    let report = region_report(&mut s);
    let value = report_cell_showing(&s, "415");
    let err = s.execute("cell.set", json!({"cell": value, "input": "1"})).unwrap_err().to_string();
    assert_eq!(err, crate::cmd::REPORT_CELLS);
    // Commands other than cell.set are refused by the same check, before anything is written.
    s.execute("cell.set", json!({"cell": "H1", "input": "x"})).unwrap();
    s.execute("edit.copy", json!({"range": "H1"})).unwrap();
    for (cmd, p) in [("range.fill", json!({"range": report, "input": "0"})), ("edit.paste", json!({"at": value}))] {
        let err = s.execute(cmd, p).unwrap_err().to_string();
        assert_eq!(err, crate::cmd::REPORT_CELLS, "{cmd}");
    }
    assert_eq!(text(&s, &value), "415");
    // Formats aren't contents, and a refresh rewrites the report from changed source data.
    s.execute("home.bold", json!({"range": report})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "200"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!(text(&s, &value), "515");
}

/// A value field whose source column is gone isn't shown; the captions after it still rename
/// their own field.
#[test]
fn a_value_caption_after_a_missing_field_renames_its_own_field() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": ["Units", "Sales"]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "Quantity"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    s.execute("pivot.refresh", json!({})).unwrap();
    let header = report_cell_showing(&s, "Sum of Sales");
    s.execute("cell.set", json!({"cell": header, "input": "Revenue"})).unwrap();
    assert_eq!((pt(&s).values[0].name.as_str(), pt(&s).values[1].name.as_str()), ("Sum of Units", "Revenue"));
}

/// Precision as displayed rounds constants; a report's values are its PivotTable's results, so
/// neither switching it on nor formatting a report cell under it changes them.
#[test]
fn precision_as_displayed_leaves_report_values_alone() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": [{"field": "Sales", "func": "average"}]})).unwrap();
    let west = report_cell_showing(&s, "71.25");
    s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
    s.execute("home.numberFormat", json!({"range": west, "code": "0"})).unwrap();
    assert_eq!(val(&s, &west), Value::Number(71.25));
}

/// A value field captioned "Sales " beside a "Sales" source field: GETPIVOTDATA reads each name
/// as its own field, whichever comes first.
#[test]
fn getpivotdata_tells_a_spaced_caption_from_the_source_field() {
    for values in [json!(["Sales", "Units"]), json!(["Units", "Sales"])] {
        let mut s = sales();
        s.execute("insert.pivotTable", json!({"rows": ["Region"], "values": values})).unwrap();
        let units = pt(&s).values.iter().position(|v| v.source_col == "Units").unwrap();
        s.execute("pivot.valueSettings", json!({"index": units, "name": "Sales "})).unwrap();
        let at = pt(&s).last_range.unwrap().start.a1();
        s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Sales ",{at},"Region","West")"#)})).unwrap();
        s.execute("cell.set", json!({"cell": "K2", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","West")"#)})).unwrap();
        assert_eq!((val(&s, "K1"), val(&s, "K2")), (Value::Number(27.0), Value::Number(285.0)), "{values}");
    }
}

/// Numbers whose labels differ from the number asked for ("1.00" for 1) are found by scanning;
/// the scan ranks names as the index does, so a "Sales " caption ahead of the Sales field's
/// "Sum of Sales" doesn't answer for "Sales".
#[test]
fn getpivotdata_numeric_items_rank_a_source_field_above_a_spaced_caption() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Key", "Units", "Sales"], [1, 3, 10], [2, 4, 20]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A2:A3", "code": "0.00"})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Key"], "values": ["Units", "Sales"]})).unwrap();
    s.execute("pivot.valueSettings", json!({"index": 0, "name": "Sales "})).unwrap();
    let at = pt(&s).last_range.unwrap().start.a1();
    s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Key",1)"#)})).unwrap();
    assert_eq!(val(&s, "K1"), Value::Number(10.0));
}

/// Value-field captions compare with GETPIVOTDATA's Unicode lowercase rule while keeping spaces
/// significant on both rename and add, so `COÛT` can't shadow source `Coût` while `Coût ` and a
/// lone space remain distinct captions.
#[test]
fn value_field_names_compare_unicode_case_and_keep_spaces() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Item", "Coût", "Units"], ["A", 100, 11]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("insert.pivotTable", json!({"rows": ["Item"], "values": ["Coût", "Units"]})).unwrap();

    let taken = s.execute("pivot.valueSettings", json!({"index": 1, "name": "COÛT"})).unwrap_err().to_string();
    assert!(taken.contains("already exists"), "{taken}");
    s.execute("pivot.valueSettings", json!({"index": 1, "name": "Coût "})).unwrap();
    let taken_caption = s.execute("pivot.valueSettings", json!({"index": 0, "name": "COÛT "})).unwrap_err().to_string();
    assert!(taken_caption.contains("already exists"), "{taken_caption}");

    let at = pt(&s).last_range.unwrap().start.a1();
    s.execute("cell.set", json!({"cell": "K1", "input": format!(r#"=GETPIVOTDATA("Coût",{at},"Item","A")"#)})).unwrap();
    s.execute("cell.set", json!({"cell": "K2", "input": format!(r#"=GETPIVOTDATA("Coût ",{at},"Item","A")"#)})).unwrap();
    assert_eq!((val(&s, "K1"), val(&s, "K2")), (Value::Number(100.0), Value::Number(11.0)));

    let add_taken = s.execute("pivot.addField", json!({"field": "Units", "area": "values", "name": "COÛT"})).unwrap_err().to_string();
    assert!(add_taken.contains("already exists"), "{add_taken}");
    s.execute("pivot.addField", json!({"field": "Units", "area": "values", "name": " "})).unwrap();
    assert_eq!(pt(&s).values[2].name, " ");
    s.execute("pivot.addField", json!({"field": "Units", "area": "values", "name": "Units "})).unwrap();
    assert_eq!(pt(&s).values[3].name, "Units ");
    s.execute("pivot.addField", json!({"field": "Units", "area": "values", "name": "COÛT "})).unwrap();
    assert_eq!(pt(&s).values[4].name, "COÛT 2");
}
