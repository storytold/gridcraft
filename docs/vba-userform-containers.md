# UserForm containers — v19

Updated: 2026-11-20. Matching GridCraft + craft-vba: UserForms capability **14**,
runtime checkpoint **9**, debugger **1**. Restart after upgrading; older checkpoints
are intentionally refused.

This increment supports hierarchical **text** designers: Frame/Page contain controls,
MultiPage contains Pages. Names are unique, parent identity and designer order are
retained. Inputs are bounded to 256 nodes and 16 nesting levels. Invalid hierarchies
are rejected before replacing a design. The native importer now decodes Frame/MultiPage/Page child storages and an explicit
FRM/FRX pair with a CFB designer payload. Native designers remain read-only.

The renderer clips children, inherits Visible/Enabled from ancestors and displays
only the active page. Both normal and cooperative-modal event runners reject events
from hidden-page or disabled-ancestor controls. Programmatic access remains possible.
OptionButton exclusivity is scoped by direct container and GroupName.

| Expression | Supported behavior |
|---|---|
| Frame.Controls, Page.Controls, Me.Controls | Read-only direct-child collections |
| Tabs.Pages, Pages(index/name), Pages.Item(index/name) | Designer-defined pages, zero-based indexes |
| Collection.Count, For Each | Count and bounded snapshot enumeration |
| Tabs.Value | Active index, -1 hides all pages; invalid updates are atomic |
| Tabs.Count, Tabs.SelectedItem, Tabs.PageName | Page count and object references |
| Control.Parent, Page.Index | Parent object and read-only page index |

Form-level named members retain the earlier flattened lookup. Collections survive
module/Static checkpoints and cannot be modified via the owning control. Runtime
Add/Remove/reordering/indexed collection assignments are unsupported.

Programmatic Value changes use the existing Change path. A user tab selection runs
Change before Click in one event group. Clicking the active tab causes neither.
Full programmatic Click/focus/keyboard event conformance is not claimed.

The toolbox adds Frame/MultiPage/Page. New MultiPage starts with two Pages. Select a
Frame or Page before adding children; select MultiPage to add a Page. Invalid insert
targets are refused. Designer navigation is temporary and does not rewrite initial
Value. Geometry stays relative. Nested edits preserve untouched source bytes and VBA;
subtree deletion keeps event code. Local Undo/Redo, conflict checks and XLSM persistence
remain. Page geometry follows its MultiPage; tab headers use 26 points and GridCraft
fonts/styling. Painted client areas reserve their complete window size.

Import examples/vba/ContainerDemo.frm, run ContainerDemo.Abrir and Inspecionar, select
Resumo and click Confirmar pedido. This original synthetic example exercises options,
collections, persisted aliases and cell writes; it is not the user's PDV.

Remaining: binary designer writing, other FRX resource formats, promoted nonzero site depths, missing controls,
fonts/colors/images, scrolling/zoom/tab-order/focus/cycle, runtime collection mutation,
typed external MSForms interfaces, complete property/event/error conformance and
acceptance in Windows, Excel and the actual PDV.

Public references: [MultiPage](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/multipage-control),
[GroupName](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/groupname-property),
[SelectedItem](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/selecteditem-property).

## Binary import — v19

The MS-OFORMS importer follows child storage IDs (`i01`, `i02`, …), preserves
preorder parent edges and decodes the MultiPage TabStrip and `x` stream. PageIDs
associate tabs with Page storages even when storage/site order differs. It validates
selection, names/counts, duplicate IDs, bounds and missing/truncated records before
publishing any form. Top single-row tabs are supported. Transition animation,
pictures, scrolling/zoom and custom ActiveX class tables are rejected or remain
explicitly unsupported. Nonzero promoted site-depth encodings are refused.

In the editor's import page, enter explicit UTF-8 `.frm` and `.frx` paths and choose
**Import files**. Text forms can leave FRX empty. At command level use
`vba.importForm {source, frx}` where `frx` is base64 of the explicitly selected bytes.
Importing never runs the source or grants macro, file, COM or database permission.
Save the workbook as XLSM after import; a received workbook still requires Enable
Content before execution. Existing modules/forms with the same name are refused.

The binary FRM path recognizes the MSForms UserForm GUID and exactly one
OleObjectBlob filename/hex offset. It never opens the referenced filename. It accepts
CFB directly at that offset or after an opaque prefix of at most 64 bytes, decoded
with the same bounded importer as XLSM. The prefix envelope is experimental and not
claimed as a complete FRX specification. Other FRX resources, VB6 controls, legacy
FRM encodings and binary re-export are unsupported. The complete designer stream
contents and nested storage paths survive VBA source edits and XLSM saves; the
standalone client's opaque prefix is not inserted into vbaProject.bin.

Limits: 1 MiB FRM text, 8 MiB designer data, 1024 CFB entries, 32 combined forms,
256 visible/control nodes, 16 container levels, 4 MiB host state. Invalid imports
leave the workbook unchanged. Capability 14 must be paired with the matching
interpreter; runtime schema stays 9. The original synthetic `native_containers`
example generates a standalone pair without any Office-generated assets.

Public format references: [MS-OFORMS](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-oforms/9c79701a-8c3e-4429-a139-b60ac3a1d50a),
[MultiPage structure](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-oforms/aa2a2c6b-05e2-461f-a366-c10f15ef7731).

| Revision | Change |
|---|---|
| 2026-11-20 v19 | Binary containers and explicit CFB-backed FRM/FRX import |
| 2026-11-20 v18 | Text containers, direct-child collections and nested designer |
