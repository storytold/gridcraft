Option Explicit
Private Type Receipt
    Code As String * 8
End Type
Private worker As Progress
Private audit As Audit
Private face As IProgress
Private report As Receipt
Public Sub DemonstrarEventos()
    If worker Is Nothing Then
        Set worker = New Progress
        Set audit = New Audit
        audit.Attach worker
        Set face = worker
    End If
    Dim amount As Long
    amount = 3
    face.Accept amount
    report.Code = "OK"
    Range("A1").Value = face.Total
    Range("C1").Value = amount
    Range("D1").Value = report.Code
    Range("E1").Value = (face Is worker)
End Sub
Public Sub TestarRollback()
    Dim amount As Long
    amount = 7
    face.Accept amount
    Range("Z1").Value = 1 / 0
End Sub
