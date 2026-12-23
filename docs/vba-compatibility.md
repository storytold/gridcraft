# VBA compatibility work list

> Current v63 integration: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 22. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last reviewed: 2026-11-08 (America/Sao_Paulo). Last updated: 2026-12-02 (America/Sao_Paulo).

The goal is to run existing workbooks without rewriting their VBA. The current patch is an
experimental subset. A passing feature test is evidence for that behavior, not a percentage of
Excel compatibility. No 100% compatibility claim is made.

| Area | Current evidence | Remaining work |
|---|---|---|
| Project storage | craft-vba reads/writes MS-OVBA projects; GridCraft preserves `.xlsm` project bytes | Excel interoperability/corpus validation for edited projects |
| Language | craft-vba parser/interpreter plus existing language tests; live For/If and Variant-array tests | v14 implements bounded project interfaces/events/fixed strings and six verified Windows APIs; full MS-VBAL conformance, host events and general ABI remain open |
| Sheets and cells | active/named sheets, checked Range/Cells, Value/Formula, supported formatting/clearing, v28 merges/WrapText/alignment, recalculation, protection and undo tests | complete object model and formatting, tables/charts, more worksheet functions through the host |
| UserForms | hierarchical text and bounded native MS-OFORMS import, nine binary/eleven text kinds; modeless and cooperative modal forms; synthetic CFB integration | real-file validation, other FRX formats, binary editing/export and additional controls |
| ListBox/ComboBox | List/Column arrays and indexed setters; binding columns; row selection, duplicate labels, multiple selection; checked worksheet data sources, column headers and editable/list-only ComboBox; real host integration | binary binding import, structural reference shifts, dynamic names, matching options, full keyboard/accessibility and error semantics |
| Events | supported worksheet/workbook events and persisted code names, EnableEvents, consent-gated Open; Initialize/Activate/Deactivate/QueryClose/Terminate, conditional programmatic Change and user Change/Click; changed list selections dispatch Change before Click in one interpreter/undo group | all editing paths and window/save/close lifecycle, complete programmatic event order, focus/keyboard hooks |
| Variables and instances | module/Static and class instance state survive independent gestures; constructor/termination/default properties and typed arrays, Collections/Dictionary aliases; document isolation and rollback tests | external interfaces/host WithEvents/predeclared instances, cyclic Rc containers and complete MS-VBAL lifetime semantics |
| Modal forms | cooperative start/poll/cancel, suspended Show, nested forms, Hide/Unload resumption, QueryClose veto and rollback tests | full focus/activation parity, real-file and cross-platform validation |
| External libraries | native bounded Scripting.Dictionary and SQLite-backed ADODB subsets; other APIs report errors | full COM marshalling/Windows APIs and further database providers; full ADO conformance; platform acceptance |
| Editing/debugging | source workbench, text designer, CPU pause, live fault frames/retry, same-block Set Next Statement, conditional breakpoints/hit counts, live stack/stepping, pure Watches, paused-frame Immediate, contextual completion, project Object Browser and bounded stored-value trees | binary designer, external type libraries, full semantic completion, cross-block relocation and broader editor parity |

## Next implementation gates

1. **Complete native form import.** The [bounded MS-OFORMS subset](vba-binary-forms.md), binary containers and explicit
   CFB-backed .frm/.frx import are tested with synthetic projects. Next add missing controls,
   properties, further FRX formats and independently pinned real-file verification.
   Preserve original records and report unsupported forms explicitly; do not count a generated
   fixture as evidence that a contributor's Excel workbook is compatible.
2. **Extend persistent state.** Bounded per-document checkpoints are implemented. Class instances and
   supported default properties are implemented; extend interfaces/events/lifetime conformance. Cyclic collections currently
   return an explicit checkpoint error rather than silently losing their state.
3. **Complete event coverage.** Supported form lifecycle and Value/Text/ListIndex Change are
   implemented with bounded recursion. Supported worksheet/workbook events now run through persisted code names and checked
   host descriptors. Complete property events, all edit paths, save/close and keyboard/focus ordering and Excel's application-state semantics remain open.
4. **Validate modal scheduling broadly.** Suspended and nested modal forms, ByRef close veto,
   cancellation, undo, isolation and error recovery are implemented and tested synthetically.
   Verify real workbooks and native platforms, including focus/activation behavior.
5. **Validate real applications.** Use the contributor's authorized PDV workbook as an acceptance
   case after its sources are available. Inventory all controls, events, object members,
   external references, database access and printing paths. Record each missing API explicitly;
   do not report the workbook as compatible because a replacement demo works.

## Regression suites

`vba-bridge::lists` checks data and selection invariants, transposition, duplicate row identity,
invalid indexes, dimensions and memory limits. craft-vba UserForms tests check indexed-property
argument forwarding, array bounds and Null preservation. GridCraft engine tests check protection,
consent, command writes and atomic control mutations. The ten optional `live_vba_` engine tests
start the matching modified interpreter and exercise real cells and events across JSON-RPC.
See [runtime setup and limits](vba-runtime.md) for reproducible commands.

The authorized long-term scope is tracked in [vba-mission.md](vba-mission.md); the v5 architecture
and exact event/class boundaries are in [vba-classes-events.md](vba-classes-events.md).

## v6 binding update (2026-11-09)

The checked worksheet binding and editable ComboBox subset is now available; see
[vba-bindings.md](vba-bindings.md) for its limits, event/Undo behavior and evidence.
The v6 milestone used protocol 6 and checkpoint schema 2; current v7 requires protocol 7 and schema 3.

## v7 ADO update (2026-11-09)

Real SQLite operations now back a bounded ADODB API. See [the exact surface and limits](vba-ado.md).
This does not activate Windows COM or provide complete ADO/provider parity.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.

The exact v14 language contract is in [vba-language-v14.md](vba-language-v14.md).

## v23 language update

Stored Mid assignment, checked named/optional arguments and bounded reverse-search/replacement/splitting are implemented. See [the exact contract and limits](vba-language-v23.md). This is a language increment; complete MS-VBAL conformance remains open.

## v24 editor update

Parameter help tracks nested/named calls and draft procedure headers. Completion resolves supported return-type chains and nested With receivers without evaluating code. See [the scope and bounds](vba-editor-v24.md). External type libraries, semantic refactoring and full IntelliSense remain open.

## v25 language and editor update

Currency is an exact checked i64 fixed-point value, with four decimal places, exact
literals/conversions/operators, binary I/O and checkpoint 10. Native saved-workbook
editor sessions offer code-draft/tab/breakpoint/watch recovery on reopening, without
restoring macro consent. See [Currency](vba-language-v25.md) and
[recovery scope and bounds](vba-editor-recovery-v25.md). Decimal, wider native/COM
values, regional conversions, untitled-workbook recovery and designer recovery remain open.

## v26 numeric language update (2026-11-27)

Decimal/CDec and exact LongLong/LongPtr values are now implemented with bounded
conversions, checked arithmetic, typed arrays/ByRef and checkpoint 11. See
[the supported contract and remaining boundaries](vba-language-v26.md).
Decimal binary Get/Put, numeric COM/ADO marshaling, regional conversions, Single
rounding and the complete Variant promotion matrix remain open.

## v27 Single language update (2026-11-27)

Single/CSng now use binary32 storage, checked conversions, typed arrays/ByRef,
Binary tag 4 and exact-bit checkpoint 12. See [the contract](vba-language-v27.md).
Regional conversions, the full Variant promotion matrix and numeric COM/ADO
marshaling remain open. Excel object bindings were not expanded in this increment.

## v29 object and language update (2026-12-02)

Range query/sort/filter/copy/structure/dimensions, same-workbook sheet lifecycle,
transaction-deferred workbook save/close, WorksheetFunction calls and static type
characters/typed constants/DefType are implemented as a bounded subset. Checkpoint 13
requires matching host and interpreter. See [the contract and limits](vba-objects-language-v29.md).
Native Windows execution, real-workbook acceptance and full event/coercion parity remain open.

## v30 document events

Cancelable BeforeSave/BeforeClose now participate in macro and native file commands,
with handler writes before the save snapshot and close-attempt lifetime across prompts.
Copy/Cut/PasteSpecial, Sort and Insert/Delete emit bounded Change targets. Overlapping
cut targets use disjoint areas; events generated together survive a handler temporarily
disabling events. Requires documentEvents 2; checkpoint 13 was unchanged in v30; the current integration requires checkpoint 22.
See [the event contract](vba-events-v30.md) for supported paths and remaining limits.
