//! Original regression inputs, MIT OR Apache-2.0; no external workbooks.
use super::*;
use gridcraft_model::{CfRule, CfValueKind, Color, ShapeKind};
fn ready(source: &str) -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Advanced58","source":source})).unwrap();
    s
}
fn run(s: &mut Session, n: &str) {
    s.execute("vba.run", json!({"name":format!("Advanced58.{n}")})).unwrap();
}
fn value(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn live_advanced_demo_roundtrip_and_shapes() {
    let mut s = ready(include_str!("../../../../../../validation/v58/Advanced58.bas"));
    run(&mut s, "Exemplo");
    let wb = &s.doc().unwrap().wb;
    let sh = wb.active().unwrap();
    assert_eq!(sh.cond_formats.len(), 6);
    assert!(sh.cond_formats.iter().any(|r| matches!(&r.rule, CfRule::Top10 { rank: 3, .. })));
    assert!(
        sh.cond_formats
            .iter()
            .any(|r| matches!(&r.rule, CfRule::DataBar { min: CfValueKind::Number(0.0), max: CfValueKind::Number(100.0), gradient: false, .. }))
    );
    assert!(sh.shapes.iter().any(|v| v.text == "GridCraft VBA v58" && v.kind == ShapeKind::TextBox));
    let data = gridcraft_xlsx::write_xlsx_as(wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (opened, _) = gridcraft_xlsx::read_xlsx(&data).unwrap();
    assert_eq!(opened.active().unwrap().cond_formats, sh.cond_formats);
    assert_eq!(opened.active().unwrap().shapes[0].text, sh.shapes[0].text);
    assert_eq!(opened.active().unwrap().shapes[0].fill, sh.shapes[0].fill);
}
fn live_advanced_checkpoint_children_and_types() {
    let mut s = ready(
        r#"Option Explicit
Private rule As ColorScale
Private mid As ColorScaleCriterion
Private color As FormatColor
Private edge As Border
Sub Create()
 Dim f As Top10
 Set rule = Range("A1:A9").FormatConditions.AddColorScale(3)
 Set mid = rule.ColorScaleCriteria(2)
 Set color = mid.FormatColor
 Set f = Range("B1:B9").FormatConditions.AddTop10
 Set edge = f.Borders(xlEdgeBottom)
 Range("H1").Value = TypeName(rule)
 Range("H2").Value = TypeName(f)
End Sub
Sub Edit()
 Dim c As Object
 Dim total As Long
 mid.Type = xlConditionValueNumber
 mid.Value = 42.5
 color.Color = RGB(1, 2, 3)
 edge.LineStyle = xlDash
 edge.Weight = xlMedium
 For Each c In rule.ColorScaleCriteria
  total = total + 1
 Next c
 Range("H3").Value = total
 Range("H4").Value = mid.Value
End Sub"#,
    );
    run(&mut s, "Create");
    run(&mut s, "Edit");
    assert_eq!(value(&s, "H1"), Value::text("ColorScale"));
    assert_eq!(value(&s, "H2"), Value::text("Top10"));
    assert_eq!(value(&s, "H3"), Value::Number(3.0));
    assert_eq!(value(&s, "H4"), Value::Number(42.5));
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert!(
        sh.cond_formats
            .iter()
            .any(|r| matches!(&r.rule,CfRule::ColorScale{stops} if stops[1].0==CfValueKind::Number(42.5)&&stops[1].1==Color::rgb(1,2,3)))
    );
    assert!(
        sh.cond_formats
            .iter()
            .any(|r| matches!(&r.rule,CfRule::Top10{style,..} if style.borders.bottom.style==gridcraft_model::BorderStyle::MediumDashed))
    );
}
fn live_advanced_errors_do_not_corrupt_rules() {
    let mut s = ready(
        r#"Sub Main()
 Dim t As Top10
 Dim cs As ColorScale
 Set t = Range("A1:A9").FormatConditions.AddTop10
 t.Rank = 150
 On Error Resume Next
 t.Percent = True
 Range("H1").Value = Err.Number
 Err.Clear
 Set cs = Range("B1:B9").FormatConditions.AddColorScale(4)
 Range("H2").Value = Err.Number
 Err.Clear
 t.Rank = 0
 Range("H3").Value = Err.Number
End Sub"#,
    );
    run(&mut s, "Main");
    for a in ["H1", "H2", "H3"] {
        assert_eq!(value(&s, a), Value::Number(1004.0));
    }
    let rules = &s.doc().unwrap().wb.active().unwrap().cond_formats;
    assert_eq!(rules.len(), 1);
    assert!(matches!(rules[0].rule, CfRule::Top10 { rank: 150, percent: false, .. }));
}
fn live_advanced_average_unique_icons_and_priorities() {
    let mut s = ready(
        r#"Sub Main()
 Dim a As AboveAverage
 Dim u As UniqueValues
 Dim i As IconSetCondition
 Set a = Range("A1:A5").FormatConditions.AddAboveAverage
 a.AboveBelow = xlBelowStdDev
 a.NumStdDev = 2
 a.Interior.Color = RGB(20, 40, 60)
 Set u = Range("B1:B5").FormatConditions.AddUniqueValues
 u.DupeUnique = xlUnique
 u.Font.Italic = True
 Set i = Range("C1:C5").FormatConditions.AddIconSetCondition
 i.ShowIconOnly = True
 i.ReverseOrder = True
 i.IconCriteria(2).Type = xlConditionValueNumber
 i.IconCriteria(2).Value = 20
 a.SetFirstPriority
 Range("H1").Value = a.Priority
 Range("H2").Value = i.IconCriteria.Count
End Sub"#,
    );
    run(&mut s, "Main");
    assert_eq!(value(&s, "H1"), Value::Number(1.0));
    assert_eq!(value(&s, "H2"), Value::Number(3.0));
    let rules = &s.doc().unwrap().wb.active().unwrap().cond_formats;
    assert!(matches!(rules[0].rule, CfRule::AboveAverage { below: true, std_dev: 2, .. }));
    assert!(rules.iter().any(|r| matches!(&r.rule,CfRule::Unique{style} if style.font.italic)));
    assert!(
        rules
            .iter()
            .any(|r| matches!(&r.rule,CfRule::IconSet{show_value:false,reverse:true,thresholds,..} if thresholds[1]==CfValueKind::Number(20.0)))
    );
}
fn live_shapes_checkpoint_deleted_reference_and_undo() {
    let mut s = ready(
        r#"Private kept As Shape
Private ink As ColorFormat
Sub Create()
 Set kept = ActiveSheet.Shapes.AddShape(msoShapeRectangle, 15, 25, 120, 50)
 Set ink = kept.Fill.ForeColor
End Sub
Sub Edit()
 kept.TextFrame.Characters.Text = "original"
 ink.RGB = RGB(11, 22, 33)
 kept.Width = 200
 Range("H1").Value = ActiveSheet.Shapes.Count
 Range("H2").Value = kept.Width
End Sub
Sub Remove()
 Dim newer As Shape
 kept.Delete
 Set newer = ActiveSheet.Shapes.AddShape(msoShapeOval, 0, 0, 40, 40)
 On Error Resume Next
 ink.RGB = RGB(99, 88, 77)
 Range("H3").Value = Err.Number
End Sub"#,
    );
    run(&mut s, "Create");
    let uid = s.doc().unwrap().wb.active().unwrap().shapes[0].uid.get();
    run(&mut s, "Edit");
    assert_eq!(value(&s, "H1"), Value::Number(1.0));
    assert_eq!(value(&s, "H2"), Value::Number(200.0));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().shapes[0].fill, Color::rgb(11, 22, 33));
    run(&mut s, "Remove");
    assert_eq!(value(&s, "H3"), Value::Number(1004.0));
    assert_ne!(s.doc().unwrap().wb.active().unwrap().shapes[0].uid.get(), uid);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().shapes[0].uid.get(), uid);
}
fn live_new_objects_protection_and_rollback() {
    let mut s = ready(
        r#"Sub Fail()
 Dim f As Top10
 Dim shape As Shape
 Set f = Range("A1:A3").FormatConditions.AddTop10
 Set shape = ActiveSheet.Shapes.AddShape(msoShapeRectangle,0,0,40,40)
 Err.Raise 5
End Sub
Sub Protected()
 Dim shape As Shape
 Set shape = ActiveSheet.Shapes.AddShape(msoShapeRectangle,0,0,40,40)
End Sub"#,
    );
    assert!(s.execute("vba.run", json!({"name":"Advanced58.Fail"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().shapes.is_empty());
    assert!(s.doc().unwrap().wb.active().unwrap().cond_formats.is_empty());
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Advanced58.Protected"})).is_err());
    assert!(s.doc().unwrap().wb.active().unwrap().shapes.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_advanced_demo_roundtrip_and_shapes => [],
        live_advanced_checkpoint_children_and_types => [],
        live_advanced_errors_do_not_corrupt_rules => [],
        live_advanced_average_unique_icons_and_priorities => [],
        live_shapes_checkpoint_deleted_reference_and_undo => [],
        live_new_objects_protection_and_rollback => [],
    );
}
