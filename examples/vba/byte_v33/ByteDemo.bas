Option Explicit
Private payload() As Byte
Private flag As Byte

Sub Main()
    Dim e As Variant
    flag = True
    payload = "A" & ChrW(233)
    Range("A1").Value = flag
    Range("A2").Value = TypeName(payload)
    Range("A3").Value = VarType(payload)
    Range("A4").Value = payload(2)
    Range("A5").Value = CByte(5) Eqv e
    Range("A6").Value = TypeName(e Mod CByte(2))
End Sub

Sub InspectSaved()
    Dim decoded As String
    decoded = payload
    Range("B1").Value = decoded
    Range("B2").Value = TypeName(flag)
End Sub

Sub FailOverflow()
    Range("C1").Value = "pending"
    flag = 256
End Sub
