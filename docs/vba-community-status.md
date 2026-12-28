# VBA community integration — current beta status

Updated 2026-12-28. The upstream GridCraft application is alpha; this contribution's
native VBA integration is beta and incomplete. Implemented behavior, recorded local
tests, source publication, maintainer acceptance and release are separate states.
This is the current contribution inventory; versioned contracts retain milestone
history and do not override later additions.

Published draft proposals: [GridCraft #5892](https://github.com/storytold/gridcraft/pull/5892),
[review index](https://github.com/Matheus-TestUser1/gridcraft/pull/6),
[RFC-0158](https://github.com/storytold/craft-contrib/pull/158),
[wrappers](https://github.com/storytold/craft-libs/pull/12224),
[bridge #12267](https://github.com/storytold/craft-libs/pull/12267),
[runtime #12268](https://github.com/storytold/craft-libs/pull/12268),
[CI](https://github.com/storytold/gridcraft/pull/6030) and
[translations](https://github.com/storytold/craft-i18n/pull/1081).
Dependent fork review units are not all submitted upstream. Publication does not
mean approval/merge. See [review follow-up](vba-review-followup.md).

This document covers the v63 subset and subsequent shared-library, agent-policy
and recursion/worksheet-identity corrections.
It is an inventory of the current subset, not a claim that every item was introduced
by this contribution or that arbitrary Excel workbooks run unchanged. The runtime
extends sirmmo/craft-vba; the host extends storytold/gridcraft. Existing contributors
retain their attribution and licences. Upstream acceptance is pending.

- Shared runtime/bridge staging: https://github.com/Matheus-TestUser1/craft-libs/tree/review/vba-shared
- Host/editor: https://github.com/Matheus-TestUser1/gridcraft/tree/community/vba-v63-integration
- Standalone launcher proposal: https://github.com/sirmmo/craft-vba/pull/4
- Proposed shared owner/release repository: https://github.com/storytold/craft-libs
- Host upstream: https://github.com/storytold/gridcraft

The sources are published for review; ownership/release and final dependency
integration remain pending. The proposed bridge/wrappers use sibling craft-libs
staging paths while other Craft dependencies retain their existing pins. This is
not yet one accepted release dependency set. WinSafe is original crates.io 0.0.29;
added APIs are proposed in the existing craft-win32 boundary. The former SDK fork
is inactive.

## Implemented subset

| Area | Available in this checkpoint | Boundary |
| --- | --- | --- |
| Execution | Separate interpreter process, workbook consent, typed state checkpoints, statement/depth limits, cooperative pause/cancel and DoEvents | Native execution; not a claim of browser or arbitrary native-code execution |
| Procedures and scope | Standard/class/document modules; Sub, Function, Property procedures, Public/Private, module/static state, constants, enums, named arguments, Optional/defaults and ParamArray | Full external class/interface and predeclared-instance interoperability is not established |
| Types and data | Variant, Integer, Long, LongLong/LongPtr, Single, Double, Currency, Decimal, Boolean, Date, String, objects, arrays, collections and UDTs; ByRef and array/record operations | Numeric coercion and boundary behavior are covered subsets, not full conformance certification |
| Control flow and errors | Conditions, Select Case, counted/collection/condition loops, With, labels/GoTo, On Error, Resume, Err, Stop/End, Debug.Print | Conditional compilation directives remain absent |
| Classes and events | Project-defined classes, Implements, properties, initialization/termination, Event/RaiseEvent and project-local WithEvents; document event integration | External host/COM event sources and complete event coverage remain work |
| Built-in functions | Arithmetic, conversions, tests, arrays, string/date functions, broad numeric/date/string Format masks, StrConv, CallByName; v59 date names, Switch, Filter, Partition and Error; SLN/SYD and QBColor | Remaining financial functions and some host/environment functions are absent; regional collation is partial |
| Source Date literals | Invariant numeric/English-month Date/time literals, constants and optional defaults; Date identity retained | Omitted years, localized month names and calendar/project-specific policies are outside the current grammar |
| UTF-16 and byte strings | Corrected Left/Right/Mid, AscW/ChrW, InStr/StrComp paths, byte-preserving concatenation/checkpoints; AscB/ChrB/LeftB/RightB/MidB/InStrB | InStrB supports binary comparison only; other string operations still need broader Unicode/NLS work |
| File I/O | Open/Close, text and binary/random access, typed records, Get/Put, file positioning and locking through host-authorized file capabilities | Not unrestricted filesystem access; use the documented workbook/host grants |
| Workbooks and sheets | Workbook/worksheet collections and scoped object references; workbook and sheet creation/opening/activation/copy/move/deletion paths; names and document bindings | Unsupported members return errors; multi-workbook and persistence limits remain |
| Ranges and formats | Value/Value2, typed Formula reads, addressing/indexing, rows/columns, selection, clearing, copy/cut/paste, Find, sort/filter, SpecialCells, fonts/interiors/borders, number formats, notes/links/validation subsets | FormulaR1C1/Formula2, true FormulaLocal translation, AutoFill, HasArray and DisplayFormat remain open |
| Calculation | Real Application.Calculation modes and explicit application/worksheet/range Calculate; sparse formula metadata via HasFormula | See v61 for dependency/cache/spill semantics; VBA public functions are not registered as cell UDFs |
| Protection | Native sheet protection paths and mixed Locked/FormulaHidden range flags, guarded writes and workbook undo | Full protection API parity is not claimed; queued Value writes retain existing synchronization behavior |
| Worksheet functions | Sum, Max, Min, Average, Count, CountA; VLookup/HLookup/Match/Index; CountIf/SumIf/IfError/If/Round/RoundUp/RoundDown; SumIfs/CountIfs/SumProduct/Text | Positional/bounded bridge; broader reference/array forms, XLookup and Application.Evaluate remain work |
| Tables and pivots | Structured table/list-object and PivotCache/PivotTable object subsets with native host operations | Advanced pivot layouts/fields, pivot charts, slicers and timelines remain incomplete |
| Charts | Chart objects and series creation/editing through the existing native chart model | Broader axes, labels, points, trends, error bars and complex workbook round-trips remain work |
| Conditional formats | Classic rules plus top/bottom, average/deviation, unique/duplicate, color scales, data bars, icon-set subset, priorities/AppliesTo and differential borders | v58 documents supported criteria/types; custom icons, broader theme and multi-area behavior remain incomplete |
| Shapes | Native geometric shapes and horizontal text boxes, placement/size/rotation, fill/line and whole-text edits | Not the entire Excel Shapes collection: images/groups/OnAction/rich text and persistent editable names remain work |
| Printing | Page setup/print areas and bounded preview/PDF integration with the native renderer | No claim of arbitrary printer-driver or full Excel pagination equivalence |
| UserForms | Text/native form import subset, designer, supported controls/containers, cooperative modeless interaction and event dispatch | Broader controls/properties/bindings and real-world FRM/FRX acceptance remain work |
| ADO / COM / Declare | SQLite-backed ADO subset, isolated Windows COM broker and a limited verified native-call registry | No arbitrary ABI; real Windows SAFEARRAY/ByRef/BSTR and external providers need acceptance testing |
| Editor | Tabs, syntax editing/search, completion/signature help, object browser, recovery and debugger/inspection facilities | Progressive improvements and accessibility/platform acceptance remain; source-folder synchronization is not implemented |
| Debugger | Breakpoints, stepping/execution control, watches/locals/Immediate, stored arrays/records/classes inspection and cooperative cancellation | See inherited limits; inspection does not execute arbitrary VBA properties |
| Automation | Engine commands for interactive use; MCP module create/read/update/delete with AI-origin execution refused | Document modules/designers have deletion restrictions; standalone source validation and external-folder sync remain work |

## Recent increments and reproducible contracts

| Increment | Changes | Detailed behavior and limitations |
| --- | --- | --- |
| v58 integration | Imported the language/host/editor work through advanced conditional formats and geometric shapes into standalone paired forks; disclosed the local MIT WinSafe SDK extension | [Integration](vba-integration-v58.md), [v58](vba-v58.md), [historical audit](vba-audit-v58.md), [follow-up review](vba-review-v58.md), [archived SDK records](history/winsafe-fork/upstream.json) |
| v59 | Weekday/date names, Switch/Filter/Partition/Error, CountA correction, undoable public MCP module deletion, editor assistance | [v59](vba-v59.md) |
| v60 | Aggregate errors/coercions, lookup matrix shape, typed Formula reads and original host regressions | [v60](vba-v60.md) |
| v61 | Real calculation modes, explicit calculation scopes, sparse selection and rollback/undo coverage | [v61](vba-v61.md) |
| v62 | HasFormula, Locked/FormulaHidden, four worksheet functions, SLN/SYD, completion/signatures | [v62](vba-v62.md) |
| v63 | Date literals, targeted UTF-16 fixes, six byte functions, QBColor and editor assistance | [v63](vba-v63.md) |

The v58 audit is historical: calculation mode, several worksheet functions, HasFormula
and the targeted string/date issues were subsequently addressed. Use this inventory
and the increment contracts when deciding whether a report is new. The older contracts'
statements about work being local describe their pre-publication validation state.

## Remaining priorities

1. Financial intrinsics: Pmt, IPmt, PPmt, PV, FV, Rate, NPer, NPV, IRR, MIRR and DDB.
2. #Const / #If / #ElseIf / #Else / #End If and compiler/platform constants.
3. Regional comparison, vbUseSystem week settings, more locale/date policies and
   remaining Unicode/Format edge cases; general VBA.function binding.
4. Environment/interaction: CurDir and Command are missing, Environ currently returns
   an empty string, InputBox is unsupported. ScreenUpdating/DisplayAlerts/Interactive
   and StatusBar still need their actual effects; accepting a setter is not equivalence.
5. Remaining range APIs, UDF registration/dependencies/consent and Application.Evaluate.
6. Advanced charts/forms/pivots, workbook Connections/QueryTables and refresh,
   VBProject/VBComponents/CodeModule automation, external COM/ADO and workbook round-trips.
7. Community workflow: source import/export/synchronization with an external Git folder,
   file watching/conflicts and non-executing source validation through MCP.

## Recorded verification and remaining acceptance

See the [verification record](vba-verification-2026-12-27.md) for commands,
source stages and test limits. The 2026-12-28 Linux run passed 345 runtime
library tests, 14 process tests and 30 bridge tests. Shared all-target Clippy
passed with warnings denied. The engine passed 1,624 tests with three existing
ignores, including a passing group of 138 live VBA cases. The inner cases
are counted within that group, so do not add their count to the total.
The earlier 1,614-test run and repeated 118-check battery are historical.
The [review history](vba-review-followup.md) tracks all six original clock
allowances through their removal in the current proposals.

Integrated remote CI, corrected native Windows/Excel/COM/ADO/printer acceptance,
real FRM/FRX/XLSM corpus and GUI/keyboard/screen-reader acceptance remain pending.
Cross-compilation or an earlier portable build opening does not establish them.
No percentage of VBA/Excel compatibility is asserted.

## How to build and report a problem

Use the matching GridCraft and sibling craft-libs sources in
[the current staging setup](vba-shared-migration.md). The standalone repository
is an optional launcher proposal, not the interpreter's proposed owner. Set
GRIDCRAFT_VBA_EXECUTABLE to the matching native craft-vba executable. Workbook consent,
automation read/write roots and existing file grants still apply. Follow
[the resource guide](vba-test-resources.md) for the live-test environment.
validation/v59 through validation/v63 provide original regression macros in GridCraft.

Report a minimal macro, expected/actual result, error text, both commit SHAs, OS,
locale and reproduction steps. Remove private workbook content first. Do not post
credentials or customer documents. Check the limitations before reporting a missing
member. Original maintainers decide integration and release policy.

## Provenance

Behavior comes from public Microsoft Learn/MS-VBAL/MS-OVBA documentation linked by
the increment contracts. Test macros are original synthetic examples. No Office
installation, proprietary source, proprietary screenshots or third-party workbook
content was used for the recorded synthetic validation. Original WinSafe and
shared-wrapper provenance/notices are retained. Former fork records are archived
under docs/history/winsafe-fork, not selected dependencies. Development used AI
assistance; recorded checks have explicit source-stage and coverage limits.
