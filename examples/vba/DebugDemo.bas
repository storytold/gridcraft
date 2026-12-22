Option Explicit
Private ultimoTotal As Double

Public Sub TestarDepurador()
    Dim quantidade As Long
    Dim total As Double
    total = 0
    For quantidade = 1 To 3
        SomarItem total, quantidade
        Cells(quantidade, 1).Value = total
    Next quantidade
    ultimoTotal = total
    Range("B1").Value = total
End Sub

Private Sub SomarItem(ByRef total As Double, ByVal quantidade As Long)
    Dim preco As Double
    preco = 12.5
    total = total + quantidade * preco
End Sub
