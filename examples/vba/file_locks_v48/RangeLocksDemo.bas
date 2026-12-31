Option Explicit
' Original synthetic GridCraft example. Set the path and authorize that same file in the host.
Private Const DataPath As String = "GRIDCRAFT_LOCK_DEMO_PATH"
Sub Main()
 Dim b As Byte, wide As Long
 Open DataPath For Binary Shared As #1
 Open DataPath For Binary Shared As #2
 Lock #1, 3 To 5
 Get #2, 1, b
 Range("A1").Value=b
 wide=123456
 On Error Resume Next
 Get #2, 1, wide
 Range("A2").Value=Err.Number
 Range("B2").Value=wide
 Range("C2").Value=Seek(2)
 Err.Clear
 b=88
 Put #2, 3, b
 Range("A3").Value=Err.Number
 Err.Clear
 Put #2, 6, b
 Range("A4").Value=Err.Number
 Put #1, 3, b
 Unlock #1, 3 To 4
 Range("A5").Value=Err.Number
 Err.Clear
 Unlock #1, 3 To 5
 Get #2, 3, b
 Range("A6").Value=b
 Lock #2, To 2
 Lock #1, 2
 Range("A7").Value=Err.Number
 Err.Clear
 Unlock #1
 Lock #1, 2
 Range("B7").Value=Err.Number
 Err.Clear
 Unlock #2
 Lock #1, 2
 Range("A8").Value=Err.Number
 Unlock #1, 2
 Close
 On Error GoTo 0
 Open DataPath For Random Shared As #1 Len=4
 Open DataPath For Binary Shared As #2
 Lock #1, 2 To 3
 On Error Resume Next
 Put #2, 5, b
 Range("D1").Value=Err.Number
 Err.Clear
 Put #2, 12, b
 Range("D2").Value=Err.Number
 Err.Clear
 Put #2, 13, b
 Range("D3").Value=Err.Number
 Unlock #1, 2 To 3
 Put #2, 5, b
 Range("D4").Value=Err.Number
 Close
 On Error GoTo 0
 Open DataPath For Input Shared As #1
 Open DataPath For Binary Shared As #2
 Lock #1, 7 To 9
 On Error Resume Next
 Get #2, 1, b
 Range("E1").Value=Err.Number
 Err.Clear
 Unlock #1, 99
 Get #2, 1, b
 Range("E2").Value=Err.Number
 Close
End Sub
Sub Hold()
 Open DataPath For Binary Shared As #1
 Lock #1, 2 To 4
End Sub
Sub ProbeAndClose()
 Dim b As Byte
 Open DataPath For Binary Shared As #2
 On Error Resume Next
 Get #2, 2, b
 Range("F1").Value=Err.Number
 Err.Clear
 Close #1
 Get #2, 2, b
 Range("F2").Value=Err.Number
 Close
End Sub
