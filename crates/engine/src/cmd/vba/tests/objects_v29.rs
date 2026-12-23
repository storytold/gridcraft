use super::*;
fn live_v29_paste_special_tiles_transposes_and_preserves_selection() {
    let mut s = ready();
    s.execute("selection.set", json!({"range":"N8"})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"Paste","source":r#"
Sub Main()
 Range("A1").Value=2
 Range("A2").Value=3
 Range("A1:A2").Copy
 Range("C1:D2").PasteSpecial Paste:=xlPasteValues
 Range("C1:D2").PasteSpecial Paste:=xlPasteValues,Operation:=xlPasteSpecialOperationAdd
 Range("F1").PasteSpecial Paste:=xlPasteValues,Transpose:=True
 Range("A1:A2").Rows.AutoFit
 Range("A1:A2").Columns.AutoFit
End Sub
Sub Invalid()
 Range("C1:D2").AutoFilter Field:=1,SubField:="unsupported"
End Sub
"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"Paste.Main"})).unwrap();
    for (a, n) in [("C1", 4.), ("D1", 4.), ("C2", 6.), ("D2", 6.), ("F1", 2.), ("G1", 3.)] {
        assert_eq!(cell(&s, a), Value::Number(n));
    }
    assert_eq!(s.doc().unwrap().selection.current().a1(), "N8");
    assert!(s.execute("vba.run", json!({"name":"Paste.Invalid"})).is_err());
    assert_eq!(cell(&s, "D2"), Value::Number(6.));
}
fn live_v29_other_sheet_offset_ranges_do_not_change_selection() {
    let mut s = ready();
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute("range.setValues", json!({"range":"C3:D6","values":[["name","qty"],["a",30],["b",10],["c",20]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s.execute("selection.set", json!({"range":"F8"})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"OtherOps","source":r#"
Sub Main()
 With Worksheets("Other").Range("C3:D6")
  .Sort Key1:=Worksheets("Other").Range("D4"),Header:=xlYes
  .AutoFilter Field:=2,Criteria1:=">=20"
  Range("J1").Value=.SpecialCells(xlCellTypeVisible).Count
 End With
 Range("J2").Value=Worksheets("Other").Range("D4").Value
End Sub
"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"OtherOps.Main"})).unwrap();
    assert_eq!(cell(&s, "J1"), Value::Number(6.));
    assert_eq!(cell(&s, "J2"), Value::Number(10.));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(s.doc().unwrap().selection.current().a1(), "F8");
}
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s
}
fn cell(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn live_v29_sheet_copy_move_visibility_protection_and_workbook_transactions() {
    let mut s = ready();
    let dir = std::env::temp_dir().join(format!("vba-v29-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("saved.xlsm");
    std::fs::write(&path, b"sentinel").unwrap();
    s.execute("vba.files", json!({"path":path.to_str().unwrap(),"writable":true})).unwrap();
    let source = format!(
        r#"
Option Explicit
Sub Sheets()
 Dim original As Worksheet
 Set original=Worksheets(1)
 Range("A1").Value=42
 original.Copy After:=original
 ActiveSheet.Name="Copied"
 Worksheets("Copied").Move Before:=original
 original.Visible=xlSheetVeryHidden
 Worksheets("Copied").Range("C1").Value=original.Visible
 original.Visible=xlSheetVisible
 original.Protect Password:="secret",AllowFiltering:=True
 Worksheets("Copied").Range("C2").Value=original.ProtectContents
 original.Unprotect Password:="secret"
 ThisWorkbook.SaveAs Filename:="{}",FileFormat:=xlOpenXMLWorkbookMacroEnabled
 Range("C3").Value=ThisWorkbook.Saved
End Sub
Sub SaveFail()
 Range("A1").Value=99
 ThisWorkbook.Save
 Err.Raise 5
End Sub
Sub Mark()
 ThisWorkbook.Saved=True
 Range("C4").Value=ThisWorkbook.Saved
 ThisWorkbook.Saved=False
 Range("C5").Value=ThisWorkbook.Saved
End Sub
Sub CloseDiscard()
 ThisWorkbook.Close SaveChanges:=False
End Sub
"#,
        path.to_str().unwrap().replace('"', "\"\"")
    );
    s.execute("vba.saveModule", json!({"name":"D","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"D.Sheets"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].name, "Copied");
    assert_eq!(s.doc().unwrap().wb.sheets[1].name, "Sheet1");
    assert_eq!(cell(&s, "C1"), Value::Number(2.));
    assert_eq!(cell(&s, "C2"), Value::Bool(true));
    assert_eq!(cell(&s, "C3"), Value::Bool(true));
    assert!(s.doc().unwrap().is_dirty()); // C3 was written after the Save snapshot.
    let bytes = std::fs::read(&path).unwrap();
    assert_ne!(bytes, b"sentinel");
    let reopened = crate::io::open_bytes(path.to_str().unwrap(), &bytes).unwrap().0;
    assert_eq!(reopened.sheets[0].value(CellRef::new(0, 0)), Value::Number(42.));
    assert!(s.execute("vba.run", json!({"name":"D.SaveFail"})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(cell(&s, "A1"), Value::Number(42.));
    s.execute("vba.run", json!({"name":"D.Mark"})).unwrap();
    assert_eq!(cell(&s, "C4"), Value::Bool(true));
    assert_eq!(cell(&s, "C5"), Value::Bool(false));
    s.execute("vba.run", json!({"name":"D.CloseDiscard"})).unwrap();
    assert!(s.documents().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}
fn live_v29_find_sort_filter_specialcells_functions_dimensions_and_undo() {
    let mut s = ready();
    s.execute(
        "vba.saveModule",
        json!({"name":"M","source":r#"
Option Explicit
Private hits As Range
Sub Main()
 Dim found As Range, c As Range, total As Long
 Range("A1").Value="name"
 Range("B1").Value="qty"
 Range("A2").Value="Beta"
 Range("B2").Value=30
 Range("A3").Value="Alpha"
 Range("B3").Value=10
 Range("A4").Value="Beta"
 Range("B4").Value=20
 Set found=Range("A1:B4").Find("beta",After:=Range("A1"),LookIn:=xlValues,LookAt:=xlWhole,SearchOrder:=xlByRows)
 Range("J1").Value=found.Address
 Set found=Range("A1:B4").FindNext(found)
 Range("J2").Value=found.Address
 Set found=Range("A1:B4").FindNext(found)
 Range("J3").Value=found.Address
 Set found=Range("A1:B4").Find("absent")
 Range("J4").Value=(found Is Nothing)
 Range("A1:B4").Sort Key1:=Range("B2"),Order1:=xlAscending,Header:=xlYes
 Range("J5").Value=Range("A2").Value
 Range("J6").Value=Range("B4").Value
 Range("A1:B4").AutoFilter Field:=2,Criteria1:=">=20"
 Range("J7").Value=Range("A1:B4").SpecialCells(xlCellTypeVisible).Count
 Range("A1:B4").AutoFilter Field:=2
 Range("J8").Value=Range("A2").CurrentRegion.Address
 Range("D1").Value=1
 Range("D3").Value=2
 Range("D5").Value="text"
 Set hits=Range("D1:D5").SpecialCells(xlCellTypeConstants,xlNumbers)
 Range("J9").Value=hits.Count
 Range("J10").Value=hits.Areas.Count
 For Each c In hits
  total=total+c.Value
 Next c
 Range("J11").Value=total
 Range("D1:D3").Copy Destination:=Range("F1")
 Range("J12").Value=Range("F3").Value
 Range("F1:F3").Cut Destination:=Range("H1")
 Range("J13").Value=IsEmpty(Range("F1").Value)
 Range("J14").Value=Range("H3").Value
 Range("B2").Insert Shift:=xlShiftDown
 Range("J15").Value=Range("B3").Value
 Range("B2").Delete Shift:=xlShiftUp
 Range("A2:B4").RowHeight=24
 Range("A2:B4").ColumnWidth=12
 Range("J16").Value=Range("A2:B4").RowHeight
 Range("J17").Value=Range("A2:B4").ColumnWidth
 Range("A:B").AutoFit
 Range("2:4").AutoFit
 Range("J18").Value=WorksheetFunction.VLookup("Beta",Range("A2:B4"),2,False)
 Range("J19").Value=WorksheetFunction.Match("Alpha",Range("A2:A4"),0)
 Range("J20").Value=WorksheetFunction.Index(Range("A2:B4"),3,2)
 Range("J21").Value=WorksheetFunction.CountIf(Range("A2:A4"),"Beta")
 Range("J22").Value=WorksheetFunction.SumIf(Range("A2:A4"),"Beta",Range("B2:B4"))
 Range("J23").Value=WorksheetFunction.RoundUp(1.21,1)
End Sub
Sub Stored()
 Range("L1").Value=hits.Count
 Range("L2").Value=hits.Areas(2).Address
End Sub
Sub Fail()
 Range("A1:B4").Sort Key1:=Range("B2"),Order1:=xlDescending,Header:=xlYes
 Range("D1:D5").SpecialCells(xlCellTypeConstants).ClearContents
 Err.Raise 5
End Sub
"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"M.Main"})).unwrap();
    for (a, v) in [
        ("J1", Value::text("$A$2")),
        ("J2", Value::text("$A$4")),
        ("J3", Value::text("$A$2")),
        ("J4", Value::Bool(true)),
        ("J5", Value::text("Alpha")),
        ("J6", Value::Number(30.)),
        ("J7", Value::Number(6.)),
        ("J8", Value::text("$A$1:$B$4")),
        ("J9", Value::Number(2.)),
        ("J10", Value::Number(2.)),
        ("J11", Value::Number(3.)),
        ("J12", Value::Number(2.)),
        ("J13", Value::Bool(true)),
        ("J14", Value::Number(2.)),
        ("J15", Value::Number(10.)),
        ("J16", Value::Number(24.)),
        ("J17", Value::Number(12.)),
        ("J18", Value::Number(20.)),
        ("J19", Value::Number(1.)),
        ("J20", Value::Number(30.)),
        ("J21", Value::Number(2.)),
        ("J22", Value::Number(50.)),
        ("J23", Value::Number(1.3)),
    ] {
        assert_eq!(cell(&s, a), v, "{a}");
    }
    s.execute("vba.run", json!({"name":"M.Stored"})).unwrap();
    assert_eq!(cell(&s, "L1"), Value::Number(2.));
    assert_eq!(cell(&s, "L2"), Value::text("$D$3"));
    assert!(s.execute("vba.run", json!({"name":"M.Fail"})).is_err());
    assert_eq!(cell(&s, "D1"), Value::Number(1.));
    assert_eq!(cell(&s, "B2"), Value::Number(10.));
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v29_paste_special_tiles_transposes_and_preserves_selection => [],
        live_v29_other_sheet_offset_ranges_do_not_change_selection => [],
        live_v29_sheet_copy_move_visibility_protection_and_workbook_transactions => [],
        live_v29_find_sort_filter_specialcells_functions_dimensions_and_undo => [],
    );
}
