Option Explicit
Private WithEvents feed As Progress
Public Sub Attach(ByVal source As Progress)
    Set feed = source
End Sub
Private Sub feed_Changed(ByRef amount As Long)
    Range("B1").Value = Range("B1").Value + 1
    amount = amount + 1
End Sub
