VERSION 5.00
Begin VB.UserForm Produtos
 Caption = "Produtos — ADO / SQLite"
 ClientWidth = 6600
 ClientHeight = 3000
 Begin MSForms.Label Titulo
  Caption = "Consulta SQL com parâmetros e transações"
  Left = 180
  Top = 180
  Width = 6120
  Height = 360
 End
 Begin MSForms.ListBox Lista
  Left = 180
  Top = 720
  Width = 6120
  Height = 1440
  ColumnCount = 3
  ColumnWidths = "60;210;95"
 End
 Begin MSForms.CommandButton Atualizar
  Caption = "Atualizar preço"
  Left = 180
  Top = 2340
  Width = 1800
  Height = 420
 End
 Begin MSForms.CommandButton Excluir
  Caption = "Excluir segundo"
  Left = 2160
  Top = 2340
  Width = 1800
  Height = 420
 End
 Begin MSForms.CommandButton Fechar
  Caption = "Fechar"
  Left = 4140
  Top = 2340
  Width = 1800
  Height = 420
 End
End
Private Sub Atualizar_Click()
    Ado.AtualizarPreco
End Sub
Private Sub Excluir_Click()
    Ado.ExcluirSegundoProduto
End Sub
Private Sub Fechar_Click()
    Me.Hide
End Sub
