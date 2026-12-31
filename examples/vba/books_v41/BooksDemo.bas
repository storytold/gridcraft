Option Explicit

Sub Export()
    Dim output As Object
    ThisWorkbook.Worksheets(1).Range("A1").Value = 21
    ThisWorkbook.Worksheets(1).Range("B1").Formula = "=A1*2"
    ThisWorkbook.Worksheets(1).Range("A1").Font.Bold = True
    Set output = Workbooks.Add(xlWBATWorksheet)
    ThisWorkbook.Worksheets(1).Range("A1:B1").Copy Destination:=output.Worksheets(1).Range("C3")
    output.SaveAs Filename:=ThisWorkbook.Path & "/MultiWorkbook-v41-Result.xlsx", FileFormat:=xlOpenXMLWorkbook
    ThisWorkbook.Worksheets(1).Range("D1").Value = output.Name
    ThisWorkbook.Worksheets(1).Range("E1").Value = Workbooks.Count
    output.Close SaveChanges:=True
    ThisWorkbook.Activate
End Sub

Sub Import()
    Dim inputBook As Object
    Set inputBook = Workbooks.Open(Filename:=ThisWorkbook.Path & "/MultiWorkbook-v41-Result.xlsx", UpdateLinks:=0, ReadOnly:=True)
    inputBook.Worksheets(1).Range("C3:D3").Copy Destination:=ThisWorkbook.Worksheets(1).Range("G1")
    ThisWorkbook.Worksheets(1).Range("F1").Value = inputBook.ReadOnly
    inputBook.Close SaveChanges:=False
    ThisWorkbook.Activate
End Sub
