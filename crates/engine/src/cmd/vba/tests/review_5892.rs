//! Original synthetic regressions for the integration review; no external workbook corpus.
use super::*;

#[test]
fn review_5892_close_readiness_keeps_every_window_and_the_active_view() {
    let mut s = session();
    s.execute("view.newWindow", json!({})).unwrap();
    let windows = s.windows().len();
    let active = s.active_window();
    let document = s.doc().unwrap().uid;
    for command in ["file.close", "window.close"] {
        let result = s.execute(command, json!({"checkOnly":true})).unwrap();
        assert_eq!(result["ready"], true, "{command}: {result}");
        assert_eq!(result["closed"], false);
        assert_eq!(s.windows().len(), windows);
        assert_eq!(s.active_window(), active);
        assert_eq!(s.doc().unwrap().uid, document);
    }
}

#[test]
fn review_5892_automatic_table_growth_invalidates_positional_leases() {
    for (row, target, input) in [(true, "A3", "new row"), (false, "C1", "NewColumn")] {
        let mut s = session();
        s.execute("range.setValues", json!({"range":"A1","values":[["a","b"],[1,2]]})).unwrap();
        s.execute("insert.table", json!({"range":"A1:B2","header":true})).unwrap();
        let uid = s.doc().unwrap().wb.active().unwrap().tables[0].uid.get().to_string();
        let before = tables::call(&mut s, 0, &json!([{"op":"get","uid":uid}])).unwrap();
        let key = if row { "shape" } else { "columnShape" };
        let mut request = json!([{"op":"memberRange","uid":uid,"row":row,"index":0,"property":"range","lease":before[key],"columnLease":!row}]);
        assert!(tables::call(&mut s, 0, &request).is_ok());
        s.execute("cell.set", json!({"cell":target,"input":input})).unwrap();
        assert!(tables::call(&mut s, 0, &request).unwrap_err().to_string().contains("structure changed"));
        let after = tables::call(&mut s, 0, &json!([{"op":"get","uid":uid}])).unwrap();
        request[0]["lease"] = after[key].clone();
        assert!(tables::call(&mut s, 0, &request).is_ok());
    }
}

#[test]
fn review_5892_format_painter_resolves_equal_style_ids_through_the_source_palette() {
    use gridcraft_model::style::{Color, Style};
    for (source, destination, cell) in [("A1", "D3", "D3"), ("1:1", "3:3", "D3"), ("A:A", "D:D", "D3")] {
        let mut s = session();
        for (index, color) in [0x123456, 0xabcdef].into_iter().enumerate() {
            if index != 0 {
                s.new_workbook();
            }
            let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
            wb.theme.indexed = vec![color; 64];
            let mut style = Style::default();
            style.font.color = Color::Indexed(12);
            let id = wb.styles.intern(style);
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_style(CellRef::new(0, 0), id);
            sh.rows.entry(0).or_default().style = Some(id);
            sh.cols.entry(0).or_default().style = Some(id);
        }
        s.set_active(0);
        let expected = {
            let wb = &s.doc().unwrap().wb;
            let sh = wb.active().unwrap();
            wb.styles.get(sh.style_id(CellRef::new(0, 0))).font.color.resolve(&wb.theme)
        };
        s.execute("selection.set", json!({"range":source})).unwrap();
        s.execute("edit.formatPainter", json!({})).unwrap();
        s.set_active(1);
        s.execute("edit.formatPainter", json!({"apply":destination})).unwrap();
        let wb = &s.doc().unwrap().wb;
        let sh = wb.active().unwrap();
        assert_eq!(wb.styles.get(sh.style_id(CellRef::parse(cell).unwrap())).font.color.resolve(&wb.theme), expected, "{source} -> {destination}");
    }
}

fn filtered_table() -> (Session, String) {
    let mut s = session();
    s.execute("range.setValues", json!({"range":"A1","values":[["Group","Value"],["keep",1],["drop",2],["keep",3],["drop",4]]})).unwrap();
    s.execute("insert.table", json!({"range":"A1:B5","header":true,"name":"ReviewTable"})).unwrap();
    s.execute("data.filter", json!({"range":"A1:B5"})).unwrap();
    s.execute("data.filterBy", json!({"column":"A","values":["keep"]})).unwrap();
    let uid = s.doc().unwrap().wb.active().unwrap().tables[0].uid.get().to_string();
    (s, uid)
}

#[test]
fn review_5892_table_append_preserves_owned_filter_with_or_without_a_cell_shift() {
    for always in [false, true] {
        let (mut s, uid) = filtered_table();
        let before = s.doc().unwrap().wb.clone();
        let args = json!([{"op":"rowAdd","uid":uid,"index":4,"alwaysInsert":always}]);
        s.grouped("Append filtered row", |s| tables::call(s, 0, &args)).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        let table = &sh.tables[0];
        let af = sh.autofilter.as_ref().unwrap();
        assert_eq!(table.range.a1(), "A1:B6");
        assert_eq!(af.range, table.range);
        assert_eq!(af.criteria, table.filter);
        assert!(!af.criteria.is_empty());
        assert!(sh.is_row_hidden(5), "the appended blank row does not match the retained criterion");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.doc().unwrap().wb, before);
    }
}

#[test]
fn review_5892_table_shrink_releases_only_obsolete_filter_hiding() {
    let (mut s, uid) = filtered_table();
    s.execute("range.setValues", json!({"range":"D1","values":[["Other","Value"],["keep",1],["keep",2],["keep",3],["drop",4]]})).unwrap();
    s.execute("insert.table", json!({"range":"D1:E5","header":true,"name":"OtherTable"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.tables[1].filter = sh.autofilter.as_ref().unwrap().criteria.clone();
    }
    s.execute("home.hideRows", json!({"rows":"4"})).unwrap();
    let args = json!([{"op":"resize","uid":uid,"range":path("A1:B2")}]);
    s.grouped("Shrink filtered table", |s| tables::call(s, 0, &args)).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(!sh.is_row_hidden(2), "a row excluded only by the old range becomes visible");
    assert!(sh.is_row_hidden(3), "independent manual hiding remains");
    assert!(sh.is_row_hidden(4), "another table still excludes this row");
    let args = json!([{"op":"showalldata","uid":uid}]);
    s.grouped("Clear resized filter", |s| tables::call(s, 0, &args)).unwrap();
    assert!(!s.doc().unwrap().wb.active().unwrap().is_row_hidden(2));
    assert!(s.doc().unwrap().wb.active().unwrap().is_row_hidden(3));
    assert!(s.doc().unwrap().wb.active().unwrap().is_row_hidden(4));
}

#[test]
fn review_5892_column_delete_releases_only_rows_excluded_by_the_removed_table_filter_after_reopen() {
    let (mut s, _) = filtered_table();
    s.execute("range.setValues", json!({"range":"D1","values":[["Other","Value"],["keep",1],["keep",2],["keep",3],["drop",4]]})).unwrap();
    s.execute("insert.table", json!({"range":"D1:E5","header":true,"name":"OtherTable"})).unwrap();
    s.execute("home.hideRows", json!({"rows":"4"})).unwrap();
    // Store both filters in their table parts, independently of the worksheet AutoFilter.
    let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
    let criteria = sh.autofilter.take().unwrap().criteria;
    for table in &mut sh.tables {
        table.filter.clone_from(&criteria);
    }
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let mut reopened = session();
    reopened.doc_mut().unwrap().wb = Arc::new(gridcraft_xlsx::read_xlsx(&bytes).unwrap().0);
    let before = reopened.doc().unwrap().wb.clone();
    let sh = before.active().unwrap();
    assert!(sh.autofilter.is_none());
    assert_eq!(sh.tables.len(), 2);
    assert!(sh.tables.iter().all(|table| !table.filter.is_empty()));
    assert!((2..=4).all(|row| sh.is_row_hidden(row)));
    let uid = sh.tables[0].uid.get().to_string();
    let args = json!([{"op":"columnDelete","uid":uid,"index":0}]);
    reopened.grouped("Delete filtered column", |s| tables::call(s, 0, &args)).unwrap();
    let sh = reopened.doc().unwrap().wb.active().unwrap();
    assert!(sh.tables[0].filter.is_empty());
    assert!(!sh.is_row_hidden(2), "only the deleted column excluded this row");
    assert!(sh.is_row_hidden(3), "manual hiding must survive");
    assert!(sh.is_row_hidden(4), "the adjacent table still excludes this row");
    reopened.execute("edit.undo", json!({})).unwrap();
    assert_eq!(reopened.doc().unwrap().wb, before);
}

#[test]
fn review_5892_table_edits_respect_another_tables_filter_inside_the_shared_rows() {
    for mut operation in [
        json!({"op":"resize","range":path("A1:B4")}),
        json!({"op":"columnAdd","index":1}),
        json!({"op":"set","property":"showtablestylefirstcolumn","value":true}),
        json!({"op":"applyfilter"}),
        json!({"op":"showalldata"}),
    ] {
        let (mut s, uid) = filtered_table();
        s.execute("range.setValues", json!({"range":"D1","values":[["Other","Value"],["drop",1],["keep",2],["keep",3],["keep",4]]})).unwrap();
        s.execute("insert.table", json!({"range":"D1:E5","header":true,"name":"OtherTable"})).unwrap();
        // Model an imported sheet with a second table filter independent of the active AutoFilter.
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let sh = wb.sheet_mut(0).unwrap();
        sh.tables[1].filter = sh.autofilter.as_ref().unwrap().criteria.clone();
        sh.rows.entry(1).or_default().hidden = true;
        let before = s.doc().unwrap().wb.clone();
        operation["uid"] = json!(uid);
        s.grouped("Edit filtered table", |s| tables::call(s, 0, &json!([operation]))).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert!(sh.is_row_hidden(1), "row excluded only by the second table became visible after {operation}");
        assert_eq!(sh.is_row_hidden(2), operation["op"] != "showalldata", "first table filter after {operation}");
        assert!(!sh.is_row_hidden(3), "both tables accept this row after {operation}");
        if operation["op"] != "applyfilter" {
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.doc().unwrap().wb, before);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn live_review_5892_disabled_events_do_not_plan_oversized_change_targets() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("matching runtime").into());
    s.execute(
        "vba.saveModule",
        json!({"name":"ReviewBook","kind":"document","source":r#"
Public calls As Long
Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
 calls=calls+1
End Sub
"#}),
    )
    .unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"ReviewControl","source":r#"
Sub Disable()
 Application.EnableEvents=False
End Sub
Sub Report()
 Range("D1").Value=ReviewBook.calls
End Sub
"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"ReviewControl.Disable"})).unwrap();
    let rows: Vec<_> = (0..65_537).map(|i| if i % 2 == 0 { json!([1]) } else { json!([1, 2]) }).collect();
    s.execute("range.setValues", json!({"range":"A1","values":rows})).unwrap();
    assert!(!s.vba.busy());
    s.execute("vba.run", json!({"name":"ReviewControl.Report"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("A65537").unwrap()), Value::Number(1.));
    assert_eq!(sh.value(CellRef::parse("B65536").unwrap()), Value::Number(2.));
    assert_eq!(sh.value(CellRef::parse("D1").unwrap()), Value::Number(0.));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_review_5892_disabled_events_do_not_plan_oversized_change_targets => [],
    );
}
