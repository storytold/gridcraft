use super::*;
fn start_session() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s
}
fn cell(s: &Session, at: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap())
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Database.{name}")})).unwrap();
}
fn module(s: &mut Session, source: &str) {
    let r = s.execute("vba.saveModule", json!({"name":"Database","source":source})).unwrap();
    assert!(r.get("compileError").is_none(), "{r}");
}
#[test]
fn database_authorization_is_native_explicit_nonrecordable_and_document_scoped() {
    let mut s = session();
    assert!(s.execute("vba.database", json!({})).is_err());
    assert!(s.execute("vba.database", json!({"path":":memory:","writable":"yes"})).is_err());
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["configured"], false);
    s.execute("vba.database", json!({"path":":memory:","writable":true})).unwrap();
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["configured"], true);
    assert!(crate::record::NOT_RECORDED.contains(&"vba.database"));
    assert!(matches!(
        crate::macros::policy::macro_policy("vba.database", &json!({"path":":memory:"}), Trust::Local),
        crate::macros::policy::Policy::Deny(_)
    ));
    s.new_workbook();
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["configured"], false);
    s.close_document(1);
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["configured"], true);
    s.execute("vba.database", json!({"path":null})).unwrap();
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["configured"], false);
}
fn live_vba_ado_crud_parameters_byref_records_getrows_and_listbox() {
    let mut s = start_session();
    s.execute("vba.database", json!({"path":":memory:","writable":true})).unwrap();
    s.execute(
        "vba.importForm",
        json!({"source":"VERSION 5.00\nBegin VB.UserForm Results\n Begin MSForms.ListBox Rows\n ColumnCount = 2\n End\nEnd\n"}),
    )
    .unwrap();
    module(
        &mut s,
        r#"Option Explicit
Private cn As ADODB.Connection
Private saved As ADODB.Recordset
Public Sub Setup()
 Set cn = New ADODB.Connection
 cn.Open ConnectionString:="Provider=GridCraft.SQLite"
 cn.Execute "CREATE TABLE products(id INTEGER PRIMARY KEY, name TEXT)"
 Dim cmd As ADODB.Command, p As ADODB.Parameter, n As Long
 Set cmd = CreateObject("ADODB.Command")
 Set cmd.ActiveConnection = cn
 cmd.CommandText = "INSERT INTO products VALUES(@id,@name)"
 Set p = cmd.CreateParameter(Name:="id", Type:=adInteger, Value:=1)
 cmd.Parameters.Append p
 cmd.Parameters.Append cmd.CreateParameter("name", adVarWChar, adParamInput, 64, "Livro d'água")
 cmd.Execute RecordsAffected:=n, Options:=adExecuteNoRecords
 Range("A1").Value = n
 cmd.Parameters("id").Value = 2
 cmd.Parameters("name").Value = "Segundo"
 cmd.Execute n
 Range("B1").Value = n
 Set saved = New ADODB.Recordset
 saved.Open "SELECT * FROM products ORDER BY id",cn,adOpenStatic,adLockReadOnly
 Range("C1").Value = saved.RecordCount
 Range("D1").Value = saved.Fields("name").Value
 Range("E1").Value = TypeName(saved)
End Sub
Public Sub ResumeRead()
 Dim alias As Object, f As Object, a As Variant
 Set alias = saved
 Range("A2").Value = alias Is saved
 saved.MoveNext
 Range("B2").Value = saved("name")
 saved.MoveFirst
 a = saved.GetRows
 Range("C2").Value = a(0,1)
 Range("D2").Value = a(1,0)
 Range("E2").Value = saved.EOF
 Load Results
 Results.Rows.Column = a
 Results.Show vbModeless
 Range("F2").Value = Results.Rows.List(1,1)
 Set f = cn.OpenSchema(adSchemaTables)
 Range("G2").Value = f("TABLE_NAME")
End Sub
Public Sub UpdateDelete()
 Dim n As Long
 cn.BeginTrans
 cn.Execute "UPDATE products SET name='temporario' WHERE id=1",n
 cn.RollbackTrans
 Set saved=cn.Execute("SELECT name FROM products WHERE id=1")
 Range("A3").Value = saved(0)
 cn.Execute "DELETE FROM products WHERE id=2",n,adExecuteNoRecords
 Range("B3").Value = n
 Set saved=cn.Execute("SELECT * FROM products")
 saved.MoveNext
 Range("C3").Value = saved.EOF
End Sub
"#,
    );
    run(&mut s, "Setup");
    assert_eq!(cell(&s, "A1"), Value::Number(1.));
    assert_eq!(cell(&s, "B1"), Value::Number(1.));
    assert_eq!(cell(&s, "C1"), Value::Number(2.));
    assert_eq!(cell(&s, "D1"), Value::text("Livro d'água"));
    assert_eq!(cell(&s, "E1"), Value::text("Recordset"));
    run(&mut s, "ResumeRead");
    assert_eq!(cell(&s, "A2"), Value::Bool(true));
    assert_eq!(cell(&s, "B2"), Value::text("Segundo"));
    assert_eq!(cell(&s, "C2"), Value::Number(2.));
    assert_eq!(cell(&s, "D2"), Value::text("Livro d'água"));
    assert_eq!(cell(&s, "E2"), Value::Bool(true));
    assert_eq!(cell(&s, "F2"), Value::text("Segundo"));
    assert_eq!(cell(&s, "G2"), Value::text("products"));
    run(&mut s, "UpdateDelete");
    assert_eq!(cell(&s, "A3"), Value::text("Livro d'água"));
    assert_eq!(cell(&s, "B3"), Value::Number(1.));
    assert_eq!(cell(&s, "C3"), Value::Bool(true));
    s.execute("vba.reset", json!({})).unwrap();
    assert_eq!(s.execute("vba.databaseStatus", json!({})).unwrap()["objects"], 0);
}
fn live_vba_ado_file_commit_failure_rollback_cancel_readonly_and_revoke() {
    let dir = std::env::temp_dir().join(format!("gridcraft-v7-ado-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("synthetic.sqlite");
    let mut s = start_session();
    s.execute("vba.database", json!({"path":path,"writable":true,"create":true})).unwrap();
    module(
        &mut s,
        r#"Private cn As Object
Public Sub Setup()
 Set cn=CreateObject("ADODB.Connection")
 cn.Open
 cn.Execute "CREATE TABLE t(id INTEGER)"
 cn.Execute "INSERT INTO t VALUES(1)"
 Range("A1").Value=1
End Sub
Public Sub Fail()
 cn.BeginTrans
 cn.Execute "INSERT INTO t VALUES(2)"
 Range("B1").Value=2
 Err.Raise 5
End Sub
Public Sub CommittedFail()
 cn.BeginTrans
 cn.Execute "INSERT INTO t VALUES(3)"
 cn.CommitTrans
 Err.Raise 5
End Sub
Public Sub CountRows()
 Dim r As Object
 Set r=cn.Execute("SELECT count(*) FROM t")
 Range("C1").Value=r(0)
End Sub
Public Sub Wait()
 cn.BeginTrans
 cn.Execute "INSERT INTO t VALUES(4)"
 Gate.Show
End Sub
Public Sub Reopen()
 Set cn=New ADODB.Connection
 cn.Open
End Sub
Public Sub DeniedWrite()
 On Error Resume Next
 cn.Execute "INSERT INTO t VALUES(5)"
 Range("D1").Value = (Err.Number <> 0)
 Err.Clear
 Range("E1").Value = cn.Errors.Count
End Sub
"#,
    );
    s.execute("vba.importForm", json!({"source":"VERSION 5.00\nBegin VB.UserForm Gate\n Caption = \"Transaction pending\"\nEnd\n"})).unwrap();
    run(&mut s, "Setup");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
    assert!(s.execute("vba.run", json!({"name":"Database.Fail"})).is_err());
    assert_eq!(cell(&s, "B1"), Value::Empty);
    run(&mut s, "CountRows");
    assert_eq!(cell(&s, "C1"), Value::Number(1.));
    assert!(s.execute("vba.run", json!({"name":"Database.CommittedFail"})).is_err());
    run(&mut s, "CountRows");
    assert_eq!(cell(&s, "C1"), Value::Number(2.));
    s.execute("vba.start", json!({"name":"Database.Wait"})).unwrap();
    pump_vba(&mut s, true);
    s.execute("vba.cancel", json!({})).unwrap();
    run(&mut s, "CountRows");
    assert_eq!(cell(&s, "C1"), Value::Number(2.));
    s.execute("vba.database", json!({"path":path,"writable":false})).unwrap();
    run(&mut s, "Reopen");
    run(&mut s, "DeniedWrite");
    assert_eq!(cell(&s, "D1"), Value::Bool(true));
    assert_eq!(cell(&s, "E1"), Value::Number(1.));
    run(&mut s, "CountRows");
    assert_eq!(cell(&s, "C1"), Value::Number(2.));
    s.execute("vba.database", json!({"path":null})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Database.Reopen"})).is_err());
    assert_eq!(rusqlite::Connection::open(&path).unwrap().query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
    drop(s);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_vba_ado_crud_parameters_byref_records_getrows_and_listbox => [],
        live_vba_ado_file_commit_failure_rollback_cancel_readonly_and_revoke => [],
    );
}
