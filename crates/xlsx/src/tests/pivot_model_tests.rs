//! Data-model PivotTables: write → read round trips, the package parts Excel needs, attach-and-save
//! persistence, and hostile or absent pivot parts.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Cell, PivotField, PivotFunc, PivotTable, PivotValue, Sheet, Workbook};

use super::minimal;
use crate::{
    IoError, ModelPivotColumn, ModelPivotDataType, ModelPivotFieldRef, ModelPivotFilter, ModelPivotLayout, ModelPivotMeasure, ModelPivotRelationship,
    ModelPivotScalar, ModelPivotSpec, ModelPivotTable, ModelPivotValue, attach_model_pivot, read_kept_model_pivots, read_model_pivots, read_xlsx,
    write_model_pivot, write_xlsx,
};
use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedXml};

fn at(a: &str) -> CellRef {
    CellRef::parse(a).unwrap()
}

fn column(name: &str, caption: &str, data_type: ModelPivotDataType) -> ModelPivotColumn {
    ModelPivotColumn { name: name.into(), caption: caption.into(), data_type }
}

fn field(table: &str, column: &str) -> ModelPivotFieldRef {
    ModelPivotFieldRef { table: table.into(), column: column.into() }
}

/// The model of the fixture: sales rows joined to products and customers.
fn tables() -> Vec<ModelPivotTable> {
    use ModelPivotDataType::*;
    vec![
        ModelPivotTable {
            name: "Sales".into(),
            connection: "WorksheetConnection_book.xlsx!Sales".into(),
            columns: vec![
                column("Region", "Region", Text),
                column("Amount", "Amount", Number),
                column("Date", "Date", Date),
                column("Product", "Product", Text),
                column("Customer", "Customer", Text),
            ],
        },
        ModelPivotTable {
            name: "Products".into(),
            connection: "WorksheetConnection_book.xlsx!Products".into(),
            columns: vec![column("Product", "Product", Text), column("Category", "Category", Text)],
        },
        ModelPivotTable {
            name: "Customers".into(),
            connection: "WorksheetConnection_book.xlsx!Customers".into(),
            columns: vec![column("Customer", "Customer", Text), column("Segment", "Segment", Text)],
        },
    ]
}

fn relationships() -> Vec<ModelPivotRelationship> {
    vec![
        ModelPivotRelationship {
            from_table: "Sales".into(),
            from_column: "Product".into(),
            to_table: "Products".into(),
            to_column: "Product".into(),
        },
        ModelPivotRelationship {
            from_table: "Sales".into(),
            from_column: "Customer".into(),
            to_table: "Customers".into(),
            to_column: "Customer".into(),
        },
    ]
}

fn spec() -> ModelPivotSpec {
    ModelPivotSpec {
        name: "ModelPivot".into(),
        cache_id: 1,
        connection_id: 1,
        tables: tables(),
        relationships: relationships(),
        measures: vec![ModelPivotMeasure {
            table: "Sales".into(),
            name: "Total Amount".into(),
            formula: "SUM(Sales[Amount])".into(),
            number_format: None,
        }],
        row_fields: vec![field("Sales", "Region")],
        row_members: vec![vec![
            ModelPivotScalar::Text("East".into()),
            ModelPivotScalar::Text("North".into()),
            ModelPivotScalar::Text("South".into()),
            ModelPivotScalar::Text("West".into()),
        ]],
        column_fields: vec![field("Products", "Category")],
        column_members: vec![vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())]],
        filters: vec![ModelPivotFilter {
            field: field("Customers", "Segment"),
            allowed: vec![ModelPivotScalar::Text("Consumer".into()), ModelPivotScalar::Text("SMB".into())],
            include_blank: false,
            all: false,
        }],
        values: vec![ModelPivotValue { measure: "Total Amount".into(), caption: "Amount".into(), number_format: None }],
        layout: ModelPivotLayout::Tabular,
        row_subtotals: true,
        column_subtotals: false,
        subtotal_top: false,
        grand_totals: true,
        style: Some("PivotStyleMedium9".into()),
    }
}

/// The evaluated grid the engine hands the writer.
fn report() -> Vec<Vec<Value>> {
    vec![
        vec![Value::text("Segment"), Value::text("Consumer")],
        vec![Value::text("Region"), Value::text("Hardware"), Value::text("Software"), Value::text("Grand Total")],
        vec![Value::text("East"), Value::number(10.0), Value::number(20.0), Value::number(30.0)],
        vec![Value::text("West"), Value::number(40.0), Value::number(50.0), Value::number(90.0)],
        vec![Value::text("Grand Total"), Value::number(50.0), Value::number(70.0), Value::number(120.0)],
    ]
}

fn workbook() -> Workbook {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().name = "Data".into();
    wb.sheets.push(Arc::new(Sheet::new("Pivot")));
    wb
}

fn written() -> Vec<u8> {
    write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec(), &report(), None).unwrap()
}

/// Every part name in the package, in written order and duplicates included.
fn part_names(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    z.file_names().map(|name| name.unwrap().to_string()).collect()
}

fn entries(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut m = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        m.insert(name, b);
    }
    m
}

fn text(parts: &HashMap<String, Vec<u8>>, name: &str) -> String {
    String::from_utf8(parts.get(name).unwrap_or_else(|| panic!("missing part {name}")).clone()).unwrap()
}

/// The target of the workbook relationship `rid`.
fn wb_rel_target(parts: &HashMap<String, Vec<u8>>, rid: &str) -> Option<String> {
    let rels = text(parts, "xl/_rels/workbook.xml.rels");
    let at = rels.find(&format!("Id=\"{rid}\""))?;
    let tag = rels.get(at..)?.split('>').next()?;
    let target = tag.split("Target=\"").nth(1)?.split('"').next()?;
    Some(target.to_string())
}

#[allow(clippy::cognitive_complexity)] // One round trip asserts every setting the writer stores.
#[test]
fn round_trip_keeps_every_representable_setting() {
    let bytes = written();
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "warnings: {:?}", report.warnings);
    let read = &pivots[0].spec;
    assert_eq!(pivots[0].sheet, "Pivot");
    assert_eq!(pivots[0].location, at("A3"));
    assert_eq!(read.name, "ModelPivot");
    assert_eq!(read.cache_id, 1);
    assert_eq!(read.connection_id, 1);

    // Axes.
    assert_eq!(read.row_fields, vec![field("Sales", "Region")]);
    assert_eq!(read.column_fields, vec![field("Products", "Category")]);
    let names = |list: &[ModelPivotScalar]| list.iter().map(|v| v.label()).collect::<Vec<_>>();
    assert_eq!(names(&read.row_members[0]), vec!["East", "North", "South", "West"]);
    assert_eq!(names(&read.column_members[0]), vec!["Hardware", "Software"]);

    // Filters: a multi-value page filter keeps both members.
    assert_eq!(read.filters.len(), 1);
    assert_eq!(read.filters[0].field, field("Customers", "Segment"));
    assert_eq!(read.filters[0].allowed, vec![ModelPivotScalar::Text("Consumer".into()), ModelPivotScalar::Text("SMB".into())]);
    assert!(!read.filters[0].include_blank);

    // Layout and totals.
    assert_eq!(read.layout, ModelPivotLayout::Tabular);
    assert!(read.row_subtotals);
    assert!(!read.column_subtotals);
    assert!(!read.subtotal_top);
    assert!(read.grand_totals);
    assert_eq!(read.style.as_deref(), Some("PivotStyleMedium9"));

    // Values: the measure name and its caption survive; the DAX formula lives in the model.
    assert_eq!(read.values.len(), 1);
    assert_eq!(read.values[0].measure, "Total Amount");
    assert_eq!(read.values[0].caption, "Amount");
    assert_eq!(read.measures.len(), 1);
    assert_eq!(read.measures[0].name, "Total Amount");
    assert_eq!(read.measures[0].table, "Sales");
    assert_eq!(read.measures[0].formula, "");
    assert!(report.warnings.iter().any(|w| w.contains("measure formulas were not read")), "{:?}", report.warnings);

    // Tables, columns and relationships come back from the cache hierarchies and the model ext.
    assert_eq!(read.relationships, relationships());
    let by_name = |name: &str| read.tables.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no table {name}"));
    assert_eq!(by_name("Sales").connection, "WorksheetConnection_book.xlsx!Sales");
    assert_eq!(
        by_name("Sales").columns,
        vec![
            column("Region", "Region", ModelPivotDataType::Text),
            column("Amount", "Amount", ModelPivotDataType::Number),
            column("Date", "Date", ModelPivotDataType::Date),
            column("Product", "Product", ModelPivotDataType::Text),
            column("Customer", "Customer", ModelPivotDataType::Text),
        ]
    );
    assert_eq!(by_name("Products").columns.len(), 2);
    assert_eq!(by_name("Customers").columns.len(), 2);
}

#[test]
fn report_cells_are_written_to_the_sheet() {
    let bytes = written();
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let sheet = wb.sheet_index("Pivot").and_then(|i| wb.sheet(i)).unwrap();
    assert_eq!(sheet.value(at("A3")), Value::text("Segment"));
    assert_eq!(sheet.value(at("B3")), Value::text("Consumer"));
    assert_eq!(sheet.value(at("A4")), Value::text("Region"));
    assert_eq!(sheet.value(at("A5")), Value::text("East"));
    assert_eq!(sheet.value(at("B5")), Value::number(10.0));
    assert_eq!(sheet.value(at("D7")), Value::number(120.0));
    // Nothing outside the report.
    assert_eq!(sheet.value(at("A8")), Value::default());
}

#[test]
fn package_has_every_part_excel_needs() {
    let parts = entries(&written());
    for name in [
        "[Content_Types].xml",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/worksheets/_rels/sheet2.xml.rels",
        "xl/pivotCache/pivotCacheDefinition1.xml",
        "xl/pivotTables/pivotTable1.xml",
        "xl/pivotTables/_rels/pivotTable1.xml.rels",
        "xl/connections.xml",
    ] {
        assert!(parts.contains_key(name), "missing part {name}; have {:?}", parts.keys().collect::<Vec<_>>());
    }
    // No model database was given: none invented.
    assert!(!parts.contains_key("xl/model/item.data"));
    assert!(!text(&parts, "[Content_Types].xml").contains("Extension=\"data\""));

    let ct = text(&parts, "[Content_Types].xml");
    assert!(ct.contains("PartName=\"/xl/pivotCache/pivotCacheDefinition1.xml\""));
    assert!(ct.contains("PartName=\"/xl/pivotTables/pivotTable1.xml\""));
    assert!(ct.contains("PartName=\"/xl/connections.xml\""));

    // The workbook points its <pivotCaches> at the cache, and the sheet at its PivotTable.
    let wb = text(&parts, "xl/workbook.xml");
    let caches_at = wb.find("<pivotCaches>").expect("no <pivotCaches>");
    assert!(caches_at > wb.find("<calcPr").expect("no <calcPr>"), "pivotCaches must follow calcPr");
    assert!(caches_at < wb.find("<extLst>").expect("no <extLst>"));
    assert_eq!(wb.matches("<pivotCaches").count(), 1, "the caches must not nest: {wb}");
    assert!(wb.contains("<pivotCache cacheId=\"1\" r:id=\"rId"), "workbook XML: {wb}");
    assert!(wb.contains("<x15:dataModel>"));
    assert!(wb.contains("<x15:modelTable id=\"Sales_"));
    assert!(wb.contains("<x15:modelRelationship fromTable=\"Sales\" fromColumn=\"Product\""));
    let rid = wb.split("<pivotCache cacheId=\"1\" r:id=\"").nth(1).unwrap().split('"').next().unwrap();
    assert_eq!(wb_rel_target(&parts, rid).as_deref(), Some("/xl/pivotCache/pivotCacheDefinition1.xml"));

    let sheet_rels = text(&parts, "xl/worksheets/_rels/sheet2.xml.rels");
    assert!(sheet_rels.contains("relationships/pivotTable"));
    assert!(sheet_rels.contains("Target=\"/xl/pivotTables/pivotTable1.xml\""));

    let table_rels = text(&parts, "xl/pivotTables/_rels/pivotTable1.xml.rels");
    assert!(table_rels.contains("relationships/pivotCacheDefinition"));
    assert!(table_rels.contains("Target=\"/xl/pivotCache/pivotCacheDefinition1.xml\""));

    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("<cacheSource type=\"external\" connectionId=\"1\"/>"));
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("name=\"ThisWorkbookDataModel\""));
    assert!(connections.contains("id=\"1\""));
}

#[test]
fn model_database_is_placed_and_declared_by_extension() {
    let mut wb = workbook();
    let bytes = write_model_pivot(&mut wb, "Pivot", at("A1"), &spec(), &report(), Some(b"model bytes")).unwrap();
    let parts = entries(&bytes);
    assert_eq!(parts.get("xl/model/item.data").map(Vec::as_slice), Some(&b"model bytes"[..]));
    let ct = text(&parts, "[Content_Types].xml");
    assert!(ct.contains("<Default Extension=\"data\" ContentType=\"application/vnd.openxmlformats-officedocument.model+data\"/>"));
    let wb_rels = text(&parts, "xl/_rels/workbook.xml.rels");
    assert!(wb_rels.contains("relationships/powerPivotData"));
    assert!(wb_rels.contains("Target=\"/xl/model/item.data\""));
}

#[test]
fn attach_survives_a_plain_save_and_a_reopen() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    // The normal save path, called twice: attaching must not depend on write_model_pivot.
    let first = write_xlsx(&wb).unwrap();
    let second = write_xlsx(&wb).unwrap();
    for bytes in [&first, &second] {
        let parts = entries(bytes);
        assert!(parts.contains_key("xl/pivotCache/pivotCacheDefinition1.xml"));
        assert!(parts.contains_key("xl/pivotTables/pivotTable1.xml"));
        assert!(text(&parts, "xl/workbook.xml").contains("<pivotCache cacheId=\"1\""));
        let (pivots, warnings) = read_model_pivots(bytes).unwrap();
        assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
        assert_eq!(pivots[0].spec.name, "ModelPivot");
        assert_eq!(pivots[0].location, at("A3"));
    }
    // Reading the saved package back and saving it again must reproduce the PivotTable: its cache
    // is external (the data model), so the range-pivot reader leaves it alone and only the
    // pass-through content can carry it.
    let (reopened, report) = read_xlsx(&first).unwrap();
    let resaved = write_xlsx(&reopened).unwrap();
    let parts = entries(&resaved);
    assert!(parts.contains_key("xl/pivotCache/pivotCacheDefinition1.xml"), "parts {:?}", parts.keys().collect::<Vec<_>>());
    assert!(parts.contains_key("xl/pivotTables/pivotTable1.xml"), "parts {:?}", parts.keys().collect::<Vec<_>>());
    assert!(parts.contains_key("xl/connections.xml"), "parts {:?}", parts.keys().collect::<Vec<_>>());
    assert!(text(&parts, "xl/workbook.xml").contains("<pivotCache cacheId=\"1\""));
    let (pivots, warnings) = read_model_pivots(&resaved).unwrap();
    assert_eq!(pivots.len(), 1, "warnings: {:?}, read warnings: {:?}", report.warnings, warnings.warnings);
    assert_eq!(pivots[0].spec.name, "ModelPivot");
    assert_eq!(pivots[0].location, at("A3"));
    // The model declaration survives too, so the tables and relationships read back unchanged.
    let by_name = |t: &ModelPivotTable| t.name.clone();
    let mut read_tables = pivots[0].spec.tables.clone();
    let mut want_tables = spec().tables;
    read_tables.sort_by_key(by_name);
    want_tables.sort_by_key(by_name);
    assert_eq!(read_tables, want_tables);
    let by_tables = |r: &ModelPivotRelationship| (r.from_table.clone(), r.from_column.clone(), r.to_table.clone(), r.to_column.clone());
    let mut read_relationships = pivots[0].spec.relationships.clone();
    let mut want_relationships = spec().relationships;
    read_relationships.sort_by_key(by_tables);
    want_relationships.sort_by_key(by_tables);
    assert_eq!(read_relationships, want_relationships);
}

#[test]
fn two_pivots_share_one_pivot_caches_element() {
    let mut wb = workbook();
    let mut second = spec();
    second.name = "ModelPivot2".into();
    second.cache_id = 2;
    second.connection_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCaches").count(), 1, "the caches must not nest: {wb_xml}");
    assert!(wb_xml.contains("cacheId=\"1\""));
    assert!(wb_xml.contains("cacheId=\"2\""));
    // One <extLst> holding one data-model declaration.
    assert_eq!(wb_xml.matches("<x15:dataModel>").count(), 1);
    for name in [
        "xl/pivotCache/pivotCacheDefinition1.xml",
        "xl/pivotCache/pivotCacheDefinition2.xml",
        "xl/pivotTables/pivotTable1.xml",
        "xl/pivotTables/pivotTable2.xml",
    ] {
        assert!(parts.contains_key(name), "missing {name}");
    }
    assert!(text(&parts, "xl/connections.xml").contains("name=\"ThisWorkbookDataModel\""));
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 2);
}

#[test]
fn a_kept_model_pivot_and_a_range_pivot_do_not_collide() {
    let mut wb = workbook();
    {
        let data = wb.sheet_mut(0).expect("the Data sheet");
        for (c, header) in ["Region", "Sales"].iter().enumerate() {
            data.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*header)));
        }
        data.cells.set(CellRef::new(1, 0), Cell::value(Value::text("East")));
        data.cells.set(CellRef::new(1, 1), Cell::value(Value::number(10.0)));
    }
    // The kept data-model PivotTable claims part 1 in both pivot folders and cache id 1.
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let range = PivotTable {
        id: 1,
        name: "Range".into(),
        source: "Data!$A$1:$B$2".into(),
        anchor: at("H3"),
        rows: vec![PivotField { source_col: "Region".into(), ..PivotField::default() }],
        values: vec![PivotValue { source_col: "Sales".into(), func: PivotFunc::Sum, name: "Sum of Sales".into(), ..PivotValue::default() }],
        ..PivotTable::default()
    };
    wb.sheet_mut(1).expect("the Pivot sheet").pivots.push(range);

    let bytes = write_xlsx(&wb).unwrap();
    let names = part_names(&bytes);
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "a part name was written twice: {names:?}");
    let caches = names.iter().filter(|name| name.starts_with("xl/pivotCache/pivotCacheDefinition")).count();
    let tables = names.iter().filter(|name| name.starts_with("xl/pivotTables/pivotTable")).count();
    assert_eq!(caches, 2, "one cache per PivotTable: {names:?}");
    assert_eq!(tables, 2, "one definition per PivotTable: {names:?}");

    // The generated cache takes an id above the kept model cache's, so `<pivotCaches>` names two
    // distinct caches and each PivotTable points at its own.
    let parts = entries(&bytes);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("cacheId=\"1\"").count(), 1, "the kept model cache keeps id 1: {wb_xml}");
    assert_eq!(wb_xml.matches("cacheId=\"2\"").count(), 1, "the range cache takes the next id: {wb_xml}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "the data-model PivotTable is still readable next to the range one");
}

#[test]
fn a_cache_id_in_a_comment_is_not_a_cache_id() {
    // The kept `<pivotCache>` entries are parsed as XML: a `cacheId="` that sits in a comment (or
    // any other non-cache position) must not push the written caches' ids past Excel's own.
    let mut wb = workbook();
    {
        let data = wb.sheet_mut(0).expect("the Data sheet");
        for (c, header) in ["Region", "Sales"].iter().enumerate() {
            data.cells.set(CellRef::new(0, c as u32), Cell::value(Value::text(*header)));
        }
        data.cells.set(CellRef::new(1, 0), Cell::value(Value::text("East")));
        data.cells.set(CellRef::new(1, 1), Cell::value(Value::number(10.0)));
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    {
        let preserved = Arc::make_mut(wb.preserved.as_mut().expect("the model PivotTable is kept"));
        preserved.elements.push(PreservedXml { slot: "pivotCache".into(), xml: "<!-- cacheId=\"90\" -->".into() });
    }
    wb.sheet_mut(1).expect("the Pivot sheet").pivots.push(PivotTable {
        id: 1,
        name: "Range".into(),
        source: "Data!$A$1:$B$2".into(),
        anchor: at("H3"),
        rows: vec![PivotField { source_col: "Region".into(), ..PivotField::default() }],
        values: vec![PivotValue { source_col: "Sales".into(), func: PivotFunc::Sum, name: "Sum of Sales".into(), ..PivotValue::default() }],
        ..PivotTable::default()
    });

    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert!(!wb_xml.contains("<!-- cacheId=\"90\" -->"), "a comment is no cache entry: {wb_xml}");
    assert_eq!(wb_xml.matches("cacheId=\"1\"").count(), 1, "the kept model cache keeps id 1: {wb_xml}");
    assert_eq!(wb_xml.matches("cacheId=\"2\"").count(), 1, "the range cache takes the id above the real one: {wb_xml}");
    assert!(!wb_xml.contains("cacheId=\"91\""), "a cache id in a comment must not allocate an id: {wb_xml}");
}

#[test]
fn kept_pivot_caches_share_one_pivot_caches_wrapper() {
    // Each kept cache is one element in the workbook's kept content; XLSX holds a single
    // `<pivotCaches>` element, so the saved workbook must carry one wrapper listing both, never
    // two sibling wrappers.
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let mut second = spec();
    second.name = "ModelPivot2".into();
    second.cache_id = 5;
    second.connection_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).unwrap();

    let parts = entries(&write_xlsx(&wb).unwrap());
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCaches").count(), 1, "one wrapper: {wb_xml}");
    assert_eq!(wb_xml.matches("</pivotCaches>").count(), 1, "the element is not nested: {wb_xml}");
    assert_eq!(wb_xml.matches("cacheId=\"1\"").count(), 1, "the first child is kept: {wb_xml}");
    assert_eq!(wb_xml.matches("cacheId=\"5\"").count(), 1, "the second kept child is kept: {wb_xml}");
}

#[test]
fn an_existing_connections_part_is_reused_and_patched() {
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"4\" name=\"Query - Sales\" type=\"1\"/></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 7;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("Query - Sales"), "the existing connection was dropped");
    assert!(connections.contains("id=\"7\""), "{connections}");
    assert!(connections.contains("name=\"ThisWorkbookDataModel\""), "{connections}");
    // The cache points at the connection the file really declares.
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"7\""));
    // And the file still opens with a single connections part.
    assert_eq!(parts.keys().filter(|n| n.eq_ignore_ascii_case("xl/connections.xml")).count(), 1);
}

#[test]
fn an_existing_model_connection_id_wins() {
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"/></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 3;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"1\""));
}

#[test]
fn empty_workbooks_read_as_no_model_pivots() {
    let bytes = write_xlsx(&Workbook::new()).unwrap();
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.is_empty());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_range_pivot_cache_is_skipped_with_a_warning() {
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="worksheet"><worksheetSource ref="A1:B2" sheet="Data"/></cacheSource><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="A3:B4" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        (
            "xl/pivotTables/_rels/pivotTable1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#,
        ),
    ];
    let bytes = minimal("", &parts, "", "");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("worksheet PivotTable cache")), "{:?}", report.warnings);
}

#[test]
fn malformed_pivot_parts_warn_instead_of_panicking() {
    let sheet_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#;
    let table_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#;
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    for (name, table) in [
        ("not a pivot table", r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#),
        (
            "no location",
            r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"/>"#,
        ),
        (
            "bad location",
            r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="not a range"/></pivotTableDefinition>"#,
        ),
    ] {
        let parts = [
            ("xl/pivotTables/pivotTable1.xml", table),
            ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
            ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels),
            ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
        ];
        let bytes = minimal("", &parts, "", "");
        let (pivots, report) = read_model_pivots(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(pivots.is_empty(), "{name}: {:?}", pivots);
        assert!(!report.warnings.is_empty(), "{name}: no warning");
    }

    // A field index that no cache field has is dropped, not trusted.
    let huge = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="A3"/><pivotFields count="1"><pivotField axis="axisRow"/></pivotFields><rowFields count="1"><field x="4294967295"/></rowFields><pivotFields><pivotField axis="axisCol"/></pivotFields><colFields count="1"><field x="-2"/></colFields><dataFields count="1"><dataField fld="4294967295"/></dataFields></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", huge),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
    ];
    let bytes = minimal("", &parts, "", "");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert!(pivots[0].spec.row_fields.is_empty());
    assert!(pivots[0].spec.column_fields.is_empty());
    assert!(pivots[0].spec.values.is_empty());

    // A cache part that is not XML at all is a hard error, never a panic.
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="A3"/></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", "<not xml"),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
    ];
    let bytes = minimal("", &parts, "", "");
    let err = read_model_pivots(&bytes).expect_err("invalid XML must fail");
    assert!(matches!(err, IoError::Xml(_)), "{err:?}");
}

#[test]
fn deeply_nested_pivot_xml_is_refused() {
    let mut cache = String::from(r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#);
    for _ in 0..600 {
        cache.push_str("<a>");
    }
    cache.push_str("</pivotCacheDefinition>");
    let sheet_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#;
    let table_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="A3"/></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", &cache),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
    ];
    let bytes = minimal("", &parts, "", "");
    assert!(matches!(read_model_pivots(&bytes), Err(IoError::Xml(_))));
}

#[allow(clippy::type_complexity)] // Each case carries the mutation that makes the spec invalid.
#[test]
fn invalid_specs_are_refused_before_anything_is_written() {
    let mutations: Vec<(&str, Box<dyn Fn(&mut ModelPivotSpec)>)> = vec![
        ("unknown column", Box::new(|s| s.row_fields.push(field("Sales", "Nope")))),
        ("twice on an axis", Box::new(|s| s.column_fields.push(field("Sales", "Region")))),
        (
            "not a declared measure",
            Box::new(|s| s.values.push(ModelPivotValue { measure: "Nope".into(), caption: String::new(), number_format: None })),
        ),
        ("no name", Box::new(|s| s.name = "  ".into())),
        ("filter on an axis", Box::new(|s| s.filters[0].field = field("Sales", "Region"))),
        ("filter keeps nothing", Box::new(|s| s.filters[0].allowed.clear())),
    ];
    for (why, change) in mutations {
        let mut wb = workbook();
        let mut spec = spec();
        change(&mut spec);
        let err = write_model_pivot(&mut wb, "Pivot", at("A1"), &spec, &report(), None).expect_err(why);
        assert!(matches!(err, IoError::Format(_)), "{why}: {err:?}");
        // The workbook is untouched: no cell, no kept content.
        assert_eq!(wb.sheet(1).map(|s| s.value(at("A1"))), Some(Value::default()), "{why}");
        assert!(wb.preserved.is_none(), "{why}");
    }
    // A missing sheet, and a report that runs off the grid.
    let mut wb = workbook();
    assert!(write_model_pivot(&mut wb, "Nope", at("A1"), &spec(), &report(), None).is_err());
    assert!(write_model_pivot(&mut wb, "Pivot", at("XFD1048576"), &spec(), &report(), None).is_err());
}

#[test]
fn excel_shaped_cache_and_table_are_understood() {
    // The shape Excel 16 writes for a model PivotTable: all hierarchies in the cache, only the used
    // fields as cache fields, the pivot fields in the same order as the cache fields, a page filter
    // named by its member (the shared items are empty), and an implicit count measure.
    let cache = r#"<?xml version="1.0"?>
<pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" saveData="0" refreshedVersion="8" minRefreshableVersion="3" recordCount="0" supportSubquery="1" supportAdvancedDrill="1"><cacheSource type="external" connectionId="1"/><cacheFields count="4"><cacheField name="[Sales].[Region].[Region]" caption="Region" numFmtId="0" hierarchy="3" level="1"><sharedItems count="2"><s v="East"/><s v="West"/></sharedItems></cacheField><cacheField name="[Products].[Category].[Category]" caption="Category" numFmtId="0" hierarchy="2" level="1"><sharedItems count="1"><s v="Hardware"/></sharedItems></cacheField><cacheField name="[Customers].[Segment].[Segment]" caption="Segment" numFmtId="0" hierarchy="1" level="1"><sharedItems containsSemiMixedTypes="0" containsNonDate="0" containsString="0"/></cacheField><cacheField name="[Measures].[__XL_Count Sales]" caption="__XL_Count Sales" numFmtId="0" hierarchy="5" level="32767"/></cacheFields><cacheHierarchies count="20"><cacheHierarchy uniqueName="[Customers].[Customer]" caption="Customer" attribute="1" dimensionUniqueName="[Customers]" memberValueDatatype="130"/><cacheHierarchy uniqueName="[Customers].[Segment]" caption="Segment" attribute="1" dimensionUniqueName="[Customers]" count="0" memberValueDatatype="130"/><cacheHierarchy uniqueName="[Products].[Category]" caption="Category" attribute="1" dimensionUniqueName="[Products]" count="1" memberValueDatatype="130"><fieldsUsage count="2"><fieldUsage x="-1"/><fieldUsage x="1"/></fieldsUsage></cacheHierarchy><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" count="2" memberValueDatatype="130"><fieldsUsage count="2"><fieldUsage x="-1"/><fieldUsage x="0"/></fieldsUsage></cacheHierarchy><cacheHierarchy uniqueName="[Sales].[Amount]" caption="Amount" attribute="1" dimensionUniqueName="[Sales]" memberValueDatatype="5"/><cacheHierarchy uniqueName="[Measures].[__XL_Count Sales]" caption="__XL_Count Sales" measure="1" measureGroup="Sales" count="0" oneField="1" hidden="1"><fieldsUsage count="1"><fieldUsage x="3"/></fieldsUsage></cacheHierarchy></cacheHierarchies><kpis count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?>
<pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="42" dataCaption="Values" updatedVersion="8" minRefreshableVersion="3" createdVersion="5" indent="0" outline="1" outlineData="1"><location ref="A3:D9" firstHeaderRow="1" firstDataRow="2" firstDataCol="1" rowPageCount="1" colPageCount="1"/><pivotFields count="4"><pivotField axis="axisRow" showAll="0" defaultSubtotal="0"><items count="2"><item x="0"/><item x="1"/></items></pivotField><pivotField axis="axisCol" showAll="0" defaultSubtotal="0"><items count="1"><item x="0"/></items></pivotField><pivotField axis="axisPage" showAll="0" defaultSubtotal="0"/><pivotField dataField="1" showAll="0" defaultSubtotal="0"/></pivotFields><rowFields count="1"><field x="0"/></rowFields><colFields count="1"><field x="1"/></colFields><pageFields count="1"><pageField fld="2" hier="1" name="[Customers].[Segment].&amp;[SMB]" cap="SMB"/></pageFields><dataFields count="1"><dataField fld="3" subtotal="count" baseField="0" baseItem="0"/></dataFields><pivotTableStyleInfo name="PivotStyleLight16" showRowHeaders="1" showColHeaders="1" showRowStripes="0" showColStripes="0" showLastColumn="1"/><rowHierarchiesUsage count="1"><rowHierarchyUsage hierarchyUsage="3"/></rowHierarchiesUsage><colHierarchiesUsage count="1"><colHierarchyUsage hierarchyUsage="2"/></colHierarchiesUsage></pivotTableDefinition>"#;
    let model = r#"<extLst><ext uri="{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:dataModel><x15:modelTables><x15:modelTable id="Sales" name="Sales" connection="book.xlsx!Sales"/><x15:modelTable id="Products" name="Products" connection="book.xlsx!Products"/><x15:modelTable id="Customers" name="Customers" connection="book.xlsx!Customers"/></x15:modelTables><x15:modelRelationships><x15:modelRelationship fromTable="Sales" fromColumn="Product" toTable="Products" toColumn="Product"/></x15:modelRelationships></x15:dataModel></ext></extLst>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        (
            "xl/pivotTables/_rels/pivotTable1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#,
        ),
    ];
    let bytes = minimal("", &parts, "", model);
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    let spec = &pivots[0].spec;
    assert_eq!(spec.name, "ModelPivot");
    assert_eq!(spec.cache_id, 42);
    assert_eq!(pivots[0].location, at("A3"));
    assert_eq!(spec.row_fields, vec![field("Sales", "Region")]);
    assert_eq!(spec.column_fields, vec![field("Products", "Category")]);
    assert_eq!(spec.filters.len(), 1);
    assert_eq!(spec.filters[0].field, field("Customers", "Segment"));
    assert_eq!(spec.filters[0].allowed, vec![ModelPivotScalar::Text("SMB".into())]);
    // The implicit count measure is not a model measure; the value is reported as unreadable.
    assert!(spec.values.is_empty());
    assert!(spec.measures.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("implicit measures")), "{:?}", report.warnings);
    // Tables: model declaration plus the cache's columns with their data types.
    let products = spec.tables.iter().find(|t| t.name == "Products").unwrap();
    assert_eq!(products.connection, "book.xlsx!Products");
    assert_eq!(products.columns, vec![column("Category", "Category", ModelPivotDataType::Text)]);
    let sales = spec.tables.iter().find(|t| t.name == "Sales").unwrap();
    assert_eq!(sales.columns, vec![column("Region", "Region", ModelPivotDataType::Text), column("Amount", "Amount", ModelPivotDataType::Number)]);
    assert_eq!(spec.relationships.len(), 1);
}

#[test]
fn multi_select_filters_are_read_from_the_field_items() {
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="2"><cacheField name="[Sales].[Region].[Region]" caption="Region" hierarchy="0" level="1"><sharedItems count="3"><s v="East"/><s v="North"/><s v="West"/></sharedItems></cacheField><cacheField name="[Measures].[Total Amount]" caption="Total Amount" hierarchy="1" level="32767"/></cacheFields><cacheHierarchies count="2"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" count="3" memberValueDatatype="130"/><cacheHierarchy uniqueName="[Measures].[Total Amount]" caption="Total Amount" measure="1" measureGroup="Sales" count="0"/></cacheHierarchies></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="MS" cacheId="1"><location ref="A3"/><pivotFields count="2"><pivotField axis="axisPage" multipleItemSelectionAllowed="1" defaultSubtotal="0"><items count="2"><item x="0"/><item x="2"/></items></pivotField><pivotField dataField="1" defaultSubtotal="0"/></pivotFields><pageFields count="1"><pageField fld="0" hier="0" name="[Sales].[Region].[All]" cap="All"/></pageFields><dataFields count="1"><dataField fld="1" subtotal="count" baseField="0" baseItem="0"/></dataFields></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        (
            "xl/pivotTables/_rels/pivotTable1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#,
        ),
    ];
    let bytes = minimal("", &parts, "", "");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert_eq!(pivots[0].spec.filters.len(), 1);
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())]);
    assert_eq!(pivots[0].spec.values[0].measure, "Total Amount");
}

#[test]
fn a_written_multi_value_filter_round_trips_through_the_items() {
    let bytes = written();
    let cache = text(&entries(&bytes), "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("<s v=\"Consumer\"/>") && cache.contains("<s v=\"SMB\"/>"), "{cache}");
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("multipleItemSelectionAllowed=\"1\""), "{table}");
    assert!(table.contains("<items count=\"2\"><item x=\"0\"/><item x=\"1\"/></items>"), "{table}");
    // The DAX measure field carries no shared items.
    assert!(
        !cache.contains(
            "<cacheField name=\"[Measures].[Total Amount]\" caption=\"Amount\" numFmtId=\"0\" hierarchy=\"9\" level=\"32767\"><sharedItems"
        ),
        "{cache}"
    );
}

#[test]
fn a_supplied_model_part_replaces_the_kept_one() {
    // A workbook read from disk keeps `xl/model/item.data`; the caller's bytes carry the session's
    // measures, so attaching must replace the kept part instead of silently keeping the old bytes.
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: crate::pivot_model::MODEL_DATA_PART.to_string(),
        content_type: crate::pivot_model::CT_MODEL_DATA.to_string(),
        data: Arc::from(b"stale model".to_vec()),
        ..Default::default()
    });
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), Some(b"fresh model")).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(parts.get(crate::pivot_model::MODEL_DATA_PART).map(Vec::as_slice), Some(b"fresh model".as_slice()));
}

#[test]
fn axis_fields_are_marked_all_drilled() {
    // Excel refuses the package unless every row/column field is marked fully drilled; the data
    // field must not carry the attribute. Both directions were proven by an Excel bisect.
    let bytes = written();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    for axis in ["axisRow", "axisCol"] {
        let rest = table.split(&format!("axis=\"{axis}\"")).nth(1).expect("an axis field");
        let tag = rest.split('>').next().unwrap_or_default();
        assert!(tag.contains("allDrilled=\"1\""), "{axis} field lacks allDrilled: {tag}");
    }
    let data = table.split("dataField=\"1\"").nth(1).expect("a data field");
    let tag = data.split('>').next().unwrap_or_default();
    assert!(!tag.contains("allDrilled"), "a data field must not be allDrilled: {tag}");
}

#[test]
fn a_single_value_filter_is_named_by_its_member() {
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("SMB".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("name=\"[Customers].[Segment].&amp;[SMB]\" cap=\"SMB\""), "{table}");
    assert!(!table.contains("multipleItemSelectionAllowed"), "{table}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("SMB".into())]);
}

#[test]
fn a_single_value_filter_with_an_ampersand_is_escaped_once() {
    // The member text is escaped as part of the whole attribute: escaping it first made the final
    // attribute escaping turn `&amp;` into `&amp;amp;`, and the value read back as `R&amp;D`.
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("R&D".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("name=\"[Customers].[Segment].&amp;[R&amp;D]\" cap=\"R&amp;D\""), "{table}");
    assert!(!table.contains("&amp;amp;"), "the member is escaped once: {table}");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("R&D".into())], "{:?}", report.warnings);
}

#[test]
fn a_closing_bracket_in_names_and_members_is_doubled_and_read_back() {
    let mut spec = spec();
    spec.relationships.clear();
    spec.tables = vec![ModelPivotTable {
        name: "Sa]les".into(),
        connection: "Sales connection".into(),
        columns: vec![column("Re].[gion", "Region", ModelPivotDataType::Text), column("Seg]ment", "Segment", ModelPivotDataType::Text)],
    }];
    spec.measures[0].table = "Sa]les".into();
    spec.measures[0].name = "Total ]Amount".into();
    spec.values[0].measure = "Total ]Amount".into();
    spec.row_fields = vec![field("Sa]les", "Re].[gion")];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters[0].field = field("Sa]les", "Seg]ment");
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("S]MB".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&bytes);
    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    for name in [
        "uniqueName=\"[Sa]]les].[Re]].[gion]\"",
        "uniqueName=\"[Measures].[Total ]]Amount]\"",
        "name=\"[Sa]]les].[Re]].[gion].[Re]].[gion]\"",
        "dimensionUniqueName=\"[Sa]]les]\"",
        "uniqueName=\"[Sa]]les]\" caption=\"Sa]les\"",
    ] {
        assert!(cache.contains(name), "{name} missing: {cache}");
    }
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("name=\"[Sa]]les].[Seg]]ment].&amp;[S]]MB]\""), "{table}");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    let read = &pivots[0].spec;
    assert_eq!(read.row_fields, spec.row_fields, "{:?}", report.warnings);
    assert_eq!(read.filters[0].field, spec.filters[0].field);
    assert_eq!(read.filters[0].allowed, spec.filters[0].allowed);
    assert_eq!(read.values[0].measure, "Total ]Amount");
}

#[test]
fn a_compact_layout_reads_every_column_member_from_the_single_label_column() {
    // Compact layout writes one label column whatever the number of row fields
    // (`firstDataCol="1"`), so the column members start at offset one, not at `row_fields.len()`.
    let mut spec = spec();
    spec.layout = ModelPivotLayout::Compact;
    spec.row_fields = vec![field("Sales", "Region"), field("Sales", "Customer")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Alice".into()), ModelPivotScalar::Text("Bob".into())],
    ];
    let report = vec![
        vec![Value::text("Segment"), Value::text("Consumer")],
        vec![Value::text("Region"), Value::text("Hardware"), Value::text("Software"), Value::text("Grand Total")],
        vec![Value::text("East"), Value::text("Alice"), Value::number(1.0), Value::number(2.0), Value::number(3.0)],
        vec![Value::text("Grand Total"), Value::number(4.0), Value::number(5.0), Value::number(6.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("firstDataCol=\"1\""), "{table}");
    assert!(table.contains("<colItems count=\"3\">"), "both members and the total: {table}");
    // The column items themselves, not any `<i>` in the table: `rowItems` carries the same
    // `<x v="1"/>`, so a whole-table match would pass even if `colItems` selected nothing.
    let col_items = table.split("<colItems").nth(1).expect("colItems").split("</colItems>").next().unwrap_or_default();
    let entries: Vec<&str> = col_items.split("<i").skip(1).map(|e| e.split("</i>").next().unwrap_or_default()).collect();
    let non_total: Vec<&str> = entries.iter().filter(|e| !e.contains("t=\"grand\"")).copied().collect();
    assert_eq!(non_total.len(), 2, "the two members: {col_items}");
    let member = |entry: &str| entry.split("v=\"").nth(1).and_then(|v| v.split('"').next()).unwrap_or("0").to_string();
    // In report order: the header's first member (index 0), then the second (index 1).
    assert_eq!(member(non_total[0]), "0", "{col_items}");
    assert_eq!(member(non_total[1]), "1", "{col_items}");
}

#[test]
fn zip_is_deterministic() {
    let first = written();
    let second = written();
    let a_parts = entries(&first);
    let b_parts = entries(&second);
    assert_eq!(a_parts.len(), b_parts.len());
    let mut a: Vec<&String> = a_parts.keys().collect();
    let mut b: Vec<&String> = b_parts.keys().collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    for name in &a {
        assert_eq!(a_parts.get(*name), b_parts.get(*name), "{name} differs between two writes");
    }
}

#[test]
fn empty_table_connections_never_produce_an_empty_attribute() {
    let mut spec = spec();
    for table in &mut spec.tables {
        table.connection.clear();
    }
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&bytes);
    let wb = text(&parts, "xl/workbook.xml");
    assert!(!wb.contains("connection=\"\""), "{wb}");
    assert!(!wb.contains("x15:dataModel"), "{wb}");
    // The pivot itself still reads back.
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert_eq!(pivots[0].spec.name, "ModelPivot");
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Region")]);
}

#[test]
fn one_real_connection_keeps_the_extension_but_omits_the_blank_ones() {
    let mut spec = spec();
    spec.tables[0].connection = "WorksheetConnection_book.xlsx!Sales".into();
    spec.tables[1].connection.clear();
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let wb = text(&entries(&bytes), "xl/workbook.xml");
    assert!(wb.contains("<x15:dataModel>"), "{wb}");
    assert!(wb.contains("connection=\"WorksheetConnection_book.xlsx!Sales\""), "{wb}");
    assert!(!wb.contains("connection=\"\""), "{wb}");
}

#[test]
fn connection_names_are_resolved_from_the_kept_connections_part() {
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"/><connection id=\"5\" name=\"Archive!Sales\" type=\"1\"/><connection id=\"2\" name=\"WorksheetConnection_book.xlsx!Sales\" type=\"102\"/><connection id=\"3\" name='WorksheetConnection_book.xlsx!Products' type=\"102\"/><connection id=\"4\" name=\"WorksheetConnection_book.xlsx!Customers\" type=\"102\"/></connections>";
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    for table in &mut spec.tables {
        table.connection.clear();
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert!(wb_xml.contains("<x15:dataModel>"), "{wb_xml}");
    for name in ["WorksheetConnection_book.xlsx!Sales", "WorksheetConnection_book.xlsx!Products", "WorksheetConnection_book.xlsx!Customers"] {
        assert!(wb_xml.contains(&format!("connection=\"{name}\"")), "{name} missing: {wb_xml}");
    }
    assert!(!wb_xml.contains("connection=\"\""), "{wb_xml}");
}

/// A package with a workbook-level data-model database and its `powerPivotData` relationship.
fn with_model_part() -> Vec<u8> {
    with_model_part_data(b"the model database")
}

/// [`with_model_part`] holding `data` as the database.
fn with_model_part_data(data: &[u8]) -> Vec<u8> {
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/>"#;
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{rel}</Relationships>"#
    );
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    super::make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/model/item.data", data),
    ])
}

#[test]
fn the_model_database_survives_a_read_and_save() {
    let bytes = with_model_part();
    let (wb, _) = read_xlsx(&bytes).unwrap();
    assert!(wb.dropped_model.is_none(), "a model within the limit is kept, not recorded as dropped");
    let out = write_xlsx(&wb).unwrap();
    let parts = entries(&out);
    assert_eq!(parts.get("xl/model/item.data").map(Vec::as_slice), Some(&b"the model database"[..]), "parts {:?}", parts.keys().collect::<Vec<_>>());
    let ct = text(&parts, "[Content_Types].xml");
    assert!(ct.contains("Extension=\"data\""), "{ct}");
    let rels = text(&parts, "xl/_rels/workbook.xml.rels");
    assert!(rels.contains("relationships/powerPivotData"), "{rels}");
}

#[test]
fn an_oversized_model_part_refuses_to_save() {
    use crate::passthrough::MAX_KEPT_PART;
    let big = vec![0u8; MAX_KEPT_PART as usize + 1];
    let bytes = with_model_part_data(&big);
    drop(big);
    // Reading still succeeds: parsing the model above the limit is not worth its cost.
    let (wb, report) = read_xlsx(&bytes).expect("an oversized model still opens");
    assert!(
        report.warnings.iter().any(|w| w.contains("powerPivotData") && w.contains("xl/model/item.data") && w.contains("dropped")),
        "the drop is reported: {:?}",
        report.warnings
    );
    let dropped = wb.dropped_model.as_ref().expect("the dropped model is recorded on the workbook");
    assert_eq!(dropped.name, "xl/model/item.data");
    assert_eq!(dropped.size, Some(MAX_KEPT_PART + 1));
    assert!(dropped.reason.contains("too large") && dropped.reason.contains("xl/model/item.data"), "the reason names the limit: {}", dropped.reason);
    assert!(wb.preserved.as_deref().is_none_or(|p| !p.parts.iter().any(|q| q.name == "xl/model/item.data")), "the model part is not kept");

    // Saving refuses instead of writing a package that silently lost the model.
    let error = write_xlsx(&wb).expect_err("saving must lose nothing");
    match &error {
        IoError::DroppedPart { part, reason } => {
            assert_eq!(part, "xl/model/item.data");
            assert!(reason.contains("too large"), "the reason survives: {reason}");
        }
        other => panic!("expected DroppedPart, got {other:?}"),
    }
    let message = error.to_string();
    for needle in ["xl/model/item.data", "too large", "saving is refused"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }
}

#[test]
fn a_model_the_reader_would_not_keep_is_refused_on_attach() {
    let big = vec![0u8; crate::passthrough::MAX_KEPT_PART as usize + 1];
    let mut wb = workbook();
    let error =
        attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), Some(&big)).expect_err("the save could not be reopened and saved again");
    assert!(matches!(error, IoError::TooLarge(_)), "{error:?}");
    assert!(wb.preserved.is_none(), "a refused apply keeps nothing");
}

/// A model part that is within the per-part limit but no longer fits the kept-byte budget the
/// parts kept before it left behind: it is dropped, and the save must refuse just the same.
#[test]
fn a_model_dropped_by_the_keep_budget_refuses_to_save() {
    use crate::passthrough::{KEPT_TOTAL_FOR_TEST, MAX_KEPT_PART, MAX_KEPT_TOTAL};
    let bytes = with_model_part_data(b"the model database");
    // A few bytes of allowance: the model is far below the per-part limit and still does not fit.
    KEPT_TOTAL_FOR_TEST.with(|c| c.set(4));
    let read = read_xlsx(&bytes);
    KEPT_TOTAL_FOR_TEST.with(|c| c.set(MAX_KEPT_TOTAL));
    let (wb, report) = read.expect("a workbook whose keep budget ran out still opens");
    assert!(report.warnings.iter().any(|w| w.contains("powerPivotData") && w.contains("dropped")), "{:?}", report.warnings);
    let dropped = wb.dropped_model.as_ref().expect("the budget drop is recorded on the workbook");
    assert_eq!(dropped.name, "xl/model/item.data");
    assert_eq!(dropped.size, Some(18), "the part is recorded with its size");
    assert!(dropped.size.is_some_and(|size| size <= MAX_KEPT_PART), "the per-part limit is not what dropped it");
    assert!(dropped.reason.contains("too large") && dropped.reason.contains("only 4 are left"), "the reason names the budget: {}", dropped.reason);

    let error = write_xlsx(&wb).expect_err("saving must lose nothing");
    match &error {
        IoError::DroppedPart { part, reason } => {
            assert_eq!(part, "xl/model/item.data");
            assert!(reason.contains("only 4 are left"), "the budget is named: {reason}");
        }
        other => panic!("expected DroppedPart, got {other:?}"),
    }
    let message = error.to_string();
    for needle in ["xl/model/item.data", "only 4 are left", "saving is refused"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }
}

/// The other budget: the kept parts used every slot, so the model behind them is dropped and the
/// save refuses with that reason rather than a size one.
#[test]
fn a_model_dropped_by_the_kept_part_count_refuses_to_save() {
    use crate::passthrough::{KEPT_PARTS_FOR_TEST, MAX_KEPT_PARTS};
    let bytes = with_model_part();
    KEPT_PARTS_FOR_TEST.with(|c| c.set(0));
    let read = read_xlsx(&bytes);
    KEPT_PARTS_FOR_TEST.with(|c| c.set(MAX_KEPT_PARTS));
    let (wb, report) = read.expect("a workbook out of part slots still opens");
    assert!(report.warnings.iter().any(|w| w.contains("powerPivotData") && w.contains("dropped")), "{:?}", report.warnings);
    let dropped = wb.dropped_model.as_ref().expect("the part-count drop is recorded on the workbook");
    assert_eq!(dropped.name, "xl/model/item.data");
    assert!(dropped.reason.contains("too many parts"), "the reason names the part slots: {}", dropped.reason);

    let error = write_xlsx(&wb).expect_err("saving must lose nothing");
    let message = error.to_string();
    for needle in ["xl/model/item.data", "too many parts", "saving is refused"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }
}

#[test]
fn a_workbook_without_a_model_saves_as_before() {
    let mut wb = workbook();
    wb.sheet_mut(0).expect("Sheet1").cells.set(CellRef::new(0, 0), Cell::value(Value::number(1.0)));
    assert!(wb.dropped_model.is_none(), "a workbook that never had a model records nothing");
    let parts = entries(&write_xlsx(&wb).expect("no model means no refusal"));
    assert!(!parts.contains_key("xl/model/item.data"), "parts {:?}", parts.keys().collect::<Vec<_>>());
    let (back, _) = read_xlsx(&entries_to_bytes(&parts)).expect("the package reads back");
    assert_eq!(back.sheet(0).map(|sheet| sheet.value(CellRef::new(0, 0))), Some(Value::number(1.0)));
}

// A `powerPivotData` relationship whose target the package never held: nothing was lost, so the
// read warns but records no drop — later saves still succeed and no model-backed pivot is
// skipped for a model that was never there.
#[test]
fn a_dangling_model_relationship_is_not_recorded_as_dropped() {
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/>"#;
    let ct = r#"<?xml version="1"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let wb = r#"<?xml version="1"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = format!(
        r#"<?xml version="1"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{rel}</Relationships>"#
    );
    let sheet = r#"<?xml version="1"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    let bytes = super::make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ]);
    let (wb, report) = read_xlsx(&bytes).expect("a dangling model relationship still opens");
    assert!(wb.dropped_model.is_none(), "nothing was lost, so nothing is recorded as dropped");
    assert!(
        report.warnings.iter().any(|w| w.contains("powerPivotData") && w.contains("model/item.data") && w.contains("missing")),
        "the dangling target is still warned about: {:?}",
        report.warnings
    );
    write_xlsx(&wb).expect("no recorded drop means the save is not refused");
}

#[test]
fn attach_without_model_data_keeps_the_existing_one() {
    let bytes = with_model_part();
    let (mut wb, _) = read_xlsx(&bytes).unwrap();
    let mut spec = spec();
    for table in &mut spec.tables {
        table.connection.clear();
    }
    attach_model_pivot(&mut wb, "Data", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    assert_eq!(parts.get("xl/model/item.data").map(Vec::as_slice), Some(&b"the model database"[..]));
    assert!(text(&parts, "[Content_Types].xml").contains("Extension=\"data\""));
    let rels = text(&parts, "xl/_rels/workbook.xml.rels");
    assert!(rels.contains("relationships/powerPivotData"), "{rels}");
    // The pivot itself is there too.
    let (pivots, _) = read_model_pivots(&entries_to_bytes(&parts)).unwrap();
    assert_eq!(pivots.len(), 1);
}

fn entries_to_bytes(parts: &HashMap<String, Vec<u8>>) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in parts {
        z.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut z, data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[test]
fn a_zero_cache_id_is_clamped_to_one() {
    let mut spec = spec();
    spec.cache_id = 0;
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&bytes);
    let wb = text(&parts, "xl/workbook.xml");
    assert!(wb.contains("<pivotCache cacheId=\"1\""), "{wb}");
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("cacheId=\"1\""), "{table}");
}

#[test]
fn a_second_pivot_cannot_claim_a_cache_id_in_use() {
    // Both specs keep the default `cache_id`, so the second cache part would have no entry of its
    // own in `<pivotCaches>`: the workbook would map one `cacheId` to two cache parts. Re-applying
    // the same pivot is still fine (it reuses the relationship id), which the update tests cover.
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let sheet = wb.sheet_index("Pivot").expect("the pivot sheet");
    wb.sheet_mut(sheet).expect("the pivot sheet").set_value(at("A12"), Value::text("keep me"));
    let kept_parts = wb.preserved.clone();
    let kept_sheets: Vec<Option<Preserved>> = wb.sheets.iter().map(|s| s.preserved.as_deref().cloned()).collect();

    let mut second = spec();
    second.name = "ModelPivot2".into();
    second.connection_id = 2;
    let error = attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).expect_err("a reused cache id must be refused");
    assert!(format!("{error}").contains("cache id"), "{error}");

    // The refused apply wrote no cell where its report would have gone.
    assert_eq!(wb.sheet(sheet).map(|s| s.value(at("A12"))), Some(Value::text("keep me")), "the refused apply overwrote the sheet");
    // Nor did it leave a part, workbook relationship or `<pivotCaches>` entry of its own behind.
    assert_eq!(wb.preserved, kept_parts, "the refused apply changed the kept pivot parts");
    let sheets_now: Vec<Option<Preserved>> = wb.sheets.iter().map(|s| s.preserved.as_deref().cloned()).collect();
    assert_eq!(sheets_now, kept_sheets, "the refused apply changed the sheet relationships");
    // The kept package still saves as a consistent one.
    assert_package_is_consistent(&write_xlsx(&wb).expect("the kept package still saves"));
}

#[test]
fn an_exhausted_part_namespace_is_an_error_not_a_hang() {
    // `fresh_part_name` walks `start..=u32::MAX` once and then fails: starting at the top with
    // that one candidate claimed, it returns the duplicate-id error instead of saturating (the
    // old `saturating_add(1)` looped on `u32::MAX` forever).
    let p = Preserved {
        parts: vec![PreservedPart {
            name: format!("xl/pivotCache/pivotCacheDefinition{}.xml", u32::MAX),
            content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
            data: Arc::from(b"<x/>" as &[u8]),
            ..Default::default()
        }],
        ..Default::default()
    };
    let error = crate::pivot_model::fresh_part_name_for_test(&p, "xl/pivotCache", "pivotCacheDefinition", ".xml", u32::MAX)
        .expect_err("the only candidate suffix is taken, so the search must fail");
    assert!(format!("{error}").contains("already used by another pivot cache"), "{error}");
}

// ---------------------------------------------------------------- re-applying a pivot

/// A spec whose fields differ from [`spec`]'s, so an update in place is visible in what is read.
fn spec_with_fields(table: &str, column: &str) -> ModelPivotSpec {
    let mut s = spec();
    s.row_fields = vec![field(table, column)];
    s.row_members.clear();
    s.column_fields.clear();
    s.column_members.clear();
    s
}

/// Drops a part the workbook keeps, as a damaged package would have it missing.
fn remove_kept_part(wb: &mut Workbook, name: &str) {
    let p = Arc::make_mut(wb.preserved.as_mut().expect("the workbook keeps content"));
    p.parts.retain(|q| !q.name.eq_ignore_ascii_case(name));
}

/// Every internal relationship target exists in the package and every `<pivotCaches>` entry names
/// a workbook relationship: the integrity a kept package must not lose.
fn assert_package_is_consistent(bytes: &[u8]) {
    let parts = entries(bytes);
    for (name, data) in &parts {
        if !name.ends_with(".rels") {
            continue;
        }
        let src = name.replace("_rels/", "");
        let src = src.trim_end_matches(".rels").to_string();
        let dir = crate::package::split_dir(&src).0;
        let root = crate::xml::parse(data).unwrap_or_else(|e| panic!("{name}: {e}"));
        for r in root.kids("Relationship") {
            if r.attr("TargetMode") == Some("External") {
                continue;
            }
            let target = crate::package::resolve(dir, r.attr("Target").unwrap_or(""));
            assert!(parts.contains_key(&target), "{name}: dangling {target}");
        }
    }
    let wb_xml = crate::xml::parse(parts.get("xl/workbook.xml").expect("no workbook part")).expect("workbook XML");
    if let Some(caches) = wb_xml.child("pivotCaches") {
        let rels = text(&parts, "xl/_rels/workbook.xml.rels");
        for c in caches.kids("pivotCache") {
            let id = c.attr("id").unwrap_or("");
            assert!(!id.is_empty(), "a <pivotCaches> entry has no r:id");
            assert!(rels.contains(&format!("Id=\"{id}\"")), "the <pivotCaches> entry {id} names no workbook relationship");
        }
    }
}

fn pivot_parts(parts: &HashMap<String, Vec<u8>>, dir: &str, stem: &str) -> Vec<String> {
    let mut out: Vec<String> = parts.keys().filter(|n| n.starts_with(&format!("{dir}/{stem}")) && n.ends_with(".xml")).cloned().collect();
    out.sort();
    out
}

#[test]
fn applying_the_same_pivot_twice_updates_it_in_place() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable"), vec!["xl/pivotTables/pivotTable1.xml"]);
    assert_eq!(pivot_parts(&parts, "xl/pivotCache", "pivotCacheDefinition"), vec!["xl/pivotCache/pivotCacheDefinition1.xml"]);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCache ").count(), 1, "{wb_xml}");
    let sheet_rels = text(&parts, "xl/worksheets/_rels/sheet2.xml.rels");
    assert_eq!(sheet_rels.matches("relationships/pivotTable").count(), 1, "{sheet_rels}");
    // The second apply's fields are the ones the package carries.
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(pivots[0].spec.name, "ModelPivot");
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
    assert!(pivots[0].spec.column_fields.is_empty());
    assert_eq!(pivots[0].spec.filters.len(), 1, "the unchanged filter stays");
    assert_package_is_consistent(&bytes);
}

#[test]
fn pivots_with_different_names_stay_separate() {
    let mut wb = workbook();
    let mut second = spec();
    second.name = "ModelPivot2".into();
    second.cache_id = 2;
    second.connection_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable").len(), 2);
    assert_eq!(pivot_parts(&parts, "xl/pivotCache", "pivotCacheDefinition").len(), 2);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCache ").count(), 2, "{wb_xml}");
    let sheet_rels = text(&parts, "xl/worksheets/_rels/sheet2.xml.rels");
    assert_eq!(sheet_rels.matches("relationships/pivotTable").count(), 2, "{sheet_rels}");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 2, "{:?}", report.warnings);
    assert_eq!(pivots[0].spec.name, "ModelPivot");
    assert_eq!(pivots[1].spec.name, "ModelPivot2");
    assert_package_is_consistent(&bytes);
}

#[test]
fn a_stale_pivot_part_is_replaced_without_leaving_dangling_relationships() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    // The name matches but the cache behind it is gone: the part cannot be updated in place.
    remove_kept_part(&mut wb, "xl/pivotCache/pivotCacheDefinition1.xml");
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable").len(), 1);
    assert_eq!(pivot_parts(&parts, "xl/pivotCache", "pivotCacheDefinition").len(), 1);
    assert_eq!(text(&parts, "xl/workbook.xml").matches("<pivotCache ").count(), 1);
    assert_package_is_consistent(&bytes);
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
}

#[test]
fn re_applying_a_saved_pivot_updates_the_reopened_definition() {
    // The reader keeps a model PivotTable's definition with its sheet; the writer keeps its own
    // at the workbook level. A re-apply after a reopen must find either, or it creates a second
    // definition and hits the existing cache id.
    let bytes = written();
    let (mut wb, _) = read_xlsx(&bytes).unwrap();
    let (before, kept_report) = read_kept_model_pivots(&wb).unwrap();
    assert_eq!(before.len(), 1, "{:?}", kept_report.warnings);
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let parts = entries(&saved);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable"), vec!["xl/pivotTables/pivotTable1.xml"]);
    assert_eq!(pivot_parts(&parts, "xl/pivotCache", "pivotCacheDefinition"), vec!["xl/pivotCache/pivotCacheDefinition1.xml"]);
    assert_eq!(text(&parts, "xl/workbook.xml").matches("<pivotCache ").count(), 1);
    assert_package_is_consistent(&saved);
    let (pivots, report) = read_model_pivots(&saved).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
    assert!(pivots[0].spec.column_fields.is_empty());
}

#[test]
fn dropping_a_stale_pivot_keeps_a_cache_another_pivot_binds() {
    // Two definitions share one cache part. The stale one (its `cacheId` is 0) goes, but the
    // cache's part, workbook relationship and `<pivotCache>` entry keep the other pivot usable.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let stale = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="0"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let other = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="1"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let cache_rel = |id: &str| gridcraft_model::PreservedRel {
        id: id.into(),
        rel_type: cache_ty.into(),
        target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        external: false,
    };
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(stale.as_bytes()),
                rels: vec![cache_rel("rId1")],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotTables/pivotTable2.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(other.as_bytes()),
                rels: vec![cache_rel("rId2")],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId20".into(),
            rel_type: cache_ty.into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    let mut updated = spec();
    updated.cache_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &updated, &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    assert!(!p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")), "the stale definition goes");
    assert!(p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable2.xml")), "the other pivot stays");
    assert!(p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")), "the shared cache part stays");
    assert!(
        p.rels.iter().any(|r| r.id == "rId20" && r.target.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the shared cache's relationship stays"
    );
    assert!(
        p.elements.iter().any(|e| e.slot == "pivotCache" && e.xml.contains("cacheId=\"1\"")),
        "the shared <pivotCache> entry stays: {:?}",
        p.elements.iter().map(|e| &e.xml).collect::<Vec<_>>()
    );
}

#[test]
fn a_reopened_pivot_that_names_its_cache_only_by_id_is_updated_in_place() {
    // The reader keeps a definition without its own cache relationship when the workbook's
    // `<pivotCache>` entry resolves its `cacheId`. Re-applying must resolve it too: calling it
    // stale would drop nothing usable, then fail on the cache id the leftover entry still owns.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" originalMarker="yes"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="1"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(table.as_bytes()),
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId20".into(),
            rel_type: cache_ty.into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("the id-only pivot resolves its cache and is updated");
    let saved = write_xlsx(&wb).unwrap();
    let parts = entries(&saved);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable"), vec!["xl/pivotTables/pivotTable1.xml"]);
    assert_eq!(pivot_parts(&parts, "xl/pivotCache", "pivotCacheDefinition"), vec!["xl/pivotCache/pivotCacheDefinition1.xml"]);
    assert_eq!(text(&parts, "xl/workbook.xml").matches("<pivotCache ").count(), 1, "the one binding it already had");
    assert_package_is_consistent(&saved);
}

#[test]
fn dropping_a_stale_pivot_keeps_a_cache_a_sheet_pivot_binds() {
    // The stale definition sits at the workbook's level; the healthy pivot that shares its cache
    // is one the reader kept with its sheet. The cleanup must see it, or the sheet's pivot is
    // written without the cache it reads.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let stale = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="0"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let other = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="1"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let cache_rel = |id: &str| gridcraft_model::PreservedRel {
        id: id.into(),
        rel_type: cache_ty.into(),
        target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        external: false,
    };
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(stale.as_bytes()),
                rels: vec![cache_rel("rId1")],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![cache_rel("rId20")],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    // The other pivot's definition, kept with its sheet, bound to the same cache.
    if let Some(sheet) = wb.sheet_mut(1) {
        sheet.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable9.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(other.as_bytes()),
                rels: vec![cache_rel("rId1")],
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    let mut updated = spec();
    updated.cache_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &updated, &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    assert!(!p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")), "the stale definition goes");
    assert!(
        p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the cache the sheet's pivot binds stays"
    );
    assert!(
        p.rels.iter().any(|r| r.id == "rId20" && r.target.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the shared cache's relationship stays"
    );
    assert!(
        p.elements.iter().any(|e| e.slot == "pivotCache" && e.xml.contains("cacheId=\"1\"")),
        "the shared <pivotCache> entry stays: {:?}",
        p.elements.iter().map(|e| &e.xml).collect::<Vec<_>>()
    );
    let sheet = wb.sheet(1).expect("the pivot sheet");
    let defs = sheet.preserved.as_deref().expect("the sheet's kept parts");
    assert!(defs.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable9.xml")), "the sheet's pivot stays");
}

#[test]
fn updating_a_pivot_shares_no_cache_with_a_pivot_kept_on_a_sheet() {
    // Two pivots share one cache: the edited one at the workbook's level, the other kept with its
    // sheet by the reader. Rewriting the shared bytes in place would leave the sheet's pivot
    // reading field indexes that now point at the edited cache.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" originalMarker="yes"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="1"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let other = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="1"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let cache_rel = |id: &str| gridcraft_model::PreservedRel {
        id: id.into(),
        rel_type: cache_ty.into(),
        target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        external: false,
    };
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(table.as_bytes()),
                rels: vec![cache_rel("rId1")],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![cache_rel("rId20")],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    if let Some(sheet) = wb.sheet_mut(1) {
        sheet.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable9.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(other.as_bytes()),
                rels: vec![cache_rel("rId1")],
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    let original =
        p.parts.iter().find(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")).expect("the shared cache part stays");
    assert!(
        String::from_utf8_lossy(&original.data).contains("originalMarker"),
        "the cache the sheet's pivot reads is not rewritten: {:?}",
        String::from_utf8_lossy(&original.data)
    );
    let caches = pivot_parts(&entries(&write_xlsx(&wb).unwrap()), "xl/pivotCache", "pivotCacheDefinition");
    assert_eq!(caches, vec!["xl/pivotCache/pivotCacheDefinition1.xml", "xl/pivotCache/pivotCacheDefinition2.xml"], "{caches:?}");
    let saved = text(&entries(&write_xlsx(&wb).unwrap()), "xl/workbook.xml");
    assert_eq!(saved.matches("<pivotCache ").count(), 2, "one entry per cache: {saved}");
}

#[test]
fn a_new_pivot_does_not_take_a_part_name_a_sheet_holds() {
    // The reader keeps a reopened pivot's definition and cache with its sheet. An allocator that
    // saw only the workbook's own parts would hand those names out again: the sheet's
    // relationship then points at the new part and one of the two definitions is lost on save.
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="9"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let mut wb = workbook();
    if let Some(sheet) = wb.sheet_mut(1) {
        sheet.preserved = Some(Arc::new(Preserved {
            parts: vec![
                PreservedPart {
                    name: "xl/pivotTables/pivotTable1.xml".into(),
                    content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                    data: Arc::from(table.as_bytes()),
                    ..Default::default()
                },
                PreservedPart {
                    name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                    content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                    data: Arc::from(cache.as_bytes()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }));
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    assert!(
        p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable2.xml")),
        "the new definition takes the next free name: {:?}",
        p.parts.iter().map(|q| &q.name).collect::<Vec<_>>()
    );
    assert!(!p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")), "the sheet's name is not taken");
    assert!(
        p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition2.xml")),
        "the new cache takes the next free name: {:?}",
        p.parts.iter().map(|q| &q.name).collect::<Vec<_>>()
    );
    assert!(!p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")), "the sheet's cache name is not taken");
    let sheet = wb.sheet(1).expect("the pivot sheet");
    let defs = sheet.preserved.as_deref().expect("the sheet's kept parts");
    assert!(defs.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")), "the sheet keeps its own parts");
}

#[test]
fn an_empty_string_member_is_read_back_as_a_selection() {
    // The keyed member name is the selection; its caption is the member's text, which for the
    // empty string is `cap=""`. Reading the empty caption back as `(All)` drops the filter.
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text(String::new())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains(r#"name="[Customers].[Segment].&amp;[]" cap="""#), "{table}");
    let (pivots, rep) = read_model_pivots(&bytes).unwrap();
    let filter = &pivots[0].spec.filters[0];
    assert!(!filter.all, "the empty string is a selection, not (All): {:?}", rep.warnings);
    assert_eq!(filter.allowed, vec![ModelPivotScalar::Text(String::new())]);
}

#[test]
fn a_refused_save_leaves_the_workbook_unchanged() {
    // The model the reader could not keep refuses every save. `write_model_pivot` must refuse
    // before the attach: otherwise the caller gets `DroppedPart` with the report cells already
    // overwritten and the parts attached, and no way to roll that back. Replacement bytes do not
    // clear the refusal — the original model is still lost.
    let mut wb = workbook();
    wb.dropped_model =
        Some(gridcraft_model::preserved::DroppedPart { name: "xl/model/item.data".into(), size: None, reason: "it is too large".into() });
    for model_data in [None, Some(b"replacement model".as_slice())] {
        let err = write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), model_data).expect_err("the refusal stands");
        assert!(matches!(&err, IoError::DroppedPart { part, .. } if part == "xl/model/item.data"), "{err:?}");
    }
    assert!(wb.preserved.is_none(), "nothing was attached");
    let sheet = wb.sheet(1).expect("the pivot sheet");
    assert!(sheet.cells.is_empty(), "no report cells were written");
    let (kept, _) = read_kept_model_pivots(&wb).unwrap();
    assert!(kept.is_empty(), "no pivot was attached");
}

#[test]
fn dropping_a_stale_pivot_keeps_a_cache_a_sheet_pivot_names_by_id() {
    // The stale definition links its cache directly; the healthy sheet-held pivot names the same
    // cache only by the workbook's `cacheId` — the reader keeps such a definition without its
    // relationship. The cleanup must see that user, or the sheet's pivot is saved without the
    // cache it reads.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let stale = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="0"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let other = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="1"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(stale.as_bytes()),
                rels: vec![gridcraft_model::PreservedRel {
                    id: "rId1".into(),
                    rel_type: cache_ty.into(),
                    target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                    external: false,
                }],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId20".into(),
            rel_type: cache_ty.into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    // The healthy pivot: no relationship of its own, the workbook's `cacheId` is all it has.
    if let Some(sheet) = wb.sheet_mut(1) {
        sheet.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable9.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(other.as_bytes()),
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    let mut updated = spec();
    updated.cache_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &updated, &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    assert!(!p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")), "the stale definition goes");
    assert!(
        p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the cache the id-only pivot reads stays"
    );
    assert!(
        p.rels.iter().any(|r| r.id == "rId20" && r.target.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "its relationship stays"
    );
    assert!(
        p.elements.iter().any(|e| e.slot == "pivotCache" && e.xml.contains("cacheId=\"1\"")),
        "its <pivotCache> entry stays: {:?}",
        p.elements.iter().map(|e| &e.xml).collect::<Vec<_>>()
    );
    let sheet = wb.sheet(1).expect("the pivot sheet");
    let defs = sheet.preserved.as_deref().expect("the sheet's kept parts");
    assert!(defs.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable9.xml")), "the id-only pivot stays");
}

#[test]
fn updating_a_pivot_shares_no_cache_a_sheet_pivot_names_by_id() {
    // Two pivots share one cache: the edited one at the workbook's level with its own
    // relationship, the other kept with its sheet and naming the cache only by `cacheId`.
    // Rewriting the shared bytes in place would leave the sheet's pivot reading field indexes
    // that now point at the edited cache.
    let cache_ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" originalMarker="yes"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ModelPivot" cacheId="1"><location ref="A3:B4"/></pivotTableDefinition>"#;
    let other = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Other" cacheId="1"><location ref="A1:B2"/></pivotTableDefinition>"#;
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(table.as_bytes()),
                rels: vec![gridcraft_model::PreservedRel {
                    id: "rId1".into(),
                    rel_type: cache_ty.into(),
                    target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                    external: false,
                }],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache.as_bytes()),
                ..Default::default()
            },
        ],
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId20".into(),
            rel_type: cache_ty.into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="1" r:id="rId20" />"#.into(),
        }],
        ..Default::default()
    }));
    if let Some(sheet) = wb.sheet_mut(1) {
        sheet.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable9.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(other.as_bytes()),
                ..Default::default()
            }],
            ..Default::default()
        }));
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    let original =
        p.parts.iter().find(|q| q.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")).expect("the shared cache part stays");
    assert!(
        String::from_utf8_lossy(&original.data).contains("originalMarker"),
        "the cache the id-only pivot reads is not rewritten: {:?}",
        String::from_utf8_lossy(&original.data)
    );
    let caches = pivot_parts(&entries(&write_xlsx(&wb).unwrap()), "xl/pivotCache", "pivotCacheDefinition");
    assert_eq!(caches, vec!["xl/pivotCache/pivotCacheDefinition1.xml", "xl/pivotCache/pivotCacheDefinition2.xml"], "{caches:?}");
    let saved = text(&entries(&write_xlsx(&wb).unwrap()), "xl/workbook.xml");
    assert_eq!(saved.matches("<pivotCache ").count(), 2, "one entry per cache: {saved}");
}

#[test]
fn replacement_model_bytes_replace_the_part_the_workbook_keeps() {
    // The kept model is named by the workbook's `powerPivotData` relationship —
    // `xl/model/custom.data` in this file. Replacement bytes must go into that part; writing
    // `xl/model/item.data` next to it would save both models and add a second relationship.
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/model/custom.data".into(),
            content_type: crate::pivot_model::CT_MODEL_DATA.into(),
            data: Arc::from(b"old model".as_slice()),
            ..Default::default()
        }],
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId50".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData".into(),
            target: "xl/model/custom.data".into(),
            external: false,
        }],
        ..Default::default()
    }));
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), Some(b"new model")).unwrap();
    let p = wb.preserved.as_deref().unwrap();
    let model = p.parts.iter().find(|q| q.name.eq_ignore_ascii_case("xl/model/custom.data")).expect("the kept model part");
    assert_eq!(&model.data[..], b"new model".as_slice(), "the kept part is replaced in place");
    assert!(
        !p.parts.iter().any(|q| q.name.eq_ignore_ascii_case("xl/model/item.data")),
        "no second model part: {:?}",
        p.parts.iter().map(|q| &q.name).collect::<Vec<_>>()
    );
    assert_eq!(
        p.rels.iter().filter(|r| r.rel_type.ends_with("/powerPivotData")).count(),
        1,
        "one model relationship: {:?}",
        p.rels.iter().map(|r| (&r.rel_type, &r.target)).collect::<Vec<_>>()
    );
}

#[test]
fn a_save_after_two_applies_is_deterministic() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let a_parts = entries(&write_xlsx(&wb).unwrap());
    let b_parts = entries(&write_xlsx(&wb).unwrap());
    let (mut a, mut b): (Vec<&String>, Vec<&String>) = (a_parts.keys().collect(), b_parts.keys().collect());
    a.sort();
    b.sort();
    assert_eq!(a, b);
    for name in a {
        assert_eq!(a_parts.get(name), b_parts.get(name), "{name} differs between two writes");
    }
}

#[test]
fn kept_parts_read_the_same_pivots_as_the_written_package() {
    use crate::read_kept_model_pivots;

    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let package = write_xlsx(&wb).unwrap();
    let (written_parts, _) = read_model_pivots(&package).unwrap();
    let (kept_parts, _) = read_kept_model_pivots(&wb).unwrap();
    // Reading the kept parts never serializes the workbook, so it must answer exactly what the
    // package reader answers: same pivot, same sheet, same anchor, same axes and filters.
    assert_eq!(kept_parts.len(), written_parts.len());
    for (kept, written) in kept_parts.iter().zip(&written_parts) {
        assert_eq!(kept.sheet, written.sheet);
        assert_eq!(kept.location, written.location);
        assert_eq!(kept.spec.name, written.spec.name);
        assert_eq!(kept.spec.row_fields, written.spec.row_fields);
        assert_eq!(kept.spec.column_fields, written.spec.column_fields);
        assert_eq!(kept.spec.filters, written.spec.filters);
        assert_eq!(kept.spec.values, written.spec.values);
        assert_eq!(kept.spec.layout, written.spec.layout);
        assert_eq!(kept.spec.grand_totals, written.spec.grand_totals);
    }
}

#[test]
fn kept_parts_without_a_sheet_owner_or_cache_are_skipped() {
    use crate::read_kept_model_pivots;

    let mut wb = workbook();
    // A PivotTable part no sheet relates to: the field list must not invent one.
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/pivotTables/pivotTable9.xml".into(),
            content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
            data: Arc::from(br#"<pivotTableDefinition name="Orphan" cacheId="9"><location ref="A1:B2"/></pivotTableDefinition>"#.as_slice()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let (parts, report) = read_kept_model_pivots(&wb).unwrap();
    assert!(parts.is_empty());
    assert!(report.warnings.iter().any(|warning| warning.contains("not related from a sheet")), "{:?}", report.warnings);
}

#[test]
fn a_pivot_whose_sheet_was_deleted_does_not_keep_its_cache() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let before = entries(&write_xlsx(&wb).expect("save"));
    assert!(before.keys().any(|name| name.starts_with("xl/pivotTables/pivotTable")), "{:?}", before.keys());
    assert!(before.keys().any(|name| name.starts_with("xl/pivotCache/pivotCacheDefinition")), "{:?}", before.keys());

    // Deleting the sheet leaves the data-model definition at the workbook's level. The save must
    // treat it as the orphan it now is: nothing relates to it, so it and its cache are gone rather
    // than keeping an unused cache and its `<pivotCaches>` binding alive.
    let index = wb.sheet_index("Pivot").expect("the pivot sheet");
    wb.sheets.remove(index);
    let bytes = write_xlsx(&wb).expect("save after the sheet was deleted");
    let after = entries(&bytes);
    assert!(!after.keys().any(|name| name.starts_with("xl/pivotTables/pivotTable")), "the orphan definition was written: {:?}", after.keys());
    assert!(!after.keys().any(|name| name.starts_with("xl/pivotCache/")), "the unused cache was written: {:?}", after.keys());
    let workbook_xml = text(&after, "xl/workbook.xml");
    assert!(!workbook_xml.contains("pivotCacheDefinition"), "the workbook still binds the dropped cache: {workbook_xml}");
    assert_package_is_consistent(&bytes);
}

#[test]
fn kept_parts_read_a_reopened_package_pivots() {
    // The reader keeps a data-model PivotTable with its sheet and the cache with the workbook;
    // read_kept_model_pivots must find both, with the kept x15:dataModel declaration's tables.
    let bytes = written();
    let (wb, _) = read_xlsx(&bytes).expect("the package reads back");
    let (pivots, report) = read_kept_model_pivots(&wb).unwrap();
    assert_eq!(pivots.len(), 1, "warnings: {:?}", report.warnings);
    assert_eq!(pivots[0].spec.name, "ModelPivot");
    assert_eq!(pivots[0].sheet, "Pivot");
    assert!(pivots[0].spec.tables.iter().all(|table| !table.connection.is_empty()), "{:?}", pivots[0].spec.tables);
    assert_eq!(pivots[0].spec.relationships.len(), 2);
}

#[test]
fn a_requested_connection_id_taken_by_another_connection_is_replaced() {
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" name=\"Query - Sales\" type=\"1\"/></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    // `spec()` asks for connection id 1, which the kept query connection already owns.
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("id=\"1\" name=\"Query - Sales\""), "{connections}");
    assert!(connections.contains("id=\"2\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\""), "{connections}");
    // The cache names the id the part really declares.
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""));
}

#[test]
fn an_empty_connections_part_is_extended_and_a_broken_one_refuses_the_apply() {
    // A valid empty root (`<connections …/>`) has no close tag, but it takes the model connection.
    let make = |xml: &str| {
        let mut wb = workbook();
        wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
            parts: vec![gridcraft_model::PreservedPart {
                name: "xl/connections.xml".into(),
                content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
                data: Arc::from(xml.as_bytes().to_vec()),
                ..Default::default()
            }],
            ..Default::default()
        }));
        wb
    };
    let mut wb = make("<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>");
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("name=\"ThisWorkbookDataModel\""), "{connections}");
    assert!(crate::xml::parse(connections.as_bytes()).is_ok(), "the extended part is well-formed: {connections}");

    // A part that is not a connections element cannot take the connection: the refused apply
    // leaves the workbook unchanged.
    let mut wb = make("<connections><connection id=\"1\"");
    let before = wb.preserved.clone();
    let error = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect_err("a broken connections part is refused");
    assert!(format!("{error}").contains("connections.xml"), "{error}");
    assert_eq!(wb.preserved, before, "the refused apply changed the kept parts");
}

#[test]
fn a_connection_id_is_read_through_the_xml_not_by_spacing() {
    // The kept part spells its attribute across a line: the writer must still see id 1 and give the
    // model connection the next free id instead of duplicating it.
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\n  <connection\n      id='1' name='Query - Sales' type='1'/>\n</connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("id=\"2\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\""), "{connections}");
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""));
}

#[test]
fn a_connection_in_another_namespace_is_not_the_model_connection() {
    // The same name and type in another namespace, by the root's prefix and by its own default.
    for other in [
        "<f:connection id='1' name='ThisWorkbookDataModel' type='5'/>",
        "<connection xmlns='urn:other' id='1' name='ThisWorkbookDataModel' type='5'/>",
    ] {
        let mut wb = workbook();
        let kept =
            format!("<connections xmlns='http://schemas.openxmlformats.org/spreadsheetml/2006/main' xmlns:f='urn:other'>{other}</connections>");
        wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
            parts: vec![gridcraft_model::PreservedPart {
                name: "xl/connections.xml".into(),
                content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
                data: Arc::from(kept.into_bytes()),
                ..Default::default()
            }],
            ..Default::default()
        }));
        attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
        let parts = entries(&write_xlsx(&wb).unwrap());
        let connections = text(&parts, "xl/connections.xml");
        assert!(connections.contains("id=\"2\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\""), "{connections}");
        assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""));
    }
}

#[test]
fn row_items_follow_the_rendered_tuples_not_the_field_members() {
    // Two row fields whose rendered combinations are not the full cross product: the item cache
    // lists the three shown tuples, each naming one member per level.
    let mut wb = workbook();
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    let report = vec![
        // One page row (the spec keeps one filter), then the header row, then the data rows.
        vec![Value::text("Segment"), Value::text("Consumer")],
        vec![Value::text("Region"), Value::text("Category"), Value::text("Amount")],
        vec![Value::text("East"), Value::text("Hardware"), Value::number(10.0)],
        vec![Value::text("East"), Value::text("Software"), Value::number(20.0)],
        vec![Value::text("West"), Value::text("Hardware"), Value::number(30.0)],
        vec![Value::text("Grand Total"), Value::default(), Value::number(60.0)],
    ];
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report, None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    let items = table.split("<rowItems").nth(1).unwrap_or_default();
    let items = items.split("</rowItems>").next().unwrap_or_default();
    assert!(items.starts_with(" count=\"4\""), "three tuples plus the total: {items}");
    assert_eq!(items.matches("<i>").count(), 3, "{items}");
    assert_eq!(items.matches("<i t=\"grand\">").count(), 1, "{items}");
    // Each tuple names one member per level; the per-field listing would have written five <i>s.
    assert_eq!(items.matches("<x").count(), 3 * 2 + 1, "{items}");
}

#[test]
fn an_update_leaves_a_cache_another_pivot_shares_untouched() {
    // A file can point two PivotTables at one cache part. Re-applying one must not rewrite the
    // cache the other reads: it keeps that part and gets a cache of its own.
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let mut second = spec();
    second.name = "ModelPivot2".into();
    second.cache_id = 2;
    second.connection_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).unwrap();
    {
        let preserved = Arc::make_mut(wb.preserved.as_mut().expect("the pivots are kept"));
        let first_cache = preserved
            .parts
            .iter()
            .find(|part| part.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml"))
            .expect("cache 1")
            .name
            .clone();
        let second_table = preserved.parts.iter_mut().find(|part| part.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable2.xml")).expect("table 2");
        for rel in &mut second_table.rels {
            if rel.rel_type.ends_with("pivotCacheDefinition") {
                rel.target = first_cache.clone();
            }
        }
        // The definition names the same cache id as the part it now relates to.
        let xml = String::from_utf8_lossy(&second_table.data).replacen("cacheId=\"2\"", "cacheId=\"1\"", 1);
        second_table.data = Arc::from(xml.into_bytes());
    }
    let shared = wb
        .preserved
        .as_deref()
        .and_then(|p| p.parts.iter().find(|part| part.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")))
        .expect("cache 1")
        .data
        .clone();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let preserved = wb.preserved.as_deref().expect("the pivots are kept");
    let shared_now =
        preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")).expect("cache 1").data.clone();
    assert_eq!(shared_now, shared, "the cache the other pivot reads is unchanged");
    assert!(
        preserved.parts.iter().any(|part| part.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition3.xml")),
        "the re-applied pivot has a cache of its own: {:?}",
        preserved.parts.iter().map(|part| part.name.clone()).collect::<Vec<_>>()
    );
    let parts = entries(&write_xlsx(&wb).unwrap());
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCache ").count(), 2, "one entry per cache: {wb_xml}");
    // The second pivot still reads the cache it was pointed at.
    let second_table = text(&parts, "xl/pivotTables/pivotTable2.xml");
    assert!(second_table.contains("cacheId=\"1\""), "the second pivot keeps the shared cache: {second_table}");
}
