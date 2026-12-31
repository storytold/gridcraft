Private changes As Long
Private Sub Worksheet_Change(ByVal Target As Range)
 If Target.Column < 5 Or Target.Column > 7 Then Exit Sub
 changes = changes + 1
 Application.EnableEvents = False
 Range("J1").Value = changes
 Application.EnableEvents = True
End Sub
