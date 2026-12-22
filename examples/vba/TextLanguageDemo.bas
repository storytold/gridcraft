Option Explicit
Option Compare Text

Private codigo As String

Sub DemonstrarTexto()
    Dim partes As Variant
    codigo = "ITEM-000"
    Mid(codigo, 6, 3) = "123"
    partes = Split("MadeiraXCliente", "x", Compare:=vbTextCompare)
    Range("A1").Value = codigo
    Range("A2").Value = partes(1)
    Range("A3").Value = InStrRev("abAB", "ab", Compare:=vbTextCompare)
    Range("A4").Value = Replace("ABab", "ab", "x", Count:=1, Compare:=vbTextCompare)
End Sub
