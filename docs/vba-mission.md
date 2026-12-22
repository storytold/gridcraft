# VBA compatibility mission

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last updated: 2026-11-21 (America/Sao_Paulo). Working milestone: v22, contextual completion, project Object Browser and stored-value trees.

The mission covers the interpreter, Excel object model, imported forms, native UI, external
adapters and acceptance tests. It is not closed by producing a demo or assigning a compatibility
percentage. Each row requires an explicit implementation, a bounded failure mode, regression
evidence and eventually real-file/platform validation. Implementation and acceptance are distinct.

| Track | Implemented and exercised | Remaining scope |
|---|---|---|
| Language | procedures, typed values/arrays, loops, conditions; v13 [UDT records, typed enum names, GoSub/Return and structured Resume](vba-language.md); module/Static/record checkpoints | v14 adds [events/interfaces/fixed strings and six verified native APIs](vba-language-v14.md); complete MS-VBAL conformance, binary UDT/Variant interop, general nested-label control flow and arbitrary native declarations remain open |
| Classes | New/As New, independent fields, Me, methods/ByRef, Get/Let/Set, default properties via VB_UserMemId, Initialize/Terminate, identity, persistent aliases and class cycles | project-class WithEvents/RaiseEvent and Implements supported in v14; host/COM event sources, external interfaces, predeclared instances, full enumeration and lifetime/error conformance remain open |
| Cells | checked Sheets/Range/Cells, values/formulas, supported font/fill/number formatting and clearing, recalculation/protection/undo | full Range surface, Areas/Intersect/Union, more application settings, tables/charts/names/data access and Excel function dispatch |
| Document identity | workbook/sheet code names in XLSM, kept through tab rename; copied sheets do not reuse the original module; runtime handles follow sheet UID | complete document-module object behavior and edited-file interoperability in Excel |
| Events | Change, SelectionChange, sheet activation/deactivation, workbook sheet events; Open after consent; explicit cancellable BeforeClose; persistent EnableEvents and bounded recursion | project-class ordered events supported in v14; all edit commands, multi-area targets, Calculate/save/close/window lifecycle, host WithEvents and complete ordering/conformance remain open |
| Event transactions | common cell edits and handlers share one undo group; asynchronous polling/cancellation; errors restore cells/forms/runtime | cross-system transactions for external adapters and broader UI interaction validation |
| Native UserForms | bounded flat MS-OFORMS import with six controls, diagnostics and preservation | containers, complete property masks/control set, standalone .frm/.frx and real-file corpus |
| Native form UI | modal/modeless, nested Show, Hide/Unload, supported lifecycle, close veto and cancel | focus/keyboard/accessibility depth, exact layout/scaling and more events |
| Text forms | eight control types; text/list metadata, layout and OptionButton grouping | Frame/MultiPage/TabStrip/Image/SpinButton/ScrollBar and container scopes |
| ListBox/ComboBox | indexed/List/Column arrays, binding columns, row identity, multi-selection, checked RowSource/ControlSource, ColumnHeads and editable/list-only ComboBox | binary binding-property import, structural reference shifts, dynamic names, MatchEntry/MatchRequired and full MSForms event semantics |
| Scripting library | bounded native Dictionary: methods, default Item, CompareMode subset, keys/items, aliases/checkpoints | full locale/key/error parity, other scripting objects, complete COM marshalling/events/ActiveX and platform acceptance |
| Database | authorized native SQLite adapter: ADODB Connection/Command/read-only Recordset/Fields, scalar input parameters, schema tables, nested transactions and failure/cancel rollback; [contract](vba-ado.md) | generic COM/OLE DB/ODBC providers, Access/SQL Server, updatable recordsets, BLOB/output parameters, complete ADO semantics and real-PDV acceptance; committed external effects are outside cell Undo |
| Printing | existing GridCraft commands are available as future adapter targets | PrintOut/PrintPreview/ExportAsFixedFormat bindings, device/options mapping and user-facing job lifecycle |
| Platform APIs | approved Windows IDispatch classes through an isolated STA broker, safe Rust calls and document-scoped grants; exact [COM subset](vba-com.md) | full VARIANT/SAFEARRAY/ByRef/PUTREF/enumeration, GetObject/events/ActiveX, general native declarations beyond the verified v14 registry and Windows acceptance |
| VBA workbench | [v21 live debugger: CPU pause, fault frames/retry, bounded Set Next Statement, pure Watches, paused-frame Immediate and conditional breakpoints](vba-debugger.md), parsed procedure selector and aligned source gutter; [v11 text designer](vba-designer.md), maximized workbench/compact icon bars, project tree/tabs, kind/sheet-safe save, source colours, conflict/close guards, read-only properties/form preview, permissions and bounded execution output | [v22 contextual completion/project browser/stored trees](vba-editor-v22.md) are implemented; complete binary designer/property/control support, full semantic completion, refactoring, external references, cross-block relocation, native docking and draft recovery |
| Acceptance | synthetic Rust/VBA fixtures, actual interpreter process tests, native builds and WASM build gate | authorized real workbooks, original PDV inventory, Excel/Windows/macOS/BSD and pinned external corpus |

## Next dependent blocks

1. Finish class/event edge cases with conformance tests, including default/reference semantics,
   document lifecycle and all editing paths. Keep unexpected failure/cancellation atomic.
2. Add form containers/properties/import records, retaining original bytes and diagnostics for
   unsupported content. Complete binding conformance and binary binding-property decoding;
   the checked text/runtime binding subset is documented in vba-bindings.md.
3. Build external adapters around explicit host capabilities. A database path, printer or native
   library never becomes authorized merely because it appears in workbook data. Start with the
   required PDV APIs; implement real operations and errors rather than successful placeholders.
4. Inventory the real acceptance workbook once its complete source/dependencies are available.
   Record every unsupported member/reference/control and build a regression for each behavior.
5. Validate the supported implementation on target platforms and in Excel, and review source
   edits, file metadata/signatures, licensing and resource limits before release.

No background service, recurring task, fork, commit, PR or release is created by this document.
The checklist records the authorized development scope and its current evidence, not a claim
that every row is complete or that development runs while the assistant is inactive.

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.

V15 adds [required ByRef UDT array parameters](vba-udt-arrays.md). Other UDT gaps remain open.
