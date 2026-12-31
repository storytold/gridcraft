Attribute VB_Name = "RangeObjectsDemo"
Option Explicit

' Original synthetic example. Run on a blank worksheet.
Public Sub DemonstrarRanges()
    Range("A1").Value = "Objetos Excel no GridCraft"
    With Range("A1:D2")
        .Merge Across:=False
        .HorizontalAlignment = xlCenter
        .VerticalAlignment = xlTop
        .WrapText = True
    End With
    Range("A4").Value = "Linha 1"
    Range("A5").Value = "Linha 2"
    Range("A4:D5").Merge Across:=True
    Range("F1").Value = Range("C2").MergeArea.Address
    Range("F2").Value = Range("C2").MergeCells
    Range("F3").Value = IsNull(Range("A1:E2").MergeCells)
End Sub

Public Sub SepararTitulo()
    Range("B2").MergeArea.UnMerge
End Sub
