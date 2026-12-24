use super::*;
fn ready(code: &str) -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s.execute("vba.saveModule", json!({"name":"Cells56","source":code})).unwrap();
    s
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Cells56.{name}")})).unwrap();
}
fn val(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}

fn live_notes_links_validation_xlsm() {
    let mut s = ready(
        r#"Option Explicit
Public Sub Exemplo()
    Dim nota As Comment
    Dim link As Hyperlink
    Set nota = Range("A1").AddComment("Pedido")
    nota.Text Text:="Pago"
    nota.Visible = True
    Set link = ActiveSheet.Hyperlinks.Add(Anchor:=Range("B1"), Address:="https://example.org", ScreenTip:="Abrir", TextToDisplay:="Site")
    With Range("C2:C5").Validation
        .Add Type:=xlValidateList, Formula1:="Pago,Pendente"
        .IgnoreBlank = False
        .InCellDropdown = True
        .InputTitle = "Pagamento"
        .InputMessage = "Escolha o status"
        .ShowInput = True
        .ShowError = False
    End With
    Range("D1").Value = ActiveSheet.Comments(1).Text
    Range("D2").Value = Range("B1").Hyperlinks(1).Address
    Range("D3").Value = Range("C2").Validation.Formula1
    Range("D4").Value = Range("C3").Validation.ShowError
End Sub"#,
    );
    run(&mut s, "Exemplo");
    assert_eq!(val(&s, "D1"), Value::text("Pago"));
    assert_eq!(val(&s, "D2"), Value::text("https://example.org"));
    assert_eq!(val(&s, "D3"), Value::text("Pago,Pendente"));
    assert_eq!(val(&s, "D4"), Value::Bool(false));
    let wb = &s.doc().unwrap().wb;
    let bytes = gridcraft_xlsx::write_xlsx_as(wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sh = reopened.active().unwrap();
    assert!(reopened.vba_project.is_some());
    let note = &sh.comments[&CellRef::new(0, 0)];
    assert_eq!(note.text, "Pago");
    assert!(note.visible && !note.threaded);
    let link = &sh.hyperlinks[&CellRef::new(0, 1)];
    assert_eq!(link.target, "https://example.org");
    assert_eq!(link.tooltip.as_deref(), Some("Abrir"));
    assert_eq!(sh.value(CellRef::new(0, 1)), Value::text("Site"));
    let rule = &sh.validations[0];
    assert_eq!(rule.input_title, "Pagamento");
    assert!(!rule.show_error && !rule.allow_blank);
    assert_eq!(rule.f1, "\"Pago,Pendente\"");
}

fn live_collections_checkpoint_and_clear() {
    let mut s = ready(
        r#"Option Explicit
Private saved As Comment
Public Sub Criar()
 Set saved = Range("A1").AddComment("Um")
 Range("A2").AddComment "Dois"
 ActiveSheet.Hyperlinks.Add Range("C1"), "", "Sheet1!A1", "Ver", "Ir"
End Sub
Public Sub Ler()
 Dim n As Comment
 Dim h As Hyperlink
 Dim t As String
 saved.Text "Novo"
 For Each n In ActiveSheet.Comments
    t = t & n.Text
 Next n
 Range("D1").Value = t
 Range("D2").Value = ActiveSheet.Comments.Count
 For Each h In ActiveSheet.Hyperlinks
    Range("D3").Value = h.SubAddress
 Next h
 Range("A1:A2").ClearComments
 Range("C1").Hyperlinks.Delete
End Sub"#,
    );
    run(&mut s, "Criar");
    run(&mut s, "Ler");
    assert_eq!(val(&s, "D1"), Value::text("NovoDois"));
    assert_eq!(val(&s, "D2"), Value::Number(2.0));
    assert_eq!(val(&s, "D3"), Value::text("Sheet1!A1"));
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(sh.comments.is_empty() && sh.hyperlinks.is_empty());
    assert_eq!(val(&s, "C1"), Value::text("Ir"));
}

fn live_modify_rule_partial_delete_and_undo() {
    let mut s = ready(
        r#"Sub Alterar()
 With Range("C2:C5").Validation
 .Add xlValidateWholeNumber, xlValidAlertStop, xlBetween, 1, 10
 .Modify Formula2:=25
 .ErrorTitle = "Limite"
 .ErrorMessage = "Valor invalido"
 End With
 Range("C3").Validation.Delete
 Range("D1").Value = Range("C2").Validation.Formula2
 Range("D2").Value = Range("C4").Validation.ErrorTitle
End Sub"#,
    );
    run(&mut s, "Alterar");
    assert_eq!(val(&s, "D1"), Value::text("25"));
    assert_eq!(val(&s, "D2"), Value::text("Limite"));
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(!sh.validations.iter().flat_map(|v| &v.ranges).any(|r| r.contains(CellRef::new(2, 2))));
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().validations.is_empty());
}

fn live_protection_and_rollback() {
    let mut s = ready(
        r#"Sub Falhar()
 Range("A1").AddComment "Nao salvar"
 Range("B2").Validation.Add xlValidateList, , , "A,B"
 Range("B2").Validation.Add xlValidateList, , , "C,D"
End Sub
Sub Protegida()
 Range("A1").AddComment "Bloqueada"
End Sub"#,
    );
    assert!(s.execute("vba.run", json!({"name":"Cells56.Falhar"})).is_err());
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(sh.comments.is_empty() && sh.validations.is_empty());
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Cells56.Protegida"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().comments.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_notes_links_validation_xlsm => [],
        live_collections_checkpoint_and_clear => [],
        live_modify_rule_partial_delete_and_undo => [],
        live_protection_and_rollback => [],
    );
}
