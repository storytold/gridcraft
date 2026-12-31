Option Explicit
Private total As Currency

Public Sub InitializeMoney()
    total = 0.1@
End Sub

Public Sub AddMoney()
    total = total + 0.2@
    Range("A1").Value = total
    Range("A2").Value = CStr(total)
    Range("A3").Value = TypeName(total)
    Range("A4").Value = CStr(922337203685477.5807@)
End Sub

Public Sub OverflowRollsBack()
    total = 99@
    Range("B1").Value = total
    total = 922337203685477.5807@ + 0.0001@
End Sub
