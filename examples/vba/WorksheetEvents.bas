Private hits As Long
Private Sub Worksheet_Change(ByVal Target As Range)
    If Target.Column <> 1 Then Exit Sub
    If Target.Value = 13 Then Err.Raise 513, "Worksheet", "Rejected input"
    If Target.Value = 99 Then
        Me.Range("A1").Value = 99
        Exit Sub
    End If
    hits = hits + 1
    Application.EnableEvents = False
    Cells(Target.Row, 2).Value = Target.Value * 2
    Range("C1").Value = hits
    Application.EnableEvents = True
End Sub
Private Sub Worksheet_SelectionChange(ByVal Target As Range)
    Application.EnableEvents = False
    Range("H1").Value = Target.Address
    Application.EnableEvents = True
End Sub
