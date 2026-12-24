use super::*;
fn ready(book: &str, sheet: &str, controller: &str) -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    if !sheet.is_empty() {
        s.execute("vba.saveModule", json!({"name":"Data","kind":"document","sheet":0,"source":sheet})).unwrap();
    }
    s.execute("vba.saveModule", json!({"name":"Book","kind":"document","source":book})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Control","source":controller})).unwrap();
    s
}
fn val(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn file(s: &mut Session, label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("gridcraft-v30-{}-{label}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("events.xlsm");
    std::fs::write(&path, b"sentinel").unwrap();
    s.execute("vba.files", json!({"path":path,"writable":true})).unwrap();
    path
}
const BOOK: &str = r#"
Public stopSave As Boolean
Public stopClose As Boolean
Public failSave As Boolean
Public recurse As Boolean
Public traceText As String
Private Sub Workbook_BeforeSave(ByVal SaveAsUI As Boolean,Cancel As Boolean)
 traceText=traceText & "S"
 Application.EnableEvents=False
 Range("K1").Value=traceText
 Range("K2").Value=SaveAsUI
 Application.EnableEvents=True
 If failSave Then Err.Raise 5
 If recurse Then Me.Save
 Cancel=stopSave
End Sub
Private Sub Workbook_BeforeClose(Cancel As Boolean)
 traceText=traceText & "C"
 Application.EnableEvents=False
 Range("K1").Value=traceText
 Application.EnableEvents=True
 Cancel=stopClose
End Sub
"#;
const CONTROL: &str = r#"
Sub SaveIt()
 ThisWorkbook.Save
End Sub
Sub CloseIt()
 ThisWorkbook.Close SaveChanges:=True
End Sub
Sub StopSave()
 Book.stopSave=True
End Sub
Sub AllowSave()
 Book.stopSave=False
End Sub
Sub StopClose()
 Book.stopClose=True
End Sub
Sub AllowClose()
 Book.stopClose=False
End Sub
Sub FailSave()
 Range("A1").Value=99
 Book.failSave=True
 ThisWorkbook.Save
End Sub
Sub Recurse()
 Book.recurse=True
 ThisWorkbook.Save
End Sub
Sub Disable()
 Application.EnableEvents=False
End Sub
"#;
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Control.{name}")})).unwrap();
}
fn live_v30_macro_save_close_cancellation_order_snapshot_and_errors() {
    let mut s = ready(BOOK, "", CONTROL);
    let path = file(&mut s, "macro");
    let source = format!(
        "Sub SaveAsIt()\nThisWorkbook.SaveAs Filename:=\"{}\"\nEnd Sub\nSub Indirect()\nRange(\"Z1\").Value=\"{}\"\nThisWorkbook.SaveAs Range(\"Z1\")\nEnd Sub",
        path.display(),
        path.display()
    );
    s.execute("vba.saveModule", json!({"name":"First","source":source})).unwrap();
    run(&mut s, "StopSave");
    s.execute("vba.run", json!({"name":"First.SaveAsIt"})).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
    assert_eq!(val(&s, "K1"), Value::text("S"));
    run(&mut s, "AllowSave");
    s.execute("vba.run", json!({"name":"First.Indirect"})).unwrap();
    assert_eq!(val(&s, "K1"), Value::text("SS"));
    assert_eq!(val(&s, "K2"), Value::Bool(false));
    let bytes = std::fs::read(&path).unwrap();
    let reopened = crate::io::open_bytes(path.to_str().unwrap(), &bytes).unwrap().0;
    assert_eq!(reopened.sheets[0].value(CellRef::parse("K1").unwrap()), Value::text("SS"));
    let state = s.vba.runtime.clone();
    for name in ["Control.FailSave", "Control.Recurse"] {
        assert!(s.execute("vba.run", json!({"name":name})).is_err(), "{name}");
        assert_eq!(s.vba.runtime, state);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(val(&s, "A1"), Value::Empty);
    }
    run(&mut s, "StopClose");
    run(&mut s, "CloseIt");
    assert_eq!(val(&s, "K1"), Value::text("SSC"));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    run(&mut s, "AllowClose");
    run(&mut s, "StopSave");
    run(&mut s, "CloseIt");
    assert_eq!(val(&s, "K1"), Value::text("SSCCS"));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    run(&mut s, "AllowSave");
    run(&mut s, "CloseIt");
    assert!(s.documents().is_empty());
    let reopened = crate::io::open_bytes(path.to_str().unwrap(), &std::fs::read(&path).unwrap()).unwrap().0;
    assert_eq!(reopened.sheets[0].value(CellRef::parse("K1").unwrap()), Value::text("SSCCSCS"));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
fn live_v30_file_commands_veto_ui_flag_and_one_close_event_per_prompt() {
    let mut s = ready(BOOK, "", CONTROL);
    let path = file(&mut s, "commands");
    run(&mut s, "StopSave");
    assert_eq!(s.execute("file.saveAs", json!({"path":path,"saveAsUI":true})).unwrap()["cancelled"], true);
    assert_eq!(val(&s, "K2"), Value::Bool(true));
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
    run(&mut s, "AllowSave");
    s.execute("file.saveAs", json!({"path":path,"saveAsUI":true})).unwrap();
    s.execute("cell.set", json!({"cell":"A1","input":"dirty"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(s.execute("file.close", json!({})).unwrap()["dirty"], true);
    assert_eq!(val(&s, "K1"), Value::text("SSC"));
    s.execute("file.save", json!({})).unwrap();
    assert_eq!(val(&s, "K1"), Value::text("SSCS"));
    s.execute("file.close", json!({"cancel":true})).unwrap();
    s.execute("file.close", json!({})).unwrap();
    assert_eq!(val(&s, "K1"), Value::text("SSCSC"));
    s.execute("file.close", json!({"force":true})).unwrap();
    assert!(s.documents().is_empty());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    let mut s = ready(BOOK, "", CONTROL);
    run(&mut s, "StopClose");
    assert_eq!(s.execute("file.close", json!({"force":true})).unwrap()["cancelled"], true);
    run(&mut s, "Disable");
    s.execute("file.close", json!({"force":true})).unwrap();
    assert!(s.documents().is_empty());
}
const SHEET: &str = r#"
Private Sub Worksheet_Change(ByVal Target As Range)
 Application.EnableEvents=False
 Range("N1").Value=Range("N1").Value+1
 Range("N2").Value=Target.Address
 Range("N3").Value=Target.Count
 Range("N4").Value=Target.Areas.Count
 Application.EnableEvents=True
End Sub
"#;
fn live_v30_operation_targets_multiarea_events_order_and_rollback() {
    let mut s = ready(
        r#"
Private Sub Workbook_SheetChange(ByVal Sh As Object,ByVal Target As Range)
 Application.EnableEvents=False
 Sh.Range("O1").Value=Sh.Range("O1").Value+1
 Sh.Range("O2").Value=Sh.Range("N1").Value
 Application.EnableEvents=True
End Sub
"#,
        SHEET,
        r#"
Sub CopyIt()
 Range("A2:B3").Copy Destination:=Range("E2")
End Sub
Sub CutIt()
 Range("A2:B3").Cut Destination:=Range("B3")
End Sub
Sub PreparePaste()
 Range("B3:C4").Copy
End Sub
Sub PasteIt()
 Range("G1:J2").PasteSpecial Paste:=xlPasteValues
End Sub
Sub FormatIt()
 Range("G1").PasteSpecial Paste:=xlPasteFormats
 Range("G:J").AutoFit
 Range("G1").Font.Bold=True
 Range("G1:J2").AutoFilter
End Sub
Sub SortIt()
 Range("E1:F3").Sort Key1:=Range("F2"),Header:=xlYes
End Sub
Sub InsertIt()
 Range("E2:F2").Insert Shift:=xlShiftDown
End Sub
Sub DeleteIt()
 Range("E2:F2").Delete Shift:=xlShiftUp
End Sub
Sub Bad()
 Range("A1").Value="bad"
 Err.Raise 5
End Sub
"#,
    );
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    s.execute("range.setValues", json!({"range":"A1:B3","values":[["name","qty"],["a",20],["b",10]]})).unwrap();
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    run(&mut s, "CopyIt");
    assert_eq!(val(&s, "N1"), Value::Number(1.));
    assert_eq!(val(&s, "N2"), Value::text("$E$2:$F$3"));
    assert_eq!(val(&s, "O2"), Value::Number(1.));
    run(&mut s, "CutIt");
    assert_eq!(val(&s, "N1"), Value::Number(2.));
    assert_eq!(val(&s, "N3"), Value::Number(7.));
    assert_eq!(val(&s, "N4"), Value::Number(3.));
    run(&mut s, "PreparePaste");
    assert_eq!(val(&s, "N1"), Value::Number(2.));
    run(&mut s, "PasteIt");
    assert_eq!(val(&s, "N2"), Value::text("$G$1:$J$2"));
    assert_eq!(val(&s, "N3"), Value::Number(8.));
    run(&mut s, "FormatIt");
    assert_eq!(val(&s, "N1"), Value::Number(3.));
    run(&mut s, "SortIt");
    assert_eq!(val(&s, "N2"), Value::text("$E$2:$F$3"));
    run(&mut s, "InsertIt");
    assert_eq!(val(&s, "N2"), Value::text("$E$2:$F$2"));
    run(&mut s, "DeleteIt");
    assert_eq!(val(&s, "N1"), Value::Number(6.));
    assert_eq!(val(&s, "O1"), Value::Number(6.));
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Control.Bad"})).is_err());
    assert_eq!(val(&s, "N1"), Value::Number(6.));
    assert_eq!(s.vba.runtime, state);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(val(&s, "N1"), Value::Number(5.));
    s.execute("edit.copy", json!({"range":"B3:C4"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"at":"Q2","what":"values"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(val(&s, "N2"), Value::text("$Q$2:$R$3"));
}
fn live_v30_cross_sheet_cut_and_full_row_events_preserve_active_sheet() {
    let mut s = ready(
        r#"
Private Sub Workbook_SheetChange(ByVal Sh As Object,ByVal Target As Range)
 Application.EnableEvents=False
 Sh.Range("P1").Value=Sh.Range("P1").Value+1
 Sh.Range("P2").Value=Target.Address
 Sh.Range("P3").Value=Sh.Name
 Sh.Range("P4").Value=Target.Count
 Application.EnableEvents=True
End Sub
"#,
        SHEET,
        r#"
Sub InsertOther()
 Worksheets("Other").Range("2:2").Insert
End Sub
Sub DeleteOther()
 Worksheets("Other").Range("2:2").Delete
End Sub
Sub CutOther()
 Range("A1:A2").Cut Destination:=Worksheets("Other").Range("D1")
End Sub
"#,
    );
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    s.execute("range.setValues", json!({"range":"A1:A2","values":[[4],[5]]})).unwrap();
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute("cell.set", json!({"cell":"A2","input":"7"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s.execute("selection.set", json!({"range":"Z9"})).unwrap();
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    let other = |s: &Session, a: &str| s.doc().unwrap().wb.sheet(1).unwrap().value(CellRef::parse(a).unwrap());
    run(&mut s, "InsertOther");
    assert_eq!(other(&s, "A3"), Value::Number(7.));
    // Address now uses whole-row notation; the event still covers every column.
    assert_eq!(other(&s, "P2"), Value::text("$2:$2"));
    assert_eq!(other(&s, "P4"), Value::Number(16_384.));
    assert_eq!(val(&s, "A2"), Value::Number(5.));
    run(&mut s, "DeleteOther");
    assert_eq!(other(&s, "A2"), Value::Number(7.));
    run(&mut s, "CutOther");
    assert_eq!(val(&s, "A1"), Value::Empty);
    assert_eq!(other(&s, "D1"), Value::Number(4.));
    assert_eq!(other(&s, "D2"), Value::Number(5.));
    assert_eq!(val(&s, "N1"), Value::Number(1.));
    assert_eq!(val(&s, "P1"), Value::Number(1.));
    assert_eq!(other(&s, "P1"), Value::Number(3.));
    assert_eq!(val(&s, "P3"), Value::text("Sheet1"));
    assert_eq!(other(&s, "P3"), Value::text("Other"));
    assert_eq!(s.doc().unwrap().wb.active_sheet(), 0);
    assert_eq!(s.doc().unwrap().selection.current().a1(), "Z9");
}
fn live_v30_change_handler_failure_rolls_back_copy_cut_and_ui_paste() {
    let mut s = ready(
        "",
        r#"
Private Sub Worksheet_Change(ByVal Target As Range)
 Dim piece As Range
 For Each piece In Target.Areas
  If piece.Column=5 Then
   Application.EnableEvents=False
   Range("K1").Value="must roll back"
   Err.Raise 5
  End If
 Next piece
End Sub
"#,
        r#"
Sub CopyIt()
 Range("A1").Copy Destination:=Range("E1")
End Sub
Sub CutIt()
 Range("A1").Cut Destination:=Range("E1")
End Sub
"#,
    );
    s.execute("cell.set", json!({"cell":"A1","input":"7"})).unwrap();
    finish_vba(&mut s);
    let state = s.vba.runtime.clone();
    for name in ["Control.CopyIt", "Control.CutIt"] {
        assert!(s.execute("vba.run", json!({"name":name})).is_err(), "{name}");
        assert_eq!(val(&s, "A1"), Value::Number(7.));
        assert_eq!(val(&s, "E1"), Value::Empty);
        assert_eq!(val(&s, "K1"), Value::Empty);
        assert_eq!(s.vba.runtime, state);
    }
    s.execute("edit.copy", json!({"range":"A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"at":"E1","what":"values"})).unwrap();
    let result = pump_vba(&mut s, false);
    assert!(result.get("error").is_some());
    assert_eq!(val(&s, "E1"), Value::Empty);
    assert_eq!(val(&s, "K1"), Value::Empty);
    assert_eq!(s.vba.runtime, state);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v30_macro_save_close_cancellation_order_snapshot_and_errors => [],
        live_v30_file_commands_veto_ui_flag_and_one_close_event_per_prompt => [],
        live_v30_operation_targets_multiarea_events_order_and_rollback => [],
        live_v30_cross_sheet_cut_and_full_row_events_preserve_active_sheet => [],
        live_v30_change_handler_failure_rolls_back_copy_cut_and_ui_paste => [],
    );
}
