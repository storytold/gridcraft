# UserForm worksheet bindings

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-09 (America/Sao_Paulo). Milestone v7 requires both builds:
UserForms protocol 8 and runtime checkpoint schema 4.

| Property | Supported behavior |
|---|---|
| RowSource | ListBox/ComboBox rows from a checked local A1 range or static defined range name |
| ControlSource | Bidirectional single-cell Value for TextBox, CheckBox, OptionButton, ToggleButton and single-selection ListBox/ComboBox |
| ColumnHeads | Headings from the worksheet row immediately above RowSource, rendered separately from selectable rows |
| ComboBox.Style | 0: editable text plus dropdown; 2: list-only dropdown; other values rejected |
| ComboBox.MatchFound | Read-only flag for an existing selected row; full MatchEntry behavior remains open |

Sources may be set in text designers or at runtime. For example:

```vb
Products.RowSource = "'Product Data'!A2:B100"
Products.ColumnCount = 2
Products.BoundColumn = 1
Products.TextColumn = 2
Products.ColumnHeads = True
Products.ControlSource = "'Product Data'!E1"
Amount.ControlSource = "'Product Data'!F1"
```

RowSource and ControlSource are distinct: one provides list data and the other stores the
selected bound value. Headers do not change ListCount or zero-based row indexes. A RowSource
list refuses AddItem, RemoveItem, Clear and List/Column mutations until RowSource is detached
with an empty string. Multiple-selection lists cannot use ControlSource.

An unqualified source is resolved against the active worksheet when attached/loaded. Captured
worksheet UIDs survive tab rename/reorder and never redirect a binding into a new namesake after
deletion. Properties keep their original source text. Clearing a source, control lookup, Hide
and Unload remain available for recovering from broken sources.

The host refreshes loaded data on control access and through vba.refreshBindings, which the
native GUI polls. It caches by workbook identity using Weak references, retaining no old
workbook. Control writes invalidate this cache even when Undo returns the same allocation.
Changes to workbook cells therefore update displayed controls without a second VBA load.

All cell writes pass through checked engine commands, obey sheet protection and share the
existing event/macro undo group. Text entered through a bound control is literal, including a
leading equals sign. Rejected operations restore the candidate control state; errors and modal
cancellation restore cells, forms and the prior interpreter checkpoint. Undo restores cells and
refreshes bound controls; interpreter variables are not themselves part of ordinary worksheet Undo.

Bound writes queue checked document Change descriptors, drained through host/sync. The interpreter
invalidates its Excel cache after form access and polls these effects before the next statement.
Application.EnableEvents suppresses these document events without later replay. Form Change
handlers follow the existing supported setter/UI event paths; this is not complete MSForms
ordering, nor delivery of every form Change after an external worksheet edit.

References are capped at 1024 bytes, defined-name recursion at eight links, row data at 10000
rows/10 columns/100000 cells and source strings at 64 KiB per cell. Aggregate form data stays
within 4 MiB; bound event queues stay within 1024 descriptors. Array/error-valued source cells,
external workbooks, dynamic names/formula sources and multi-area sources are refused explicitly.
Refresh validates candidates before publishing; painting does not mutate the workbook.

## Evidence and remaining work

Regression tests cover live source changes, headers, linked writes, literal text, protection,
Undo, defined-name cycles, invalid references and deleted-sheet identity. A real interpreter
process integration covers cache invalidation, shared cell sources, document events, EnableEvents,
form events, macro errors and modal cancellation. The renderer test types into an editable
ComboBox, switches to list-only style and checks accessible roles.

Bindings.frm, Bindings.bas and BindingEvents.bas are original text fixtures. Binary designer
binding-property decoding remains outside this milestone. Reference movement after structural
row/column edits, dynamic range names, complete MatchEntry/MatchRequired/focus behavior, exact
Excel error codes and event ordering need further conformance work. Full VBA/COM/ADO, additional database providers,
printing, native APIs and real-workbook/platform acceptance remain in [the mission](vba-mission.md).

Public references: [RowSource](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/rowsource-property),
[ControlSource](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/controlsource-property),
[ColumnHeads](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/columnheads-property).

The v7 [ADO / SQLite adapter](vba-ado.md) supplies bounded native database operations; complete COM remains outside that adapter; see the v8 bridge.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.
