//! Original compatibility probes. Runs only in a fresh in-memory workbook.
use gridcraft_core::CellRef;
use gridcraft_engine::Session;
use serde_json::json;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut s = Session::default();
    s.new_workbook();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").ok_or("set GRIDCRAFT_TEST_VBA")?.into());
    let source = r#"Option Explicit
Public Function AuditDouble(ByVal n As Double) As Double
 AuditDouble = n * 2
End Function
Public Sub Probe()
 Application.ScreenUpdating = False
 Range("A1").Value = Application.ScreenUpdating
 Application.DisplayAlerts = False
 Range("A2").Value = Application.DisplayAlerts
 Application.Calculation = -4135
 Range("A3").Value = Application.Calculation
 Application.StatusBar = "Audit status"
 Range("A4").Value = Application.StatusBar
 On Error Resume Next
 Range("D1").Value = WorksheetFunction.SumIfs(Range("D2:D3"),Range("E2:E3"),1)
 Range("B1").Value = Err.Number
 Err.Clear
 Range("D1").Value = Range("A1").DisplayFormat.Interior.Color
 Range("B2").Value = Err.Number
 Err.Clear
 Range("D1").Value = ThisWorkbook.Connections.Count
 Range("B3").Value = Err.Number
 Err.Clear
 Range("D1").Value = ActiveSheet.QueryTables.Count
 Range("B4").Value = Err.Number
 Err.Clear
 Application.Volatile
 Range("B5").Value = Err.Number
 Err.Clear
 Range("D1").Value = ThisWorkbook.VBProject.Name
 Range("B6").Value = Err.Number
 Err.Clear
 Range("C1").Formula = "=AuditDouble(3)"
End Sub"#;
    s.execute("vba.saveModule", json!({"name":"Audit58","source":source}))?;
    s.execute("vba.run", json!({"name":"Audit58.Probe"}))?;
    let sh = s.doc()?.wb.active().ok_or("no active sheet")?;
    for (cell, probe) in [
        ("A1", "ScreenUpdating after False"),
        ("A2", "DisplayAlerts after False"),
        ("A3", "Calculation after manual -4135"),
        ("A4", "StatusBar after text"),
        ("B1", "WorksheetFunction.SumIfs error"),
        ("B2", "Range.DisplayFormat error"),
        ("B3", "Workbook.Connections error"),
        ("B4", "Worksheet.QueryTables error"),
        ("B5", "Application.Volatile error"),
        ("B6", "Workbook.VBProject error"),
        ("C1", "VBA UDF called from cell"),
    ] {
        let at = CellRef::parse(cell).ok_or("invalid probe cell")?;
        println!("{}", json!({"cell":cell,"probe":probe,"observed":sh.value(at).display()}));
    }
    Ok(())
}
