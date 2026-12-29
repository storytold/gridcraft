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
use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedRel, PreservedXml};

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
    z.file_names().map(|name| name.expect("entry name").to_string()).collect()
}

fn entries(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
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
    let caches_at = wb.find("<pivotCaches").expect("no <pivotCaches>");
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
            dxfs: vec![],
            num_fmts: vec![],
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
fn an_unpatchable_connections_part_is_refused() {
    // The kept part gives the model connection nowhere to go: without a `</connections>` tag it
    // cannot be patched, and answering with an id it never declares would leave the cache
    // pointing at a connection Excel cannot resolve (eliets2, #3412).
    let mut wb = workbook();
    let kept =
        "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"4\" name=\"Query - Sales\" type=\"1\"";
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            rels: vec![],
            dxfs: vec![],
            num_fmts: vec![],
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 7;
    let err = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).expect_err("nowhere to write the connection");
    assert!(matches!(err, IoError::Format(_)), "{err:?}");
    assert!(err.to_string().contains("</connections>"), "{err}");
    // Nothing was written: no cell, and the kept part is as it was handed in.
    assert_eq!(wb.sheet(1).map(|s| s.value(at("A3"))), Some(Value::default()));
    let preserved = wb.preserved.as_ref().expect("the kept part stands");
    assert_eq!(preserved.parts[0].data, Arc::from(kept.as_bytes().to_vec()), "the unpatchable part was not rewritten");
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
            rels: vec![],
            dxfs: vec![],
            num_fmts: vec![],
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
fn both_readers_ignore_an_external_cache_relationship_for_the_registered_cache() {
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="0"/></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="7"><location ref="A3"/></pivotTableDefinition>"#;
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache),
        (
            "xl/pivotTables/_rels/pivotTable1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="https://example.test/pivotCacheDefinition.xml" TargetMode="External"/></Relationships>"#,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#,
        ),
    ];
    let wb_rels = r#"<Relationship Id="rIdCache" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/>"#;
    let wb_extra = r#"<pivotCaches><pivotCache cacheId="7" r:id="rIdCache"/></pivotCaches>"#;
    let bytes = minimal("", &parts, wb_rels, wb_extra);
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "package reader skipped the registered cache: {:?}", report.warnings);
    assert_eq!(pivots[0].spec.cache_id, 7);
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
            data: Arc::from(cache.as_bytes().to_vec()),
            ..Default::default()
        }],
        rels: vec![PreservedRel {
            id: "rIdCache".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
            target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            external: false,
        }],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="7" r:id="rIdCache"/>"#.into(),
        }],
        ..Default::default()
    }));
    wb.sheet_mut(1).expect("Pivot sheet").preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/pivotTables/pivotTable1.xml".into(),
            content_type: crate::pivot_model::CT_PIVOT_TABLE.into(),
            data: Arc::from(table.as_bytes().to_vec()),
            rels: vec![PreservedRel {
                id: "rId1".into(),
                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
                target: "https://example.test/pivotCacheDefinition.xml".into(),
                external: true,
            }],
            ..Default::default()
        }],
        rels: vec![PreservedRel {
            id: "rId2".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable".into(),
            target: "xl/pivotTables/pivotTable1.xml".into(),
            external: false,
        }],
        ..Default::default()
    }));
    let (kept, kept_report) = read_kept_model_pivots(&wb).unwrap();
    assert_eq!(kept.len(), 1, "kept reader skipped the registered cache: {:?}", kept_report.warnings);
    assert_eq!(kept[0].spec.cache_id, 7);
    assert_eq!(kept[0].spec.tables, pivots[0].spec.tables);
}

#[test]
fn only_an_internal_pivot_table_relationship_owns_the_report() {
    let rel = |kind: &str, external: bool| PreservedRel {
        id: "rId1".into(),
        rel_type: format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"),
        target: "xl/pivotTables/pivotTable1.xml".into(),
        external,
    };
    assert!(crate::pivot_model::sheet_owns_pivot_table(&rel("pivotTable", false), "xl/pivotTables/pivotTable1.xml"));
    assert!(!crate::pivot_model::sheet_owns_pivot_table(&rel("pivotTable", true), "xl/pivotTables/pivotTable1.xml"));
    assert!(!crate::pivot_model::sheet_owns_pivot_table(&rel("hyperlink", false), "xl/pivotTables/pivotTable1.xml"));
    assert!(!crate::pivot_model::sheet_owns_pivot_table(&rel("pivotTable", false), "xl/pivotTables/pivotTable2.xml"));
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
    for _ in 0..600 {
        cache.push_str("</a>");
    }
    cache.push_str("</pivotCacheDefinition>");
    let shallow = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><a></a></pivotCacheDefinition>"#;
    assert!(crate::xml::parse(shallow.as_bytes()).is_ok(), "the shallow fixture is well formed, so only depth can be rejected");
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
    let mutations: Vec<(&str, &str, Box<dyn Fn(&mut ModelPivotSpec)>)> = vec![
        (
            "unknown column",
            "unknown column",
            // Keep the member list aligned so the unknown-column check, not the length check,
            // is the one under test (CodeRabbit, #3412).
            Box::new(|s| {
                s.row_fields.push(field("Sales", "Nope"));
                s.row_members.push(vec![ModelPivotScalar::Text("x".into())]);
            }),
        ),
        (
            "twice on an axis",
            "more than one axis",
            Box::new(|s| {
                s.column_fields.push(field("Sales", "Region"));
                s.column_members.push(vec![ModelPivotScalar::Text("x".into())]);
            }),
        ),
        (
            "not a declared measure",
            "not a declared measure",
            Box::new(|s| s.values.push(ModelPivotValue { measure: "Nope".into(), caption: String::new(), number_format: None })),
        ),
        ("no name", "needs a name", Box::new(|s| s.name = "  ".into())),
        ("filter on an axis", "both as a page filter and on an axis", Box::new(|s| s.filters[0].field = field("Sales", "Region"))),
        ("filter keeps nothing", "keeps no values", Box::new(|s| s.filters[0].allowed.clear())),
        (
            "two filters on one field",
            "more than one page filter",
            Box::new(|s| {
                s.filters.push(ModelPivotFilter {
                    field: field("Customers", "Segment"),
                    allowed: vec![ModelPivotScalar::Text("SMB".into())],
                    include_blank: false,
                    all: false,
                });
            }),
        ),
    ];
    for (why, expected, change) in mutations {
        let mut wb = workbook();
        let mut spec = spec();
        change(&mut spec);
        let err = write_model_pivot(&mut wb, "Pivot", at("A1"), &spec, &report(), None).expect_err(why);
        assert!(matches!(err, IoError::Format(_)), "{why}: {err:?}");
        assert!(err.to_string().contains(expected), "{why}: {err}");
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
    assert!(spec.relationships.is_empty(), "relationships whose endpoints the cache does not declare are dropped");
}

#[test]
fn an_axis_leading_with_values_finds_the_real_first_field() {
    // `x="-2"` is the Values field, not an axis field: layout and subtotals must come from the
    // first real field behind it, not be read as if the axis had no first field at all
    // (eliets2, #3412).
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="external" connectionId="1"/><cacheFields count="1"><cacheField name="[Sales].[Region].[Region]" caption="Region" numFmtId="0" hierarchy="0" level="1"><sharedItems count="2"><s v="East"/><s v="West"/></sharedItems></cacheField></cacheFields><cacheHierarchies count="1"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" count="2" memberValueDatatype="130"/></cacheHierarchies></pivotCacheDefinition>"#;
    let table = r#"<?xml version="1.0"?><pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1" dataCaption="Values"><location ref="A3"/><pivotFields count="1"><pivotField axis="axisRow" showAll="0"/></pivotFields><rowFields count="2"><field x="-2"/><field x="0"/></rowFields></pivotTableDefinition>"#;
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
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    let spec = &pivots[0].spec;
    assert_eq!(spec.row_fields, vec![field("Sales", "Region")], "the Values entry is not an axis field");
    assert!(spec.row_subtotals, "the first real row field's own defaultSubtotal is read, not dropped with the Values entry");
    assert!(report.warnings.iter().any(|w| w.contains("Values on rows")), "{:?}", report.warnings);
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
fn a_member_value_containing_the_delimiter_round_trips() {
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("A.&[B".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("A.&[B".into())], "the delimiter inside the member is data");
}

#[test]
fn each_value_field_keeps_its_own_caption() {
    let mut spec = spec();
    spec.values = vec![
        ModelPivotValue { measure: "Total Amount".into(), caption: "Actual".into(), number_format: None },
        ModelPivotValue { measure: "Total Amount".into(), caption: "Comparison".into(), number_format: None },
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    let captions: Vec<&str> = pivots[0].spec.values.iter().map(|value| value.caption.as_str()).collect();
    assert_eq!(captions, ["Actual", "Comparison"], "both values share the measure but keep their captions");
}

#[test]
fn custom_value_formats_round_trip() {
    let mut spec = spec();
    spec.values[0].number_format = Some("yyyy-mm-dd".into());
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&bytes);
    let table = text(&parts, "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("numFmtId=\"164\""), "the value names its custom format: {table}");
    let styles = text(&parts, "xl/styles.xml");
    assert!(styles.contains("formatCode=\"yyyy-mm-dd\""), "styles registers the custom code: {styles}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots[0].spec.values[0].number_format.as_deref(), Some("yyyy-mm-dd"));
}

#[test]
fn a_worksheet_pivot_with_the_same_name_is_a_conflict() {
    let mut wb = workbook();
    wb.sheet_mut(1).expect("Pivot sheet").pivots.push(PivotTable { name: "ModelPivot".into(), ..PivotTable::default() });
    let err = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect_err("the name belongs to a worksheet pivot");
    assert!(matches!(err, IoError::Format(_)), "{err:?}");
    assert!(err.to_string().contains("worksheet PivotTable"), "{err}");
    assert_eq!(wb.sheet(1).map(|sheet| sheet.value(at("A3"))), Some(Value::default()), "neither pivot changed");
}

#[test]
fn a_reapplied_pivot_clears_the_cells_it_no_longer_owns() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let smaller = vec![vec![Value::text("Segment")], vec![Value::text("Region")]];
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &smaller, None).unwrap();
    let sheet = wb.sheet(1).expect("Pivot sheet");
    assert_eq!(sheet.value(at("A4")), Value::text("Region"), "the new report is written");
    assert_eq!(sheet.value(at("A5")), Value::default(), "the old data rows are cleared");
    assert_eq!(sheet.value(at("A7")), Value::default(), "the old report footprint is cleared");
}

#[test]
fn a_failed_save_leaves_the_workbook_unchanged() {
    let mut wb = workbook();
    wb.sheets.push(Arc::new(Sheet::new("Bad/Name")));
    let err = write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect_err("the invalid sheet name fails serialization");
    assert!(matches!(err, IoError::Format(_)), "{err:?}");
    assert_eq!(wb.sheet(1).map(|sheet| sheet.value(at("A3"))), Some(Value::default()), "no report cells were committed");
    assert!(wb.preserved.is_none(), "no pivot parts were committed");
}

#[test]
fn a_flagged_model_connection_is_reused() {
    let mut wb = workbook();
    let kept = r#"<connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="7" name="Local Model" type="5"><extLst><ext uri="{DE250136-89BD-433C-8126-D09CA5730AF9}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:connection id="" model="1"/></ext></extLst></connection></connections>"#;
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
    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    assert!(cache.contains("connectionId=\"7\""), "the flagged model connection keeps its id: {cache}");
}

#[test]
fn kept_model_pivots_read_the_model_metadata() {
    let mut wb = workbook();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let (pivots, warnings) = read_kept_model_pivots(&wb).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
    let read = &pivots[0].spec;
    assert_eq!(read.relationships, relationships(), "relationships come from the kept dataModel extension");
    let sales = read.tables.iter().find(|table| table.name == "Sales").expect("Sales table");
    assert_eq!(sales.connection, "WorksheetConnection_book.xlsx!Sales", "connection names come from the kept extension");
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
fn a_connection_is_resolved_for_a_table_name_containing_a_bang() {
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\" type=\"5\"/><connection id=\"2\" name=\"WorksheetConnection_book.xlsx!Sales!2024\" type=\"102\"/></connections>";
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
    spec.tables = vec![ModelPivotTable {
        name: "Sales!2024".into(),
        connection: String::new(),
        columns: vec![column("Region", "Region", ModelPivotDataType::Text)],
    }];
    spec.relationships.clear();
    spec.measures.clear();
    spec.values.clear();
    spec.filters.clear();
    spec.row_fields = vec![field("Sales!2024", "Region")];
    spec.row_members.clear();
    spec.column_fields.clear();
    spec.column_members.clear();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let parts = entries(&write_xlsx(&wb).unwrap());
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert!(wb_xml.contains("connection=\"WorksheetConnection_book.xlsx!Sales!2024\""), "{wb_xml}");
}

/// The workbook relationship of the model database.
const MODEL_REL: &str =
    r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="model/item.data"/>"#;
/// The workbook relationship of the connections part.
const CONNECTIONS_REL: &str =
    r#"<Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#;
/// The model connection Excel writes with a Data Model.
const MODEL_CONNECTIONS: &str = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" keepAlive="1" name="ThisWorkbookDataModel" description="Data Model" type="5" refreshedVersion="8" minRefreshableVersion="5"><dbPr connection="Data Model Connection" command="Model" commandType="1"/><olapPr sendLocale="1" rowDrillCount="1000"/></connection></connections>"#;
const WORKBOOK_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const SHEET_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
const CONNECTIONS_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml";

/// A package with a workbook-level data-model database, its `powerPivotData` relationship and the
/// connections that load it.
///
/// The model is kept on read only together with the workbook's connections (an OLAP cache names its
/// connection by id, so a model without them cannot be refreshed), so the package carries the model
/// connection Excel always writes with it — see
/// [`a_model_without_connections_is_dropped_rather_than_kept`].
fn with_model_part() -> Vec<u8> {
    let ct = format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="{}"/><Override PartName="/xl/workbook.xml" ContentType="{WORKBOOK_CT}"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SHEET_CT}"/><Override PartName="/xl/connections.xml" ContentType="{CONNECTIONS_CT}"/></Types>"#,
        crate::pivot_model::CT_MODEL_DATA
    );
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{MODEL_REL}{CONNECTIONS_REL}</Relationships>"#
    );
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    super::make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/connections.xml", MODEL_CONNECTIONS.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/model/item.data", b"the model database"),
    ])
}

/// The same package with its connections part and workbook relationship taken out.
fn model_part_without_connections() -> Vec<u8> {
    let mut parts: Vec<(String, Vec<u8>)> = entries(&with_model_part())
        .into_iter()
        .filter(|(name, _)| name != "xl/connections.xml")
        .map(|(name, data)| {
            if name == "xl/_rels/workbook.xml.rels" {
                let text = String::from_utf8(data).unwrap();
                (name, text.replace(CONNECTIONS_REL, "").into_bytes())
            } else {
                (name, data)
            }
        })
        .collect();
    parts.sort();
    super::make_zip(&parts.iter().map(|(name, data)| (name.as_str(), data.as_slice())).collect::<Vec<_>>())
}

#[test]
fn a_model_without_connections_is_dropped_rather_than_kept() {
    // Why [`with_model_part`] declares the model connection: a database nothing loads its tables
    // through is dropped, with a warning, so no attach could ever have kept it.
    let (wb, report) = read_xlsx(&model_part_without_connections()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("Data Model was dropped")), "{:?}", report.warnings);
    let parts = entries(&write_xlsx(&wb).unwrap());
    assert!(!parts.contains_key("xl/model/item.data"), "parts {:?}", parts.keys().collect::<Vec<_>>());
}

#[test]
fn the_model_database_survives_a_read_and_save() {
    let bytes = with_model_part();
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let out = write_xlsx(&wb).unwrap();
    let parts = entries(&out);
    assert_eq!(parts.get("xl/model/item.data").map(Vec::as_slice), Some(&b"the model database"[..]), "parts {:?}", parts.keys().collect::<Vec<_>>());
    let ct = text(&parts, "[Content_Types].xml");
    assert!(ct.contains("Extension=\"data\""), "{ct}");
    let rels = text(&parts, "xl/_rels/workbook.xml.rels");
    assert!(rels.contains("relationships/powerPivotData"), "{rels}");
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

// ------------------------------------------------------- review findings: ids, axes, items, pages

/// A workbook that keeps a range PivotTable cache registered under `id` the way a read of a package
/// has it: one `pivotCache` element per cache, related from the workbook.
fn wb_keeping_range_cache(id: u32) -> Workbook {
    let cache = r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource type="worksheet"><worksheetSource ref="A1:B2" sheet="Data"/></cacheSource><cacheFields count="0"/></pivotCacheDefinition>"#;
    let rel = PreservedRel {
        id: "rId5".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition".into(),
        target: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        external: false,
    };
    let mut wb = workbook();
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/pivotCache/pivotCacheDefinition1.xml".into(),
            content_type: crate::pivot_model::CT_PIVOT_CACHE_DEF.into(),
            data: Arc::from(cache.as_bytes().to_vec()),
            ..Default::default()
        }],
        rels: vec![rel.clone()],
        elements: vec![PreservedXml {
            slot: "pivotCache".into(),
            xml: format!(
                r#"<pivotCache xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" cacheId="{id}" r:id="{}"/>"#,
                rel.id
            ),
        }],
        ..Default::default()
    }));
    wb
}

#[test]
fn a_model_cache_does_not_take_a_kept_range_caches_id() {
    // A read registers each kept cache in its own `pivotCache` element; an attach that only looked at
    // the `<pivotCaches>` element it wrote itself would claim an id a range cache already holds, and
    // the save would register the model cache under nothing.
    let mut wb = wb_keeping_range_cache(1);
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let kept = wb.preserved.as_deref().expect("the workbook keeps content");
    let element = kept.elements.iter().find(|e| e.slot == "pivotCaches").expect("the model caches element");
    assert!(element.xml.contains("cacheId=\"2\""), "the model cache must not claim the kept id: {}", element.xml);
    let table = kept.parts.iter().find(|q| q.content_type == crate::pivot_model::CT_PIVOT_TABLE).expect("a pivot definition");
    let xml = String::from_utf8_lossy(&table.data).into_owned();
    assert!(xml.contains("cacheId=\"2\""), "the definition names the id its cache was given: {xml}");
}

#[test]
fn a_second_pivot_never_shares_the_registered_cache_id() {
    // Two differently named pivots asked for the default cache id 1: the first holds it, so the
    // second is registered — and defines itself — under the next one.
    let mut wb = workbook();
    let mut second = spec();
    second.name = "ModelPivot2".into();
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    attach_model_pivot(&mut wb, "Pivot", at("A12"), &second, &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let wb_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(wb_xml.matches("<pivotCache ").count(), 2, "both caches are registered: {wb_xml}");
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 2, "{:?}", warnings.warnings);
    let first = pivots.iter().find(|p| p.spec.name == "ModelPivot").expect("the first pivot");
    let other = pivots.iter().find(|p| p.spec.name == "ModelPivot2").expect("the second pivot");
    assert_ne!(first.spec.cache_id, other.spec.cache_id, "two caches share one workbook id");
    assert_eq!(other.spec.cache_id, 2);
    assert_package_is_consistent(&bytes);
}

#[test]
fn a_new_model_connection_does_not_take_an_id_a_query_holds() {
    // The default spec asks for connection id 1, which the workbook's query already has: two
    // connections under one id leave the cache naming whichever Excel reads first.
    let mut wb = workbook();
    let kept = "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"1\" name=\"Query - Sales\" type=\"1\"/></connections>";
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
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
    assert!(connections.contains("id=\"1\" name=\"Query - Sales\""), "{connections}");
    assert!(connections.contains("id=\"2\" keepAlive=\"1\" name=\"ThisWorkbookDataModel\""), "the model connection took a used id: {connections}");
    assert!(
        text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml").contains("connectionId=\"2\""),
        "the cache must name the connection the file gave the model"
    );
}

#[test]
fn a_multi_field_axis_lists_one_item_per_rendered_tuple() {
    // A row axis of two fields has one item per tuple, each naming both field positions: a repeated
    // prefix has to be explicit or the tuples collapse into one list of members.
    let mut spec = spec();
    spec.row_fields = vec![field("Sales", "Region"), field("Products", "Category")];
    spec.row_members = vec![
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())],
    ];
    spec.column_fields.clear();
    spec.column_members.clear();
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("<rowItems count=\"5\">"), "{table}");
    assert!(
        table.contains("<i><x/><x/></i><i><x/><x v=\"1\"/></i><i><x v=\"1\"/><x/></i><i><x v=\"1\"/><x v=\"1\"/></i>"),
        "each item must name every field of its tuple: {table}"
    );
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Region"), field("Products", "Category")]);
    assert_eq!(pivots[0].spec.row_members[1], vec![ModelPivotScalar::Text("Hardware".into()), ModelPivotScalar::Text("Software".into())]);
    assert_package_is_consistent(&bytes);
}

#[test]
fn an_axis_field_without_members_has_no_item_list() {
    // An index into a field with no shared items resolves to nothing, so the axis is left out rather
    // than written with items that name no member.
    let mut spec = spec();
    spec.row_members = vec![vec![]];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(!table.contains("<rowItems"), "a field with no members cannot be indexed: {table}");
    assert!(table.contains("<colItems count="), "the column axis keeps its members: {table}");
}

#[test]
fn a_filter_member_is_escaped_once_and_reads_back() {
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("R&D".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains("name=\"[Customers].[Segment].&amp;[R&amp;D]\""), "{table}");
    assert!(!table.contains("&amp;amp;"), "the member was escaped twice: {table}");
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("R&D".into())]);
}

#[test]
fn a_single_page_selection_keeps_its_value_type() {
    for value in [ModelPivotScalar::Boolean(true), ModelPivotScalar::Number(42.0), ModelPivotScalar::Text("SMB".into()), ModelPivotScalar::Blank] {
        let mut spec = spec();
        spec.filters[0].allowed = vec![value.clone()];
        let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
        let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
        assert_eq!(pivots.len(), 1, "{value:?}: {:?}", warnings.warnings);
        let filter = &pivots[0].spec.filters[0];
        if matches!(value, ModelPivotScalar::Blank) {
            // A blank is the shared item `<m/>`, not a member called `(blank)`.
            assert!(filter.allowed.is_empty() && filter.include_blank && !filter.all, "a blank selection came back as text: {filter:?}");
        } else {
            assert_eq!(filter.allowed, vec![value.clone()], "the selection lost its type: {filter:?}");
        }
    }
}

#[test]
fn a_member_called_all_stays_selected() {
    // `(All)` is the hierarchy's `[All]` unique name, not a caption: a real member called `All` is
    // written as `&[All]` and must still read as selected.
    let mut spec = spec();
    spec.filters[0].allowed = vec![ModelPivotScalar::Text("All".into())];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert!(table.contains(".&amp;[All]\""), "the member is written as a selection: {table}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    let filter = &pivots[0].spec.filters[0];
    assert_eq!(filter.allowed, vec![ModelPivotScalar::Text("All".into())], "{filter:?}");
    assert!(!filter.all, "a member called All is not the unfiltered state");
}

#[test]
fn an_unfiltered_page_selection_reads_as_all() {
    let mut spec = spec();
    spec.filters[0].allowed.clear();
    spec.filters[0].all = true;
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
    let filter = &pivots[0].spec.filters[0];
    assert!(filter.all && filter.allowed.is_empty() && !filter.include_blank, "{filter:?}");
}

#[test]
fn a_refused_attach_leaves_the_workbook_unchanged() {
    // A named spec with no tables has no model hierarchy, so building its cache fails. The cells, the
    // connections part and any stale pivot must not have moved by then.
    let mut wb = workbook();
    wb.sheet_mut(1).expect("the Pivot sheet").set_value(at("A3"), Value::text("keep me"));
    let mut spec = spec();
    spec.tables.clear();
    spec.measures.clear();
    spec.row_fields.clear();
    spec.row_members.clear();
    spec.column_fields.clear();
    spec.column_members.clear();
    spec.filters.clear();
    spec.values.clear();
    spec.relationships.clear();
    let before = wb.clone();
    let err = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).unwrap_err();
    assert!(format!("{err:?}").contains("no model hierarchy"), "{err:?}");
    assert_eq!(wb, before, "a refused Apply changed the workbook");
    assert_eq!(wb.sheet(1).expect("the Pivot sheet").value(at("A3")), Value::text("keep me"));
}

#[test]
fn applying_a_pivot_leaves_a_shared_cache_to_the_pivot_that_uses_it() {
    let (mut wb, _) = read_xlsx(&written_with_model()).unwrap();
    // An imported workbook can have two PivotTables read one cache. Re-applying one of them must not
    // rewrite the field layout the other one's indexes point into.
    let sheet = wb.sheet_mut(1).expect("the Pivot sheet");
    let kept = Arc::make_mut(sheet.preserved.get_or_insert_with(|| Arc::new(Preserved::default())));
    let first = kept.parts.iter().find(|q| q.content_type == crate::pivot_model::CT_PIVOT_TABLE).expect("the reopened PivotTable").clone();
    let mut twin = first;
    twin.name = "xl/pivotTables/pivotTable9.xml".into();
    twin.data = Arc::from(String::from_utf8_lossy(&twin.data).replace("ModelPivot", "OtherPivot").into_bytes());
    kept.parts.push(twin);
    kept.rels.push(PreservedRel {
        id: "gcRel9".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable".into(),
        target: "xl/pivotTables/pivotTable9.xml".into(),
        external: false,
    });
    let cache_before = wb
        .preserved
        .as_deref()
        .expect("the workbook keeps content")
        .parts
        .iter()
        .find(|q| q.name.ends_with("pivotCacheDefinition1.xml"))
        .expect("the shared cache")
        .data
        .clone();

    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();

    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(
        text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml"),
        String::from_utf8(cache_before.to_vec()).unwrap(),
        "the cache another PivotTable reads was rewritten"
    );
    assert_package_is_consistent(&bytes);
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 2, "{:?}", warnings.warnings);
    let other = pivots.iter().find(|p| p.spec.name == "OtherPivot").expect("the other pivot keeps its cache registration");
    assert_eq!(other.spec.row_fields, vec![field("Sales", "Region")], "its cache kept the fields it had");
    let updated = pivots.iter().find(|p| p.spec.name == "ModelPivot").expect("the reapplied pivot");
    assert_eq!(updated.spec.row_fields, vec![field("Sales", "Product")]);
}

#[test]
fn a_reopened_pivot_is_updated_in_place() {
    use crate::read_kept_model_pivots;

    // A saved-and-reopened data-model pivot is kept with its sheet, not with the workbook: both the
    // field list's read and a same-name Apply have to see it there.
    let (mut wb, _) = read_xlsx(&written_with_model()).unwrap();
    let (kept, warnings) = read_kept_model_pivots(&wb).unwrap();
    assert_eq!(kept.len(), 1, "the reopened pivot is visible without a save: {:?}", warnings.warnings);
    assert_eq!(kept[0].sheet, "Pivot");
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec_with_fields("Sales", "Product"), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    assert_eq!(
        pivot_parts(&parts, "xl/pivotTables", "pivotTable"),
        vec!["xl/pivotTables/pivotTable1.xml"],
        "a second definition was written beside the reopened pivot"
    );
    let (pivots, warnings) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", warnings.warnings);
    assert_eq!(pivots[0].spec.row_fields, vec![field("Sales", "Product")]);
    assert_package_is_consistent(&bytes);
}

#[test]
fn an_olap_server_cache_is_not_read_as_a_model_pivot() {
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rels_ns = "http://schemas.openxmlformats.org/package/2006/relationships";
    let rels = |body: String| format!(r#"<?xml version="1.0"?><Relationships xmlns="{rels_ns}">{body}</Relationships>"#);
    let cache = format!(
        r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="{ns}"><cacheSource type="external" connectionId="3"/><cacheFields count="1"><cacheField name="[Sales].[Region].[Region]" caption="Region" hierarchy="0" level="1"><sharedItems count="1"><s v="East"/></sharedItems></cacheField></cacheFields><cacheHierarchies count="1"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" memberValueDatatype="130"/></cacheHierarchies></pivotCacheDefinition>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><pivotTableDefinition xmlns="{ns}" name="Server" cacheId="1"><location ref="A3:B4" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/><pivotFields count="1"><pivotField axis="axisRow" showAll="0"/></pivotFields><rowFields count="1"><field x="0"/></rowFields></pivotTableDefinition>"#
    );
    let connections = format!(
        r#"<?xml version="1.0"?><connections xmlns="{ns}"><connection id="1" name="ThisWorkbookDataModel" type="5"/><connection id="3" name="Contoso" type="5"><dbPr connection="Provider=MSOLAP.4;Data Source=server" command="AdventureWorks"/></connection></connections>"#
    );
    let table_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/>"#.to_string());
    let sheet_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/>"#.to_string());
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table.as_str()),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache.as_str()),
        ("xl/connections.xml", connections.as_str()),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels.as_str()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_str()),
    ];
    let bytes = minimal(
        "",
        &parts,
        r#"<Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="connections.xml"/>"#,
        "",
    );
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert!(pivots.is_empty(), "a server-backed OLAP pivot is not a model pivot: {:?}", pivots.iter().map(|p| &p.spec.name).collect::<Vec<_>>());
    assert!(report.warnings.iter().any(|w| w.contains("not the workbook's Data Model")), "{:?}", report.warnings);
}

#[test]
fn an_unreadable_shared_item_keeps_the_later_indexes() {
    // An `<e>` error item is not a member a spec can name, but the pivot's `<item x>` counts it: the
    // filter that names index 1 selects `East`, not whatever shifted into its place.
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rels_ns = "http://schemas.openxmlformats.org/package/2006/relationships";
    let rels = |body: String| format!(r#"<?xml version="1.0"?><Relationships xmlns="{rels_ns}">{body}</Relationships>"#);
    let cache = format!(
        r##"<?xml version="1.0"?><pivotCacheDefinition xmlns="{ns}"><cacheSource type="external" connectionId="1"/><cacheFields count="1"><cacheField name="[Sales].[Region].[Region]" caption="Region" hierarchy="0" level="1"><sharedItems count="3"><e v="#DIV/0!"/><s v="East"/><s v="West"/></sharedItems></cacheField></cacheFields><cacheHierarchies count="1"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" memberValueDatatype="130"/></cacheHierarchies></pivotCacheDefinition>"##
    );
    let table = format!(
        r#"<?xml version="1.0"?><pivotTableDefinition xmlns="{ns}" name="Err" cacheId="1"><location ref="A3:B4" firstHeaderRow="0" firstDataRow="1" firstDataCol="0"/><pivotFields count="1"><pivotField axis="axisPage" multipleItemSelectionAllowed="1" showAll="0"><items count="1"><item x="1"/></items></pivotField></pivotFields><pageFields count="1"><pageField fld="0" hier="0"/></pageFields></pivotTableDefinition>"#
    );
    let table_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/>"#.to_string());
    let sheet_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/>"#.to_string());
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table.as_str()),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache.as_str()),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels.as_str()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_str()),
    ];
    let (pivots, report) = read_model_pivots(&minimal("", &parts, "", "")).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(pivots[0].spec.filters[0].allowed, vec![ModelPivotScalar::Text("East".into())]);
}

#[test]
fn axis_members_are_read_in_the_pivot_item_order() {
    // The cache's shared items are `[East, West]`; this report shows West first, and the field list
    // re-applied from a read must keep the order the reader saw.
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rels_ns = "http://schemas.openxmlformats.org/package/2006/relationships";
    let rels = |body: String| format!(r#"<?xml version="1.0"?><Relationships xmlns="{rels_ns}">{body}</Relationships>"#);
    let cache = format!(
        r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="{ns}"><cacheSource type="external" connectionId="1"/><cacheFields count="1"><cacheField name="[Sales].[Region].[Region]" caption="Region" hierarchy="0" level="1"><sharedItems count="2"><s v="East"/><s v="West"/></sharedItems></cacheField></cacheFields><cacheHierarchies count="1"><cacheHierarchy uniqueName="[Sales].[Region]" caption="Region" attribute="1" dimensionUniqueName="[Sales]" memberValueDatatype="130"/></cacheHierarchies></pivotCacheDefinition>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><pivotTableDefinition xmlns="{ns}" name="Shown" cacheId="1" rowGrandTotals="1" colGrandTotals="1"><location ref="A3:B5" firstHeaderRow="0" firstDataRow="1" firstDataCol="1"/><pivotFields count="1"><pivotField axis="axisRow" allDrilled="1" showAll="0"><items count="2"><item x="1"/><item x="0"/></items></pivotField></pivotFields><rowFields count="1"><field x="0"/></rowFields><rowItems count="3"><i><x v="1"/></i><i><x/></i><i t="grand"><x/></i></rowItems></pivotTableDefinition>"#
    );
    let table_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/>"#.to_string());
    let sheet_rels = rels(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/>"#.to_string());
    let parts = [
        ("xl/pivotTables/pivotTable1.xml", table.as_str()),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache.as_str()),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels.as_str()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_str()),
    ];
    let (pivots, report) = read_model_pivots(&minimal("", &parts, "", "")).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    assert_eq!(
        pivots[0].spec.row_members[0],
        vec![ModelPivotScalar::Text("East".into()), ModelPivotScalar::Text("West".into())],
        "the axis index maps through the field's pivot items into shared items"
    );
}

/// A package holding a data-model pivot, its cache, its connections and its model database: the
/// parts a save keeps and a reopen brings back.
fn written_with_model() -> Vec<u8> {
    write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec(), &report(), Some(b"the model database")).unwrap()
}

/// The `<maps>` keep the sorted measure-group numbers — with "Measures" where it sorts — and one
/// entry per (group, dimension) pair (CodeRabbit, #3412).
#[test]
fn map_measure_groups_keep_sorted_numbers_and_one_entry_per_pair() {
    let parts = entries(&written());
    let cache = text(&parts, "xl/pivotCache/pivotCacheDefinition1.xml");
    let maps: Vec<&str> = cache.split("<map ").skip(1).map(|piece| piece.split('/').next().unwrap_or("")).collect();
    // Sorted tables: Customers, Products, Sales. "Measures" sorts after Customers, so dimensions
    // are Customers=0, Measures=1, Products=2, Sales=3 and the group numbers are the sorted
    // positions Customers=0, Products=1, Sales=2.
    assert_eq!(
        maps,
        [
            "measureGroup=\"0\" dimension=\"0\"",
            "measureGroup=\"1\" dimension=\"2\"",
            "measureGroup=\"2\" dimension=\"3\"",
            "measureGroup=\"2\" dimension=\"2\"",
            "measureGroup=\"1\" dimension=\"3\"",
            "measureGroup=\"2\" dimension=\"0\"",
            "measureGroup=\"0\" dimension=\"3\"",
        ]
    );
}

/// A columnless table and a measure homed on another table come back in their spec order, and
/// each table keeps its own columns (CodeRabbit, #3412).
#[test]
fn columnless_tables_and_measure_homes_round_trip_in_order() {
    let mut spec = spec();
    spec.tables.push(ModelPivotTable { name: "Empty".into(), connection: String::new(), columns: Vec::new() });
    spec.tables.push(ModelPivotTable { name: "Home".into(), connection: String::new(), columns: Vec::new() });
    spec.measures.push(ModelPivotMeasure { table: "Home".into(), name: "Extra".into(), formula: "1".into(), number_format: None });
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let (pivots, report) = read_model_pivots(&bytes).unwrap();
    assert_eq!(pivots.len(), 1, "{:?}", report.warnings);
    let read = &pivots[0].spec;
    let names: Vec<&str> = read.tables.iter().map(|table| table.name.as_str()).collect();
    assert_eq!(names, ["Sales", "Products", "Customers", "Empty", "Home"]);
    let homes: Vec<(&str, &str)> = read.measures.iter().map(|measure| (measure.name.as_str(), measure.table.as_str())).collect();
    assert_eq!(homes, [("Total Amount", "Sales"), ("Extra", "Home")]);
    let columns = |name: &str| read.tables.iter().find(|table| table.name == name).map(|table| table.columns.len());
    assert_eq!((columns("Empty"), columns("Home"), columns("Sales")), (Some(0), Some(0), Some(5)));
}

/// An imported model table declaration keeps its own id and is replaced by name instead of being
/// duplicated (CodeRabbit, #3412).
#[test]
fn an_imported_model_table_keeps_its_id_and_is_not_duplicated() {
    let mut wb = workbook();
    let ext = r#"<ext uri="{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x15:dataModel><x15:modelTables><x15:modelTable id="Sales" name="Sales" connection="WorksheetConnection_book.xlsx!Sales"/></x15:modelTables></x15:dataModel></ext>"#;
    wb.preserved = Some(Arc::new(Preserved { elements: vec![PreservedXml { slot: "ext".into(), xml: ext.into() }], ..Default::default() }));
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let workbook_xml = text(&parts, "xl/workbook.xml");
    assert_eq!(workbook_xml.matches("<x15:modelTable ").count(), 3, "one declaration per table: {workbook_xml}");
    assert!(workbook_xml.contains("id=\"Sales\" name=\"Sales\""), "the imported declaration keeps its id: {workbook_xml}");
}

/// The model part counts toward the preserved budget: adding it must not push the workbook past
/// the reader's part limit (CodeRabbit, #3412).
#[test]
fn the_model_part_counts_toward_the_preserved_part_budget() {
    let mut wb = workbook();
    // The connections part, the cache and the table part fit exactly; a new model part does not.
    let parts: Vec<PreservedPart> = (0..crate::passthrough::MAX_KEPT_PARTS - 3)
        .map(|i| PreservedPart {
            name: format!("xl/kept{i}.bin"),
            content_type: "application/octet-stream".into(),
            data: Arc::from(Vec::new()),
            ..Default::default()
        })
        .collect();
    wb.preserved = Some(Arc::new(Preserved { parts, ..Default::default() }));
    let err = write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), Some(b"model bytes")).expect_err("over the preserved part limit");
    assert!(matches!(err, IoError::TooLarge(_)), "{err:?}");
    write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), None).expect("the same workbook fits without a new model part");
}

/// A custom format code is registered once and both values reuse its deterministic id
/// (CodeRabbit, #3412).
#[test]
fn custom_value_formats_share_one_ordered_id_lookup() {
    let mut spec = spec();
    spec.values = vec![
        ModelPivotValue { measure: "Total Amount".into(), caption: "A".into(), number_format: Some("0.000".into()) },
        ModelPivotValue { measure: "Total Amount".into(), caption: "B".into(), number_format: Some("0.000".into()) },
        ModelPivotValue { measure: "Total Amount".into(), caption: "C".into(), number_format: Some("0.0000".into()) },
    ];
    let bytes = write_model_pivot(&mut workbook(), "Pivot", at("A3"), &spec, &report(), None).unwrap();
    let table = text(&entries(&bytes), "xl/pivotTables/pivotTable1.xml");
    assert_eq!(table.matches("numFmtId=\"164\"").count(), 2, "{table}");
    assert_eq!(table.matches("numFmtId=\"165\"").count(), 1, "{table}");
}

/// Appending the model connection must not push a connections part past the reader's element
/// limit: the part is refused before it is stored (CodeRabbit, #3412).
#[test]
fn a_connections_part_over_the_element_limit_is_refused() {
    let mut wb = workbook();
    let mut kept = String::from(
        "<connections xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><connection id=\"4\" name=\"Query - Sales\" type=\"1\"/>",
    );
    kept.push_str(&"<p/>".repeat(crate::xml::MAX_XML_NODES - 2));
    kept.push_str("</connections>");
    wb.preserved = Some(Arc::new(Preserved {
        parts: vec![PreservedPart {
            name: "xl/connections.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml".into(),
            data: Arc::from(kept.as_bytes().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut spec = spec();
    spec.connection_id = 7;
    let err = attach_model_pivot(&mut wb, "Pivot", at("A3"), &spec, &report(), None).expect_err("the patched part exceeds the node limit");
    assert!(matches!(err, IoError::Format(_)), "{err:?}");
    assert!(err.to_string().contains("element limit"), "{err}");
    let preserved = wb.preserved.as_ref().expect("the kept part stands");
    assert_eq!(preserved.parts[0].data.len(), kept.len(), "the over-limit part was not stored");
}

/// Replacing the model removes an old model extension when the replacement cannot be declared
/// (CodeRabbit, #3412).
#[test]
fn a_replacement_model_without_connections_removes_the_old_model_extension() {
    let mut wb = workbook();
    write_model_pivot(&mut wb, "Pivot", at("A3"), &spec(), &report(), Some(b"old model")).unwrap();
    let replacement = ModelPivotSpec {
        name: "ModelPivot".into(),
        cache_id: 1,
        connection_id: 1,
        tables: vec![ModelPivotTable { name: "New".into(), connection: String::new(), columns: vec![column("C", "C", ModelPivotDataType::Text)] }],
        relationships: Vec::new(),
        measures: Vec::new(),
        row_fields: vec![field("New", "C")],
        row_members: vec![vec![ModelPivotScalar::Text("x".into())]],
        column_fields: Vec::new(),
        column_members: Vec::new(),
        filters: Vec::new(),
        values: Vec::new(),
        layout: ModelPivotLayout::Tabular,
        row_subtotals: true,
        column_subtotals: false,
        subtotal_top: false,
        grand_totals: true,
        style: None,
    };
    let report = vec![vec![Value::text("C")], vec![Value::text("x")]];
    attach_model_pivot(&mut wb, "Pivot", at("A3"), &replacement, &report, Some(b"new model")).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let parts = entries(&bytes);
    let workbook_xml = text(&parts, "xl/workbook.xml");
    assert!(!workbook_xml.contains("<x15:dataModel>"), "the old model extension was removed: {workbook_xml}");
    let (pivots, _) = read_model_pivots(&bytes).unwrap();
    let table_names: Vec<&str> = pivots[0].spec.tables.iter().map(|table| table.name.as_str()).collect();
    assert_eq!(table_names, ["New"], "only the replacement model's table is described");
}
