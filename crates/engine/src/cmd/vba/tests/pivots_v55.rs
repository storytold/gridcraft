use super::*;

fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("matching interpreter").into());
    s
}

fn module(s: &mut Session, code: &str) {
    s.execute("vba.saveModule", json!({"name":"Pivots55","source":code})).unwrap();
}

fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Pivots55.{name}")})).unwrap();
}

fn sheet_val(s: &Session, sheet: &str, a1: &str) -> Value {
    let wb = &s.doc().unwrap().wb;
    let si = wb.sheet_index(sheet).unwrap();
    wb.sheet(si).unwrap().value(CellRef::parse(a1).unwrap())
}

fn seed_sales(s: &mut Session) {
    s.execute(
        "range.setValues",
        json!({
            "range": "A1:D7",
            "values": [
                ["Region", "Product", "Quarter", "Sales"],
                ["East", "Widget", "Q1", 100],
                ["East", "Gadget", "Q2", 250],
                ["West", "Widget", "Q1", 150],
                ["West", "Gadget", "Q2", 50],
                ["North", "Widget", "Q1", 300],
                ["East", "Widget", "Q2", 200]
            ]
        }),
    )
    .unwrap();
}

fn live_v55_pivot_create_fields_datafield_layout_getpivotdata_and_xlsm_roundtrip() {
    let mut s = ready();
    seed_sales(&mut s);
    s.execute("home.insertSheet", json!({"name":"Summary"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    module(
        &mut s,
        r###"
Option Explicit
Sub Main()
    Dim pc As PivotCache
    Dim pt As PivotTable
    Dim df As PivotField
    Dim pf As PivotField
    Dim pi As PivotItem
    Dim fieldCount As Long
    Dim itemNames As String

    Set pc = ThisWorkbook.PivotCaches.Create(SourceType:=xlDatabase, SourceData:=Sheets("Sheet1").Range("A1:D7"))
    Sheets("Summary").Range("H1").Value = pc.RecordCount
    Sheets("Summary").Range("H2").Value = pc.SourceType

    Set pt = pc.CreatePivotTable(TableDestination:=Sheets("Summary").Range("A3"), TableName:="SalesPivot")
    pt.PivotFields("Region").Orientation = xlRowField
    pt.PivotFields("Quarter").Orientation = xlColumnField
    pt.PivotFields("Product").Orientation = xlPageField
    Set df = pt.AddDataField(pt.PivotFields("Sales"), "Total Sales", xlSum)
    df.NumberFormat = "#,##0"
    pt.RowAxisLayout xlTabularRow
    pt.RowGrand = True
    pt.ColumnGrand = True
    pt.TableStyle2 = "PivotStyleMedium9"

    Sheets("Summary").Range("H3").Value = pt.Name
    Sheets("Summary").Range("H4").Value = TypeName(pt)
    Sheets("Summary").Range("H5").Value = Sheets("Summary").PivotTables.Count
    Sheets("Summary").Range("H6").Value = ThisWorkbook.PivotCaches.Count
    Sheets("Summary").Range("H7").Value = pt.RowFields.Count
    Sheets("Summary").Range("H8").Value = pt.ColumnFields.Count
    Sheets("Summary").Range("H9").Value = pt.PageFields.Count
    Sheets("Summary").Range("H10").Value = pt.DataFields.Count
    Sheets("Summary").Range("H11").Value = pt.GetPivotData("Total Sales", "Region", "East").Value
    Sheets("Summary").Range("H12").Value = pt.GetPivotData("Total Sales", "Region", "West", "Quarter", "Q1").Value
    Sheets("Summary").Range("H13").Value = pt.TableRange1.Cells(1, 1).PivotTable.Name

    For Each pf In pt.PivotFields
        fieldCount = fieldCount + 1
    Next pf
    Sheets("Summary").Range("H14").Value = fieldCount

    For Each pi In pt.PivotFields("Region").PivotItems
        If Len(itemNames) > 0 Then itemNames = itemNames & ","
        itemNames = itemNames & pi.Name
    Next pi
    Sheets("Summary").Range("H15").Value = itemNames
End Sub
"###,
    );
    run(&mut s, "Main");

    assert_eq!(sheet_val(&s, "Summary", "H1"), Value::number(6.0));
    assert_eq!(sheet_val(&s, "Summary", "H2"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H3"), Value::from("SalesPivot"));
    assert_eq!(sheet_val(&s, "Summary", "H4"), Value::from("PivotTable"));
    assert_eq!(sheet_val(&s, "Summary", "H5"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H6"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H7"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H8"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H9"), Value::number(1.0));
    assert_eq!(sheet_val(&s, "Summary", "H10"), Value::number(1.0));
    // East total: 100 + 250 + 200 = 550; West Q1: 150.
    assert_eq!(sheet_val(&s, "Summary", "H11"), Value::number(550.0));
    assert_eq!(sheet_val(&s, "Summary", "H12"), Value::number(150.0));
    assert_eq!(sheet_val(&s, "Summary", "H13"), Value::from("SalesPivot"));
    assert_eq!(sheet_val(&s, "Summary", "H14"), Value::number(4.0));
    let regions = sheet_val(&s, "Summary", "H15").display();
    assert!(regions.contains("East") && regions.contains("West") && regions.contains("North"), "regions={regions}");

    let wb = &s.doc().unwrap().wb;
    let si = wb.sheet_index("Summary").unwrap();
    let pt = &wb.sheet(si).unwrap().pivots[0];
    assert_eq!(pt.name, "SalesPivot");
    assert_eq!(pt.layout, gridcraft_model::PivotLayout::Tabular);
    assert_eq!(pt.style, "PivotStyleMedium9");
    assert_eq!(pt.values[0].number_format.as_deref(), Some("#,##0"));

    // Verify XLSM roundtrip preserves the native PivotTable created via VBA.
    let bytes = gridcraft_xlsx::write_xlsx_as(wb, gridcraft_xlsx::XlsxKind::MacroWorkbook).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let r_si = reopened.sheet_index("Summary").unwrap();
    assert_eq!(reopened.sheet(r_si).unwrap().pivots.len(), 1);
    assert_eq!(reopened.sheet(r_si).unwrap().pivots[0].name, "SalesPivot");
    assert_eq!(reopened.sheet(r_si).unwrap().pivots[0].rows.len(), 1);
    assert_eq!(reopened.sheet(r_si).unwrap().pivots[0].values.len(), 1);
}

fn live_v55_pivot_items_filter_sort_calc_field_and_refresh() {
    let mut s = ready();
    seed_sales(&mut s);
    s.execute("home.insertSheet", json!({"name":"Report"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    module(
        &mut s,
        r#"
Option Explicit
Sub Main()
    Dim pc As PivotCache
    Dim pt As PivotTable
    Dim pf As PivotField
    Dim df As PivotField

    Set pc = ThisWorkbook.PivotCaches.Create(xlDatabase, Sheets("Sheet1").Range("A1:D7"))
    Set pt = pc.CreatePivotTable(Sheets("Report").Range("A3"), "OpsPivot")
    pt.AddFields RowFields:="Region", PageFields:="Product"
    Set df = pt.AddDataField(pt.PivotFields("Sales"), "Total Sales", xlSum)

    ' Filter by CurrentPage = Widget (East=300, West=150, North=300 -> Total=750).
    pt.PivotFields("Product").CurrentPage = "Widget"
    Sheets("Report").Range("G1").Value = pt.PivotFields("Product").CurrentPage
    Sheets("Report").Range("G2").Value = pt.GetPivotData("Total Sales", "Region", "East").Value

    ' Hide West item via PivotItem.Visible = False.
    Set pf = pt.PivotFields("Region")
    pf.PivotItems("West").Visible = False
    Sheets("Report").Range("G3").Value = pf.PivotItems("West").Visible
    Sheets("Report").Range("G4").Value = pf.PivotItems("East").Visible

    ' Attempting to hide every remaining visible item must fail (error 1004).
    pf.PivotItems("North").Visible = False
    On Error Resume Next
    pf.PivotItems("East").Visible = False
    Sheets("Report").Range("G5").Value = Err.Number
    Err.Clear
    On Error GoTo 0

    ' Clear filters restores all items and CurrentPage = (All).
    pf.ClearAllFilters
    pt.PivotFields("Product").ClearAllFilters
    Sheets("Report").Range("G6").Value = pt.PivotFields("Product").CurrentPage
    Sheets("Report").Range("G7").Value = pt.GetPivotData("Total Sales", "Region", "East").Value

    ' Sort descending by Total Sales and test ShowDetail / Caption.
    pf.AutoSort xlDescending, "Total Sales"
    Sheets("Report").Range("G8").Value = pf.AutoSortOrder
    pf.PivotItems("East").ShowDetail = False
    Sheets("Report").Range("G9").Value = pf.PivotItems("East").ShowDetail
    pf.PivotItems("East").ShowDetail = True
    pf.PivotItems("East").Caption = "Eastern"
    Sheets("Report").Range("G10").Value = pf.PivotItems("East").Caption

    ' Calculated field + Function change + Calculation (% of total).
    pt.CalculatedFields.Add "Tax", "=Sales*0.1"
    pt.PivotFields("Tax").Orientation = xlDataField
    Sheets("Report").Range("G11").Value = pt.DataFields.Count
    Sheets("Report").Range("G12").Value = pt.GetPivotData("Sum of Tax", "Region", "North").Value

    ' Update underlying source cell and refresh.
    Sheets("Sheet1").Range("D6").Value = 500
    Sheets("Report").Range("G13").Value = pt.RefreshTable
    Sheets("Report").Range("G14").Value = pt.GetPivotData("Total Sales", "Region", "North").Value

    ' Change Function to Average and verify RefreshAll works.
    df.Function = xlAverage
    ThisWorkbook.RefreshAll
    Sheets("Report").Range("G15").Value = pt.DataFields(1).Function
    df.Calculation = xlPercentOfTotal
    Sheets("Report").Range("G16").Value = pt.DataFields(1).Calculation
End Sub
"#,
    );
    run(&mut s, "Main");

    assert_eq!(sheet_val(&s, "Report", "G1"), Value::from("Widget"));
    assert_eq!(sheet_val(&s, "Report", "G2"), Value::number(300.0));
    assert_eq!(sheet_val(&s, "Report", "G3"), Value::Bool(false));
    assert_eq!(sheet_val(&s, "Report", "G4"), Value::Bool(true));
    assert_eq!(sheet_val(&s, "Report", "G5"), Value::number(1004.0));
    assert_eq!(sheet_val(&s, "Report", "G6"), Value::from("(All)"));
    assert_eq!(sheet_val(&s, "Report", "G7"), Value::number(550.0));
    assert_eq!(sheet_val(&s, "Report", "G8"), Value::number(2.0));
    assert_eq!(sheet_val(&s, "Report", "G9"), Value::Bool(false));
    assert_eq!(sheet_val(&s, "Report", "G10"), Value::from("Eastern"));
    assert_eq!(sheet_val(&s, "Report", "G11"), Value::number(2.0));
    assert_eq!(sheet_val(&s, "Report", "G12"), Value::number(30.0));
    assert_eq!(sheet_val(&s, "Report", "G13"), Value::Bool(true));
    assert_eq!(sheet_val(&s, "Report", "G14"), Value::number(500.0));
    assert_eq!(sheet_val(&s, "Report", "G15"), Value::number(-4106.0));
    assert_eq!(sheet_val(&s, "Report", "G16"), Value::number(8.0));
}

fn live_v55_pivot_checkpoint_protection_clear_and_rollback() {
    let mut s = ready();
    seed_sales(&mut s);
    s.execute("home.insertSheet", json!({"name":"Dest"})).unwrap();
    s.execute("sheet.activate", json!({"sheet":0})).unwrap();
    module(
        &mut s,
        r#"
Option Explicit
Private savedCache As PivotCache
Private savedTable As PivotTable
Private savedField As PivotField
Private savedItem As PivotItem

Sub Step1()
    Set savedCache = ThisWorkbook.PivotCaches.Create(xlDatabase, Sheets("Sheet1").Range("A1:D7"))
    Set savedTable = savedCache.CreatePivotTable(Sheets("Dest").Range("A3"), "KeepPivot")
    Set savedField = savedTable.PivotFields("Region")
    savedField.Orientation = xlRowField
    savedTable.AddDataField savedTable.PivotFields("Sales"), "SumSales", xlSum
    Set savedItem = savedField.PivotItems("East")
End Sub

Sub Step2()
    Sheets("Dest").Range("F1").Value = savedCache.RecordCount
    Sheets("Dest").Range("F2").Value = savedTable.Name
    Sheets("Dest").Range("F3").Value = savedField.Name
    Sheets("Dest").Range("F4").Value = savedItem.Name
    savedTable.Name = "RenamedPivot"
    Sheets("Dest").Range("F5").Value = Sheets("Dest").PivotTables("RenamedPivot").Name
    savedTable.ClearTable
    Sheets("Dest").Range("F6").Value = savedTable.RowFields.Count
    Sheets("Dest").Range("F7").Value = savedTable.DataFields.Count
End Sub

Sub FailAndRollback()
    Dim pc As PivotCache
    Dim pt As PivotTable
    Set pc = ThisWorkbook.PivotCaches.Create(xlDatabase, Sheets("Sheet1").Range("A1:D7"))
    Set pt = pc.CreatePivotTable(Sheets("Dest").Range("A10"), "TempPivot")
    pt.PivotFields("Region").Orientation = xlRowField
    Dim x As Long
    x = 1 / 0
End Sub

Sub MutateProtected()
    Sheets("Dest").PivotTables(1).RefreshTable
End Sub
"#,
    );

    run(&mut s, "Step1");
    run(&mut s, "Step2");
    assert_eq!(sheet_val(&s, "Dest", "F1"), Value::number(6.0));
    assert_eq!(sheet_val(&s, "Dest", "F2"), Value::from("KeepPivot"));
    assert_eq!(sheet_val(&s, "Dest", "F3"), Value::from("Region"));
    assert_eq!(sheet_val(&s, "Dest", "F4"), Value::from("East"));
    assert_eq!(sheet_val(&s, "Dest", "F5"), Value::from("RenamedPivot"));
    assert_eq!(sheet_val(&s, "Dest", "F6"), Value::number(0.0));
    assert_eq!(sheet_val(&s, "Dest", "F7"), Value::number(0.0));

    // Runtime failure must roll back TempPivot completely.
    assert!(s.execute("vba.run", json!({"name":"Pivots55.FailAndRollback"})).is_err());
    let dest_idx = s.doc().unwrap().wb.sheet_index("Dest").unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(dest_idx).unwrap().pivots.len(), 1);
    assert_eq!(s.doc().unwrap().wb.sheet(dest_idx).unwrap().pivots[0].name, "RenamedPivot");

    // Protected sheet must refuse PivotTable mutations.
    s.execute("sheet.activate", json!({"sheet":dest_idx})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"Pivots55.MutateProtected"})).is_err());
}

fn live_v55_cache_source_tracks_assignments_aliases_and_checkpoints() {
    let mut s = ready();
    seed_sales(&mut s);
    module(
        &mut s,
        r#"
Option Explicit
Private pc As PivotCache
Private pt As PivotTable
Sub Build()
    Dim alternate As PivotCache
    Set pc = ThisWorkbook.PivotCaches.Create(xlDatabase, Range("A1:D7"))
    Set alternate = pc
    alternate.SourceData = Range("A1:D4")
    Range("P1").Value = pc.RecordCount
    Set pt = pc.CreatePivotTable(Range("G3"), "SourcePivot")
    pt.PivotFields("Region").Orientation = xlRowField
    pt.AddDataField pt.PivotFields("Sales"), "Total", xlSum
    Range("P2").Value = pt.GetPivotData("Total", "Region", "East").Value
    pc.SourceData = "Sheet1!A1:D7"
    pc.Refresh
    Range("P3").Value = pt.GetPivotData("Total", "Region", "East").Value
    Range("P4").Value = (pc.SourceData = pt.SourceData)
End Sub
Sub Reopen()
    Dim other As PivotCache
    Dim newTable As PivotTable
    Set other = ThisWorkbook.PivotCaches(1)
    other.SourceData = Range("A1:D5")
    Range("P5").Value = pc.RecordCount
    Range("P6").Value = (pc.SourceData = other.SourceData)
    On Error Resume Next
    pc.SourceData = "MissingSheet!A1:D5"
    Range("P7").Value = Err.Number
    Err.Clear
    On Error GoTo 0
    Range("P8").Value = pc.RecordCount
    Set newTable = pc.CreatePivotTable(Range("G20"), "AnotherPivot")
    Range("P9").Value = (newTable.SourceData = other.SourceData)
    pt.SourceData = Range("A1:D3")
    Range("P10").Value = pc.RecordCount
End Sub
"#,
    );
    run(&mut s, "Build");
    assert_eq!(sheet_val(&s, "Sheet1", "P1"), Value::number(3.0));
    assert_eq!(sheet_val(&s, "Sheet1", "P2"), Value::number(350.0));
    assert_eq!(sheet_val(&s, "Sheet1", "P3"), Value::number(550.0));
    run(&mut s, "Reopen");
    for cell in ["P4", "P6", "P9"] {
        assert_eq!(sheet_val(&s, "Sheet1", cell), Value::Bool(true), "{cell}");
    }
    for cell in ["P5", "P8"] {
        assert_eq!(sheet_val(&s, "Sheet1", cell), Value::number(4.0), "{cell}");
    }
    assert_eq!(sheet_val(&s, "Sheet1", "P7"), Value::number(1004.0));
    assert_eq!(sheet_val(&s, "Sheet1", "P10"), Value::number(2.0));
}

fn live_v55_sales_macro_runs_from_distributed_bas() {
    let mut s = ready();
    let demo = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../validation/v55/Pivot55.bas")).unwrap();
    // The module name attribute is consumed by the BAS importer.
    module(&mut s, demo.split_once('\n').unwrap().1);
    run(&mut s, "BuildSalesPivotDemo");
    assert_eq!(sheet_val(&s, "Sheet1", "A1"), Value::from("Region"));
    assert_eq!(sheet_val(&s, "Sheet1", "D7"), Value::number(200.0));
    assert_eq!(sheet_val(&s, "PivotSummary", "H1"), Value::number(550.0));
    assert_eq!(sheet_val(&s, "PivotSummary", "H2"), Value::number(30.0));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v55_pivot_create_fields_datafield_layout_getpivotdata_and_xlsm_roundtrip => [],
        live_v55_pivot_items_filter_sort_calc_field_and_refresh => [],
        live_v55_pivot_checkpoint_protection_clear_and_rollback => [],
        live_v55_cache_source_tracks_assignments_aliases_and_checkpoints => [],
        live_v55_sales_macro_runs_from_distributed_bas => [],
    );
}
