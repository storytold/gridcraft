Sub OpenBindings()
 Bound.Show vbModeless
End Sub
Sub OpenModal()
 Bound.Show
 Sheets("Data").Range("K8").Value = "done"
End Sub
Sub AssignBindings()
 Dim cached As Variant
 cached = Sheets("Data").Range("F1").Value
 Bound.Amount.Value = "updated"
 Sheets("Data").Range("K1").Value = Sheets("Data").Range("F1").Value
 Bound.Products.ListIndex = 2
 Sheets("Data").Range("K2").Value = Bound.Choice.Value
End Sub
Sub SuppressBindingEvents()
 Application.EnableEvents = False
 Bound.Amount.Value = "quiet"
 Application.EnableEvents = True
End Sub
Sub RejectBindings()
 Bound.Amount.Value = "rejected"
 Err.Raise 513, "Bindings", "Deliberate failure"
End Sub
