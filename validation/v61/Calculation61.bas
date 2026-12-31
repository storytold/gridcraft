' Original regression macros, MIT OR Apache-2.0. No external fixtures.
Option Explicit

Sub ManualAndExplicit()
    Dim v As Variant, n As Long
    Range("A1").Value = 2
    Range("B1").Formula = "=A1*2"
    Range("C1").Formula = "=B1+1"
    Range("D1").Value = Application.Calculation
    Application.Calculation = xlCalculationManual
    Range("A1").Value = 10
    Range("D2").Value = Range("B1").Value
    Range("B1").Calculate
    Range("D3").Value = Range("B1").Value
    Range("D4").Value = Range("C1").Value
    ActiveSheet.Calculate
    Range("D5").Value = Range("C1").Value
    Range("A1").Value = 11
    Calculate
    Range("D6").Value = Range("C1").Value
    Range("A1").Value = 12
    Application.Calculation = xlCalculationAutomatic
    Range("D7").Value = Range("C1").Value
    Application.Calculation = xlCalculationSemiautomatic
    Range("D8").Value = Application.Calculation
    Application.Calculation = xlCalculationAutomatic
    On Error Resume Next
    Application.Calculation = 99
    n = Err.Number
    Err.Clear
    On Error GoTo 0
    Range("D9").Value = n
    Range("D10").Value = Application.Calculation
End Sub

Sub Scoped()
    Dim one As Worksheet, two As Worksheet
    Set one = ThisWorkbook.Worksheets(1)
    Set two = ThisWorkbook.Worksheets(2)
    one.Range("A1").Value = 2
    one.Range("B1").Formula = "=A1*2"
    one.Range("C1").Formula = "=B1+1"
    two.Range("A1").Value = 3
    two.Range("B1").Formula = "=A1*3"
    Application.Calculation = xlCalculationManual
    one.Range("A1").Value = 10
    two.Range("A1").Value = 20
    two.Calculate
    one.Range("D1").Value = one.Range("B1").Value
    one.Range("D2").Value = two.Range("B1").Value
    one.Range("B:B").Calculate
    one.Range("D3").Value = one.Range("B1").Value
    one.Range("D4").Value = one.Range("C1").Value
    one.Rows(1).Calculate
    one.Range("D5").Value = one.Range("C1").Value
    one.Range("D6").Value = Application.Calculation
End Sub

Sub MultipleBooks()
    Dim first As Workbook, other As Workbook
    Set first = ThisWorkbook
    first.Worksheets(1).Range("A1").Value = 2
    first.Worksheets(1).Range("B1").Formula = "=A1*2"
    Application.Calculation = xlCalculationManual
    Set other = Workbooks.Add
    other.Worksheets(1).Range("A1").Value = 3
    other.Worksheets(1).Range("B1").Formula = "=A1*3"
    first.Worksheets(1).Range("A1").Value = 10
    other.Worksheets(1).Range("A1").Value = 20
    first.Worksheets(1).Range("D1").Value = first.Worksheets(1).Range("B1").Value
    first.Worksheets(1).Range("D2").Value = other.Worksheets(1).Range("B1").Value
    Application.Calculate
    first.Worksheets(1).Range("D3").Value = first.Worksheets(1).Range("B1").Value
    first.Worksheets(1).Range("D4").Value = other.Worksheets(1).Range("B1").Value
    first.Worksheets(1).Range("A1").Value = 11
    other.Worksheets(1).Range("A1").Value = 21
    Application.Calculation = xlCalculationAutomatic
    first.Worksheets(1).Range("D5").Value = first.Worksheets(1).Range("B1").Value
    first.Worksheets(1).Range("D6").Value = other.Worksheets(1).Range("B1").Value
End Sub

Sub SetManual()
    Application.Calculation = xlCalculationManual
End Sub
Sub ReadMode()
    ThisWorkbook.Worksheets(1).Range("Z1").Value = Application.Calculation
End Sub
Sub Failure()
    Application.Calculation = xlCalculationManual
    ThisWorkbook.Worksheets(1).Range("A1").Value = 999
    Application.Calculate
    Err.Raise 5
End Sub
Sub WaitForCancel()
    Application.Calculation = xlCalculationManual
    ThisWorkbook.Worksheets(1).Range("A1").Value = 999
    Application.Calculate
    Do
        DoEvents
    Loop
End Sub
