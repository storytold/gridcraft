' Original regression macros, MIT OR Apache-2.0. No external fixtures.
Option Explicit

Sub Aggregates()
    Range("A1").Value = 10
    Range("A2").Value = 20
    Range("A3").Formula = "=1/0"
    Dim f As Variant, n As Long, v As Variant
    On Error Resume Next
    v = WorksheetFunction.Sum(Range("A1:A3"))
    n = Err.Number
    Err.Clear
    Range("D1").Value = n
    v = WorksheetFunction.Average(Range("A1:A3"))
    n = Err.Number
    Err.Clear
    Range("D2").Value = n
    v = WorksheetFunction.Min(Range("A1:A3"))
    n = Err.Number
    Err.Clear
    Range("D3").Value = n
    v = WorksheetFunction.Max(Range("A1:A3"))
    n = Err.Number
    Err.Clear
    Range("D4").Value = n
    On Error GoTo 0
    Range("D5").Value = WorksheetFunction.Count(Range("A1:A3"))
    Range("D6").Value = WorksheetFunction.Sum(True, "2", 4)
    Range("D7").Value = WorksheetFunction.Sum(Array(True, "2", 4))
    Range("D8").Value = WorksheetFunction.Count(True, "2", "bad", CVErr(2007))
    Range("D9").Value = WorksheetFunction.CountA(Range("A1:A3"))
    Range("A3").Value = True
    Range("A4").Value = "50"
    Range("D10").Value = WorksheetFunction.Sum(Range("A1:A4"))
    Range("D11").Value = WorksheetFunction.Average(Range("A1:A4"))
    Range("D12").Value = WorksheetFunction.Min(Range("A1:A4"))
    Range("D13").Value = WorksheetFunction.Max(Range("A1:A4"))
End Sub

Sub Matrices()
    Dim a( -2 To -1, 7 To 9) As Variant, v As Variant
    a(-2, 7) = 10
    a(-2, 8) = 100
    a(-2, 9) = "first"
    a(-1, 7) = 20
    a(-1, 8) = 200
    a(-1, 9) = "a"";b,c"
    Range("A1:C2").Value = a
    v = Range("A1:C2").Value
    Range("F1").Value = WorksheetFunction.Index(v, 2, 2)
    Range("F2").Value = WorksheetFunction.VLookup(20, v, 2, False)
    Range("F3").Value = WorksheetFunction.Index(a, 2, 3)
    Range("F4").Value = WorksheetFunction.VLookup(10, a, 3, False)
    Range("F5").Value = WorksheetFunction.HLookup(100, a, 2, False)
    Range("F6").Value = WorksheetFunction.Index(Array(10, 20, 30), 1, 3)
    Range("F7").Value = WorksheetFunction.Index(Range("A1:C2"), 2, 2)
    Range("F8").Value = WorksheetFunction.VLookup(20, Range("A1:C2"), 2, False)
End Sub

Sub Formulas()
    Dim v As Variant
    Range("B2").ClearContents
    Range("A1").Value = 10
    Range("B1").Value = True
    Range("C1").Value = "text"
    Range("A2").Formula = "=A1*2"
    Range("C2").Value = CVErr(2007)
    v = Range("A1:C2").Formula
    Range("F1").Value = TypeName(v(1, 1))
    Range("F2").Value = v(1, 1)
    Range("F3").Value = TypeName(v(1, 2))
    Range("F4").Value = v(1, 2)
    Range("F5").Value = v(1, 3)
    Range("F6").Value = "formula:" & v(2, 1)
    Range("F7").Value = TypeName(v(2, 2))
    Range("F8").Value = Len(v(2, 2))
    Range("F9").Value = IsError(v(2, 3))
    Range("F10").Value = Range("A1").Formula
    Range("F11").Value = Range("A2").Value
    Range("A1").Value = 30
    Range("F12").Value = Range("A2").Value
    Range("F13").Value = "formula:" & Range("A2").Formula
End Sub
