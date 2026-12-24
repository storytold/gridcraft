use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s
}
fn module(s: &mut Session, code: &str) {
    s.execute("vba.saveModule", json!({"name":"Tables32","source":code})).unwrap();
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Tables32.{name}")})).unwrap();
}
fn value(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn data(s: &mut Session) {
    s.execute("home.insertSheet", json!({"name":"Data"})).unwrap();
    s.execute("range.setValues", json!({"range":"C3:D5","values":[["Item","Qty"],["A",2],["B",3]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s.execute("selection.set", json!({"range":"Z8"})).unwrap();
}
fn live_v32_table_create_alias_rename_rows_columns_totals_and_inactive_sheet() {
    let mut s = ready();
    data(&mut s);
    module(
        &mut s,
        r#"
Option Explicit
Sub Main()
 Dim lo As ListObject, alias As ListObject, col As ListColumn, newRow As ListRow, newCol As ListColumn
 Set lo=Worksheets("Data").ListObjects.Add(SourceType:=xlSrcRange,Source:=Worksheets("Data").Range("C3:D5"),XlListObjectHasHeaders:=xlYes)
 lo.Name="Sales"
 Set alias=lo
 Range("A20").Formula="=SUM(Sales[Qty])"
 Set col=lo.ListColumns("Qty")
 col.Name="Quantity"
 alias.DisplayName="Orders"
 Set newRow=lo.ListRows.Add(Position:=2,AlwaysInsert:=False)
 newRow.Range.Value=7
 lo.ShowTotals=True
 col.TotalsCalculation=xlTotalsCalculationSum
 Range("J1").Value=lo.Name
 Range("J2").Value=lo.ListRows.Count
 Range("J3").Value=col.DataBodyRange.Count
 Range("J4").Value=col.TotalsRowRange.Value
 Range("J5").Value=Range("A20").Value
 Set newCol=lo.ListColumns.Add(Position:=2)
 newCol.Name="Extra"
 newCol.DataBodyRange.Value=9
 Range("J6").Value=lo.ListColumns.Count
 Range("J7").Value=lo.ListColumns("Quantity").Index
 Range("J8").Value=lo.Range.Address(False,False)
 Range("J9").Value=Worksheets("Data").Range("D4").ListObject.Name
 Range("J10").Value=(Range("X1").ListObject Is Nothing)
 Range("J11").Value=TypeName(lo)
 Range("J12").Value=TypeName(newCol)
 Range("J13").Value=WorksheetFunction.Sum(lo.ListColumns("Quantity").DataBodyRange)
 Range("K1").Value=2
 Range("K2").Value=3
 Range("J14").Value=Range("A1").Resize(Range("K1"),Range("K2")).Count
End Sub
"#,
    );
    run(&mut s, "Main");
    for (a, n) in [("J2", 3.), ("J3", 3.), ("J4", 12.), ("J5", 12.), ("J6", 3.), ("J7", 3.), ("J13", 12.), ("J14", 6.)] {
        assert_eq!(value(&s, a), Value::Number(n), "{a}");
    }
    for (a, t) in [("J1", "Orders"), ("J8", "C3:E7"), ("J9", "Orders"), ("J11", "ListObject"), ("J12", "ListColumn")] {
        assert_eq!(value(&s, a), Value::text(t), "{a}");
    }
    assert_eq!(value(&s, "J10"), Value::Bool(true));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(s.doc().unwrap().selection.current().a1(), "Z8");
    assert_eq!(s.doc().unwrap().wb.sheet(1).unwrap().tables[0].name, "Orders");
}
fn live_v32_empty_table_last_row_delete_and_stale_objects_do_not_bind_to_new_tables() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:B1","values":[["a","b"]]})).unwrap();
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject, old As ListObject, row As ListRow, x As ListRow
 Set t=ActiveSheet.ListObjects.Add(xlSrcRange,Range("A1:B1"),,xlYes)
 t.Name="EmptyData"
 Range("J1").Value=(t.DataBodyRange Is Nothing)
 Set row=t.ListRows.Add
 row.Range.Value=8
 row.Delete
 Range("J2").Value=t.ListRows.Count
 Range("J3").Value=(t.DataBodyRange Is Nothing)
 Set x=t.ListRows.Add
 x.Range.Value=19
 On Error Resume Next
 row.Range.Value=100
 Range("J4").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 Range("J5").Value=x.Range.Cells(1,1).Value
 Set old=t
 t.Delete
 Set t=ActiveSheet.ListObjects.Add(xlSrcRange,Range("A1:B1"),,xlYes)
 t.Name="EmptyData"
 On Error Resume Next
 Range("J6").Value=old.Name
 Range("J7").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 Range("J8").Value=ActiveSheet.ListObjects.Count
End Sub
"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::Bool(true));
    assert_eq!(value(&s, "J2"), Value::Number(0.));
    assert_eq!(value(&s, "J3"), Value::Bool(true));
    for (a, n) in [("J4", 1004.), ("J5", 19.), ("J7", 1004.), ("J8", 1.)] {
        assert_eq!(value(&s, a), Value::Number(n), "{a}");
    }
}
fn live_v32_table_filter_criteria_totals_exclusion_and_other_region_guard() {
    let mut s = ready();
    data(&mut s);
    s.execute("range.setValues", json!({"sheet":1,"range":"C6:D6","values":[["C",30]]})).unwrap();
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject, other As ListObject, f As Filter
 Set t=Worksheets("Data").ListObjects.Add(xlSrcRange,Worksheets("Data").Range("C3:D6"),,xlYes)
 t.ShowTotals=True
 t.Range.AutoFilter Field:=2,Criteria1:=">=3"
 Range("J1").Value=t.AutoFilter.Filters(2).Criteria1
 Range("J2").Value=t.AutoFilter.Filters.Count
 Range("J3").Value=t.AutoFilter.FilterMode
 Range("J4").Value=t.DataBodyRange.SpecialCells(xlCellTypeVisible).Count
 Set other=Worksheets("Data").ListObjects.Add(xlSrcRange,Worksheets("Data").Range("G3:H5"),,xlYes)
 On Error Resume Next
 other.Range.AutoFilter Field:=1,Criteria1:="x"
 Range("J5").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 Range("J6").Value=t.AutoFilter.Filters(2).Criteria1
 t.AutoFilter.ShowAllData
 Range("J7").Value=t.AutoFilter.FilterMode
 t.ShowAutoFilter=False
 Range("J8").Value=t.ShowAutoFilter
End Sub
"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::text(">=3"));
    assert_eq!(value(&s, "J2"), Value::Number(2.));
    assert_eq!(value(&s, "J3"), Value::Bool(true));
    assert_eq!(value(&s, "J4"), Value::Number(4.));
    assert_eq!(value(&s, "J5"), Value::Number(1004.));
    assert_eq!(value(&s, "J6"), Value::text(">=3"));
    assert_eq!(value(&s, "J7"), Value::Bool(false));
    assert_eq!(value(&s, "J8"), Value::Bool(false));
    let sh = s.doc().unwrap().wb.sheet(1).unwrap();
    assert!(!sh.is_row_hidden(6));
    assert!(!sh.is_row_hidden(3));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
}
fn live_v32_table_runtime_checkpoint_and_renamed_header_follow_identity() {
    let mut s = ready();
    data(&mut s);
    module(
        &mut s,
        r#"
Public saved As ListObject, savedColumn As ListColumn, allRows As ListRows, allTables As ListObjects
Sub Main()
 Set saved=Worksheets("Data").ListObjects.Add(xlSrcRange,Worksheets("Data").Range("C3:D5"),,xlYes)
 Set savedColumn=saved.ListColumns(2)
 Set allRows=saved.ListRows
 Set allTables=Worksheets("Data").ListObjects
 saved.Name="Kept"
End Sub
Sub ReadBack()
 savedColumn.Name="Units"
 Range("J1").Value=saved.Name
 Range("J2").Value=savedColumn.Name
 Range("J3").Value=allRows.Count
 Range("J4").Value=allTables.Count
 Range("J5").Value=WorksheetFunction.Sum(savedColumn.DataBodyRange)
End Sub
"#,
    );
    run(&mut s, "Main");
    run(&mut s, "ReadBack");
    assert_eq!(value(&s, "J1"), Value::text("Kept"));
    assert_eq!(value(&s, "J2"), Value::text("Units"));
    assert_eq!(value(&s, "J3"), Value::Number(2.));
    assert_eq!(value(&s, "J4"), Value::Number(1.));
    assert_eq!(value(&s, "J5"), Value::Number(5.));
}
fn live_v32_failed_table_mutation_is_atomic_even_when_caught_and_macro_undo_is_grouped() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:B3","values":[["a","b"],[1,2],[3,4]]})).unwrap();
    s.execute("insert.table", json!({"range":"A1:B3","header":true,"name":"First"})).unwrap();
    s.execute("range.setValues", json!({"range":"A6:C7","values":[["x","y","z"],[8,9,10]]})).unwrap();
    s.execute("insert.table", json!({"range":"A6:C7","header":true,"name":"Second"})).unwrap();
    let uid = s.doc().unwrap().wb.active().unwrap().tables[0].uid.get();
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject, row As ListRow
 Set t=ActiveSheet.ListObjects("First")
 On Error Resume Next
 Set row=t.ListRows.Add
 Range("J1").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 Range("J2").Value=t.ListRows.Count
 Range("J3").Value=ActiveSheet.ListObjects.Count
End Sub
Sub Fail()
 Range("J9").Value=99
 ActiveSheet.ListObjects("First").ListRows.Add
End Sub
"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::Number(1004.));
    assert_eq!(value(&s, "J2"), Value::Number(2.));
    assert_eq!(value(&s, "J3"), Value::Number(2.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().tables[0].uid.get(), uid);
    assert!(s.execute("vba.run", json!({"name":"Tables32.Fail"})).is_err());
    assert_eq!(value(&s, "J9"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "J1"), Value::Empty);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().tables.len(), 2);
}
fn live_v32_resize_unlist_protection_and_xlsm_roundtrip() {
    let mut s = ready();
    data(&mut s);
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject
 Set t=Worksheets("Data").ListObjects.Add(xlSrcRange,Worksheets("Data").Range("C3:D5"),,xlYes)
 t.Name="SavedTable"
 t.ShowTableStyleRowStripes=False
 t.Resize Worksheets("Data").Range("C3:E6")
 t.ListColumns(3).Name="Extra"
 Range("J1").Value=t.Range.Address(False,False)
 t.Resize Worksheets("Data").Range("C3:D4")
 Range("J2").Value=Worksheets("Data").Range("D5").Value
End Sub
Sub UnlistIt()
 Worksheets("Data").ListObjects("SavedTable").Unlist
 Range("J3").Value=Worksheets("Data").ListObjects.Count
 Range("J4").Value=Worksheets("Data").Range("D4").Value
End Sub
Sub Protected()
 Worksheets("Data").Protect
 On Error Resume Next
 Worksheets("Data").ListObjects("SavedTable").ListRows.Add
 Range("J5").Value=Err.Number
End Sub
"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::text("C3:E6"));
    assert_eq!(value(&s, "J2"), Value::Number(3.));
    let dir = std::env::temp_dir().join(format!("vba-table-v32-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tables.xlsm");
    s.execute("file.saveAs", json!({"path":path.to_str().unwrap()})).unwrap();
    let mut reopened = session();
    reopened.execute("file.open", json!({"path":path.to_str().unwrap()})).unwrap();
    let t = &reopened.doc().unwrap().wb.sheet(1).unwrap().tables[0];
    assert_eq!(t.name, "SavedTable");
    assert_eq!(t.range.a1(), "C3:D4");
    assert!(!t.banded_rows);
    assert_eq!(t.columns.len(), 2);
    run(&mut s, "Protected");
    assert_eq!(value(&s, "J5"), Value::Number(1004.));
    s.execute("review.unprotectSheet", json!({"sheet":1})).unwrap();
    run(&mut s, "UnlistIt");
    assert_eq!(value(&s, "J3"), Value::Number(0.));
    assert_eq!(value(&s, "J4"), Value::Number(2.));
    std::fs::remove_dir_all(dir).unwrap();
}
fn live_v32_no_headers_append_without_shift_column_leases_and_unlist_filter_cleanup() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:B2","values":[[1,2],[3,4]]})).unwrap();
    s.execute("cell.set", json!({"cell":"A5","input":"sentinel"})).unwrap();
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject, c As ListColumn, x As ListRow, z As ListColumn, v As Variant, n As Long
 Set t=ActiveSheet.ListObjects.Add(xlSrcRange,Range("A1:B2"),,xlNo)
 Range("J1").Value=t.ListRows.Count
 Range("J2").Value=Range("A6").Value
 Set c=t.ListColumns(2)
 Set x=t.ListRows.Add(AlwaysInsert:=False)
 Range("J3").Value=Range("A6").Value
 Set z=t.ListColumns.Add(1)
 z.Delete
 On Error Resume Next
 c.Name="wrong"
 Range("J4").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 For Each v In t.ListColumns
   n=n+1
 Next
 Range("J5").Value=n
 t.Range.AutoFilter Field:=1,Criteria1:=">=3"
 t.Unlist
 Range("J6").Value=ActiveSheet.AutoFilterMode
 Range("J7").Value=ActiveSheet.FilterMode
 Range("J8").Value=Range("A2").Value
End Sub
"#,
    );
    run(&mut s, "Main");
    for (a, n) in [("J1", 2.), ("J4", 1004.), ("J5", 2.), ("J8", 1.)] {
        assert_eq!(value(&s, a), Value::Number(n), "{a}");
    }
    for a in ["J2", "J3"] {
        assert_eq!(value(&s, a), Value::text("sentinel"), "{a}");
    }
    assert_eq!(value(&s, "J6"), Value::Bool(false));
    assert_eq!(value(&s, "J7"), Value::Bool(false));
    assert!(!s.doc().unwrap().wb.active().unwrap().is_row_hidden(1));
}
fn live_v32_table_changes_fire_events_but_metadata_does_not() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:B2","values":[["a","b"],[1,2]]})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"Data","kind":"document","sheet":0,"source":r#"
Public hits As Long
Private Sub Worksheet_Change(ByVal Target As Range)
 hits=hits+1
End Sub
"#}),
    )
    .unwrap();
    module(
        &mut s,
        r#"
Sub Main()
 Dim t As ListObject, r As ListRow
 Set t=ActiveSheet.ListObjects.Add(xlSrcRange,Range("A1:B2"),,xlYes)
 t.Name="EventTable"
 t.ShowTableStyleRowStripes=False
 If Data.hits<>0 Then Err.Raise 5
 Set r=t.ListRows.Add
 If Data.hits<>1 Then Err.Raise 5
 t.ListColumns(2).Name="Units"
 If Data.hits<>2 Then Err.Raise 5
 Application.EnableEvents=False
 Range("J1").Value=Data.hits
 Application.EnableEvents=True
End Sub
"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::Number(2.));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v32_table_create_alias_rename_rows_columns_totals_and_inactive_sheet => [],
        live_v32_empty_table_last_row_delete_and_stale_objects_do_not_bind_to_new_tables => [],
        live_v32_table_filter_criteria_totals_exclusion_and_other_region_guard => [],
        live_v32_table_runtime_checkpoint_and_renamed_header_follow_identity => [],
        live_v32_failed_table_mutation_is_atomic_even_when_caught_and_macro_undo_is_grouped => [],
        live_v32_resize_unlist_protection_and_xlsm_roundtrip => [],
        live_v32_no_headers_append_without_shift_column_leases_and_unlist_filter_cleanup => [],
        live_v32_table_changes_fire_events_but_metadata_does_not => [],
    );
}
