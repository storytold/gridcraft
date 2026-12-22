Option Explicit
Private saved As Variant
Private items(1 To 2) As Variant

Function FailureValue() As Variant
    FailureValue = CVErr(2001)
End Function

Sub Main()
    saved = FailureValue()
    items(2) = CVErr(xlErrNA)
    Range("A1").Value = items(2)
    Range("A2").Value = "#N/A"
    Range("B1").Value = IsError(Range("A1").Value)
    Range("B2").Value = IsError(Range("A2").Value)
    Range("B3").Value = VarType(saved)
    Range("B4").Value = TypeName(saved)
    Range("B5").Value = CStr(saved)
    Range("B6").Value = CLng(saved)
    Range("B7").Value = Err.Number
    Range("B8").Value = WorksheetFunction.IfError(items(2), 99)
End Sub

Sub InspectSaved()
    Range("C1").Value = CLng(saved)
    Range("C2").Value = CLng(items(2))
    Range("C3").Value = IsError(items(2))
End Sub

Sub FailImplicit()
    Dim n As Long
    Range("D1").Value = "pending"
    n = saved
End Sub
