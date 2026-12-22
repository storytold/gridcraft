Option Explicit
Sub Main()
 On Error Resume Next
 ChartObjects("Sales & Cost").Delete
 On Error GoTo 0
 Range("A1").Value="Item"
 Range("B1").Value="Sales"
 Range("C1").Value="Cost"
 Range("A2").Value="A"
 Range("B2").Value=3
 Range("C2").Value=2
 Range("A3").Value="B"
 Range("B3").Value=8
 Range("C3").Value=4
 Dim co As ChartObject, ch As Chart, ser As Series, count As Long
 Set co=ActiveSheet.ChartObjects.Add(Left:=80,Top:=40,Width:=320,Height:=200)
 co.Name="Sales & Cost"
 Set ch=co.Chart
 ch.SetSourceData Source:=Range("A1:C3"), PlotBy:=xlColumns
 ch.ChartType=xlLineMarkers
 ch.HasTitle=True
 ch.ChartTitle.Text="Monthly <sales>"
 ch.Legend.Position=xlLegendPositionTop
 Range("J1").Value=ChartObjects.Count
 Range("J2").Value=ch.SeriesCollection.Count
 Range("J3").Value=co.Name
 Range("J4").Value=ch.ChartTitle.Text
 Range("J5").Value=TypeName(ch)
 Range("J6").Value=(co Is ActiveSheet.ChartObjects("Sales & Cost"))
 For Each ser In ch.SeriesCollection
 count=count+1
 Next
 Range("J7").Value=count
 Range("J8").Value=ch.SeriesCollection("Sales").Name
 Range("J11").Value=TypeName(ch.ChartType)
 Range("J12").Value=TypeName(co.Index)
 co.Left=120
 co.Height=180
End Sub
