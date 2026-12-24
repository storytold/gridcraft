Option Explicit

Sub DemonstrarEditor()
    Dim client As EditorCustomer
    Set client = New EditorCustomer
    Call client.Add(25, "Madeira")
    With client.NextCustomer
        Range("A1").Value = .Amount
        Application.Worksheets(1).Range("A2").Value = .LastNote
    End With
    Range("A3").Value = Replace("BOM bom", "bom", "OK", Count:=1, Compare:=vbTextCompare)
    Range("A4").Value = Calcular(3, 12.5)
End Sub

Function Calcular(ByVal quantidade As Long, Optional ByVal preco As Double = 1) As Double
    Calcular = quantidade * preco
End Function
