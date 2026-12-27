# Experimental VBA runtime and UserForms

> Current v63 integration: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 22. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last reviewed: 2026-11-09. Last updated: 2026-11-20.

This beta connects GridCraft to a matching native **craft-vba** interpreter,
proposed with the reusable bridge in sibling craft-libs crates. The standalone
repository is a compatibility-launcher proposal. See [current ownership/build](vba-shared-migration.md).
It requires UserForms capability version 14; older interpreter builds are rejected before a
form macro runs. It does not provide complete Excel VBA compatibility. A supported hierarchical binary MS-OFORMS subset
is now discovered inside the workbook; see [native form import](vba-binary-forms.md). Existing unmodified VBA projects remain
byte-preserved. Reading project bytes does not itself execute VBA. Supported Open events run
only through documented user consent; agent-origin automatic events are suppressed. Execution is native-only; the web build keeps file support
and reports that execution requires the native application.

## Architecture and ownership

The dependency alias `gridcraft-vba-bridge` selects proposed shared
`craft-vba-bridge`. This engine/UI-independent bridge contains the bounded JSON-RPC process client and portable text-form
model and MSForms list state, with no engine or UI dependency. `engine::cmd::vba` (L5) translates host requests into
existing commands. `ui-egui::vba_ui` (L6) renders forms and dispatches events through commands.
The interpreter owns its AST, variables and object paths. GridCraft owns `Session`, workbook
snapshots, cells and form controls. No Rust reference, raw pointer or FFI crosses the process.
One request starts one interpreter process, with a 30-second CPU/RPC deadline (time explicitly awaiting a modal UI event is excluded); the process is
killed and reaped on success and failure. Requests and responses are bounded to 16 MiB;
request count, range sizes and form/control counts are capped. This is process isolation, not
an operating-system sandbox. The add-in executable must come from a source the person trusts.

| VBA | Interpreter representation | GridCraft mapping |
|---|---|---|
| `Sheets(name)` / `Sheets(1)` | `XlObj::Worksheet` via worksheet object path | checked `Workbook::sheets` lookup; Office bridge indices are zero-based |
| `ActiveSheet` | `getActiveWorksheet` | `Workbook::active_sheet()` of the current document |
| `Range("A1:B2")` | `XlRange` with zero-based inclusive bounds | checked `RangeRef` and `CellRef` |
| `Cells(1, 1)` | VBA indices converted to zero-based by craft-vba | cell A1; invalid indices refused |
| `.Value` / `.Value2` get | `host/sync` load of values | `Sheet::value`, scalar or 1-based 2-D VBA array |
| `.Value` / `.Value2` set | batched set action | `range.setValues`, with exact matrix dimensions and `parse: false` |
| `.Formula` set | formulas set action | same engine write path, formula parsing and dependency tracking |
| `For`, `For Each`, `Do`, `While`, `If` | existing craft-vba AST/interpreter | control flow stays in the interpreter; host calls read/write cells |
| `.Show vbModeless` | registered form object | once-per-load Initialize, Activate, then visible egui window |
| `.Show` / `.Show vbModal` | suspended interpreter call | `vba.start` + main-thread polling; nested modal forms; Hide/Unload resumes the caller |
| `Dim` at module scope / `Static` | typed checkpoint | scalar values, bounded arrays/Collections and supported Excel/form references |
| `Me.Amount.Value` | form/control handle | document-scoped control state |
| `Save_Click`, `Amount_Change` | qualified event procedure | a request/checkpoint for modeless events, or dispatch inside the suspended modal interpreter |

`Session::execute` and the existing commit path preserve sheet protection, recalculate dependent
formulas, and record undo. A failed macro rolls its workbook changes back; successful macros and
events each form one undo step. Queued writes are flushed by craft-vba before it returns.
Cell data is a sparse copy-on-write `CellStore`, not a dense matrix to expose to foreign code.
Controls and supported module/Static values retain their state across separate events. The host
holds bounded typed runtime checkpoints per document and project generation. Successful runs
publish them; failed or cancelled runs leave the previous checkpoint intact. Source changes,
revoked consent, Reset and document close invalidate state. Supported programmatic control
Value/Text/ListIndex changes raise Change synchronously when the resulting value differs;
recursive dispatch is bounded by the interpreter's call depth and instruction budget.
Classes, document events and native Dictionary extend this in [the v5 specification](vba-classes-events.md).
See [runtime state and modal scheduling](vba-runtime-state.md) for exact limits.

## Commands

- `vba.enable {enabled: true|false}`: consent scoped to the current document and project bytes;
  changing the VBA project invalidates consent for a workbook opened from a file.
- `vba.status`, `vba.list`, `vba.modules`: inspect status, runnable Subs and module sources.
- `vba.saveModule {name, source, kind?, sheet?}`: create/update source using craft-vba's MS-OVBA writer.
- `vba.run {name: "Module1.Fill"}`: run a supported Sub synchronously (modeless forms only).
- `vba.start {name}`, `vba.poll`, `vba.cancel`: cooperative native execution with modal forms.
  The workbench Run button uses this path; the GUI polls without blocking a Session borrow.
- `vba.reset`: clear variables and unload forms, without changing the VBA source.
- `vba.importForm {source}`: import a text designer and its VBA into a class module.
- `vba.forms`: inspect supported text and native binary designers, without running their VBA.
- `vba.documentEvent {event, sheet?, range?}`: explicitly dispatch supported document events; BeforeClose returns a veto.
- `vba.formDiagnostics`: inspect unsupported native forms and rendering limitations.
- `vba.formEvent {form, control?, event, value?, listIndex?, selected?}`: dispatch Click/Change and supported form lifecycle handlers; QueryClose honors ByRef Cancel.
- `vba.hideForm {form}`: hide a window, keeping its state.

Stored GridCraft scripts and declarative macros cannot invoke `vba.*` commands: they cannot
approve or launch a different runtime. Unknown host methods and object paths are refused.
The process path comes from `GRIDCRAFT_VBA_EXECUTABLE` or the installed `craft-vba` on PATH,
never workbook data. Each open workbook has its own forms and approvals.

## Running the prototype

Build the matching interpreter in sibling craft-libs using
[the current staging setup](vba-shared-migration.md), then launch GridCraft:

```sh
GRIDCRAFT_VBA_EXECUTABLE=/absolute/path/to/matching/craft-vba cargo run -p gridcraft
```

Open Automate > VBA. Save `examples/vba/Demo.bas` as module `Module1`, import
`examples/vba/Entry.frm` in the text UserForm section, and run `Module1.Fill`, then
`Module1.OpenEntry`. Changing Amount writes twice its value to C2; Write to A2 updates A2,
and its dependent B2 recalculates. Undo reverses each event's cell changes.

Save as `.xlsm` to retain VBA. Text designers travel in bounded hidden `_gc_vbaform_*` names,
using GridCraft's existing stash format, while code travels in `vbaProject.bin`. These hidden
names are a GridCraft extension, not an Excel UserForm designer. Excel cannot reconstruct our
text form's visual layout from them. Supported binary designers are now read directly from the preserved project; layouts are
not converted into hidden text names. Unsupported forms produce per-form diagnostics.

## Supported forms and limitations

The text subset accepts VB.UserForm/MSForms.UserForm and Label, TextBox, CommandButton,
CheckBox, ComboBox, ListBox, OptionButton and ToggleButton controls, plus Frame/MultiPage/Page containers.
OptionButton groups are scoped by their direct container and GroupName. Additional text control properties include MultiLine,
MaxLength, masked PasswordChar, Tag and ControlTipText. Runtime control coordinates and
form Width/Height use points; Name is read-only. Native import has its own supported-control subset in
[vba-binary-forms.md](vba-binary-forms.md). Coordinates use twips (20 per point); properties,
names, finite dimensions, source size and duplicates are checked. Control state supports
Value/Text, Caption, Enabled and Visible. The ListBox/ComboBox implementation now includes:

| Member | Implemented behavior |
|---|---|
| `AddItem [item [, index]]` | append/insert a row, retaining selection identity after insertion; no item adds an empty row |
| `RemoveItem index`, `Clear` | remove rows and adjust selection; clear removes all data and selection |
| `ListCount`, `ListIndex` | row count, zero-based focused row or -1 |
| `List(row [, column])` | indexed scalar get/set; indexes are zero-based |
| `List = array`, `array = List` | bounded rectangular 2-D scalar arrays; returned bounds start at zero, even when input is a 1-based Range.Value array |
| `Column(column [, row])` | scalar get/set, defaulting to the focused row; no current row reads Null |
| `Column = array`, `array = Column` | transpose the 2-D array between column-major and row-major views |
| `ColumnCount` | -1 shows all available columns, 0 shows none, 1–10 displays that many |
| `BoundColumn` | 0 returns the list index; 1–10 chooses the stored Value column |
| `TextColumn` | 0 uses the index, -1 uses the first visible column, 1–10 selects the text column |
| `ColumnWidths` | semicolon-separated point widths, optional ` pt` suffix; zero hides a column |
| `Selected(row)`, `MultiSelect` | ListBox single, multi and extended modes; multiple selection returns Null for Value |

The renderer keeps selection by row, so identical item labels remain separate. Multi toggles
rows on click; Extended supports Ctrl/Command toggles and Shift ranges. The engine receives
an atomic `listIndex` and `selected` row-index array before invoking the event handler.
A changed list selection raises Change before Click; a repeated click raises only Click.
Both handlers share one interpreter and one undo group through the optional `before` event
parameter of `macros/runEvent`. ComboBox
dropdowns share the matrix and binding properties; VBA may set editable text absent from the
list. Lists are limited to 10,000 rows, 10 columns, 64 KiB per text cell and 4 MiB aggregate
control state per document. Numeric IDs loaded from worksheet floating-point cells match
integer VBA values and equivalent text IDs without an artificial `.0` suffix. Rejected list
mutations leave the previous state intact.

The implementation follows the public Microsoft Forms references for
[List](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/list-property-microsoft-forms),
[Column](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/column-property),
[ListIndex](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/listindex-property),
[MultiSelect](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/multiselect-property-microsoft-forms)
and [BoundColumn](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/boundcolumn-property).
These tests establish the implemented subset, not full MSForms parity.

To try the product picker, enter three product rows in A1:C3 (ID, name, price), import
`examples/vba/Products.frm`, save `Sub OpenProducts(): Products.Show vbModeless: End Sub` in a
standard module, and run it. Changing Catalog writes the selected ID/price to E2:F2; Save writes
the category and selected-tag count to G2:H2. Tags deliberately includes duplicate labels.

[The binding increment](vba-bindings.md) added RowSource/ControlSource,
ColumnHeads and editable/list-only ComboBox subsets; these are not wholly missing.
Broader binding/reference-shift/matching semantics, keyboard/accessibility and
complete property/event/error parity remain work.

Form Hide preserves state; Unload resets it for the next Initialize. Unsupported properties
and nested controls return errors rather than silently disappearing.

**Remaining:** full MS-OFORMS/Excel coverage, additional native controls/FRX formats,
binary designer editing/export, real-file acceptance, complete application/document
events, third-party visual ActiveX controls and external class/interface/event parity.
Text designers, supported native containers and standalone FRM/FRX import exist as
bounded subsets. Approved scalar Windows COM exists through [the broker](vba-com.md),
not full ActiveX/COM parity; remaining SAFEARRAY/ByRef/out marshalling requires
implementation and acceptance. MsgBox queues an informational message and returns
vbOK; other button sets remain work. TextBox Change handlers must tolerate temporary
empty/non-numeric input while typing.

AI-origin requests may inspect/edit source but cannot enable/run VBA, grant
capabilities or drive execution/debugger events. Normal user consent/grants apply
separately. Workbook rollback does not undo external COM/database effects.

## Verification

See [native VBA test resources](vba-test-resources.md) for runtime skips,
`GRIDCRAFT_VBA_REQUIRED=1`, fixture setup and filtering the live cases.

```sh
cargo test --locked --manifest-path ../craft-libs/Cargo.toml -p craft-vba-bridge
cargo test -p gridcraft-engine cmd::vba::tests
GRIDCRAFT_TEST_VBA=/absolute/path/craft-vba/target/debug/craft-vba cargo test -p gridcraft-engine live_vba_
cargo xtask ci
```

The full UI suite uses the optional pinned craft-fonts input from `.github/workflows/ci.yml`;
set `CRAFT_FONTS_DIR` to that checkout when reproducing multilingual UI tests.

The live integration test starts the real interpreter, writes through a loop and conditional,
checks dependent formulas and rollback, imports a form, dispatches Change/Click events, checks
undo, saves/reopens `.xlsm`, and checks that reopening requires consent again. The ordinary
unit tests do not depend on an installed interpreter. Binary fixtures are generated in code.

The list integration test uses the real process boundary to load Range.Value into a ListBox,
read/write indexed cells, transfer and transpose Variant arrays, evaluate LBound/UBound,
select duplicate labels, dispatch Change/Click, write IDs/prices/category/count to worksheet
cells, insert/remove rows, and roll back worksheet/control state on a macro error.

The remaining work is tracked in [VBA compatibility work list](vba-compatibility.md).

The cell adapter also supports NumberFormat, Font (Bold, Italic, Strikethrough, Name, Size,
Color, Underline), Interior.Color, ClearContents, ClearFormats and Clear through existing
engine commands. Protection, recalculation and undo follow those commands. Mixed font
properties and the full Excel formatting/error semantics still require broader conformance.

## Worksheet/form bindings (v6)

RowSource, ControlSource, ColumnHeads and editable/list-only ComboBox are supported
for the documented subset. Both binaries must use UserForms protocol 8; checkpoint schema
remains 2. See [bindings](vba-bindings.md) and the [mission](vba-mission.md).

The v7 [ADO / SQLite adapter](vba-ado.md) supplies bounded native database operations; complete COM remains outside that adapter; see the v8 bridge.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.
