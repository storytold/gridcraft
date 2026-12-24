Option Explicit
Private original As PublicRecords.Item
Private boxed As Variant
Public Sub CopiarType()
    original.Quantity = 7
    original.Code = "ABC"
    boxed = original
    original.Quantity = 19
    Range("A1").Value = boxed.Quantity
    Range("B1").Value = VarType(boxed)
    Range("C1").Value = TypeName(boxed)
End Sub
Public Sub LerCopia()
    Dim restored As PublicRecords.Item
    restored = boxed
    Range("A2").Value = restored.Quantity
    Range("B2").Value = restored.Code
End Sub
