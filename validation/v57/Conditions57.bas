Option Explicit

' Original GridCraft example. Run in a new workbook, Automatizar > VBA > F5.
' Rerunning replaces only conditional formats in A2:B6.
Public Sub Exemplo()
    Dim regra As FormatCondition
    Dim outra As FormatCondition
    Dim i As Long

    Range("A2:B6").FormatConditions.Delete
    Range("A1").Value = "Valor"
    Range("B1").Value = "Aprovado"
    For i = 2 To 6
        Cells(i, 1).Value = (i - 1) * 25
        Cells(i, 2).Value = "Item " & (i - 1)
    Next i

    Set regra = Range("A2:A6").FormatConditions.Add( _
        Type:=xlCellValue, Operator:=xlGreaterEqual, Formula1:=75)
    regra.Interior.Color = RGB(198, 239, 206)
    regra.Font.Color = RGB(0, 97, 0)
    regra.Font.Bold = True
    regra.NumberFormat = "0.00"
    regra.StopIfTrue = False

    Set outra = Range("B2:B6").FormatConditions.Add( _
        Type:=xlExpression, Formula1:="=$A2>=75")
    outra.Font.Bold = True
    outra.Interior.Color = RGB(255, 235, 156)
    regra.SetFirstPriority

    Range("D1").Value = "Regras"
    Range("E1").Value = Range("A2:B6").FormatConditions.Count
    Range("D2").Value = "Prioridade"
    Range("E2").Value = regra.Priority
    Range("D3").Value = "Intervalo"
    Range("E3").Value = regra.AppliesTo.Address
End Sub
