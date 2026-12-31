Option Explicit
Public Type Item
    Quantity As Long
    Code As String * 4
End Type
Private saved() As Item

Public Sub DemonstrarArrays()
    Fill saved
    Grow saved
    Range("A1").Value = saved(2).Quantity
    Range("B1").Value = saved(2).Code
    Range("C1").Value = UBound(saved)
End Sub

Private Sub Fill(ByRef rows() As Item)
    ReDim rows(1 To 2)
    rows(2).Quantity = 17
    rows(2).Code = "OK"
End Sub

Private Sub Grow(ByRef rows() As Item)
    ReDim Preserve rows(1 To 3)
    rows(2).Quantity = rows(2).Quantity + 1
End Sub

Public Sub AvancarArray()
    Grow saved
    Range("A2").Value = saved(2).Quantity
End Sub
