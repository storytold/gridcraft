Attribute VB_Name = "Easy59"
Option Explicit

' Original VBA regression example, MIT OR Apache-2.0.
' Run in a blank workbook. Writes A1:B6 and D1:D8.
Public Sub Example()
    Range("A1").Value = Weekday(DateSerial(2026, 12, 21), vbMonday)
    Range("A2").Value = MonthName(12)
    Range("A3").Value = WeekdayName(1, False, vbMonday)
    Range("A4").Value = Switch(False, "unused", True, "first", True, "later")
    Range("A5").Value = Join(Filter(Array("Alpha", "beta", "ALPINE"), "alp", True, vbTextCompare), ",")
    Range("A6").Value = Partition(22, 0, 99, 10)
    Range("B1:B6").ClearContents
    Range("B1").Value = "text"
    Range("B2").Formula = "=IF(1=1,"""",""x"")"
    Range("B3").Value = CVErr(xlErrDiv0)
    Range("B4").Value = True
    Range("B5").Value = 12
    Range("D1").Value = WorksheetFunction.CountA(Range("B1:B6"))
    Range("D2").Value = WorksheetFunction.CountA(Array("a", "", 3, True, CVErr(2007), Empty))
    Range("D3").Value = WorksheetFunction.CountA("abc", "", False, CVErr(2007))
    On Error Resume Next
    Error 11
    Range("D4").Value = Error()
    Range("D5").Value = Err.Number
    Err.Clear
    Range("D6").Value = Len(Error())
    Range("D7").Value = TypeName(Filter(Array("a"), "missing"))
    Range("D8").Value = UBound(Filter(Array("a"), "missing"))
End Sub
