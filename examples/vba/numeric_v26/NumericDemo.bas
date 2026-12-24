Option Explicit
Private total As Variant
Private sequence As LongLong
Private ids() As LongPtr

Sub InitializeNumbers()
    total = CDec("0.1")
    sequence = CLngLng("9007199254740993")
    ReDim ids(1 To 2)
    ids(1) = sequence
End Sub

Sub Tick()
    total = total + CDec("0.2")
    sequence = sequence + CLngLng(1)
    Range("A1").Value = total
    Range("A2").Value = CStr(total)
    Range("A3").Value = TypeName(total)
    Range("A4").Value = CStr(sequence)
    Range("A5").Value = CStr(ids(1))
    Range("A6").Value = CStr(CDec("79228162514264337593543950335"))
    Range("A7").Value = VarType(sequence)
End Sub

Sub FailOverflow()
    total = CDec("99")
    Range("B1").Value = 99
    sequence = CLngLng("9223372036854775808")
End Sub

Sub InspectSaved()
    Range("C1").Value = CStr(total)
    Range("C2").Value = CStr(sequence)
End Sub
