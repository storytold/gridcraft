use super::*;

fn get(s: &mut Session, range: &str, prop: &str) -> Json {
    action(s, &json!({"op":"load","path":path(range),"props":[prop]})).unwrap()[prop].clone()
}
fn set(s: &mut Session, range: &str, prop: &str, value: Json) -> Result<Json> {
    action(s, &json!({"op":"set","path":path(range),"prop":prop,"value":value}))
}
fn call(s: &mut Session, range: &str, method: &str, args: Json) -> Result<Json> {
    action(s, &json!({"op":"call","path":path(range),"method":method,"args":args}))
}

#[test]
fn range_v28_merge_metadata_content_recalc_and_grouped_undo() {
    let mut s = session();
    s.execute("range.setValues", json!({"range":"A1:B2","values":[[1,2],[3,4]]})).unwrap();
    s.execute("cell.set", json!({"cell":"D1","input":"=SUM(A1:B2)"})).unwrap();
    s.grouped("VBA", |s| call(s, "A1:B2", "merge", json!([false]))).unwrap();
    assert_eq!(get(&mut s, "B2", "mergeCells"), json!(true));
    assert_eq!(get(&mut s, "B2", "mergeArea"), json!("Sheet1!A1:B2"));
    assert_eq!(get(&mut s, "A1:C2", "mergeCells"), Json::Null);
    assert_eq!(get(&mut s, "D1", "mergeCells"), json!(false));
    assert_eq!(get(&mut s, "A1:B2", "values"), json!([[1.0, null], [null, null]]));
    assert_eq!(get(&mut s, "D1", "values"), json!([[1.0]]));
    assert_eq!(get(&mut s, "A1", "horizontalAlignment"), json!(1));
    assert!(action(&mut s, &json!({"op":"load","path":path("A1:B2"),"props":["mergeArea"]})).is_err());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(get(&mut s, "A1:B2", "values"), json!([[1.0, 2.0], [3.0, 4.0]]));
    assert_eq!(get(&mut s, "D1", "values"), json!([[10.0]]));
    assert_eq!(get(&mut s, "B2", "mergeCells"), json!(false));
    s.execute("edit.redo", json!({})).unwrap();
    call(&mut s, "B2", "unmerge", json!([])).unwrap();
    assert_eq!(get(&mut s, "B2", "mergeArea"), json!("Sheet1!B2"));
    assert_eq!(get(&mut s, "A1:B2", "mergeCells"), json!(false));
}

#[test]
fn range_v28_across_and_property_setters_are_explicit_and_idempotent() {
    let mut s = session();
    s.execute("range.setValues", json!({"range":"A1:B2","values":[[1,2],[3,4]]})).unwrap();
    call(&mut s, "A1:B2", "merge", json!([true])).unwrap();
    assert_eq!(get(&mut s, "B1", "mergeArea"), json!("Sheet1!A1:B1"));
    assert_eq!(get(&mut s, "B2", "mergeArea"), json!("Sheet1!A2:B2"));
    assert_eq!(get(&mut s, "A1:B2", "mergeCells"), Json::Null);
    assert_eq!(get(&mut s, "A1:B2", "values"), json!([[1.0, null], [3.0, null]]));
    for value in [false, true, true, false] {
        set(&mut s, "A1:B2", "mergeCells", json!(value)).unwrap();
        assert_eq!(get(&mut s, "A1:B2", "mergeCells"), json!(value));
    }
    let h = [1, -4131, -4108, -4152, 5, -4130, 7, -4117];
    let v = [-4160, -4108, -4107, -4130, -4117];
    for (prop, values) in [("horizontalAlignment", &h[..]), ("verticalAlignment", &v[..])] {
        for n in values {
            for _ in 0..2 {
                set(&mut s, "A1:B2", prop, json!(n)).unwrap();
                assert_eq!(get(&mut s, "A1:B2", prop), json!(n));
            }
        }
        set(&mut s, "C1", prop, json!(values[0])).unwrap();
        assert_eq!(get(&mut s, "B1:C1", prop), Json::Null);
        for invalid in [json!(12345), json!(1.5), json!("Center"), Json::Null] {
            assert!(set(&mut s, "A1", prop, invalid).is_err());
        }
    }
    for _ in 0..2 {
        set(&mut s, "A1:B2", "wrapText", json!(true)).unwrap();
        assert_eq!(get(&mut s, "A1:B2", "wrapText"), json!(true));
    }
    assert_eq!(get(&mut s, "B1:C1", "wrapText"), Json::Null);
    set(&mut s, "A1:B2", "wrapText", json!(false)).unwrap();
    assert_eq!(get(&mut s, "A1:B2", "wrapText"), json!(false));
    assert!(s.ui_requests.is_empty());
}

#[test]
fn range_v28_bounds_protection_and_sheet_identity() {
    let mut s = session();
    for range in ["A1:XFD1048576", "A1:A1000001"] {
        assert!(call(&mut s, range, "merge", json!([false])).is_err());
        assert!(set(&mut s, range, "wrapText", json!(true)).is_err());
    }
    for args in [json!([1]), json!([null]), json!([false, true])] {
        assert!(call(&mut s, "A1:B2", "merge", args).is_err());
    }
    assert!(call(&mut s, "A1:B2", "unmerge", json!([true])).is_err());
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    let other = path("A1:B2");
    call(&mut s, "A1:B2", "merge", json!([false])).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    assert_eq!(get(&mut s, "B2", "mergeCells"), json!(false));
    s.execute("review.protectSheet", json!({})).unwrap();
    for method in ["merge", "unmerge"] {
        assert!(call(&mut s, "A1:B2", method, json!([])).is_err());
    }
    for (prop, value) in
        [("mergeCells", json!(true)), ("wrapText", json!(true)), ("horizontalAlignment", json!(-4108)), ("verticalAlignment", json!(-4160))]
    {
        assert!(set(&mut s, "A1:B2", prop, value).is_err());
    }
    assert_eq!(get(&mut s, "A1:B2", "mergeCells"), json!(false));
    let mut named = other;
    named[2] = json!({"m":"getItem","a":["Other"]});
    assert_eq!(action(&mut s, &json!({"op":"load","path":named,"props":["mergeCells"]})).unwrap()["mergeCells"], json!(true));
}

#[test]
fn range_v28_merge_content_events_exclude_formatting_unmerge_and_row_anchors() {
    let mut s = session();
    s.execute("range.setValues", json!({"range":"A1:A2","values":[[1],[2]]})).unwrap();
    let mut merge = json!({"op":"call","path":path("A1:B2"),"method":"merge","args":[true]});
    assert!(events::host_event(&s, &merge).unwrap().is_empty());
    merge["args"] = json!([false]);
    assert_eq!(events::host_event(&s, &merge).unwrap()[0]["kind"], json!("Change"));
    merge["method"] = json!("unmerge");
    assert!(events::host_event(&s, &merge).unwrap().is_empty());
    let format = json!({"op":"set","path":path("A1:B2"),"prop":"wrapText","value":true});
    assert!(events::host_event(&s, &format).unwrap().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn live_range_v28_real_interpreter_cache_named_arguments_undo_and_rollback() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s.execute("home.insertSheet", json!({"name":"Dados ' 2026"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    s.execute("cell.set", json!({"cell":"D1","input":"=SUM(A1:B2)"})).unwrap();
    let source = r#"
Option Explicit
Sub Main()
 Dim old As Variant
 Range("A1").Value=1
 Range("B1").Value=2
 Range("A2").Value=3
 Range("B2").Value=4
 old=Range("B2").Value
 With Range("A1:B2")
  .Merge Across:=False
  .WrapText=True
  .HorizontalAlignment=xlCenter
  .HorizontalAlignment=xlHAlignCenter
  .VerticalAlignment=xlTop
 End With
 Range("F1").Value=IsEmpty(Range("B2").Value)
 Range("F2").Value=Range("B2").MergeArea.Address
 Range("F3").Value=Range("B2").MergeCells
 Range("F4").Value=IsNull(Range("A1:C2").MergeCells)
 Range("F5").Value=Range("A1").HorizontalAlignment
 Range("F6").Value=Range("A1").VerticalAlignment
 Range("F7").Value=Range("A1").WrapText
 Range("H1:I2").Merge Across:=True
 Range("F8").Value=Range("I2").MergeArea.Address
 Worksheets("Dados ' 2026").Range("A1:B1").Merge
 Range("F9").Value=Worksheets("Dados ' 2026").Range("B1").MergeArea.Parent.Name
End Sub
Sub Fail()
 Range("A1:B2").UnMerge
 Range("A1").WrapText=False
 Range("A1").Value=99
 Err.Raise 5
End Sub
Sub Invalid()
 On Error Resume Next
 Range("A1:B2").Merge Wrong:=True
 Range("J1").Value=Err.Number
 Err.Clear
 Range("A1:B2").UnMerge True
 Range("J2").Value=Err.Number
 Err.Clear
 Range("A1:B2").MergeArea.Address
 Range("J3").Value=Err.Number
End Sub
Sub CatchProtected()
 On Error Resume Next
 Range("A1:B2").Merge
 Worksheets("Dados ' 2026").Range("D1").Value=Err.Number
 Err.Clear
 Range("A1").WrapText=True
 Worksheets("Dados ' 2026").Range("D2").Value=Err.Number
End Sub
"#;
    s.execute("vba.saveModule", json!({"name":"Ranges","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Ranges.Main"})).unwrap();
    assert_eq!(get(&mut s, "F1:F8", "values"), json!([[true], ["$A$1:$B$2"], [true], [true], [-4108.0], [-4160.0], [true], ["$H$2:$I$2"]]));
    assert_eq!(get(&mut s, "F9", "values"), json!([["Dados ' 2026"]]));
    assert_eq!(get(&mut s, "D1", "values"), json!([[1.0]]));
    assert!(s.execute("vba.run", json!({"name":"Ranges.Fail"})).is_err());
    assert_eq!(get(&mut s, "A1", "values"), json!([[1.0]]));
    assert_eq!(get(&mut s, "B2", "mergeCells"), json!(true));
    assert_eq!(get(&mut s, "A1", "wrapText"), json!(true));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(get(&mut s, "A1:B2", "values"), json!([[null, null], [null, null]]));
    assert_eq!(get(&mut s, "B2", "mergeCells"), json!(false));
    s.execute("vba.run", json!({"name":"Ranges.Invalid"})).unwrap();
    assert_eq!(get(&mut s, "J1:J3", "values"), json!([[448.0], [450.0], [1004.0]]));
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("vba.run", json!({"name":"Ranges.CatchProtected"})).unwrap();
    let mut named = path("D1:D2");
    named[2] = json!({"m":"getItem","a":["Dados ' 2026"]});
    assert_eq!(action(&mut s, &json!({"op":"load","path":named,"props":["values"]})).unwrap()["values"], json!([[1004.0], [1004.0]]));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_range_v28_real_interpreter_cache_named_arguments_undo_and_rollback => [],
    );
}
