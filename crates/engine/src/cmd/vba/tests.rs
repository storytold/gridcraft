use super::*;
use crate::Trust;
use gridcraft_core::Value;

fn session() -> Session {
    let mut s = Session::default();
    s.new_workbook();
    s
}
fn path(range: &str) -> Json {
    json!([{"p":"workbook"},{"p":"worksheets"},{"m":"getActiveWorksheet"},{"m":"getRange","a":[range]}])
}

#[test]
fn host_writes_recalculate_and_undo_without_changing_unrelated_cells() {
    let mut s = session();
    s.execute("cell.set", json!({"cell":"B2","input":"=A2*2"})).unwrap();
    s.execute("cell.set", json!({"cell":"A1","input":"keep"})).unwrap();
    s.grouped("VBA", |s| action(s, &json!({"op":"set","path":path("A2"),"prop":"values","value":[[21]]}))).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::new(1, 0)), Value::Number(21.0));
    assert_eq!(sh.value(CellRef::new(1, 1)), Value::Number(42.0));
    assert_eq!(sh.value(CellRef::new(0, 0)), Value::text("keep"));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Empty);
}

#[test]
fn ranges_bad_shapes_and_external_paths_are_refused() {
    let mut s = session();
    assert!(target(&s, &json!([{"p":"filesystem"}])).is_err());
    assert!(action(&mut s, &json!({"op":"set","path":path("A1:A2"),"prop":"values","value":[[1,2]]})).is_err());
    assert!(target(&s, &path("XFE1")).is_err());
    assert!(action(&mut s, &json!({"op":"load","path":path("A1:XFD1048576"),"props":["values"]})).is_err());
}

#[test]
fn protection_and_failed_macros_leave_cells_unchanged() {
    let mut s = session();
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(action(&mut s, &json!({"op":"set","path":path("A1"),"prop":"values","value":[[99]]})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty);
}

#[test]
fn approval_is_per_document_and_invalidated_by_project_changes() {
    let mut s = session();
    s.doc_mut().unwrap().trust = Trust::FromFile;
    assert!(!vba::enabled(&s));
    assert!(s.execute("vba.enable", json!({"enabled":"true"})).is_err());
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    assert!(vba::enabled(&s));
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).vba_project = Some(Arc::new(vec![1]));
    assert!(!vba::enabled(&s));
    s.new_workbook();
    s.doc_mut().unwrap().trust = Trust::FromFile;
    assert!(!vba::enabled(&s));
    assert!(matches!(crate::macros::policy::macro_policy("vba.enable", &json!({}), Trust::Local), crate::macros::policy::Policy::Deny(_)));
}

#[test]
fn local_consent_can_be_revoked_and_close_drops_runtime_state() {
    let mut s = session();
    let uid = s.doc().unwrap().uid;
    assert!(vba::enabled(&s));
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    assert!(!vba::enabled(&s));
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry", FORM).unwrap();
    vba::prepare(&mut s).unwrap();
    assert!(s.vba.forms.contains_key(&(uid, "entry".into())));
    s.close_document(0);
    assert!(!s.vba.approvals.contains_key(&uid));
    assert!(s.vba.forms.is_empty());
}

const FORM: &str = "VERSION 5.00\nBegin VB.UserForm Entry\n Caption = \"Entry\"\n Begin MSForms.TextBox Amount\n Text = \"21\"\n End\n Begin MSForms.CommandButton Save\n Caption = \"Save\"\n Top = 600\n End\nEnd\nPrivate Sub UserForm_Initialize()\n Me.Amount.Value = \"21\"\nEnd Sub\nPrivate Sub Save_Click()\n Range(\"A2\").Value = CDbl(Me.Amount.Value)\nEnd Sub\nPrivate Sub Amount_Change()\n Range(\"C2\").Value = CDbl(Amount.Value) * 2\nEnd Sub\n";

fn live_vba_and_userforms_roundtrip_events_and_rollback() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("cell.set", json!({"cell":"B2","input":"=A2*2"})).unwrap();
    s.execute("vba.saveModule",json!({"name":"Module1","source":"Sub Fill()\n Dim i As Long\n For i=1 To 3\n If i>1 Then Cells(i,1).Value=i*7\n Next i\nEnd Sub\nSub ShowEntry()\n Entry.Show vbModeless\nEnd Sub\nSub Fail()\n Range(\"Z1\").Value = 99\n Range(\"A1\").Value=1/0\nEnd Sub"})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.Fill"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Number(14.0));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 1)), Value::Number(28.0));
    assert!(s.execute("vba.run", json!({"name":"Module1.Fail"})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 25)), Value::Empty);
    s.execute("vba.importForm", json!({"source":FORM})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.ShowEntry"})).unwrap();
    let uid = s.doc().unwrap().uid;
    assert!(s.vba.forms.get(&(uid, "entry".into())).unwrap().visible);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Amount","event":"Change","value":"32"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 2)), Value::Number(64.0));
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Save","event":"Click"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Number(32.0));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Number(14.0));
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut reopened = session();
    reopened.vba.executable = s.vba.executable.clone();
    reopened.doc_mut().unwrap().wb = Arc::new(wb);
    reopened.doc_mut().unwrap().trust = Trust::FromFile;
    assert_eq!(vba::definitions(&reopened).unwrap().len(), 1);
    assert!(reopened.execute("vba.run", json!({"name":"Module1.ShowEntry"})).is_err());
    reopened.execute("vba.enable", json!({"enabled":true})).unwrap();
    reopened.execute("vba.run", json!({"name":"Module1.ShowEntry"})).unwrap();
}

#[test]
fn runtime_consent_is_not_recorded_for_replay() {
    let mut s = session();
    s.start_recording();
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    let recording = s.stop_recording().unwrap();
    assert!(recording.steps.is_empty());
}

#[test]
fn excessive_designer_count_is_refused_before_reading_sources() {
    let mut s = session();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    for index in 0..33 {
        super::super::stash::set(wb, &format!("vbaform_{index}"), FORM).unwrap();
    }
    assert!(vba::definitions(&s).unwrap_err().to_string().contains("too many UserForms"));
}

const PRODUCT_FORM: &str = include_str!("../../../../../examples/vba/Products.frm");

#[test]
fn form_host_indexes_duplicates_and_matrix_limits() {
    let mut s = session();
    super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_products", PRODUCT_FORM).unwrap();
    vba::prepare(&mut s).unwrap();
    let mut call = |op: &str, member: &str, args: Json, value: Json| {
        vba::form_call(&mut s, &json!({"form":"Products","control":"Catalog","op":op,"member":member,"args":args,"value":value}))
    };
    call("set", "list", json!([]), json!([[101, "Same", 2], [102, "Same", 3]])).unwrap();
    call("select", "rows", json!([1]), json!([1])).unwrap();
    assert_eq!(call("get", "value", json!([]), Json::Null).unwrap(), 102);
    assert_eq!(call("get", "text", json!([]), Json::Null).unwrap(), "Same");
    assert!(call("select", "rows", json!([999]), json!([999])).is_err());
    assert_eq!(call("get", "listindex", json!([]), Json::Null).unwrap(), 1);
    assert!(call("set", "list", json!([]), json!([["x".repeat(65537)]])).is_err());
    assert_eq!(call("get", "listcount", json!([]), Json::Null).unwrap(), 2);
}

fn live_vba_listbox_arrays_selection_events_and_cell_updates() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("range.setValues", json!({"range":"A1:C3","values":[[101,"Coffee",7.5],[102,"Tea",4.0],[103,"Tea",6.0]],"parse":false})).unwrap();
    s.execute("vba.importForm", json!({"source":PRODUCT_FORM})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"Lists","source":r#"Sub OpenProducts()
    Products.Show vbModeless
    Products.Catalog.Value = 101
    Range("J6").Value = Products.Catalog.ListIndex
    Products.Catalog.List(1,2) = 9.5
    Dim data As Variant
    data = Products.Catalog.List
    Range("J1").Value = data(1,2)
    Range("J2").Value = LBound(data,1)
    Range("J3").Value = UBound(data,2)
    Products.Tags.MultiSelect = fmMultiSelectMulti
    Products.Tags.Selected(0) = True
    Products.Tags.Selected(2) = True
    Products.Category.ColumnCount = 2
    Dim cols(0 To 1, 0 To 2) As Variant
    cols(0,0) = "Retail"
    cols(0,1) = "Wholesale"
    cols(0,2) = "Export"
    cols(1,0) = 10
    cols(1,1) = 20
    cols(1,2) = 30
    Products.Category.Column = cols
    Products.Category.BoundColumn = 2
    Products.Category.ListIndex = 1
    Range("J4").Value = Products.Category.Value
End Sub
Sub Mutate()
    Products.Catalog.AddItem "New", 0
    Products.Catalog.List(0,1) = "Inserted"
    Products.Catalog.RemoveItem 0
    Range("J5").Value = Products.Catalog.ListIndex
End Sub
Sub FailList()
    Range("Z1").Value = 42
    Products.Catalog.List(0,1) = "must roll back"
    Products.Catalog.List(999,0) = "invalid"
End Sub"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"Lists.OpenProducts"})).unwrap();
    let value = |s: &Session, cell: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap());
    assert_eq!(value(&s, "J1"), Value::Number(9.5));
    assert_eq!(value(&s, "J2"), Value::Number(0.0));
    assert_eq!(value(&s, "J3"), Value::Number(2.0));
    assert_eq!(value(&s, "J4"), Value::Number(20.0));
    assert_eq!(value(&s, "J6"), Value::Number(0.0));
    let baseline = ["E2", "F2", "I2"].map(|at| value(&s, at));
    s.execute("vba.formEvent", json!({"form":"Products","control":"Catalog","event":"Click","listIndex":2,"selected":[2]})).unwrap();
    assert_eq!(value(&s, "E2"), Value::Number(103.0));
    assert_eq!(value(&s, "F2"), Value::Number(6.0));
    assert_eq!(value(&s, "I2"), Value::Number(1.0));
    s.execute("edit.undo", json!({})).unwrap();
    for (cell, before) in ["E2", "F2", "I2"].into_iter().zip(baseline) {
        assert_eq!(value(&s, cell), before);
    }
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "E2"), Value::Number(103.0));
    assert_eq!(value(&s, "I2"), Value::Number(1.0));
    // Selecting the same row raises Click again without another Change.
    s.execute("vba.formEvent", json!({"form":"Products","control":"Catalog","event":"Click","listIndex":2,"selected":[2]})).unwrap();
    assert_eq!(value(&s, "I2"), Value::Number(2.0));
    s.execute("vba.formEvent", json!({"form":"Products","control":"Save","event":"Click"})).unwrap();
    assert_eq!(value(&s, "G2"), Value::Number(20.0));
    assert_eq!(value(&s, "H2"), Value::Number(2.0));
    s.execute("vba.run", json!({"name":"Lists.Mutate"})).unwrap();
    assert_eq!(value(&s, "J5"), Value::Number(2.0));
    let forms_before_failure = s.vba.forms.clone();
    assert!(s.execute("vba.run", json!({"name":"Lists.FailList"})).is_err());
    assert_eq!(
        s.vba.forms.iter().map(|(k, f)| (k, &f.definition)).collect::<Vec<_>>(),
        forms_before_failure.iter().map(|(k, f)| (k, &f.definition)).collect::<Vec<_>>()
    );
    assert_eq!(value(&s, "Z1"), Value::Empty);
    let uid = s.doc().unwrap().uid;
    let form = &s.vba.forms.get(&(uid, "products".into())).unwrap().definition;
    let list = &form.controls.iter().find(|c| c.name == "Catalog").unwrap().list;
    assert_eq!(list.rows[2], json!([103.0, "Tea", 6.0]).as_array().unwrap().clone());
    assert_eq!(list.index, 2);
}

#[test]
fn designer_metadata_changes_remove_stale_runtime_forms() {
    let mut s = session();
    super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry", FORM).unwrap();
    vba::prepare(&mut s).unwrap();
    let uid = s.doc().unwrap().uid;
    assert!(s.vba.forms.contains_key(&(uid, "entry".into())));
    // No native project: changing only designer metadata must invalidate its runtime inventory.
    super::super::stash::remove(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry");
    vba::prepare(&mut s).unwrap();
    assert!(!s.vba.forms.contains_key(&(uid, "entry".into())));
}

fn live_vba_native_forms_discovery_events_preservation_and_invalidation() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    let bytes = std::fs::read(std::env::var_os("GRIDCRAFT_TEST_NATIVE_PROJECT").expect("set GRIDCRAFT_TEST_NATIVE_PROJECT")).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).vba_project = Some(Arc::new(bytes.clone()));
    s.doc_mut().unwrap().trust = Trust::FromFile;
    s.execute("cell.set", json!({"cell":"B2","input":"=A2*2"})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Module1.OpenEntry"})).is_err());
    let forms = s.execute("vba.forms", json!({})).unwrap();
    assert_eq!(forms[0]["name"], "Entry");
    assert_eq!(forms[0]["controls"].as_array().unwrap().len(), 6);
    let uid = s.doc().unwrap().uid;
    assert!(!s.vba.forms.get(&(uid, "entry".into())).unwrap().visible);
    assert!(!s.vba.forms.get(&(uid, "entry".into())).unwrap().initialized);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Empty, "designer inspection never runs VBA");

    assert_eq!(s.doc().unwrap().wb.vba_project.as_deref().unwrap().as_slice(), bytes.as_slice());
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.OpenEntry"})).unwrap();
    assert!(s.vba.forms.get(&(uid, "entry".into())).unwrap().visible);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Amount","event":"Change","value":"32"})).unwrap();
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Save","event":"Click"})).unwrap();
    let value = |s: &Session, cell: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap());
    assert_eq!(value(&s, "A2"), Value::Number(32.0));
    assert_eq!(value(&s, "B2"), Value::Number(64.0));
    assert_eq!(value(&s, "C2"), Value::text("Tea"));
    assert_eq!(value(&s, "D2"), Value::Number(64.0));
    assert_eq!(s.doc().unwrap().wb.vba_project.as_deref().unwrap().as_slice(), bytes.as_slice());
    let saved = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    if let Some(path) = std::env::var_os("GRIDCRAFT_TEST_NATIVE_XLSM_OUT") {
        std::fs::write(path, &saved).unwrap();
    }

    let (wb, _) = gridcraft_xlsx::read_xlsx(&saved).unwrap();
    assert_eq!(wb.vba_project.as_deref().unwrap().as_slice(), bytes.as_slice());
    s.execute("vba.saveModule", json!({"name":"Extra","source":"Sub NothingHere()\nEnd Sub"})).unwrap();
    assert!(!vba::enabled(&s), "source edits revoke approval");
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.OpenEntry"})).unwrap();
    let form = &s.vba.forms.get(&(uid, "entry".into())).unwrap().definition;
    assert_eq!(form.controls.iter().find(|c| c.name == "Amount").unwrap().value, "21");
    assert_eq!(form.controls.iter().find(|c| c.name == "Tags").unwrap().list.rows.len(), 2);
    let unchanged_project = s.doc().unwrap().wb.vba_project.clone();
    super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry", FORM).unwrap();
    assert_eq!(s.execute("vba.forms", json!({})).unwrap()[0]["controls"].as_array().unwrap().len(), 2);
    super::super::stash::remove(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_entry");
    assert_eq!(s.execute("vba.forms", json!({})).unwrap()[0]["controls"].as_array().unwrap().len(), 6);
    assert_eq!(s.doc().unwrap().wb.vba_project, unchanged_project, "text override changes do not need project edits to invalidate the cache");
    let bad = std::fs::read(std::env::var_os("GRIDCRAFT_TEST_UNSUPPORTED_PROJECT").expect("set GRIDCRAFT_TEST_UNSUPPORTED_PROJECT")).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).vba_project = Some(Arc::new(bad));
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    let report = s.execute("vba.formDiagnostics", json!({})).unwrap();
    assert_eq!(report["unsupported"][0]["name"], "entry");
    s.execute("vba.run", json!({"name":"Module1.Plain"})).unwrap();
    assert_eq!(value(&s, "Z1"), Value::Number(9.0));
    assert!(s.execute("vba.run", json!({"name":"Module1.OpenEntry"})).unwrap_err().to_string().contains("27"));
    assert!(!s.vba.forms.contains_key(&(uid, "entry".into())), "old layout must not survive a project change");
    s.close_document(0);
    assert!(s.vba.binary_projects.is_empty());
    assert!(s.vba.form_errors.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn pump_vba(s: &mut Session, waiting: bool) -> Json {
    for _ in 0..5000 {
        let state = s.execute("vba.poll", json!({})).unwrap();
        if state["running"] == false || (waiting && state["waiting"] == true) {
            return state;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("cooperative VBA did not reach the expected state");
}

#[cfg(not(target_arch = "wasm32"))]
fn finish_vba(s: &mut Session) {
    let done = pump_vba(s, false);
    assert!(done.get("error").is_none(), "{done}");
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_persistent_variables_modal_lifecycle_nested_dialogs_and_cancellation() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    let source = r#"
Private count As Long
Sub Tick()
 Static calls As Long
 count=count+1
 calls=calls+10
 Range("F1").Value=count+calls
End Sub
Sub Fail()
 count=count+100
 Range("F1").Value=99
 Range("G1").Value=1/0
End Sub
Sub Open()
 Range("A1").Value=7
 Entry.Show
 Range("A2").Value=42
End Sub
"#;
    s.execute("vba.saveModule", json!({"name":"Module1","source":source})).unwrap();
    let form = r#"VERSION 5.00
Begin VB.UserForm Entry
 Caption = "Modal entry"
 Begin MSForms.TextBox Amount
 Text = "block"
 End
 Begin MSForms.CommandButton Save
 Caption = "Continue"
 Top = 600
 End
End
Private count As Long
Private Sub UserForm_Initialize()
 count=10
End Sub
Private Sub UserForm_Activate()
 Range("B1").Value=count
End Sub
Private Sub Save_Click()
 Static clicks As Long
 clicks=clicks+1
 count=count+1
 Range("B2").Value=count+clicks
 If Amount.Value="nested" Then Second.Show
 Me.Hide
End Sub
Private Sub UserForm_QueryClose(Cancel As Integer, CloseMode As Integer)
 If Amount.Value="block" Then Cancel=1
 Range("C1").Value=CloseMode
End Sub
Private Sub UserForm_Terminate()
 Range("D1").Value=9
End Sub
"#;
    s.execute("vba.importForm", json!({"source":form})).unwrap();
    s.execute(
        "vba.importForm",
        json!({"source":form.replace("Entry","Second").replace("If Amount.Value=\"nested\" Then Second.Show", "' no nested dialog")}),
    )
    .unwrap();
    let value = |s: &Session, at: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap());
    for n in [11., 22.] {
        s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
        assert_eq!(value(&s, "F1"), Value::Number(n));
    }
    assert!(s.execute("vba.run", json!({"name":"Module1.Fail"})).is_err());
    s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
    assert_eq!(value(&s, "F1"), Value::Number(33.));
    // Same project in another open workbook starts with fresh state.
    let book = s.doc().unwrap().wb.clone();
    s.new_workbook();
    s.doc_mut().unwrap().wb = book;
    s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
    assert_eq!(value(&s, "F1"), Value::Number(11.));
    s.set_active(0);
    // A synchronous command cannot impersonate a modal UI.
    assert!(s.execute("vba.run", json!({"name":"Module1.Open"})).is_err());
    assert_eq!(value(&s, "A1"), Value::Empty);
    s.execute("vba.start", json!({"name":"Module1.Open"})).unwrap();
    assert_eq!(pump_vba(&mut s, true)["waiting"], true);
    assert_eq!(value(&s, "A1"), Value::Number(7.));
    assert_eq!(value(&s, "A2"), Value::Empty);
    assert_eq!(value(&s, "B1"), Value::Number(10.));
    assert!(s.execute("cell.set", json!({"cell":"Z1","input":"no"})).is_err());
    s.execute("vba.formEvent", json!({"form":"Entry","event":"QueryClose"})).unwrap();
    assert_eq!(pump_vba(&mut s, true)["waiting"], true);
    assert_eq!(s.vba.modal, vec!["entry"]);
    assert_eq!(value(&s, "A2"), Value::Empty);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Amount","event":"Change","value":"nested"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Save","event":"Click"})).unwrap();
    pump_vba(&mut s, true);
    assert_eq!(s.vba.modal, vec!["entry", "second"]);
    assert!(s.execute("vba.formEvent", json!({"form":"Entry","control":"Save","event":"Click"})).is_err());
    s.execute("vba.formEvent", json!({"form":"Second","control":"Save","event":"Click"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(value(&s, "A2"), Value::Number(42.));
    assert_eq!(value(&s, "B2"), Value::Number(12.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Empty);
    assert_eq!(value(&s, "A2"), Value::Empty);
    // Control/module state survives Hide. A fresh gesture increments the same Static slot.
    s.execute("vba.start", json!({"name":"Module1.Open"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Amount","event":"Change","value":"ok"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.formEvent", json!({"form":"Entry","control":"Save","event":"Click"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(value(&s, "B2"), Value::Number(14.));
    // QueryClose accepts and Terminate fires; code resumes after Show.
    s.execute("vba.start", json!({"name":"Module1.Open"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.formEvent", json!({"form":"Entry","event":"QueryClose"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(value(&s, "D1"), Value::Number(9.));
    let before = s.doc().unwrap().wb.clone();
    let runtime = s.vba.runtime.clone();
    s.execute("vba.start", json!({"name":"Module1.Open"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.cancel", json!({})).unwrap();
    assert!(!s.vba.busy());
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().wb));
    assert_eq!(s.vba.runtime, runtime);
    s.execute("vba.reset", json!({})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
    assert_eq!(value(&s, "F1"), Value::Number(11.));
    s.execute("vba.saveModule", json!({"name":"Module1","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
    assert_eq!(value(&s, "F1"), Value::Number(11.));
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    assert!(!s.vba.runtime.contains_key(&s.doc().unwrap().uid));
}

#[test]
fn formatting_commands_clear_modes_and_text_control_properties_are_checked() {
    let mut s = session();
    let mut font = path("A1:B2");
    font.as_array_mut().unwrap().extend([json!({"p":"format"}), json!({"p":"font"})]);
    action(&mut s, &json!({"op":"set","path":font,"prop":"bold","value":true})).unwrap();
    assert_eq!(action(&mut s, &json!({"op":"load","path":font,"props":["bold"]})).unwrap()["bold"], true);
    assert!(action(&mut s, &json!({"op":"set","path":font,"prop":"bold","value":"true"})).is_err());
    action(&mut s, &json!({"op":"set","path":path("A1"),"prop":"numberFormat","value":"0.00"})).unwrap();
    assert_eq!(action(&mut s, &json!({"op":"load","path":path("A1"),"props":["numberFormat"]})).unwrap()["numberFormat"], json!([["0.00"]]));
    action(&mut s, &json!({"op":"set","path":path("A1"),"prop":"values","value":7})).unwrap();
    action(&mut s, &json!({"op":"call","path":path("A1"),"method":"clear","args":["Contents"]})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty);
    assert_eq!(action(&mut s, &json!({"op":"load","path":path("A1"),"props":["numberFormat"]})).unwrap()["numberFormat"], json!([["0.00"]]));
    action(&mut s, &json!({"op":"call","path":path("A1"),"method":"clear","args":["Formats"]})).unwrap();
    assert_eq!(action(&mut s, &json!({"op":"load","path":path("A1"),"props":["numberFormat"]})).unwrap()["numberFormat"], json!([["General"]]));
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(action(&mut s, &json!({"op":"set","path":font,"prop":"bold","value":false})).is_err());
}

#[test]
fn option_groups_layout_and_text_metadata_have_bounded_host_state() {
    let mut s = session();
    let uid = s.doc().unwrap().uid;
    let source = "Begin VB.UserForm Test\n Begin MSForms.OptionButton One\n GroupName = \"payment\"\n Value = -1\n End\n Begin MSForms.OptionButton Two\n GroupName = \"payment\"\n End\n Begin MSForms.ToggleButton Flag\n End\n Begin MSForms.TextBox Notes\n MultiLine = -1\n MaxLength = 40\n Tag = \"metadata\"\n ControlTipText = \"Type notes\"\n End\nEnd";
    super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_test", source).unwrap();
    vba::prepare(&mut s).unwrap();
    vba::form_call(&mut s, &json!({"form":"Test","control":"Two","op":"set","member":"value","value":true})).unwrap();
    assert_eq!(s.vba.forms[&(uid, "test".into())].definition.controls[0].value, false);
    assert_eq!(s.vba.forms[&(uid, "test".into())].definition.controls[1].value, true);
    for (member, value) in [("width", json!(123)), ("tag", json!("data")), ("maxlength", json!(25)), ("multiline", json!(true))] {
        vba::form_call(&mut s, &json!({"form":"Test","control":"Notes","op":"set","member":member,"value":value})).unwrap();
        let actual = vba::form_call(&mut s, &json!({"form":"Test","control":"Notes","op":"get","member":member})).unwrap();
        if member == "width" {
            assert_eq!(actual.as_f64(), value.as_f64());
        } else {
            assert_eq!(actual, value);
        }
    }
    for (member, value) in [("width", json!(-1)), ("height", json!(1501)), ("maxlength", json!(65537)), ("tag", json!("x".repeat(65537)))] {
        assert!(vba::form_call(&mut s, &json!({"form":"Test","control":"Notes","op":"set","member":member,"value":value})).is_err());
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_modal_order_more_controls_formatting_and_programmatic_change() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.importForm", json!({"source":include_str!("../../../../../examples/vba/Order.frm")})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Module1","source":include_str!("../../../../../examples/vba/Modal.bas")})).unwrap();
    s.execute("vba.start", json!({"name":"Module1.OpenOrder"})).unwrap();
    pump_vba(&mut s, true);
    let input = |s: &mut Session, control: &str, event: &str, value: Json| {
        s.execute("vba.formEvent", json!({"form":"Order","control":control,"event":event,"value":value})).unwrap();
        pump_vba(s, true);
    };
    input(&mut s, "Card", "Click", json!(true));
    input(&mut s, "Discount", "Click", json!(true));
    input(&mut s, "Apply", "Click", Json::Null);
    input(&mut s, "Apply", "Click", Json::Null);
    let value = |s: &Session, at: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap());
    for at in ["C2", "D2"] {
        assert_eq!(value(&s, at), Value::Number(2.));
    }
    assert_eq!(value(&s, "E2"), Value::text("Card"));
    assert_eq!(value(&s, "F2"), Value::Bool(true));
    assert_eq!(value(&s, "H2"), Value::Empty);
    s.execute("vba.formEvent", json!({"form":"Order","control":"Finish","event":"Click"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(value(&s, "H2"), Value::text("Finished"));
    s.execute(
        "vba.saveModule",
        json!({"name":"Style","source":r#"Sub Format()
 Range("A1").Value=12.5
 Range("A1").NumberFormat="0.00"
 Range("A1").Font.Bold=True
 Range("A1").Font.Italic=True
 Range("A1").Font.Size=14
 Range("A1").Font.Color=RGB(12,34,56)
 Range("A1").Interior.Color=RGB(90,100,110)
 Range("B1").Value=Range("A1").Font.Bold
 Range("C1").Value=Range("A1").NumberFormat
 Range("D1").Value=Range("A1").Font.Color
 Range("E1").Value=Range("A1").Interior.Color
 Range("F1").Value=Range("A1").Font.Size
 Range("A1").ClearContents
End Sub
Sub SetQuantity()
 Order.Quantity.Value="32"
 Order.Quantity.Value="32"
End Sub"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"Style.Format"})).unwrap();
    assert_eq!(value(&s, "A1"), Value::Empty);
    assert_eq!(value(&s, "B1"), Value::Bool(true));
    assert_eq!(value(&s, "C1"), Value::text("0.00"));
    assert_eq!(value(&s, "D1"), Value::Number(12. + 34. * 256. + 56. * 65536.));
    assert_eq!(value(&s, "E1"), Value::Number(90. + 100. * 256. + 110. * 65536.));
    assert_eq!(value(&s, "F1"), Value::Number(14.));
    s.execute("vba.run", json!({"name":"Style.SetQuantity"})).unwrap();
    assert_eq!(value(&s, "B2"), Value::Number(64.));
    if let Some(path) = std::env::var_os("GRIDCRAFT_TEST_ORDER_XLSM_OUT") {
        std::fs::write(path, gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap()).unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_classes_keep_distinct_instances_and_byref_across_requests() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Counter","kind":"class","source":include_str!("../../../../../examples/vba/Counter.cls")})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"Module1","source":r#"
Private first As Counter
Private second As Counter
Private alias As Object
Sub Init()
 Set first = New Counter
 Set second = New Counter
 Set alias = first
End Sub
Sub Tick()
 Dim amount As Long
 amount=3
 first.Add amount
 first.Tick
 second.Tick
 Range("A1").Value=first.Value
 Range("B1").Value=second.Value
 Range("C1").Value=(first Is alias)
 Range("D1").Value=amount
End Sub
Sub Fail()
 first.Value=777
 Range("Z1").Value=1/0
End Sub"#}),
    )
    .unwrap();
    let list = s.execute("vba.list", json!({})).unwrap();
    assert!(!list.to_string().contains("Counter.Tick"));
    s.execute("vba.run", json!({"name":"Module1.Init"})).unwrap();
    for (first, second) in [(5., 2.), (10., 4.)] {
        s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::new(0, 0)), Value::Number(first));
        assert_eq!(sh.value(CellRef::new(0, 1)), Value::Number(second));
        assert_eq!(sh.value(CellRef::new(0, 2)), Value::Bool(true));
        assert_eq!(sh.value(CellRef::new(0, 3)), Value::Number(4.));
    }
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Module1.Fail"})).is_err());
    assert_eq!(s.vba.runtime, state);
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_document_events_cover_macro_writes_ui_edits_undo_consent_and_code_names() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("sheet.rename", json!({"sheet":0,"name":"Data"})).unwrap();
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"DataCode","kind":"document","sheet":0,"source":include_str!("../../../../../examples/vba/WorksheetEvents.bas")}),
    )
    .unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"BookEvents","kind":"document","source":include_str!("../../../../../examples/vba/WorkbookEvents.bas")}),
    )
    .unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"Controller","source":r#"
Private held As Range
Sub Change()
 If held Is Nothing Then Set held=DataCode.Range("B1")
 DataCode.Range("A1").Value=3
 Range("Z1").Value=held.Value
End Sub
Sub Disable()
 Application.EnableEvents=False
End Sub
Sub Enable()
 Application.EnableEvents=True
End Sub
Sub Bad()
 DataCode.Range("A4").Value=13
End Sub
Sub Recursive()
 DataCode.Range("A1").Value=99
End Sub
Sub AllowClose()
 BookEvents.allowClose=True
End Sub"#}),
    )
    .unwrap();
    let value = |s: &Session, sheet: usize, cell: &str| s.doc().unwrap().wb.sheet(sheet).unwrap().value(CellRef::parse(cell).unwrap());
    s.execute("sheet.activate", json!({"sheet":1})).unwrap();
    finish_vba(&mut s);
    s.execute("vba.run", json!({"name":"Controller.Change"})).unwrap();
    assert_eq!(value(&s, 0, "B1"), Value::Number(6.));
    assert_eq!(value(&s, 1, "B1"), Value::Empty);
    assert_eq!(value(&s, 1, "Z1"), Value::Number(6.));
    assert_eq!(value(&s, 0, "D1"), Value::text("$A$1"));
    assert_eq!(value(&s, 0, "F1"), Value::Number(1.));
    s.execute("sheet.rename", json!({"sheet":0,"name":"Renamed"})).unwrap();
    s.execute("vba.run", json!({"name":"Controller.Change"})).unwrap();
    assert_eq!(value(&s, 0, "E1"), Value::text("Renamed"));
    assert_eq!(value(&s, 0, "C1"), Value::Number(2.));
    s.execute("cell.set", json!({"sheet":0,"cell":"A2","input":"8"})).unwrap();
    assert!(s.vba.busy());
    assert_eq!(value(&s, 0, "B2"), Value::Empty);
    assert!(s.execute("cell.set", json!({"cell":"A3","input":"blocked"})).is_err());
    finish_vba(&mut s);
    assert_eq!(value(&s, 0, "B2"), Value::Number(16.));
    assert_eq!(value(&s, 0, "C1"), Value::Number(3.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, 0, "A2"), Value::Empty);
    assert_eq!(value(&s, 0, "B2"), Value::Empty);
    assert_eq!(value(&s, 0, "C1"), Value::Number(2.));
    s.execute("vba.run", json!({"name":"Controller.Disable"})).unwrap();
    s.execute("cell.set", json!({"sheet":0,"cell":"A3","input":"5"})).unwrap();
    assert!(!s.vba.busy());
    s.execute("vba.run", json!({"name":"Controller.Enable"})).unwrap();
    assert_eq!(value(&s, 0, "B3"), Value::Empty);
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Controller.Bad"})).is_err());
    assert_eq!(value(&s, 0, "A4"), Value::Empty);
    assert_eq!(s.vba.runtime, state);
    assert!(s.execute("vba.run", json!({"name":"Controller.Recursive"})).is_err());
    assert_eq!(value(&s, 0, "A1"), Value::Number(3.));
    s.execute("cell.set", json!({"sheet":0,"cell":"A4","input":"13"})).unwrap();
    let failed = pump_vba(&mut s, false);
    assert!(failed.get("error").is_some());
    assert_eq!(value(&s, 0, "A4"), Value::Empty);
    let close = s.execute("vba.documentEvent", json!({"event":"BeforeClose"})).unwrap();
    assert_eq!(close["cancelled"], true);
    s.execute("vba.run", json!({"name":"Controller.AllowClose"})).unwrap();
    assert_eq!(s.execute("vba.documentEvent", json!({"event":"BeforeClose"})).unwrap()["cancelled"], false);
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    finish_vba(&mut s);
    s.execute("selection.set", json!({"range":"B2"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(value(&s, 0, "H1"), Value::text("$B$2"));
    reopen_document_and_verify_open(&mut s);
}

#[cfg(not(target_arch = "wasm32"))]
fn reopen_document_and_verify_open(s: &mut Session) {
    let mut wb = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap()).unwrap().0;
    assert_eq!(wb.code_name.as_deref(), Some("BookEvents"));
    assert_eq!(wb.sheets[0].code_name.as_deref(), Some("DataCode"));
    assert_eq!(wb.sheets[0].name, "Renamed");
    let uid = s.doc().unwrap().uid;
    s.close_document(0);
    assert!(!s.vba.runtime.contains_key(&uid));
    Arc::make_mut(&mut wb.sheets[0]).cells.remove(CellRef::parse("G1").unwrap());
    s.new_workbook();
    s.doc_mut().unwrap().wb = Arc::new(wb);
    s.doc_mut().unwrap().trust = Trust::FromFile;
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse("G1").unwrap()), Value::Empty);
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    assert!(s.vba.busy());
    finish_vba(s);
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse("G1").unwrap()), Value::text("opened"));
}

#[test]
fn document_code_names_survive_two_xlsx_roundtrips_renames_and_copies() {
    let mut s = session();
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).code_name = Some("Book\"&Code".into());
    Arc::make_mut(&mut Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheets[0]).code_name = Some("DataCode".into());
    for _ in 0..2 {
        let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
        s.doc_mut().unwrap().wb = Arc::new(gridcraft_xlsx::read_xlsx(&bytes).unwrap().0);
    }
    assert_eq!(s.doc().unwrap().wb.code_name.as_deref(), Some("Book\"&Code"));
    s.execute("sheet.rename", json!({"name":"Renamed"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].code_name.as_deref(), Some("DataCode"));
    s.execute("sheet.move", json!({"sheet":0,"to":1,"copy":true})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets.iter().filter(|sh| sh.code_name.as_deref() == Some("DataCode")).count(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_scripting_dictionary_without_com_keeps_items_and_aliases() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute(
        "vba.saveModule",
        json!({"name":"Module1","source":r#"
Private d As Object
Private alias As Object
Sub Init()
 Set d=CreateObject("Scripting.Dictionary")
 Set alias=d
 d.CompareMode=vbTextCompare
 d.Add "Product",7
End Sub
Sub Tick()
 d("PRODUCT")=d("Product")+1
 Range("A1").Value=d("Product")
 Range("B1").Value=(d Is alias)
 Range("C1").Value=d.Exists("product")
End Sub
Sub Fail()
 d.Add "PRODUCT",999
End Sub"#}),
    )
    .unwrap();
    s.execute("vba.run", json!({"name":"Module1.Init"})).unwrap();
    for expected in [8., 9.] {
        s.execute("vba.run", json!({"name":"Module1.Tick"})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::new(0, 0)), Value::Number(expected));
        assert_eq!(sh.value(CellRef::new(0, 1)), Value::Bool(true));
        assert_eq!(sh.value(CellRef::new(0, 2)), Value::Bool(true));
    }
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Module1.Fail"})).is_err());
    assert_eq!(state, s.vba.runtime);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn start_without_a_project_keeps_editing_and_undo_available() {
    let mut s = session();
    s.execute("sheet.rename", json!({"name":"Renamed"})).unwrap();
    let error = s.execute("vba.start", json!({"name":"Summary"})).unwrap_err();
    assert!(error.to_string().contains("no VBA project"));
    assert!(!s.vba.busy());
    s.execute("cell.set", json!({"cell":"A1","input":"42"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().name, "Sheet1");
    assert!(s.doc().unwrap().undo.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_form_bindings_read_write_refresh_events_undo_and_modal_cancel() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("sheet.rename", json!({"name":"Data"})).unwrap();
    s.execute("range.setValues", json!({"range":"A1:B4","values":[["Code","Product"],[10,"Tea"],[20,"Coffee"],[30,"Cocoa"]]})).unwrap();
    s.execute("range.setValues", json!({"range":"E1:G1","values":[[10,"initial",false]]})).unwrap();
    s.execute(
        "vba.saveModule",
        json!({"name":"DataCode","kind":"document","sheet":0,"source":include_str!("../../../../../examples/vba/BindingEvents.bas")}),
    )
    .unwrap();
    s.execute("vba.importForm", json!({"source":include_str!("../../../../../examples/vba/Bindings.frm")})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Module1","source":include_str!("../../../../../examples/vba/Bindings.bas")})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.OpenBindings"})).unwrap();
    let at = |s: &Session, cell: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap());
    s.execute("vba.run", json!({"name":"Module1.AssignBindings"})).unwrap();
    assert_eq!(at(&s, "F1"), Value::text("updated"));
    assert_eq!(at(&s, "K1"), Value::text("updated"), "form writes must invalidate the Excel read cache");
    assert_eq!(at(&s, "E1"), Value::Number(30.));
    assert_eq!(at(&s, "K2"), Value::Number(30.));
    assert_eq!(at(&s, "J1"), Value::Number(2.), "ControlSource writes raise worksheet events exactly once");
    s.execute("vba.run", json!({"name":"Module1.SuppressBindingEvents"})).unwrap();
    assert_eq!(at(&s, "F1"), Value::text("quiet"));
    assert_eq!(at(&s, "J1"), Value::Number(2.), "EnableEvents suppresses binding writes without replay");
    s.execute("vba.formEvent", json!({"form":"Bound","control":"Amount","event":"Change","value":"typed"})).unwrap();
    assert_eq!(at(&s, "F1"), Value::text("typed"));
    assert_eq!(at(&s, "J1"), Value::Number(3.));
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("vba.refreshBindings", json!({})).unwrap();
    assert_eq!(at(&s, "F1"), Value::text("quiet"));
    assert_eq!(at(&s, "J1"), Value::Number(2.));
    let runtime = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Module1.RejectBindings"})).is_err());
    assert_eq!(at(&s, "F1"), Value::text("quiet"));
    assert_eq!(s.vba.runtime, runtime);
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.formEvent", json!({"form":"Bound","control":"Amount","event":"Change","value":"forbidden"})).is_err());
    assert_eq!(at(&s, "F1"), Value::text("quiet"));
    s.execute("review.unprotectSheet", json!({})).unwrap();
    s.execute("vba.start", json!({"name":"Module1.OpenModal"})).unwrap();
    assert_eq!(pump_vba(&mut s, true)["waiting"], true);
    s.execute("vba.formEvent", json!({"form":"Bound","control":"Flag","event":"Click","value":true})).unwrap();
    assert_eq!(pump_vba(&mut s, true)["waiting"], true);
    assert_eq!(at(&s, "G1"), Value::Bool(true));
    assert_eq!(at(&s, "J1"), Value::Number(4.), "bound writes dispatch document events even without a Flag_Click handler");
    s.execute("vba.cancel", json!({})).unwrap();
    assert_eq!(at(&s, "G1"), Value::Bool(false));
    assert_eq!(at(&s, "J1"), Value::Number(2.));
    s.execute("vba.formEvent", json!({"form":"Bound","control":"Flag","event":"Click","value":true})).unwrap();
    assert_eq!(at(&s, "J1"), Value::Number(4.), "modeless missing handlers still settle their bound-cell events");
    for (fmt, value) in [("General", "=1+2"), ("@", "=3+4")] {
        s.execute("home.numberFormat", json!({"range":"F1","code":fmt})).unwrap();
        s.execute("vba.formEvent", json!({"form":"Bound","control":"Amount","event":"Change","value":value})).unwrap();
        assert_eq!(at(&s, "F1"), Value::text(value));
    }
    if let Some(path) = std::env::var_os("GRIDCRAFT_BINDINGS_OUTPUT") {
        std::fs::write(path, gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap()).unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn live_vba_form_load_flushes_pending_cells_before_initialize_without_document_handlers() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("sheet.rename", json!({"name":"Data"})).unwrap();
    let designer = format!(
        "{}\nPrivate Sub UserForm_Initialize()\n Range(\"M1\").Value=Amount\nEnd Sub\n",
        include_str!("../../../../../examples/vba/Bindings.frm")
    );
    s.execute("vba.importForm", json!({"source":designer})).unwrap();
    s.execute("vba.saveModule",json!({"name":"Module1","source":"Sub Go()\n Range(\"F1\").Value=\"queued\"\n Bound.Show vbModeless\n Range(\"F1\").Value=\"second\"\n Range(\"N1\").Value=Bound.Amount\nEnd Sub"})).unwrap();
    s.execute("vba.run", json!({"name":"Module1.Go"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("M1").unwrap()), Value::text("queued"));
    assert_eq!(sh.value(CellRef::parse("N1").unwrap()), Value::text("second"));
}

#[cfg(not(target_arch = "wasm32"))]
fn live_worksheet_index_and_recreated_identity_across_runs() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    let source = r#"Option Explicit
Private oldSheet As Worksheet
Private oldRange As Range
Private report As Worksheet
Private runCount As Long
Sub Main()
    Dim current As Worksheet, i As Long, observed As Variant
    runCount = runCount + 1
    Set report = ThisWorkbook.Worksheets("Sheet1")
    For i = 1 To 2
        Set current = ThisWorkbook.Worksheets.Add
        current.Name = "Recreated"
        If Not (current Is ThisWorkbook.Worksheets("Recreated")) Then Err.Raise 5
        If Not (current Is ThisWorkbook.Worksheets(current.Index)) Then Err.Raise 5
        If Not (report Is ThisWorkbook.Worksheets(report.Index)) Then Err.Raise 5
        If Not (oldSheet Is Nothing) Then
            If oldSheet Is current Then Err.Raise 5
            On Error Resume Next
            Err.Clear
            observed = oldRange.Value
            If Err.Number <> 1004 Then
                On Error GoTo 0
                Err.Raise 5
            End If
            On Error GoTo 0
        End If
        current.Range("A1").Value = 42
        Set oldSheet = current
        Set oldRange = current.Range("A1")
        current.Delete
    Next i
    report.Range("A1").Value = runCount
End Sub"#;
    s.execute("vba.saveModule", json!({"name":"Identity","source":source})).unwrap();
    for expected in [1., 2.] {
        s.execute("vba.run", json!({"name":"Identity.Main"})).unwrap();
        assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
        assert_eq!(s.doc().unwrap().wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(expected));
    }
}

#[test]
fn runtime_sheet_handles_follow_identity_and_reject_deleted_namesakes() {
    let mut s = session();
    let uid = s.doc().unwrap().uid;
    let state = vba::pin_runtime(&s, json!({"version":21,"books":[],"sheets":["Sheet1"]})).unwrap();
    s.vba.runtime.insert(uid, (None, state));
    s.execute("sheet.rename", json!({"name":"Renamed"})).unwrap();
    assert_eq!(vba::runtime_state(&s)["sheets"], json!(["Renamed"]));
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    s.execute("home.deleteSheet", json!({"sheet":0})).unwrap();
    s.execute("home.insertSheet", json!({"name":"Sheet1"})).unwrap();
    assert!(vba::runtime_state(&s)["sheets"][0].as_str().unwrap().starts_with('\0'));
}

#[cfg(not(target_arch = "wasm32"))]
mod ado;

#[cfg(not(target_arch = "wasm32"))]
mod com;

#[cfg(not(target_arch = "wasm32"))]
mod debugger;

#[cfg(not(target_arch = "wasm32"))]
mod language;

#[cfg(not(target_arch = "wasm32"))]
mod files;

#[cfg(not(target_arch = "wasm32"))]
mod containers;

mod objects_v29;
mod range_v28;

#[cfg(not(target_arch = "wasm32"))]
mod events_v30;
mod review_5892;

mod objects_v31;

mod tables_v32;

mod objects_v40;

mod books_v41;

mod books_v42;

mod charts_v47;

mod conditions_v57;
mod features_v56;
mod pivots_v55;

mod advanced_v58;
mod easy_v59;

mod reliability_v60;

mod calculation_v61;

mod easy_v62;

mod language_v63;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_vba_and_userforms_roundtrip_events_and_rollback => [],
        live_vba_listbox_arrays_selection_events_and_cell_updates => [],
        live_vba_native_forms_discovery_events_preservation_and_invalidation => ["GRIDCRAFT_TEST_NATIVE_PROJECT", "GRIDCRAFT_TEST_UNSUPPORTED_PROJECT"],
        live_vba_persistent_variables_modal_lifecycle_nested_dialogs_and_cancellation => [],
        live_vba_modal_order_more_controls_formatting_and_programmatic_change => [],
        live_vba_classes_keep_distinct_instances_and_byref_across_requests => [],
        live_vba_document_events_cover_macro_writes_ui_edits_undo_consent_and_code_names => [],
        live_vba_scripting_dictionary_without_com_keeps_items_and_aliases => [],
        live_vba_form_bindings_read_write_refresh_events_undo_and_modal_cancel => [],
        live_vba_form_load_flushes_pending_cells_before_initialize_without_document_handlers => [],
        live_worksheet_index_and_recreated_identity_across_runs => [],
    );
    ado::runtime_cases(out);
    advanced_v58::runtime_cases(out);
    books_v41::runtime_cases(out);
    books_v42::runtime_cases(out);
    calculation_v61::runtime_cases(out);
    charts_v47::runtime_cases(out);
    com::runtime_cases(out);
    conditions_v57::runtime_cases(out);
    containers::runtime_cases(out);
    debugger::runtime_cases(out);
    easy_v59::runtime_cases(out);
    easy_v62::runtime_cases(out);
    events_v30::runtime_cases(out);
    review_5892::runtime_cases(out);
    features_v56::runtime_cases(out);
    files::runtime_cases(out);
    language::runtime_cases(out);
    language_v63::runtime_cases(out);
    objects_v29::runtime_cases(out);
    objects_v31::runtime_cases(out);
    objects_v40::runtime_cases(out);
    pivots_v55::runtime_cases(out);
    range_v28::runtime_cases(out);
    reliability_v60::runtime_cases(out);
    tables_v32::runtime_cases(out);
}

// The standard unit-test harness cannot report a runtime-dependent skip. This
// group keeps private host fixtures here, lists every resource-backed case in
// libtest-mimic and propagates any inner failure to the ordinary test runner.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn live_vba_runtime_regressions() {
    let mut cases = Vec::new();
    runtime_cases(&mut cases);
    let result = crate::vba_runtime_tests::run(cases).expect("invalid VBA test configuration");
    assert!(!result.has_failed(), "VBA runtime cases failed; see the individual results above");
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn change_areas_follow_written_rows() {
    let ranges =
        super::events::written_ranges(gridcraft_core::CellRef::new(1, 1), &serde_json::json!({"values":[[1,2,3],[4,5,6],[],[7,8],[9]]})).unwrap();
    assert_eq!(ranges.iter().map(|r| r.a1()).collect::<Vec<_>>(), ["B2:D3", "B5:C5", "B6"]);
}
#[test]
fn special_cells_includes_blank_validation_areas_and_coalesces_rows() {
    let mut s = session();
    s.execute("data.validation", json!({"range":"E10:E12","type":"list","formula1":r#""a,b""#,"showError":false})).unwrap();
    let area = RangeRef::new(CellRef::new(1, 4), CellRef::new(14, 4));
    let values = super::range_query::special(&s, 0, area, &json!({"type":-4174})).unwrap();
    assert_eq!(values.as_array().unwrap().len(), 1);
    assert!(values[0].as_str().unwrap().ends_with("!E10:E12"));
}
#[test]
fn sheet_named_workbook_has_independent_name_scope() {
    let mut s = session();
    s.execute("sheet.rename", json!({"name":"Workbook"})).unwrap();
    for sheet in [Json::Null, json!("Workbook")] {
        super::objects_v31::names(&mut s, "namePut", &json!([{"name":"Amount","sheet":sheet,"comment":"","visible":true,"refersTo":"=1"}])).unwrap();
    }
    assert_eq!(s.doc().unwrap().wb.names.len(), 2);
    super::objects_v31::names(&mut s, "nameDelete", &json!([{"sheet":"Workbook","name":"Amount"}])).unwrap();
    assert_eq!(s.doc().unwrap().wb.names.len(), 1);
    assert!(s.doc().unwrap().wb.names.iter().all(|n| n.scope.is_none()));
}
