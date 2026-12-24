Option Explicit
Private Type Entry
    Quantity As Long
    Code As String * 4
End Type
Private saved As Entry
Private Const DataFile As String = "GRIDCRAFT_BINARY_DEMO_PATH"
Public Sub GravarELer()
    Dim channel As Integer
    channel = FreeFile
    Open DataFile For Binary As #channel
    saved.Quantity = 42
    saved.Code = "café"
    Put #channel, 1, saved
    saved.Quantity = 0
    saved.Code = ""
    Get #channel, 1, saved
    Range("A1").Value = saved.Quantity
    Range("B1").Value = saved.Code
    Range("C1").Value = LOF(channel)
    Range("D1").Value = Seek(channel)
    Close #channel
End Sub
Public Sub LerNovamente()
    Dim channel As Integer
    channel = FreeFile
    Open DataFile For Binary Access Read As #channel
    Get #channel, 1, saved
    Range("A2").Value = saved.Quantity
    Range("B2").Value = saved.Code
    Close
End Sub
Public Sub TestarRandom()
    Dim channel As Integer
    channel = FreeFile
    Open DataFile For Random As #channel Len = Len(saved)
    saved.Quantity = 57
    saved.Code = "OK"
    Put #channel, 3, saved
    saved.Quantity = 0
    Get #channel, 3, saved
    Range("A3").Value = saved.Quantity
    Range("B3").Value = LOF(channel)
    Range("C3").Value = Seek(channel)
    Close
End Sub
