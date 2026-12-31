' Original synthetic community demonstration, MIT OR Apache-2.0.
' Run Overview.Demo in a NEW expendable workbook. No external data or files.
Option Explicit

Public Sub Demo()
    Dim co As ChartObject, bars As Databar
    Range("A1").Value = "VBA community integration"
    Range("A2").Value = "Original demo data - v63"
    Range("A4").Value = "Language / object"
    Range("B4").Value = "Macro result"
    Range("A5").Value = "Date literal"
    Range("B5").Value = Format(#12/22/2026 8:30 PM#, "yyyy-mm-dd hh:nn")
    Range("A6").Value = "UTF-16 length"
    Range("B6").Value = Len("A" & ChrW(-10179) & ChrW(-8704) & "B")
    Range("A7").Value = "Byte-string length"
    Range("B7").Value = LenB(ChrB(65) & ChrB(0) & ChrB(255))
    Range("A8").Value = "SLN depreciation"
    Range("B8").Value = SLN(12000, 2000, 5)
    Range("A9").Value = "HasFormula"
    Range("B9").Value = Range("E8").HasFormula
    Range("A10").Value = "Live formula"
    Range("B10").Formula = "=SUM(E5:E8)"
    Range("A11").Value = "Formula metadata"
    Range("B11").Value = Range("B10").HasFormula
    Range("A12").Value = "QBColor / RGB"
    Range("B12").Value = QBColor(12) = RGB(255, 0, 0)
    Range("A14").Value = "VBA creates the values, formats and chart."
    Range("A15").Value = "Supported subset; remaining work is documented."
    Range("D4").Value = "Period"
    Range("E4").Value = "Demo units"
    Range("D5").Value = "Week 1"
    Range("D6").Value = "Week 2"
    Range("D7").Value = "Week 3"
    Range("D8").Value = "Week 4"
    Range("E5").Value = 18
    Range("E6").Value = 31
    Range("E7").Value = 24
    Range("E8").Value = 42
    Range("B10").Calculate
    Range("A1:E15").Font.Size = 12
    Range("A1:E1").Font.Size = 19
    Range("A1:E1").Font.Bold = True
    Range("A4:B4").Font.Bold = True
    Range("D4:E4").Font.Bold = True
    Range("A4:B4").Interior.Color = RGB(215, 231, 248)
    Range("D4:E4").Interior.Color = RGB(215, 231, 248)
    Columns("A").ColumnWidth = 29
    Columns("B").ColumnWidth = 25
    Columns("C").ColumnWidth = 4
    Columns("D:E").ColumnWidth = 15
    Set bars = Range("E5:E8").FormatConditions.AddDatabar
    bars.MinPoint.Modify xlConditionValueNumber, 0
    bars.MaxPoint.Modify xlConditionValueNumber, 50
    bars.BarColor.Color = RGB(70, 135, 205)
    bars.BarFillType = xlDataBarFillSolid
    Set co = ActiveSheet.ChartObjects.Add(680, 60, 500, 270)
    co.Chart.SetSourceData Range("D4:E8")
    co.Chart.ChartType = xlColumnClustered
End Sub
