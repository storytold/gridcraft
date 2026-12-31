//! PivotTables: write → read round trips, package structure, hostile pivot parts.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Arc;

use gridcraft_core::date::serial_from_ymd;
use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::*;

use super::minimal;
use crate::pivot::cached_names;
use crate::xml;
use crate::{read_xlsx, write_xlsx};

fn at(a: &str) -> CellRef {
    CellRef::parse(a).unwrap()
}
fn rr(a: &str) -> RangeRef {
    RangeRef::parse(a).unwrap()
}

fn date(y: i64, m: i64, d: i64) -> f64 {
    serial_from_ymd(gridcraft_core::DateSystem::D1900, y, m, d).unwrap()
}

fn field(name: &str) -> PivotField {
    PivotField { source_col: name.into(), ..PivotField::default() }
}

/// Source data on "Data" (A1:F9, also table "SalesTbl" and defined name "SalesData"), three
/// PivotTables on "Report" with a few hand-written report cells.
fn workbook() -> Workbook {
    let mut wb = Workbook::new();
    let date_style = wb.styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new("m/d/yyyy"));
    let data = wb.sheet_mut(0).unwrap();
    data.name = "Data".into();
    let headers = ["Region", "Product", "Date", "Units", "Sales", "Channel"];
    for (c, h) in headers.iter().enumerate() {
        data.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*h)));
    }
    let rows: [(&str, &str, f64, f64, f64, &str); 8] = [
        ("East", "A", date(2024, 1, 5), 3.0, 30.5, "Online"),
        ("West", "B", date(2024, 2, 9), 5.0, 50.0, "Store"),
        ("East", "B", date(2024, 3, 1), 2.0, 20.0, "Online"),
        ("North", "C", date(2025, 4, 12), 7.0, 70.25, "Store"),
        ("west", "A", date(2025, 5, 30), 1.0, 10.0, "Online"),
        ("East", "C", date(2025, 6, 2), 4.0, 40.0, "Phone"),
        ("North", "A", date(2024, 7, 7), 6.0, 60.0, "Online"),
        ("West", "C", date(2025, 12, 31), 8.0, 80.0, "Store"),
    ];
    for (r, (a, b, d, u, s, ch)) in rows.iter().enumerate() {
        let r = r as u32 + 1;
        data.cells.set(CellRef::new(r, 0), Cell::value(Value::text(*a)));
        data.cells.set(CellRef::new(r, 1), Cell::value(Value::text(*b)));
        data.cells.set(CellRef::new(r, 2), Cell { value: Value::number(*d), formula: None, style: date_style, py: None });
        data.cells.set(CellRef::new(r, 3), Cell::value(Value::number(*u)));
        data.cells.set(CellRef::new(r, 4), Cell::value(Value::number(*s)));
        data.cells.set(CellRef::new(r, 5), Cell::value(Value::text(*ch)));
    }
    data.tables.push(Table {
        id: 1,
        name: "SalesTbl".into(),
        range: rr("A1:F9"),
        header_row: true,
        totals_row: false,
        columns: headers
            .iter()
            .map(|h| TableColumn {
                name: (*h).into(),
                totals: TotalsFn::None,
                totals_label: None,
                formula: None,
                unique_name: None,
                query_field_id: None,
                xml: None,
            })
            .collect(),
        style: "TableStyleMedium2".into(),
        banded_rows: true,
        banded_cols: false,
        first_col: false,
        last_col: false,
        filter_button: true,
        filter: vec![],
        table_type: None,
        connection_id: None,
        query_table: None,
    });
    wb.names_mut().push(DefinedName {
        name: "SalesData".into(),
        scope: None,
        formula: "Data!$A$1:$F$9".into(),
        comment: String::new(),
        hidden: false,
    });

    let mut report = Sheet::new("Report");
    // Pivot 1: tabular, page filter, custom and built-in value formats, collapsed item, Enable
    // show details off.
    let p1 = PivotTable {
        id: 1,
        name: "Sales by Region".into(),
        source: "Data!$A$1:$F$9".into(),
        anchor: at("A4"),
        rows: vec![PivotField {
            source_col: "Region".into(),
            sort: PivotSort::Desc,
            collapsed_items: vec!["East".into()],
            caption: Some("Area".into()),
            sort_by: Some("Sum of Sales".into()),
            sort_scope: vec![PivotScopeItem { source_col: "Product".into(), item: "B".into(), ..PivotScopeItem::default() }],
            item_captions: vec![("West".into(), "**West".into())],
            subtotal: Some(true),
            repeat_labels: true,
            number_format: Some("0.0".into()),
            ..PivotField::default()
        }],
        columns: vec![PivotField { sort: PivotSort::None, item_order: vec!["C".into(), "A".into(), "B".into()], ..field("Product") }],
        values: vec![
            PivotValue {
                source_col: "Sales".into(),
                func: PivotFunc::Sum,
                name: "Sum of Sales".into(),
                number_format: Some("#,##0.00".into()),
                ..PivotValue::default()
            },
            PivotValue {
                source_col: "Units".into(),
                func: PivotFunc::Count,
                name: "Count of Units".into(),
                number_format: Some("0.0\" u\"".into()),
                ..PivotValue::default()
            },
        ],
        filters: vec![PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Online".into()]) }],
        layout: PivotLayout::Tabular,
        enable_show_details: false,
        grand_totals_rows: false,
        grand_totals_cols: true,
        subtotals: false,
        subtotals_top: false,
        style: "PivotStyleMedium9".into(),
        show_headers: false,
        last_range: Some(rr("A2:H12")),
        row_header_caption: Some("Vehicle".into()),
        col_header_caption: Some("Type".into()),
        data_caption: Some("Data".into()),
        grand_total_caption: Some("Days".into()),
        empty_caption: Some("0".into()),
        show_values_row: false,
        classic_layout: true,
        calculated_fields: vec![],
        data_index: Default::default(),
        values_on_rows: false,
        values_position: None,
        cache_fields: vec![],
    };
    // Pivot 2: table source, date grouping on two levels, show-values-as, multi-select page
    // filter and a hidden-items filter on a column field.
    let p2 = PivotTable {
        id: 2,
        name: "Trend".into(),
        source: "SalesTbl".into(),
        anchor: at("K4"),
        rows: vec![
            PivotField {
                source_col: "Date".into(),
                date_group: PivotDateGroup::Years,
                sort: PivotSort::None,
                collapsed_items: vec!["2024".into()],
                ..PivotField::default()
            },
            PivotField { source_col: "Date".into(), date_group: PivotDateGroup::Months, sort: PivotSort::Asc, ..PivotField::default() },
        ],
        columns: vec![PivotField { sort: PivotSort::Desc, ..field("Product") }],
        values: vec![
            PivotValue {
                source_col: "Sales".into(),
                func: PivotFunc::Sum,
                name: "Share".into(),
                show_as: PivotShowAs::PercentOfGrandTotal,
                number_format: None,
            },
            PivotValue { source_col: "Sales".into(), func: PivotFunc::Max, name: "Rank".into(), show_as: PivotShowAs::Rank, number_format: None },
            PivotValue {
                source_col: "Sales".into(),
                func: PivotFunc::Average,
                name: "Running".into(),
                show_as: PivotShowAs::RunningTotal,
                number_format: None,
            },
            PivotValue {
                source_col: "Units".into(),
                func: PivotFunc::StdDevP,
                name: "Spread".into(),
                show_as: PivotShowAs::PercentOfColumnTotal,
                number_format: None,
            },
            PivotValue {
                source_col: "Units".into(),
                func: PivotFunc::VarP,
                name: "RowPct".into(),
                show_as: PivotShowAs::PercentOfRowTotal,
                number_format: None,
            },
        ],
        filters: vec![
            PivotFilter { source_col: "Region".into(), selected: Some(vec!["East".into(), "North".into()]) },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["A".into(), "B".into()]) },
        ],
        layout: PivotLayout::Outline,
        enable_show_details: true,
        grand_totals_rows: true,
        grand_totals_cols: false,
        subtotals: true,
        subtotals_top: true,
        style: "PivotStyleDark3".into(),
        show_headers: true,
        last_range: Some(rr("K2:Z30")),
        ..PivotTable::default()
    };
    // Pivot 3: defaults, defined-name source, compact.
    let p3 = PivotTable {
        id: 3,
        name: "PivotTable3".into(),
        source: "SalesData".into(),
        anchor: at("AB1"),
        rows: vec![field("Product")],
        values: vec![PivotValue { source_col: "Units".into(), func: PivotFunc::Product, name: "Product of Units".into(), ..PivotValue::default() }],
        filters: vec![PivotFilter { source_col: "Channel".into(), selected: None }],
        last_range: Some(rr("AB1:AC6")),
        ..PivotTable::default()
    };
    report.pivots = vec![p1, p2, p3];
    // Hand-written report cells (the engine's output stays plain cells).
    report.cells.set(at("A2"), Cell::value(Value::text("Channel")));
    report.cells.set(at("B2"), Cell::value(Value::text("Online")));
    report.cells.set(at("A5"), Cell::value(Value::text("East")));
    report.cells.set(at("B5"), Cell::value(Value::number(50.5)));
    wb.sheets.push(Arc::new(report));
    wb
}

fn unzip(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut m = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        m.insert(f.name().unwrap().to_string(), b);
    }
    m
}

#[test]
fn pivots_round_trip() {
    let wb = workbook();
    let bytes = write_xlsx(&wb).unwrap();
    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    let orig = &wb.sheet(1).unwrap().pivots;
    let read = &back.sheet(1).unwrap().pivots;
    assert_eq!(read.len(), 3);
    for (a, b) in orig.iter().zip(read.iter()) {
        assert_eq!(a, b, "pivot {} differs", a.name);
    }
    // Report cells stay as written.
    let s = back.sheet(1).unwrap();
    assert_eq!(s.value(at("B5")), Value::number(50.5));
    assert_eq!(s.value(at("A5")), Value::text("East"));
    // A second trip is stable.
    let (again, _) = read_xlsx(&write_xlsx(&back).unwrap()).unwrap();
    assert_eq!(&again.sheet(1).unwrap().pivots, read);
}

#[test]
fn pivot_package_structure() {
    let parts = unzip(&write_xlsx(&workbook()).unwrap());
    assert_pivot_content_types(&parts);
    assert_relationship_targets_exist(&parts);
    let cache_ids = assert_workbook_cache_relationships(&parts);
    assert_pivot_tables_reference_caches(&parts, &cache_ids);
    assert_sheet_pivot_relationships(&parts);
}

fn assert_pivot_content_types(parts: &HashMap<String, Vec<u8>>) {
    let ct = xml::parse(parts.get("[Content_Types].xml").unwrap()).unwrap();
    let overrides: HashMap<String, String> = ct
        .kids("Override")
        .map(|o| (o.attr("PartName").unwrap().trim_start_matches('/').to_string(), o.attr("ContentType").unwrap().to_string()))
        .collect();
    let defaults: HashSet<String> = ct.kids("Default").map(|d| d.attr("Extension").unwrap().to_string()).collect();
    for part in overrides.keys() {
        assert!(parts.contains_key(part), "override for missing part {part}");
    }
    for part in parts.keys().filter(|p| p.as_str() != "[Content_Types].xml") {
        let ext = part.rsplit('.').next().unwrap();
        assert!(overrides.contains_key(part) || defaults.contains(ext), "no content type for {part}");
    }
    let count = |content_type: &str| overrides.values().filter(|value| value.as_str() == content_type).count();
    assert_eq!(count(crate::pivot::CT_PIVOT_TABLE), 3);
    assert_eq!(count(crate::pivot::CT_PIVOT_CACHE_DEF), 3);
    assert_eq!(count(crate::pivot::CT_PIVOT_CACHE_REC), 3);
}

fn assert_relationship_targets_exist(parts: &HashMap<String, Vec<u8>>) {
    let mut kinds: Vec<String> = Vec::new();
    for (name, data) in parts.iter().filter(|(name, _)| name.ends_with(".rels")) {
        let dir = name.trim_end_matches(".rels").rsplit_once("/_rels/").map(|(d, _)| d).unwrap_or("");
        for relation in xml::parse(data).unwrap().kids("Relationship") {
            if relation.attr("TargetMode") == Some("External") {
                continue;
            }
            let target = crate::package::resolve(dir, relation.attr("Target").unwrap());
            assert!(parts.contains_key(&target), "{name} points at missing {target}");
            kinds.push(relation.attr("Type").unwrap().rsplit('/').next().unwrap().to_string());
        }
    }
    for kind in ["pivotTable", "pivotCacheDefinition", "pivotCacheRecords"] {
        assert!(kinds.iter().any(|found| found == kind), "no {kind} relationship");
    }
}

fn assert_workbook_cache_relationships(parts: &HashMap<String, Vec<u8>>) -> HashSet<String> {
    let workbook = xml::parse(parts.get("xl/workbook.xml").unwrap()).unwrap();
    let relationships = xml::parse(parts.get("xl/_rels/workbook.xml.rels").unwrap()).unwrap();
    let caches: Vec<&xml::El> = workbook.child("pivotCaches").unwrap().kids("pivotCache").collect();
    assert_eq!(caches.len(), 3);
    let mut ids = HashSet::new();
    for cache in &caches {
        assert!(ids.insert(cache.attr("cacheId").unwrap().to_string()));
        let rid = cache.attr("id").unwrap();
        let relation = relationships.kids("Relationship").find(|r| r.attr("Id") == Some(rid)).unwrap();
        assert!(relation.attr("Type").unwrap().ends_with("/pivotCacheDefinition"));
    }
    ids
}

fn assert_pivot_tables_reference_caches(parts: &HashMap<String, Vec<u8>>, ids: &HashSet<String>) {
    for table_number in 1..=3 {
        let table = xml::parse(parts.get(&format!("xl/pivotTables/pivotTable{table_number}.xml")).unwrap()).unwrap();
        assert!(ids.contains(table.attr("cacheId").unwrap()));
        let table_rels = xml::parse(parts.get(&format!("xl/pivotTables/_rels/pivotTable{table_number}.xml.rels")).unwrap()).unwrap();
        let cache_path = crate::package::resolve("xl/pivotTables", table_rels.kids("Relationship").next().unwrap().attr("Target").unwrap());
        let cache = xml::parse(parts.get(&cache_path).unwrap()).unwrap();
        assert_pivot_table_fields_match_cache(&table, &cache);
        assert_pivot_cache_records_match_fields(parts, &cache, &cache_path);
    }
}

fn assert_pivot_table_fields_match_cache(table: &xml::El, cache: &xml::El) {
    let cache_fields = cache.child("cacheFields").unwrap();
    let field_count = cache_fields.kids("cacheField").count();
    assert_eq!(table.child("pivotFields").unwrap().kids("pivotField").count(), field_count);
    assert_eq!(cache_fields.attr_u32("count"), Some(field_count as u32));
    for (field_index, pivot_field) in table.child("pivotFields").unwrap().kids("pivotField").enumerate() {
        let cache_field = cache_fields.kids("cacheField").nth(field_index).unwrap();
        let item_count = cache_field
            .path(&["fieldGroup", "groupItems"])
            .map(|items| items.children.len())
            .unwrap_or_else(|| cache_field.child("sharedItems").map(|items| items.children.len()).unwrap_or(0));
        if let Some(items) = pivot_field.child("items") {
            assert_eq!(items.attr_u32("count"), Some(items.children.len() as u32));
            for item in items.kids("item") {
                if let Some(item_index) = item.attr_u32("x") {
                    assert!((item_index as usize) < item_count, "item x={item_index} out of {item_count} in field {field_index}");
                }
            }
        }
    }
}

fn assert_pivot_cache_records_match_fields(parts: &HashMap<String, Vec<u8>>, cache: &xml::El, cache_path: &str) {
    let Some(rid) = cache.attr("id") else { return };
    let rels_path = cache_path.replace("pivotCache/", "pivotCache/_rels/") + ".rels";
    let cache_rels = xml::parse(parts.get(&rels_path).unwrap()).unwrap();
    let relation = cache_rels.kids("Relationship").find(|r| r.attr("Id") == Some(rid)).unwrap();
    let records_path = crate::package::resolve("xl/pivotCache", relation.attr("Target").unwrap());
    let records = xml::parse(parts.get(&records_path).unwrap()).unwrap();
    let database_fields = cache.child("cacheFields").unwrap().kids("cacheField").filter(|f| f.attr("databaseField") != Some("0")).count();
    assert_eq!(records.attr_u32("count"), cache.attr_u32("recordCount"));
    assert_eq!(records.kids("r").count(), 8);
    for record in records.kids("r") {
        assert_eq!(record.children.len(), database_fields);
    }
}

fn assert_sheet_pivot_relationships(parts: &HashMap<String, Vec<u8>>) {
    let sheet_rels = xml::parse(parts.get("xl/worksheets/_rels/sheet2.xml.rels").unwrap()).unwrap();
    assert_eq!(sheet_rels.kids("Relationship").filter(|r| r.attr("Type").unwrap().ends_with("/pivotTable")).count(), 3);
}

#[test]
fn pivot_xml_details() {
    let parts = unzip(&write_xlsx(&workbook()).unwrap());
    let t1 = String::from_utf8(parts.get("xl/pivotTables/pivotTable1.xml").unwrap().clone()).unwrap();
    assert!(
        t1.contains("<location ref=\"A4:H12\" firstHeaderRow=\"1\" firstDataRow=\"3\" firstDataCol=\"1\" rowPageCount=\"1\" colPageCount=\"1\"/>"),
        "{t1}"
    );
    assert!(t1.contains("<field x=\"-2\"/>"));
    // Sort by the values in the "B" column: Product's item B sits third in its `<items>`.
    assert!(
        t1.contains("<references count=\"2\"><reference field=\"4294967294\" count=\"1\" selected=\"0\"><x v=\"0\"/></reference><reference field=\"1\" count=\"1\" selected=\"0\"><x v=\"2\"/></reference></references>"),
        "{t1}"
    );
    assert!(t1.contains("subtotal=\"count\""));
    assert!(t1.contains("numFmtId=\"4\""));
    assert!(t1.contains("axis=\"axisPage\""));
    assert!(t1.contains("<pivotTableStyleInfo name=\"PivotStyleMedium9\""));
    let c1 = String::from_utf8(parts.get("xl/pivotCache/pivotCacheDefinition1.xml").unwrap().clone()).unwrap();
    assert!(c1.contains("<worksheetSource ref=\"A1:F9\" sheet=\"Data\"/>"), "{c1}");
    assert!(c1.contains("refreshOnLoad=\"1\""));
    let c2 = String::from_utf8(parts.get("xl/pivotCache/pivotCacheDefinition2.xml").unwrap().clone()).unwrap();
    assert!(c2.contains("<worksheetSource name=\"SalesTbl\"/>"));
    assert!(c2.contains("groupBy=\"years\"") && c2.contains("groupBy=\"months\""));
    let t2 = String::from_utf8(parts.get("xl/pivotTables/pivotTable2.xml").unwrap().clone()).unwrap();
    assert!(t2.contains("pivotShowAs=\"rankDescending\""));
    assert!(t2.contains("showDataAs=\"runTotal\""));
    // Pivot 1 has no Grand Total column (`colGrandTotals`), pivot 2 no Grand Total row
    // (`rowGrandTotals`).
    assert!(t1.contains(" colGrandTotals=\"0\"") && !t1.contains("rowGrandTotals"), "{t1}");
    assert!(t2.contains(" rowGrandTotals=\"0\"") && !t2.contains("colGrandTotals"), "{t2}");
    // The custom value format is registered in the styles part.
    let styles = String::from_utf8(parts.get("xl/styles.xml").unwrap().clone()).unwrap();
    assert!(styles.contains("formatCode=\"0.0&quot; u&quot;\""));
}

#[test]
fn unresolvable_pivot_source_is_skipped() {
    let mut wb = workbook();
    let s = wb.sheet_mut(1).unwrap();
    s.pivots[0].source = "Nowhere!A1:B2".into();
    s.pivots.truncate(1);
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(1).unwrap().pivots.is_empty());
}

#[test]
fn large_cache_is_written_without_records() {
    let mut wb = Workbook::new();
    let s = wb.sheet_mut(0).unwrap();
    s.cells.set(at("A1"), Cell::value(Value::text("K")));
    s.cells.set(at("B1"), Cell::value(Value::text("V")));
    s.cells.set(at("C1"), Cell::value(Value::text("W")));
    // 700,000 records x 3 fields is over the records limit.
    for r in 1..=700_000u32 {
        s.cells.set(CellRef::new(r, 1), Cell::value(Value::number(r as f64)));
        s.cells.set(CellRef::new(r, 2), Cell::value(Value::number(0.5)));
        s.cells.set(CellRef::new(r, 0), Cell::value(Value::number((r % 3) as f64)));
    }
    s.pivots.push(PivotTable {
        id: 1,
        source: "Sheet1!$A$1:$C$700001".into(),
        anchor: at("E1"),
        rows: vec![field("K")],
        values: vec![PivotValue { source_col: "V".into(), name: "Sum of V".into(), ..PivotValue::default() }],
        last_range: Some(rr("E1:F5")),
        ..PivotTable::default()
    });
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    assert!(!parts.keys().any(|k| k.contains("pivotCacheRecords")));
    let c = String::from_utf8(parts.get("xl/pivotCache/pivotCacheDefinition1.xml").unwrap().clone()).unwrap();
    assert!(c.contains("saveData=\"0\""));
    assert!(c.contains("<sharedItems containsSemiMixedTypes=\"0\" containsString=\"0\" containsNumber=\"1\" containsInteger=\"1\" minValue=\"0\" maxValue=\"2\" count=\"3\">"), "{}", &c[..c.len().min(2000)]);
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(0).unwrap().pivots.len(), 1);
}

/// #1447 item 1: Excel counts booleans and errors as strings in `<sharedItems>`; writing
/// `containsString="0"` for them makes a file Excel can't open.
#[test]
fn boolean_and_error_cache_flags_match_excel() {
    let mut wb = Workbook::new();
    let s = wb.sheet_mut(0).unwrap();
    let na = || Value::Error(gridcraft_core::CellError::NA);
    let cols: [(&str, [Value; 3]); 7] = [
        ("K", [Value::text("a"), Value::text("b"), Value::text("a")]),
        ("BoolOnly", [Value::Bool(true), Value::Bool(false), Value::Bool(true)]),
        ("NumBool", [Value::number(1.0), Value::Bool(true), Value::number(2.5)]),
        ("ErrOnly", [na(), na(), na()]),
        ("NumErr", [Value::number(1.0), na(), Value::number(3.0)]),
        ("TextBool", [Value::text("x"), Value::Bool(true), Value::text("y")]),
        ("BoolBlank", [Value::Bool(true), Value::Empty, Value::Bool(false)]),
    ];
    for (c, (h, vals)) in cols.iter().enumerate() {
        s.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*h)));
        for (r, v) in vals.iter().enumerate() {
            if !matches!(v, Value::Empty) {
                s.cells.set(CellRef::new(r as u32 + 1, c as u32), Cell::value(v.clone()));
            }
        }
    }
    s.pivots.push(PivotTable {
        id: 1,
        source: "Sheet1!$A$1:$G$4".into(),
        anchor: at("J1"),
        rows: vec![field("K")],
        values: vec![PivotValue { source_col: "NumBool".into(), name: "Sum of NumBool".into(), ..PivotValue::default() }],
        last_range: Some(rr("J1:K4")),
        ..PivotTable::default()
    });
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let c = String::from_utf8(parts.get("xl/pivotCache/pivotCacheDefinition1.xml").unwrap().clone()).unwrap();
    let start = |name: &str| -> String {
        let i = c.find(&format!("<cacheField name=\"{name}\"")).unwrap();
        let j = i + c[i..].find("<sharedItems").unwrap();
        let k = j + c[j..].find('>').unwrap();
        c[j..=k].trim_end_matches('>').trim_end_matches('/').to_string()
    };
    let flags = |name: &str| -> String {
        let t = start(name);
        // Drop the trailing count attribute, which depends on itemization.
        match t.find(" count=") {
            Some(i) => t[..i].to_string(),
            None => t,
        }
    };
    assert_eq!(flags("BoolOnly"), "<sharedItems");
    assert_eq!(flags("NumBool"), "<sharedItems containsMixedTypes=\"1\" containsNumber=\"1\" minValue=\"1\" maxValue=\"2.5\"");
    assert_eq!(flags("ErrOnly"), "<sharedItems");
    assert_eq!(flags("NumErr"), "<sharedItems containsMixedTypes=\"1\" containsNumber=\"1\" containsInteger=\"1\" minValue=\"1\" maxValue=\"3\"");
    assert_eq!(flags("TextBool"), "<sharedItems");
    assert_eq!(flags("BoolBlank"), "<sharedItems containsBlank=\"1\"");
    let (back, report) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(0).unwrap().pivots.len(), 1);
    assert!(!report.warnings.iter().any(|w| w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
}

const PT_RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#;
const PT_CACHE_RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#;

fn with_pivot(table: &str, cache: Option<&str>) -> Vec<u8> {
    let mut extra: Vec<(&str, &str)> = vec![
        ("xl/worksheets/_rels/sheet1.xml.rels", PT_RELS),
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", PT_CACHE_RELS),
    ];
    if let Some(c) = cache {
        extra.push(("xl/pivotCache/pivotCacheDefinition1.xml", c));
    }
    minimal("<sheetData/>", &extra, "", "")
}

const GOOD_CACHE: &str = r#"<pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="worksheet"><worksheetSource ref="A1:B3"/></cacheSource><cacheFields count="2"><cacheField name="K"><sharedItems><s v="x"/><n v="2"/><m/><b v="1"/><d v="2024-01-01T00:00:00"/></sharedItems></cacheField><cacheField name="V"><sharedItems/><fieldGroup base="0"><rangePr startNum="0" endNum="10" groupInterval="5"/><groupItems><s v="0-4"/></groupItems></fieldGroup></cacheField></cacheFields></pivotCacheDefinition>"#;

#[test]
fn hostile_pivot_parts_warn_not_panic() {
    let tables = [
        "garbage <<<",
        r#"<notAPivot/>"#,
        r#"<pivotTableDefinition name="P" cacheId="1"/>"#,
        r#"<pivotTableDefinition name="P" cacheId="1"><location ref="nonsense"/></pivotTableDefinition>"#,
        r#"<pivotTableDefinition name="" cacheId="9"><location ref="$D$3:$F$9"/><pivotFields count="1"><pivotField axis="axisRow" sortType="descending"><items><item x="99" h="1" sd="0"/><item x="-4"/><item t="default"/></items></pivotField></pivotFields><rowFields><field x="0"/><field x="4294967295"/><field x="-2"/><field x="77"/></rowFields><colFields><field x="1"/></colFields><pageFields><pageField fld="0" item="9999"/><pageField fld="-1"/><pageField fld="55"/></pageFields><dataFields><dataField fld="1" subtotal="bogus" showDataAs="index" numFmtId="99999"/><dataField fld="12"/><dataField name="E" fld="0"><extLst><ext><dataField pivotShowAs="percentOfParent"/></ext></extLst></dataField></dataFields></pivotTableDefinition>"#,
    ];
    let caches = [
        None,
        Some("garbage"),
        Some(r#"<pivotCacheDefinition><cacheSource type="external"/></pivotCacheDefinition>"#),
        Some(r#"<pivotCacheDefinition><cacheSource type="worksheet"><worksheetSource ref="zz"/></cacheSource></pivotCacheDefinition>"#),
        Some(r#"<pivotCacheDefinition><cacheSource type="worksheet"><worksheetSource ref="A1:B2"/></cacheSource></pivotCacheDefinition>"#),
        Some(r#"<somethingElse/>"#),
        Some(GOOD_CACHE),
    ];
    for t in &tables {
        for c in &caches {
            let bytes = with_pivot(t, *c);
            let (wb, report) = read_xlsx(&bytes).unwrap();
            let pivots = &wb.sheet(0).unwrap().pivots;
            if pivots.is_empty() {
                assert!(!report.warnings.is_empty(), "no warning for table {t} / cache {c:?}");
            }
        }
    }
    // The fully hostile table against a good cache still yields a pivot, with warnings.
    let (wb, report) = read_xlsx(&with_pivot(tables[4], Some(GOOD_CACHE))).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!(pt.anchor, at("D3"));
    assert_eq!(pt.source, "Data!$A$1:$B$3");
    assert_eq!(pt.rows.len(), 1);
    assert_eq!(pt.rows[0].sort, PivotSort::Desc);
    assert!(pt.values.iter().any(|v| v.func == PivotFunc::Sum && v.source_col == "V"));
    assert!(report.warnings.iter().any(|w| w.contains("bogus")), "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|w| w.contains("grouping")), "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|w| w.contains("index")), "{:?}", report.warnings);
}

/// #2159: a field repeated on the axes or as a page field is used once (each use walks the
/// field's items and copied its labels), and the lists are capped.
#[test]
fn repeated_pivot_fields_are_used_once() {
    let items: String = (0..2_000).map(|_| r#"<item x="0" sd="0"/>"#).collect();
    let rows = r#"<field x="0"/>"#.repeat(20_000);
    let pages = r#"<pageField fld="0"/>"#.repeat(20_000);
    let table = format!(
        r#"<pivotTableDefinition name="P" cacheId="1"><location ref="D5:F9"/><pivotFields count="1"><pivotField axis="axisRow"><items>{items}</items></pivotField></pivotFields><rowFields>{rows}<field x="-2"/></rowFields><colFields>{rows}</colFields><pageFields>{pages}</pageFields></pivotTableDefinition>"#
    );
    let (wb, report) = read_xlsx(&with_pivot(&table, Some(GOOD_CACHE))).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!(pt.rows.len(), 1, "{:?}", report.warnings);
    assert!(pt.columns.is_empty());
    assert_eq!(pt.rows[0].collapsed_items.len(), 2_000);
    assert_eq!(pt.filters.iter().filter(|f| f.source_col == "K").count(), 1);
    // One page field: the table's range starts two rows above its location.
    assert_eq!(pt.last_range, Some(rr("D3:F9")));
}

/// #2159: a field list cut at the 16,384-entry cap is reported, so an incomplete PivotTable can be
/// told apart from a complete one.
#[test]
fn capped_pivot_field_lists_warn() {
    let fields = r#"<pivotField/>"#.repeat(16_385);
    let table = format!(
        r#"<pivotTableDefinition name="P" cacheId="1"><location ref="D5:F9"/><pivotFields count="16385">{fields}</pivotFields></pivotTableDefinition>"#
    );
    let (_, report) = read_xlsx(&with_pivot(&table, Some(GOOD_CACHE))).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("field lists past 16384 entries")), "{:?}", report.warnings);
    let table = r#"<pivotTableDefinition name="P" cacheId="1"><location ref="D5:F9"/><pivotFields count="1"><pivotField/></pivotFields></pivotTableDefinition>"#;
    let (_, report) = read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("field lists past")), "{:?}", report.warnings);
}

/// #2159: a cache cut at 16,384 fields is reported too, as the table field lists are.
#[test]
fn capped_cache_fields_warn() {
    let fields = r#"<cacheField name="F"><sharedItems/></cacheField>"#.repeat(16_385);
    let cache = format!(
        r#"<pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="worksheet"><worksheetSource ref="A1:B3"/></cacheSource><cacheFields count="16385">{fields}</cacheFields></pivotCacheDefinition>"#
    );
    let table = r#"<pivotTableDefinition name="P" cacheId="1"><location ref="D5:F9"/><pivotFields count="1"><pivotField/></pivotFields></pivotTableDefinition>"#;
    let (_, report) = read_xlsx(&with_pivot(table, Some(&cache))).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("cache fields past 16384")), "{:?}", report.warnings);
    let (_, report) = read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("cache fields past")), "{:?}", report.warnings);
}

/// #2159: axis filters and calculated fields are deduplicated through a set of lower-cased names;
/// the first of names equal but for case still wins, as with the scan it replaced.
#[test]
fn axis_filters_and_calculated_fields_dedupe_ignoring_case() {
    let cache = r#"<pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="worksheet"><worksheetSource ref="A1:B3"/></cacheSource><cacheFields count="4"><cacheField name="K"><sharedItems><s v="a"/><s v="b"/></sharedItems></cacheField><cacheField name="k"><sharedItems><s v="a"/><s v="b"/></sharedItems></cacheField><cacheField name="Price" formula="1" databaseField="0"/><cacheField name="PRICE" formula="2" databaseField="0"/></cacheFields></pivotCacheDefinition>"#;
    let table = r#"<pivotTableDefinition name="P" cacheId="1"><location ref="D5:F9"/><pivotFields count="2"><pivotField axis="axisRow"><items><item x="0"/><item x="1" h="1"/></items></pivotField><pivotField axis="axisCol"><items><item x="0" h="1"/><item x="1"/></items></pivotField></pivotFields><rowFields><field x="0"/></rowFields><colFields><field x="1"/></colFields></pivotTableDefinition>"#;
    let (wb, report) = read_xlsx(&with_pivot(table, Some(cache))).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!((pt.rows.len(), pt.columns.len()), (1, 1), "{:?}", report.warnings);
    assert_eq!(pt.filters, vec![PivotFilter { source_col: "K".into(), selected: Some(vec!["a".into()]) }]);
    assert_eq!(pt.calculated_fields, vec![PivotCalcField { name: "Price".into(), formula: "=1".into() }]);
}

#[test]
fn cache_found_by_workbook_cache_id() {
    let rels_extra = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/>"#;
    let table = r#"<pivotTableDefinition name="ById" cacheId="7"><location ref="C1:D4"/><pivotFields><pivotField axis="axisRow"><items><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields><field x="0"/></rowFields><dataFields><dataField name="Total" fld="1" subtotal="average"/></dataFields></pivotTableDefinition>"#;
    let bytes = minimal(
        "<sheetData/>",
        &[
            ("xl/worksheets/_rels/sheet1.xml.rels", PT_RELS),
            ("xl/pivotTables/pivotTable1.xml", table),
            ("xl/pivotCache/pivotCacheDefinition1.xml", GOOD_CACHE),
        ],
        rels_extra,
        "",
    );
    // `minimal` puts wb_extra before <sheets>; pivotCaches belongs after, but readers locate it by name.
    let bytes2 = {
        let mut parts = unzip(&bytes);
        let wbx = String::from_utf8(parts.remove("xl/workbook.xml").unwrap()).unwrap();
        let wbx = wbx.replace("</workbook>", r#"<pivotCaches><pivotCache cacheId="7" r:id="rId9"/></pivotCaches></workbook>"#);
        let mut list: Vec<(String, Vec<u8>)> = parts.into_iter().collect();
        list.push(("xl/workbook.xml".into(), wbx.into_bytes()));
        let refs: Vec<(&str, &[u8])> = list.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        super::make_zip(&refs)
    };
    let (wb, report) = read_xlsx(&bytes2).unwrap();
    let pts = &wb.sheet(0).unwrap().pivots;
    assert_eq!(pts.len(), 1, "{:?}", report.warnings);
    assert_eq!(pts[0].name, "ById");
    assert_eq!(pts[0].values[0].func, PivotFunc::Average);
    assert_eq!(pts[0].rows[0].source_col, "K");
}

#[test]
fn calculated_fields_round_trip() {
    let mut wb = workbook();
    {
        let p = wb.sheet_mut(1).unwrap().pivots.get_mut(0).unwrap();
        p.calculated_fields.push(PivotCalcField { name: "Price".into(), formula: "=Sales/Units".into() });
        p.calculated_fields.push(PivotCalcField { name: "Unit Bonus".into(), formula: "='Price'*0.1".into() });
        p.values.push(PivotValue { source_col: "Price".into(), name: "Sum of Price".into(), ..PivotValue::default() });
    }
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let c1 = String::from_utf8(parts.get("xl/pivotCache/pivotCacheDefinition1.xml").unwrap().clone()).unwrap();
    assert!(c1.contains("<cacheField name=\"Price\" numFmtId=\"0\" formula=\"Sales/Units\" databaseField=\"0\">"), "{c1}");
    assert!(c1.contains("formula=\"&apos;Price&apos;*0.1\"") || c1.contains("formula=\"'Price'*0.1\""), "{c1}");
    let t1 = String::from_utf8(parts.get("xl/pivotTables/pivotTable1.xml").unwrap().clone()).unwrap();
    assert!(t1.contains("<dataField name=\"Sum of Price\" fld=\"6\""), "{t1}");
    assert!(t1.contains("dataField=\"1\" dragToRow=\"0\""), "{t1}");
    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    let orig = &wb.sheet(1).unwrap().pivots;
    let read = &back.sheet(1).unwrap().pivots;
    for (a, b) in orig.iter().zip(read.iter()) {
        assert_eq!(a, b, "pivot {} differs", a.name);
    }
}

/// The `x` attributes of an axis list (`rowFields`/`colFields`) in a pivotTable part.
fn axis_xs(table: &str, tag: &str) -> Vec<i64> {
    let Some(start) = table.find(&format!("<{tag} ")) else { return vec![] };
    let end = table[start..].find(&format!("</{tag}>")).map_or(table.len(), |e| start + e);
    table[start..end].split("<field x=\"").skip(1).filter_map(|s| s.split('"').next()?.parse().ok()).collect()
}

#[test]
fn values_on_rows_round_trip() {
    let mut wb = workbook();
    {
        let p = wb.sheet_mut(1).unwrap().pivots.get_mut(1).unwrap();
        p.values_on_rows = true;
        p.values_position = Some(1);
    }
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let t2 = String::from_utf8(parts.get("xl/pivotTables/pivotTable2.xml").unwrap().clone()).unwrap();
    assert!(t2.contains(" dataOnRows=\"1\""), "{t2}");
    // Σ Values (-2) between the two row fields; Columns keep only Product.
    let rows = axis_xs(&t2, "rowFields");
    assert_eq!(rows.len(), 3, "{t2}");
    assert_eq!(rows[1], -2, "{t2}");
    assert!(!axis_xs(&t2, "colFields").contains(&-2), "{t2}");
    assert!(t2.contains("firstDataRow=\"2\" firstDataCol=\"3\""), "{t2}");
    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    assert_eq!(back.sheet(1).unwrap().pivots, wb.sheet(1).unwrap().pivots);

    // After the last row field.
    wb.sheet_mut(1).unwrap().pivots[1].values_position = None;
    let bytes = write_xlsx(&wb).unwrap();
    let t2 = String::from_utf8(unzip(&bytes).get("xl/pivotTables/pivotTable2.xml").unwrap().clone()).unwrap();
    assert_eq!(axis_xs(&t2, "rowFields").last(), Some(&-2), "{t2}");
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(1).unwrap().pivots, wb.sheet(1).unwrap().pivots);

    // Σ Values in Columns is written after the last column field, its only place in the layout.
    {
        let p = wb.sheet_mut(1).unwrap().pivots.get_mut(1).unwrap();
        p.values_on_rows = false;
        p.values_position = Some(0);
    }
    let bytes = write_xlsx(&wb).unwrap();
    let t2 = String::from_utf8(unzip(&bytes).get("xl/pivotTables/pivotTable2.xml").unwrap().clone()).unwrap();
    assert!(!t2.contains("dataOnRows"), "{t2}");
    assert_eq!(axis_xs(&t2, "colFields").last(), Some(&-2), "{t2}");
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(1).unwrap().pivots[1].values_position, None);
}

#[test]
fn values_ahead_of_column_fields_read_last() {
    let table = r#"<pivotTableDefinition name="ValuesFirst" cacheId="1"><location ref="C1:F4"/><pivotFields><pivotField axis="axisCol"><items><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><colFields count="2"><field x="-2"/><field x="0"/></colFields><dataFields><dataField name="Sum of V" fld="1"/><dataField name="Count of V" fld="1" subtotal="count"/></dataFields></pivotTableDefinition>"#;
    let (wb, _) = read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap();
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert_eq!((pt.columns.len(), pt.values.len()), (1, 2));
    assert!(!pt.values_on_rows);
    assert_eq!(pt.values_position, None);
}

// As Excel saves them: `rowGrandTotals="0"` drops the Grand Total row under the report (leaving
// Excel's "On for Rows Only"), `colGrandTotals="0"` the Grand Total column at its right ("On for
// Columns Only"). LibreOffice's Pivot2_Row_Subtotals.xlsx (`rowGrandTotals="0"`) shows no Grand
// Total row; ClosedXML's TemplateWithTableSourcePivotTables.xlsx pivotTable5 (`colGrandTotals="0"`,
// row and column fields) shows a Grand Total row and no Grand Total column.
#[test]
fn grand_totals_read_in_excel_direction() {
    let table = |attr: &str| {
        format!(
            r#"<pivotTableDefinition name="GT" cacheId="1" {attr}><location ref="C1:F4"/><pivotFields><pivotField axis="axisRow"><items><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields><field x="0"/></rowFields><dataFields><dataField name="Sum of V" fld="1"/></dataFields></pivotTableDefinition>"#
        )
    };
    for (attr, rows, cols) in [("rowGrandTotals=\"0\"", true, false), ("colGrandTotals=\"0\"", false, true), ("", true, true)] {
        let (wb, _) = read_xlsx(&with_pivot(&table(attr), Some(GOOD_CACHE))).unwrap();
        let pt = &wb.sheet(0).unwrap().pivots[0];
        assert_eq!((pt.grand_totals_rows, pt.grand_totals_cols), (rows, cols), "{attr}");
    }
}

// `enableDrill="0"` is PivotTable Options › Data › Enable show details turned off; without the
// attribute the option is on.
#[test]
fn enable_show_details_reads_and_writes_enable_drill() {
    let table = |attr: &str| {
        format!(
            r#"<pivotTableDefinition name="Drill" cacheId="1" {attr}><location ref="C1:F4"/><pivotFields><pivotField axis="axisRow"><items><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields><field x="0"/></rowFields><dataFields><dataField name="Sum of V" fld="1"/></dataFields></pivotTableDefinition>"#
        )
    };
    for (attr, on) in [("enableDrill=\"0\"", false), ("enableDrill=\"1\"", true), ("", true)] {
        let (wb, _) = read_xlsx(&with_pivot(&table(attr), Some(GOOD_CACHE))).unwrap();
        assert_eq!(wb.sheet(0).unwrap().pivots[0].enable_show_details, on, "{attr}");
        let parts = unzip(&write_xlsx(&wb).unwrap());
        let written = String::from_utf8(parts.get("xl/pivotTables/pivotTable1.xml").unwrap().clone()).unwrap();
        assert_eq!(written.contains(" enableDrill=\"0\""), !on, "{attr}: {written}");
    }
}

#[test]
fn data_on_rows_with_one_value_field_reads_without_warning() {
    let table = r#"<pivotTableDefinition name="OneValue" cacheId="1" dataOnRows="1"><location ref="C1:D4"/><pivotFields><pivotField axis="axisRow"><items><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields><field x="0"/></rowFields><dataFields><dataField name="Total" fld="1"/></dataFields></pivotTableDefinition>"#;
    let (wb, report) = read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap();
    assert!(report.warnings.iter().all(|w| !w.contains("values on rows")), "{:?}", report.warnings);
    let pt = &wb.sheet(0).unwrap().pivots[0];
    assert!(pt.values_on_rows);
    assert_eq!(pt.values_position, None);
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(0).unwrap().pivots[0].values_on_rows);
}

#[test]
fn manual_order_in_cache_order_is_kept() {
    // Not auto-sorted, items written in cache order: the order is still the file's, so a
    // refresh over reordered source rows keeps it.
    let mut wb = workbook();
    wb.sheet_mut(1).unwrap().pivots[0].columns[0].item_order.clear();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(back.sheet(1).unwrap().pivots[0].columns[0].item_order, ["A", "B", "C"]);
}

#[test]
fn early_dates_in_caches_count_real_days() {
    // Excel writes serial 1 as 1899-12-31 (ISO dates count days from 1899-12-30), not as the
    // 1900 calendar's 1900-01-01, which it reads as serial 2.
    let mut wb = workbook();
    let date_style = wb.sheet(0).unwrap().cells.get(at("C2")).unwrap().style;
    wb.sheet_mut(0).unwrap().cells.set(at("C2"), Cell { value: Value::number(1.5), formula: None, style: date_style, py: None });
    let parts = unzip(&write_xlsx(&wb).unwrap());
    let caches: String =
        parts.iter().filter(|(k, _)| k.contains("pivotCacheDefinition")).map(|(_, v)| String::from_utf8_lossy(v).into_owned()).collect();
    assert!(caches.contains("minDate=\"1899-12-31T12:00:00\"") && caches.contains("startDate=\"1899-12-31T00:00:00\""), "{caches}");
    assert!(!caches.contains("1900-01-01T"), "{caches}");
}

#[test]
fn location_without_field_headers_has_no_values_row() {
    let mut wb = workbook();
    {
        let p = &mut wb.sheet_mut(1).unwrap().pivots[2];
        p.values.push(PivotValue { source_col: "Sales".into(), name: "Sum of Sales".into(), ..PivotValue::default() });
        p.layout = PivotLayout::Outline;
        p.show_headers = false;
    }
    let parts = unzip(&write_xlsx(&wb).unwrap());
    let t3 = String::from_utf8(parts.get("xl/pivotTables/pivotTable3.xml").unwrap().clone()).unwrap();
    assert!(t3.contains("firstHeaderRow=\"1\" firstDataRow=\"1\""), "{t3}");
    wb.sheet_mut(1).unwrap().pivots[2].show_headers = true;
    let parts = unzip(&write_xlsx(&wb).unwrap());
    let t3 = String::from_utf8(parts.get("xl/pivotTables/pivotTable3.xml").unwrap().clone()).unwrap();
    assert!(t3.contains("firstHeaderRow=\"1\" firstDataRow=\"2\""), "{t3}");
    {
        let p = &mut wb.sheet_mut(1).unwrap().pivots[2];
        p.values.push(PivotValue { source_col: "Sales".into(), name: "Sum of Sales".into(), ..PivotValue::default() });
        p.show_values_row = false;
    }
    let parts = unzip(&write_xlsx(&wb).unwrap());
    let t3 = String::from_utf8(parts.get("xl/pivotTables/pivotTable3.xml").unwrap().clone()).unwrap();
    assert!(t3.contains("firstHeaderRow=\"0\""), "{t3}");
    assert!(t3.contains("<x14:pivotTableDefinition hideValuesRow=\"1\"/>"), "{t3}");
}

const SIMPLE_TABLE: &str = r#"<pivotTableDefinition name="Sales"><location ref="C1:D4"/><pivotFields><pivotField axis="axisRow"><items><item x="0"/><item t="default"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields><field x="0"/></rowFields><dataFields><dataField name="Total" fld="1"/></dataFields></pivotTableDefinition>"#;
const CACHE_PART: &str = "xl/pivotCache/pivotCacheDefinition1.xml";

/// Rewrites the uncompressed size a zip's central directory declares for `name`.
fn declare_size(mut zip: Vec<u8>, name: &str, size: u32) -> Vec<u8> {
    let at = (0..zip.len().saturating_sub(46))
        .find(|&i| {
            zip[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] && {
                let len = u16::from_le_bytes([zip[i + 28], zip[i + 29]]) as usize;
                zip.get(i + 46..i + 46 + len) == Some(name.as_bytes())
            }
        })
        .unwrap();
    zip[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
    zip
}

#[test]
fn unreadable_pivot_cache_warns() {
    // Control: a readable cache gives a PivotTable and no cache warning.
    let (wb, report) = read_xlsx(&with_pivot(SIMPLE_TABLE, Some(GOOD_CACHE))).unwrap();
    assert_eq!(wb.sheet(0).unwrap().pivots.len(), 1, "{:?}", report.warnings);
    assert!(!report.warnings.iter().any(|w| w.contains("PivotTable's cache")), "{:?}", report.warnings);
    // Malformed and missing caches: the workbook opens and the lost PivotTable is reported.
    let lost = format!("a PivotTable's cache {CACHE_PART} is missing or could not be read; kept as plain cells");
    for cache in [Some("garbage <<<"), None] {
        let (wb, report) = read_xlsx(&with_pivot(SIMPLE_TABLE, cache)).unwrap();
        assert!(wb.sheet(0).unwrap().pivots.is_empty());
        assert!(report.warnings.contains(&lost), "{cache:?}: {:?}", report.warnings);
    }
}

#[test]
fn oversized_pivot_cache_warns() {
    // The cache declares more than the per-part limit, so it is refused before it inflates.
    let declared = u32::try_from(crate::package::MAX_PART + 1).unwrap();
    let bytes = declare_size(with_pivot(SIMPLE_TABLE, Some(GOOD_CACHE)), CACHE_PART, declared);
    let (wb, report) = read_xlsx(&bytes).unwrap();
    assert_eq!(wb.sheet(0).unwrap().name, "Data");
    assert!(wb.sheet(0).unwrap().pivots.is_empty());
    let limit = crate::package::MAX_PART;
    let lost = format!("a PivotTable's cache is too large to read ({CACHE_PART} expands to more than {limit} bytes); kept as plain cells");
    assert!(report.warnings.contains(&lost), "{:?}", report.warnings);
}

/// A one-sheet-of-data workbook with a pivot on "Report": `columns` are the source columns
/// (header, values), `pt` the pivot built on `Data!A1:<last>`.
fn small_pivot(columns: &[(&str, Vec<Value>)], pt: impl FnOnce(&mut PivotTable)) -> HashMap<String, String> {
    let mut wb = Workbook::new();
    let data = wb.sheet_mut(0).unwrap();
    data.name = "Data".into();
    let mut rows = 0;
    for (c, (h, vals)) in columns.iter().enumerate() {
        data.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*h)));
        for (r, v) in vals.iter().enumerate() {
            if *v != Value::Empty {
                data.cells.set(CellRef::new(r as u32 + 1, c as u32), Cell::value(v.clone()));
            }
        }
        rows = rows.max(vals.len());
    }
    let last = format!("{}{}", gridcraft_core::col_to_letters(columns.len() as u32 - 1), rows + 1);
    let mut table = PivotTable { id: 1, name: "PT".into(), source: format!("Data!$A$1:{last}"), anchor: at("A3"), ..PivotTable::default() };
    pt(&mut table);
    let mut report = Sheet::new("Report");
    report.pivots = vec![table];
    wb.sheets.push(Arc::new(report));
    unzip(&write_xlsx(&wb).unwrap()).into_iter().map(|(k, v)| (k, String::from_utf8_lossy(&v).into_owned())).collect()
}

/// #1447: two value fields and no column field: Excel 365 adds a `Values` row unless told not to.
#[test]
fn two_value_fields_without_columns_hide_the_values_row() {
    let cols = [
        ("Region", vec![Value::text("East"), Value::text("West"), Value::text("East")]),
        ("Sales", vec![Value::number(10.0), Value::number(20.0), Value::number(5.0)]),
        ("Qty", vec![Value::number(1.0), Value::number(2.0), Value::number(3.0)]),
    ];
    let value = |c: &str| PivotValue { source_col: c.into(), name: format!("Sum of {c}"), ..PivotValue::default() };
    let two = small_pivot(&cols, |p| {
        p.rows = vec![field("Region")];
        p.values = vec![value("Sales"), value("Qty")];
    });
    let t = &two["xl/pivotTables/pivotTable1.xml"];
    assert!(t.contains("firstHeaderRow=\"0\" firstDataRow=\"1\""), "{t}");
    assert!(!t.contains("hideValuesRow"), "{t}");
    let one = small_pivot(&cols, |p| {
        p.rows = vec![field("Region")];
        p.values = vec![value("Sales")];
    });
    let t = &one["xl/pivotTables/pivotTable1.xml"];
    assert!(t.contains("firstHeaderRow=\"1\""), "{t}");
    assert!(!t.contains("hideValuesRow"), "{t}");

    let mut wb = workbook();
    let p = &mut wb.sheet_mut(1).unwrap().pivots[2];
    p.filters.clear();
    p.layout = PivotLayout::Outline;
    p.show_headers = true;
    p.show_values_row = true;
    p.values.push(value("Sales"));
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(1).unwrap().pivots[2].show_values_row);
}

/// The "Trend" pivot of [`workbook`] with `values` as its value fields, written; returns the file
/// and its PivotTable and cache parts.
fn trend_with(values: impl FnOnce(&PivotValue) -> Vec<PivotValue>) -> (Vec<u8>, String, String) {
    let mut wb = workbook();
    let pivot = wb.sheet_mut(1).unwrap().pivots.iter_mut().find(|p| p.name == "Trend").unwrap();
    pivot.values = values(&pivot.values[0]);
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let (path, table) = parts
        .iter()
        .filter(|(path, _)| path.starts_with("xl/pivotTables/pivotTable"))
        .map(|(path, xml)| (path.clone(), String::from_utf8_lossy(xml).into_owned()))
        .find(|(_, xml)| xml.contains("name=\"Trend\""))
        .unwrap();
    let n = path.trim_start_matches("xl/pivotTables/pivotTable").trim_end_matches(".xml");
    let cache_part = format!("xl/pivotCache/pivotCacheDefinition{n}.xml");
    let rels = String::from_utf8_lossy(&parts[&format!("xl/pivotTables/_rels/pivotTable{n}.xml.rels")]).into_owned();
    assert!(rels.contains(&format!("../pivotCache/pivotCacheDefinition{n}.xml")), "{rels}");
    let cache = String::from_utf8_lossy(&parts[&cache_part]).into_owned();
    (bytes, table, cache)
}

fn trend_values(bytes: &[u8]) -> Vec<PivotValue> {
    let (back, report) = read_xlsx(bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    back.sheet(1).unwrap().pivots.iter().find(|p| p.name == "Trend").unwrap().values.clone()
}

const GC_DISTINCT: &str = "<ext uri=\"{80B1AD42-0C9F-45FF-B109-D57FB0F4F0B4}\" xmlns:gc=\"https://github.com/storytold/gridcraft/ns/pivot/2026\"><gc:summary func=\"distinctCount\"/></ext>";

#[test]
fn distinct_count_round_trips_through_a_gridcraft_extension() {
    // The file format's subtotal list has no distinct count: the field is written as Count, which
    // other readers use, with a GridCraft marker that brings Distinct Count back on open.
    let (bytes, table, cache) =
        trend_with(|v| vec![PivotValue { func: PivotFunc::DistinctCount, name: "Distinct Count of Sales".into(), ..v.clone() }]);
    assert!(table.contains("<dataField name=\"Distinct Count of Sales\" fld=\"4\" subtotal=\"count\""), "{table}");
    assert!(table.contains(&format!("<extLst>{GC_DISTINCT}</extLst></dataField>")), "{table}");
    // A refresh on open would recompute it as Count in Excel, over the values on the sheet.
    assert!(!cache.contains("refreshOnLoad"), "{cache}");
    let values = trend_values(&bytes);
    assert_eq!((values[0].func, values[0].name.as_str()), (PivotFunc::DistinctCount, "Distinct Count of Sales"));
}

#[test]
fn rank_and_distinct_count_write_one_extension_each() {
    let (bytes, table, _) = trend_with(|v| {
        vec![PivotValue { func: PivotFunc::DistinctCount, show_as: PivotShowAs::Rank, name: "Rank of Distinct Sales".into(), ..v.clone() }]
    });
    let rank = "<ext uri=\"{E15A36E0-9728-4e99-A89B-3F7291B0FE68}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:dataField pivotShowAs=\"rankDescending\"/></ext>";
    assert!(table.contains(&format!("<extLst>{rank}{GC_DISTINCT}</extLst></dataField>")), "{table}");
    let values = trend_values(&bytes);
    assert_eq!((values[0].func, values[0].show_as), (PivotFunc::DistinctCount, PivotShowAs::Rank));
}

#[test]
fn count_without_the_gridcraft_extension_reads_as_count() {
    // Plain `subtotal="count"`, as Excel writes it, stays Count; so does a stale marker on a field
    // whose function was changed to something else.
    let (bytes, table, cache) = trend_with(|v| vec![PivotValue { func: PivotFunc::Count, name: "Count of Sales".into(), ..v.clone() }]);
    assert!(!table.contains("extLst"), "{table}");
    assert!(cache.contains("refreshOnLoad=\"1\""), "{cache}");
    assert_eq!(trend_values(&bytes)[0].func, PivotFunc::Count);
    let marked = |subtotal: &str| {
        format!(
            r#"<pivotTableDefinition name="P" cacheId="1"><location ref="C1:D4"/><pivotFields><pivotField/><pivotField dataField="1"/></pivotFields><dataFields><dataField name="V" fld="1"{subtotal}><extLst>{GC_DISTINCT}</extLst></dataField></dataFields></pivotTableDefinition>"#
        )
    };
    let func = |table: &str| read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap().0.sheet(0).unwrap().pivots[0].values[0].func;
    assert_eq!(func(&marked(" subtotal=\"count\"")), PivotFunc::DistinctCount);
    assert_eq!(func(&marked("")), PivotFunc::Sum);
    assert_eq!(func(&marked(" subtotal=\"max\"")), PivotFunc::Max);
}

#[test]
fn trimmed_pivot_field_finds_its_header_with_spaces() {
    // The report names `Region`; the source header is `Region ` (#1447). The field stays an axis.
    let axes = |wb: &Workbook| {
        let parts = unzip(&write_xlsx(wb).unwrap());
        let t1 = String::from_utf8(parts.get("xl/pivotTables/pivotTable1.xml").unwrap().clone()).unwrap();
        (axis_xs(&t1, "rowFields"), axis_xs(&t1, "colFields"))
    };
    let plain = workbook();
    let mut spaced = workbook();
    spaced.sheet_mut(0).unwrap().cells.set(at("A1"), Cell::value(Value::text("Region ")));
    let want = axes(&plain);
    assert!(!want.0.is_empty(), "the first PivotTable has row fields");
    assert_eq!(axes(&spaced), want);

    // The same goes for a value field and a report filter: `Sales` finds the header `Sales `.
    let table = |wb: &Workbook| {
        let parts = unzip(&write_xlsx(wb).unwrap());
        String::from_utf8(parts.get("xl/pivotTables/pivotTable1.xml").unwrap().clone()).unwrap()
    };
    let headers = ["Region", "Product", "Date", "Units", "Sales", "Channel"];
    let mut padded = workbook();
    for (c, h) in headers.iter().enumerate() {
        padded.sheet_mut(0).unwrap().cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(format!("{h} "))));
    }
    assert_eq!(table(&padded), table(&plain));
}

/// A pivot (rows Region filtered to East, sum of Amount) whose stored cache names are `cached`
/// over source `columns`.
fn workbook_with_cached_names(columns: &[(&str, Vec<Value>)], cached: &[&str]) -> Workbook {
    let mut wb = Workbook::new();
    let data = wb.sheet_mut(0).unwrap();
    data.name = "Data".into();
    for (c, (h, vals)) in columns.iter().enumerate() {
        data.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*h)));
        for (r, v) in vals.iter().enumerate() {
            data.cells.set(CellRef::new(r as u32 + 1, c as u32), Cell::value(v.clone()));
        }
    }
    let last = gridcraft_core::col_to_letters(columns.len() as u32 - 1);
    let mut report = Sheet::new("Report");
    report.pivots = vec![PivotTable {
        id: 1,
        name: "PT".into(),
        source: format!("Data!$A$1:${last}$3"),
        anchor: at("A1"),
        rows: vec![field("Region")],
        values: vec![PivotValue { source_col: "Amount".into(), func: PivotFunc::Sum, name: "Sum of Amount".into(), ..PivotValue::default() }],
        filters: vec![PivotFilter { source_col: "Region".into(), selected: Some(vec!["East".into()]) }],
        last_range: Some(rr("A1:B3")),
        cache_fields: cached.iter().map(|s| (*s).to_string()).collect(),
        ..PivotTable::default()
    }];
    wb.sheets.push(Arc::new(report));
    wb
}

/// Saves [`workbook_with_cached_names`] without a refresh and reads the pivot back.
fn reopen_with_cached_names(columns: &[(&str, Vec<Value>)], cached: &[&str]) -> PivotTable {
    let (back, _) = read_xlsx(&write_xlsx(&workbook_with_cached_names(columns, cached)).unwrap()).unwrap();
    back.sheet(1).unwrap().pivots[0].clone()
}

fn region_values() -> Vec<Value> {
    vec![Value::text("East"), Value::text("West")]
}
fn amount_values() -> Vec<Value> {
    vec![Value::number(10.0), Value::number(20.0)]
}
fn note_values() -> Vec<Value> {
    vec![Value::text("a"), Value::text("b")]
}

/// #3739: stored cache names follow each column by header, and keep a renamed header's old name.
#[test]
fn saving_before_refresh_matches_cached_names_by_header() {
    let east = Some(vec!["East".to_string()]);
    // Loaded names are the cache fields.
    let pt = reopen_with_cached_names(&[("Region", region_values()), ("Amount", amount_values())], &[]);
    assert_eq!(pt.cache_fields, ["Region", "Amount"]);
    // A renamed header keeps its cached name, so the value field survives.
    let pt = reopen_with_cached_names(&[("Region", region_values()), ("Net", amount_values())], &["Region", "Amount"]);
    assert_eq!(pt.cache_fields, ["Region", "Amount"]);
    assert_eq!(pt.values.len(), 1);
    assert_eq!(pt.values[0].source_col, "Amount");
    // Swapped columns keep their own names: the filter and value field stay bound.
    let pt = reopen_with_cached_names(&[("Amount", amount_values()), ("Region", region_values())], &["Region", "Amount"]);
    assert_eq!(pt.cache_fields, ["Amount", "Region"]);
    assert_eq!(pt.filters.len(), 1, "{:?}", pt.filters);
    assert_eq!(pt.filters[0].selected, east);
    assert_eq!(pt.values[0].source_col, "Amount");
    // A deleted column and a new one at the right, same width: the new header is used.
    let pt =
        reopen_with_cached_names(&[("Region", region_values()), ("Amount", amount_values()), ("Note", note_values())], &["ID", "Region", "Amount"]);
    assert_eq!(pt.cache_fields, ["Region", "Amount", "Note"]);
    assert_eq!(pt.filters.len(), 1, "{:?}", pt.filters);
    assert_eq!(pt.filters[0].selected, east);
    // A different width: the current headers are used.
    let pt = reopen_with_cached_names(&[("Region", region_values()), ("Net", amount_values()), ("Note", note_values())], &["Region", "Amount"]);
    assert_eq!(pt.cache_fields, ["Region", "Net", "Note"]);
}

/// Two columns renamed to the same header: the value field survives every save, not just the first.
#[test]
fn cached_names_are_stable_over_repeated_saves_with_equal_headers() {
    let mut wb =
        workbook_with_cached_names(&[("Net", amount_values()), ("Net", note_values()), ("Region", region_values())], &["Amount", "Region", "Region"]);
    for save in 1..=3 {
        wb = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0;
        let pt = &wb.sheet(1).unwrap().pivots[0];
        assert_eq!(pt.values.len(), 1, "save {save}: {:?}", pt.cache_fields);
        assert_eq!(pt.values[0].source_col, "Amount", "save {save}");
    }
    assert_eq!(cached_names(&wb.sheet(1).unwrap().pivots[0].cache_fields), ["Amount", "Region", "Region2"]);
    // Equal headers next to one that looks like a numbered copy keep the names a refresh gives.
    let names = ["Region", "Region2", "Region22", "Amount"];
    let columns = [("Region", region_values()), ("Region", note_values()), ("Region2", note_values()), ("Amount", amount_values())];
    let pt = reopen_with_cached_names(&columns, &["Region", "Region", "Region2", "Amount"]);
    assert_eq!(cached_names(&pt.cache_fields), names);
    // A file may repeat a cache name: it reads as a repeated header, and only one column takes it.
    let pt = reopen_with_cached_names(&[("Net", amount_values()), ("Note", note_values())], &["Amount", "Amount"]);
    assert_eq!(cached_names(&pt.cache_fields), ["Amount", "Amount2"]);
}

/// The cache field names a save writes for source columns headed `headers`, and the header texts
/// read back.
fn saved(headers: &[&str], cached: &[&str]) -> (Vec<String>, Vec<String>) {
    let columns: Vec<_> = headers.iter().map(|h| (*h, amount_values())).collect();
    let texts = reopen_with_cached_names(&columns, cached).cache_fields;
    (cached_names(&texts), texts)
}

/// The cache field names a save writes for source columns headed `headers`.
fn saved_names(headers: &[&str], cached: &[&str]) -> Vec<String> {
    saved(headers, cached).0
}

/// A header that really ends in a number is no numbered copy: with `Amount2` renamed and `Amount`
/// moved into its place, `Amount` stays on its own column and `Amount2` goes with the renamed one,
/// while a real copy of a repeated `Amount` keeps its number.
#[test]
fn a_header_ending_in_a_number_is_not_taken_for_a_numbered_copy() {
    let headers = ["Net", "Amount", "Region"];
    assert_eq!(saved_names(&headers, &["Amount", "Amount2", "Region"]), ["Amount2", "Amount", "Region"]);
    assert_eq!(saved_names(&headers, &["Amount", "Amount", "Region"]), ["Amount", "Amount2", "Region"]);
    // Read back, a copy is still known for one, also over the next save.
    let (names, texts) = saved(&headers, &["Amount", "Amount", "Region"]);
    assert_eq!(texts, ["Amount", "Amount", "Region"]);
    assert_eq!(saved_names(&headers, &texts.iter().map(String::as_str).collect::<Vec<_>>()), names);
}

/// A header is matched itself, never by a number added to tell equal headers apart: two headers
/// renamed to `Net` beside a real `Net2` leave every value field on its own column.
#[test]
fn a_numbered_copy_does_not_take_another_columns_cached_name() {
    let columns = [("Net", amount_values()), ("Net", amount_values()), ("Net2", amount_values()), ("Region", region_values())];
    let names = ["Amount", "Note", "Net2", "Region"];
    let mut wb = workbook_with_cached_names(&columns, &names);
    let value = |c: &str| PivotValue { source_col: c.into(), name: format!("Sum of {c}"), ..PivotValue::default() };
    Arc::make_mut(&mut wb.sheets[1]).pivots[0].values = vec![value("Note"), value("Net2")];
    for save in 1..=3 {
        wb = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0;
        let pt = &wb.sheet(1).unwrap().pivots[0];
        assert_eq!(pt.cache_fields, names, "save {save}");
        assert_eq!(pt.values.iter().map(|v| v.source_col.as_str()).collect::<Vec<_>>(), ["Note", "Net2"], "save {save}");
    }
}

/// A copy whose lower-numbered sibling is gone (`B3` with no `B2`) reads back as a header that
/// really ends in a number, since the file can't tell them apart. The save after that still gives
/// every cached name a column, so neither value field is dropped.
#[test]
fn a_numbered_copy_without_its_sibling_keeps_its_value_field_over_saves() {
    let other = vec![Value::number(300.0), Value::number(400.0)];
    let columns = [("Y", note_values()), ("X", amount_values()), ("A", region_values()), ("B", other)];
    let mut wb = workbook_with_cached_names(&columns, &["A", "B", "B", "B"]);
    let value = |c: &str| PivotValue { source_col: c.into(), name: format!("Sum of {c}"), ..PivotValue::default() };
    Arc::make_mut(&mut wb.sheets[1]).pivots[0].values = vec![value("B"), value("B3")];
    for save in 1..=3 {
        wb = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0;
        let pt = &wb.sheet(1).unwrap().pivots[0];
        let mut fields: Vec<&str> = pt.values.iter().map(|v| v.source_col.as_str()).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["B", "B3"], "save {save}: {:?}", pt.cache_fields);
        let names = cached_names(&pt.cache_fields);
        assert!(fields.iter().all(|f| names.iter().any(|n| n == f)), "save {save}: {names:?}");
    }
}

/// Two `Net3` columns, the first renamed to `Net`: read back, the second is still known as a
/// numbered copy, so the next save leaves both value fields on their own columns.
#[test]
fn a_numbered_copy_stays_one_after_a_renamed_header_is_read_back() {
    let other = vec![Value::number(300.0), Value::number(400.0)];
    let columns = [("Net", note_values()), ("Net", amount_values()), ("Net3", other), ("Region", region_values())];
    let mut wb = workbook_with_cached_names(&columns, &["Net", "Net3", "Net3", "Region"]);
    let value = |c: &str| PivotValue { source_col: c.into(), name: format!("Sum of {c}"), ..PivotValue::default() };
    Arc::make_mut(&mut wb.sheets[1]).pivots[0].values = vec![value("Net3"), value("Net32")];
    for save in 1..=3 {
        wb = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0;
        let pt = &wb.sheet(1).unwrap().pivots[0];
        assert_eq!(cached_names(&pt.cache_fields), ["Net", "Net3", "Net32", "Region"], "save {save}");
        assert_eq!(pt.values.iter().map(|v| v.source_col.as_str()).collect::<Vec<_>>(), ["Net3", "Net32"], "save {save}");
    }
}

#[test]
fn cached_names_stay_with_their_columns_among_equal_headers() {
    // (headers now, cached header texts, names saved)
    let cases: [(&[&str], &[&str], &[&str]); 11] = [
        // Renamed: the first of three equal headers, one to its neighbour's header, one to a copy's.
        (&["Gross", "Net", "Net"], &["Net", "Net", "Net"], &["Net", "Net2", "Net3"]),
        (&["Net", "Net", "Region"], &["Amount", "Net", "Region"], &["Amount", "Net", "Region"]),
        (&["Net", "Net", "Region"], &["Net2", "Net", "Region"], &["Net2", "Net", "Region"]),
        // Moved, with equal headers and with a real header that looks like a copy.
        (&["Region", "Net", "Net"], &["Net", "Net", "Region"], &["Region", "Net", "Net2"]),
        (&["Net2", "Net"], &["Net", "Net2"], &["Net2", "Net"]),
        (&["Region", "Net", "Net", "Net2"], &["Net", "Net", "Net2", "Region"], &["Region", "Net", "Net2", "Net22"]),
        // A column added: a new name is never a cached one, which a field may still use.
        (&["New", "Net", "Net", "Region"], &["Net", "Net", "Region"], &["New", "Net", "Net2", "Region"]),
        (&["Net", "Net", "Region", "New"], &["Amount", "Note", "Net2"], &["Net", "Net3", "Region", "New"]),
        // Spaces around a header, on either side, and two headers that differ only in them.
        (&["Amount", "Region "], &["Region", "Amount"], &["Amount", "Region"]),
        (&["Amount", "Region"], &["Region ", "Amount"], &["Amount", "Region "]),
        (&["Net", "Net "], &["Net ", "Net"], &["Net", "Net "]),
    ];
    for (headers, cached, names) in cases {
        let (first, texts) = saved(headers, cached);
        assert_eq!(first, names, "{headers:?} over {cached:?}");
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        assert_eq!(saved_names(headers, &texts), names, "saved again: {headers:?} over {cached:?}");
    }
}

/// A blank header has no name of its own: the column keeps the cached name at its position, and
/// doesn't take one that belongs to a column elsewhere.
#[test]
fn a_blank_header_keeps_the_cached_name_at_its_position() {
    assert_eq!(saved_names(&["Region", ""], &["Region", "Amount"]), ["Region", "Amount"]);
    assert_eq!(saved_names(&["Net", ""], &["Column2", "Region"]), ["Column2", "Region"]);
    assert_eq!(saved_names(&["Region", "", "New"], &["Region", "Column2"]), ["Region", "Column2", "New"]);
}

#[test]
fn filter_selection_missing_from_source_round_trips() {
    // #5346 case 1: a page or axis filter whose selected item(s) no longer appear in the source
    // retains them in `<sharedItems>` so standard OOXML preserves them across save/reopen.
    let mut wb = workbook();
    {
        let pivots = &mut wb.sheet_mut(1).unwrap().pivots;
        // Single missing page item, multi missing page items, and missing axis item.
        pivots[0].filters = vec![PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Mail".into()]) }];
        pivots[1].filters = vec![
            PivotFilter { source_col: "Region".into(), selected: Some(vec!["South".into(), "Central".into()]) },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["Z".into()]) },
            PivotFilter { source_col: "Date".into(), selected: Some(vec!["2020".into()]) },
        ];
        // Partial match + missing item on an axis, plus empty selection on a page filter.
        pivots[2].filters = vec![
            PivotFilter { source_col: "Channel".into(), selected: Some(vec![]) },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["A".into(), "Missing".into()]) },
        ];
    }
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    // Package invariants (cache item bounds and record counts) hold with retained items.
    let cache_ids = assert_workbook_cache_relationships(&parts);
    assert_pivot_tables_reference_caches(&parts, &cache_ids);
    let t1 = String::from_utf8(parts["xl/pivotTables/pivotTable1.xml"].clone()).unwrap();
    assert!(t1.contains("<pageField fld=\"5\" item=\"3\" hier=\"-1\"/>"), "{t1}");
    assert!(!t1.contains("gc:filter"), "single missing page item uses native OOXML: {t1}");
    let t2 = String::from_utf8(parts["xl/pivotTables/pivotTable2.xml"].clone()).unwrap();
    assert!(t2.contains("multipleItemSelectionAllowed=\"1\""), "{t2}");
    // Date-grouped missing item uses the GridCraft extension; ungrouped missing items do not.
    assert!(t2.contains("<gc:filter><gc:item v=\"2020\"/></gc:filter>"), "{t2}");

    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    let read = &back.sheet(1).unwrap().pivots;
    assert_eq!(read[0].filters, vec![PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Mail".into()]) }]);
    assert_eq!(
        read[1].filters,
        vec![
            PivotFilter { source_col: "Region".into(), selected: Some(vec!["South".into(), "Central".into()]) },
            PivotFilter { source_col: "Date".into(), selected: Some(vec!["2020".into()]) },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["Z".into()]) },
        ]
    );
    assert_eq!(
        read[2].filters,
        vec![
            PivotFilter { source_col: "Channel".into(), selected: Some(vec![]) },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["A".into(), "Missing".into()]) },
        ]
    );
    // A second round trip is stable.
    let (again, _) = read_xlsx(&write_xlsx(&back).unwrap()).unwrap();
    assert_eq!(&again.sheet(1).unwrap().pivots, read);

    // Numeric-only and `(blank)` missing items keep valid `<sharedItems>` type flags.
    let cols = [
        ("Units", vec![Value::number(1.0), Value::number(2.0)]),
        ("Code", vec![Value::number(10.0), Value::number(20.0)]),
        ("Sales", vec![Value::number(5.0), Value::number(6.0)]),
    ];
    let parts = small_pivot(&cols, |p| {
        p.rows = vec![field("Code")];
        p.values = vec![PivotValue { source_col: "Sales".into(), name: "Sum of Sales".into(), ..PivotValue::default() }];
        p.filters = vec![
            PivotFilter { source_col: "Units".into(), selected: Some(vec!["99".into()]) },
            PivotFilter { source_col: "Code".into(), selected: Some(vec!["(blank)".into()]) },
        ];
    });
    let cache = &parts["xl/pivotCache/pivotCacheDefinition1.xml"];
    assert!(cache.contains("<sharedItems containsSemiMixedTypes=\"0\" containsString=\"0\" containsNumber=\"1\" containsInteger=\"1\" minValue=\"1\" maxValue=\"99\" count=\"3\"><n v=\"1\"/><n v=\"2\"/><n v=\"99\"/></sharedItems>"), "{cache}");
    assert!(cache.contains("containsBlank=\"1\"") && cache.contains("<m/>"), "{cache}");
}

#[test]
fn missing_filter_labels_with_control_chars_round_trip_through_the_native_cache() {
    // A retained label goes into `<sharedItems>`, not the GridCraft extension, so the cache text
    // itself must keep a NUL and leave escape-like literal text alone.
    let mut wb = workbook();
    {
        let pivots = &mut wb.sheet_mut(1).unwrap().pivots;
        pivots[0].filters = vec![PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Mail\0Box".into()]) }];
        pivots[1].filters = vec![PivotFilter { source_col: "Product".into(), selected: Some(vec!["_x0041_".into()]) }];
    }
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let t1 = String::from_utf8(parts["xl/pivotTables/pivotTable1.xml"].clone()).unwrap();
    assert!(!t1.contains("gc:filter"), "single missing page item uses native OOXML: {t1}");

    let (back, _) = read_xlsx(&bytes).unwrap();
    let read = &back.sheet(1).unwrap().pivots;
    assert_eq!(read[0].filters, vec![PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Mail\0Box".into()]) }]);
    assert_eq!(read[1].filters, vec![PivotFilter { source_col: "Product".into(), selected: Some(vec!["_x0041_".into()]) }]);
}

#[test]
fn filter_selection_matching_every_item_round_trips_distinct_from_all() {
    // #5346 case 2: an explicit selection matching every current item (multi-item page/axis or
    // single-item axis on a one-item column) stays an explicit selection rather than becoming
    // `(All)`, while `selected: None` still writes no extension and reads back as `(All)`.
    let mut wb = workbook();
    {
        let pivots = &mut wb.sheet_mut(1).unwrap().pivots;
        // Pivot 1: Region already has `repeat_labels = true`, so both extensions share one `<extLst>`.
        pivots[0].filters = vec![
            PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Online".into(), "Store".into(), "Phone".into()]) },
            PivotFilter { source_col: "Region".into(), selected: Some(vec!["East".into(), "West".into(), "North".into()]) },
        ];
        // Pivot 2: multi-item axis filter matching every Product item.
        pivots[1].filters = vec![
            PivotFilter { source_col: "Region".into(), selected: None },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["A".into(), "B".into(), "C".into()]) },
        ];
    }
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let t1 = String::from_utf8(parts["xl/pivotTables/pivotTable1.xml"].clone()).unwrap();
    assert!(t1.contains("multipleItemSelectionAllowed=\"1\""), "{t1}");
    assert!(t1.contains("<x14:pivotField fillDownLabels=\"1\"/></ext><ext uri=\"{5F2E6D18-9A4B-4C73-B81E-3D0A7F64C295}\""), "{t1}");
    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    let read = &back.sheet(1).unwrap().pivots;
    assert_eq!(
        read[0].filters,
        vec![
            PivotFilter { source_col: "Channel".into(), selected: Some(vec!["Online".into(), "Store".into(), "Phone".into()]) },
            PivotFilter { source_col: "Region".into(), selected: Some(vec!["East".into(), "West".into(), "North".into()]) },
        ]
    );
    assert!(read[0].rows[0].repeat_labels);
    assert_eq!(
        read[1].filters,
        vec![
            PivotFilter { source_col: "Region".into(), selected: None },
            PivotFilter { source_col: "Product".into(), selected: Some(vec!["A".into(), "B".into(), "C".into()]) },
        ]
    );
    // Pivot 3 kept `Channel: None` -> stays `(All)` without writing a GridCraft filter extension.
    let t3 = String::from_utf8(parts["xl/pivotTables/pivotTable3.xml"].clone()).unwrap();
    assert!(!t3.contains("gc:filter"), "{t3}");
    assert_eq!(read[2].filters, vec![PivotFilter { source_col: "Channel".into(), selected: None }]);

    // Single-item axis filter on a one-item column (with XML special characters) & empty source rows.
    let mut one = Workbook::new();
    let data = one.sheet_mut(0).unwrap();
    data.name = "Data".into();
    data.cells.set(at("A1"), Cell::value(Value::text("Tag")));
    data.cells.set(at("B1"), Cell::value(Value::text("Val")));
    data.cells.set(at("A2"), Cell::value(Value::text("A & <\"B\">")));
    data.cells.set(at("B2"), Cell::value(Value::number(1.0)));
    data.pivots.push(PivotTable {
        id: 1,
        source: "Data!$A$1:$B$2".into(),
        anchor: at("D1"),
        rows: vec![field("Tag")],
        values: vec![PivotValue { source_col: "Val".into(), name: "Sum of Val".into(), ..PivotValue::default() }],
        filters: vec![PivotFilter { source_col: "Tag".into(), selected: Some(vec!["A & <\"B\">".into()]) }],
        last_range: Some(rr("D1:E3")),
        ..PivotTable::default()
    });
    // Second pivot over header-only source (0 data rows) with multi-item page filter.
    data.pivots.push(PivotTable {
        id: 2,
        source: "Data!$A$1:$B$1".into(),
        anchor: at("G3"),
        rows: vec![field("Tag")],
        values: vec![PivotValue { source_col: "Val".into(), name: "Sum of Val".into(), ..PivotValue::default() }],
        filters: vec![
            PivotFilter { source_col: "Val".into(), selected: Some(vec!["1".into(), "2".into()]) },
            PivotFilter { source_col: "Tag".into(), selected: Some(vec!["Gone".into()]) },
        ],
        last_range: Some(rr("G1:H4")),
        ..PivotTable::default()
    });
    let (back, _) = read_xlsx(&write_xlsx(&one).unwrap()).unwrap();
    let ps = &back.sheet(0).unwrap().pivots;
    assert_eq!(ps[0].filters, vec![PivotFilter { source_col: "Tag".into(), selected: Some(vec!["A & <\"B\">".into()]) }]);
    assert_eq!(
        ps[1].filters,
        vec![
            PivotFilter { source_col: "Val".into(), selected: Some(vec!["1".into(), "2".into()]) },
            PivotFilter { source_col: "Tag".into(), selected: Some(vec!["Gone".into()]) },
        ]
    );
}

#[test]
fn stale_gridcraft_filter_extension_yields_to_standard_ooxml_filter() {
    // If another editor changes the filter in standard OOXML (`pageField/@item` or `<item h="1">`)
    // while preserving unknown `<extLst>` entries, standard OOXML wins.
    let gc_ext = "<extLst><ext uri=\"{5F2E6D18-9A4B-4C73-B81E-3D0A7F64C295}\" xmlns:gc=\"https://github.com/storytold/gridcraft/ns/pivot/2026\"><gc:filter><gc:item v=\"x\"/><gc:item v=\"2\"/></gc:filter></ext></extLst>";
    let page_with = |item_attr: &str, hide_attr: &str| {
        format!(
            r#"<pivotTableDefinition name="P" cacheId="1"><location ref="C3:D6"/><pivotFields><pivotField axis="axisPage"><items><item x="0"/><item x="1"{hide_attr}/><item t="default"/></items>{gc_ext}</pivotField><pivotField dataField="1"/></pivotFields><pageFields><pageField fld="0"{item_attr} hier="-1"/></pageFields><dataFields><dataField name="Sum of V" fld="1"/></dataFields></pivotTableDefinition>"#
        )
    };
    let read_sel = |table: &str| read_xlsx(&with_pivot(table, Some(GOOD_CACHE))).unwrap().0.sheet(0).unwrap().pivots[0].filters[0].selected.clone();
    // No standard OOXML filter -> GridCraft extension restores the explicit selection.
    assert_eq!(read_sel(&page_with("", "")), Some(vec!["x".into(), "2".into()]));
    // Standard single page item -> ignores stale extension.
    assert_eq!(read_sel(&page_with(" item=\"0\"", "")), Some(vec!["x".into()]));
    // Standard hidden item -> ignores stale extension.
    assert_eq!(read_sel(&page_with("", " h=\"1\"")), Some(vec!["x".into()]));
    // Filter cleared to "(All)", with an item the extension leaves out -> stays cleared.
    let cleared = page_with("", "").replace("<item t=\"default\"/>", "<item x=\"2\"/><item t=\"default\"/>");
    assert_eq!(read_sel(&cleared), None);
}

#[test]
fn partly_missing_grouped_filter_and_control_char_labels_round_trip() {
    // A date-grouped Years filter selecting both a missing year ("2020") and a present year
    // ("2024") when another year ("2025") is also present must keep both selected labels via
    // `EXT_GC_FIELD`, not drop "2020".
    let mut wb = Workbook::new();
    let data = wb.sheet_mut(0).unwrap();
    data.name = "Data".into();
    data.cells.set(at("A1"), Cell::value(Value::text("Date")));
    data.cells.set(at("B1"), Cell::value(Value::text("Tag")));
    data.cells.set(at("C1"), Cell::value(Value::text("Val")));
    // 2024-06-15 (serial 45458) and 2025-06-15 (serial 45823) in the 1900 date system.
    data.cells.set(at("A2"), Cell::value(Value::number(45458.0)));
    data.cells.set(at("B2"), Cell::value(Value::text("A\0B")));
    data.cells.set(at("C2"), Cell::value(Value::number(10.0)));
    data.cells.set(at("A3"), Cell::value(Value::number(45823.0)));
    data.cells.set(at("B3"), Cell::value(Value::text("C\u{001F}D_x0000_E")));
    data.cells.set(at("C3"), Cell::value(Value::number(20.0)));

    let mut date_field = field("Date");
    date_field.date_group = PivotDateGroup::Years;
    data.pivots.push(PivotTable {
        id: 1,
        source: "Data!$A$1:$C$3".into(),
        anchor: at("E1"),
        rows: vec![date_field, field("Tag")],
        values: vec![PivotValue { source_col: "Val".into(), name: "Sum of Val".into(), ..PivotValue::default() }],
        filters: vec![
            PivotFilter { source_col: "Date".into(), selected: Some(vec!["2020".into(), "2024".into()]) },
            PivotFilter { source_col: "Tag".into(), selected: Some(vec!["A\0B".into(), "C\u{001F}D_x0000_E".into()]) },
        ],
        last_range: Some(rr("E1:G4")),
        ..PivotTable::default()
    });

    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let t1 = String::from_utf8(parts["xl/pivotTables/pivotTable1.xml"].clone()).unwrap();
    assert!(t1.contains("<gc:filter><gc:item v=\"2020\"/><gc:item v=\"2024\"/></gc:filter>"), "{t1}");
    assert!(t1.contains("<gc:item v=\"A_x0000_B\"/>"), "{t1}");
    assert!(t1.contains("<gc:item v=\"C_x001F_D_x005F_x0000_E\"/>"), "{t1}");

    let (back, report) = read_xlsx(&bytes).unwrap();
    assert!(report.warnings.iter().all(|w| !w.to_lowercase().contains("pivot")), "{:?}", report.warnings);
    let filters = &back.sheet(0).unwrap().pivots[0].filters;
    assert_eq!(
        filters,
        &vec![
            PivotFilter { source_col: "Date".into(), selected: Some(vec!["2020".into(), "2024".into()]) },
            PivotFilter { source_col: "Tag".into(), selected: Some(vec!["A\0B".into(), "C\u{001F}D_x0000_E".into()]) },
        ]
    );
}

#[test]
fn partly_missing_grouped_filter_still_hides_unselected_items_for_other_readers() {
    // A Years filter selecting a missing year ("2020") and a present one ("2024"), with "2025" also
    // present: a reader that ignores `EXT_GC_FIELD` must still leave "2025" out.
    let mut wb = Workbook::new();
    let data = wb.sheet_mut(0).unwrap();
    data.name = "Data".into();
    data.cells.set(at("A1"), Cell::value(Value::text("Date")));
    data.cells.set(at("B1"), Cell::value(Value::text("Val")));
    for (row, day) in [("2", date(2024, 6, 15)), ("3", date(2025, 6, 15))] {
        data.cells.set(at(&format!("A{row}")), Cell::value(Value::number(day)));
        data.cells.set(at(&format!("B{row}")), Cell::value(Value::number(10.0)));
    }
    let mut years = field("Date");
    years.date_group = PivotDateGroup::Years;
    data.pivots.push(PivotTable {
        id: 1,
        source: "Data!$A$1:$B$3".into(),
        anchor: at("E1"),
        rows: vec![years],
        values: vec![PivotValue { source_col: "Val".into(), name: "Sum of Val".into(), ..PivotValue::default() }],
        filters: vec![PivotFilter { source_col: "Date".into(), selected: Some(vec!["2020".into(), "2024".into()]) }],
        last_range: Some(rr("E1:F4")),
        ..PivotTable::default()
    });
    let parts = unzip(&write_xlsx(&wb).unwrap());
    let part = |name: &str| String::from_utf8(parts[name].clone()).unwrap();
    let (table, cache) = (part("xl/pivotTables/pivotTable1.xml"), part("xl/pivotCache/pivotCacheDefinition1.xml"));
    let read_sel = |table: &str| read_xlsx(&with_pivot(table, Some(&cache))).unwrap().0.sheet(0).unwrap().pivots[0].filters[0].selected.clone();
    let without_ext = |table: &str| {
        let (start, end) = (table.find("<extLst><ext uri=\"{5F2E6D18").unwrap(), table.find("</extLst>").unwrap());
        format!("{}{}", &table[..start], &table[end + "</extLst>".len()..])
    };

    assert_eq!(read_sel(&table), Some(vec!["2020".into(), "2024".into()]));
    assert_eq!(read_sel(&without_ext(&table)), Some(vec!["2024".into()]));
    // Another app kept the extension but showed "2025" in place of "2024": the markers win.
    let years = xml::parse(table.as_bytes()).unwrap();
    let hidden: Vec<bool> = years.path(&["pivotFields", "pivotField", "items"]).unwrap().kids("item").map(|it| it.flag("h", false)).collect();
    let shown = hidden.iter().position(|h| !h).unwrap();
    let edited = table.replacen(&format!("<item x=\"{shown}\"/>"), &format!("<item x=\"{shown}\" h=\"1\"/>"), 1).replacen(
        &format!("<item x=\"{}\" h=\"1\"/>", shown + 1),
        &format!("<item x=\"{}\"/>", shown + 1),
        1,
    );
    assert_eq!(read_sel(&edited), Some(vec!["2025".into()]));
    // Another app cleared the filter to "(All)" but kept the extension: the restriction stays cleared.
    let cleared = read_xlsx(&with_pivot(&table.replace(" h=\"1\"", ""), Some(&cache))).unwrap().0;
    assert_eq!(cleared.sheet(0).unwrap().pivots[0].filters, vec![]);
}

#[test]
fn literal_escape_labels_from_caches_written_before_escaping_stay_literal() {
    // GridCraft used to write cache text without escaping it, so a literal `_x0041_` is stored bare.
    let cols = [("Tag", vec![Value::text("_x0041_"), Value::text("B")]), ("Val", vec![Value::number(1.0), Value::number(2.0)])];
    let parts = small_pivot(&cols, |p| {
        p.rows = vec![field("Tag")];
        p.values = vec![PivotValue { source_col: "Val".into(), name: "Sum of Val".into(), ..PivotValue::default() }];
        p.filters = vec![PivotFilter { source_col: "Tag".into(), selected: Some(vec!["_x0041_".into()]) }];
    });
    let (table, cache) = (&parts["xl/pivotTables/pivotTable1.xml"], &parts["xl/pivotCache/pivotCacheDefinition1.xml"]);
    let read_sel = |cache: &str| read_xlsx(&with_pivot(table, Some(cache))).unwrap().0.sheet(0).unwrap().pivots[0].filters[0].selected.clone();
    let stored = |v: &str| cache.replace("_x005F_x0041_", v);
    assert!(cache.contains("<s v=\"_x005F_x0041_\"/>"), "{cache}");

    assert_eq!(read_sel(cache), Some(vec!["_x0041_".into()]));
    assert_eq!(read_sel(&stored("_x0041_")), Some(vec!["_x0041_".into()]));
    // Escapes that GridCraft or an app saving its cache again writes are still decoded.
    assert_eq!(read_sel(&stored("a_x0000_b")), Some(vec!["a\0b".into()]));
    assert_eq!(read_sel(&stored("a_x000a_b")), Some(vec!["a\nb".into()]));
    assert_eq!(read_sel(&stored("_x005f_x0041_")), Some(vec!["_x0041_".into()]));
    // Another app's cache follows the file format.
    assert_eq!(read_sel(&stored("_x0041_").replace("refreshedBy=\"GridCraft\"", "refreshedBy=\"Someone\"")), Some(vec!["A".into()]));
}
