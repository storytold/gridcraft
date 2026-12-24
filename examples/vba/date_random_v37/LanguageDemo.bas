Option Explicit
Sub Main()
 Dim x As Single, y As Single
 Range("A1").Value=IsNumeric(DateSerial(2024,1,31))
 Range("A2").Value=Format(DateAdd(Date:=DateSerial(2024,1,31), Number:=1, Interval:="m"),"yyyy-mm-dd")
 Range("A3").Value=DateDiff("yyyy",DateSerial(2023,12,31),DateSerial(2024,1,1))
 Range("A4").Value=DatePart("ww",DateSerial(2021,1,1),vbMonday,vbFirstFourDays)
 Range("A5").Value=DatePart(Interval:="w",Date:=DateSerial(2024,1,1),FirstDayOfWeek:=vbMonday)
 Range("A6").Value=TypeName(Rnd())
 x=Rnd(-1): Randomize 42
 x=Rnd()
 y=Rnd(-1): Randomize 42
 y=Rnd()
 Range("A7").Value=(x=y)
 Range("A8").Value=TypeName(DateAdd("d",1,DateSerial(2024,1,1)))
 Range("A9").Value=DatePart("y",DateSerial(2024,3,1))
 Range("B1").Value=Rnd()
End Sub
Sub InspectSaved()
 Range("C1").Value=Rnd(0)
 Range("C2").Value=Rnd()
End Sub
Sub Fail()
 Dim x As Single
 x=Rnd()
 Range("D1").Value="rollback"
 Err.Raise 5
End Sub
