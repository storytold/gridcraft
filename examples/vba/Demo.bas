Option Explicit
Sub Fill()
    Dim i As Long
    For i = 1 To 5
        If i > 1 Then Cells(i, 1).Value = i * 7
    Next i
    Range("B2").Formula = "=A2*2"
End Sub
Sub OpenEntry()
    Entry.Show vbModeless
End Sub
