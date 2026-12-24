VERSION 5.00
Begin VB.UserForm Entry
 Caption = "VBA entry"
 ClientWidth = 6400
 ClientHeight = 3600
 Begin MSForms.Label Prompt
 Caption = "Amount"
 Left = 300
 Top = 300
 Width = 1400
 Height = 480
 End
 Begin MSForms.TextBox Amount
 Text = "21"
 Left = 1900
 Top = 300
 Width = 3600
 Height = 480
 End
 Begin MSForms.CommandButton Save
 Caption = "Write to A2"
 Left = 1900
 Top = 1100
 Width = 2500
 Height = 600
 End
 Begin MSForms.CheckBox Confirmed
 Caption = "Confirmed"
 Left = 1900
 Top = 2000
 Width = 2800
 Height = 480
 End
End
Private Sub UserForm_Initialize()
    Me.Amount.Value = "21"
End Sub
Private Sub Save_Click()
    ActiveSheet.Range("A2").Value = CDbl(Me.Amount.Value)
End Sub
Private Sub Amount_Change()
    ActiveSheet.Range("C2").Value = CDbl(Amount.Value) * 2
End Sub
Private Sub Confirmed_Click()
    Range("D2").Value = Me.Confirmed.Value
End Sub
