Option Explicit

' Original GridCraft example, MIT OR Apache-2.0. Run in a new workbook.
Public Sub Exemplo()
    Dim i As Long
    Dim top As Top10
    Dim media As AboveAverage
    Dim unicos As UniqueValues
    Dim escala As ColorScale
    Dim barra As Databar
    Dim icones As IconSetCondition
    Dim caixa As Shape
    Range("A1:F8").FormatConditions.Delete
    For i = 1 To 8
        Range("A" & i).Value = i * 10
        Range("B" & i).Value = i * 10
        Range("C" & i).Value = i * 10
        Range("D" & i).Value = i * 10
        Range("E" & i).Value = i * 10
        Range("F" & i).Value = i Mod 3
    Next i
    Set top = Range("A1:A8").FormatConditions.AddTop10
    top.Rank = 3
    top.Interior.Color = RGB(180, 225, 195)
    top.Borders(xlEdgeBottom).LineStyle = xlContinuous
    top.Borders(xlEdgeBottom).Color = RGB(20, 100, 60)
    Set media = Range("B1:B8").FormatConditions.AddAboveAverage
    media.Font.Bold = True
    Set escala = Range("C1:C8").FormatConditions.AddColorScale(3)
    escala.ColorScaleCriteria(2).Value = 60
    escala.ColorScaleCriteria(2).FormatColor.Color = RGB(245, 195, 80)
    Set barra = Range("D1:D8").FormatConditions.AddDatabar
    barra.MinPoint.Modify xlConditionValueNumber, 0
    barra.MaxPoint.Modify xlConditionValueNumber, 100
    barra.BarColor.Color = RGB(70, 135, 205)
    barra.BarFillType = xlDataBarFillSolid
    Set icones = Range("E1:E8").FormatConditions.AddIconSetCondition
    icones.ReverseOrder = True
    Set unicos = Range("F1:F8").FormatConditions.AddUniqueValues
    unicos.DupeUnique = xlDuplicate
    unicos.Interior.Color = RGB(225, 195, 235)
    Set caixa = ActiveSheet.Shapes.AddTextbox(msoTextOrientationHorizontal, 450, 20, 210, 65)
    caixa.TextFrame.Characters.Text = "GridCraft VBA v58"
    caixa.Fill.ForeColor.RGB = RGB(215, 235, 250)
    caixa.Line.Weight = 2
End Sub
