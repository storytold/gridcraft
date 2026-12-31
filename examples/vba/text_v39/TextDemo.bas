Option Explicit
Private saved As String
Sub Main()
 Dim bytes() As Byte, text As String
 saved=StrConv("café",vbFromUnicode)
 bytes=saved
 Range("A1").Value=StrConv(bytes,vbUnicode)
 Range("A2").Value=LenB(saved)
 Open "GRIDCRAFT_TEXT_DEMO_PATH" For Output As #1
 Print #1,StrConv("oLÁ mUNDO",vbProperCase)
 Print #1,"A";Tab(5);"B",42;Null;CVErr(2001);Empty
 Print #1,
 Print #1,Spc(2);"fim";
 Close #1
 Open "GRIDCRAFT_TEXT_DEMO_PATH" For Append As #1
 Print #1,"+append"
 Close #1
 Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #1
 Line Input #1,text
 Range("B1").Value=text
 Line Input #1,text
 Range("B2").Value=text
 Line Input #1,text
 Range("B3").Value=Len(text)
 Line Input #1,text
 Range("B4").Value=text
 Range("B5").Value=EOF(1)
 text="kept"
 On Error Resume Next
 Line Input #1,text
 Range("C1").Value=Err.Number
 Range("C2").Value=text
 Err.Clear
 Print #1,"not writable"
 Range("C3").Value=Err.Number
 Close #1
End Sub
Sub Again()
 Range("D1").Value=StrConv(saved,vbUnicode)
 Range("D2").Value=LenB(saved)
End Sub
