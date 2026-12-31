Option Explicit
Private Layout As Object
Public Sub Setup()
    Set Layout = ActiveSheet.PageSetup
    Columns("A:C").ColumnWidth = 18
    ThisWorkbook.Colors(5) = RGB(12, 34, 56)
    Range("A1").Value = "Paleta"
    Range("A1").Font.ColorIndex = 5
    Range("A2").Interior.ColorIndex = 5
    Range("A2").Borders(8).ColorIndex = 5
    ThisWorkbook.Colors(5) = RGB(70, 80, 90)
    With Layout
        .Orientation = 2
        .PaperSize = 9
        .LeftMargin = Application.InchesToPoints(0.5)
        .RightMargin = Application.CentimetersToPoints(1.27)
        .PrintArea = "A1:D8"
        .PrintTitleRows = "$1:$1"
        .LeftHeader = "GridCraft"
        .CenterHeader = "Relatório"
        .RightFooter = "&P / &N"
        .CenterHorizontally = True
        .Zoom = False
        .FitToPagesWide = 1
        .FitToPagesTall = False
    End With
    Range("B1").Value = Range("A1").Font.Color
    Range("B2").Value = Range("A2").Interior.Color
    Range("B3").Value = Range("A2").Borders(8).Color
    Range("B4").Value = Layout.Orientation
    Range("B5").Value = Layout.LeftMargin
    Range("B6").Value = Layout.CenterHeader
    Range("B7").Value = ThisWorkbook.Colors(5)
End Sub
Public Sub Again()
    Range("C1").Value = Layout.PaperSize
    Range("C2").Value = Range("A1").Font.ColorIndex
    Range("C3").Value = Range("A2").Borders(8).ColorIndex
End Sub
Public Sub Pdf()
    ActiveSheet.PrintOut PrintToFile:=True, PrToFileName:="GRIDCRAFT_OBJECTS_PDF_PATH"
End Sub
Public Sub FailedPrint()
    Pdf
    Range("Z1").Value = 1 / 0
End Sub
Public Sub Preview()
    ActiveSheet.PrintPreview
End Sub
