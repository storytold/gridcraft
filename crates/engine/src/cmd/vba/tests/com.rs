use super::*;
#[test]
fn com_grants_require_explicit_ids_and_cannot_be_replayed_from_a_workbook() {
    let mut s = session();
    assert!(s.execute("vba.com", json!({})).is_err());
    for v in [json!(["*"]), json!(["\\\\remote"]), json!(["bad\u{0000}name"]), json!([7])] {
        assert!(s.execute("vba.com", json!({"progIds":v})).is_err());
    }
    assert_eq!(s.execute("vba.comStatus", json!({})).unwrap()["enabled"], false);
    assert!(crate::record::NOT_RECORDED.contains(&"vba.com"));
    assert!(matches!(
        crate::macros::policy::macro_policy("vba.com", &json!({"progIds":["WScript.Shell"]}), Trust::Local),
        crate::macros::policy::Policy::Deny(_)
    ));
    s.execute("vba.com", json!({"progIds":[]})).unwrap();
}
fn live_vba_com_protocol_permissions_aliases_persistence_errors_and_reset() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.vba.com.executable = Some(std::env::var_os("GRIDCRAFT_TEST_COM_BROKER").expect("set GRIDCRAFT_TEST_COM_BROKER").into());
    s.execute("vba.com", json!({"progIds":["GridCraft.ProtocolFixture"]})).unwrap();
    let source = r#"Option Explicit
Private obj As Object
Public Sub Setup()
 Set obj=CreateObject("GridCraft.ProtocolFixture")
 obj.Pattern="42"
 Range("A1").Value=obj.Test("abc42")
 Range("B1").Value=TypeName(obj)
End Sub
Public Sub ResumeTest()
 Dim other As Object
 Set other=obj.Self
 Range("A2").Value=other Is obj
 Range("B2").Value=obj.Pattern
 Range("C3").Value=obj.IsSame(other)
 On Error Resume Next
 Set obj.Pattern=other
 Range("D2").Value=Err.Number
 Err.Clear
 On Error GoTo 0
 obj.Pattern="updated"
End Sub
Public Sub Fail()
 obj.Pattern="external"
 Range("D1").Value=99
 obj.Fail
End Sub
Public Sub ReadExternal()
 Range("C2").Value=obj.Pattern
End Sub
Public Sub Denied()
 On Error Resume Next
 Dim shell As Object
 Set shell=CreateObject("WScript.Shell")
 Range("C1").Value=Err.Number
End Sub
"#;
    let saved = s.execute("vba.saveModule", json!({"name":"ComTest","source":source})).unwrap();
    assert!(saved.get("compileError").is_none(), "{saved}");
    let run = |s: &mut Session, name: &str| s.execute("vba.run", json!({"name":format!("ComTest.{name}")}));
    run(&mut s, "Setup").unwrap();
    let cell = |s: &Session, name: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(name).unwrap());
    assert_eq!(cell(&s, "A1"), Value::Bool(true));
    assert_eq!(cell(&s, "B1"), Value::text("IDispatch"));
    run(&mut s, "ResumeTest").unwrap();
    assert_eq!(cell(&s, "A2"), Value::Bool(true));
    assert_eq!(cell(&s, "B2"), Value::text("42"));
    assert_eq!(cell(&s, "C3"), Value::Bool(true));
    // PUTREF now reaches the backend; Pattern is a text property, so its actual
    // type check rejects the reference rather than the VM declaring it unsupported.
    assert_eq!(cell(&s, "D2"), Value::Number(13.));
    assert_eq!(s.execute("vba.comStatus", json!({})).unwrap()["platform"], "test-fixture");
    run(&mut s, "Denied").unwrap();
    assert_eq!(cell(&s, "C1"), Value::Number(70.));
    assert!(run(&mut s, "Fail").is_err());
    assert_eq!(cell(&s, "D1"), Value::Empty);
    run(&mut s, "ReadExternal").unwrap();
    assert_eq!(cell(&s, "C2"), Value::text("external"));
    s.execute("vba.reset", json!({})).unwrap();
    assert_eq!(s.execute("vba.comStatus", json!({})).unwrap()["objects"], 0);
    assert!(run(&mut s, "ResumeTest").is_err());
    s.execute("vba.com", json!({"progIds":[]})).unwrap();
    assert!(run(&mut s, "Setup").is_err());
}

fn live_v46_dynamic_calls_getobject_and_file_grants() {
    let path = std::env::temp_dir().join(format!("gridcraft-com-bind-v46-{}.txt", std::process::id()));
    std::fs::write(&path, "from-file").unwrap();
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s.vba.com.executable = Some(std::env::var_os("GRIDCRAFT_TEST_COM_BROKER").unwrap().into());
    s.execute("vba.com", json!({"progIds":["GridCraft.ProtocolFixture"],"files":[path]})).unwrap();
    let source = format!(
        r#"Option Explicit
Sub Main()
Dim original As Object, active As Object, fresh As Object, loaded As Object, loaded2 As Object, linked As Object
Set original=CreateObject("GridCraft.ProtocolFixture")
CallByName original,"Pattern",vbLet,"42"
Set active=GetObject(,"GridCraft.ProtocolFixture")
Range("A1").Value=(active Is original)
Range("A2").Value=CallByName(active,"Test",vbMethod,"abc42")
Set fresh=GetObject("","GridCraft.ProtocolFixture")
Range("A3").Value=Not (fresh Is original)
CallByName original,"Link",vbSet,fresh
Set linked=CallByName(original,"Link",vbGet)
Range("A4").Value=(linked Is fresh)
CallByName original,"Link",vbSet,Nothing
Set linked=CallByName(original,"Link",vbGet)
Range("A5").Value=(linked Is Nothing)
CallByName original,"Indexed",vbLet,3,27
Range("A6").Value=CallByName(original,"Indexed",vbGet,3)
Set loaded=GetObject("{}")
Range("A7").Value=CallByName(loaded,"Pattern",vbGet)
Set loaded2=GetObject(pathname:="{}",class:="GridCraft.ProtocolFixture")
Range("A8").Value=CallByName(loaded2,"Pattern",vbGet)
On Error Resume Next
CallByName original,"Test",vbGet,"42"
Range("A9").Value=Err.Number
End Sub"#,
        path.to_string_lossy(),
        path.to_string_lossy()
    );
    s.execute("vba.saveModule", json!({"name":"Dynamic46","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Dynamic46.Main"})).unwrap();
    let cell = |s: &Session, name: &str| s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(name).unwrap());
    for at in ["A1", "A2", "A3", "A4", "A5"] {
        assert_eq!(cell(&s, at), Value::Bool(true), "{at}");
    }
    assert_eq!(cell(&s, "A6"), Value::Number(27.));
    assert_eq!(cell(&s, "A7"), Value::text("from-file"));
    assert_eq!(cell(&s, "A8"), Value::text("from-file"));
    assert_eq!(cell(&s, "A9"), Value::Number(438.));
    // Reconfiguring classes alone revokes the separate file grant.
    s.execute("vba.com", json!({"progIds":["GridCraft.ProtocolFixture"]})).unwrap();
    s.execute("vba.saveModule",json!({"name":"Denied46","source":format!("Sub Main()\nOn Error Resume Next\nDim o As Object\nSet o=GetObject(\"{}\")\nRange(\"B1\").Value=Err.Number\nEnd Sub",path.to_string_lossy())})).unwrap();
    s.execute("vba.run", json!({"name":"Denied46.Main"})).unwrap();
    assert_eq!(cell(&s, "B1"), Value::Number(70.));
    s.execute("vba.com", json!({"progIds":[]})).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_vba_com_protocol_permissions_aliases_persistence_errors_and_reset => ["GRIDCRAFT_TEST_COM_BROKER"],
        live_v46_dynamic_calls_getobject_and_file_grants => ["GRIDCRAFT_TEST_COM_BROKER"],
    );
}
