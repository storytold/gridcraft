# VBA language extension v14

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-20 (America/Sao_Paulo). Install the matching host and interpreter together:
UserForms capability **10**, runtime checkpoint **6**, debugger capability **1**.
This extends [v13 records and control flow](vba-language.md); it does not claim full VBA parity.

| Construct | Implemented behavior | Explicit boundary |
|---|---|---|
| `Event` / `RaiseEvent` | Custom project classes, synchronous callbacks, declaration/signature checks | Source must be an instantiated project class; host/COM connection points and array event arguments remain unsupported |
| `WithEvents` | Class, document and form module fields bound to project-class sources; `Nothing` detaches; reconnect establishes a new order | No arrays or `As New`; source must declare events |
| Multiple event sinks | Connection order, shared `ByRef` arguments, copied `ByVal` values, handler stack visible to debugger | Disconnect/reconnect in an earlier callback takes effect before later dispatch; new connections wait for the next firing |
| `Implements` | Project class interfaces exposing public Subs, Functions and Get/Let/Set properties; private `Interface_Member` implementations; full signature checking for this subset | Public interface fields, inherited interfaces, events as interface contracts and external type libraries are explicitly refused |
| Interface references | Concrete object identity, static interface dispatch, typed casts/ByVal parameters, checkpoint restoration | ByRef class/interface parameters require matching declared slot types; full coercion/default-interface COM parity remains open |
| `TypeOf object Is ClassOrInterface` | Project classes/interfaces, `Nothing` is false; scalar operands fail | Host type-library classification is not implemented |
| `String * length` | Scalar, fixed arrays, module/class/local/Static variables and UDT fields; constant lengths 1..65526; null-character defaults, truncation and space padding; ByRef writes | Dynamic fixed-string arrays are refused; general UTF-16/BSTR representation is not implemented |
| `Len` / `LenB` on strings | UTF-16 code units / UTF-16 bytes, including supplementary Unicode characters | Other string indexing APIs and binary UDT storage are not a full UTF-16/ABI implementation |
| `Declare [PtrSafe]` | Parses library, exact Alias, visibility and signatures; dispatches only the verified Windows table below | No arbitrary DLL loader, pointer access, callbacks, ordinal aliases, LongPtr/LongLong ABI or generic marshalling |

## Native Windows registry

Calls execute inside the existing external Rust interpreter process. The target-specific
`winsafe = 0.0.29` dependency is MIT licensed and provides safe kernel wrappers. Workbook text
never chooses a native symbol address or DLL path. Ordinary explicit macro consent still applies.
No native function pointer enters the interpreter's object/value graph.

Only literal `kernel32` / `kernel32.dll` libraries and these case-sensitive entry points are supported:

| Entry point | Required VBA signature | Operation |
|---|---|---|
| `GetCurrentProcessId` | Function, no parameters, `As Long` | Actual interpreter process ID |
| `GetCurrentThreadId` | Function, no parameters, `As Long` | Actual interpreter thread ID |
| `GetTickCount` | Function, no parameters, `As Long` | Low 32 bits of Windows tick count, preserving signed Long bits |
| `Sleep` | Sub, one `ByVal ... As Long` | At most 250 ms per call and 1000 ms total per interpreter request |
| `GetSystemTime` | Sub, one ByRef UDT parameter | UTC SYSTEMTIME fields |
| `GetLocalTime` | Sub, one ByRef UDT parameter | Local SYSTEMTIME fields |

SYSTEMTIME must have exactly eight scalar Integer fields, in the order
`wYear`, `wMonth`, `wDayOfWeek`, `wDay`, `wHour`, `wMinute`, `wSecond`, `wMilliseconds`.
The record type is resolved in the module that declares the native entry point; a different record with an identical field layout is refused. Invalid prototypes are checked before argument evaluation, including qualified module calls. Values are copied into checked field slots rather than exposing memory addresses. Other record
layouts are not supported by this registry. Signature mismatch reports error 49; unlisted
libraries/entry points and non-Windows execution report error 453; invalid Sleep durations fail.
An unsupported declaration is never silently skipped or reported as a successful call.

Windows binaries and an executable native acceptance test are cross-built. Cross-compilation
alone does not establish that the program or these APIs have been tested on Windows.

## State and allocation

Checkpoint 6 records interface views, connection serials and fixed-string lengths. Restoration
validates class IDs/types, permitted interface views, fixed record shapes, complete globals,
connection uniqueness/order and supported slot values before replacing VM state. Old checkpoint
versions are not imported; install the pair and start a fresh runtime after upgrading.

Existing step, call-depth, class-instance and checkpoint limits continue to apply. Fixed strings
share the conservative cumulative 8 MiB record/string allocation budget. Truncation at a split
UTF-16 surrogate is explicitly refused because Rust strings cannot contain isolated surrogates.
This is a known compatibility limit rather than silent character replacement.

An event connection retains its sink while bound, including the reference-counting cycles familiar
from VBA. Detach with `Set ... = Nothing` to release the connection. End/Reset clears the arena.

## Example and evidence

Load `examples/vba/events/IProgress.cls`, `Progress.cls`, `Audit.cls` as class modules and
`EventsDemo.bas` as a standard module. Run `EventsDemo.DemonstrarEventos` twice:
A1 becomes 3 then 6, B1 becomes 1 then 2, C1 is 4, D1 is `OK` padded to eight characters,
and E1 is True. `TestarRollback` deliberately fails; the engine regression checks that both
cell writes and interpreter objects/connections roll back. One Undo restores the preceding cells.

Unit tests exercise subscription order/reconnect/detach, shared ByRef arguments, typed interfaces,
private dispatch, identity, invalid signatures, hostile checkpoints, fixed strings and native
refusals. Engine/UI integration uses the actual external interpreter, including pausing inside
`Audit.feed_Changed` with the source, interface implementation and event handler on the live stack.
See the packaged VALIDATION.md for the checks actually executed for this artifact.

## Public specifications

- [RaiseEvent](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/raiseevent-statement)
- [Implements](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/implements-statement)
- [Public / WithEvents](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/public-statement)
- [Declare](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/declare-statement)
- [MS-VBAL variable defaults](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/6fd5c596-7ce4-4b61-a8ce-42534465428f)

No Office code, binaries, fonts or vendor artwork are included.
