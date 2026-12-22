VERSION 5.00
Begin VB.UserForm ContainerDemo
 Caption = "Clientes e pedidos"
 ClientWidth = 12000
 ClientHeight = 8400
 Begin MSForms.Frame Customers
  Caption = "Cliente"
  Left = 400
  Top = 400
  Width = 5200
  Height = 1800
  Begin MSForms.OptionButton Retail
   Caption = "Varejo"
   Left = 200
   Top = 500
  End
  Begin MSForms.OptionButton Wholesale
   Caption = "Atacado"
   Left = 2400
   Top = 500
  End
 End
 Begin MSForms.Frame Payment
  Caption = "Pagamento"
  Left = 6000
  Top = 400
  Width = 5200
  Height = 1800
  Begin MSForms.OptionButton Cash
   Caption = "À vista"
   Left = 200
   Top = 500
  End
  Begin MSForms.OptionButton Credit
   Caption = "A prazo"
   Left = 2400
   Top = 500
  End
 End
 Begin MSForms.MultiPage Tabs
  Left = 400
  Top = 2800
  Width = 10800
  Height = 4400
  Value = 0
  Begin MSForms.Page Products
   Caption = "Produtos"
   Begin MSForms.CommandButton AddProduct
    Caption = "Adicionar produto"
    Left = 400
    Top = 600
    Width = 3200
    Height = 600
   End
  End
  Begin MSForms.Page Summary
   Caption = "Resumo"
   Begin MSForms.Label Total
    Caption = "Total do pedido"
    Left = 400
    Top = 200
    Width = 4000
   End
   Begin MSForms.CommandButton Confirm
    Caption = "Confirmar pedido"
    Left = 400
    Top = 1000
    Width = 3200
    Height = 600
   End
  End
 End
End
Private hits As Long
Private storedPages As Object
Private Sub UserForm_Initialize()
 Set storedPages = Tabs.Pages
 Retail.Value = True
 Cash.Value = True
End Sub
Public Sub Abrir()
 Me.Show vbModeless
End Sub
Public Sub Inspecionar()
 Dim pages As Object
 Dim page As Object
 Set pages = Tabs.Pages
 Range("B1").Value = storedPages.Count
 Range("C1").Value = Tabs.Pages(1).Name
 Range("D1").Value = Customers.Controls.Count
 Range("E1").Value = Tabs.SelectedItem.Name
 Range("F1").Value = Tabs.Pages("Summary").Controls("Confirm").Parent.Name
 Range("H1").Value = Me.Controls(0).Name
 Range("I1").Value = Controls.Count
 For Each page In pages
  Range("G1").Value = page.Index
 Next page
End Sub
Private Sub Tabs_Change()
 hits = hits + 1
 Range("A1").Value = hits
End Sub
Private Sub AddProduct_Click()
 Range("A2").Value = "Produto adicionado"
End Sub
Private Sub Confirm_Click()
 Range("A3").Value = "Pedido confirmado"
End Sub
