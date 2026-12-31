Attribute VB_Name = "Pivot55"
Option Explicit

Public Sub BuildSalesPivotDemo()
    Dim wsData As Worksheet
    Dim wsOut As Worksheet
    Dim pc As PivotCache
    Dim pt As PivotTable
    Dim df As PivotField

    Set wsData = ActiveSheet
    wsData.Range("A1:D1").Value = Array("Region", "Quarter", "Product", "Sales")
    wsData.Range("A2:D2").Value = Array("East", "Q1", "Widget", 100)
    wsData.Range("A3:D3").Value = Array("East", "Q2", "Gadget", 250)
    wsData.Range("A4:D4").Value = Array("West", "Q1", "Widget", 150)
    wsData.Range("A5:D5").Value = Array("West", "Q2", "Gadget", 300)
    wsData.Range("A6:D6").Value = Array("North", "Q1", "Widget", 300)
    wsData.Range("A7:D7").Value = Array("East", "Q2", "Widget", 200)

    Set wsOut = ThisWorkbook.Worksheets.Add
    wsOut.Name = "PivotSummary"

    Set pc = ThisWorkbook.PivotCaches.Create( _
        SourceType:=xlDatabase, _
        SourceData:=wsData.Range("A1:D7") _
    )
    Set pt = pc.CreatePivotTable( _
        TableDestination:=wsOut.Range("A3"), _
        TableName:="SalesPivot" _
    )

    pt.PivotFields("Region").Orientation = xlRowField
    pt.PivotFields("Quarter").Orientation = xlColumnField
    pt.PivotFields("Product").Orientation = xlPageField
    Set df = pt.AddDataField(pt.PivotFields("Sales"), "Total Sales", xlSum)
    df.NumberFormat = "#,##0"

    pt.RowAxisLayout xlTabularRow
    pt.RowGrand = True
    pt.ColumnGrand = True
    pt.TableStyle2 = "PivotStyleMedium9"
    pt.PivotFields("Region").AutoSort xlDescending, "Total Sales"

    pt.CalculatedFields.Add "Tax", "=Sales*0.1"
    pt.PivotFields("Tax").Orientation = xlDataField

    wsOut.Range("H1").Value = pt.GetPivotData("Total Sales", "Region", "East").Value
    wsOut.Range("H2").Value = pt.GetPivotData("Sum of Tax", "Region", "North").Value
    ThisWorkbook.RefreshAll
End Sub
