use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s
}
fn module(s: &mut Session, source: &str) {
    s.execute("vba.saveModule", json!({"name":"Control42","source":source})).unwrap();
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Control42.{name}")})).unwrap();
}
fn val(s: &Session, id: u64, sheet: usize, a: &str) -> Value {
    s.documents().iter().find(|d| d.uid == id).unwrap().wb.sheet(sheet).unwrap().value(CellRef::parse(a).unwrap())
}
fn live_v42_copy_new_preserves_code_format_page_and_explicit_consent() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute("vba.saveModule",json!({"name":"DataCode","kind":"document","sheet":0,"source":"Private Sub Worksheet_Change(ByVal Target As Range)\n Application.EnableEvents=False\n Me.Range(\"Z1\").Value=321\n Application.EnableEvents=True\nEnd Sub"})).unwrap();
    module(
        &mut s,
        r#"Sub Main()
 Application.EnableEvents=False
 ThisWorkbook.Colors(3)=RGB(12,34,56)
 With ThisWorkbook.Worksheets(1)
 .Range("A1").Value=21
 .Range("B1").Formula="=A1*2"
 .Range("A1").Font.Bold=True
 .Range("A1").Interior.ColorIndex=3
 .Columns("A").ColumnWidth=22
 .PageSetup.Orientation=xlLandscape
 .Copy
 End With
 Application.EnableEvents=True
End Sub"#,
    );
    run(&mut s, "Main");
    let new = s.doc().unwrap().uid;
    assert_ne!(new, owner);
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.code_name.as_deref(), Some("DataCode"));
    assert_eq!(sh.value(CellRef::parse("B1").unwrap()), Value::Number(42.));
    assert!(s.doc().unwrap().wb.styles.get(sh.style_id(CellRef::new(0, 0))).font.bold);
    let source = s.documents().iter().find(|d| d.uid == owner).unwrap().wb.active().unwrap();
    assert_eq!(sh.cols, source.cols);
    assert_eq!(serde_json::to_value(&sh.print).unwrap(), serde_json::to_value(&source.print).unwrap());
    assert!(!vba::enabled(&s));
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    s.execute("vba.documentEvent", json!({"event":"Change","sheet":0,"range":"A1"})).unwrap();
    assert_eq!(val(&s, new, 0, "Z1"), Value::Number(321.));
}
fn live_v42_move_preserves_old_range_handles_across_calls_and_rolls_back() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute("sheet.rename", json!({"sheet":0,"name":"Data"})).unwrap();
    s.execute("home.insertSheet", json!({"name":"Keep"})).unwrap();
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.set_active(s.document_index(owner).unwrap());
    module(
        &mut s,
        r#"Private cell As Object
Sub Main()
 Set cell=ThisWorkbook.Worksheets("Data").Range("B1")
 ThisWorkbook.Worksheets("Data").Range("A1").Value=77
 ThisWorkbook.Worksheets("Data").Move After:=Workbooks(2).Worksheets(1)
 cell.Value=88
 ThisWorkbook.Worksheets("Keep").Range("A1").Value=ThisWorkbook.Worksheets.Count
 ThisWorkbook.Activate
End Sub
Sub Again()
 cell.Value=99
End Sub
Sub Fail()
 Main
 Err.Raise 5
End Sub"#,
    );
    assert!(s.execute("vba.run", json!({"name":"Control42.Fail"})).is_err());
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 2);
    assert_eq!(s.documents().iter().find(|d| d.uid == foreign).unwrap().wb.sheets.len(), 1);
    run(&mut s, "Main");
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
    assert_eq!(val(&s, foreign, 1, "A1"), Value::Number(77.));
    assert_eq!(val(&s, foreign, 1, "B1"), Value::Number(88.));
    assert_eq!(val(&s, owner, 0, "A1"), Value::Number(1.));
    run(&mut s, "Again");
    assert_eq!(val(&s, foreign, 1, "B1"), Value::Number(99.));
}
fn live_v42_cut_moves_absolute_formulas_and_protected_failure_is_atomic() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.set_active(s.document_index(owner).unwrap());
    module(
        &mut s,
        r#"Sub Prepare()
 ThisWorkbook.Worksheets(1).Range("A1").Value=21
 ThisWorkbook.Worksheets(1).Range("B1").Formula="=$A$1*2"
 ThisWorkbook.Worksheets(1).Range("A1").Font.Bold=True
End Sub
Sub Main()
 ThisWorkbook.Worksheets(1).Range("A1:B1").Cut Destination:=Workbooks(2).Worksheets(1).Range("C3")
End Sub"#,
    );
    run(&mut s, "Prepare");
    s.execute("review.protectSheet", json!({"sheet":0})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Control42.Main"})).is_err());
    assert_eq!(val(&s, owner, 0, "A1"), Value::Number(21.));
    assert!(val(&s, foreign, 0, "C3").is_empty());
    s.execute("review.unprotectSheet", json!({"sheet":0})).unwrap();
    run(&mut s, "Main");
    assert!(val(&s, owner, 0, "A1").is_empty());
    assert!(val(&s, owner, 0, "B1").is_empty());
    assert_eq!(val(&s, foreign, 0, "C3"), Value::Number(21.));
    assert_eq!(val(&s, foreign, 0, "D3"), Value::Number(42.));
}
fn live_v42_foreign_change_consent_enableevents_and_close_cancel() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.execute(
        "vba.saveModule",
        json!({"name":"ForeignBook","kind":"document","source":r#"Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
 Application.EnableEvents=False
 Sh.Range("Z1").Value=Sh.Range("Z1").Value+1
 Application.EnableEvents=True
End Sub
Private Sub Workbook_BeforeClose(Cancel As Boolean)
 Cancel=True
End Sub"#}),
    )
    .unwrap();
    s.set_active(s.document_index(owner).unwrap());
    module(
        &mut s,
        r#"Sub Main()
 Workbooks(2).Worksheets(1).Range("A1").Value=21
 ThisWorkbook.Worksheets(1).Range("A1").Value=Workbooks(2).Worksheets(1).Range("Z1").Value
 Application.EnableEvents=False
 Workbooks(2).Worksheets(1).Range("A1").Value=22
 Application.EnableEvents=True
 Workbooks(2).Close SaveChanges:=False
 ThisWorkbook.Worksheets(1).Range("B1").Value=Workbooks.Count
 ThisWorkbook.Activate
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(val(&s, owner, 0, "A1"), Value::Number(1.));
    assert_eq!(val(&s, foreign, 0, "Z1"), Value::Number(1.));
    assert_eq!(val(&s, owner, 0, "B1"), Value::Number(2.));
    s.set_active(s.document_index(foreign).unwrap());
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    s.set_active(s.document_index(owner).unwrap());
    run(&mut s, "Main");
    assert_eq!(s.documents().len(), 1);
}
fn live_v42_foreign_event_fault_rolls_back_documents_and_state() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.execute("vba.saveModule",json!({"name":"ForeignBook","kind":"document","source":"Private n As Long\nPrivate Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)\n Application.EnableEvents=False\n n=n+1\n Sh.Range(\"Z1\").Value=n\n Application.EnableEvents=True\n Err.Raise 5\nEnd Sub"})).unwrap();
    s.set_active(s.document_index(owner).unwrap());
    module(&mut s, "Sub Main()\n ThisWorkbook.Worksheets(1).Range(\"A1\").Value=44\n Workbooks(2).Worksheets(1).Range(\"A1\").Value=55\nEnd Sub");
    for _ in 0..2 {
        assert!(s.execute("vba.run", json!({"name":"Control42.Main"})).is_err());
        assert!(val(&s, owner, 0, "A1").is_empty());
        assert!(val(&s, foreign, 0, "A1").is_empty());
        assert!(val(&s, foreign, 0, "Z1").is_empty());
        assert!(!s.vba.runtime.contains_key(&foreign));
    }
}

fn live_v42_clipboard_cut_moves_data_and_clears_clipboard() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let dest = s.doc().unwrap().uid;
    s.set_active(s.document_index(owner).unwrap());
    module(
        &mut s,
        r#"Sub Main()
 ThisWorkbook.Worksheets(1).Range("A1").Value=21
 ThisWorkbook.Worksheets(1).Range("B1").Formula="=$A$1*2"
 ThisWorkbook.Worksheets(1).Range("A1:B1").Cut
 Workbooks(2).Worksheets(1).Range("C3").PasteSpecial Paste:=xlPasteAll
End Sub"#,
    );
    run(&mut s, "Main");
    assert!(s.clipboard.is_none());
    assert!(val(&s, owner, 0, "A1").is_empty());
    assert_eq!(val(&s, dest, 0, "D3"), Value::Number(42.));
}
fn live_v42_activation_and_cross_project_return_events_are_routed() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute(
        "vba.saveModule",
        json!({"name":"OwnerBook","kind":"document","source":r#"Private Sub Workbook_Activate()
 Application.EnableEvents=False
 ThisWorkbook.Worksheets(1).Range("Y1").Value=11
 Application.EnableEvents=True
End Sub
Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
 If Target.Address="$B$1" Then
 Application.EnableEvents=False
 Sh.Range("Z1").Value=123
 Application.EnableEvents=True
 End If
End Sub"#}),
    )
    .unwrap();
    s.new_workbook();
    let dest = s.doc().unwrap().uid;
    s.execute(
        "vba.saveModule",
        json!({"name":"ForeignBook","kind":"document","source":r#"Private Sub Workbook_Activate()
 Application.EnableEvents=False
 ThisWorkbook.Worksheets(1).Range("Y1").Value=22
 Application.EnableEvents=True
End Sub
Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
 If Target.Address="$A$1" Then Workbooks(1).Worksheets(1).Range("B1").Value=99
End Sub"#}),
    )
    .unwrap();
    s.set_active(s.document_index(owner).unwrap());
    module(
        &mut s,
        r#"Sub Main()
 Workbooks(2).Activate
 Workbooks(2).Worksheets(1).Range("A1").Value=1
 ThisWorkbook.Activate
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(val(&s, owner, 0, "Y1"), Value::Number(11.));
    assert_eq!(val(&s, dest, 0, "Y1"), Value::Number(22.));
    assert_eq!(val(&s, owner, 0, "Z1"), Value::Number(123.));
}

fn live_v42_foreign_project_does_not_inherit_the_callers_file_grant() {
    let dir = std::env::temp_dir().join(format!("gridcraft-auth42-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("output.xlsm");
    std::fs::write(&file, b"sentinel").unwrap();
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute("vba.files", json!({"path":file,"writable":true})).unwrap();
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    let code = format!(
        "Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)\n On Error Resume Next\n Application.EnableEvents=False\n ThisWorkbook.SaveAs Filename:=\"{}\",FileFormat:=52\n Sh.Range(\"Z1\").Value=Err.Number\n Application.EnableEvents=True\nEnd Sub",
        file.display()
    );
    s.execute("vba.saveModule", json!({"name":"ForeignBook","kind":"document","source":code})).unwrap();
    s.set_active(s.document_index(owner).unwrap());
    module(&mut s, "Sub Main()\n Workbooks(2).Worksheets(1).Range(\"A1\").Value=1\nEnd Sub");
    run(&mut s, "Main");
    assert_eq!(std::fs::read(&file).unwrap(), b"sentinel");
    assert_eq!(val(&s, foreign, 0, "Z1"), Value::Number(1004.));
    let _ = std::fs::remove_dir_all(dir);
}

fn live_v42_transfer_refuses_dynamic_links_before_creating_destination() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    module(
        &mut s,
        r#"Sub Main()
 ThisWorkbook.Worksheets("Other").Range("A1").Value=21
 ThisWorkbook.Worksheets(1).Range("A1").Formula="=INDIRECT(""Other!A1"")"
 On Error Resume Next
 ThisWorkbook.Worksheets(1).Copy
 ThisWorkbook.Worksheets(1).Range("B1").Value=Err.Number
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(s.documents().len(), 1);
    assert_eq!(val(&s, owner, 0, "B1"), Value::Number(1004.));
    assert_eq!(val(&s, owner, 0, "A1"), Value::Number(21.));
}

fn live_v49_copied_hidden_name_is_parsed_for_recalculation() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    module(
        &mut s,
        r#"Sub Main()
 ThisWorkbook.Names.Add "CopiedAmount","=Sheet1!$A$1",False
 ThisWorkbook.Worksheets(1).Range("A1").Value=21
 ThisWorkbook.Worksheets(1).Copy
End Sub"#,
    );
    run(&mut s, "Main");
    let copy = s.doc().unwrap();
    assert_ne!(copy.uid, owner);
    let names = &copy.wb.names;
    let i = names.iter().position(|n| n.name == "CopiedAmount").unwrap();
    assert!(names[i].hidden);
    assert!(names.parsed(i).is_some());
    s.execute("cell.set", json!({"cell":"B1","input":"=CopiedAmount*2"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("B1").unwrap()), Value::Number(42.));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v42_copy_new_preserves_code_format_page_and_explicit_consent => [],
        live_v42_move_preserves_old_range_handles_across_calls_and_rolls_back => [],
        live_v42_cut_moves_absolute_formulas_and_protected_failure_is_atomic => [],
        live_v42_foreign_change_consent_enableevents_and_close_cancel => [],
        live_v42_foreign_event_fault_rolls_back_documents_and_state => [],
        live_v42_clipboard_cut_moves_data_and_clears_clipboard => [],
        live_v42_activation_and_cross_project_return_events_are_routed => [],
        live_v42_foreign_project_does_not_inherit_the_callers_file_grant => [],
        live_v42_transfer_refuses_dynamic_links_before_creating_destination => [],
        live_v49_copied_hidden_name_is_parsed_for_recalculation => [],
    );
}
