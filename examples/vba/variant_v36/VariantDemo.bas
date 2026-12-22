Option Explicit
Private saved As Variant
Sub Main()
 Dim x As Variant, y As Variant, n As Long, s As String
 x=CInt(30000)
 saved=x+x
 Range("A1").Value=saved
 Range("A2").Value=TypeName(saved)
 x=10: y="2": n=10: s="10"
 Range("A3").Value=(x<y)
 Range("A4").Value=(n<y)
 Range("A5").Value=(s< CVar(2))
 Range("A6").Value=False And Null
 Range("A7").Value=True Or Null
 Range("A8").Value=IsNull(False Or Null)
 Range("A9").Value=False Imp Null
End Sub
Sub InspectSaved()
 Range("B1").Value=saved
 Range("B2").Value=TypeName(saved)
End Sub
Sub FailFixed()
 Dim n As Integer
 saved=1
 Range("C1").Value="rollback"
 n=CInt(30000)+CInt(30000)
End Sub
