VERSION 5.00
Begin VB.UserForm Products
 Caption = "Products - VBA ListBox demo"
 ClientWidth = 8400
 ClientHeight = 5800
 Begin MSForms.Label Heading
 Caption = "ID         Product                      Price"
 Left = 300
 Top = 200
 Width = 7600
 End
 Begin MSForms.ListBox Catalog
 Left = 300
 Top = 800
 Width = 7600
 Height = 2000
 ColumnCount = 3
 ColumnWidths = "55;210;90"
 BoundColumn = 1
 TextColumn = 2
 End
 Begin MSForms.ListBox Tags
 Left = 300
 Top = 3200
 Width = 3400
 Height = 1400
 MultiSelect = 1
 End
 Begin MSForms.ComboBox Category
 Left = 4200
 Top = 3200
 Width = 3500
 End
 Begin MSForms.CommandButton Save
 Caption = "Write selection to E2:H2"
 Left = 4200
 Top = 4000
 Width = 3500
 Height = 700
 End
End
Private Sub UserForm_Initialize()
    Catalog.List = Range("A1:C3").Value
    Catalog.ListIndex = 1
    Tags.AddItem "Available"
    Tags.AddItem "Promotion"
    Tags.AddItem "Available"
    Tags.Selected(0) = True
    Category.AddItem "Retail"
    Category.AddItem "Wholesale"
    Category.ListIndex = 0
End Sub
Private Sub Catalog_Change()
    Range("E2").Value = Catalog.Value
    Range("F2").Value = Catalog.Column(2)
End Sub
Private Sub Catalog_Click()
    Range("I2").Value = Range("I2").Value + 1
End Sub
Private Sub Save_Click()
    Dim i As Long
    Dim count As Long
    count = 0
    For i = 0 To Tags.ListCount - 1
        If Tags.Selected(i) Then count = count + 1
    Next i
    Range("E2").Value = Catalog.Value
    Range("F2").Value = Catalog.Column(2)
    Range("G2").Value = Category.Value
    Range("H2").Value = count
End Sub
