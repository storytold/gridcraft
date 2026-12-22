Option Explicit

Private Type Produto
    Nome As String
    Quantidade As Long
    Preco As Double
End Type

Public Sub DemonstrarLinguagem()
    Dim pedido As Produto, copia As Produto
    Dim total As Double, divisor As Double
    pedido.Nome = "Madeira"
    pedido.Quantidade = 3
    pedido.Preco = 12.5
    copia = pedido
    copia.Quantidade = 9
    On Error GoTo Corrigir
    divisor = 0
    total = pedido.Preco / divisor
    GoSub Gravar
    Exit Sub
Corrigir:
    divisor = 2
    Resume
Gravar:
    Range("A1").Value = pedido.Nome
    Range("B1").Value = pedido.Quantidade
    Range("C1").Value = copia.Quantidade
    Range("D1").Value = total
    Return
End Sub
