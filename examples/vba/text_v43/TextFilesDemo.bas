Option Explicit
Sub Main()
  Dim texto As String, total As Long, resto As String, texto2 As String
  Dim flag As Boolean, nada As Variant, cod As Variant, vazio As Variant, meio As Variant
  Dim quando As Date, extra As Variant
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Output As #1
  Write #1, "Hello World", 234
  Write #1,
  Write #1, "campo", 42; "dois"
  Write #1, True, Null, CVErr(2001), Empty, 3.5
  Write #1, DateSerial(1900, 1, 1) + TimeSerial(6, 0, 0)
  Close #1
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #1
  Input #1, texto, total
  Range("A1").Value = texto
  Range("A2").Value = total
  Line Input #1, resto
  Range("A3").Value = Len(resto)
  Input #1, texto, total, texto2
  Range("A4").Value = texto
  Range("A5").Value = total
  Range("A6").Value = texto2
  Line Input #1, resto
  Range("A7").Value = Len(resto)
  Input #1, flag, nada, cod, vazio, meio
  Range("A8").Value = flag
  Range("A9").Value = TypeName(nada)
  Range("A10").Value = TypeName(cod)
  Range("A11").Value = Len(vazio)
  Range("A12").Value = TypeName(meio)
  Range("A13").Value = CLng(meio)
  Input #1, quando
  Range("A14").Value = quando = DateSerial(1900, 1, 1) + TimeSerial(6, 0, 0)
  On Error Resume Next
  Input #1, extra
  Range("A15").Value = Err.Number
  Err.Clear
  On Error GoTo 0
  Close #1
End Sub
Sub Wrap()
  Dim i As Integer, tudo As String, linha As String
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Output As #1
  Width #1, 5
  For i = 0 To 9
    Print #1, Chr(48 + i);
  Next i
  Print #1,
  Close #1
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #1
  Do While Not EOF(1)
    Line Input #1, linha
    tudo = tudo & "[" & linha & "]"
  Loop
  Range("B1").Value = tudo
  Close #1
End Sub
Sub Locks()
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Binary Lock Read Write As #1
  Range("C1").Value = 1
  On Error Resume Next
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #2
  Range("C2").Value = Err.Number
  Err.Clear
  Close #1
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input Shared As #1
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #2
  Range("C3").Value = Err.Number
  Err.Clear
  Close #1
  Close #2
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input Lock Write As #1
  Open "GRIDCRAFT_TEXT_DEMO_PATH" For Input As #2
  Range("C4").Value = Err.Number
  Err.Clear
  Close #1
  Close #2
  On Error GoTo 0
End Sub
