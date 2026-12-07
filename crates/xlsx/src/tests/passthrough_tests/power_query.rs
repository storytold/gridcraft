use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Table, TableColumn, Workbook};

use super::*;

const LOADED: &[u8] = include_bytes!("power_query/loaded_to_sheet.xlsx");
const CONNECTION_ONLY: &[u8] = include_bytes!("power_query/three_queries.xlsx");
const WORKBOOK: &str = "xl/workbook.xml";
const TABLE: &str = "xl/tables/table1.xml";
const QUERY: &str = "xl/queryTables/queryTable1.xml";

fn target(u: &Unpacked, owner: &str, kind: &str) -> String {
    let rels: Vec<_> = u.rels(owner).into_iter().filter(|(_, ty, _, _)| ty.rsplit('/').next() == Some(kind)).collect();
    assert_eq!(rels.len(), 1, "{owner}: expected one {kind} relationship, got {rels:?}");
    let (_, _, target, external) = rels.into_iter().next().unwrap();
    assert!(!external);
    target
}

fn assert_workbook_query(u: &Unpacked, source: &Unpacked, connections: bool) {
    u.assert_valid();
    let item = target(u, WORKBOOK, "customXml");
    assert_eq!(u.parts[&item], source.parts["customXml/item1.xml"]);
    let props = target(u, &item, "customXmlProps");
    assert_eq!(u.parts[&props], source.parts["customXml/itemProps1.xml"]);
    if connections {
        assert_eq!(u.parts[&target(u, WORKBOOK, "connections")], source.parts["xl/connections.xml"]);
    } else {
        assert!(!u.rels(WORKBOOK).iter().any(|r| r.1.ends_with("/connections")));
    }
}

fn output_name(u: &Unpacked) -> Option<xml::El> {
    xml::parse(&u.parts[WORKBOOK]).unwrap().child("definedNames")?.kids("definedName").find(|n| n.attr("name") == Some("ExternalData_1")).cloned()
}

fn table_link(u: &Unpacked, sheet: &str, name: &str) -> (String, craft_xml::El) {
    u.rels(&sheet_part(u, sheet))
        .into_iter()
        .filter(|r| r.1.ends_with("/table"))
        .find_map(|(_, _, part, _)| {
            let table = craft_xml::parse(&u.parts[&part]).unwrap();
            (table.attr("displayName") == Some(name)).then_some((part, table))
        })
        .unwrap_or_else(|| panic!("{sheet}: no table {name}"))
}

fn assert_loaded(u: &Unpacked, source: &Unpacked, sheet: &str, name: &str, scope: &str) -> String {
    assert_workbook_query(u, source, true);
    let (path, table) = table_link(u, sheet, name);
    assert_eq!(table.attr("tableType"), Some("queryTable"));
    let original = craft_xml::parse(&source.parts[TABLE]).unwrap();
    for k in ["xr:uid", "mc:Ignorable", "xmlns:mc", "xmlns:xr", "xmlns:xr3"] {
        assert!(original.attr(k).is_some());
        assert_eq!(table.attr(k), original.attr(k), "table {k}");
    }
    assert_eq!(table.child("autoFilter").unwrap().attr("xr:uid"), original.child("autoFilter").unwrap().attr("xr:uid"));
    let columns = |t: &craft_xml::El| t.child("tableColumns").unwrap().children("tableColumn").cloned().collect::<Vec<_>>();
    let current = columns(&table);
    let original = columns(&original);
    assert_eq!(current.len(), 2);
    for (c, o) in current.iter().zip(&original) {
        for k in ["id", "name", "uniqueName", "queryTableFieldId", "xr3:uid"] {
            assert!(o.attr(k).is_some());
            assert_eq!(c.attr(k), o.attr(k), "column {k}");
        }
    }
    let range = output_name(u).unwrap();
    assert_eq!(range.attr("hidden"), Some("1"));
    assert_eq!(range.attr("localSheetId"), Some(scope));
    assert_eq!(range.text, format!("{sheet}!$A$1:$B$3"));
    target(u, &path, "queryTable")
}

fn plain_table(mut table: Table) -> Table {
    table.table_type = None;
    table.connection_id = None;
    table.query_table = None;
    for column in &mut table.columns {
        column.query_field_id = None;
        column.query_source_id = None;
    }
    table
}

fn save_twice(mut wb: Workbook, mut check: impl FnMut(&Unpacked)) {
    for _ in 0..2 {
        let bytes = write_xlsx(&wb).unwrap();
        check(&Unpacked::new(&bytes));
        let (reopened, report) = read_xlsx(&bytes).unwrap();
        assert!(!report.warnings.iter().any(|w| w.contains("queryTable") || w.contains("query table")), "{:?}", report.warnings);
        wb = reopened;
    }
}

#[test]
fn excel_load_to_table_retains_all_query_parts_after_editing_cells() {
    let source = Unpacked::new(LOADED);
    let (mut wb, _) = read_xlsx(LOADED).unwrap();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(4, 4), Value::Number(17.0));
    save_twice(wb, |u| {
        let query = assert_loaded(u, &source, "Sheet1", "Loaded", "0");
        assert_eq!(u.parts[&query], source.parts[QUERY]);
        let sheet = xml::parse(&u.parts[&sheet_part(u, "Sheet1")]).unwrap();
        let row = sheet.child("sheetData").unwrap().kids("row").find(|r| r.attr("r") == Some("5")).unwrap();
        let cell = row.kids("c").find(|c| c.attr("r") == Some("E5")).unwrap();
        assert_eq!(cell.child("v").unwrap().text, "17");
    });
}

#[test]
fn excel_query_follows_its_table_and_sheet_through_rename_and_reorder() {
    let source = Unpacked::new(LOADED);
    let (mut wb, _) = read_xlsx(LOADED).unwrap();
    let mut plain = plain_table(wb.sheets[0].tables[0].clone());
    plain.id = wb.next_object_id();
    plain.name = "UnrelatedTable".into();
    plain.range = RangeRef::parse("E1:F3").unwrap();
    let sheet = wb.sheet_mut(0).unwrap();
    sheet.tables.insert(0, plain);
    sheet.tables[1].name = "RenamedOutput".into();
    sheet.name = "Reordered".into();
    wb.rewrite_references(&|_, expr| gridcraft_formula::adjust::rename_sheet(expr, "Sheet1", "Reordered"));
    wb.sheets.insert(0, Arc::new(Sheet::new("First")));
    for n in &mut wb.names {
        if n.scope == Some(0) {
            n.scope = Some(1);
        }
    }
    save_twice(wb, |u| {
        let query = assert_loaded(u, &source, "Reordered", "RenamedOutput", "1");
        assert_eq!(u.parts[&query], source.parts[QUERY]);
        let (plain, _) = table_link(u, "Reordered", "UnrelatedTable");
        assert!(u.rels(&plain).is_empty());
        assert!(u.rels(&sheet_part(u, "First")).is_empty());
    });
}

#[test]
fn moving_then_narrowing_a_query_table_keeps_its_refresh_target_at_the_new_range() {
    let source = Unpacked::new(LOADED);
    let (mut wb, _) = read_xlsx(LOADED).unwrap();
    wb.names.iter_mut().find(|n| n.name == "ExternalData_1").unwrap().formula = "Sheet1!$B$2:$C$4".into();
    let table = &mut wb.sheet_mut(0).unwrap().tables[0];
    table.columns.pop();
    table.range = RangeRef::parse("B2:B4").unwrap();
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, true);
        let (path, table) = table_link(u, "Sheet1", "Loaded");
        assert_eq!(table.attr("ref"), Some("B2:B4"));
        assert_eq!(table.attr("tableType"), Some("queryTable"));
        let query = xml::parse(&u.parts[&target(u, &path, "queryTable")]).unwrap();
        let fields = query.path(&["queryTableRefresh", "queryTableFields"]).unwrap();
        assert_eq!(fields.attr_u32("count"), Some(1));
        assert_eq!(fields.child("queryTableField").unwrap().attr_u32("tableColumnId"), Some(3));
        assert_eq!(output_name(u).unwrap().text, "Sheet1!$B$2:$B$4");
    });
}

#[test]
fn removing_the_output_table_or_sheet_keeps_the_workbook_queries() {
    let source = Unpacked::new(LOADED);
    let (mut loaded, _) = read_xlsx(LOADED).unwrap();
    loaded.sheets.push(Arc::new(Sheet::new("Other")));
    let mut no_table = loaded.clone();
    no_table.sheet_mut(0).unwrap().tables.clear();
    loaded.sheets.remove(0);
    loaded.names.retain(|n| n.scope != Some(0));
    for wb in [no_table, loaded] {
        save_twice(wb, |u| {
            assert_workbook_query(u, &source, true);
            assert!(!u.parts.keys().any(|p| p.starts_with("xl/queryTables/") || p.starts_with("xl/tables/")));
            assert!(output_name(u).is_none());
        });
    }
}

#[test]
fn a_replacement_table_does_not_take_the_deleted_tables_query() {
    let source = Unpacked::new(LOADED);
    let (mut wb, _) = read_xlsx(LOADED).unwrap();
    let removed = wb.sheet_mut(0).unwrap().tables.pop().unwrap();
    assert_eq!(wb.next_object_id(), removed.id, "the object number is reusable");
    wb.sheet_mut(0).unwrap().tables.push(plain_table(removed));
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, true);
        let (path, table) = table_link(u, "Sheet1", "Loaded");
        assert_eq!(table.attr("tableType"), None);
        assert!(u.rels(&path).is_empty());
        assert!(!u.parts.keys().any(|p| p.starts_with("xl/queryTables/")));
        assert!(output_name(u).is_none());
    });
}

#[test]
fn removing_a_query_table_leaves_an_unrelated_hidden_name_with_the_same_label() {
    let mut source = Unpacked::new(LOADED);
    let workbook = source.text(WORKBOOK).replace("Sheet1!$A$1:$B$3", "Sheet1!$E$1:$E$2");
    source.parts.insert(WORKBOOK.into(), workbook.into_bytes());
    let (mut wb, _) = read_xlsx(&pack(&source)).unwrap();
    wb.sheet_mut(0).unwrap().tables.clear();
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, true);
        assert_eq!(output_name(u).unwrap().text, "Sheet1!$E$1:$E$2");
    });
}

#[test]
fn excel_connection_only_queries_survive_without_an_output_table() {
    let source = Unpacked::new(CONNECTION_ONLY);
    let (mut wb, _) = read_xlsx(CONNECTION_ONLY).unwrap();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), Value::Number(42.0));
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, false);
        assert!(!u.parts.keys().any(|p| p.starts_with("xl/queryTables/") || p.starts_with("xl/tables/")));
    });
}

fn pack(u: &Unpacked) -> Vec<u8> {
    make_zip(&u.parts.iter().map(|(name, bytes)| (name.as_str(), bytes.as_slice())).collect::<Vec<_>>())
}

#[test]
fn a_query_cannot_outlive_its_connections_under_the_kept_byte_limit() {
    let mut source = Unpacked::new(LOADED);
    let connections = "xl/connections.xml";
    let padded = source.text(connections).replace("</connections>", &format!("<!--{}--></connections>", " ".repeat(2048)));
    let connection_bytes = padded.len();
    source.parts.insert(connections.into(), padded.into_bytes());
    let table = source.text(TABLE).replace(" tableType=\"queryTable\"", " tableType=\"queryTable\" connectionId=\"1\"");
    source.parts.insert(TABLE.into(), table.into_bytes());
    let bytes = pack(&source);
    // The query could fit on its own. When the connection doesn't fit, or leaves too little
    // room for the query, write the output only as a plain table.
    for budget in [connection_bytes - 1, connection_bytes] {
        let (wb, report) = crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|limit| {
            let prior = limit.replace(budget);
            let read = read_xlsx(&bytes);
            limit.set(prior);
            read.unwrap()
        });
        assert!(report.warnings.iter().any(|w| w.contains("kept as a plain table")), "{:?}", report.warnings);
        save_twice(wb, |u| {
            u.assert_valid();
            let (path, table) = table_link(u, "Sheet1", "Loaded");
            assert_eq!(table.attr("tableType"), None);
            assert_eq!(table.attr("connectionId"), None);
            assert!(u.rels(&path).is_empty());
            assert_eq!(u.rels(WORKBOOK).iter().any(|r| r.1.ends_with("/connections")), budget == connection_bytes);
        });
    }
}

fn utf16(xml: &str) -> Vec<u8> {
    [0xff, 0xfe].into_iter().chain(xml.encode_utf16().flat_map(u16::to_le_bytes)).collect()
}

#[test]
fn a_query_with_a_malformed_encoding_declaration_leaves_a_plain_table() {
    let mut source = Unpacked::new(LOADED);
    let query = source.text(QUERY).replace("encoding=\"UTF-8\"", "encoding=UTF-16");
    source.parts.insert(QUERY.into(), utf16(&query));
    let (wb, report) = read_xlsx(&pack(&source)).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("query table")), "{:?}", report.warnings);
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, true);
        let (path, table) = table_link(u, "Sheet1", "Loaded");
        assert_eq!(table.attr("tableType"), None);
        assert!(u.rels(&path).is_empty());
    });
}

#[test]
fn an_unchanged_utf16_query_is_written_with_a_valid_encoding_without_its_original_part() {
    let mut source = Unpacked::new(LOADED);
    let table = source.text(TABLE).replace("id=\"3\" xr3:", "id=\"1\" xr3:").replace("id=\"4\" xr3:", "id=\"2\" xr3:");
    let query = source
        .text(QUERY)
        .replace("UTF-8", "UTF-16")
        .replace("tableColumnId=\"3\"", "tableColumnId=\"1\"")
        .replace("tableColumnId=\"4\"", "tableColumnId=\"2\"");
    source.parts.insert(TABLE.into(), table.into_bytes());
    source.parts.insert(QUERY.into(), utf16(&query));
    let (mut wb, _) = read_xlsx(&pack(&source)).unwrap();
    // A sheet copy carries its editable table but not the original sheet's preserved graph.
    wb.sheet_mut(0).unwrap().preserved = None;
    save_twice(wb, |u| {
        assert_workbook_query(u, &source, true);
        let (path, table) = table_link(u, "Sheet1", "Loaded");
        assert_eq!(table.attr("tableType"), Some("queryTable"));
        let text = u.text(&target(u, &path, "queryTable"));
        assert_eq!(text, query.replace("UTF-16", "UTF-8"));
    });
}

#[test]
fn an_unreadable_sibling_does_not_drop_a_utf16_query_and_its_own_relationships() {
    let mut source = Unpacked::new(LOADED);
    let query = source.text(QUERY).replace("UTF-8", "UTF-16");
    let utf16 = utf16(&query);
    source.parts.insert(QUERY.into(), utf16.clone());
    source.parts.insert(
        "xl/tables/_rels/table1.xml.rels".into(),
        rels(&[("rId2", "vendorExtension", "missing.xml"), ("rId1", "queryTable", "../queryTables/queryTable1.xml")]).into_bytes(),
    );
    source.parts.insert("xl/queryTables/_rels/queryTable1.xml.rels".into(), rels(&[("rId1", "vendorExtension", "details.xml")]).into_bytes());
    source.parts.insert("xl/queryTables/details.xml".into(), b"<details/>".to_vec());
    let (wb, report) = read_xlsx(&pack(&source)).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("vendorExtension") && w.contains("missing.xml")), "{:?}", report.warnings);
    save_twice(wb, |u| {
        let path = assert_loaded(u, &source, "Sheet1", "Loaded", "0");
        assert_eq!(u.parts[&path], utf16);
        assert_eq!(u.parts[&target(u, &path, "vendorExtension")], b"<details/>");
    });
}

#[test]
fn a_renumbered_query_keeps_reverse_only_fields_clipped_fields_and_extension_attributes() {
    let mut source = reverse_only_query();
    let table = source
        .text(TABLE)
        .replace("id=\"3\" xr3:", "id=\"1\" xr3:")
        .replace("id=\"4\" xr3:", "id=\"2\" xr3:")
        .replace(" mc:Ignorable=\"xr xr3\"", " xmlns:p=\"urn:vendor\" mc:Ignorable=\"xr xr3 p\" p:source=\"a &amp; b\"")
        .replace("<tableColumns count=\"2\">", "<tableColumns count=\"2\"><p:tableColumn p:note=\"foreign\"/>")
        .replace(" tableType=\"queryTable\"", " tableType=\"queryTable\" connectionId=\"1\"");
    source.parts.insert(TABLE.into(), table.into_bytes());
    let original_table = craft_xml::parse(&source.parts[TABLE]).unwrap();
    let original_columns = original_table.child("tableColumns").unwrap();
    let original_b_uid = original_columns.children("tableColumn").nth(1).unwrap().attr("xr3:uid").unwrap();
    let query = source
        .text(QUERY)
        .replace("UTF-8", "UTF-16")
        .replace("count=\"2\"", "count=\"3\"")
        .replace("tableColumnId=\"3\"", "tableColumnId=\"1\"")
        .replace("tableColumnId=\"4\"", "tableColumnId=\"2\"")
        .replace("</queryTableFields>", "<queryTableField id=\"7\" name=\"Hidden\" clipped=\"1\"/></queryTableFields>");
    source.parts.insert(QUERY.into(), utf16(&query));
    let (mut wb, _) = read_xlsx(&pack(&source)).unwrap();
    wb.sheet_mut(0).unwrap().tables[0].columns[1].name = "Renamed".into();
    wb.sheet_mut(0).unwrap().tables[0].columns.swap(0, 1);
    save_twice(wb, |u| {
        let (table_path, table) = table_link(u, "Sheet1", "Loaded");
        assert_eq!(table.attr("tableType"), Some("queryTable"));
        assert_eq!(table.attr("connectionId"), Some("1"));
        assert_eq!(table.attr("xmlns:p"), Some("urn:vendor"));
        assert_eq!(table.attr("p:source"), Some("a & b"));
        let columns = table.child("tableColumns").unwrap().children("tableColumn").collect::<Vec<_>>();
        assert_eq!(columns[0].attr("name"), Some("Renamed"));
        assert_eq!(columns[0].attr("queryTableFieldId"), None);
        assert_eq!(columns[0].attr("xr3:uid"), Some(original_b_uid));
        assert_eq!(columns[1].attr("name"), Some("A"));
        assert_eq!(columns[1].attr("queryTableFieldId"), Some("1"));
        assert!(columns.iter().all(|c| c.attr("xr3:uid").is_some() && c.attr("p:note").is_none()));
        let query_path = target(u, &table_path, "queryTable");
        let text = u.text(&query_path);
        assert!(text.contains("encoding=\"UTF-8\""));
        let query = xml::parse(text.as_bytes()).unwrap();
        assert_eq!(query.attr_u32("connectionId"), Some(1));
        let fields = query.path(&["queryTableRefresh", "queryTableFields"]).unwrap();
        assert_eq!(fields.attr_u32("count"), Some(3));
        let ids =
            fields.kids("queryTableField").map(|f| (f.attr_u32("id"), f.attr_u32("tableColumnId"), f.flag("clipped", false))).collect::<Vec<_>>();
        assert_eq!(ids, [(Some(1), Some(2), false), (Some(2), Some(1), false), (Some(7), None, true)]);
        assert_workbook_query(u, &source, true);
    });
}

fn reverse_only_query() -> Unpacked {
    let mut source = Unpacked::new(LOADED);
    let table = source.text(TABLE).replace(" queryTableFieldId=\"2\"", "");
    source.parts.insert(TABLE.into(), table.into_bytes());
    source
}

#[test]
fn a_replacement_column_does_not_inherit_a_reverse_only_field_or_uid() {
    let source = reverse_only_query();
    let bytes = pack(&source);
    for name in ["B", "Replacement"] {
        let (mut wb, _) = read_xlsx(&bytes).unwrap();
        let table = &mut wb.sheet_mut(0).unwrap().tables[0];
        table.columns.insert(
            1,
            TableColumn {
                name: name.into(),
                totals: Default::default(),
                totals_label: None,
                formula: None,
                unique_name: None,
                query_field_id: None,
                query_source_id: None,
                xml: None,
            },
        );
        table.columns.remove(2);
        save_twice(wb, |u| {
            u.assert_valid();
            let (path, table) = table_link(u, "Sheet1", "Loaded");
            let columns = table.child("tableColumns").unwrap();
            let replacement = columns.children("tableColumn").nth(1).unwrap();
            assert_eq!(replacement.attr("name"), Some(name));
            assert_eq!(replacement.attr("xr3:uid"), None);
            assert_eq!(replacement.attr("queryTableFieldId"), None);
            let query = xml::parse(&u.parts[&target(u, &path, "queryTable")]).unwrap();
            let fields = query.path(&["queryTableRefresh", "queryTableFields"]).unwrap();
            assert_eq!(fields.attr_u32("count"), Some(1));
            let ids = fields.kids("queryTableField").map(|f| (f.attr_u32("id"), f.attr_u32("tableColumnId"))).collect::<Vec<_>>();
            assert_eq!(ids, [(Some(1), Some(3))]);
        });
    }
}
