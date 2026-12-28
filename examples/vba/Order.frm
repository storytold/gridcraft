VERSION 5.00
Begin VB.UserForm Order
 Caption = "Order"
 ClientWidth = 7400
 ClientHeight = 4900
 Begin MSForms.Label Heading
 Caption = "Quantity and payment"
 Left = 300
 Top = 200
 Width = 6500
 End
 Begin MSForms.TextBox Quantity
 Text = "21"
 Left = 300
 Top = 850
 Width = 2600
 MaxLength = 8
 ControlTipText = "Enter the quantity"
 Tag = "quantity"
 End
 Begin MSForms.OptionButton Cash
 Caption = "Cash"
 GroupName = "payment"
 Value = -1
 Left = 300
 Top = 1600
 End
 Begin MSForms.OptionButton Card
 Caption = "Card"
 GroupName = "payment"
 Left = 3000
 Top = 1600
 End
 Begin MSForms.ToggleButton Discount
 Caption = "Discount"
 Left = 300
 Top = 2300
 Width = 2200
 End
 Begin MSForms.TextBox Notes
 MultiLine = -1
 MaxLength = 120
 Text = "Notes"
 Left = 3000
 Top = 2300
 Width = 3500
 Height = 1000
 End
 Begin MSForms.CommandButton Apply
 Caption = "Apply"
 Left = 300
 Top = 3700
 Width = 2200
 Height = 650
 End
 Begin MSForms.CommandButton Finish
 Caption = "Finish"
 Left = 3000
 Top = 3700
 Width = 2200
 Height = 650
 End
End
Private applied As Long
Private Sub Quantity_Change()
    If IsNumeric(Quantity.Value) Then Range("B2").Value = CDbl(Quantity.Value) * 2
End Sub
Private Sub Apply_Click()
    Static clicks As Long
    If Not IsNumeric(Quantity.Value) Then Exit Sub
    applied = applied + 1
    clicks = clicks + 1
    Range("A2").Value = CDbl(Quantity.Value)
    Range("C2").Value = applied
    Range("D2").Value = clicks
    If Cash.Value Then Range("E2").Value = "Cash" Else Range("E2").Value = "Card"
    Range("F2").Value = Discount.Value
    Range("A2").NumberFormat = "0.00"
    Range("A2").Font.Bold = True
End Sub
Private Sub Finish_Click()
    Me.Hide
End Sub
Private Sub UserForm_QueryClose(Cancel As Integer, CloseMode As Integer)
    If Not IsNumeric(Quantity.Value) Then Cancel = 1
End Sub
