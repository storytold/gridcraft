//! Data-model PivotTables: write → read round trips, the package parts Excel needs, attach-and-save
//! persistence, and hostile or absent pivot parts.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Cell, DroppedReason, PivotField, PivotFunc, PivotTable, PivotValue, Sheet, StyleId, Workbook};

use super::minimal;
use crate::{
    IoError, ModelPivotColumn, ModelPivotDataType, ModelPivotFieldRef, ModelPivotFilter, ModelPivotLayout, ModelPivotMeasure, ModelPivotRelationship,
    ModelPivotReport, ModelPivotRow, ModelPivotRowKind, ModelPivotScalar, ModelPivotSpec, ModelPivotTable, ModelPivotValue, attach_model_pivot,
    attach_model_pivot_report, read_model_pivots, read_xlsx, write_model_pivot, write_model_pivot_report, write_xlsx,
};
use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedRel};

/// The workbook connection a data-model cache names, in the shape Excel writes.
const MODEL_CONNECTIONS: &str = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" keepAlive="1" name="ThisWorkbookDataModel" description="Data Model" type="5"><dbPr connection="Data Model Connection" command="Model" commandType="1"/></connection></connections>"#;
/// The workbook relationship that makes `xl/connections.xml` discoverable by readers.
const MODEL_CONNECTIONS_REL: &str =
    r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#;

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
    z.file_names().filter_map(|name| name.ok().map(|name| name.to_string())).collect()
}

fn entries(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut m = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        if let Ok(name) = f.name() {
            m.insert(name.to_string(), b);
        }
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
    for bytes in [first, second] {
        let parts = entries(&bytes);
        assert!(parts.contains_key("xl/pivotCache/pivotCacheDefinition1.xml"));
        assert!(parts.contains_key("xl/pivotTables/pivotTable1.xml"));
        assert!(text(&parts, "xl/workbook.xml").contains("<pivotCache cacheId=\"1\""));
        let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
        assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
        assert_eq!(pivots[0].spec.name, "ModelPivot");
        assert_eq!(pivots[0].location, at("A3"));
    }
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
fn an_existing_connections_part_is_reused_and_patched() {
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"4\" name=\"Query - Sales\" type=\"1\"/></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            rels: vec![],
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
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"><dbPr connection=\"Data Model Connection\" command=\"Model\" commandType=\"1\"/></connection></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            rels: vec![],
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
fn a_connection_that_only_looks_like_the_model_is_not_reused() {
    // A connection merely named `ThisWorkbookDataModel` does not declare the model, so the reader
    // rejects a cache naming it: the writer adds a connection it classifies as the model instead.
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"/></connections>";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            rels: vec![],
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 1;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("command=\"Model\""), "a real model connection is written: {connections}");
    assert!(connections.contains("id=\"2\""), "the occupied id 1 is left alone: {connections}");
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""));
    // The reader classifies the written connection, so the PivotTable survives a reopen.
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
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
            ("xl/connections.xml", MODEL_CONNECTIONS),
        ];
        let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, "");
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
        ("xl/connections.xml", MODEL_CONNECTIONS),
    ];
    let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, "");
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
        ("xl/connections.xml", MODEL_CONNECTIONS),
    ];
    let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, model);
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
        ("xl/connections.xml", MODEL_CONNECTIONS),
    ];
    let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, "");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert_eq!(pivots[0].spec.filters.len(), 1);
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())]);
    assert_eq!(pivots[0].spec.values[0].measure, "Total Amount");
}

#[test]
fn unsupported_shared_item_keeps_later_source_item_indexes() {
    let cache = r##"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="2"><cacheField name="[Sales].[Region].[Region]" caption="Region" hierarchy="0" level="1"><sharedItems count="3"><e v="#N/A"/><s v="East"/><s v="West"/></sharedItems></cacheField><cacheField name="[Measures].[Total Amount]" caption="Total Amount" hierarchy="1" level="32767"/></cacheFields><cacheHierarchies count="2"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" count="3" memberValueDatatype="130"/><cacheHierarchy uniqueName="[Measures].[Total Amount]" caption="Total Amount" measure="1" measureGroup="Sales" count="1" memberValueDatatype="5"/></cacheHierarchies></pivotCacheDefinition>"##;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ErrPage" cacheId="1"><location ref="A3"/><pivotFields count="2"><pivotField axis="axisPage" showAll="0"><items count="3"><item x="1"/></items></pivotField><pivotField dataField="1" showAll="0"/></pivotFields><pageFields count="1"><pageField fld="0" item="1" hier="0"/></pageFields><dataFields count="1"><dataField fld="1" subtotal="count" baseField="0" baseItem="0"/></dataFields></pivotTableDefinition>"#;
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
        ("xl/connections.xml", MODEL_CONNECTIONS),
    ];
    let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, "");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("East".into())], "source item index 1 selects East");
}

#[test]
fn hidden_multi_select_page_items_are_excluded_by_both_readers() {
    let mut spec = spec();
    spec.row_fields.clear();
    spec.row_members.clear();
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters = vec![ModelPivotFilter {
        field: field("Customers", "Segment"),
        allowed: vec![ModelPivotScalar::Text("Consumer".into()), ModelPivotScalar::Text("SMB".into())],
        include_blank: false,
        all: false,
    }];
    let report = vec![vec![Value::text("Segment"), Value::text("Consumer")], vec![Value::text("Total Amount"), Value::number(10.0)]];
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report, None).unwrap();
    let baseline_bytes = write_xlsx(&wb).unwrap();
    let (baseline, _) = read_model_pivots(&baseline_bytes).unwrap();
    assert_eq!(baseline[0].spec.filters[0].allowed.len(), 2);
    let expected = vec![baseline[0].spec.filters[0].allowed[0].clone()];
    let preserved = Arc::make_mut(wb.preserved.as_mut().unwrap());
    let part = preserved.parts.iter_mut().find(|part| part.name.starts_with("xl/pivotTables/")).expect("pivot table part");
    let xml = String::from_utf8(part.data.to_vec()).unwrap();
    assert!(xml.contains("multipleItemSelectionAllowed=\"1\""), "{xml}");
    let hidden = xml.replacen("<item x=\"1\"/>", "<item x=\"1\" h=\"1\"/>", 1);
    assert_ne!(hidden, xml, "the generated page field has a second item");
    part.data = Arc::from(hidden.into_bytes());
    let bytes = write_xlsx(&wb).unwrap();
    let (written, _) = read_model_pivots(&bytes).unwrap();
    let (kept, _) = crate::read_kept_model_pivots(&wb).unwrap();
    assert_eq!(written[0].spec.filters[0].allowed, expected, "package reader excludes the hidden item");
    assert_eq!(kept[0].spec.filters[0].allowed, expected, "kept-parts reader excludes the hidden item");
}

#[test]
fn supplied_measure_and_value_number_formats_are_written_and_applied() {
    for (label, structured, override_format, expected_format) in [
        ("cells default", false, None, "0.00%"),
        ("report default", true, None, "0.00%"),
        ("cells override", false, Some("0.000%"), "0.000%"),
        ("report override", true, Some("0.000%"), "0.000%"),
    ] {
        let mut spec = spec();
        spec.measures[0].number_format = Some("0.00%".into());
        spec.values[0].number_format = override_format.map(str::to_string);
        let cells = report();
        let mut wb = workbook();
        let bytes = if structured {
            let report = ModelPivotReport { cells: cells.clone(), ..Default::default() };
            write_model_pivot_report(&mut wb, "Pivot", at("A3"), &spec, &report, None).unwrap()
        } else {
            write_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &cells, None).unwrap()
        };
        let parts = entries(&bytes);
        let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
        let data_field = table.split("<dataField ").nth(1).expect("data field").split("/>").next().expect("data field end");
        assert!(data_field.contains("numFmtId=\""), "{label}: {data_field}");
        if override_format.is_some() {
            assert!(text(&parts, "xl/styles.xml").contains("0.000%"), "{label}: custom format registered");
        }
        let (reopened, _) = read_xlsx(&bytes).unwrap();
        let style = reopened.styles.get(reopened.sheet(1).unwrap().style_id(at("B5")));
        assert_eq!(style.num_fmt.as_str(), expected_format, "{label}");
        let (pivots, _) = read_model_pivots(&bytes).unwrap();
        assert_eq!(pivots[0].spec.values[0].number_format.as_deref(), Some(expected_format), "{label}: package reader format");
        let (kept, _) = crate::read_kept_model_pivots(&wb).unwrap();
        assert_eq!(kept[0].spec.values[0].number_format.as_deref(), Some(expected_format), "{label}: kept reader format");
    }
}

#[test]
fn kept_pivot_outside_pivot_tables_directory_is_read() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let preserved = Arc::make_mut(wb.preserved.as_mut().unwrap());
    preserved.parts.iter_mut().find(|part| part.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")).expect("pivot table part").name =
        "xl/custom/p.xml".into();
    let sheet = Arc::make_mut(&mut wb.sheets[1]);
    let sheet_preserved = Arc::make_mut(sheet.preserved.as_mut().unwrap());
    for rel in &mut sheet_preserved.rels {
        if rel.rel_type.ends_with("/pivotTable") {
            rel.target = "xl/custom/p.xml".into();
        }
    }
    let (kept, _) = crate::read_kept_model_pivots(&wb).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].spec.name, "ModelPivot");
}

#[test]
fn distinct_value_captions_round_trip_through_data_fields() {
    let mut spec = spec();
    spec.values = vec![
        ModelPivotValue { measure: "Total Amount".into(), caption: "Current".into(), number_format: None },
        ModelPivotValue { measure: "Total Amount".into(), caption: "Comparison".into(), number_format: None },
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    let captions: Vec<&str> = pivots[0].spec.values.iter().map(|value| value.caption.as_str()).collect();
    assert_eq!(captions, vec!["Current", "Comparison"]);
}

#[test]
fn cells_only_tabular_prefix_blanks_are_a_subtotal_row() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members =
        vec![vec![ModelPivotScalar::Text("East".into())], vec![ModelPivotScalar::Text("Widget".into()), ModelPivotScalar::Text("Gadget".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.row_subtotals = true;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Category"), Value::text("Amount")],
        vec![Value::text("East"), Value::Empty, Value::number(30.0)],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
        vec![Value::text("East"), Value::text("Gadget"), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("<i t=\"default\">"), "the blank-suffix prefix row is a subtotal: {table}");
}

#[test]
fn cells_only_tabular_blank_leaf_resolves_the_blank_shared_item() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Blank]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![vec![Value::text("Region"), Value::text("Amount")], vec![Value::Empty, Value::number(10.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report, None).expect("blank data leaf");
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("<rowItems count=\"1\">"), "{table}");
}

#[test]
fn cells_only_columns_without_row_fields_infer_offsets() {
    let mut layout_spec = spec();
    layout_spec.row_fields.clear();
    layout_spec.row_members.clear();
    layout_spec.filters.clear();
    layout_spec.column_fields = vec![field("Products", "Category")];
    layout_spec.column_members = vec![vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())]];
    layout_spec.layout = ModelPivotLayout::Tabular;
    layout_spec.row_subtotals = false;
    layout_spec.column_subtotals = false;
    layout_spec.grand_totals = false;
    let report = vec![vec![Value::text("Hardware"), Value::text("Software")], vec![Value::number(10.0), Value::number(20.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &layout_spec, &report, None).expect("columns-only report");
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("firstHeaderRow=\"0\" firstDataRow=\"1\""), "{table}");
    assert!(table.contains("<colItems count=\"2\">"), "{table}");

    let mut filtered = spec();
    filtered.row_fields.clear();
    filtered.row_members.clear();
    filtered.column_fields = vec![field("Products", "Category")];
    filtered.column_members = vec![vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())]];
    filtered.layout = ModelPivotLayout::Tabular;
    filtered.row_subtotals = false;
    filtered.column_subtotals = false;
    filtered.grand_totals = false;
    let report = vec![
        vec![Value::text("Segment"), Value::text("Consumer")],
        vec![Value::text("Hardware"), Value::text("Software")],
        vec![Value::number(10.0), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &filtered, &report, None).expect("filtered columns-only report");
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("firstHeaderRow=\"1\" firstDataRow=\"2\""), "{table}");
    assert!(table.contains("<colItems count=\"2\">"), "{table}");
}

#[test]
fn literal_member_whitespace_is_preserved_for_exact_matching() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("East ".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Amount")],
        vec![Value::text("East"), Value::number(10.0)],
        vec![Value::text("East "), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("row items").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<x v=\"1\"/>"), "the trailing-space member uses shared item 1: {body}");
}

#[test]
fn reapplying_a_smaller_pivot_clears_obsolete_cells() {
    let mut wb = workbook();
    let large = report();
    write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &large, None).unwrap();
    wb.sheet_mut(1).unwrap().set_value(at("E3"), Value::text("keep"));
    let small = vec![vec![Value::text("Region"), Value::text("Hardware")], vec![Value::text("East"), Value::number(10.0)]];
    let bytes = write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &small, None).unwrap();
    assert_eq!(wb.sheet(1).unwrap().value(at("A5")), Value::Empty, "the old report row is cleared");
    assert_eq!(wb.sheet(1).unwrap().value(at("E3")), Value::text("keep"), "cells outside the old report stay");
    let (reopened, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(reopened.sheet(1).unwrap().value(at("A5")), Value::Empty);
    assert_eq!(reopened.sheet(1).unwrap().value(at("E3")), Value::text("keep"));
}

#[test]
fn missing_retained_content_checks_every_copy_of_a_shared_source_path() {
    let expected = std::collections::BTreeSet::from(["xl/printersettings/printersettings1.bin".to_string()]);
    let written = HashMap::from([(
        "xl/printersettings/printersettings1.bin".to_string(),
        vec!["xl/printerSettings/printerSettings1.bin".to_string(), "xl/printerSettings/printerSettings2.bin".to_string()],
    )]);
    let kept = std::collections::BTreeSet::from(["xl/printersettings/printersettings1.bin".to_string()]);
    assert_eq!(crate::pivot_model::missing_retained_content(&expected, &written, &kept).as_deref(), Some("xl/printersettings/printersettings2.bin"));
}

#[test]
fn writer_reports_every_emitted_copy_of_a_shared_source_path() {
    let settings = |bytes: &'static [u8]| PreservedPart {
        name: "xl/printerSettings/printerSettings1.bin".into(),
        content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings".into(),
        data: Arc::from(bytes),
        ..Default::default()
    };
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().name = "First".into();
    wb.sheet_mut(0).unwrap().preserved = Some(Arc::new(Preserved { parts: vec![settings(&[1, 2, 3])], ..Default::default() }));
    let mut second = Sheet::new("Second");
    second.preserved = Some(Arc::new(Preserved { parts: vec![settings(&[4, 5, 6])], ..Default::default() }));
    wb.sheets.push(Arc::new(second));
    let (_, copies) = crate::write_xlsx_with_kept_names(&wb).unwrap();
    let emitted = copies
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("xl/printerSettings/printerSettings1.bin"))
        .map(|(_, names)| names)
        .expect("source path");
    assert_eq!(emitted.len(), 2, "both emitted copies are reported: {emitted:?}");
}

#[test]
fn reapplying_a_pivot_clears_a_previous_number_format() {
    let mut wb = workbook();
    let mut formatted = spec();
    formatted.measures[0].number_format = Some("0.00%".into());
    write_model_pivot(&mut wb, "Pivot", at("A3"), &formatted, &report(), None).unwrap();
    let bytes = write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let (reopened, _) = read_xlsx(&bytes).unwrap();
    let style = reopened.styles.get(reopened.sheet(1).unwrap().style_id(at("B5")));
    assert_eq!(style.num_fmt.as_str(), "General");
}

#[test]
fn location_inference_includes_a_leading_top_subtotal() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members =
        vec![vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())], vec![ModelPivotScalar::Text("Widget".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = true;
    spec.subtotal_top = true;
    spec.grand_totals = false;
    spec.measures[0].number_format = Some("0.00%".into());
    let report = vec![
        vec![Value::text("Region"), Value::text("Category"), Value::text("Total Amount")],
        vec![Value::text("East Total"), Value::text(""), Value::number(30.0)],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let parts = entries(&bytes);
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    let location = table.split("<location ").nth(1).expect("location").split("/>").next().expect("location end");
    assert!(location.contains("firstHeaderRow=\"0\""), "{location}");
    assert!(location.contains("firstDataRow=\"1\""), "{location}");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("two body rows").split("</rowItems>").next().expect("row items end");
    assert!(body.starts_with("<i t=\"default\"><x/></i>"), "the subtotal names its prefix member and omits the blank field: {body}");
    assert!(body.contains("<i><x v=\"0\"/><x v=\"0\"/></i>"), "{body}");
    assert!(!body.contains("4294967295"), "no UNKNOWN_ITEM sentinel is written: {body}");
    let (reopened, _) = read_xlsx(&bytes).unwrap();
    let subtotal_style = reopened.styles.get(reopened.sheet(1).unwrap().style_id(at("C2")));
    assert_eq!(subtotal_style.num_fmt.as_str(), "0.00%");
}

#[test]
fn tabular_empty_text_member_resolves_to_its_shared_item() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![vec![Value::text("Region"), Value::text("Total Amount")], vec![Value::text(""), Value::number(10.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"1\">").nth(1).expect("one body row").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i><x/></i>"), "the empty-text member resolves to shared item 0: {body}");
}

#[test]
fn outline_omitted_ancestor_inherits_the_preceding_leaf_index() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Sales", "Product")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Widget".into()), ModelPivotScalar::Text("Gadget".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Outline;
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Product"), Value::text("Total Amount")],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
        vec![Value::text(""), Value::text("Gadget"), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("two body rows").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i><x v=\"0\"/><x v=\"1\"/></i>"), "the blank outer cell inherits East: {body}");
    assert!(!body.contains("4294967295"), "no UNKNOWN_ITEM sentinel is written: {body}");
}

#[test]
fn outline_subtotal_leading_blank_keeps_later_member_position() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Sales", "Product")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Widget".into()), ModelPivotScalar::Text("Gadget".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Outline;
    spec.row_subtotals = true;
    spec.subtotal_top = false;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Product"), Value::text("Total Amount")],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
        vec![Value::text(""), Value::text("Widget Total"), Value::number(30.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("two body rows").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i t=\"default\"><x v=\"1048832\"/><x v=\"0\"/></i>"), "the leading position is kept for the later field: {body}");
    assert!(!body.contains("4294967295"), "no UNKNOWN_ITEM sentinel is written: {body}");
}

#[test]
fn a_whole_label_matches_before_a_separator_part() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.column_fields = vec![field("Products", "Category")];
    spec.column_members = vec![vec![ModelPivotScalar::Text("A".into()), ModelPivotScalar::Text("A|B".into())]];
    spec.filters.clear();
    spec.grand_totals = false;
    let report = vec![vec![Value::text("Region"), Value::text("A|B")], vec![Value::text("East"), Value::number(10.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"1\">").nth(1).expect("one column item").split("</colItems>").next().expect("col items end");
    assert!(body.contains("<i><x v=\"1\"/></i>"), "the whole label A|B names member 1, not part A: {body}");
}

#[test]
fn a_column_measure_suffix_is_not_part_of_the_member_label() {
    let mut spec = spec();
    spec.measures.push(ModelPivotMeasure {
        table: "Sales".into(),
        name: "Total Quantity".into(),
        formula: "SUM(Sales[Amount])".into(),
        number_format: None,
    });
    spec.values.push(ModelPivotValue { measure: "Total Quantity".into(), caption: "Quantity".into(), number_format: None });
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.column_fields = vec![field("Products", "Category")];
    spec.column_members = vec![vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Hardware | Amount".into())]];
    spec.filters.clear();
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Hardware | Amount"), Value::text("Hardware | Quantity")],
        vec![Value::text("East"), Value::number(10.0), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"2\">").nth(1).expect("two column items").split("</colItems>").next().expect("col items end");
    assert!(body.contains("<i i=\"0\"><x/></i>"), "Hardware | Amount names member Hardware: {body}");
    assert!(body.contains("<i i=\"1\"><x v=\"0\"/></i>"), "Hardware | Quantity names member Hardware: {body}");
}

#[test]
fn overlapping_measure_suffixes_strip_only_the_physical_columns_measure() {
    let mut spec = spec();
    spec.measures.push(ModelPivotMeasure {
        table: "Sales".into(),
        name: "Hardware | Amount".into(),
        formula: "SUM(Sales[Amount])".into(),
        number_format: None,
    });
    spec.values.push(ModelPivotValue { measure: "Hardware | Amount".into(), caption: "Hardware | Amount".into(), number_format: None });
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.column_fields = vec![field("Products", "Category"), field("Customers", "Segment")];
    spec.column_members = vec![vec![ModelPivotScalar::Text("US".into())], vec![ModelPivotScalar::Text("Hardware".into())]];
    spec.filters.clear();
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("US | Hardware | Amount"), Value::text("US | Hardware | Hardware | Amount")],
        vec![Value::text("East"), Value::number(10.0), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"2\">").nth(1).expect("two physical columns").split("</colItems>").next().expect("col items end");
    assert!(body.contains("<i i=\"0\"><x/><x v=\"0\"/></i>"), "both column fields resolve US and Hardware: {body}");
    assert!(body.contains("<i i=\"1\"><x v=\"0\"/><x v=\"0\"/></i>"), "both column fields resolve US and Hardware: {body}");
}

#[test]
fn an_empty_column_header_keeps_its_physical_position() {
    let mut spec = spec();
    spec.measures.push(ModelPivotMeasure {
        table: "Sales".into(),
        name: "Total Quantity".into(),
        formula: "SUM(Sales[Amount])".into(),
        number_format: None,
    });
    spec.values.push(ModelPivotValue { measure: "Total Quantity".into(), caption: "Quantity".into(), number_format: None });
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.grand_totals = false;
    let report =
        vec![vec![Value::text("Region"), Value::Empty, Value::text("Quantity")], vec![Value::text("East"), Value::number(10.0), Value::number(20.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body =
        table.split("<colItems count=\"2\">").nth(1).expect("two physical measure columns").split("</colItems>").next().expect("col items end");
    assert!(body.contains("<i i=\"0\"/>"), "the first measure item remains: {body}");
    assert!(body.contains("<i i=\"1\"/>"), "the second measure item remains: {body}");
}

#[test]
fn outline_does_not_inherit_for_a_deepest_empty_text_leaf() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Outline;
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Total Amount")],
        vec![Value::text("East"), Value::number(10.0)],
        vec![Value::text(""), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("two body rows").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i><x v=\"1\"/></i>"), "the deepest empty-text leaf resolves its own member: {body}");
}

#[test]
fn omitted_empty_cell_stays_distinct_from_an_empty_text_member() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Sales", "Product")];
    spec.row_members =
        vec![vec![ModelPivotScalar::Text("East".into())], vec![ModelPivotScalar::Text("Widget".into()), ModelPivotScalar::Text("".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.row_subtotals = true;
    spec.subtotal_top = true;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Product"), Value::text("Total Amount")],
        vec![Value::text("East Total"), Value::Empty, Value::number(30.0)],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
        vec![Value::text("East"), Value::text(""), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"3\">").nth(1).expect("three body rows").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i t=\"default\"><x/></i>"), "the omitted subtotal field is not a named empty-text member: {body}");
    assert!(body.contains("<i><x v=\"0\"/><x v=\"1\"/></i>"), "the empty-text leaf names member 1: {body}");
}

#[test]
fn an_unresolved_label_path_member_is_refused() {
    let mut spec = spec();
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![vec![Value::text("Region"), Value::text("Total Amount")], vec![Value::text("Nowhere"), Value::number(10.0)]];
    let error = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).expect_err("an unresolved member is refused");
    assert!(error.to_string().contains("not among the pivot field's shared items"), "{error}");
}

#[test]
fn location_uses_inferred_header_and_data_offsets() {
    let mut spec = spec();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("Hardware"), Value::text("Software")],
        vec![Value::text("East"), Value::number(10.0), Value::number(20.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let location = table.split("<location ").nth(1).expect("location").split("/>").next().expect("location end");
    assert!(location.contains("firstHeaderRow=\"0\""), "header row is the report's first row: {location}");
    assert!(location.contains("firstDataRow=\"1\""), "body starts at the report's second row: {location}");
    assert!(location.contains("firstDataCol=\"1\""), "first data column follows the row field: {location}");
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
fn a_supplied_model_replaces_the_declared_noncanonical_target() {
    // The workbook's declared Data Model is xl/model/mirror.data; replacement bytes must update
    // that target, not add a second canonical part and relationship.
    let (mut wb, _) = read_xlsx(&with_model_part_at("model/mirror.data", "xl/model/mirror.data", b"old model")).unwrap();
    attach_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), Some(b"fresh model")).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(parts.get("xl/model/mirror.data").map(Vec::as_slice), Some(b"fresh model".as_slice()));
    assert!(!parts.contains_key("xl/model/item.data"), "no second canonical part is added: {:?}", parts.keys().collect::<Vec<_>>());
    let rels = text(&parts, "xl/_rels/workbook.xml.rels");
    assert_eq!(rels.matches("/powerPivotData").count(), 1, "{rels}");
    assert!(rels.contains("mirror.data"), "{rels}");
    assert_eq!(crate::data_model_parts(&bytes).unwrap(), vec!["xl/model/mirror.data".to_string()]);
}

#[test]
fn combined_writer_leaves_the_workbook_unchanged_when_serialization_refuses() {
    let mut wb = workbook();
    wb.dropped_model = Some(gridcraft_model::preserved::DroppedPart {
        name: crate::pivot_model::MODEL_DATA_PART.into(),
        reason: DroppedReason::Unpreservable("missing".into()),
    });
    let before_dropped = wb.dropped_model.clone();
    let before_preserved = wb.preserved.clone();
    let before_cell = wb.sheet(0).unwrap().value(at("A3"));
    let error = write_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), None).expect_err("the save marker refuses");
    assert!(matches!(error, IoError::DroppedPart { .. }), "unexpected error: {error:?}");
    assert_eq!(wb.dropped_model, before_dropped);
    assert_eq!(wb.preserved, before_preserved, "the refused write must not keep parts");
    assert_eq!(wb.sheet(0).unwrap().value(at("A3")), before_cell, "the refused write must not place report cells");
}

#[test]
fn attaching_a_model_that_evicts_retained_content_refuses_before_changing_the_workbook() {
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    let model_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData";
    let custom_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId7".into(),
        rel_type: model_rel.into(),
        target: crate::pivot_model::MODEL_DATA_PART.into(),
        external: false,
    });
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId8".into(),
        rel_type: custom_rel.into(),
        target: "customXml/item1.xml".into(),
        external: false,
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: crate::pivot_model::MODEL_DATA_PART.into(),
        content_type: crate::pivot_model::CT_MODEL_DATA.into(),
        data: Arc::from(vec![b'o'; 100]),
        ..Default::default()
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: "customXml/item1.xml".into(),
        content_type: "application/xml".into(),
        data: Arc::from(vec![b'x'; 200]),
        ..Default::default()
    });
    let before = wb.preserved.clone();
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(350));
    let model = vec![b'm'; 250];
    let result = attach_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), Some(&model));
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("a model that evicts retained content must be refused");
    assert!(error.to_string().contains("customxml/item1.xml"), "{error}");
    assert_eq!(wb.preserved, before, "a refused attachment leaves the workbook untouched");
}

#[test]
fn supplied_model_attachment_keeps_renamed_chart_sheets() {
    let (mut wb, _) = read_xlsx(&super::passthrough_tests::chartsheet_package()).unwrap();
    attach_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), Some(b"fresh model")).expect("attach a model beside chart sheets");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let sheets: Vec<&str> = reopened.preserved.as_ref().unwrap().sheets.iter().map(|s| s.name.as_str()).collect();
    assert!(sheets.contains(&"Chart1") && sheets.contains(&"Last"), "supplied model attachment must retain the renamed chart sheets: {sheets:?}");

    let (mut wb, _) = read_xlsx(&super::passthrough_tests::chartsheet_package()).unwrap();
    let structured = ModelPivotReport { cells: report(), rows: vec![], columns: vec![], header_row: None, data_start: None, data_col: None };
    attach_model_pivot_report(&mut wb, "Data", at("A3"), &spec(), &structured, Some(b"fresh model"))
        .expect("structured attach a model beside chart sheets");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(reopened.preserved.as_ref().unwrap().sheets.len(), 2, "structured attachment must retain the renamed chart sheets");
}

#[test]
fn supplied_model_attachment_allows_orphaned_pivot_cleanup_during_serialization() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("attach the pivot");
    wb.sheets.retain(|sheet| sheet.name != "Pivot");
    let mut other = spec();
    other.name = "Other".into();
    other.cache_id = 2;
    attach_model_pivot(&mut wb, "Data", at("A3"), &other, &report(), Some(b"fresh model"))
        .expect("serialization prunes the orphaned pivot, not a live attachment");
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let tables: Vec<&String> = parts.keys().filter(|name| name.starts_with("xl/pivotTables/") && name.ends_with(".xml")).collect();
    let caches: Vec<&String> = parts.keys().filter(|name| name.starts_with("xl/pivotCache/") && name.ends_with(".xml")).collect();
    assert_eq!(tables.len(), 1, "the orphaned definition is pruned and the live one kept: {tables:?}");
    assert_eq!(caches.len(), 1, "the orphaned cache is pruned and the live one kept: {caches:?}");
}

#[test]
fn attaching_without_model_bytes_allows_writer_chart_sheet_cleanup() {
    let (mut wb, _) = read_xlsx(&super::passthrough_tests::chartsheet_package()).unwrap();
    wb.sheet_mut(0).unwrap().name = "Renamed".into();
    attach_model_pivot(&mut wb, "More", at("A3"), &spec(), &report(), None)
        .expect("the writer intentionally drops the chart sheet whose source sheet was renamed");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let sheets: Vec<String> = reopened.preserved.as_ref().unwrap().sheets.iter().map(|s| s.name.clone()).collect();
    assert!(sheets.iter().any(|name| name == "Last"), "the usable chart sheet is kept: {sheets:?}");
    assert!(!sheets.iter().any(|name| name == "Chart1"), "the intentionally cleaned chart sheet stays gone: {sheets:?}");
}

#[test]
fn reusing_the_existing_model_refuses_attachment_that_would_drop_the_new_pivot() {
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    let model_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData";
    let custom_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId7".into(),
        rel_type: model_rel.into(),
        target: crate::pivot_model::MODEL_DATA_PART.into(),
        external: false,
    });
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId8".into(),
        rel_type: custom_rel.into(),
        target: "customXml/item1.xml".into(),
        external: false,
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: crate::pivot_model::MODEL_DATA_PART.into(),
        content_type: crate::pivot_model::CT_MODEL_DATA.into(),
        data: Arc::from(vec![b'o'; 100]),
        ..Default::default()
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: "customXml/item1.xml".into(),
        content_type: "application/xml".into(),
        data: Arc::from(vec![b'x'; 200]),
        ..Default::default()
    });
    let mut probe = wb.clone();
    attach_model_pivot(&mut probe, "Pivot", at("A3"), &spec(), &report(), None).expect("probe attach");
    let probe_bytes = write_xlsx(&probe).unwrap();
    let probe_parts = entries(&probe_bytes);
    let new_parts: Vec<String> = probe_parts
        .keys()
        .filter(|name| (name.starts_with("xl/pivotTables/") || name.starts_with("xl/pivotCache/")) && name.ends_with(".xml"))
        .map(|name| name.to_ascii_lowercase())
        .collect();
    assert!(!new_parts.is_empty(), "the probe writes a pivot definition and cache");
    let total: usize = probe.preserved.as_deref().unwrap().parts.iter().map(|part| part.data.len()).fold(0usize, usize::saturating_add) + 8_192;
    let mut budget = None;
    for step in 0..=total / 8 {
        let bytes = step * 8;
        crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(bytes));
        let (reopened, _) = read_xlsx(&probe_bytes).unwrap();
        let kept_names = crate::preserved_names(&reopened);
        let pre_kept = kept_names.contains("xl/model/item.data") && kept_names.contains("customxml/item1.xml");
        let new_kept = new_parts.iter().all(|name| kept_names.contains(name));
        if pre_kept && !new_kept && reopened.dropped_model.is_none() {
            budget = Some(bytes);
            break;
        }
    }
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let budget = budget.expect("a budget keeping pre-existing content but dropping a new pivot part exists");
    let target = wb.sheet_index("Pivot").expect("Pivot worksheet");
    let before = wb.preserved.clone();
    let before_cell = wb.sheet(target).unwrap().value(at("A3"));
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(budget));
    let result = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("a new pivot whose backing cache the reader drops must be refused");
    assert!(error.to_string().contains("would no longer keep"), "{error}");
    assert_eq!(wb.preserved, before, "a refused attachment leaves the workbook untouched");
    assert_eq!(wb.sheet(target).unwrap().value(at("A3")), before_cell, "a refused attachment leaves the report cells unwritten");
}

#[test]
fn reusing_the_existing_model_refuses_attachment_that_would_evict_retained_content() {
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    let model_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData";
    let custom_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId7".into(),
        rel_type: model_rel.into(),
        target: crate::pivot_model::MODEL_DATA_PART.into(),
        external: false,
    });
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId8".into(),
        rel_type: custom_rel.into(),
        target: "customXml/item1.xml".into(),
        external: false,
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: crate::pivot_model::MODEL_DATA_PART.into(),
        content_type: crate::pivot_model::CT_MODEL_DATA.into(),
        data: Arc::from(vec![b'o'; 100]),
        ..Default::default()
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: "customXml/item1.xml".into(),
        content_type: "application/xml".into(),
        data: Arc::from(vec![b'x'; 200]),
        ..Default::default()
    });
    // Find the smallest keep budget where the serialized candidate keeps the model but drops the
    // later custom XML part: attaching without replacement model bytes must refuse under it.
    let mut probe = wb.clone();
    attach_model_pivot(&mut probe, "Pivot", at("A3"), &spec(), &report(), None).expect("probe attach");
    let bytes = write_xlsx(&probe).unwrap();
    let (mut low, mut high) = (0usize, 1_000_000usize);
    while low < high {
        let mid = low + (high - low) / 2;
        crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(mid));
        let (reopened, _) = read_xlsx(&bytes).unwrap();
        if reopened.dropped_model.is_none() {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(low));
    let (reopened, _) = read_xlsx(&bytes).unwrap();
    assert!(reopened.dropped_model.is_none(), "budget {low} keeps the model");
    assert!(!crate::preserved_names(&reopened).contains("customxml/item1.xml"), "budget {low} drops customXml");
    let before = wb.preserved.clone();
    let before_cell = wb.sheet(0).unwrap().value(at("A3"));
    let result = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("reusing the model must not evict retained content on reopen");
    assert!(error.to_string().contains("customxml/item1.xml"), "{error}");
    assert_eq!(wb.preserved, before, "a refused attachment leaves the workbook untouched");
    assert_eq!(wb.sheet(0).unwrap().value(at("A3")), before_cell, "a refused attachment leaves the report cells unwritten");
}

#[test]
fn attaching_a_model_that_breaks_the_keep_budget_refuses_before_changing_the_workbook() {
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    Arc::make_mut(preserved).rels.push(PreservedRel {
        id: "rId8".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml".into(),
        target: "customXml/item1.xml".into(),
        external: false,
    });
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: "customXml/item1.xml".into(),
        content_type: "application/xml".into(),
        data: Arc::from(vec![b'x'; 200]),
        ..Default::default()
    });
    let before = wb.preserved.clone();
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(300));
    let model = vec![b'm'; 200];
    let result = attach_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), Some(&model));
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("a replacement model past the aggregate keep budget must be refused");
    assert!(matches!(error, IoError::DroppedPart { .. }), "unexpected error: {error:?}");
    assert_eq!(wb.preserved, before, "a refused attachment leaves the workbook untouched");
}

#[test]
fn a_supplied_model_refuses_ambiguous_declared_targets() {
    let ty = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData";
    let rel = |id: &str, target: &str| PreservedRel { id: id.into(), rel_type: ty.into(), target: target.into(), external: false };
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved { rels: vec![rel("rId8", "xl/model/a.data"), rel("rId9", "xl/model/b.data")], ..Default::default() }));
    let error =
        attach_model_pivot(&mut wb, "Data", at("A3"), &spec(), &report(), Some(b"fresh model")).expect_err("two declared targets are ambiguous");
    assert!(error.to_string().contains("more than one Data Model part"), "{error}");
    let targets: Vec<&str> = wb.preserved.as_deref().expect("preserved").rels.iter().map(|rel| rel.target.as_str()).collect();
    assert_eq!(targets, ["xl/model/a.data", "xl/model/b.data"], "the refused attachment changed nothing");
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
fn data_model_declaration_survives_reopen_and_save() {
    let model = b"model bytes";
    let (baseline, _) = read_model_pivots(&write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec(), &report(), Some(model)).unwrap()).unwrap();
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec(), &report(), Some(model)).unwrap();
    let (reopened, report) = crate::read_xlsx(&bytes).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("FCE2AD5D")), "{:?}", report.warnings);
    let saved = crate::write_xlsx(&reopened).unwrap();
    let (after, report) = read_model_pivots(&saved).unwrap();
    assert_eq!(after.len(), 1, "warnings={:?} wb={}", report.warnings, text(&entries(&saved), "xl/workbook.xml"));
    assert!(!report.warnings.iter().any(|w| w.contains("x15:dataModel") || w.contains("model tables")), "{:?}", report.warnings);
    assert_eq!(after[0].spec.tables, baseline[0].spec.tables, "table connection names survive");
    assert_eq!(after[0].spec.relationships, baseline[0].spec.relationships, "model relationships survive");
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
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"/><connection id=\"2\" name=\"WorksheetConnection_book.xlsx!Sales\" type=\"102\"/><connection id=\"3\" name=\"WorksheetConnection_book.xlsx!Products\" type=\"102\"/><connection id=\"4\" name=\"WorksheetConnection_book.xlsx!Customers\" type=\"102\"/></connections>";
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

#[test]
fn connection_names_with_xml_entities_are_saved_once_encoded() {
    let kept = r#"<connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" keepAlive="1" name="ThisWorkbookDataModel" description="Data Model" type="5"><dbPr connection="Data Model Connection" command="Model" commandType="1"/></connection><connection id="2" name="Data &amp; Ops!Sales" type="102"/></connections>"#;
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: crate::pivot_model::CT_CONNECTIONS.into(),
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
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert!(wb_xml.contains("connection=\"Data &amp; Ops!Sales\""), "the connection name is encoded once: {wb_xml}");
    assert!(!wb_xml.contains("&amp;amp;"), "the entity must not be double-encoded: {wb_xml}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert!(
        pivots[0].spec.tables.iter().any(|table| table.name == "Sales" && table.connection == "Data & Ops!Sales"),
        "the decoded name is kept: {:?}",
        pivots[0].spec.tables
    );
}

/// A package with a workbook-level data-model database and its `powerPivotData` relationship.
fn with_model_part() -> Vec<u8> {
    with_model_part_data(b"the model database")
}

/// [`with_model_part`] holding `data` as the database.
fn with_model_part_data(data: &[u8]) -> Vec<u8> {
    with_model_part_at("model/item.data", "xl/model/item.data", data)
}

/// A package whose `powerPivotData` relationship points at `target` and whose database lives at
/// `entry`.
fn with_model_part_at(target: &str, entry: &str, data: &[u8]) -> Vec<u8> {
    let rel = format!(
        r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="{target}"/>"#
    );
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
        (entry, data),
    ])
}

#[test]
fn check_rewrite_preservation_refuses_content_a_grown_model_evicts() {
    let package = |model_size: usize| {
        let model_bytes = vec![b'a'; model_size];
        let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/><Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml" Target="../customXml/item1.xml"/>"#;
        let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
        let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let rels = format!(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{rel}</Relationships>"#
        );
        let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
        let custom = b"<root>0123456789012345678901234567890123456789</root>";
        super::make_zip(&[
            ("[Content_Types].xml", ct.as_bytes()),
            ("_rels/.rels", super::ROOT_RELS.as_bytes()),
            ("xl/workbook.xml", wb.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
            ("xl/model/item.data", &model_bytes),
            ("customXml/item1.xml", custom),
        ])
    };
    let original = package(100);
    let rewritten = package(160);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(180));
    let result = crate::check_rewrite_preservation(&original, &rewritten);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("a grown model that evicts kept content must refuse before publishing");
    assert!(error.to_string().contains("customxml/item1.xml"), "{error}");
}

#[test]
fn check_model_preservation_refuses_a_model_dropped_by_the_keep_budget() {
    let bytes = with_model_part();
    crate::check_model_preservation(&bytes).expect("a model within the keep budget passes");
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(1));
    let result = crate::check_model_preservation(&bytes);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let error = result.expect_err("a model dropped by the budget must refuse before publishing");
    assert!(matches!(error, crate::IoError::DroppedPart { .. }), "unexpected error: {error:?}");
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
    assert_eq!(dropped.reason, DroppedReason::TooLarge { size: MAX_KEPT_PART + 1, limit: MAX_KEPT_PART });
    assert!(wb.preserved.as_deref().is_none_or(|p| !p.parts.iter().any(|q| q.name == "xl/model/item.data")), "the model part is not kept");

    // Saving refuses instead of writing a package that silently lost the model.
    let error = write_xlsx(&wb).expect_err("saving must lose nothing");
    match &error {
        IoError::DroppedPart { part, reason } => {
            assert_eq!(part, "xl/model/item.data");
            assert!(reason.contains("67108865"), "{reason}");
            assert!(reason.contains("67108864"), "{reason}");
        }
        other => panic!("expected DroppedPart, got {other:?}"),
    }
    let message = error.to_string();
    for needle in ["xl/model/item.data", "67108865", "67108864", "raise the limit", "without the model"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }
}

#[test]
fn a_model_dropped_by_the_keep_budget_refuses_to_save() {
    // The model is within the per-part limit, but the workbook's keep budget has no room for it.
    // Recording only size-limit drops would let the save succeed with the model gone.
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(4));
    let read = read_xlsx(&with_model_part());
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let (wb, report) = read.expect("the workbook still opens");
    assert!(report.warnings.iter().any(|w| w.contains("powerPivotData") && w.contains("dropped")), "the drop is reported: {:?}", report.warnings);
    let dropped = wb.dropped_model.as_ref().expect("every dropped model is recorded on the workbook");
    assert_eq!(dropped.name, "xl/model/item.data");
    assert!(matches!(&dropped.reason, DroppedReason::Unpreservable(why) if why.contains("too large")), "{:?}", dropped.reason);
    let error = write_xlsx(&wb).expect_err("saving must lose nothing, whatever dropped the model");
    match &error {
        IoError::DroppedPart { part, reason } => {
            assert_eq!(part, "xl/model/item.data");
            assert!(reason.contains("too large"), "{reason}");
        }
        other => panic!("expected DroppedPart, got {other:?}"),
    }
    assert!(error.to_string().contains("without the model"), "{error}");
}
#[test]
fn a_strict_workbook_with_a_model_refuses_to_save() {
    // A Strict Open XML workbook disables preservation entirely, so the `!self.on` branch used to
    // return before recording the model: the save then succeeded with the model silently gone.
    let strict_root_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/>"#;
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{rel}</Relationships>"#
    );
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    let bytes = super::make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", strict_root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/model/item.data", b"the model database"),
    ]);
    // Reading still succeeds; preservation is disabled, not the open itself.
    let (wb, report) = read_xlsx(&bytes).expect("a Strict workbook still opens");
    assert!(report.warnings.iter().any(|w| w.contains("Strict")), "the Strict downgrade is reported: {:?}", report.warnings);
    let dropped = wb.dropped_model.as_ref().expect("the Strict-dropped model is recorded on the workbook");
    assert_eq!(dropped.name, "xl/model/item.data");
    assert!(
        matches!(&dropped.reason, DroppedReason::Unpreservable(why) if why.contains("Strict")),
        "the reason names Strict content: {:?}",
        dropped.reason
    );
    // Saving refuses instead of writing a package that silently lost the model.
    let error = write_xlsx(&wb).expect_err("a Strict-dropped model must refuse the save");
    match &error {
        IoError::DroppedPart { part, reason } => {
            assert_eq!(part, "xl/model/item.data");
            assert!(reason.contains("Strict"), "{reason}");
        }
        other => panic!("expected DroppedPart, got {other:?}"),
    }
}
#[test]
fn an_unreadable_workbook_rels_part_refuses_to_save() {
    // More than `MAX_RELS` relationships makes `raw_rels` fail; the disabled-preservation branch
    // used to treat that as "no model relationship" and the save silently lost the model. An
    // unreadable set cannot rule a model out, so it fails closed through the same save guard.
    let mut rels = String::from(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rIdModel" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/>"#,
    );
    for n in 0..10_001 {
        rels.push_str(&format!(
            r#"<Relationship Id="rPad{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#
        ));
    }
    rels.push_str("</Relationships>");
    let strict_root_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    let bytes = super::make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", strict_root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/model/item.data", b"the model database"),
    ]);
    let (wb, _) = read_xlsx(&bytes).expect("an unreadable rels part still opens");
    let dropped = wb.dropped_model.as_ref().expect("an unreadable relationship set fails closed");
    assert!(matches!(&dropped.reason, DroppedReason::Unpreservable(why) if why.contains("could not be read")), "{:?}", dropped.reason);
    let error = write_xlsx(&wb).expect_err("the save must refuse when the model cannot be ruled out");
    assert!(matches!(error, IoError::DroppedPart { .. }), "got {error:?}");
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

// ---------------------------------------------------------------- re-applying a pivot

/// A spec whose fields differ from [`spec`]'s, so an update in place is visible in what is read.
fn spec_with_fields(table: &str, column: &str) -> ModelPivotSpec {
    let mut s = spec();
    s.row_fields = vec![field(table, column)];
    s.row_members = vec![vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())]];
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
fn multi_field_axis_items_have_one_x_per_field_and_subtotals() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Sales", "Product")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Widget".into()), ModelPivotScalar::Text("Gadget".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.layout = ModelPivotLayout::Tabular;
    let report = vec![
        vec![Value::text("Region"), Value::text("Product"), Value::text("Total Amount")],
        vec![Value::text("East"), Value::text("Widget"), Value::number(10.0)],
        vec![Value::text("East"), Value::text("Gadget"), Value::number(20.0)],
        vec![Value::text("East Total"), Value::text(""), Value::number(30.0)],
        vec![Value::text("Grand Total"), Value::text(""), Value::number(30.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let items = table.split("<rowItems count=\"4\">").nth(1).expect("four report body rows have items");
    let body = items.split("</rowItems>").next().expect("row items end");
    assert!(body.starts_with("<i><x/><x v=\"0\"/></i>"), "the first item starts at member 0 of both fields: {body}");
    assert!(body.contains("<i><x v=\"0\"/><x v=\"1\"/></i>"), "each item names both fields: {body}");
    assert!(body.contains("<i t=\"default\">"), "the East subtotal needs a valid item type: {body}");
    assert!(body.contains("<i t=\"grand\">"), "the grand total needs its own item: {body}");
}

#[test]
fn compact_layout_reads_one_label_per_row_field_from_the_combined_cell() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.layout = ModelPivotLayout::Compact;
    let report = vec![
        vec![Value::text("Region | Category"), Value::text("Total Amount")],
        vec![Value::text("East | Hardware"), Value::number(10.0)],
        vec![Value::text("West | Software"), Value::number(20.0)],
        vec![Value::text("Grand Total"), Value::number(30.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"3\">").nth(1).expect("three body rows have items").split("</rowItems>").next().expect("row items end");
    // East is Region 0 and Hardware is Category 0; West/Software are both member 1. Reading the
    // report's second column would have taken `10` for the Category label and emitted no member.
    assert!(body.starts_with("<i><x/><x v=\"0\"/></i>"), "the first row names member 0 of both fields: {body}");
    assert!(body.contains("<i><x v=\"1\"/><x v=\"1\"/></i>"), "the second row names member 1 of both fields: {body}");
    assert!(body.contains("<i t=\"grand\">"), "the grand total row keeps its item: {body}");
}

#[test]
fn a_member_named_grand_total_with_a_measure_suffix_is_a_data_item() {
    let mut spec = spec();
    spec.row_members = vec![vec![ModelPivotScalar::Text("Grand Total | Amount".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.grand_totals = false;
    let report = vec![vec![Value::text("Region"), Value::text("Total Amount")], vec![Value::text("Grand Total | Amount"), Value::number(10.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"1\">").nth(1).expect("the member row has one item").split("</rowItems>").next().expect("row items end");
    assert!(body.contains("<i><x/></i>"), "the member keeps its index instead of t=grand: {body}");
    assert!(!body.contains("t=\"grand\""), "a known member is not a generated total: {body}");
}

#[test]
fn a_single_page_filter_escapes_its_member_once() {
    let mut spec = spec();
    spec.row_fields.clear();
    spec.row_members.clear();
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters = vec![ModelPivotFilter {
        field: field("Sales", "Region"),
        allowed: vec![ModelPivotScalar::Text("A & B".into())],
        include_blank: false,
        all: false,
    }];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("[Sales].[Region].&amp;[A &amp; B]"), "the member is escaped once: {table}");
    assert!(!table.contains("&amp;amp;"), "the value is not escaped twice: {table}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("A & B".into())]);
}

#[test]
fn updating_a_pivot_owned_by_a_sheet_keeps_it_on_that_sheet() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    // A reopened workbook keeps the definition on the sheet that owns it, not in workbook
    // content. Updating must overwrite that part instead of adding a duplicate to the workbook.
    let part = {
        let p = Arc::make_mut(wb.preserved.as_mut().expect("the workbook keeps content"));
        let index = p.parts.iter().position(|q| q.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")).expect("pivot part");
        p.parts.remove(index)
    };
    let sheet = wb.sheet_mut(1).expect("Pivot sheet");
    Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default()))).parts.push(part);
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(pivot_parts(&parts, "xl/pivotTables", "pivotTable"), vec!["xl/pivotTables/pivotTable1.xml"]);
    assert_package_is_consistent(&bytes);
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "the sheet part was updated, not duplicated: {:?}", report.warnings);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
}

#[test]
fn typed_named_page_filters_round_trip_without_shared_items() {
    let mut spec = spec();
    spec.filters =
        vec![ModelPivotFilter { field: field("Sales", "Amount"), allowed: vec![ModelPivotScalar::Number(5.0)], include_blank: false, all: false }];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Number(5.0)]);

    spec.filters[0].allowed = vec![ModelPivotScalar::Blank];
    spec.filters[0].include_blank = true;
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert!(pivots[0].spec.filters[0].include_blank, "a (blank) member stays blank on read-back");
}

#[test]
fn a_spec_cannot_declare_undeclared_relationships_or_measure_tables() {
    let mut bad_relationship = spec();
    bad_relationship.relationships[0].to_table = "Ghost".into();
    let error = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &bad_relationship, &report(), None).expect_err("unknown relationship");
    assert!(error.to_string().contains("unknown column"), "{error}");

    let mut bad_measure = spec();
    bad_measure.measures[0].table = "Ghost".into();
    let error = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &bad_measure, &report(), None).expect_err("unknown measure table");
    assert!(error.to_string().contains("undeclared table"), "{error}");
}

#[test]
fn a_saturated_cache_id_reports_an_error_instead_of_hanging() {
    let mut wb = workbook();
    let preserved = wb.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    Arc::make_mut(preserved).parts.push(PreservedPart {
        name: "xl/pivotCache/pivotCacheDefinition4294967295.xml".into(),
        content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
        data: Arc::from(&b"<pivotCacheDefinition/>"[..]),
        ..Default::default()
    });
    let mut spec = spec();
    spec.cache_id = u32::MAX;
    let error = attach_model_pivot(&mut wb, "Pivot", at("A1"), &spec, &report(), None).expect_err("no free part name");
    assert!(error.to_string().contains("no free pivot part name"), "{error}");
}

#[test]
fn an_unpatchable_connections_part_fails_instead_of_naming_a_missing_connection() {
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: crate::pivot_model::CT_CONNECTIONS.into(),
            data: Arc::from(
                br#"<connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="4" name="Other" type="1"/>"#
                    .to_vec(),
            ),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let error = attach_model_pivot(&mut wb, "Pivot", at("A1"), &spec(), &report(), None).expect_err("the connection cannot be added");
    assert!(error.to_string().contains("closing tag"), "{error}");
}

#[test]
fn failed_preparation_leaves_the_report_cells_untouched() {
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: crate::pivot_model::CT_CONNECTIONS.into(),
            data: Arc::from(br#"<connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#.to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let error = attach_model_pivot(&mut wb, "Pivot", at("A1"), &spec(), &report(), None).expect_err("connections cannot be patched");
    assert!(error.to_string().contains("closing tag"), "{error}");
    assert_eq!(wb.sheet(1).map(|sheet| sheet.value(at("A1"))), Some(Value::default()), "the report must not be written on failure");
}

#[test]
fn a_second_pivot_cannot_take_an_occupied_cache_id() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("first pivot");
    let mut second = spec();
    second.name = "Other".into();
    let error = attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).expect_err("cache id 1 is taken by another cache");
    assert!(error.to_string().contains("another pivot cache"), "{error}");
}

#[test]
fn a_combined_header_matches_its_whole_member_not_a_shorter_one() {
    let mut spec = spec();
    spec.column_members = vec![vec![ModelPivotScalar::Text("US".into()), ModelPivotScalar::Text("USA".into())]];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.grand_totals = false;
    let report = vec![
        vec![Value::text("Region"), Value::text("USA | Widget"), Value::text("US")],
        vec![Value::text("East"), Value::number(10.0), Value::number(10.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let items = table.split("<colItems count=\"").nth(1).expect("column items").split('>').next().unwrap().trim_end_matches('"');
    assert_eq!(items, "2", "two header cells make two items: {table}");
    let body = table.split("<colItems count=\"2\">").nth(1).unwrap().split("</colItems>").next().unwrap();
    assert!(body.contains("<i><x v=\"1\"/></i>"), "USA is member 1, not the prefix US: {body}");
}

#[test]
fn a_known_member_named_total_is_not_a_subtotal() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("Total Energy".into()), ModelPivotScalar::Text("East".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = true;
    let report = vec![
        vec![Value::text("Region"), Value::text("Total Amount")],
        vec![Value::text("Total Energy"), Value::number(10.0)],
        vec![Value::text("East"), Value::number(20.0)],
        vec![Value::text("East Total"), Value::number(20.0)],
        vec![Value::text("Grand Total"), Value::number(30.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let items = table.split("<rowItems count=\"").nth(1).unwrap().split('>').next().unwrap().trim_end_matches('"');
    assert_eq!(items, "4", "{table}");
    let body = table.split("<rowItems count=\"4\">").nth(1).unwrap().split("</rowItems>").next().unwrap();
    assert!(body.contains("<i><x/></i>"), "Total Energy is a data item at member 0: {body}");
    assert!(body.contains("<i t=\"default\">"), "only the generated subtotal uses a valid item type: {body}");
    assert!(!body.contains("t=\"subtotal\""), "subtotal is not a valid ST_ItemType: {body}");
}

#[test]
fn multiple_values_name_their_data_field_on_column_items() {
    let mut spec = spec();
    spec.measures.push(ModelPivotMeasure {
        table: "Sales".into(),
        name: "Total Quantity".into(),
        formula: "SUM(Sales[Quantity])".into(),
        number_format: None,
    });
    spec.values.push(ModelPivotValue { measure: "Total Quantity".into(), caption: "Quantity".into(), number_format: None });
    let report = vec![
        vec![
            Value::text("Region"),
            Value::text("Hardware | Amount"),
            Value::text("Hardware | Quantity"),
            Value::text("Software | Amount"),
            Value::text("Software | Quantity"),
            Value::text("Grand Total | Amount"),
            Value::text("Grand Total | Quantity"),
        ],
        vec![
            Value::text("East"),
            Value::number(10.0),
            Value::number(2.0),
            Value::number(20.0),
            Value::number(3.0),
            Value::number(30.0),
            Value::number(5.0),
        ],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"").nth(1).unwrap();
    let count: usize = body.split('>').next().unwrap().trim_end_matches('"').parse().unwrap();
    assert_eq!(count, 6, "six physical columns including two grand totals: {table}");
    // Each physical column is one item naming its member and, because two values share the axis,
    // the data field it renders. `Hardware | Amount` names the member `Hardware` and the measure
    // `Amount`: a label the shared items do not name would emit the `u32::MAX` fallback instead.
    for (data_field, item) in [
        (0, "<i i=\"0\"><x/></i>"),
        (1, "<i i=\"1\"><x v=\"0\"/></i>"),
        (0, "<i i=\"0\"><x v=\"1\"/></i>"),
        (1, "<i i=\"1\"><x v=\"1\"/></i>"),
        (0, "<i t=\"grand\" i=\"0\"><x v=\"0\"/></i>"),
        (1, "<i t=\"grand\" i=\"1\"><x v=\"0\"/></i>"),
    ] {
        assert!(body.contains(item), "data field {data_field} column item {item}: {body}");
    }
    assert!(!body.contains(&u32::MAX.to_string()), "every column names a known member: {body}");
}

#[test]
fn a_literal_blank_text_member_round_trips_as_text() {
    let mut spec = spec();
    spec.filters = vec![ModelPivotFilter {
        field: field("Sales", "Customer"),
        allowed: vec![ModelPivotScalar::Text("(blank)".into())],
        include_blank: false,
        all: false,
    }];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let cache = text(&entries(&bytes), "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("<s v=\"(blank)\"/>"), "the literal text member is a shared item: {cache}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("(blank)".into())]);
    assert!(!pivots[0].spec.filters[0].include_blank, "a text member is not a blank filter");
}

#[test]
fn a_member_label_with_a_separator_keeps_its_shared_item_index() {
    let mut spec = spec();
    spec.column_members = vec![vec![ModelPivotScalar::Text("US".into()), ModelPivotScalar::Text("A|B".into())]];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.grand_totals = false;
    let report =
        vec![vec![Value::text("Region"), Value::text("A|B"), Value::text("US")], vec![Value::text("East"), Value::number(10.0), Value::number(10.0)]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"2\">").nth(1).unwrap().split("</colItems>").next().unwrap();
    assert!(body.contains("<i><x v=\"1\"/></i>"), "A|B is member 1: {body}");
}

#[test]
fn a_new_model_connection_does_not_reuse_a_non_model_id() {
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" name=\"Query - Sales\" type=\"1\"/></connections>";
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: crate::pivot_model::CT_CONNECTIONS.into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 1;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("<connection id=\"1\" name=\"Query - Sales\""), "{connections}");
    assert!(connections.contains("<connection id=\"2\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\""), "{connections}");
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""), "the cache names the new connection");
}

#[test]
fn a_namespace_prefixed_connections_part_is_patched() {
    let mut wb = workbook();
    let kept = r#"<?xml version="1.0"?><s:connections xmlns:s="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><s:connection id="4" name="Query - Sales" type="1"/></s:connections>"#;
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: crate::pivot_model::CT_CONNECTIONS.into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("a prefixed connections part is patched");
    let parts = entries(&write_xlsx(&wb).unwrap());
    let connections = text(&parts, "xl/connections.xml");
    assert!(connections.contains("Query - Sales"), "{connections}");
    assert!(connections.contains("name=\"ThisWorkbookDataModel\""), "{connections}");
    assert!(connections.contains("</s:connections>"), "{connections}");
    assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"1\""), "the new connection id is used");
}

#[test]
fn bom_prefixed_connections_parts_are_patched_without_corrupting_the_xml() {
    for kept in [
        "\u{feff}<?xml version=\"1.0\"?><s:connections xmlns:s=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><s:connection id=\"4\" name=\"Query - Sales\" type=\"1\"/></s:connections>",
        "\u{feff}<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>",
        "\u{feff}<s:connections xmlns:s=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>",
    ] {
        let mut wb = workbook();
        wb.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/connections.xml".into(),
                content_type: crate::pivot_model::CT_CONNECTIONS.into(),
                data: Arc::from(kept.as_bytes().to_vec()),
                ..Default::default()
            }],
            ..Default::default()
        }));
        attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap_or_else(|error| panic!("{kept}: {error}"));
        let parts = entries(&write_xlsx(&wb).unwrap());
        let connections = text(&parts, "xl/connections.xml");
        assert!(connections.starts_with('\u{feff}'), "the BOM is preserved: {connections:?}");
        let parsed = crate::xml::parse(connections.as_bytes()).unwrap_or_else(|error| panic!("malformed XML {connections:?}: {error}"));
        assert!(
            parsed.kids("connection").any(|connection| connection.attr("name") == Some("ThisWorkbookDataModel")),
            "the model connection is inserted: {connections:?}"
        );
        assert!(text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"1\""), "the new connection id is used");
    }
}

#[test]
fn a_fresh_pivot_name_is_reserved_across_sheet_owned_definitions() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    // A reopened workbook keeps the definition on its sheet. A different pivot requesting the
    // free cache id 1 must not reuse the sheet-owned `pivotTable1.xml` name.
    let part = {
        let preserved = Arc::make_mut(wb.preserved.as_mut().expect("workbook content"));
        let index = preserved.parts.iter().position(|part| part.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")).expect("pivot part");
        preserved.parts.remove(index)
    };
    let sheet = wb.sheet_mut(1).expect("Pivot sheet");
    Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default()))).parts.push(part);
    let mut other = spec();
    other.name = "Other".into();
    other.cache_id = 2;
    other.connection_id = 2;
    attach_model_pivot(&mut wb, "Data", at("A1"), &other, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let names = part_names(&bytes);
    for name in ["xl/pivotTables/pivotTable1.xml", "xl/pivotTables/pivotTable2.xml"] {
        assert!(names.iter().any(|part| part.eq_ignore_ascii_case(name)), "{name} missing: {names:?}");
    }
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 2, "{:?}", report.warnings);
}

#[test]
fn reapplying_a_pivot_after_reopening_keeps_one_cache_registration() {
    let first = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec(), &report(), Some(b"model bytes")).unwrap();
    let (mut wb, _) = read_xlsx(&first).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let second = write_xlsx(&wb).unwrap();
    let wb_xml = text(&entries(&second), "xl/workbook.xml");
    assert_eq!(wb_xml.matches("cacheId=\"1\"").count(), 1, "one registration for the reused cache: {wb_xml}");
    let (pivots, report) = read_model_pivots(&second).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
}

#[test]
fn an_external_cache_on_another_connection_is_not_a_model_pivot() {
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Olap" cacheId="1"><location ref="A3"/></pivotTableDefinition>"#;
    let table_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#;
    let sheet_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#;
    let olap = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" name="OlapServer" type="1"/></connections>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
        ("xl/connections.xml", olap),
    ];
    let bytes = minimal("", &parts, MODEL_CONNECTIONS_REL, "");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.is_empty(), "{:?}", pivots);
    assert!(report.warnings.iter().any(|warning| warning.contains("not backed by the workbook's Data Model connection")), "{:?}", report.warnings);
}

#[test]
fn a_member_named_all_is_not_the_all_selector() {
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("All".into())];
    spec.filters[0].all = false;
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("cap=\"All\""), "{table}");
    assert!(table.contains(".&amp;[All]") || table.contains(".&[All]"), "{table}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("All".into())]);
    assert!(!pivots[0].spec.filters[0].all, "a keyed member is not the all-members selector");

    // The real `(All)` selector has no member key and stays unfiltered.
    let mut all = spec.clone();
    all.filters[0].allowed.clear();
    all.filters[0].all = true;
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &all, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert!(pivots[0].spec.filters[0].all);
    assert!(pivots[0].spec.filters[0].allowed.is_empty());
}

#[test]
fn a_compact_report_uses_structured_members_for_its_row_items() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Gadget".into()), ModelPivotScalar::Text("Widget".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.row_subtotals = false;
    spec.layout = ModelPivotLayout::Compact;
    let report = ModelPivotReport {
        cells: vec![
            vec![Value::text("Row Labels"), Value::text("Total Amount")],
            vec![Value::text("  Gadget"), Value::number(10.0)],
            vec![Value::text("  Widget"), Value::number(20.0)],
            vec![Value::text("Grand Total"), Value::number(30.0)],
        ],
        rows: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Header, members: Vec::new() },
            ModelPivotRow {
                kind: ModelPivotRowKind::Data,
                members: vec![Some(ModelPivotScalar::Text("East".into())), Some(ModelPivotScalar::Text("Gadget".into()))],
            },
            ModelPivotRow {
                kind: ModelPivotRowKind::Data,
                members: vec![Some(ModelPivotScalar::Text("West".into())), Some(ModelPivotScalar::Text("Widget".into()))],
            },
            ModelPivotRow { kind: ModelPivotRowKind::GrandTotal, members: Vec::new() },
        ],
        header_row: Some(0),
        data_start: Some(1),
        data_col: Some(1),
        ..Default::default()
    };
    let bytes = write_model_pivot_report(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"3\">").nth(1).expect("three body rows").split("</rowItems>").next().unwrap();
    assert!(body.starts_with("<i><x/><x v=\"0\"/></i>"), "East/Gadget are member 0 of both fields: {body}");
    assert!(body.contains("<i><x v=\"1\"/><x v=\"1\"/></i>"), "West/Widget are member 1 of both fields: {body}");
    assert!(body.contains("<i t=\"grand\">"), "the generated total keeps its item: {body}");
}

#[test]
fn a_member_named_grand_total_stays_data_next_to_the_generated_total() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("Grand Total".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.grand_totals = true;
    let report = ModelPivotReport {
        cells: vec![
            vec![Value::text("Row Labels"), Value::text("Total Amount")],
            vec![Value::text("Grand Total"), Value::number(10.0)],
            vec![Value::text("Grand Total"), Value::number(10.0)],
        ],
        rows: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Header, members: Vec::new() },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("Grand Total".into()))] },
            ModelPivotRow { kind: ModelPivotRowKind::GrandTotal, members: Vec::new() },
        ],
        header_row: Some(0),
        data_start: Some(1),
        data_col: Some(1),
        ..Default::default()
    };
    let bytes = write_model_pivot_report(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("two body rows").split("</rowItems>").next().unwrap();
    assert_eq!(body.matches("<i").count(), 2, "one data item and one generated total: {body}");
    assert!(body.contains("<i><x/></i>"), "the literal member is member 0 (the first item's first x is empty by convention): {body}");
    assert!(body.contains("<i t=\"grand\">"), "the generated total is marked: {body}");
}

#[test]
fn a_structured_body_offset_keeps_a_member_named_like_the_field() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("Region".into()), ModelPivotScalar::Text("West".into())]];
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.layout = ModelPivotLayout::Tabular;
    spec.grand_totals = false;
    let report = ModelPivotReport {
        cells: vec![
            vec![Value::text("Region"), Value::text("Total Amount")],
            vec![Value::text("Region"), Value::number(10.0)],
            vec![Value::text("West"), Value::number(20.0)],
        ],
        rows: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Header, members: Vec::new() },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("Region".into()))] },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("West".into()))] },
        ],
        header_row: Some(0),
        data_start: Some(1),
        data_col: Some(1),
        ..Default::default()
    };
    let bytes = write_model_pivot_report(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<rowItems count=\"2\">").nth(1).expect("both body rows have items").split("</rowItems>").next().unwrap();
    assert!(body.starts_with("<i><x/></i>"), "the first body member is Region 0: {body}");
    assert!(body.contains("<i><x v=\"1\"/></i>"), "West is member 1: {body}");
}

#[test]
fn applying_a_pivot_to_another_sheet_moves_its_definition() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let part = {
        let preserved = Arc::make_mut(wb.preserved.as_mut().expect("workbook content"));
        let index = preserved.parts.iter().position(|part| part.name.eq_ignore_ascii_case("xl/pivotTables/pivotTable1.xml")).expect("pivot part");
        preserved.parts.remove(index)
    };
    let sheet = wb.sheet_mut(1).expect("Pivot sheet");
    Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default()))).parts.push(part);
    // Apply the same pivot on the first sheet: the definition must move with its relationship.
    attach_model_pivot(&mut wb, "Data", at("A1"), &spec(), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let first = text(&parts, "xl/worksheets/_rels/sheet1.xml.rels");
    assert!(first.contains("relationships/pivotTable"), "the new owner relates to the pivot: {first}");
    let old_owner = parts.get("xl/worksheets/_rels/sheet2.xml.rels").map(|bytes| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default();
    assert!(!old_owner.contains("relationships/pivotTable"), "the old sheet no longer owns it: {old_owner}");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(pivots[0].sheet, "Data");
    assert_eq!(pivots[0].location, at("A1"));
}

#[test]
fn a_values_only_column_axis_names_its_data_fields() {
    let mut spec = spec();
    spec.measures.push(ModelPivotMeasure {
        table: "Sales".into(),
        name: "Total Quantity".into(),
        formula: "SUM(Sales[Quantity])".into(),
        number_format: None,
    });
    spec.values.push(ModelPivotValue { measure: "Total Quantity".into(), caption: "Quantity".into(), number_format: None });
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    let report = vec![
        vec![Value::text("Region"), Value::text("Amount"), Value::text("Quantity")],
        vec![Value::text("East"), Value::number(10.0), Value::number(2.0)],
        vec![Value::text("West"), Value::number(20.0), Value::number(3.0)],
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("<colFields count=\"1\"><field x=\"-2\"/></colFields>"), "{table}");
    let body = table
        .split("<colItems count=\"2\">")
        .nth(1)
        .unwrap_or_else(|| panic!("a values-only axis still lists its items: {table}"))
        .split("</colItems>")
        .next()
        .unwrap();
    assert_eq!(body, "<i i=\"0\"/><i i=\"1\"/>", "every measure column names its data field: {table}");
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
}

#[test]
fn a_structured_blank_member_uses_its_own_shared_item() {
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members = vec![vec![ModelPivotScalar::Text("East".into())]];
    spec.column_fields = vec![field("Products", "Category")];
    spec.column_members = vec![vec![ModelPivotScalar::Text("(blank)".into()), ModelPivotScalar::Blank]];
    spec.filters.clear();
    spec.grand_totals = false;
    let report = ModelPivotReport {
        cells: vec![vec![Value::text("Region"), Value::text("(blank)")], vec![Value::text("East"), Value::number(10.0)]],
        rows: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Header, members: Vec::new() },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("East".into()))] },
        ],
        columns: vec![ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Blank)] }],
        header_row: Some(0),
        data_start: Some(1),
        data_col: Some(1),
    };
    let bytes = write_model_pivot_report(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let parts = entries(&bytes);
    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("<s v=\"(blank)\"/><m/>"), "the text item precedes the blank one: {cache}");
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    let body = table.split("<colItems count=\"1\">").nth(1).unwrap_or_else(|| panic!("{table}")).split("</colItems>").next().unwrap();
    assert_eq!(body, "<i><x v=\"1\"/></i>", "the blank member is shared item 1, not the text spelled (blank): {table}");
}

#[test]
fn structured_members_fill_missing_shared_items_and_keep_blank_distinct() {
    // The caller leaves the member lists empty; the structured report metadata still names its
    // members. The writer must build the shared items from it instead of emitting the unknown
    // index sentinel for an ordinary data item.
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region")];
    spec.row_members.clear();
    spec.column_fields = vec![field("Products", "Category")];
    spec.column_members.clear();
    spec.filters.clear();
    spec.grand_totals = false;
    let report = ModelPivotReport {
        cells: vec![
            vec![Value::text("Region"), Value::text("(blank)"), Value::text("(blank)")],
            vec![Value::text("(blank)"), Value::number(10.0), Value::number(20.0)],
            vec![Value::text("(blank)"), Value::number(30.0), Value::number(40.0)],
        ],
        rows: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Header, members: Vec::new() },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Blank)] },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("(blank)".into()))] },
        ],
        columns: vec![
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Blank)] },
            ModelPivotRow { kind: ModelPivotRowKind::Data, members: vec![Some(ModelPivotScalar::Text("(blank)".into()))] },
        ],
        header_row: Some(0),
        data_start: Some(1),
        data_col: Some(1),
    };
    let bytes = write_model_pivot_report(&mut workbook(), "Pivot", at("A1"), &spec, &report, None).unwrap();
    let parts = entries(&bytes);
    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("<m/><s v=\"(blank)\"/>"), "blank and the text spelled (blank) are two shared items: {cache}");
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(!table.contains("4294967295"), "no unknown-item index may be written: {table}");
    let rows = table.split("<rowItems count=\"2\">").nth(1).unwrap_or_else(|| panic!("{table}")).split("</rowItems>").next().unwrap();
    assert_eq!(rows, "<i><x/></i><i><x v=\"1\"/></i>", "typed rows select shared items 0 and 1: {table}");
    let cols = table.split("<colItems count=\"2\">").nth(1).unwrap_or_else(|| panic!("{table}")).split("</colItems>").next().unwrap();
    assert_eq!(cols, "<i><x/></i><i><x v=\"1\"/></i>", "typed columns select shared items 0 and 1: {table}");
}

/// A kept PivotTable definition naming its cache only by `cacheId`, as a workbook that was
/// reopened and saved keeps it.
fn kept_pivot_parts(definitions: &[(&str, &str)]) -> Vec<PreservedPart> {
    let cache_rel = || gridcraft_model::preserved::PreservedRel {
        id: "rId1".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
        target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        external: false,
    };
    let mut parts: Vec<PreservedPart> = definitions
        .iter()
        .map(|(name, table)| PreservedPart {
            name: (*name).into(),
            content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
            data: Arc::from(table.as_bytes()),
            rels: vec![cache_rel()],
            ..Default::default()
        })
        .collect();
    parts.push(PreservedPart {
        name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
        data: Arc::from(
            br#"<pivotCacheDefinition saveData="0"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#
                .as_slice(),
        ),
        ..Default::default()
    });
    parts
}

fn pivot_cache_registration(id: u32, rid: &str) -> gridcraft_model::preserved::PreservedXml {
    gridcraft_model::preserved::PreservedXml {
        slot: "pivotCaches".into(),
        xml: format!(
            "<pivotCaches xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><pivotCache cacheId=\"{id}\" r:id=\"{rid}\"/></pivotCaches>"
        ),
    }
}

#[test]
fn a_kept_pivot_naming_its_cache_by_id_is_updated_in_place() {
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: {
            let mut parts = kept_pivot_parts(&[(
                "xl/pivotTables/pivotTable1.xml",
                r#"<pivotTableDefinition name="ModelPivot" cacheId="1"><location ref="A3:B4" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#,
            )]);
            // The definition names its cache only by `cacheId`: no relationship links the two.
            parts[0].rels.clear();
            parts
        },
        rels: vec![gridcraft_model::preserved::PreservedRel {
            id: "rId1".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![pivot_cache_registration(1, "rId1")],
        ..Default::default()
    }));
    // Before the `cacheId` fallback the definition looked cacheless, was dropped as stale and its
    // cache id could not be registered again.
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("update the kept pivot in place");
    let parts = entries(&write_xlsx(&wb).unwrap());
    let definitions: Vec<&String> = parts.keys().filter(|name| name.starts_with("xl/pivotTables/") && name.ends_with(".xml")).collect();
    assert_eq!(definitions.len(), 1, "{:?}", parts.keys());
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("cacheId=\"1\"") && table.contains("ModelPivot"), "{table}");
    let workbook_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(workbook_xml.matches("cacheId=\"1\"").count(), 1, "{workbook_xml}");
}

#[test]
fn repairing_a_stale_pivot_at_a_custom_path_is_allowed() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let preserved = Arc::make_mut(wb.preserved.as_mut().unwrap());
    let table = preserved.parts.iter_mut().find(|part| part.name.starts_with("xl/pivotTables/")).expect("pivot table part");
    table.name = "xl/custom/p.xml".into();
    preserved.parts.retain(|part| !part.name.starts_with("xl/pivotCache/"));
    let sheet = wb.sheet_mut(1).unwrap();
    let sheet_preserved = Arc::make_mut(sheet.preserved.as_mut().unwrap());
    for rel in &mut sheet_preserved.rels {
        if rel.rel_type.ends_with("/pivotTable") {
            rel.target = "xl/custom/p.xml".into();
        }
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).expect("replace stale custom-path pivot");
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert!(!parts.contains_key("xl/custom/p.xml"), "the stale custom-path definition was removed");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
}

#[test]
fn reapplying_a_report_preserves_overlapping_styles_and_resets_unformatted_data() {
    let mut spec = spec();
    spec.values[0].number_format = Some("0.00".into());
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let bold = wb.styles.derive(StyleId::DEFAULT, |style| style.font.bold = true);
    for address in ["A3", "A5", "B5"] {
        wb.sheet_mut(1).unwrap().set_style(at(address), bold);
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let sheet = wb.sheet(1).unwrap();
    assert_eq!(sheet.style_id(at("A3")), bold, "header style survives reapply");
    assert_eq!(sheet.style_id(at("A5")), bold, "label style survives reapply");
    let data_style = wb.styles.get(sheet.style_id(at("B5")));
    assert!(data_style.font.bold, "data style keeps the previous font");
    assert_eq!(data_style.num_fmt.as_str(), "0.00");
    spec.values[0].number_format = None;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let sheet = wb.sheet(1).unwrap();
    assert_eq!(sheet.style_id(at("A3")), bold);
    assert_eq!(sheet.style_id(at("A5")), bold);
    assert_eq!(sheet.style_id(at("B5")), StyleId::DEFAULT, "unformatted data cells intentionally reset to default");
}

#[test]
fn repairing_a_stale_pivot_keeps_a_cache_registration_shared_by_a_live_pivot() {
    let mut wb = workbook();
    let cache_uri = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let table_uri = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable";
    let cache = |data: &'static [u8]| PreservedPart {
        name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
        data: Arc::from(data),
        ..Default::default()
    };
    let kept_cache: &'static [u8] =
        br#"<pivotCacheDefinition saveData="0"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            // The stale definition has a relationship to the cache but cannot be updated in place
            // because its XML lacks the cacheId.
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(br#"<pivotTableDefinition name="ModelPivot"><location ref="A3:B4"/></pivotTableDefinition>"#.as_slice()),
                rels: vec![PreservedRel {
                    id: "rId1".into(),
                    rel_type: cache_uri.into(),
                    target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                    external: false,
                }],
                ..Default::default()
            },
            cache(kept_cache),
        ],
        rels: vec![
            // An earlier relationship to the same cache has no registration: the registered one
            // must still be found instead of stopping at the first relationship.
            PreservedRel { id: "rId0".into(), rel_type: cache_uri.into(), target: "xl/pivotCache/pivotCacheDefinition1.xml".into(), external: false },
            PreservedRel { id: "rId1".into(), rel_type: cache_uri.into(), target: "xl/pivotCache/pivotCacheDefinition1.xml".into(), external: false },
        ],
        elements: vec![pivot_cache_registration(1, "rId1")],
        ..Default::default()
    }));
    if let Some(data) = wb.sheet_mut(0) {
        data.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable2.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(
                    br#"<pivotTableDefinition name="Other" cacheId="1"><location ref="A1:B2" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#
                        .as_slice(),
                ),
                ..Default::default()
            }],
            rels: vec![PreservedRel {
                id: "rId1".into(),
                rel_type: table_uri.into(),
                target: "xl/pivotTables/pivotTable2.xml".into(),
                external: false,
            }],
            ..Default::default()
        }));
    }
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("repair the stale pivot");
    let preserved = wb.preserved.as_deref().expect("workbook preserved parts");
    assert!(
        preserved.parts.iter().any(|part| part.name.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the live pivot's cache part stays"
    );
    assert!(
        preserved.rels.iter().any(|rel| rel.id == "rId1" && rel.target.eq_ignore_ascii_case("xl/pivotCache/pivotCacheDefinition1.xml")),
        "the live pivot's cache relationship stays"
    );
    assert!(
        preserved.elements.iter().any(|element| element.xml.contains("cacheId=\"1\"") && element.xml.contains("rId1")),
        "the live pivot's cache registration stays"
    );
    let bytes = write_xlsx(&wb).unwrap();
    assert_package_is_consistent(&bytes);
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.iter().any(|pivot| pivot.spec.name == "Other"), "the live pivot still reads");
    assert!(pivots.iter().any(|pivot| pivot.spec.name == "ModelPivot"), "the repaired pivot is attached");
}

#[test]
fn repairing_a_stale_pivot_reuses_a_free_requested_cache_id_when_the_highest_is_saturated() {
    let mut wb = workbook();
    let cache_uri = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
    let table_uri = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable";
    let max = u32::MAX;
    let cache_xml =
        br#"<pivotCacheDefinition saveData="0"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![
            PreservedPart {
                name: "xl/pivotTables/pivotTable1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(br#"<pivotTableDefinition name="ModelPivot"><location ref="A3:B4"/></pivotTableDefinition>"#.as_slice()),
                rels: vec![PreservedRel {
                    id: "rId1".into(),
                    rel_type: cache_uri.into(),
                    target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                    external: false,
                }],
                ..Default::default()
            },
            PreservedPart {
                name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
                data: Arc::from(cache_xml.as_slice()),
                ..Default::default()
            },
        ],
        rels: vec![PreservedRel {
            id: "rId1".into(),
            rel_type: cache_uri.into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![pivot_cache_registration(max, "rId1")],
        ..Default::default()
    }));
    if let Some(data) = wb.sheet_mut(0) {
        data.preserved = Some(Arc::new(Preserved {
            parts: vec![PreservedPart {
                name: "xl/pivotTables/pivotTable2.xml".into(),
                content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
                data: Arc::from(
                    format!(
                        r#"<pivotTableDefinition name="Other" cacheId="{max}"><location ref="A1:B2" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#
                    )
                    .into_bytes(),
                ),
                ..Default::default()
            }],
            rels: vec![PreservedRel {
                id: "rId1".into(),
                rel_type: table_uri.into(),
                target: "xl/pivotTables/pivotTable2.xml".into(),
                external: false,
            }],
            ..Default::default()
        }));
    }
    let mut requested = spec();
    requested.cache_id = 2;
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &requested, &report(), None).expect("use the free requested cache id");
    let preserved = wb.preserved.as_deref().expect("workbook preserved parts");
    assert!(
        preserved.elements.iter().any(|element| element.xml.contains(&format!("cacheId=\"{max}\""))),
        "the live pivot's saturated cache registration stays"
    );
    assert!(preserved.elements.iter().any(|element| element.xml.contains("cacheId=\"2\"")), "the repaired pivot takes the free requested cache id");
    let bytes = write_xlsx(&wb).unwrap();
    assert_package_is_consistent(&bytes);
}

#[test]
fn a_shared_pivot_cache_is_not_rewritten_in_place() {
    let mut wb = workbook();
    let cache_part = |data: &'static [u8]| PreservedPart {
        name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
        data: Arc::from(data),
        ..Default::default()
    };
    let kept_cache: &'static [u8] =
        br#"<pivotCacheDefinition saveData="0"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    wb.preserved = Some(Arc::new(Preserved {
        parts: {
            let mut parts = kept_pivot_parts(&[
                (
                    "xl/pivotTables/pivotTable1.xml",
                    r#"<pivotTableDefinition name="ModelPivot" cacheId="1"><location ref="A3:B4" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#,
                ),
                (
                    "xl/pivotTables/pivotTable2.xml",
                    r#"<pivotTableDefinition name="Other" cacheId="1"><location ref="A10:B11" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/></pivotTableDefinition>"#,
                ),
            ]);
            parts.pop();
            parts.push(cache_part(kept_cache));
            parts
        },
        rels: vec![gridcraft_model::preserved::PreservedRel {
            id: "rId1".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![pivot_cache_registration(1, "rId1")],
        ..Default::default()
    }));
    // The second definition is related from a live sheet, so both remain part of the workbook.
    if let Some(data) = wb.sheet_mut(0) {
        data.preserved = Some(Arc::new(Preserved {
            rels: vec![gridcraft_model::preserved::PreservedRel {
                id: "rId1".into(),
                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable".into(),
                target: "xl/pivotTables/pivotTable2.xml".into(),
                external: false,
            }],
            ..Default::default()
        }));
    }
    // One cache, two definitions: rewriting it in place would change the other definition's field
    // order, so the updated pivot gets its own cache part and id.
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("update the kept pivot");
    let parts = entries(&write_xlsx(&wb).unwrap());
    assert_eq!(parts.get("xl/pivotCache/pivotCacheDefinition1.xml").map(Vec::as_slice), Some(kept_cache), "the shared cache is untouched");
    let updated = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(updated.contains("cacheId=\"2\""), "the updated pivot takes a new cache id: {updated}");
    let other = text(&parts, "xl/pivotTables/pivotTable2.xml");
    assert!(other.contains("cacheId=\"1\""), "the other definition keeps its cache: {other}");
    let fresh = text(&parts, "xl/pivotCache/pivotCacheDefinition2.xml");
    assert!(fresh.contains("<cacheSource type=\"external\" connectionId=\"1\"/>"), "{fresh}");
    let workbook_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(workbook_xml.matches("<pivotCache ").count(), 2, "{workbook_xml}");
}

#[test]
fn a_workbook_owned_pivot_goes_with_its_deleted_sheet() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("attach the pivot");
    // The definition lives on the workbook; deleting its sheet leaves that definition unreferenced.
    wb.sheets.retain(|sheet| sheet.name != "Pivot");
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert!(parts.keys().all(|name| !name.starts_with("xl/pivotTables/")), "{:?}", parts.keys());
    assert!(parts.keys().all(|name| !name.starts_with("xl/pivotCache/")), "{:?}", parts.keys());
    assert!(!text(&parts, "xl/workbook.xml").contains("<pivotCaches"), "no cache registration for a definition nothing displays");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.is_empty());
}
