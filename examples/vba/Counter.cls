Private total As Long
Private Sub Class_Initialize()
    total = 1
End Sub
Property Get Value() As Long
    Value = total
End Property
Property Let Value(ByVal amount As Long)
    total = amount
End Property
Sub Add(ByRef amount As Long)
    total = total + amount
    amount = amount + 1
End Sub
Sub Tick()
    Static calls As Long
    calls = calls + 1
    total = total + calls
End Sub
