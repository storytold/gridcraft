Option Explicit
Private destination As Object
Private held As Object

Sub Export()
    Application.EnableEvents = False
    With ThisWorkbook.Worksheets("CopyData")
        .Range("A1").Value = 21
        .Range("B1").Formula = "=A1*2"
        .Range("A1").Font.Bold = True
    End With
    ThisWorkbook.Worksheets("MoveData").Range("A1").Value = 77
    Set held = ThisWorkbook.Worksheets("MoveData").Range("F1")
    ThisWorkbook.Worksheets("CopyData").Copy
    Set destination = ActiveWorkbook
    ThisWorkbook.Worksheets("MoveData").Move After:=destination.Worksheets(1)
    held.Value = 88
    Application.EnableEvents = True
    ThisWorkbook.Worksheets("Keep").Range("A1").Value = 21
    ThisWorkbook.Worksheets("Keep").Range("B1").Formula = "=$A$1*2"
    ThisWorkbook.Worksheets("Keep").Range("A1:B1").Cut Destination:=destination.Worksheets("MoveData").Range("C3")
    destination.SaveAs Filename:=ThisWorkbook.Path & "/MultiWorkbook-v42-Result.xlsm", FileFormat:=52
    ThisWorkbook.Activate
End Sub

Sub Again()
    held.Value = 99
    destination.Save
    destination.Close SaveChanges:=False
    ThisWorkbook.Activate
End Sub

Sub Import()
    Set destination = Workbooks.Open(Filename:=ThisWorkbook.Path & "/MultiWorkbook-v42-Result.xlsm", UpdateLinks:=0, ReadOnly:=True)
    ThisWorkbook.Worksheets("Keep").Range("H1").Value = destination.ReadOnly
    ThisWorkbook.Worksheets("Keep").Range("H2").Value = destination.Worksheets("MoveData").Range("F1").Value
    ThisWorkbook.Worksheets("Keep").Range("H3").Value = destination.Worksheets("CopyData").Range("B1").Value
    destination.Close SaveChanges:=False
    ThisWorkbook.Activate
End Sub

Sub Check()
    ThisWorkbook.Worksheets("Keep").Range("I1").Value = (ThisWorkbook.Worksheets("Keep").Range("H2").Value = 99)
End Sub
