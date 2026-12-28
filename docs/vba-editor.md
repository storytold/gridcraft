# VBA editor — v22, contextual completion and project browser

> Current v63 integration: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 22. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-18. This is original Rust/egui UI around the v8 interpreter/host contract
(UserForms capability 11, checkpoint 7). It does not add complete VBA, MSForms or debugger parity.

## Layout and operations

The workbench opens maximized inside the current GridCraft client area and follows viewport
resizing. A Restore button returns to a separate resizable floating window; Maximize restores
the full workspace. Back to sheet and Close hide the editor without dropping its drafts. This
is an in-app workbench, not a separate native editor window or an OS fullscreen toggle.

Compact menus sit above a row of 16-pixel code-drawn icons in 25-pixel button targets. Groups
contain save/new/refresh, copy, run/stop/reset/list, panel visibility and code/form/help views.
Only implemented actions appear. The v12 Debug menu connects to the live interpreter; see [vba-debugger.md](vba-debugger.md). Every
icon button has a localized accessible name, tooltip, enabled state and theme token colours;
the macro target and content-consent control stay visible. The command row wraps on narrower
viewports. It uses the existing original GridCraft icon set, not vendor images or fonts.

The workbench has a Project Explorer at the left, properties below it (editable for text designs), module tabs
in the middle and bounded command/execution output below the code. The panel boundaries resize independently. View
toggles restore hidden regions. Workbook titles, worksheet code names and modules come from
the open document and the actual interpreter, not demonstration rows. Other open projects
activate through `window.activate` before their code is loaded.

The explorer separates workbook/sheet document modules, supported forms, ordinary modules and
classes. A module opens its own draft tab; opening a workbook or another module does not replace
someone else's draft. New ordinary/class modules have unique names. Save uses `vba.saveModule`,
retains the module kind and binds document modules to a stable sheet UID resolved at write time.
Deleting a target sheet refuses the write. Existing module names are not renamed by this editor.

Code has VBA lexical colours, a caret line/column indicator and the existing editor's local
undo, indentation and clipboard handling. Runnable names are read with `vba.list`; the first
available macro replaces an invalid default target. Run/Stop/Reset use the actual cooperative
runtime. Unsaved or conflicting source must be saved/discarded before Run. The Output region
contains real command results and completed `vba.poll` results/errors; it is not an Immediate
evaluator and does not claim a complete Debug.Print implementation.

Import and permissions remain available in dedicated pages: text UserForms, explicit macro
consent, ADO/SQLite path grants and exact Windows COM ProgID grants. No file can grant itself
permissions through the editor. Configuring a grant keeps the v8 reset and external-effect
semantics. The editor does not run arbitrary native libraries merely to display the tree.

## Drafts and conflicts

Drafts are keyed by the never-reused open-document UID. Each tab also has a stable identity
independent of its editable name. Refresh updates clean tabs and retains dirty text. Immediately
before Save, the host re-reads the actual source and rejects an external change instead of
overwriting it. A conflicting draft can be copied and explicitly discarded/reloaded. Closing
a dirty tab requires a visible discard choice; hiding the editor keeps the drafts in the session.

Normal workbook/last-window close and quit paths refuse unsaved VBA source, opening the editor
so the person can save or discard it. An explicit force-close remains a discard decision.
Saving a module changes the in-memory workbook; saving the workbook as XLSM persists it to disk.
Saved workbooks support [explicit code draft recovery](vba-editor-recovery-v25.md). Untitled workbooks and designer changes are excluded. The untouched starter
template is not a user change for workbook-close purposes.

Limits: 32 open tabs per document, 256 source modules, 1 MiB per module source, 8 MiB total
loaded project source and 1,024 runnable names. Oversized source is refused, never silently
truncated on save. Output retains at most 32 entries of at most 4 KiB each; only log display is
truncated, at UTF-8 boundaries. Form/project limits remain those of v8. The source field also
limits newly entered text to 1,048,576 Unicode scalar values; the stricter byte limit applies
when saving.

## Form designer, preview and properties

The [v11 text designer](vba-designer.md) adds a toolbox, control selection, pointer move/eight-handle
resize, common property writes and bounded local Undo/Redo. Layout saves use a guarded engine
command, preserve actual VBA source and reset the stopped runtime. New forms get real class
modules. Dirty designer drafts participate in close/quit/run protection. Save the workbook as
XLSM to persist the GridCraft text metadata; native Excel binary designers are not generated.

The separate read-only Form preview remains available for supported text/native definitions.
Native binary designers are preserved and read-only. This stage does not add full MSForms,
containers/images/FRX writing, name refactoring or debugging. No vendor assets are bundled.

## Acceptance and remaining work

Regression coverage exercises viewport resize/maximize/restore, hiding/reopening with dirty
source, toolbar panel/page actions, independent workbook/module drafts, clean refresh versus external
conflicts, bounded input/logs, explicit discard, workbook-close protection, named UI controls and
read-only control selection. Optional native tests use the real craft-vba process to verify
conflict refusal, sheet binding after insertion/reordering, and editing/saving/running through
the workbench until a real cell changes. The native wgpu harness can capture the editor in
Portuguese with `GRIDCRAFT_EDITOR_SNAPSHOTS=<directory>`. Optional tests are labelled and are not
substituted with a fake Windows COM server.

Current remaining work includes binary form editing/writing, additional controls/
properties/events, external references/type libraries, semantic refactoring, native
docking and platform/real-workbook acceptance. Basic procedure navigation, Locals/
Call Stack/Immediate, conditional breakpoints/Watches, project Object Browser and
contextual completion were implemented in the later milestones below.
[v25](vba-editor-recovery-v25.md) adds saved-workbook code/tab/breakpoint recovery;
untitled-workbook/designer recovery remains open. This is a supported beta subset,
not complete MSForms/Excel/VBA compatibility.

## v12 debugger extension

Updated 2026-11-18: [vba-debugger.md](vba-debugger.md) supersedes the earlier
future-work entries for basic breakpoints, stepping, live locals/call-stack inspection
and procedure selection. It documents the remaining debugger and editor limits.

The v13 [language milestone](vba-language.md) adds original keyword colours for GoSub
and Return and shallow typed-record previews in the existing debugger.

V14 adds [project events/interfaces and native declarations](vba-language-v14.md).

V16 records fixed/dynamic array kinds; see [Erase contract and limits](vba-erase.md).

## v20 debugger extension

Updated 2026-11-21: [vba-debugger.md](vba-debugger.md) supersedes earlier limitations
for expression Watches, explicit paused-frame Immediate commands, conditional breakpoints
and hit counts. Debugger capability 2 is required; UserForms 14 and checkpoint 9 remain.

## v21 execution controls

Debugger 3 adds Pause execution, break-on-error with live fault frames, explicit Retry
and Set Next Statement within the active lexical block. See [the contract and boundaries](vba-debugger.md).

## v22 editing and inspection

[Contextual completion, project Object Browser and bounded stored-value trees](vba-editor-v22.md)
are implemented. Debugger capability 4 is required; UserForms 14 and checkpoint 9 remain.
Earlier milestone limits above are superseded where the v22 contract specifies them.
