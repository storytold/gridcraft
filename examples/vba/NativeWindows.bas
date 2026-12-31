Option Explicit
Private Declare PtrSafe Function ProcessId Lib "kernel32.dll" Alias "GetCurrentProcessId" () As Long
Private Declare PtrSafe Function ThreadId Lib "kernel32" Alias "GetCurrentThreadId" () As Long
Private Declare PtrSafe Function Ticks Lib "kernel32" Alias "GetTickCount" () As Long
Private Declare PtrSafe Sub Wait Lib "kernel32" Alias "Sleep" (ByVal milliseconds As Long)
Public Sub DemonstrarWindows()
    Range("A1").Value = ProcessId()
    Range("B1").Value = ThreadId()
    Range("C1").Value = Ticks()
    Wait 1
End Sub
