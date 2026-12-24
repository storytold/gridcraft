Private hits As Long
Public allowClose As Boolean
Private Sub Workbook_Open()
    DataCode.Range("G1").Value = "opened"
End Sub
Private Sub Workbook_SheetChange(ByVal Sh As Object, ByVal Target As Range)
    If Target.Column <> 1 Then Exit Sub
    hits = hits + 1
    Application.EnableEvents = False
    Sh.Range("D1").Value = Target.Address
    Sh.Range("E1").Value = Sh.Name
    Sh.Range("F1").Value = hits
    Application.EnableEvents = True
End Sub
Private Sub Workbook_BeforeClose(Cancel As Boolean)
    Cancel = Not allowClose
End Sub
