# VBA runtime state and modal scheduling

> Current v63 integration: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 22. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last reviewed: 2026-11-09. Last updated: 2026-11-27.

This experimental protocol version 8 (checkpoint schema 4) extends the binary-form prototype. It is a supported
subset with synthetic tests, not a claim of complete VBA or Excel compatibility.

## State lifetime

`craft-vba::Interp` distinguishes `Static` declarations from ordinary local `Dim` declarations.
A Static procedure also retains its declared locals. Parameters and function return slots
remain call-local; recursive calls share Static slots. Module variables belong to their module.

For GridCraft requests, `persistState: true` opts into `runtime` checkpoints in the request
and result. The engine stores the result only on success, indexed by document UID and the
current VBA project bytes. Checkpoints never go into the XLSM and are never taken from workbook
metadata. Editing the source invalidates the generation; Reset, revoked consent and close
clear the relevant runtime. Two open documents with identical project bytes remain isolated.

A checkpoint preserves the VBA type (including Null, Empty, Date and Nothing), array bounds
and element types, Collection keys and shared noncyclic references, and supported Excel/form
object handles. Excel sheet-name IDs survive; read caches do not. Aliases in Collections are
preserved rather than accidentally copying the object. User-defined class instances and native Dictionary are now supported; see [v5](vba-classes-events.md). Cyclic Rc containers, PowerPoint/Word object checkpoints and
complete VBA lifetime semantics remain unsupported and return errors.

| Bound | Limit |
|---|---|
| Checkpoint JSON | 4 MiB |
| Values processed | 50,000 |
| Serialization depth | 64 |
| Array dimensions | 60; checked bounds and products |
| Runtime cells/form state | existing host range/form budgets still apply |

Decoding validates the entire checkpoint before replacing live variables. Array sizes are
checked before allocation. Nodes reference only preceding nodes, preventing cyclic imports.
A checkpoint error rolls the enclosing GridCraft workbook/form transaction back.

## Modal requests

The workbench uses `vba.start {name}`. The bridge worker owns the child process and its pipes;
no Session reference leaves the engine thread. `vba.poll` services at most 64 messages per
frame. Host writes still call ordinary checked engine commands. `vba.cancel` kills the request
and rolls the group back. While it runs, other mutating commands are refused and GUI autosave
waits for completion. A document/consent change detected by polling also cancels the run.

A `.Show` with no argument defaults to modal; explicit `vbModal` is supported. The interpreter
loads the form once, raises Initialize/Activate, flushes queued cells and suspends the caller
on `host/userform {op: "await"}`. The GUI paints an egui modal and dispatches events into that
same interpreter stack. Hide or accepted Unload makes Show return. A second Show from a
handler can nest another modal; input is accepted only by the top form.

The process deadline is 30 seconds of CPU/RPC wall time, excluding only an explicit wait for
a UI event. It does not exclude normal host calls or child pipe stalls. The existing instruction
budget and call-depth bound remain active. Cancel is observed while waiting on pipes or the
main thread. Child processes are killed and reaped on completion/error/cancellation.

The whole modal macro is one undo group, including its handlers. Error or cancellation restores
the workbook and form snapshots and retains the last successful variable checkpoint. Modeless
events use separate requests/undo groups with checkpoints. Synchronous `vba.run` explicitly
refuses modal Show; callers that want a dialog must drive start/poll/event/cancel.

## Events and controls

Initialize, Activate, Deactivate, QueryClose and Terminate are available in the supported form
lifecycle. QueryClose receives ByRef Cancel and CloseMode 0 for window close or 1 for code
Unload. A veto leaves the form visible and the caller suspended. Hide keeps module/Static
state; Unload resets the form's module variables and Static slots after Terminate. End clears
runtime variables and unloads registered forms.

Programmatic Value/Text/ListIndex assignments on controls raise Change when the resulting
Value changes; assigning the same value does not recurse. Other mutation methods and all
Excel property/event ordering are not yet covered. This is not a complete MSForms event model.
Supported worksheet/workbook events are documented in v5; full event/focus/keyboard behavior remains open.

Text designers add OptionButton groups, ToggleButton, TextBox MultiLine/MaxLength/masked
PasswordChar, Tag and ControlTipText. Control layout and form dimensions can be read/changed
in points. Binary import still supports the documented six controls and rejects unsupported
records. `examples/vba/Order.frm` and `Modal.bas` exercise modal entry, controls, repeated Static
clicks, numeric input, worksheet writes and formatting.

## Validation

Run the matching sibling craft-vba build. Standard CI skips process-dependent tests; run all
eight `live_vba_` engine tests explicitly with `GRIDCRAFT_TEST_VBA`, the two native project
fixture paths, and `--include-ignored`. See the runtime guide for setup. Tests cover persistence,
arrays/Collection aliases, malformed checkpoint rejection, independent documents, nested
modal execution, close veto, source-generation reset, failure/cancellation rollback, undo,
programmatic Change and formatting through the actual interpreter process.

These fixtures are original Rust/VBA sources. Windows/Excel and the contributor's real PDV
workbook have not been tested. Complete COM/Win32, broader database providers, printing adapters, full class/interface semantics, complete native designers and full Excel compatibility remain separate work.

The v7 [ADO / SQLite adapter](vba-ado.md) supplies bounded native database operations; complete COM remains outside that adapter; see the v8 bridge.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.

## v13 record extension

The v13 pair used UserForms capability 9 and checkpoint 5, superseding earlier
checkpoint 4 references for current installations. Typed record nodes and validation
are documented in [vba-language.md](vba-language.md); old interpreter builds are refused
before a persistent run. Session checkpoints are not stored as executable workbook content.

## v14 state extension

The current pair uses capability 11 and checkpoint 7. Interface views, ordered WithEvents connections and fixed-string lengths are validated and preserved. See [the complete contract](vba-language-v14.md). Old states require a fresh runtime.

V16 records fixed/dynamic array kinds; see [Erase contract and limits](vba-erase.md).
