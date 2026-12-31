Option Explicit
Public Amount As Double
Public LastNote As String

Public Sub Add(ByVal value As Double, Optional ByVal note As String = "")
    Amount = Amount + value
    LastNote = note
End Sub

Public Property Get NextCustomer() As EditorCustomer
    Set NextCustomer = Me
End Property
