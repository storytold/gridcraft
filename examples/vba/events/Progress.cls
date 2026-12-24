Option Explicit
Implements IProgress
Public Event Changed(ByRef amount As Long)
Private current As Long
Private Property Get IProgress_Total() As Long
    IProgress_Total = current
End Property
Private Sub IProgress_Accept(ByRef amount As Long)
    current = current + amount
    RaiseEvent Changed(amount)
End Sub
