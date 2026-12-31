use super::*;
fn prepared() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s
}
fn run(s: &mut Session, source: &str) {
    s.execute("vba.saveModule", json!({"name":"Books41","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Books41.Main"})).unwrap();
}
fn live_v41_add_keeps_thisworkbook_ranges_and_names_isolated() {
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    run(
        &mut s,
        "Option Explicit\nPrivate b As Object\nPrivate r As Object\nSub Main()\n Set r=ThisWorkbook.Worksheets(1).Range(\"A1\")\n r.Value=11\n Set b=Workbooks.Add(xlWBATWorksheet)\n Range(\"A1\").Value=22\n b.Worksheets(1).Range(\"B1\").Value=ThisWorkbook.Worksheets(1).Range(\"A1\").Value\n ThisWorkbook.Worksheets(1).Range(\"B1\").Value=ActiveWorkbook.Name\n r.Value=33\nEnd Sub\nSub Again()\n b.Worksheets(1).Range(\"C1\").Value=44\n r.Value=55\nEnd Sub",
    );
    assert_eq!(s.documents().len(), 2);
    assert_ne!(s.doc().unwrap().uid, owner);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(22.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 1)), Value::Number(11.));
    s.set_active(s.document_index(owner).unwrap());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(33.));
    s.execute("vba.run", json!({"name":"Books41.Again"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(55.));
    assert_eq!(s.documents().iter().find(|d| d.uid != owner).unwrap().wb.active().unwrap().value(CellRef::new(0, 2)), Value::Number(44.));
}

fn live_v41_failure_rolls_back_all_books_and_new_books_and_undo_stays_per_document() {
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.set_active(s.document_index(owner).unwrap());
    let source = "Sub Main()\n ThisWorkbook.Worksheets(1).Range(\"A1\").Value=10\n Workbooks(2).Worksheets(1).Range(\"A1\").Value=20\nEnd Sub\nSub Fail()\n Main\n Workbooks.Add.Worksheets(1).Range(\"A1\").Value=30\n Err.Raise 5\nEnd Sub";
    s.execute("vba.saveModule", json!({"name":"Books41","source":source})).unwrap();
    let before = s.doc().unwrap().wb.clone();
    assert!(s.execute("vba.run", json!({"name":"Books41.Fail"})).is_err());
    assert_eq!(s.documents().len(), 2);
    assert_eq!(s.doc().unwrap().uid, owner);
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().wb));
    assert!(s.documents().iter().find(|d| d.uid == foreign).unwrap().wb.active().unwrap().value(CellRef::new(0, 0)).is_empty());
    let lengths = s.documents().iter().map(|d| (d.uid, d.undo.len())).collect::<std::collections::BTreeMap<_, _>>();
    s.execute("vba.run", json!({"name":"Books41.Main"})).unwrap();
    for id in [owner, foreign] {
        s.set_active(s.document_index(id).unwrap());
        assert_eq!(s.doc().unwrap().undo.len(), lengths[&id] + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)).is_empty());
    }
}
fn live_v41_open_needs_grant_is_readonly_and_closed_handles_do_not_rebind() {
    let root = std::env::temp_dir().join(format!("gridcraft-books41-open-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("input.xlsm");
    let mut fixture = session();
    fixture.execute("cell.set", json!({"cell":"A1","input":"99"})).unwrap();
    fixture.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    fixture.execute("vba.saveModule", json!({"name":"Foreign","source":"Sub Main()\nRange(\"Z1\").Value=999\nEnd Sub"})).unwrap();
    fixture.execute("file.saveAs", json!({"path":file})).unwrap();
    let original = std::fs::read(&file).unwrap();
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    let source = format!(
        "Private b As Object\nPrivate old As Object\nSub Main()\n Set b=Workbooks.Open(Filename:=\"{}\",UpdateLinks:=0,ReadOnly:=True)\n Set old=b.Worksheets(1).Range(\"A1\")\n ThisWorkbook.Worksheets(1).Range(\"A1\").Value=b.ReadOnly\n b.Worksheets(1).Range(\"A1\").Value=100\nEnd Sub\nSub TrySave()\n b.Save\nEnd Sub\nSub CloseIt()\n b.Close SaveChanges:=False\nEnd Sub\nSub Stale()\n old.Value=77\nEnd Sub\nSub Reopen()\n Set b=Workbooks.Open(\"{}\")\n ThisWorkbook.Worksheets(1).Range(\"B1\").Value=b.Worksheets(1).Range(\"A1\").Value\nEnd Sub",
        file.display(),
        file.display()
    );
    s.execute("vba.saveModule", json!({"name":"Books41","source":source})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Books41.Main"})).is_err());
    assert_eq!(s.documents().len(), 1);
    s.execute("vba.files", json!({"path":file})).unwrap();
    s.execute("vba.run", json!({"name":"Books41.Main"})).unwrap();
    let old_uid = s.doc().unwrap().uid;
    assert_ne!(old_uid, owner);
    assert!(s.doc().unwrap().read_only);
    assert!(!vba::enabled(&s));
    assert!(s.execute("file.save", json!({})).is_err());
    s.set_active(s.document_index(owner).unwrap());
    assert!(s.execute("vba.run", json!({"name":"Books41.TrySave"})).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), original);
    s.execute("vba.run", json!({"name":"Books41.CloseIt"})).unwrap();
    assert_eq!(s.documents().len(), 1);
    s.execute("vba.run", json!({"name":"Books41.Reopen"})).unwrap();
    assert_ne!(s.doc().unwrap().uid, old_uid);
    s.set_active(s.document_index(owner).unwrap());
    assert!(s.execute("vba.run", json!({"name":"Books41.Stale"})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 1)), Value::Number(99.));
    // A writable file grant cannot replace the workbook's modify password.
    let reserved = root.join("reserved.xlsx");
    let mut fixture = session();
    std::sync::Arc::make_mut(&mut fixture.doc_mut().unwrap().wb).write_reservation = Some(gridcraft_model::WriteReservation {
        password: Some(gridcraft_model::PasswordHash::new_sha512("synthetic-test", b"0123456789abcdef")),
        ..Default::default()
    });
    fixture.execute("file.saveAs", json!({"path":reserved})).unwrap();
    for (options, success, readonly) in [
        ("", false, false),
        (r#", WriteResPassword:="wrong""#, false, false),
        (", ReadOnly:=True", true, true),
        (r#", WriteResPassword:="synthetic-test""#, true, false),
    ] {
        let mut s = prepared();
        let source = format!("Sub Main()\n Dim b As Object\n Set b=Workbooks.Open(Filename:=\"{}\"{})\nEnd Sub", reserved.display(), options);
        s.execute("vba.saveModule", json!({"name":"Books41","source":source})).unwrap();
        s.execute("vba.files", json!({"path":reserved,"writable":true})).unwrap();
        let result = s.execute("vba.run", json!({"name":"Books41.Main"}));
        assert_eq!(result.is_ok(), success, "{options}: {result:?}");
        if success {
            assert_eq!(s.doc().unwrap().read_only, readonly);
        } else {
            assert_eq!(s.documents().len(), 1);
        }
    }
    let _ = std::fs::remove_dir_all(root);
}
fn live_v41_cross_copy_uses_native_styles_and_foreign_sheet_renames_keep_handles() {
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    run(
        &mut s,
        "Private b As Object\nPrivate cell As Object\nSub Main()\n ThisWorkbook.Worksheets(1).Range(\"A1\").Value=21\n ThisWorkbook.Worksheets(1).Range(\"B1\").Formula=\"=A1*2\"\n ThisWorkbook.Worksheets(1).Range(\"A1\").Font.Bold=True\n Set b=Workbooks.Add\n Set cell=b.Worksheets(1).Range(\"C3\")\n ThisWorkbook.Worksheets(1).Range(\"A1:B1\").Copy Destination:=cell\n ThisWorkbook.Activate\nEnd Sub\nSub Again()\n cell.Value=55\nEnd Sub",
    );
    let foreign = s.documents().iter().find(|d| d.uid != owner).unwrap().uid;
    let d = s.documents().iter().find(|d| d.uid == foreign).unwrap();
    assert_eq!(d.wb.active().unwrap().value(CellRef::parse("C3").unwrap()), Value::Number(21.));
    assert_eq!(d.wb.active().unwrap().value(CellRef::parse("D3").unwrap()), Value::Number(42.));
    assert!(d.wb.styles.get(d.wb.active().unwrap().style_id(CellRef::parse("C3").unwrap())).font.bold);
    s.set_active(s.document_index(foreign).unwrap());
    s.execute("sheet.rename", json!({"sheet":0,"name":"Renamed"})).unwrap();
    s.set_active(s.document_index(owner).unwrap());
    s.execute("vba.run", json!({"name":"Books41.Again"})).unwrap();
    assert_eq!(
        s.documents().iter().find(|d| d.uid == foreign).unwrap().wb.active().unwrap().value(CellRef::parse("C3").unwrap()),
        Value::Number(55.)
    );
}
fn live_v41_saveas_and_close_commit_only_after_success_and_collection_tracks_pending_name() {
    let root = std::env::temp_dir().join(format!("gridcraft-books41-save-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("output.xlsx");
    std::fs::write(&file, b"sentinel").unwrap();
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    s.execute("vba.files", json!({"path":file,"writable":true})).unwrap();
    let source = format!(
        r#"
Sub Main()
 Dim b As Object, w As Object, n As Long
 Set b=Workbooks.Add
 b.Worksheets(1).Range("A1").Value=42
 b.SaveAs Filename:="{}",FileFormat:=xlOpenXMLWorkbook
 ThisWorkbook.Worksheets(1).Range("A1").Value=Workbooks("output.xlsx").Name
 For Each w In Application.Workbooks
  n=n+1
 Next
 ThisWorkbook.Worksheets(1).Range("B1").Value=n
 b.Close SaveChanges:=True
 ThisWorkbook.Worksheets(1).Range("C1").Value=Workbooks.Count
End Sub
Sub Fail()
 Main
 Err.Raise 5
End Sub
"#,
        file.display()
    );
    s.execute("vba.saveModule", json!({"name":"Books41","source":source})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Books41.Fail"})).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"sentinel");
    assert_eq!(s.documents().len(), 1);
    s.execute("vba.run", json!({"name":"Books41.Main"})).unwrap();
    assert_eq!(s.doc().unwrap().uid, owner);
    assert_eq!(s.documents().len(), 1);
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(0, 0)), Value::text("output.xlsx"));
    assert_eq!(sh.value(CellRef::new(0, 1)), Value::Number(2.));
    assert_eq!(sh.value(CellRef::new(0, 2)), Value::Number(1.));
    s.execute("vba.saveModule",json!({"name":"Reopen41","source":format!("Sub Main()\n Dim b As Object\n Set b=Workbooks.Open(\"{}\")\n ThisWorkbook.Worksheets(1).Range(\"D1\").Value=b.Worksheets(1).Range(\"A1\").Value\n b.Close SaveChanges:=False\nEnd Sub",file.display())})).unwrap();
    s.execute("vba.run", json!({"name":"Reopen41.Main"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 3)), Value::Number(42.));
    let mut check = session();
    check.execute("file.open", json!({"path":file})).unwrap();
    assert_eq!(check.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(42.));
    let _ = std::fs::remove_dir_all(root);
}
fn live_v41_foreign_edits_do_not_fire_owner_handlers_but_copy_into_owner_does() {
    let mut s = prepared();
    s.execute(
        "vba.saveModule",
        json!({"name":"Book","kind":"document","source":r#"
Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
 Application.EnableEvents=False
 If Target.Address="$A$1" Then Sh.Range("Z1").Value=Sh.Range("Z1").Value+1
 Application.EnableEvents=True
End Sub
"#}),
    )
    .unwrap();
    run(
        &mut s,
        r#"
Sub Main()
 Dim b As Object
 Set b=Workbooks.Add
 b.Worksheets(1).Range("A1").Value=42
 b.Worksheets(1).Range("A1").Copy Destination:=ThisWorkbook.Worksheets(1).Range("A1")
 ThisWorkbook.Activate
End Sub
"#,
    );
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(42.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("Z1").unwrap()), Value::Number(1.));
    assert!(
        s.documents().iter().find(|d| d.uid != s.doc().unwrap().uid).unwrap().wb.active().unwrap().value(CellRef::parse("Z1").unwrap()).is_empty()
    );
}
fn live_v41_cancel_cooperative_run_rolls_back_created_and_foreign_books() {
    let mut s = prepared();
    let owner = s.doc().unwrap().uid;
    s.new_workbook();
    let foreign = s.doc().unwrap().uid;
    s.set_active(s.document_index(owner).unwrap());
    s.execute("vba.saveModule",json!({"name":"Books41","source":"Sub Main()\n Workbooks(2).Worksheets(1).Range(\"A1\").Value=88\n Workbooks.Add.Worksheets(1).Range(\"A1\").Value=99\n Do\n DoEvents\n Loop\nEnd Sub"})).unwrap();
    s.execute("vba.start", json!({"name":"Books41.Main"})).unwrap();
    for _ in 0..2000 {
        s.execute("vba.poll", json!({})).unwrap();
        if s.documents().len() == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(s.documents().len(), 3);
    s.execute("vba.cancel", json!({})).unwrap();
    assert_eq!(s.documents().len(), 2);
    assert_eq!(s.doc().unwrap().uid, owner);
    assert!(s.documents().iter().find(|d| d.uid == foreign).unwrap().wb.active().unwrap().value(CellRef::new(0, 0)).is_empty());
}

fn live_v49_native_readonly_saveas_and_atomic_file_grant_stay_in_sync() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.xlsm");
    let copy = directory.path().join("copy.xlsm");
    let mut s = prepared();
    let source = format!(
        "Sub Probe()\n Range(\"A1\").Value=ThisWorkbook.ReadOnly\n Range(\"B1\").Value=ThisWorkbook.FullName\nEnd Sub\nSub SaveIt()\n ThisWorkbook.Save\nEnd Sub\nSub CopyIt()\n ThisWorkbook.SaveAs Filename:=\"{}\",FileFormat:=52\nEnd Sub",
        copy.display()
    );
    s.execute("vba.saveModule", json!({"name":"Sync49","source":source})).unwrap();
    s.execute("file.saveAs", json!({"path":original})).unwrap();
    let before = std::fs::read(&original).unwrap();
    s.doc_mut().unwrap().read_only_source = Some(original.to_str().unwrap().into());
    s.doc_mut().unwrap().path = None;
    s.execute("vba.files", json!({"path":original,"writable":true})).unwrap();
    s.execute("vba.run", json!({"name":"Sync49.Probe"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Bool(true));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 1)), Value::text(original.to_str().unwrap()));
    assert!(s.execute("vba.run", json!({"name":"Sync49.SaveIt"})).is_err());
    assert_eq!(std::fs::read(&original).unwrap(), before);
    s.execute("vba.files", json!({"path":copy,"writable":true,"create":true})).unwrap();
    s.execute("vba.run", json!({"name":"Sync49.CopyIt"})).unwrap();
    assert_eq!(s.doc().unwrap().read_only_source.as_deref(), original.to_str());
    s.execute("vba.run", json!({"name":"Sync49.Probe"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Bool(false));
    s.execute("vba.run", json!({"name":"Sync49.SaveIt"})).unwrap();
    let (loaded, _) = gridcraft_xlsx::read_xlsx(&std::fs::read(&copy).unwrap()).unwrap();
    assert_eq!(loaded.active().unwrap().value(CellRef::new(0, 0)), Value::Bool(false));
    s.execute("vba.files", json!({"path":original,"writable":true})).unwrap();
    let back = format!("Sub Main()\n ThisWorkbook.SaveAs Filename:=\"{}\",FileFormat:=52\nEnd Sub", original.display());
    s.execute("vba.saveModule", json!({"name":"Restore49","source":back})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Restore49.Main"})).is_err());
    assert_eq!(std::fs::read(&original).unwrap(), before);
}

fn live_v52_doevents_yields_flushes_and_can_cancel() {
    let mut s = prepared();
    let source = r#"Sub Main()
    Range("A1").Value = 1
    DoEvents
    Range("A1").Value = 2
    Range("B1").Value = DoEvents()
    Range("A1").Value = 3
End Sub"#;
    s.execute("vba.saveModule", json!({"name":"Pump52","source":source})).unwrap();
    let params = json!({"name":"Pump52.Main"});
    for cancel in [true, false] {
        s.execute("vba.start", params.clone()).unwrap();
        let mut seen = vec![];
        for _ in 0..2000 {
            let status = s.execute("vba.poll", json!({})).unwrap();
            assert!(status.get("error").is_none(), "{status}");
            if status["running"] == false {
                break;
            }
            if status["yielded"] == true {
                assert_eq!(status["waiting"], false);
                assert!(s.execute("vba.start", params.clone()).is_err());
                seen.push(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)));
                if cancel {
                    s.execute("vba.cancel", json!({})).unwrap();
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(!s.vba.busy());
        let sheet = s.doc().unwrap().wb.active().unwrap();
        if cancel {
            assert_eq!(seen, [Value::Number(1.)]);
            assert!(sheet.value(CellRef::new(0, 0)).is_empty());
        } else {
            assert_eq!(seen, [Value::Number(1.), Value::Number(2.)]);
            assert_eq!(sheet.value(CellRef::new(0, 0)), Value::Number(3.));
            assert_eq!(sheet.value(CellRef::new(0, 1)), Value::Number(0.));
        }
    }
    s.execute("vba.run", params).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v41_add_keeps_thisworkbook_ranges_and_names_isolated => [],
        live_v41_failure_rolls_back_all_books_and_new_books_and_undo_stays_per_document => [],
        live_v41_open_needs_grant_is_readonly_and_closed_handles_do_not_rebind => [],
        live_v41_cross_copy_uses_native_styles_and_foreign_sheet_renames_keep_handles => [],
        live_v41_saveas_and_close_commit_only_after_success_and_collection_tracks_pending_name => [],
        live_v41_foreign_edits_do_not_fire_owner_handlers_but_copy_into_owner_does => [],
        live_v41_cancel_cooperative_run_rolls_back_created_and_foreign_books => [],
        live_v49_native_readonly_saveas_and_atomic_file_grant_stay_in_sync => [],
        live_v52_doevents_yields_flushes_and_can_cancel => [],
    );
}
