Option Explicit
Type Bits
 n As Long
End Type
Type SingleValue
 n As Single
End Type
Private saved As String * 6
Sub Main()
 Dim bits As Bits, number As SingleValue, n As Long
 LSet saved="VBA"
 Range("A1").Value=saved
 RSet saved="x"
 Range("A2").Value=saved
 bits.n=1065353216
 LSet number=bits
 Range("A3").Value=number.n
 For n=1 To 2
  On n GoSub First,Second
 Next n
 On 2 GoTo Wrong,Chosen
Wrong:
 Err.Raise 5
Chosen:
 Range("A4").Value="selected"
 Exit Sub
First:
 Range("B1").Value=10
 Return
Second:
 Range("B2").Value=20
 Return
End Sub
Sub InspectSaved()
 Range("C1").Value=saved
End Sub
Sub Fail()
 LSet saved="break"
 Range("D1").Value="rollback"
 Err.Raise 5
End Sub
