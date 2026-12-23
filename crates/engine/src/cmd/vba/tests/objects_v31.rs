use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s
}
fn run(s: &mut Session, source: &str) {
    s.execute("vba.saveModule", json!({"name":"Objects31","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Objects31.Main"})).unwrap();
}
fn cell(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn live_v31_algebra_multi_area_formats_addresses_and_undo() {
    let mut s = ready();
    run(
        &mut s,
        r#"
Option Explicit
Sub Main()
 Dim u As Range, hit As Range, item As Range, n As Long
 Set u=Application.Union(Arg1:=Range("A1:A3"),Arg2:=Range("A2:A4"),Arg3:=Range("C1:C2"))
 u.Value=7
 u.Font.Bold=True
 u.Interior.Color=RGB(1,2,3)
 Set hit=Intersect(u,Range("A2:D3"))
 Range("J1").Value=u.Count
 Range("J2").Value=hit.Count
 Range("J3").Value=WorksheetFunction.Sum(u)
 Range("J4").Value=u.Offset(ColumnOffset:=1).Address(False,False)
 Range("J5").Value=Range("C3:D4").Address(False,False,xlR1C1,RelativeTo:=Range("B2"))
 For Each item In u
  n=n+1
 Next item
 Range("J6").Value=n
 Range("J7").Value=(Intersect(u,Range("H1")) Is Nothing)
 Range("J8").Value=Range("A1,C1").Font.Bold
 Range("J9").Value=Range("A1,C1").Interior.Color
End Sub
"#,
    );
    for (a, n) in [("J1", 6.), ("J2", 3.), ("J3", 42.), ("J6", 6.)] {
        assert_eq!(cell(&s, a), Value::Number(n));
    }
    assert_eq!(cell(&s, "J4"), Value::text("B1:B4,D1:D2"));
    assert_eq!(cell(&s, "J5"), Value::text("R[1]C[1]:R[2]C[2]"));
    assert_eq!(cell(&s, "J7"), Value::Bool(true));
    assert_eq!(cell(&s, "J8"), Value::Bool(true));
    assert_eq!(cell(&s, "J9"), Value::Number(197121.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
    assert_eq!(cell(&s, "J1"), Value::Empty);
}
fn live_v31_names_scope_resolution_visibility_and_delete() {
    let mut s = ready();
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    run(
        &mut s,
        r#"
Option Explicit
Sub Main()
 Dim n As Name, localName As Name, k As Name, count As Long
 Set n=ThisWorkbook.Names.Add(Name:="Amount",RefersTo:="=Sheet1!$A$1:$A$2",Visible:=False)
 n.Comment="original"
 n.RefersToRange.Value=5
 Range("J1").Value=n.Visible
 Range("J2").Value=n.Comment
 Range("J3").Value=Range("Amount").Count
 Range("J4").Value=Range("Amount").Address(False,False)
 Set localName=Worksheets("Other").Names.Add(Name:="Amount",RefersTo:="=Other!$B$2")
 Worksheets("Other").Range("Amount").Value=19
 Range("J5").Value=Worksheets("Other").Range("B2").Value
 Range("J6").Value="[" & ThisWorkbook.Names("Other!Amount").RefersTo
 For Each k In ThisWorkbook.Names
  count=count+1
 Next k
 Range("J7").Value=count
 Range("J8").Value=Worksheets("Other").Names.Count
 n.Visible=True
 n.RefersTo="=Sheet1!$C$3"
 Range("Amount").Value=23
 Range("J9").Value=Range("C3").Value
 localName.Delete
 Range("J10").Value=Worksheets("Other").Names.Count
End Sub
"#,
    );
    assert_eq!(cell(&s, "J1"), Value::Bool(false));
    assert_eq!(cell(&s, "J2"), Value::text("original"));
    for (a, n) in [("J3", 2.), ("J5", 19.), ("J7", 2.), ("J8", 1.), ("J9", 23.), ("J10", 0.)] {
        assert_eq!(cell(&s, a), Value::Number(n));
    }
    assert_eq!(cell(&s, "J4"), Value::text("A1:A2"));
    assert_eq!(cell(&s, "J6"), Value::text("[=Other!$B$2"));
    let n = s.doc().unwrap().wb.names.iter().find(|n| n.name == "Amount").unwrap();
    assert!(!n.hidden);
    assert_eq!(n.comment, "original");
}
fn live_v31_filter_collections_target_other_sheet_and_clear_without_activation() {
    let mut s = ready();
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute("range.setValues", json!({"range":"C3:D6","values":[["item","qty"],["a",10],["b",20],["c",30]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s.execute("selection.set", json!({"range":"M8"})).unwrap();
    run(
        &mut s,
        r#"
Sub Main()
 Dim sh As Worksheet, f As Filter, n As Long
 Set sh=Worksheets("Other")
 sh.Range("C3:D6").AutoFilter Field:=2,Criteria1:=">=20",Operator:=xlAnd,Criteria2:="<=30"
 Range("J1").Value=sh.AutoFilter.Range.Address(False,False)
 Range("J2").Value=sh.AutoFilter.Filters.Count
 Range("J3").Value=sh.AutoFilter.Filters(2).Criteria1
 Range("J4").Value=sh.AutoFilter.Filters(2).Criteria2
 Range("J5").Value=sh.AutoFilter.Filters(2).Operator
 For Each f In sh.AutoFilter.Filters
  If f.On Then n=n+1
 Next
 Range("J6").Value=n
 sh.ShowAllData
 Range("J7").Value=sh.FilterMode
 sh.Range("C3:D6").AutoFilter Field:=1,Criteria1:=Array("a","c"),Operator:=xlFilterValues
 Range("J8").Value=Join(sh.AutoFilter.Filters(1).Criteria1,",")
 sh.AutoFilter.ApplyFilter
 sh.AutoFilterMode=False
 Range("J9").Value=sh.AutoFilterMode
 Range("J10").Value=(sh.AutoFilter Is Nothing)
End Sub
"#,
    );
    for (a, n) in [("J2", 2.), ("J5", 1.), ("J6", 1.)] {
        assert_eq!(cell(&s, a), Value::Number(n));
    }
    for (a, t) in [("J1", "C3:D6"), ("J3", ">=20"), ("J4", "<=30"), ("J8", "a,c")] {
        assert_eq!(cell(&s, a), Value::text(t));
    }
    assert_eq!(cell(&s, "J7"), Value::Bool(false));
    assert_eq!(cell(&s, "J9"), Value::Bool(false));
    assert_eq!(cell(&s, "J10"), Value::Bool(true));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(s.doc().unwrap().selection.current().a1(), "M8");
    let sh = s.doc().unwrap().wb.sheet(1).unwrap();
    assert!(!sh.is_row_hidden(3));
    assert!(!sh.is_row_hidden(4));
    assert!(!sh.is_row_hidden(5));
}
fn live_v31_new_objects_survive_runtime_checkpoint_between_macros() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:B3","values":[["n","v"],["a",1],["b",2]]})).unwrap();
    s.execute("vba.saveModule",json!({"name":"Objects31","source":r#"
Public storedName As Name, storedNames As Names, storedFilter As Filter, storedFilters As Filters, storedAuto As AutoFilter, storedFont As Font, storedInterior As Interior
Sub Main()
 Set storedNames=ThisWorkbook.Names
 Set storedName=storedNames.Add("Stored","=Sheet1!$F$1")
 Range("A1:B3").AutoFilter Field:=2,Criteria1:=">1"
 Set storedAuto=ActiveSheet.AutoFilter
 Set storedFilters=storedAuto.Filters
 Set storedFilter=storedFilters(2)
 Set storedFont=Range("F1,H1").Font
 Set storedInterior=Range("F1,H1").Interior
End Sub
Sub ReadBack()
 storedName.RefersToRange.Value=41
 storedFont.Bold=True
 storedInterior.Color=255
 Range("J1").Value=storedNames.Count
 Range("J2").Value=storedFilter.Criteria1
 Range("J3").Value=storedFilters.Count
 Range("J4").Value=storedAuto.FilterMode
 Range("J5").Value=Range("F1,H1").Font.Bold
End Sub
"#})).unwrap();
    s.execute("vba.run", json!({"name":"Objects31.Main"})).unwrap();
    s.execute("vba.run", json!({"name":"Objects31.ReadBack"})).unwrap();
    assert_eq!(cell(&s, "F1"), Value::Number(41.));
    assert_eq!(cell(&s, "J1"), Value::Number(1.));
    assert_eq!(cell(&s, "J2"), Value::text(">1"));
    assert_eq!(cell(&s, "J3"), Value::Number(2.));
    assert_eq!(cell(&s, "J4"), Value::Bool(true));
    assert_eq!(cell(&s, "J5"), Value::Bool(true));
}
fn live_v31_failed_object_operations_rollback_names_values_and_filter_state() {
    let mut s = ready();
    s.execute(
        "vba.saveModule",
        json!({"name":"Objects31","source":r#"
Sub Main()
 ThisWorkbook.Names.Add "Transient","=Sheet1!$A$1"
 Range("A1").Value=99
 Range("A1:B3").AutoFilter Field:=1,Criteria1:=">0"
 Range("A1,C1").Delete
End Sub
"#}),
    )
    .unwrap();
    assert!(s.execute("vba.run", json!({"name":"Objects31.Main"})).is_err());
    assert_eq!(cell(&s, "A1"), Value::Empty);
    assert!(s.doc().unwrap().wb.names.iter().all(|n| n.name != "Transient"));
    assert!(s.doc().unwrap().wb.active().unwrap().autofilter.is_none());
}
fn live_v31_names_persist_in_xlsm_and_reserved_or_recursive_names_fail_safely() {
    let mut s = ready();
    run(
        &mut s,
        r#"
Sub Main()
 ThisWorkbook.Names.Add "Keep","=Sheet1!$F$1",False
 ThisWorkbook.Names("Keep").Comment="saved"
 Range("Keep").Value=73
 ThisWorkbook.Names.Add "CycleA","=CycleB"
 ThisWorkbook.Names.Add "CycleB","=CycleA"
 On Error Resume Next
 Dim badRange As Range
 Set badRange=Range("CycleA")
 Range("J1").Value=Err.Number
 Err.Clear
 ThisWorkbook.Names.Add "_gc_vbaruntime_0","=1",False
 Range("J2").Value=Err.Number
 Err.Clear
 ActiveSheet.ShowAllData
 Range("J3").Value=Err.Number
End Sub
"#,
    );
    for a in ["J1", "J2", "J3"] {
        assert_eq!(cell(&s, a), Value::Number(1004.));
    }
    let dir = std::env::temp_dir().join(format!("vba-v31-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("objects.xlsm");
    s.execute("file.saveAs", json!({"path":file.to_str().unwrap()})).unwrap();
    let mut reopened = session();
    reopened.execute("file.open", json!({"path":file.to_str().unwrap()})).unwrap();
    let n = reopened.doc().unwrap().wb.names.iter().find(|n| n.name == "Keep").unwrap();
    assert!(n.hidden);
    assert_eq!(n.comment, "saved");
    assert_eq!(n.formula, "Sheet1!$F$1");
    assert_eq!(cell(&reopened, "F1"), Value::Number(73.));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v31_algebra_multi_area_formats_addresses_and_undo => [],
        live_v31_names_scope_resolution_visibility_and_delete => [],
        live_v31_filter_collections_target_other_sheet_and_clear_without_activation => [],
        live_v31_new_objects_survive_runtime_checkpoint_between_macros => [],
        live_v31_failed_object_operations_rollback_names_values_and_filter_state => [],
        live_v31_names_persist_in_xlsm_and_reserved_or_recursive_names_fail_safely => [],
    );
}
