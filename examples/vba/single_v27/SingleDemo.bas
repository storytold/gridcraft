Option Explicit
Private total As Single
Private large As Single
Private values() As Single

Sub InitializeSingle()
    total = 0.1!
    large = 16777216!
    ReDim values(1 To 2)
    values(1) = 1e-45!
End Sub

Sub Tick()
    total = total + 0.1!
    large = large + 1!
    values(2) = total
    Range("A1").Value = CDbl(total)
    Range("A2").Value = CStr(total)
    Range("A3").Value = TypeName(total)
    Range("A4").Value = CDbl(large)
    Range("A5").Value = TypeName(values)
    Range("A6").Value = VarType(values)
    Range("A7").Value = CDbl(values(1))
    Range("A8").Value = VarType(total)
End Sub

Sub FailOverflow()
    total = 99!
    Range("B1").Value = 99
    total = CSng("3.4028235e38")
End Sub

Sub InspectSaved()
    Range("C1").Value = CDbl(total)
    Range("C2").Value = CDbl(values(2))
End Sub
