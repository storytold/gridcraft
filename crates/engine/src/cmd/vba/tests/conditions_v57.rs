use super::*;
use gridcraft_model::{CfRule, Color, PatternType};
fn ready(source: &str) -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Conditions57","source":source})).unwrap();
    s
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Conditions57.{name}")})).unwrap();
}
fn val(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn live_conditions_demo_repeated_and_xlsm_roundtrip() {
    let source = include_str!("../../../../../../validation/v57/Conditions57.bas");
    let mut s = ready(source);
    run(&mut s, "Exemplo");
    run(&mut s, "Exemplo");
    assert_eq!(val(&s, "E1"), Value::Number(2.0));
    assert_eq!(val(&s, "E2"), Value::Number(1.0));
    assert_eq!(val(&s, "E3"), Value::text("$A$2:$A$6"));
    let wb = &s.doc().unwrap().wb;
    let mut cf = crate::cf::CfCache::new();
    assert!(cf.look(wb, 0, CellRef::parse("A3").unwrap()).is_none());
    let look = cf.look(wb, 0, CellRef::parse("A4").unwrap()).unwrap();
    assert_eq!(look.style.as_ref().unwrap().fill.fg, Color::rgb(198, 239, 206));
    assert!(look.style.as_ref().unwrap().font.bold);
    let bytes = gridcraft_xlsx::write_xlsx_as(wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert!(reopened.vba_project.is_some());
    assert_eq!(reopened.active().unwrap().cond_formats, wb.active().unwrap().cond_formats);
    assert_ne!(reopened.active().unwrap().cond_formats[0].uid.get(), wb.active().unwrap().cond_formats[0].uid.get());
}

fn live_condition_and_nested_font_checkpoint_identity_after_reorder_and_delete() {
    let mut s = ready(
        r#"Option Explicit
Private saved As FormatCondition
Private savedFont As Font
Private conditions As FormatConditions
Sub Create()
 Set conditions = Range("A1:A4").FormatConditions
 Set saved = conditions.Add(xlCellValue, xlGreater, 10)
 Set savedFont = saved.Font
End Sub
Sub Reorder()
 Dim another As FormatCondition
 Dim item As FormatCondition
 Dim total As Long
 Set another = conditions.Add(xlExpression, , "=A1<0")
 savedFont.Bold = True
 saved.SetFirstPriority
 another.SetFirstPriority
 saved.Priority = 1
 saved.Modify Type:=xlCellValue, Operator:=xlLess, Formula1:=25
 For Each item In conditions
  total = total + 1
 Next item
 Range("D1").Value = total
 Range("D2").Value = saved.Priority
 Range("D3").Value = conditions.Item(1).Formula1
 another.Delete
 Range("D4").Value = saved.Font.Bold
 Set item = Range("A2").FormatConditions(1)
 Range("D8").Value = (saved Is item)
End Sub
Sub Expire()
 saved.Delete
 conditions.Add xlCellValue, xlGreater, 99
 On Error Resume Next
 savedFont.Bold = False
 Range("D5").Value = Err.Number
 Err.Clear
 Range("D6").Value = saved.Type
 Range("D7").Value = Err.Number
End Sub"#,
    );
    run(&mut s, "Create");
    run(&mut s, "Reorder");
    assert_eq!(val(&s, "D1"), Value::Number(2.0));
    assert_eq!(val(&s, "D2"), Value::Number(1.0));
    assert_eq!(val(&s, "D3"), Value::text("25"));
    assert_eq!(val(&s, "D4"), Value::Bool(true));
    assert_eq!(val(&s, "D8"), Value::Bool(true));
    run(&mut s, "Expire");
    assert_eq!(val(&s, "D5"), Value::Number(1004.0));
    assert_eq!(val(&s, "D7"), Value::Number(1004.0));
    assert!(!s.doc().unwrap().wb.active().unwrap().cond_formats[0].rule.style().unwrap().font.bold);
}

fn live_condition_partial_delete_rebases_and_applies_to_keeps_identity() {
    let mut s = ready(
        r#"Sub Main()
 Dim f As FormatCondition
 Set f = Range("A1:A5").FormatConditions.Add(xlExpression, , "=B1>0")
 Range("A1:A2").FormatConditions.Delete
 Range("D1").Value = "formula:" & f.Formula1
 Range("D2").Value = Range("A1").FormatConditions.Count
 Range("A4").FormatConditions.Delete
 Range("D3").Value = f.AppliesTo.Areas.Count
 f.ModifyAppliesToRange Range("C2:C6")
 f.Font.Italic = True
 Range("D4").Value = f.AppliesTo.Address
 Range("D5").Value = Range("A3:A5").FormatConditions.Count
 Range("D6").Value = Range("C3").FormatConditions(1).Font.Italic
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(val(&s, "D1"), Value::text("formula:=B3>0"));
    assert_eq!(val(&s, "D2"), Value::Number(0.0));
    assert_eq!(val(&s, "D3"), Value::Number(2.0));
    assert_eq!(val(&s, "D4"), Value::text("$C$2:$C$6"));
    assert_eq!(val(&s, "D5"), Value::Number(0.0));
    assert_eq!(val(&s, "D6"), Value::Bool(true));
}

fn live_conditions_reject_invalid_arguments_and_preserve_ignored_arguments() {
    let mut s = ready(
        r#"Sub Main()
 Dim f As FormatCondition
 Set f = Range("A1").FormatConditions.Add(Type:=xlExpression, Operator:="ignored", Formula1:="=A1>0", Formula2:=Null)
 On Error Resume Next
 f.Priority = 0
 Range("D1").Value = Err.Number
 Err.Clear
 f.Modify xlCellValue, xlBetween, 1
 Range("D2").Value = Err.Number
 Err.Clear
 f.Modify xlExpression, , "=SUM("
 Range("D3").Value = Err.Number
 Err.Clear
 Range("A1").FormatConditions.Add 99, , "=TRUE"
 Range("D4").Value = Err.Number
 Err.Clear
 Set f = Range("A1").FormatConditions(0)
 Range("D5").Value = Err.Number
 Err.Clear
 ActiveSheet.Range("A1").FormatConditions.Add Type:=xlCellValue, Unknown:=1
 Range("D6").Value = Err.Number
End Sub"#,
    );
    run(&mut s, "Main");
    for a in ["D1", "D2", "D3", "D4", "D5"] {
        assert_eq!(val(&s, a), Value::Number(1004.0), "{a}");
    }
    assert_eq!(val(&s, "D6"), Value::Number(448.0));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().cond_formats.len(), 1);
    assert!(matches!(&s.doc().unwrap().wb.active().unwrap().cond_formats[0].rule,CfRule::Expression{formula,..} if formula=="A1>0"));
}

fn live_conditions_protection_rollback_and_grouped_undo() {
    let mut s = ready(
        r#"Sub Fail()
 Range("A1").FormatConditions.Add xlCellValue, xlGreater, 10
 Range("Z1").Value = 25
 Range("A2").FormatConditions.Add xlExpression, , "=SUM("
End Sub
Sub Protected()
 Range("A1").FormatConditions.Add xlCellValue, xlGreater, 1
End Sub
Sub Good()
 With Range("A1:A5").FormatConditions.Add(xlCellValue, xlLessEqual, 100)
 .Font.Bold = True
 .Interior.ColorIndex = 6
 End With
End Sub"#,
    );
    assert!(s.execute("vba.run", json!({"name":"Conditions57.Fail"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().cond_formats.is_empty());
    assert_eq!(val(&s, "Z1"), Value::Empty);
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Conditions57.Protected"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().cond_formats.is_empty());
    s.execute("review.unprotectSheet", json!({})).unwrap();
    run(&mut s, "Good");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().cond_formats.len(), 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().cond_formats.is_empty());
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().cond_formats.len(), 1);
}

fn live_condition_false_font_overrides_lower_priority_and_survives_xlsm() {
    let mut s = ready(
        r#"Sub Main()
 Dim low As FormatCondition
 Dim high As FormatCondition
 Range("A1").Value = 10
 Set low = Range("A1").FormatConditions.Add(xlCellValue, xlGreater, 0)
 low.Font.Bold = True
 low.Font.Italic = True
 low.Font.Strikethrough = True
 low.Font.Underline = xlUnderlineStyleSingle
 Set high = Range("A1").FormatConditions.Add(xlExpression, , "=TRUE")
 high.StopIfTrue = False
 high.Font.Bold = False
 high.Font.Italic = False
 high.Font.Strikethrough = False
 high.Font.Underline = xlUnderlineStyleNone
End Sub"#,
    );
    run(&mut s, "Main");
    let wb = &s.doc().unwrap().wb;
    let mut cache = crate::cf::CfCache::new();
    let look = cache.look(wb, 0, CellRef::new(0, 0)).unwrap();
    let style = look.style.unwrap();
    assert!(!style.font.bold && !style.font.italic && !style.font.strike);
    assert!(style.dxf_stated.bold && style.dxf_stated.italic && style.dxf_stated.strike && style.dxf_stated.underline);
    let bytes = gridcraft_xlsx::write_xlsx(wb).unwrap();
    let (opened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(opened.active().unwrap().cond_formats, wb.active().unwrap().cond_formats);
}

fn live_condition_numeric_arguments_are_invariant_and_formats_can_change() {
    let mut s = ready(
        r#"Sub Main()
 Dim f As FormatCondition
 Set f = Range("A1:A4").FormatConditions.Add(xlCellValue, xlBetween, 1.5, 2.5)
 f.Interior.Color = RGB(12, 34, 56)
 f.Font.ColorIndex = 3
 f.Font.Underline = xlUnderlineStyleDouble
 f.NumberFormat = "0.00"
 Range("D1").Value = f.Formula1
 Range("D2").Value = f.Formula2
 Range("D3").Value = f.Interior.Color
 Range("D4").Value = f.Font.ColorIndex
 f.Modify xlExpression, , "=A1>0"
 Range("D5").Value = f.Type
 Range("D6").Value = f.StopIfTrue
 f.Interior.ColorIndex = xlColorIndexNone
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(val(&s, "D1"), Value::text("1.5"));
    assert_eq!(val(&s, "D2"), Value::text("2.5"));
    assert_eq!(val(&s, "D3"), Value::Number((12 + 34 * 256 + 56 * 65536) as f64));
    assert_eq!(val(&s, "D4"), Value::Number(3.0));
    assert_eq!(val(&s, "D5"), Value::Number(2.0));
    assert_eq!(val(&s, "D6"), Value::Bool(true));
    let st = s.doc().unwrap().wb.active().unwrap().cond_formats[0].rule.style().unwrap();
    assert_eq!(st.num_fmt.as_str(), "0.00");
    assert_eq!(st.fill.pattern, PatternType::None);
}

fn live_condition_native_reorder_and_copy_do_not_redirect_saved_reference() {
    let mut s = ready(
        r#"Private f As FormatCondition
Sub Create()
 Set f = Range("A1:A5").FormatConditions.Add(xlExpression, , "=B1>0")
 Range("A1:A5").FormatConditions.Add xlCellValue, xlGreater, 5
End Sub
Sub Read()
 f.Font.Bold = True
 Range("D1").Value = "formula:" & f.Formula1
End Sub"#,
    );
    run(&mut s, "Create");
    let before = s.doc().unwrap().wb.active().unwrap().cond_formats.clone();
    s.execute("home.manageRules", json!({"moveDown":0})).unwrap();
    // A native range copy creates independent identities for its new conditional rules.
    s.execute("edit.copy", json!({"range":"A1:A5"})).unwrap();
    s.execute("edit.paste", json!({"at":"C1"})).unwrap();
    run(&mut s, "Read");
    assert_eq!(val(&s, "D1"), Value::text("formula:=B1>0"));
    let rules = &s.doc().unwrap().wb.active().unwrap().cond_formats;
    assert!(rules.iter().find(|c| c.uid.get() == before[1].uid.get()).unwrap().rule.style().unwrap().font.bold);
    let mut ids = std::collections::BTreeSet::new();
    assert!(rules.iter().all(|c| ids.insert(c.uid.get())));
}

fn live_condition_references_follow_sheet_moves_and_stay_in_their_workbook() {
    let mut s = ready(
        r#"Private f As FormatCondition
Sub Create()
 Set f = Range("A1:A5").FormatConditions.Add(xlCellValue, xlGreater, 7)
 Worksheets.Add
End Sub
Sub Move()
 Worksheets(1).Move After:=Worksheets(2)
 f.Font.Italic = True
 Range("D1").Value = "formula:" & f.Formula1
End Sub
Sub NewBook()
 Dim w As Workbook
 Set w = Workbooks.Add
 With w.Worksheets(1).Range("A1").FormatConditions.Add(xlExpression, , "=TRUE")
 .Font.Bold = True
 End With
 f.Font.Color = RGB(1, 2, 3)
End Sub"#,
    );
    run(&mut s, "Create");
    run(&mut s, "Move");
    let native_id = s.doc().unwrap().wb.sheets.iter().flat_map(|sh| &sh.cond_formats).next().unwrap().uid.get();
    run(&mut s, "NewBook");
    let rules: Vec<_> = s.documents().iter().flat_map(|d| d.wb.sheets.iter().flat_map(|sh| &sh.cond_formats)).collect();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules.iter().find(|r| r.uid.get() == native_id).unwrap().rule.style().unwrap().font.color, Color::rgb(1, 2, 3));
    assert_eq!(rules.iter().filter(|r| r.rule.style().unwrap().font.bold).count(), 1);
}

fn live_existing_advanced_rules_are_counted_without_lossy_modify() {
    let mut s = ready(
        r#"Sub Main()
 Dim f As FormatCondition
 Set f = Range("A1").FormatConditions(1)
 Range("D1").Value = f.Type
 Range("D2").Value = Range("A1:A5").FormatConditions.Count
 On Error Resume Next
 f.Modify xlCellValue, xlGreater, 1
 Range("D3").Value = Err.Number
 Err.Clear
 f.Font.Bold = True
 Range("D4").Value = Err.Number
End Sub"#,
    );
    s.execute("home.conditionalFormat", json!({"range":"A1:A5","rule":{"type":"dataBar","color":"#123456"}})).unwrap();
    let before = s.doc().unwrap().wb.active().unwrap().cond_formats.clone();
    run(&mut s, "Main");
    assert_eq!(val(&s, "D1"), Value::Number(4.0));
    assert_eq!(val(&s, "D2"), Value::Number(1.0));
    assert_eq!(val(&s, "D3"), Value::Number(1004.0));
    assert_eq!(val(&s, "D4"), Value::Number(438.0));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().cond_formats, before);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_conditions_demo_repeated_and_xlsm_roundtrip => [],
        live_condition_and_nested_font_checkpoint_identity_after_reorder_and_delete => [],
        live_condition_partial_delete_rebases_and_applies_to_keeps_identity => [],
        live_conditions_reject_invalid_arguments_and_preserve_ignored_arguments => [],
        live_conditions_protection_rollback_and_grouped_undo => [],
        live_condition_false_font_overrides_lower_priority_and_survives_xlsm => [],
        live_condition_numeric_arguments_are_invariant_and_formats_can_change => [],
        live_condition_native_reorder_and_copy_do_not_redirect_saved_reference => [],
        live_condition_references_follow_sheet_moves_and_stay_in_their_workbook => [],
        live_existing_advanced_rules_are_counted_without_lossy_modify => [],
    );
}
