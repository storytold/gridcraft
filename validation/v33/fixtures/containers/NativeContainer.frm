VERSION 5.00
Begin {C62A69F0-16DC-11CE-9E98-00AA00574A4F} NativeContainer
 Caption = "Binary container demo"
 OleObjectBlob = "NativeContainer.frx":0000
End
Attribute VB_Name = "NativeContainer"
Option Explicit
Private Sub Save_Click()
 Range("A2").Value = CDbl(Amount.Value)
End Sub
Private Sub Tabs_Change()
 Range("A1").Value = Tabs.Value
End Sub
Private Sub Confirm_Click()
 Range("A3").Value = "Binary form confirmed"
End Sub
Private Sub Add_Click()
 Range("A4").Value = "Product added"
End Sub
Public Sub Abrir()
 Me.Show vbModeless
End Sub
Public Sub Inspecionar()
 Range("B1").Value = Me.Controls.Count
 Range("C1").Value = Tabs.Pages(0).Name
 Range("D1").Value = Group.Controls.Count
 Range("E1").Value = Tabs.Pages.Count
End Sub
