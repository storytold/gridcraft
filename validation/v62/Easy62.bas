' Original regression macros, MIT OR Apache-2.0. No external fixtures.
Option Explicit
Sub FormulaFlags()
    Range("A1").Value = 10
    Range("A2").Formula = "=A1*2"
    Range("A3").Formula = "="""""
    Range("D1").Value = Range("A1").HasFormula
    Range("D2").Value = Range("A2").HasFormula
    Range("D3").Value = Range("A2:A3").HasFormula
    Range("D4").Value = IsNull(Range("A1:A3").HasFormula)
    Range("D5").Value = Range("Z1:Z2").HasFormula
    Range("D6").Value = IsNull(Columns("A").HasFormula)
    Range("D7").Value = IsNull(Union(Range("A1"),Range("A2")).HasFormula)
    Range("D8").Value = Range("A3").HasFormula
    Range("A2").Value = 0
    Range("D9").Value = Range("A2").HasFormula
End Sub
Sub WorksheetFunctions()
    Range("A1").Value = "apple"
    Range("A2").Value = "pear"
    Range("A3").Value = "apple"
    Range("B1").Value = 5
    Range("B2").Value = 10
    Range("B3").Value = 20
    Range("C1").Value = 1
    Range("C2").Value = 1
    Range("C3").Value = 2
    Range("F1").Value = WorksheetFunction.SumIfs(Range("B1:B3"),Range("A1:A3"),"apple")
    Range("F2").Value = WorksheetFunction.SumIfs(Range("B1:B3"),Range("A1:A3"),"apple",Range("C1:C3"),">1")
    Range("F3").Value = WorksheetFunction.CountIfs(Range("A1:A3"),"a*",Range("B1:B3"),">=5")
    Range("F4").Value = WorksheetFunction.SumProduct(Range("B1:B3"),Range("C1:C3"))
    Range("F5").Value = WorksheetFunction.Text(12.5,"0.00")
    Range("F6").Value = WorksheetFunction.SumProduct(Array(1,2,3),Array(4,5,6))
    Range("F7").Value = WorksheetFunction.SumProduct(Range("B1:C3").Value,Range("B1:C3").Value)
    Dim v As Variant, n As Long
    On Error Resume Next
    v = WorksheetFunction.CountIfs(Range("A1:A3"),"apple",Range("B1:B2"),">0")
    n = Err.Number
    Err.Clear
    Range("F8").Value = n
    v = WorksheetFunction.SumProduct(Array(1,2),Array(3))
    n = Err.Number
    Err.Clear
    Range("F9").Value = n
    v = WorksheetFunction.SumIfs(Array(1,2),Range("A1:A2"),"apple")
    n = Err.Number
    Err.Clear
    Range("F10").Value = n
    v = WorksheetFunction.Text(CVErr(2007),"0.00")
    n = Err.Number
    Err.Clear
    Range("F11").Value = n
    On Error GoTo 0
End Sub
Sub Protection()
    Range("D1:D12").Locked = False
    Range("A1").Formula = "=1+2"
    Range("A1").Locked = False
    Range("A2").Locked = True
    Range("A1").FormulaHidden = True
    Range("A2").FormulaHidden = False
    Range("D1").Value = Range("A1").Locked
    Range("D2").Value = Range("A2").Locked
    Range("D3").Value = IsNull(Range("A1:A2").Locked)
    Range("D4").Value = Range("A1").FormulaHidden
    Range("D5").Value = Range("A2").FormulaHidden
    Range("D6").Value = IsNull(Range("A1:A2").FormulaHidden)
    Range("D7").Value = IsNull(Union(Range("A1"),Range("A2")).Locked)
    ActiveSheet.Protect AllowFormattingCells:=True
    Dim n As Long, v As Variant
    On Error Resume Next
    Range("A2").Value = 99
    ' Value writes are queued; this read forces the existing synchronization boundary.
    v = Range("A2").Value
    n = Err.Number
    Err.Clear
    Range("D8").Value = n
    Range("A2").Locked = False
    n = Err.Number
    Err.Clear
    Range("D9").Value = n
    Range("A2").FormulaHidden = True
    n = Err.Number
    Err.Clear
    Range("D10").Value = n
    On Error GoTo 0
End Sub
Sub Depreciation()
    Range("F1").Value = SLN(12000,2000,5)
    Range("F2").Value = SYD(12000,2000,5,1)
    Range("F3").Value = SYD(12000,2000,5,5)
    Range("F4").Value = SLN(Life:=5,Salvage:=2000,Cost:=12000)
    Range("F5").Value = TypeName(SLN(100,0,5))
    Dim v As Variant, n As Long
    On Error Resume Next
    v = SYD(100,0,5,6)
    n = Err.Number
    Err.Clear
    Range("F6").Value = n
    v = SLN(100,0,0)
    n = Err.Number
    Err.Clear
    Range("F7").Value = n
    On Error GoTo 0
End Sub
