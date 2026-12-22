# VBA classes, document events and native Dictionary

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last updated: 2026-11-09 (America/Sao_Paulo). Requires both v8 builds; UserForms protocol 8,
runtime checkpoint schema 4. Older interpreter builds and checkpoints are rejected explicitly.

## Classes and ownership

The interpreter has a bounded instance arena. An object value contains an instance ID and
class name; instance fields and procedure Statics are owned by the interpreter. No reference
or pointer crosses JSON-RPC. Only project class modules registered by the host are constructible;
forms keep their existing host-backed default instances and document modules bind to code names.

New creates independent fields and runs Class_Initialize. As New materializes lazily and can
recreate an object after Nothing. Methods and Get/Let/Set properties run with a receiver, Me,
private/public visibility and the existing typed/ByRef parameter machinery. Instance Statics
are distinct. VB_UserMemId=0 procedure attributes identify supported default properties;
attributes are removed from the token stream without shifting source line numbers.

Reference scans at safe statement boundaries release unreferenced instances and invoke
Class_Terminate. Active receivers, arguments, With scopes and nested expression temporaries
remain protected. Strong class cycles stay alive until reset/End; End skips termination.
Resurrection/conformance and all VBA reference-lifetime corner cases still require broader
validation. This is not full class/interface support.

Checkpoints preserve IDs, aliases, instance fields, arrays, Class references/cycles, instance
Statics and supported host handles. Imports validate the entire graph before publishing.
Shared noncyclic Collection/Dictionary nodes are preserved; cycles in those Rc containers
still return an explicit checkpoint error. Instance count is capped at 1024, fields at 50,000,
reference scans at 100,000 values/depth 64 and class graph strings at 4 MiB. Module initialization
is capped at 100,000 variables and one million aggregate fixed-array elements before allocation.
The existing checkpoint/frame, instruction/call-depth and host range budgets remain active.

## Document names and references

Model/XLSX preserve workbookPr.codeName and sheetPr.codeName. A tab rename changes its display
name, not the VBA module identity. Copying a sheet clears the copied code name until an explicit
module binding is supplied. A code name cannot bind the same document module to two sheets.

`vba.saveModule {name, source, kind: "class"}` creates a class. For document modules use
`kind: "document"` and `sheet` for a worksheet, or omit `sheet` for the workbook. This explicit
command updates the binding and project source inside one engine group. The native workbench
has a Class module checkbox; existing document modules retain their kind when edited normally.

The engine annotates runtime sheet indexes with runtime-only SheetUid identities. When a run
starts after a rename/move it rebinds the same index to that live sheet. Deleted identities get
an impossible sheet name; recreating a namesake never redirects an old Range into unrelated
cells. These identities/checkpoints are not written into the XLSM.

## Event dispatch

Supported handlers include Worksheet_Change, Worksheet_SelectionChange, Worksheet_Activate,
Worksheet_Deactivate, Workbook_Open, Workbook_SheetChange, Workbook_SheetSelectionChange,
Workbook_SheetActivate/Deactivate and Workbook_BeforeClose (explicit API).

Inside a worksheet module Me and unqualified Range/Cells refer to that worksheet even when
another tab is active. Target is a real checked Excel range handle; workbook sheet handlers
also receive the worksheet object. Host mutations return bounded event descriptors. The
interpreter flushes and dispatches between statements when relevant handlers exist, retaining
its stack, module/class variables and the transaction. Events nest at most 32 deep.

Application.EnableEvents is real read/write state and survives requests. Writes performed
while events are off are flushed and discarded as events before re-enable; they are never
replayed later. Content writes raise Change; formatting and dependent recalculation do not
raise Change. A later Calculate implementation will need its own event.

Root cell.set/range.setValues/edit.clearContents/edit.clearAll and selection.set/sheet.activate
can queue native events for an enabled workbook with document bindings. They open an undo group
before the edit; vba.poll starts cooperative event execution and ends the same group. Editing
waits while a group is pending/running. Error/cancel rolls back the original edit plus handler
writes and retains the previous checkpoint. The GUI polls automatically; API clients must poll
or cancel. Other edit/navigation commands are not yet comprehensively hooked.

Workbook_Open is queued once per opened document/project generation after explicit Enable Content.
It is never executed while merely inspecting/opening a disabled workbook. The explicit command
`vba.documentEvent {event, sheet?, range?}` also dispatches supported events; BeforeClose returns
`cancelled`. It does not yet integrate every native save/close/window prompt. A synchronous
explicit dispatch still refuses modal Show; cooperative queued events can suspend on a form.

## Dictionary subset

CreateObject("Scripting.Dictionary"), New Dictionary and As New Dictionary use an original
Rust implementation, without COM, operating-system or file access. Supported members are
Add, Exists, Remove, RemoveAll, Count, Keys, Items, CompareMode, Item and Key. Item is the
indexed default member and a missing read creates an Empty item. For Each enumerates keys.
Keys/Items arrays start at zero. Binary/text comparison and vbUseCompareOption are supported;
LCID/database comparison and complete COM key/error semantics remain open. Scalar keys and
class references are supported; other object/array key types are rejected.

Mutation checks key uniqueness, a 10,000-entry cap and a bounded payload before changing state.
CompareMode cannot change on a populated dictionary. Checkpoints preserve shared Dictionary
identity and entries. Is compares Collection/Dictionary identity without recursively comparing
container contents, including cycles. Other CreateObject ProgIDs and remote automation return
explicit errors; ADODB is not implemented by this Dictionary support.

## Evidence and remaining work

Interpreter tests exercise independent instances, typed/indexed/default properties, ByRef,
lazy creation, termination, aliases/class cycles, checkpoint rejection, Dictionary and budgets.
Actual process tests cover class state between requests, document/module binding, writes and
Target routing to an inactive sheet, UI edits plus Undo, event suppression/recursion/rollback,
code-name round-trip, rename-safe handles, close veto and Open after consent.

These are original synthetic fixtures, not Office-produced files or proof of PDV compatibility.
Full MS-VBAL/MSForms, complete event ordering, host/COM WithEvents and external interfaces, all object members,
Complete COM/Win32, broader ADO and printing adapters and target-platform/Excel acceptance remain open.
See [the mission](vba-mission.md) for the whole scope and [compatibility](vba-compatibility.md)
for the current boundary.

The v7 [ADO / SQLite adapter](vba-ado.md) supplies bounded native database operations; complete COM remains outside that adapter; see the v8 bridge.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.

V14 implements [project-class events and interfaces](vba-language-v14.md).
