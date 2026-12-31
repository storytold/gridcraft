Option Explicit
Private regex As Object
Public Sub DemonstrarCom()
    Set regex = CreateObject("VBScript.RegExp")
    regex.Pattern = "[0-9]+"
    regex.Global = True
    Range("A1").Value = regex.Test("Produto 42")
    Range("A2").Value = regex.Replace("Produto 42", "#")
    Dim encontrados As Object
    Set encontrados = regex.Execute("Produto 42")
    Range("A3").Value = encontrados.Count
    Range("A4").Value = encontrados.Item(0).Value
End Sub
Public Sub RetomarCom()
    Range("B1").Value = regex.Pattern
    Range("B2").Value = regex.Test("Pedido 100")
End Sub
