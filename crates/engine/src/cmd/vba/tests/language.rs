use super::*;
fn live_v25_currency_preserves_cents_between_requests_and_overflow_rolls_back() {
    let mut s = prepared();
    let source = r#"
Private total As Currency
Private large As Currency
Sub Init()
 total=0.1@
 large=922337203685477.5806@
End Sub
Sub Tick()
 total=total+0.2@
 Range("A1").Value=total
 Range("A2").Value=CStr(total)
 Range("A3").Value=TypeName(total)
 Range("A4").Value=CStr(large)
End Sub
Sub Fail()
 total=99@
 Range("B1").Value=99@
 large=large+1@
End Sub
Sub InspectSaved()
 Range("C1").Value=CStr(total)
End Sub
"#;
    s.execute("cell.set", json!({"cell":"D1","input":"=A1*10"})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Money","source":source})).unwrap();
    for name in ["Init", "Tick", "Tick"] {
        s.execute("vba.run", json!({"name":format!("Money.{name}")})).unwrap();
    }
    assert_eq!(cell(&s, "A1"), Value::Number(0.5));
    assert_eq!(cell(&s, "A2"), Value::text("0.5"));
    assert_eq!(cell(&s, "A3"), Value::text("Currency"));
    assert_eq!(cell(&s, "A4"), Value::text("922337203685477.5806"));
    assert_eq!(cell(&s, "D1"), Value::Number(5.));
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Money.Fail"})).is_err());
    assert_eq!(s.vba.runtime, state);
    assert_eq!(cell(&s, "B1"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(0.3));
    s.execute("vba.run", json!({"name":"Money.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "C1"), Value::text("0.5"));
}
const DEMO: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/LanguageDemo.bas"));
fn prepared() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s
}
fn cell(s: &Session, at: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap())
}
fn live_vba_types_gosub_resume_update_cells_and_undo_as_one_action() {
    let mut s = prepared();
    s.execute("vba.saveModule", json!({"name":"Pedidos","source":DEMO})).unwrap();
    s.execute("vba.run", json!({"name":"Pedidos.DemonstrarLinguagem"})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::text("Madeira"));
    assert_eq!(cell(&s, "B1"), Value::Number(3.));
    assert_eq!(cell(&s, "C1"), Value::Number(9.));
    assert_eq!(cell(&s, "D1"), Value::Number(6.25));
    s.execute("edit.undo", json!({})).unwrap();
    for c in ["A1", "B1", "C1", "D1"] {
        assert_eq!(cell(&s, c), Value::Empty);
    }
}
fn live_vba_records_survive_requests_and_type_errors_roll_back_cells_and_state() {
    let mut s = prepared();
    let source = "Private Type Item\nCount As Long\nEnd Type\nPrivate saved As Item\nSub Init()\nsaved.Count=3\nEnd Sub\nSub Tick()\nsaved.Count=saved.Count+1\nRange(\"A1\").Value=saved.Count\nEnd Sub\nSub Fail()\nsaved.Count=99\nRange(\"B1\").Value=99\nDim n As Item\nDim invalid As Long\ninvalid=n\nEnd Sub";
    s.execute("vba.saveModule", json!({"name":"Stateful","source":source})).unwrap();
    for name in ["Init", "Tick", "Tick"] {
        s.execute("vba.run", json!({"name":format!("Stateful.{name}")})).unwrap();
    }
    assert_eq!(cell(&s, "A1"), Value::Number(5.));
    assert!(s.execute("vba.run", json!({"name":"Stateful.Fail"})).is_err());
    assert_eq!(cell(&s, "B1"), Value::Empty);
    s.execute("vba.run", json!({"name":"Stateful.Tick"})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(6.));
    let uid = s.doc().unwrap().uid;
    assert_eq!(s.vba.runtime[&uid].1["version"], 22);
}

fn load_events(s: &mut Session) {
    for (name, kind, source) in [
        ("IProgress", "class", include_str!("../../../../../../examples/vba/events/IProgress.cls")),
        ("Progress", "class", include_str!("../../../../../../examples/vba/events/Progress.cls")),
        ("Audit", "class", include_str!("../../../../../../examples/vba/events/Audit.cls")),
        ("EventsDemo", "standard", include_str!("../../../../../../examples/vba/events/EventsDemo.bas")),
    ] {
        s.execute("vba.saveModule", json!({"name":name,"kind":kind,"source":source})).unwrap();
    }
}
fn live_events_interfaces_fixed_strings_persist_and_fail_atomically() {
    let mut s = prepared();
    load_events(&mut s);
    for (total, count) in [(3., 1.), (6., 2.)] {
        s.execute("vba.run", json!({"name":"EventsDemo.DemonstrarEventos"})).unwrap();
        for (at, value) in [
            ("A1", Value::Number(total)),
            ("B1", Value::Number(count)),
            ("C1", Value::Number(4.)),
            ("D1", Value::text("OK      ")),
            ("E1", Value::Bool(true)),
        ] {
            assert_eq!(cell(&s, at), value, "{at}");
        }
    }
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"EventsDemo.TestarRollback"})).is_err());
    assert_eq!(s.vba.runtime, state);
    assert_eq!(cell(&s, "B1"), Value::Number(2.));
    assert_eq!(cell(&s, "Z1"), Value::Empty);
    s.execute("vba.run", json!({"name":"EventsDemo.DemonstrarEventos"})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(9.));
    assert_eq!(cell(&s, "B1"), Value::Number(3.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(6.));
    assert_eq!(cell(&s, "B1"), Value::Number(2.));
}

fn live_v23_text_language_persists_rolls_back_recalculates_and_undoes() {
    let mut s = prepared();
    let source = r#"
Option Explicit
Private saved As String
Sub Initialize()
 saved="ITEM-000"
End Sub
Sub Advance()
 Dim pieces As Variant
 Mid(saved, 6, 3)="123"
 pieces=Split("madeiraXcliente", "x", Compare:=vbTextCompare)
 Range("A1").Value=saved
 Range("A2").Value=pieces(1)
 Range("A3").Value=InStrRev("abAB", "ab", Compare:=vbTextCompare)
 Range("A4").Value=Replace("ABab", "ab", "x", Count:=1, Compare:=vbTextCompare)
End Sub
Sub Fail()
 Mid(saved, 6)="999"
 Range("B1").Value="should rollback"
 Mid(saved, 0)="X"
End Sub
Sub ReadSaved()
 Range("C1").Value=saved
End Sub
"#;
    s.execute("cell.set", json!({"cell":"D1","input":"=A3*2"})).unwrap();
    s.execute("vba.saveModule", json!({"name":"TextDemo","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"TextDemo.Initialize"})).unwrap();
    s.execute("vba.run", json!({"name":"TextDemo.Advance"})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::text("ITEM-123"));
    assert_eq!(cell(&s, "A2"), Value::text("cliente"));
    assert_eq!(cell(&s, "A3"), Value::Number(3.));
    assert_eq!(cell(&s, "A4"), Value::text("xab"));
    assert_eq!(cell(&s, "D1"), Value::Number(6.));
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"TextDemo.Fail"})).is_err());
    assert_eq!(s.vba.runtime, state);
    assert_eq!(cell(&s, "B1"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    for at in ["A1", "A2", "A3", "A4"] {
        assert_eq!(cell(&s, at), Value::Empty);
    }
    s.execute("vba.run", json!({"name":"TextDemo.ReadSaved"})).unwrap();
    // Workbook Undo restores cells; the session's successful VBA checkpoint stays live.
    assert_eq!(cell(&s, "C1"), Value::text("ITEM-123"));
}

fn live_v26_numeric_types_preserve_ids_decimal_state_recalculate_and_roll_back() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/numeric_v26/NumericDemo.bas"));
    s.execute("cell.set", json!({"cell":"D1","input":"=A1*10"})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Numbers","source":source})).unwrap();
    for name in ["InitializeNumbers", "Tick", "Tick"] {
        s.execute("vba.run", json!({"name":format!("Numbers.{name}")})).unwrap();
    }
    for (at, expected) in [
        ("A1", Value::Number(0.5)),
        ("A2", Value::text("0.5")),
        ("A3", Value::text("Decimal")),
        ("A4", Value::text("9007199254740995")),
        ("A5", Value::text("9007199254740993")),
        ("A6", Value::text("79228162514264337593543950335")),
        ("A7", Value::Number(20.)),
        ("D1", Value::Number(5.)),
    ] {
        assert_eq!(cell(&s, at), expected, "{at}");
    }
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Numbers.FailOverflow"})).is_err());
    assert_eq!(s.vba.runtime, state);
    assert_eq!(cell(&s, "B1"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(0.3));
    s.execute("vba.run", json!({"name":"Numbers.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "C1"), Value::text("0.5"));
    assert_eq!(cell(&s, "C2"), Value::text("9007199254740995"));
    let uid = s.doc().unwrap().uid;
    assert_eq!(s.vba.runtime[&uid].1["version"], 22);
}

fn live_v27_single_preserves_binary32_between_requests_and_rolls_back_overflow() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/single_v27/SingleDemo.bas"));
    s.execute("cell.set", json!({"cell":"D1","input":"=A1*10"})).unwrap();
    s.execute("vba.saveModule", json!({"name":"SingleDemo","source":source})).unwrap();
    for name in ["InitializeSingle", "Tick", "Tick"] {
        s.execute("vba.run", json!({"name":format!("SingleDemo.{name}")})).unwrap();
    }
    let total = f64::from(0.3f32);
    for (at, expected) in [
        ("A1", Value::Number(total)),
        ("A2", Value::text("0.3")),
        ("A3", Value::text("Single")),
        ("A4", Value::Number(16777216.)),
        ("A5", Value::text("Single()")),
        ("A6", Value::Number(8196.)),
        ("A7", Value::Number(f64::from(f32::from_bits(1)))),
        ("A8", Value::Number(4.)),
        ("D1", Value::Number(total * 10.)),
    ] {
        assert_eq!(cell(&s, at), expected, "{at}");
    }
    let state = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"SingleDemo.FailOverflow"})).is_err());
    assert_eq!(s.vba.runtime, state);
    assert_eq!(cell(&s, "B1"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Number(f64::from(0.2f32)));
    s.execute("vba.run", json!({"name":"SingleDemo.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "C1"), Value::Number(total));
    assert_eq!(cell(&s, "C2"), Value::Number(total));
    let uid = s.doc().unwrap().uid;
    assert_eq!(s.vba.runtime[&uid].1["version"], 22);
}

fn live_v33_byte_arrays_and_overflow_across_requests() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/byte_v33/ByteDemo.bas"));
    s.execute("vba.saveModule", json!({"name":"ByteDemo","source":source})).unwrap();
    for name in ["Main", "InspectSaved"] {
        s.execute("vba.run", json!({"name":format!("ByteDemo.{name}")})).unwrap();
    }
    for (addr, value) in [
        ("A1", Value::Number(255.)),
        ("A2", Value::text("Byte()")),
        ("A3", Value::Number(8209.)),
        ("A4", Value::Number(233.)),
        ("A5", Value::Number(-6.)),
        ("A6", Value::text("Integer")),
        ("B1", Value::text("Aé")),
        ("B2", Value::text("Byte")),
    ] {
        assert_eq!(cell(&s, addr), value, "{addr}");
    }
    let before = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"ByteDemo.FailOverflow"})).is_err());
    assert_eq!(s.vba.runtime, before);
    assert_eq!(cell(&s, "C1"), Value::Empty);
}

fn live_v33_excel_color_indexes_parents_and_mixed_values() {
    let mut s = prepared();
    let source = r#"Option Explicit
Sub Main()
 Range("A1").Font.ColorIndex=3
 Range("A2").Font.ColorIndex=5
 Range("A1").Interior.ColorIndex=6
 Range("B1").Value=Range("A1").Font.Color
 Range("B2").Value=Range("A1").Font.ColorIndex
 Range("B3").Value=Range("A1").Interior.ColorIndex
 Range("B4").Value=IsNull(Range("A1:A2").Font.Color)
 Range("B5").Value=IsNull(Range("A1:A2").Font.ColorIndex)
 Range("B6").Value=Range("A1").Font.Parent.Address
 Range("A1").Interior.ColorIndex=xlColorIndexNone
 Range("B7").Value=Range("A1").Interior.ColorIndex
 Range("A1").Font.ColorIndex=xlColorIndexAutomatic
 Range("B8").Value=Range("A1").Font.ColorIndex
 On Error Resume Next
 Range("A2").Font.ColorIndex=57
 Range("B9").Value=Err.Number
End Sub"#;
    s.execute("vba.saveModule", json!({"name":"Formats33","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Formats33.Main"})).unwrap();
    for (at, v) in [
        ("B1", Value::Number(255.)),
        ("B2", Value::Number(3.)),
        ("B3", Value::Number(6.)),
        ("B4", Value::Bool(true)),
        ("B5", Value::Bool(true)),
        ("B6", Value::text("$A$1")),
        ("B7", Value::Number(-4142.)),
        ("B8", Value::Number(-4105.)),
        ("B9", Value::Number(1004.)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    s.execute("review.protectSheet", json!({})).unwrap();
    let fontpath = json!([{"p":"workbook"},{"m":"getActiveWorksheet"},{"m":"getRange","args":["A1"]},{"p":"format"},{"p":"font"}]);
    assert!(super::super::action(&mut s, &json!({"op":"set","path":fontpath,"prop":"colorIndex","value":4})).is_err());
}

fn live_v34_borders_geometry_checkpoint_rollback_and_xlsm() {
    use gridcraft_model::BorderStyle;
    let mut s = prepared();
    let source = r#"Option Explicit
Private kept As Object
Sub Main()
 Dim b As Object, n As Long
 With Range("A1:C3").Borders
  .LineStyle=xlContinuous
  .Weight=xlThin
  .Color=RGB(255,0,0)
 End With
 Range("A1:C3").Borders(xlEdgeBottom).Weight=xlThick
 Range("A1:C3").Borders(xlInsideHorizontal).LineStyle=xlDash
 Range("A1:C3").Borders(xlDiagonalDown).LineStyle=xlDot
 Set kept=Range("A1:C3").Borders(xlEdgeBottom)
 For Each b In Range("A1:C3").Borders
  n=n+1
 Next b
 Range("E1").Value=n
 Range("E2").Value=kept.Color
 Range("E3").Value=kept.Weight
 Range("E4").Value=TypeName(kept)
 Range("E5").Value=kept.Parent.Address
 Range("E6").Value=IsNull(Range("A1:C3").Borders.Weight)
End Sub
Sub Again()
 Range("E7").Value=kept.Weight
 kept.ColorIndex=5
End Sub
Sub Fail()
 kept.LineStyle=xlDouble
 Err.Raise 5
End Sub"#;
    s.execute("vba.saveModule", json!({"name":"Borders34","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Borders34.Main"})).unwrap();
    for (at, v) in [
        ("E1", Value::Number(4.)),
        ("E2", Value::Number(255.)),
        ("E3", Value::Number(4.)),
        ("E4", Value::text("Border")),
        ("E5", Value::text("$A$1:$C$3")),
        ("E6", Value::Bool(true)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let style = |s: &Session, addr: &str| {
        let wb = &s.doc().unwrap().wb;
        wb.styles.get(wb.active().unwrap().style_id(CellRef::parse(addr).unwrap())).borders
    };
    assert_eq!(style(&s, "B3").bottom.style, BorderStyle::Thick);
    assert_eq!(style(&s, "B2").bottom.style, BorderStyle::Dashed);
    assert_eq!(style(&s, "B2").top.style, BorderStyle::Dashed);
    assert_eq!(style(&s, "B2").diag_down.style, BorderStyle::Dotted);
    s.execute("vba.run", json!({"name":"Borders34.Again"})).unwrap();
    assert_eq!(cell(&s, "E7"), Value::Number(4.));
    assert_eq!(style(&s, "B3").bottom.color, gridcraft_model::Color::Indexed(12));
    assert_eq!(style(&s, "B3").bottom.color.resolve(&s.doc().unwrap().wb.theme), Some([0, 0, 255]));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(style(&s, "B3").bottom.color, gridcraft_model::Color::rgb(255, 0, 0));
    s.execute("vba.run", json!({"name":"Borders34.Again"})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Borders34.Fail"})).is_err());
    assert_eq!(style(&s, "B3").bottom.style, BorderStyle::Thick);
    let bytes = gridcraft_xlsx::write_xlsx_as(&s.doc().unwrap().wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(wb.styles.get(wb.active().unwrap().style_id(CellRef::parse("B3").unwrap())).borders.bottom.style, BorderStyle::Thick);
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Borders34.Again"})).is_err());
}

fn live_v35_variant_error_cells_checkpoint_and_failed_coercion() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/error_v35/ErrorDemo.bas"));
    s.execute("vba.saveModule", json!({"name":"Errors35","source":source})).unwrap();
    for name in ["Main", "InspectSaved"] {
        s.execute("vba.run", json!({"name":format!("Errors35.{name}")})).unwrap();
    }
    assert_eq!(cell(&s, "A1"), Value::Error(gridcraft_core::CellError::NA));
    assert_eq!(cell(&s, "A2"), Value::text("#N/A"));
    for (at, v) in [
        ("B1", Value::Bool(true)),
        ("B2", Value::Bool(false)),
        ("B3", Value::Number(10.)),
        ("B4", Value::text("Error")),
        ("B5", Value::text("Error 2001")),
        ("B6", Value::Number(2001.)),
        ("B7", Value::Number(0.)),
        ("B8", Value::Number(99.)),
        ("C1", Value::Number(2001.)),
        ("C2", Value::Number(2042.)),
        ("C3", Value::Bool(true)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let before = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Errors35.FailImplicit"})).is_err());
    assert_eq!(cell(&s, "D1"), Value::Empty);
    assert_eq!(s.vba.runtime, before);
    let bytes = gridcraft_xlsx::write_xlsx_as(&s.doc().unwrap().wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::parse("A1").unwrap()), Value::Error(gridcraft_core::CellError::NA));
}

fn live_v36_variant_promotion_comparisons_null_and_rollback() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/variant_v36/VariantDemo.bas"));
    s.execute("vba.saveModule", json!({"name":"Variants36","source":source})).unwrap();
    for name in ["Main", "InspectSaved"] {
        s.execute("vba.run", json!({"name":format!("Variants36.{name}")})).unwrap();
    }
    for (at, v) in [
        ("A1", Value::Number(60000.)),
        ("A2", Value::text("Long")),
        ("A3", Value::Bool(true)),
        ("A4", Value::Bool(false)),
        ("A5", Value::Bool(true)),
        ("A6", Value::Bool(false)),
        ("A7", Value::Bool(true)),
        ("A8", Value::Bool(true)),
        ("A9", Value::Bool(true)),
        ("B1", Value::Number(60000.)),
        ("B2", Value::text("Long")),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let before = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Variants36.FailFixed"})).is_err());
    assert_eq!(cell(&s, "C1"), Value::Empty);
    assert_eq!(s.vba.runtime, before);
    s.execute("vba.run", json!({"name":"Variants36.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "B1"), Value::Number(60000.));
}

fn live_v37_date_functions_randomize_rng_checkpoint_and_rollback() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/date_random_v37/LanguageDemo.bas"));
    s.execute("vba.saveModule", json!({"name":"Dates37","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Dates37.Main"})).unwrap();
    for (at, v) in [
        ("A1", Value::Bool(false)),
        ("A2", Value::text("2024-02-29")),
        ("A3", Value::Number(1.)),
        ("A4", Value::Number(53.)),
        ("A5", Value::Number(1.)),
        ("A6", Value::text("Single")),
        ("A7", Value::Bool(true)),
        ("A8", Value::text("Date")),
        ("A9", Value::Number(61.)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let previous = cell(&s, "B1");
    s.execute("vba.run", json!({"name":"Dates37.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "C1"), previous);
    assert_ne!(cell(&s, "C2"), previous);
    let before = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Dates37.Fail"})).is_err());
    assert_eq!(s.vba.runtime, before);
    assert_eq!(cell(&s, "D1"), Value::Empty);
}

fn live_v38_lset_rset_computed_branches_checkpoint_and_rollback() {
    let mut s = prepared();
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/trio_v38/TrioDemo.bas"));
    s.execute("vba.saveModule", json!({"name":"Trio38","source":source})).unwrap();
    for name in ["Main", "InspectSaved"] {
        s.execute("vba.run", json!({"name":format!("Trio38.{name}")})).unwrap();
    }
    for (at, v) in [
        ("A1", Value::text("VBA   ")),
        ("A2", Value::text("     x")),
        ("A3", Value::Number(1.)),
        ("A4", Value::text("selected")),
        ("B1", Value::Number(10.)),
        ("B2", Value::Number(20.)),
        ("C1", Value::text("     x")),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let before = s.vba.runtime.clone();
    assert!(s.execute("vba.run", json!({"name":"Trio38.Fail"})).is_err());
    assert_eq!(s.vba.runtime, before);
    assert_eq!(cell(&s, "D1"), Value::Empty);
    s.execute("vba.run", json!({"name":"Trio38.InspectSaved"})).unwrap();
    assert_eq!(cell(&s, "C1"), Value::text("     x"));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v25_currency_preserves_cents_between_requests_and_overflow_rolls_back => [],
        live_vba_types_gosub_resume_update_cells_and_undo_as_one_action => [],
        live_vba_records_survive_requests_and_type_errors_roll_back_cells_and_state => [],
        live_events_interfaces_fixed_strings_persist_and_fail_atomically => [],
        live_v23_text_language_persists_rolls_back_recalculates_and_undoes => [],
        live_v26_numeric_types_preserve_ids_decimal_state_recalculate_and_roll_back => [],
        live_v27_single_preserves_binary32_between_requests_and_rolls_back_overflow => [],
        live_v33_byte_arrays_and_overflow_across_requests => [],
        live_v33_excel_color_indexes_parents_and_mixed_values => [],
        live_v34_borders_geometry_checkpoint_rollback_and_xlsm => [],
        live_v35_variant_error_cells_checkpoint_and_failed_coercion => [],
        live_v36_variant_promotion_comparisons_null_and_rollback => [],
        live_v37_date_functions_randomize_rng_checkpoint_and_rollback => [],
        live_v38_lset_rset_computed_branches_checkpoint_and_rollback => [],
    );
}
