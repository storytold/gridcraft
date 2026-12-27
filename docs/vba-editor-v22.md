# VBA editor v22 — completion, project symbols and stored-value trees

Updated 2026-11-21 (America/Sao_Paulo). Use matching GridCraft + craft-vba:
debugger/snapshot **4**, UserForms **14**, runtime checkpoint **9**. No new dependency,
external type library, Office asset or native library loader is introduced.

## Completion

Ctrl+Space or Complete code opens suggestions at a collapsed caret in the source field.
A recognized member receiver also opens suggestions after typing a dot. Up/Down chooses,
Tab/Enter accepts, Escape closes, and mouse selection restores the source caret. Typing
filters the list. Insertion replaces only the prefix before the caret; following source,
Unicode text and other drafts remain intact. A source selection is not replaced implicitly.
Suggestions are disabled while a macro runs or is paused, and inside comments/strings.

Saved parser metadata supplies procedures, parameters, local/module variables, constants,
UDT fields, enums, events and native declarations. Private members are excluded through
external class/module receivers; Me permits the current class's stored declarations.
Simple draft Dim/Static/module declarations and parameters can resolve a receiver type;
other draft identifiers are explicitly marked as draft words. A small manually verified
GridCraft host subset supplies Range/Cells, worksheet/workbook, Application, Debug and Err
members. No host accessor, constructor or VBA Property Get is called for suggestions.

This is bounded contextual completion, not a full language server or semantic compiler.
Complex chained expressions, With receivers, some declaration forms, overload resolution,
COM type libraries and complete Excel/MSForms catalogs are outside this increment. Saving
and refreshing supplies the authoritative parsed project catalog. Suggestions do not
prove that a source fragment compiles or that an external API is available.

Lists are capped at 32 results (512 candidates before sorting), draft scans at 2,048 words
and normal source-size limits. Lists are cached while the text/caret is unchanged.

## Project Object Browser

F2, View → Object Browser or the Object Browser tab opens a searchable read-only project
catalog. Rows identify module, scope, declaration kind and name; selection shows a signature
summary and visibility. Go to definition uses parser source locations and preserves unsaved
tabs. Where the AST has no physical declaration location (for example module fields), the
navigation button is disabled rather than inventing a source coordinate. Signatures omit
optional default expressions and are not a verbatim source reconstruction.

Metadata version 1 is returned with macros/modules. Limits: 1,024 symbols per module,
2,048 per project, 64 nested declaration blocks, 32 signature parameters, 1,024 signature
characters and 256 displayed search results. Truncation is reported. Metadata inspection
works with macro execution disabled and never changes workbook contents. External COM
references/type libraries are not loaded or registered by this browser.

## Expanded locals and Watches

While paused, Inspection depth selects 0–4. Depth 0 preserves shallow inspection. Increasing
it requests stored children; use the row expanders in Locals or Watches to display them.
Arrays include checked multidimensional indexes. UDT records and project classes expose
stored slots; Collections and native Dictionary expose stored items. Objects belonging to
Excel/COM/ADO/UserForms stay shallow, and property procedures/default members never execute.

Limits are shared across the whole snapshot: 256 child nodes, 32 children per node, depth 4,
clipped values and the existing 2 MiB snapshot limit. Cycles, borrowed containers and
truncation are labelled explicitly. Use an indexed/name Watch or an explicit Immediate query
for further values. Expanding a value does not change it, initialize an As New variable,
invoke a getter or access an external service. Invalid previewDepth preserves the pause.

## Still open

Full semantic IntelliSense, rename/refactoring, external references/type libraries,
binary forms and native docking remain incomplete. [v24](vba-editor-v24.md) added
supported chained/With completion and signature help; [v25](vba-editor-recovery-v25.md)
added saved-workbook code/tab/breakpoint recovery. Untitled/designer recovery and
complete compatibility/platform acceptance remain open.
See the packaged VALIDATION.md for the exact tests and builds that ran.
