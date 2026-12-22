Option Explicit
Public Type Item
    Quantity As Long
    Code As String * 4
End Type
Private fixed(1 To 2) As Item
Private dynamic() As Item

Public Sub LimparArrays()
    fixed(1).Quantity = 42
    fixed(1).Code = "ABC"
    ReDim dynamic(2 To 3)
    dynamic(3).Quantity = 17
    ClearDynamic dynamic
    Erase fixed
    Range("A1").Value = fixed(1).Quantity
    Range("B1").Value = Asc(fixed(1).Code)
    Range("C1").Value = UBound(fixed)
    Range("D1").Value = IsArray(dynamic)
    On Error Resume Next
    Range("E1").Value = UBound(dynamic)
    Range("F1").Value = Err.Number
End Sub

Private Sub ClearDynamic(ByRef items() As Item)
    Erase items
End Sub

Public Sub ReutilizarArray()
    On Error Resume Next
    Range("A2").Value = UBound(dynamic)
    Range("B2").Value = Err.Number
    Err.Clear
    ReDim dynamic(4 To 5)
    dynamic(5).Quantity = 31
    Range("C2").Value = dynamic(5).Quantity
    Range("D2").Value = UBound(fixed)
End Sub
