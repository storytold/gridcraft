# VBA debugger and source editor (v22)

Current integration requires matching GridCraft and craft-vba, debugger capability **4**,
UserForms capability **14** and runtime checkpoint **22**. Checkpoint 9 was the v22 milestone.
This is a working subset, not full VBE or VBA compatibility.

## What runs

- Run (F5) honours saved-source breakpoints; F8 starts at the first parsed statement.
- The Debug menu and original GridCraft icon bar expose Step Into (F8), Step Over
  (Shift+F8), Step Out and Run to Cursor. F5 continues a paused run. Stop cancels and
  rolls back the workbook changes in that run; a completed run is one Undo step.
- Click a numbered executable line in the gutter or press F9 at the caret to toggle a
  breakpoint. Breakpoints are session-local, capped at 256 across modules. They are
  cleared for a module whose saved source changed; they are never written into VBA code.
- The gutter follows the same text galley as the editor, including wrapped lines and
  scrolling. An arrow and theme-coloured background identify the selected stack frame's
  source line. The newest pause selects the currently executing frame automatically.
- The bottom inspector lists the actual call stack and local slots. Selecting a caller
  navigates to its call site. Module variables refer to the active executing module.
  Source stays selectable and copyable while paused, with edits disabled.
- The procedure selector navigates using the interpreter's parsed procedure locations.
  Existing syntax colours, indentation, per-module drafts, save-conflict checks and
  unsaved-change guards remain in place.
- `Stop` pauses a debug run and can be continued. Outside a debug run it retains the
  previous stop-the-macro behaviour. `End` still ends the run.

## Execution boundary

`Interp::block_from` checks the debugger before executing an AST statement. Breakpoints
are checked against parsed executable source locations, with case-insensitive module names.
Step Into stops at the next statement; Step Over waits for the same or a shallower
procedure depth; Step Out waits for a shallower depth. Explicit breakpoints and `Stop`
can interrupt those operations. Run to Cursor uses an executable module/line destination.

The interpreter flushes pending cell operations before issuing `host/debug`. This RPC
holds the live interpreter, Rust stack, ByRef aliases and nested frames in the worker.
There is no restart, replay or continuation deserialization. A host reply selects the next
operation and atomically replaces debugger settings. Time explicitly waiting at this RPC is exempt
from the request deadline; executing code remains subject to existing limits. Dropping
or cancelling the task kills and reaps the worker. A host/debug failure is fatal to the
run and cannot be swallowed by VBA `On Error Resume Next`.

The engine owns the worker, pause RPC and undo group. Existing VBA execution locks refuse
workbook edits, saves, source changes and document switches until the run ends. Polling
validates the active document, project and consent. Runtime failure/cancel restores the
workbook and supported form state; successful completion exports normal runtime state.
External effects already sent to COM or a database follow their existing adapter rules;
workbook Undo is not an external transaction manager.

Automatic inspection and Watches read slots directly. It does not call a Property Get, default member, COM
property, host accessor or arbitrary VBA expression. Objects are shallow type previews;
arrays show bounds and count. Values/names are clipped to 512 UTF-8 bytes, at most 128
variables per frame and 1,024 local slots per snapshot, plus 128 active-module globals.
The existing interpreter caps the stack at 200 frames. The host caps debug snapshots at
2 MiB and validates locations before resuming, so an invalid Run to Cursor leaves the
run paused. Debug actions cannot be recorded or replayed as stored command macros.

## Commands

| Command | Parameters / result |
|---|---|
| `vba.debug` start | `{action:"start",name:"Module1.Main",stopOnEntry:true,breakpoints:[{module:"Module1",line:5}]}` |
| `vba.debug` resume | `action` = `step`, `next`, `out`, `continue` or `runTo`; optional replacement `breakpoints`; `runTo` also requires `module` and `line` |
| `vba.debugState` | Query: `running`, `debugging`, `paused`, live `snapshot` when paused |
| `vba.poll` | Services bounded host messages; reports `paused` without resuming it |
| `vba.cancel` | Cancels the worker and rolls back this run's workbook changes |

Source coordinates are one-based physical lines in the saved module text shown by the
editor, including VBA attributes and CRLF line endings. Breakpoints on blank/comment/end
lines are refused. Multiple colon-separated statements can share a source line and stop
separately. Block header checks happen when the AST header executes; `Next`, `Loop`,
`Wend`, `Else` and `End Sub` do not have separate synthetic stops. A destination not reached
before normal completion simply completes the run. Update breakpoints while idle or paused;
changes made while paused are applied on the next resume or with Apply debug settings.

## Watches, conditions and Immediate

The bottom pane has Locals/Output, Watches, Immediate and Breakpoints tabs. A caller
selected in the call stack becomes the evaluation context; ByRef aliases remain live.
Watches automatically read stored locals, module variables, constants, array elements and
stored record/class fields. Scalar operators and a small pure intrinsic whitelist are
supported. User procedures, Property Get/default members, host accessors (including Range),
COM/ADO and other external calls are rejected per expression, without executing them.
Use explicit Immediate queries when an Excel object accessor is required.

Breakpoint settings accept `condition`, `hitCount` (1–1,000,000) and `enabled`. An enabled
point counts each visit to its executable statement; from visit N onward it stops when
the pure condition is true. A missing condition means true. Runtime condition errors pause
with a diagnostic; malformed condition syntax is rejected before starting/resuming. Counters
survive unchanged settings across pauses and reset on a new run or a settings change.

Immediate runs **only while a macro is paused**. Enter one query (`? n*2` or
`? Range("A1").Value`), assignment (`n=10`, `Range("B1").Value=99`), procedure call
(`Call Add(n)`) or `Debug.Print n`. These are real executions with the same permissions as
the macro and can have side effects. The selected live frame and its shared ByRef slots
are used; suspended callees are restored afterward. Successful operations keep the same
source position and pause sequence. A nonfatal command error is displayed and leaves the
macro paused. Earlier effects of a failed command are not individually rolled back.
Workbook writes belong to the macro's one Undo group and are rolled back by cancellation
or fatal failure; external effects follow the existing adapter rules.

Limits: 64 Watches, 1,024 UTF-8 bytes per expression/command, 256 expression nodes and
32 nesting levels in automatic evaluation; 100,000 additional interpreter steps per
Immediate operation (plus normal runtime limits). No multiline/colon-separated commands,
control-flow blocks or declarations in Immediate. Fatal limits cannot be swallowed by
`On Error`. History and Debug.Print each retain the last 32 bounded entries; `vba.reset`
clears them. Debugger settings/history are session-local and are not saved in the workbook.

Additional command examples:

```json
{"action":"start","name":"Module1.Main","stopOnEntry":false,"breakpoints":[{"module":"Module1","line":6,"condition":"n=3","hitCount":1,"enabled":true}],"watches":["n*2","items(1)"]}
{"action":"inspect","frame":0,"watches":["n*2"]}
{"action":"immediate","frame":0,"source":"n=10"}
```

`frame` is the actual interpreter frame index returned in the stack, not the display row.
`inspect` and `immediate` renew the pause without advancing its sequence. `vba.debugState`
returns a version-4 snapshot with watch results, effective breakpoint counters and the
Immediate history; root `immediate` and `console` remain queryable after completion.
Malformed updates preserve the existing paused worker and settings.

## v21 pause, runtime faults and Set Next Statement

`vba.debug {action:"pause"}` queues a cooperative pause request for the live debug worker.
The UI toolbar and Debug menu expose Pause execution. Every 1,024 interpreter ticks the
worker sends `host/debugPoll`; this covers empty loop back-edges as well as statements.
The next checkpoint pauses with the live frame and reason `pause-request`. No restart or
replay occurs. A blocking native/COM/database call can only pause after returning. A CPU
checkpoint may be inside a structured continuation; its `setNextLines` is empty. Step to a
statement boundary before relocating, or use Immediate to change a loop's exit condition.
Limits and consent/cancellation remain in force, including the normal execution deadline.

Choose Debug → Break on errors before starting: `none`, `unhandled` (default), or `all`.
Nonfatal runtime failures pause **before the originating frame is unwound**. The snapshot's
`fault` includes number, message, module, line and whether an eligible VBA handler exists.
Caller frames and ByRef aliases remain inspectable/editable through Immediate. A propagated
failure is not paused again at each caller. Compile failures, fatal limits and cancellation
are not recoverable runtime-error pauses.

Continue delivers the original error to normal VBA handling; without a handler it fails
and rolls back the run. Retry failed statement (`action:"retry"`) explicitly reexecutes
the failing statement after a repair. Earlier effects of that statement are not individually
rolled back, so retrying side-effecting code can repeat those effects. Cancellation/Undo
still covers the run's workbook changes; external transactions retain adapter semantics.

Set Next Statement (`action:"setNext",module,line`) changes the next statement and
immediately pauses at its target **without executing it**. Select the target in the saved
source and use Debug → Set Next Statement. The engine validates advertised `setNextLines`
before consuming the pause. The interpreter independently validates the target/context.
Only the top frame's current lexical block is supported, with at most 4,096 direct source
statements advertised. Duplicate physical lines (colon-separated statements) are excluded.
The target must remain in that block: no jump into/out of a loop, If, With or another
procedure. Active handler/GoSub execution does not advertise relocation. Jumping to a
procedure-scope label does not create a handler or GoSub context; normal Resume/Return
validation still applies.
Local variables and prior writes retain their current values when jumping backward or
forward. Invalid destinations preserve the live pause and settings. At a fault pause,
a valid relocation abandons that failing statement and its pending error.

Protocol: debugger capability/snapshot version **3**; UserForms **14** and checkpoint **9**
are unchanged. Older debugger builds are refused. `pauseRequested` reports a queued pause;
`setNextLines` enumerates safe current-block targets, and `fault` is null outside an error.

## Still open

Full inspection of host/COM properties and paging beyond bounded stored-value trees; cross-block/cross-procedure relocation; interrupting
uninterruptible native/COM/database calls; full references/type-library support,
semantic refactoring and full language/Excel object parity. Project Object Browser
and bounded completion exist (v22/v24); saved-workbook code/tab/breakpoint recovery
exists (v25), with untitled/designer limitations. Modeless event runs started independently use
the existing event runner; start their procedures in the debugger for manual debugging.
The Windows executables require actual Windows acceptance in addition to cross-compilation.

## Regression evidence

Interpreter tests exercise nested calls, live ByRef aliases, stepping, run-to, `Stop`,
invalid locations, shallow cyclic-object inspection and cancellation through `On Error`.
Engine integration uses the real interpreter process and checks visible cell writes before
pause, blocked edits/saves, invalid-resume preservation, grouped Undo, cancellation and
runtime-error rollback. A native egui/wgpu interaction test uses the actual gutter,
buttons and stack selection, verifies final cell values and cancellation, and renders
light/dark PNGs. See the packaged VALIDATION.md for the exact commands and results that ran.

V14 adds [project events/interfaces and native declarations](vba-language-v14.md).

V16 records fixed/dynamic array kinds; see [Erase contract and limits](vba-erase.md).

V22 adds [bounded stored-value trees](vba-editor-v22.md) with previewDepth 0–4.
Debugger/snapshot version 4 supersedes the v21 version; execution-control semantics remain.
