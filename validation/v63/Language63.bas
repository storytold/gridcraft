' Original language regressions, MIT OR Apache-2.0. ASCII source is portable in OVBA code pages.
Option Explicit
Private savedHigh As String
Private savedOdd As String
Const EpochDay As Date = #12/22/2026#
Function LiteralDefault(Optional d As Date=#12/22/2026 8:30 PM#) As Date
    LiteralDefault=d
End Function
Sub Dates()
    Range("D1").Value=TypeName(EpochDay)
    Range("D2").Value=VarType(#2026-12-22#)
    Range("D3").Value=EpochDay=#2026/12/22#
    Range("D4").Value=Hour(LiteralDefault())
    Range("D5").Value=Year(#1/1/29#)
    Range("D6").Value=Year(#1/1/30#)
    Range("D7").Value=CDbl(#12/29/1899 6:00 AM#)
    Range("D8").Value=TypeName(1#)
    Range("D9").Value=Day(#12/22/2026#+1)
    Range("D10").Value=Month(#February 12, 1969#)
End Sub
Sub UnicodePrepare()
    Dim s As String, hi As String, lo As String
    hi=ChrW(-10179)
    lo=ChrW(-8704)
    s="A" & hi & lo & "B"
    Range("F1").Value=Len(s)
    Range("F2").Value=Len(Left(s,3))
    Range("F3").Value=Mid(s,4,1)
    Range("F4").Value=InStr(s,"B")
    Range("F5").Value=AscW(Mid(s,2,2))
    Range("F6").Value=(Left(s,2)+Right(s,2))=s
    Range("F7").Value=AscW(ChrW(-1))
    Range("F8").Value=StrComp(hi,ChrW(-10178),vbBinaryCompare)
    savedHigh=Mid(s,2,1)
    savedOdd=ChrB(0) & ChrB(255) & ChrB(65)
End Sub
Sub ReadBack()
    Range("F9").Value=AscW(savedHigh)
    Range("F10").Value=Len(savedHigh)
    Range("F11").Value=LenB(savedOdd)
    Range("F12").Value=AscB(MidB(savedOdd,2,1))
End Sub
Sub BytesAndColor()
    Dim s As String, v As Variant, n As Long
    s=ChrB(0) & ChrB(255) & ChrB(65)
    Range("H1").Value=LenB(s)
    Range("H2").Value=AscB(LeftB$(String:=s,Length:=1))
    Range("H3").Value=AscB(RightB(s,1))
    Range("H4").Value=InStrB(s,ChrB(255))
    Range("H5").Value=(LeftB(s,2) & RightB(s,1))=s
    Range("H6").Value=QBColor(Color:=12)=RGB(255,0,0)
    Range("H7").Value=QBColor(15)=RGB(255,255,255)
    Range("H8").Value=InStrB("ABC","B")
    Range("H9").Value=IsNull(Left(Null,1))
    On Error Resume Next
    v=ChrW(65536)
    n=Err.Number
    Err.Clear
    Range("H10").Value=n
    v=QBColor(16)
    n=Err.Number
    Err.Clear
    Range("H11").Value=n
    On Error GoTo 0
End Sub
