use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("matching interpreter").into());
    s
}
fn module(s: &mut Session, code: &str) {
    s.execute("vba.saveModule", json!({"name":"Charts47","source":code})).unwrap();
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Charts47.{name}")})).unwrap();
}
fn value(s: &Session, a: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a).unwrap())
}
fn live_v47_charts_create_native_sources_title_series_and_drawing_names() {
    let mut s = ready();
    s.execute("range.setValues", json!({"range":"A1:C3","values":[["Item","Sales","Cost"],["A",3,2],["B",8,4]]})).unwrap();
    module(&mut s, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/charts_v47/ChartsDemo.bas")));
    run(&mut s, "Main");
    assert_eq!(value(&s, "J1"), Value::number(1.));
    assert_eq!(value(&s, "J2"), Value::number(2.));
    assert_eq!(value(&s, "J3"), Value::from("Sales & Cost"));
    assert_eq!(value(&s, "J4"), Value::from("Monthly <sales>"));
    assert_eq!(value(&s, "J5"), Value::from("Chart"));
    assert_eq!(value(&s, "J6"), Value::Bool(true));
    assert_eq!(value(&s, "J7"), Value::number(2.));
    assert_eq!(value(&s, "J8"), Value::from("Sales"));
    assert_eq!(value(&s, "J11"), Value::from("Long"));
    assert_eq!(value(&s, "J12"), Value::from("Long"));
    let wb = &s.doc().unwrap().wb;
    let chart = &wb.active().unwrap().charts[0];
    assert_eq!(chart.kind, gridcraft_model::ChartKind::LineMarkers);
    assert_eq!(chart.legend, gridcraft_model::LegendPos::Top);
    let data = gridcraft_chart::resolve(wb, wb.active_sheet(), chart);
    assert_eq!(data.series.len(), 2);
    assert!(!gridcraft_chart::render(chart, &data, 320., 200., &gridcraft_chart::ApproxMeasure).is_empty());
    // Original model serializes a genuine DrawingML chart; renamed containers survive XLSX.
    let bytes = gridcraft_xlsx::write_xlsx(wb).unwrap();
    let opened = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let restored = &opened.0.active().unwrap().charts[0];
    assert_eq!(restored.name.as_deref(), Some("Sales & Cost"));
    assert_eq!(restored.title.as_deref(), Some("Monthly <sales>"));
    assert!((restored.anchor.height - 180.).abs() < 0.01);
    if let Some(dest) = std::env::var_os("GRIDCRAFT_V47_DEMO_DIR") {
        let dest = std::path::PathBuf::from(dest);
        std::fs::create_dir_all(&dest).unwrap();
        let sample = dest.join("Charts-v47-Demo.xlsm");
        let binary = gridcraft_xlsx::write_xlsx_as(wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
        std::fs::write(&sample, &binary).unwrap();
        std::fs::write(
            dest.join("Charts-v47-Demo.svg"),
            crate::chart_svg::chart_svg(wb, wb.active_sheet(), chart, "", crate::chart_svg::MAX_PAGE_SVG_BYTES).unwrap().unwrap(),
        )
        .unwrap();
        let mut reopened = ready();
        reopened.execute("file.open", json!({"path":sample})).unwrap();
        reopened.execute("vba.enable", json!({"enabled":true})).unwrap();
        run(&mut reopened, "Main");
        assert_eq!(reopened.doc().unwrap().wb.active().unwrap().charts.len(), 1);
        assert_eq!(value(&reopened, "J8"), Value::from("Sales"));
    }
}
fn live_v47_series_vectors_ranges_identity_and_checkpoint() {
    let mut s = ready();
    module(
        &mut s,
        r#"
Option Explicit
Private saved As ChartObject
Private first As Series
Private second As Series
Private receiverCalls As Long
Function PickSeries() As Series
 receiverCalls=receiverCalls+1
 Set PickSeries=second
End Function
Sub Main()
 Set saved=ChartObjects.Add(0,0,300,200)
 Set first=saved.Chart.SeriesCollection.NewSeries
 first.Name="Values"
 first.Values=Array(2,4,6)
 first.XValues=Array("A","B","C")
 Set second=saved.Chart.SeriesCollection.NewSeries
 second.Name="Live"
 Range("A1:A3").Value=10
 PickSeries().Values=Range("A1:A3")
 Range("J10").Value=receiverCalls
End Sub
Sub Again()
 Dim a As Variant
 a=first.Values
 Range("J1").Value=a(2)
 Range("A2").Value=30
 a=second.Values
 Range("J2").Value=a(2)
 first.Delete
 Range("J3").Value=second.Name
 Range("J4").Value=second.Index
 On Error Resume Next
 a=first.Name
 Range("J5").Value=Err.Number
End Sub
"#,
    );
    run(&mut s, "Main");
    run(&mut s, "Again");
    assert_eq!(value(&s, "J10"), Value::number(1.));
    assert_eq!(value(&s, "J1"), Value::number(4.));
    assert_eq!(value(&s, "J2"), Value::number(30.));
    assert_eq!(value(&s, "J3"), Value::from("Live"));
    assert_eq!(value(&s, "J4"), Value::number(1.));
    assert_eq!(value(&s, "J5"), Value::number(1004.));
    assert_eq!(s.vba.runtime[&s.doc().unwrap().uid].1["version"], 22);
}
fn live_v47_deletion_recycled_ids_and_source_rebuild_do_not_alias() {
    let mut s = ready();
    module(
        &mut s,
        r#"
Private old As ChartObject
Private series As Series
Sub Main()
 Set old=ChartObjects.Add(0,0,200,100)
 Set series=old.Chart.SeriesCollection.NewSeries
 old.Delete
 Dim replacement As ChartObject
 Set replacement=ChartObjects.Add(0,0,200,100)
 On Error Resume Next
 Range("J1").Value=old.Name
 Range("J2").Value=Err.Number
 Err.Clear
 Range("J3").Value=series.Name
 Range("J4").Value=Err.Number
 On Error GoTo 0
 Range("A1:B2").Value=2
 replacement.Chart.SetSourceData Range("A1:B2")
 Set series=replacement.Chart.SeriesCollection(1)
 replacement.Chart.SetSourceData Range("A1:B2")
 On Error Resume Next
 Range("J5").Value=series.Name
 Range("J6").Value=Err.Number
End Sub
"#,
    );
    run(&mut s, "Main");
    for a in ["J2", "J4", "J6"] {
        assert_eq!(value(&s, a), Value::number(1004.));
    }
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 1);
}
fn live_v47_chart_rollback_protection_and_rejected_options() {
    let mut s = ready();
    module(
        &mut s,
        r#"
Sub Main()
 Dim c As ChartObject
 Set c=ChartObjects.Add(0,0,200,100)
 On Error Resume Next
 c.Width=-2
 Range("J1").Value=Err.Number
 Err.Clear
 c.Chart.ChartType=999
 Range("J2").Value=Err.Number
 Err.Clear
 c.Chart.ChartTitle.Text="No title"
 Range("J3").Value=Err.Number
 On Error GoTo 0
 Range("J4").Value=c.Width
 ActiveSheet.Protect
 On Error Resume Next
 c.Delete
 Dim errorCode As Long
 errorCode=Err.Number
 ActiveSheet.Unprotect
 On Error GoTo 0
 Range("J5").Value=errorCode
End Sub
Sub Fail()
 ChartObjects.Add 10,10,200,100
 Err.Raise 5
End Sub
"#,
    );
    run(&mut s, "Main");
    for a in ["J1", "J2", "J3"] {
        assert_eq!(value(&s, a), Value::number(1004.));
    }
    assert_eq!(value(&s, "J4"), Value::number(200.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 1);
    // Check that an unhandled macro failure rolls a newly inserted chart back.
    s.execute("review.unprotectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Charts47.Fail"})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 1);
}
fn live_v47_charts_foreign_books_and_inactive_sheet() {
    let mut s = ready();
    module(
        &mut s,
        r#"
Private chart As ChartObject
Sub Main()
 Dim other As Workbook
 Set other=Workbooks.Add
 Set chart=other.Worksheets(1).ChartObjects.Add(50,30,250,150)
 chart.Name="Other"
 chart.Chart.SeriesCollection.NewSeries.Values=Array(5,9)
 ThisWorkbook.Activate
 Range("J1").Value=ChartObjects.Count
 Range("J2").Value=chart.Parent.Name
 Range("J3").Value=chart.Chart.SeriesCollection.Count
End Sub
Sub Again()
 chart.Chart.HasTitle=True
 chart.Chart.ChartTitle.Text="Foreign"
 Range("J4").Value=chart.Name
End Sub
"#,
    );
    run(&mut s, "Main");
    run(&mut s, "Again");
    assert_eq!(value(&s, "J1"), Value::number(0.));
    assert_eq!(value(&s, "J3"), Value::number(1.));
    assert_eq!(value(&s, "J4"), Value::from("Other"));
}

fn live_v47_plotby_callbyname_series_types_and_bounded_sources() {
    let mut s = ready();
    module(
        &mut s,
        r#"
Sub Main()
 Dim c As ChartObject, ch As Chart, one As Series, a As Variant
 Range("A1:C3").Value=2
 Set c=ChartObjects.Add(0,0,300,200)
 Set ch=c.Chart
 ch.SetSourceData Range("A1:C3"),xlRows
 Range("J1").Value=ch.PlotBy
 ch.PlotBy=xlColumns
 Range("J2").Value=ch.PlotBy
 Set one=ch.SeriesCollection(1)
 one.Name="Before switch"
 ch.PlotBy=xlColumns
 Set one=ch.SeriesCollection(1)
 one.ChartType=xlLine
 Range("J3").Value=one.ChartType
 Range("J4").Value=ch.SeriesCollection(2).ChartType
 CallByName one,"Values",vbLet,Range("A1:A3")
 Range("A2").Value=7
 a=one.Values
 Range("J5").Value=a(2)
 a=one.XValues
 Range("J6").Value=a(2)
 On Error Resume Next
 one.Values=Range("A:A")
 Range("J7").Value=Err.Number
 Err.Clear
 ch.SetSourceData Range("A:A")
 Range("J8").Value=Err.Number
End Sub
"#,
    );
    run(&mut s, "Main");
    for (a, n) in [("J1", 1.), ("J2", 2.), ("J3", 4.), ("J4", 51.), ("J5", 7.), ("J6", 2.), ("J7", 1004.), ("J8", 1004.)] {
        assert_eq!(value(&s, a), Value::number(n), "{a}");
    }
    let wb = &s.doc().unwrap().wb;
    let c = &wb.active().unwrap().charts[0];
    assert_eq!(c.kind, gridcraft_model::ChartKind::Combo);
    assert_eq!(c.series_kind(0), gridcraft_model::ChartKind::Line);
    assert_eq!(c.series_kind(1), gridcraft_model::ChartKind::ColumnClustered);
}

fn live_v47_sheet_move_preserves_saved_chart_and_series_handles() {
    let mut s = ready();
    s.execute("home.insertSheet", json!({"name":"Keep"})).unwrap();
    module(
        &mut s,
        r#"
Private savedChart As ChartObject
Private savedSeries As Series
Sub Main()
 Dim other As Workbook
 Set savedChart=ThisWorkbook.Worksheets("Sheet1").ChartObjects.Add(0,0,300,200)
 savedChart.Name="Moved"
 Set savedSeries=savedChart.Chart.SeriesCollection.NewSeries
 savedSeries.Name="Saved"
 savedSeries.Values=Array(1,2)
 Set other=Workbooks.Add
 other.Worksheets(1).Name="Destination"
 ThisWorkbook.Worksheets("Sheet1").Move After:=other.Worksheets(1)
 ThisWorkbook.Activate
 Range("J1").Value=savedChart.Name
 Range("J2").Value=savedSeries.Name
End Sub
Sub Again()
 savedChart.Chart.HasTitle=True
 savedChart.Chart.ChartTitle.Text="After move"
 Range("J3").Value=savedChart.Chart.ChartTitle.Text
End Sub
"#,
    );
    run(&mut s, "Main");
    run(&mut s, "Again");
    assert_eq!(value(&s, "J1"), Value::from("Moved"));
    assert_eq!(value(&s, "J2"), Value::from("Saved"));
    assert_eq!(value(&s, "J3"), Value::from("After move"));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v47_charts_create_native_sources_title_series_and_drawing_names => [],
        live_v47_series_vectors_ranges_identity_and_checkpoint => [],
        live_v47_deletion_recycled_ids_and_source_rebuild_do_not_alias => [],
        live_v47_chart_rollback_protection_and_rejected_options => [],
        live_v47_charts_foreign_books_and_inactive_sheet => [],
        live_v47_plotby_callbyname_series_types_and_bounded_sources => [],
        live_v47_sheet_move_preserves_saved_chart_and_series_handles => [],
    );
}
