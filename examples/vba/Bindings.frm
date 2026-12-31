VERSION 5.00
Begin VB.UserForm Bound
 Caption = "Worksheet bindings"
 ClientWidth = 7200
 ClientHeight = 4800
 Begin MSForms.ListBox Products
 Left = 240
 Top = 240
 Width = 6000
 Height = 2000
 ColumnCount = 2
 BoundColumn = 1
 TextColumn = 2
 ColumnWidths = "70;200"
 ColumnHeads = True
 RowSource = "Data!A2:B4"
 ControlSource = "Data!E1"
 End
 Begin MSForms.ComboBox Choice
 Left = 240
 Top = 2520
 Width = 6000
 Height = 480
 ColumnCount = 2
 BoundColumn = 1
 TextColumn = 2
 RowSource = "Data!A2:B4"
 ControlSource = "Data!E1"
 End
 Begin MSForms.TextBox Amount
 Left = 240
 Top = 3240
 Width = 3200
 ControlSource = "Data!F1"
 End
 Begin MSForms.CheckBox Flag
 Caption = "Enabled"
 Left = 3840
 Top = 3240
 ControlSource = "Data!G1"
 End
 Begin MSForms.CommandButton Finish
 Caption = "Finish"
 Left = 240
 Top = 3960
 End
End
Private changes As Long
Private Sub Amount_Change()
 changes = changes + 1
 Sheets("Data").Range("L1").Value = changes
End Sub
Private Sub Finish_Click()
 Me.Hide
End Sub
