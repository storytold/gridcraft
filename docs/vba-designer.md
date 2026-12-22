# VBA text UserForm designer — v11

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-17. First functional visual designer for GridCraft's supported flat **text**
UserForms. This is not a writer for Excel's binary MS-OFORMS/FRX format.

## Using it

Open VBA > Form designer > New UserForm, or Insert > New UserForm. Existing text forms have a
Design button in Project Explorer and appear in the designer's selector. The toolbox inserts
Label, TextBox, CommandButton, CheckBox, ComboBox, ListBox, OptionButton and ToggleButton.
Select a control on the canvas or in Properties; drag it to move, or use one of its eight handles
to resize. Drag geometry snaps to 4 points. Form and control coordinates use points in the UI
and twips in the text definition. Scroll the canvas/properties for larger layouts.

Properties edit the caption, form dimensions, control geometry, Enabled, Visible, text for
TextBox/ComboBox, Tag, ControlTipText and supported cell bindings. Other accepted properties
remain in the original text even when they have no property-grid widget. Invisible/disabled
controls are still selectable in design mode. Canvas interactions never run VBA handlers.
Names stay fixed; generated names are unique. Renaming/refactoring handlers is not implemented.
Removing a control retains its VBA handler code. Undo/Redo operate on the local design.

Save form design (or the context-sensitive toolbar Save icon) updates the workbook in memory.
Save the workbook as XLSM to persist the layout. New forms get a class module in the actual
VBA project; event code can then be edited on the Code page. Existing module code is untouched
by a layout save. The normal source/module editor and conflict checks remain independent.

Saving a design refuses while a macro runs or a form is visible. It resets stopped VBA variables,
unloads forms and resets adapter sessions, preventing stale form/control aliases. This can roll
back uncommitted adapter work; committed external effects are still outside workbook Undo.

## Persistence and limits

- `vba.formDesign {name}` returns the exact stashed text, or `source:null` for absent/native-only
  designers. It never activates a form or grants macro consent.
- `vba.saveFormDesign {name,source,expectedSource}` requires the exact previous raw source, or
  explicit null for a new form. Stale saves fail before a write. Existing VBA text embedded in
  the imported designer cannot be edited through this command, and the actual module is never
  replaced. New names cannot collide with existing modules or preserved native forms.
- Source edits splice only the selected property/control span, retaining other bytes, CRLF/LF,
  comments, repeated-property semantics and the trailing VBA source. Failed edits are atomic.
- One Save is one engine Undo step. Layouts use the existing bounded hidden-name text stash,
  survive GridCraft XLSM save/reopen and participate in workbook Undo/Redo.
- Limits: 1 MiB per designer, 8 MiB project designer text, 32 forms, 256 controls/form; eight
  open designer drafts/document. Each draft has at most 20 Undo/Redo snapshots and at most
  1 MiB in each history queue. Source fields/properties retain existing validation caps.
- Dirty design drafts block normal workbook close/quit and macro execution. Closing a dirty
  designer requires an explicit discard decision. Hiding/reopening the editor retains drafts;
  crash/restart recovery is not implemented. Clean cached designs reload on reopen.

## Interoperability and remaining scope

The layout is persisted as GridCraft text metadata. New/edited layouts are **not emitted as
native Excel binary UserForms**, so Excel form-designer/runtime interoperability is not claimed.
Existing native binary designers remain preserved and read-only; no automatic conversion is
performed. Native FRX writing, containers, images, fonts/colours, tab order, control renaming,
alignment/multiselect, a complete property grid and debugger/procedure selectors remain open.
The supported runtime/control set is unchanged, as is interpreter capability 8/checkpoint4.

Tests cover lossless source edits, hostile values, real pointer move/resize, property typing,
local Undo/removal/discard, close protection, engine Undo/conflicts and XLSM persistence. The
optional real-interpreter test creates/saves through the UI, independently updates the class
source, saves layout again without changing VBA, runs the form's Change handler (A1=77), and
reopens the saved workbook to inspect the retained geometry. Screenshots use the native egui
renderer with synthetic data in light and dark themes.
