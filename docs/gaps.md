# Gaps

> **Last reviewed:** 2026-10-11 · **Last updated:** 2026-12-20 · **Change:** minor (§14: page ranges in File › Print and Export › Create PDF; earlier: §2: defined names are static precedents; earlier: §14: page breaks in Normal view; earlier: `cargo xtask bench`: measured recalc baselines; earlier: File › Print › Settings: Print Selection; earlier: §5: Arabic PDF output preserves cell direction, joined glyphs and RTL sheet geometry; earlier: §17: equations; earlier: §13: Solver Sensitivity report; earlier: §4: chart resizing is no longer a gap; earlier: §13: Analysis ToolPak has all 19 tools; earlier: §4: chart data tables implemented with XLSX round-trip and print/PDF; earlier: §13: Solver Options; earlier: §13: Solver Load/Save Model and Reset All) · **Target:** Microsoft Excel (Microsoft 365)

## VBA upstream synchronization — v49

The native core is synchronized to main `894b418bf24f4366c83e35a964567c876cfe6df1` (0.20.0), retaining the supported VBA layer. See [contract and limitations](vba-upstream-v49.md).



Every known shortfall against Excel, one entry each, ranked by user impact (what blocks someone
using GridCraft for real work first). This is the work list: pick from the top, check the open
PRs first (50 open on 2026-10-10; several already address entries here), and update the entry
when you land work. Estimates are Opus 5.5 agent-hours. Area detail lives in the linked parity
docs; the summary is in [target-app-parity.md](target-app-parity.md).

Kinds: **F** feature · **U** UI/UX · **FF** file format · **H** hardware · **L** localization ·
**P** performance · **S** stability.

## VBA file byte-range locks — 2026-12-11

V48 adds Lock/Unlock syntax and execution, inclusive byte/record ranges, exact ownership and release, bounded cross-process cooperative leases and native Windows byte locks. Runtime stays 22. See [contract, platform differences and limits](vba-file-locks-v48.md). Native Windows/Excel acceptance is pending; this does not close regional text conversion, nested-label flow, host DoEvents or Excel-object gaps.

## VBA native chart objects — 2026-12-10

V47 adds the embedded ChartObjects/Chart/SeriesCollection core over native charts, identity-safe stored references, DrawingML container names, workbook scope and runtime 22. See [contract and limits](vba-charts-v47.md). Chart sheets/Charts/ActiveChart, axes, richer formatting and exports remain open. PivotCaches/PivotTables VBA is the next object block. Existing native PivotTable support does not establish its VBA surface. Native Windows/Excel acceptance remains pending.

## VBA dynamic calls — 2026-12-10

V46 implements CallByName Method/Get/Let/Set, public/interface checks, indexed COM PUT/PUTREF and Nothing. GetObject now distinguishes active lookup, empty-path creation and explicitly authorized regular-file binding. Runtime stays 21. See [dynamic-call contract](vba-dynamic-v46.md). Native Windows/Excel acceptance remains pending; synthetic tests do not establish it. The COM codec still lacks Missing/ByRef/arrays and several Variant types.

## VBA language follow-up — 2026-12-03

V39 adds StrConv case/ANSI/Unicode and bounded locale mappings, Print # and Line Input # over explicitly authorized files, plus checkpoint 19 for packed BSTR bytes. Input #, Write #, Width #, full NLS and regional printing remain open. V38 LSet/RSet and computed branches remain implemented. General nested jumps, further UDT layouts, advanced dynamic-call/COM transport compatibility, DoEvents host integration, regional dates/vbUseSystem/Hijri, wider native calls, COM events and Variant/Error integration remain partial. See [v39 validation](vba-language-v39.md) and GridCraft-VBA-v39-auditoria.md in the source bundle. This targeted audit does not establish full VBA parity.

## VBA objects follow-up — 2026-12-04

V42 adds checked Worksheet.Copy/Move across/new workbooks, explicit and clipboard Range.Cut, relocation of stored native objects, cross-project Change/activation/lifecycle events, global EnableEvents and per-project file authority. Core v41 remains implemented. External dependencies, multiple-sheet transfer, full reentry/window events and foreign range helpers remain partial. The embedded chart core is covered by v47; the remaining chart surface and PivotCaches/PivotTables VBA are pending. See [v42 contract](vba-objects-v42.md). Native Windows/Excel/printer acceptance is pending.

## Beta blockers

No alpha blockers: every core workflow passes the [alpha gate](roadmap.md#alpha-gate).


### 1. XLSX output not proven in Excel or on real files (FF)
- **Missing:** a run over a real-world XLSX corpus, and confirmation that Excel opens what we save
  with no repair prompt (PivotTables, charts, CF, validation, dynamic arrays, tables).
- **Evidence:** round-trip tests cover our own files only (`crates/xlsx/src/tests/`); PivotTable
  round-trip noted as "unverified in real Excel" since 10-07; #64 (dynamic-array flag) shows the
  class of bug.
- **Check:** `packaging/windows/excel-open-check/check.ps1` saves workbooks with `gridcraft-cli` and opens each result in real Excel through COM with `CorruptLoad` = normal load, so a repair is a failure. The 0.12.1 run (18 public synthetic fixtures + 7 feature scenarios: charts, pivots with pivot chart and slicer, CF, validation, tables and names, shapes and pictures, sheets and protection) gave 24 of 25 saved files opening cleanly; the 25th (`gc_legacy_to_array`) is not a repair but Excel taking over 200 s on legacy formulas saved as whole-column array formulas (#410, open PRs #417, #1367, #1660). Still open: a run over a large real-world corpus.
- **Impact:** the main format; a repair prompt or silent loss destroys trust.
- **Estimate:** 15–25 h, plus owner time in Excel. [file-format-parity.md](file-format-parity.md)

### 2. Large workbooks don't open; recalc is single-threaded (P, H)
- **Missing:** streaming read for ~100 MB XLSX; multi-threaded recalc; faster whole-column
  SUMIFS and lookups (100 of either over 100k rows take 0.16–0.59 s per edit); whole-sheet
  operations bounded. A 100k-dependent edit measures 90–106 ms, around the 100 ms target
  (`cargo xtask bench`).
- **Evidence:** #175; `cargo xtask bench`; no threading in `crates/calc`; PR #152 (whole-sheet Fill/Remove Duplicates
  out of memory), PR #151 (current region past 10,000 rows). Landed 2026-12-10: formulas
  referencing most defined names, or using LET variables or LAMBDA parameters (also dynamic
  before), are static dependencies with iterative calculation off, the default (with it on they
  stay dynamic, as before, so loops through or fed by them move at every calculation; a formula
  calling a database function or reading a spill inside a range operand (`B2:(B1#)`) is dynamic
  now without any name, so a loop through or fed by one moves at each unrelated edit, where it
  previously stayed still and Excel moves it at every calculation; were dynamic: a 49K-cell column
  of LAMBDA calls recalculated on every edit; each name is resolved once per graph build and sheet,
  so a definition mentioning another name many times costs its size, not k^depth), names parsed
  when written, as cells are; on a 2011 four-core iMac (i5-2500S, Linux, release
  build, measured 2026-12-09 and 10 on this change against main as of `eef35f26`) a LAMBDA-heavy
  workbook of 51,014 formulas is opened, edited three times and saved about 8× faster, in ~165 s
  instead of ~1,292 s, and opened alone about 2× faster, in ~164 s instead of ~312 s (one run
  each; the other figures are medians of three runs); a lookup-heavy one of 41,232 formulas is opened, edited and saved about 7×
  faster, in ~21 s instead of ~145 s, and opened alone about 2× faster, in ~17 s instead of ~36 s. When another formula reads a formula's spill cells through a defined name, the
  name now behaves as a direct reference does: a loop of that shape runs to the round limit,
  where it previously stopped after two evaluations. Such a loop is wrong both ways (#4470):
  Excel reports it as a circular reference, and whether and how GridCraft should is still open.
  A known regression: when an array is laid out in a later round of a calculation because it
  reads, through a name, a cell an earlier round of the same calculation wrote, a dynamic
  formula (INDIRECT, OFFSET) that read the array's cells earlier keeps a stale value until a full
  recalculation, where it previously got the settled one; a direct reference is left stale in the
  same shape, before this change and after it (#4469). Another: a formula holding a LET over a
  name that reads an array, whose own spill collides with that array, can recalculate to the
  8-round limit and stop in a different state from a full recalculation, where it was previously
  dynamic and settled in two to four rounds; for example B1
  `=LET(seen,N(Feed),IF(seen,SEQUENCE(2)+seen,0))` with `Feed` naming `Sheet1!$A$2` and A2
  `=SEQUENCE(1,MOD($F$1+1,3)+1)*10` (28 of about 700,000 enumerated steps). Still
  single-threaded, and cached values are still ignored on open.
- **Impact:** finance and data users routinely have big workbooks.
- **Estimate:** 25–40 h. [target-app-parity.md](target-app-parity.md#performance), [hardware-parity.md](hardware-parity.md)

### 3. Some unmodelled XLSX content is dropped on save (FF)
- **Missing:** slicers and their caches, timelines, unmodelled `extLst` entries (among them x14 data bar settings beyond a solid fill,
  icon sets, colour scales and the text rules containsText, notContainsText, beginsWith and
  endsWith), chart details. Pass-through (#330) keeps custom XML, external links, connections,
  sheet query tables and supported table-linked query parts, printer settings, form and ActiveX controls, OLE objects and sheet
  backgrounds; x14-only colour-scale, data-bar and icon-set rules with cross-sheet `cfvo` are
  still dropped on read with a warning, while the other Excel 2010 conditional format rules
  (including cross-sheet cell-value and expression rules) are read and written. In tested
  synthetic files, Excel for Mac 16.114 stored cross-sheet expression and `cfvo` rules in x14;
  GridCraft-written main-section cfvo files opened without a repair prompt.
- **Evidence:** `crates/xlsx/src/passthrough.rs` (what is kept, and why the rest isn't).
- **Impact:** open-edit-save still simplifies workbooks with slicers, timelines or Power Pivot.
- **Estimate:** 6–10 h. [file-format-parity.md](file-format-parity.md)

### 4. Charts lose options on round trip; shallow chart model (F, FF)
- **Missing:** axis scaling, label options, error bars, per-point formatting.
- **Added:** data tables beneath supported charts with live source values, legend keys, border controls, XLSX round-trip and print/PDF.
- **Evidence:** `Chart` has a data-label flag, gridline flag, axis titles and no axis bounds; `Series` supports colour, smoothing and trendlines. All 2-D kinds survive XLSX round trip, charts resize from handles (#190), and smooth lines, Switch Row/Column, trendlines and multi-level category axes are in.
- **Impact:** charts are in most business workbooks.
- **Estimate:** 25–35 h for beta (40–60 h full). [chart-parity.md](chart-parity.md)

### 5. Text in non-Latin scripts doesn't render or export (L)
- **Missing:** cross-platform script coverage, Devanagari/Thai shaping verification, non-Latin PDF outside Arabic, Devanagari and Gujarati, and Arabic UI layout.
- **Evidence:** system-font fallback for CJK, Thai and Hebrew landed in #38 (closed #32); #142
  (Chinese text) awaits confirmation; #54 (symbols as boxes on Fedora). Arabic shared shaping/bidi,
  editing and cell Context/LTR/RTL now have focused regressions and full gates. Arabic font
  delivery and PDF output are separate PRs; other script shaping still needs verification.
- **Missing:** CJK font fallback, Thai shaping verification, bidi, non-Latin PDF outside Arabic, Devanagari and Gujarati.
- **Evidence:** system-font fallback for CJK, Thai and Hebrew landed in #38 (closed #32), and for
  Arabic (system, fontconfig and craft-fonts faces); a UI font with Arabic of its own (DejaVu Sans
  in the Flatpak) still draws interface Arabic ahead of fontconfig's choice (#229); #142
  (Chinese text) awaits confirmation; #54 (symbols as boxes on Fedora); the UI shapes Arabic and
  Indian scripts (#4908). PDF now shapes Arabic, Devanagari and Gujarati with licensed glyph outlines, preserves cell reading direction, and mirrors RTL sheets.
- **Impact:** blocks most of the world's users even with an English UI.
- **Estimate:** 12–20 h. [localization-parity.md](localization-parity.md)

### 6. Calculation correctness bugs (F)
- **Missing:** nothing known. The four this entry tracked have landed: 15-significant-digit
  equality (#57, so `=0.1+0.2=0.3` is TRUE and MATCH and COUNTIF agree), spill updates after
  structural edits and cleared blockers (#133, #139; PRs #148, #157), 3-D span deletion (#140),
  and qualified names after a sheet rename (#134). Iterative calculation for circular references
  landed too, with its settings in File › Options › Formulas.
- **Impact:** wrong numbers are worse than missing features, so this entry is kept until the
  oracle suite of §15 can say the category is clear rather than only these five reports being so.
- **Estimate:** — [function-parity.md](function-parity.md#formula-language)

### 7. Legacy `.xls` only partly read; encrypted workbooks can't be saved with a password (FF)
- **Evidence:** #121: Excel 97-2003 (BIFF8) `.xls` files now open (values, formulas, number
  formats, merges, sizes, names, and cell formatting: fonts, fills, borders, alignment); exact theme colours (XFExt), charts, pictures, comments, conditional
  formats, validation and BIFF5 files are not read, and `.xls` is never written. Password-encrypted
  `.xlsx` workbooks (Agile and Standard encryption) open with their password since #11, but are
  saved without it: GridCraft can't write an encrypted file yet. Encrypted `.xls` (FILEPASS) and
  RC4-encrypted files are still refused with a message.
- **Impact:** common in finance, government and anything older than 2007; encrypted files are
  routine in business.
- **Estimate:** 14–21 h (`.xls` objects 10–15, encryption 4–6). [file-format-parity.md](file-format-parity.md)

### 8. PivotTables: no slicers, calculated items, PivotCharts; unverified in Excel (F)
- **Evidence:** `parity-checklist.md` missing `insert.slicer`, `insert.timeline`,
  `insert.pivotChart`, `table.insertSlicer`; calculated items and Generate GetPivotData missing (calculated fields,
  values on rows and GETPIVOTDATA done). Show Details (double-click a value, subtotal or grand total cell) lists
  its source records on a new sheet. The "Enable show details" option (`pivot.options`
  `enableShowDetails`, saved as `enableDrill`) turns it off; it has no PivotTable Options dialog
  yet (command only). Refreshing a file's pivot keeps its sort-by-value, captions, item order and layout settings; Excel's order among items with equal sort values is not reproduced.
- **Impact:** pivots are the analyst's main tool.
- **Estimate:** 20–30 h for beta (25–40 h full).

### 9. Keyboard-first users: key tips, shortcuts, context menus (U)
- Next/previous sheet navigation now skips Hidden and VeryHidden worksheets without activating a
  hidden sheet at the workbook boundary. Other keyboard gaps below remain.
- **Evidence:** key tips cover permanent ribbon tabs; Table Design, Chart Design and Header & Footer have no tab sequences; pending bindings remain for features not built yet (#33, #49); #110 audits shortcuts against Microsoft's lists (not all 200+ documented shortcuts are bound); #28 (selection).
- **Estimate:** 10–17 h (ui-parity's remaining key tips, shortcut and context-menu work). [ui-parity.md](ui-parity.md)

### 10. Crashes and freezes reported from the field (S)
- **Evidence:** #120 (Intel UHD crash on Windows), #117 (error on close, macOS), #166 (freeze opening
  from Finder; PRs #164, #167), #76 (flashing on Windows 11), #130 (caught panic in table styles).
- **Estimate:** 8–12 h plus an autosave/recovery soak.

## After beta

### 11. No localization at all (L)
- Catalog: ribbon-only in five languages (#31, #104, #82; ~12% of strings each), and 943 strings
  (~43%) in Japanese (10-17) and Brazilian Portuguese, including the dialog labels, messages, File
  view and menus. The remaining dialogs, menus and messages are English; en-US function names and
  separators (#45); German in PR #163. **Estimate:**
  100–165 h including #5. [localization-parity.md](localization-parity.md)

### 12. Get & Transform, external data, data model (F)
- No Power Query editor, connections, refresh, From Web/database/folder sources, relationships or
  data model (`data.fromWeb`, `data.relationships` missing). **Estimate:** 60–100 h.

### 13. Analysis tools: Solver, Analysis ToolPak, Forecast Sheet (F)
- Forecast Sheet (`data.forecastSheet`) and the FORECAST.ETS family are in, including Forecast
  Start (hindcast, #785).
- Solver (`data.solver`, #327) has Simplex LP with integer/binary branch and bound, a local
  nonlinear method (augmented Lagrangian, not GRG), the Evolutionary method, and Answer,
  Sensitivity and Limits reports. Report refusal leaves the solution, saved model and history unchanged; a
  successful solve and its reports share one Undo step (#1050). Load/Save Model writes the
  model on cells of its sheet and reads it back; Reset All removes it. Solver Options sets the
  evaluation limit, Integer Optimality and the Evolutionary options, which are saved with the
  model. AllDifferent constraints and the Population report remain.
- The Analysis ToolPak (`data.analysisToolPak`) has all 19 of Excel's tools; their chart output
  remains. **Estimate:** 12–20 h.

### 14. Page Layout view and print polish (U, F)
- Page Layout view landed (#329): paper view with rulers and in-place header/footer editing.
  Margins are dragged on the rulers (#792). Normal view shows dashed page breaks after Page Break Preview or with File › Options › Show page breaks (#2474). Remaining: pictures in headers/footers, Different First Page / Odd & Even pages. Desktop now submits directly through craft-print with printer choice, copies, duplex and grayscale; browser printing stays available. Print Selection landed (File › Print › Settings); Set Print Area is in Page Layout. Page ranges (Pages … to …) are in File › Print and Export › Create PDF (#3016). Driver tray/options UI remains. **Estimate:** 5–10 h.

### 15. Remaining functions and an oracle suite (F)
- 9 missing, 9 stubs; no Excel-computed oracle corpus; #137, #138. **Estimate:** 15–25 h.
  [function-parity.md](function-parity.md)

### 16. Collaboration and review (F)
- No co-authoring, Show Changes, comment navigation, notes ↔ comments
  conversion; cloud storage requested (#86). **Estimate:** 35–55 h (co-authoring scope needs the owner).

### 17. Insert objects (F)
- Ink strokes now survive XLSX save/reopen as editable polylines. Inserted icons still lose their
  identity/artwork on save (#551); native Office InkML import is not implemented.
- SmartArt, signature line, objects, 3-D models, screenshot; 8 shape kinds vs ~170;
  pictures in cells (#61, PR #105). Equations exist (LaTeX source with a live preview, Office Math in xlsx); there is
  no structured (WYSIWYG) equation editing and no ink equations. **Estimate:** 25–40 h.

### 18. Accessibility (U)
- AccessKit on, but no accessible grid/ribbon tree, no high contrast, no checker. **Estimate:** 12–18 h.
  [ui-parity.md](ui-parity.md#accessibility)

### 19. XLSB/ODS beyond values; minor formats (FF)
- XLSB and ODS import values only, no write; no `.prn`, `.dif` or XML Spreadsheet 2003; `.slk` imports values, formulas, number formats and widths. CSV writes displayed values. `.xltx`/`.xltm` save with their template content types, but “new from template” is missing.
  **Estimate:** 15–23 h.

### 20. Multiple windows; pen pressure (H)
- Desktop windows done: a native window per workbook window, New Window on the same workbook,
  Switch Windows, Arrange All. Left: Arrange All across monitors, one window on the web, no
  pressure or tilt in ink. **Estimate:** 5–8 h.
  [hardware-parity.md](hardware-parity.md)

### 21. Automation and add-ins (F)
- VBA projects are preserved. The [editor workbench](vba-editor.md) adds project navigation, source tabs, a [text form designer](vba-designer.md), native form inspection and a [live-stack debugger](vba-debugger.md); binary design writing and advanced debugger conformance remain open. An experimental opt-in native [runtime bridge](vba-runtime.md) runs a supported subset through craft-vba, with persistent module/Static state, cooperative modal/modeless UserForms and a flat native MS-OFORMS subset; full Excel object-model parity, complete class/interface conformance and complete MSForms/standalone .frx remain missing. This does not change the upstream owner decision on VBA scope. No Office Scripts compatibility or general plugin/custom-function API. **Estimate:** previous 25–40 h estimate does not cover full VBA/UserForm compatibility.

### 22. AI features (F)
- No in-app assistant, natural-language formulas or Analyze Data; agent control via MCP is
  already strong. **Estimate:** 30–50 h; model choice needs the owner.

### 23. Mobile (platform)
- No iOS, iPadOS or Android layout. **Estimate:** 30–60 h.

### 24. Fonts and look (U)
- Font weights beyond regular/bold (#168), system font list (#4), Calibri metrics (#29), macOS
  chrome (#169, #170), Linux title bar (#54), icon consistency across apps (#173). **Estimate:** 7–12 h.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-10 | minor | §2: names as static precedents, names parsed when written; measured 2026-12-09 and 10 against main as of `eef35f26`: about 8× faster (~1,292 s → ~165 s) to open, edit three times and save a LAMBDA-heavy workbook of 51,014 formulas |
| 2026-12-10 | minor | VBA v47 native chart objects, identities/names and checkpoint 22 |
| 2026-12-10 | minor | VBA v46 dynamic calls, file/class grants, indexed COM setters and documented SDK fork |
| 2026-12-04 | minor | VBA v40: PageSetup core, deferred printing via the existing pipeline, indexed palette and relative Rows/Columns spans; workbook/chart/pivot VBA remains partial. |
| 2026-12-03 | minor | VBA v39: StrConv subset, authorized Print #/Line Input # and checkpoint 19; 406 targeted tests; native Windows/Excel pending. |
| 2026-12-02 | minor | VBA v28: bounded Range merge/formatting bridge, mixed-state reads, cache invalidation, protection and Undo; broader object model remains open. |
| 2026-11-27 | minor | VBA v27: real Single/CSng, binary32 rounding, ByRef/arrays, Binary tag 4 and checkpoint 12; broader language/Excel/COM conformance remains open. |
| 2026-11-27 | minor | VBA v26: Decimal/CDec Variant subtype, checked LongLong/LongPtr, arrays/ByRef and checkpoint 11; broader language/Excel/COM conformance still open. |
| 2026-11-26 | minor | VBA v25: exact Currency, checkpoint 10 and explicit saved-workbook editor source recovery; full VBA/Excel/COM parity remains open. |
| 2026-11-21 | minor | VBA v24 editor parameter help and typed chained/With completion; external libraries, semantic refactoring and full IntelliSense remain open. |
| 2026-11-21 | minor | VBA v23: stored Mid/Mid$ assignment and bounded InStrRev/Replace/Split; exact Unicode/comparison/storage limits in vba-language-v23.md. Full language conformance remains open. |
| 2026-11-20 | minor | VBA v14: project events/interfaces, fixed strings, six verified Win32 calls and checkpoint 6. Full scope: vba-language-v14.md. |
| 2026-11-17 | minor | VBA v11: lossless text form design, eight-control toolbox, move/resize/property editing, conflict-safe persistence and real event/round-trip tests. |
| 2026-11-17 | minor | VBA v10: compact original icon bars and full-client editor with restore/back actions; interpreter and designer scope unchanged. |
| 2026-11-09 | minor | VBA v8: exact COM ProgID grants, isolated Windows STA broker, safe IDispatch scalar/object calls and persistent handles; platform/feature limits in docs/vba-com.md. |
| 2026-11-09 | minor | VBA v7: native authorized SQLite-backed ADODB, input parameters, read-only snapshots, nested transactions and failure/cancel rollback; generic COM remains open. See docs/vba-ado.md. |
| 2026-11-09 | minor | VBA v6: bounded RowSource/ControlSource, ColumnHeads, editable/list-only ComboBox, document events and Undo-safe binding refresh; full scope in docs/vba-mission.md. |
| 2026-11-08 | minor | Experimental native UserForms: bounded flat MS-OFORMS f/o reader, automatic workbook discovery, diagnostics, BaseClass preservation and synthetic CFB event/round-trip tests. Standalone .frx and full MSForms remain open. |
| 2026-11-08 | minor | VBA v5 classes/default properties, persisted document identity/events, Dictionary and runtime sheet references; full scope in vba-mission.md. |
| 2026-11-09 | minor | VBA runtime v4: persistent module/Static checkpoints, cooperative modal scheduling, lifecycle events, eight text controls and supported cell formatting; full VBA remains open. |
| 2026-11-08 | minor | Experimental VBA ListBox/ComboBox: 2-D List/Column arrays, indexed setters, row identity, binding columns, multi-selection and real interpreter integration tests; binary Excel UserForms and full VBA compatibility remain open. |
| 2026-11-08 | minor | Experimental external VBA runtime and modeless text UserForms; exact supported subset in docs/vba-runtime.md |
| 2026-11-03 | minor | §9: key-tip sequences cover permanent ribbon tabs; Table Design, Chart Design and Header & Footer remain unbound |
| 2026-11-02 | minor | §17: equations (Insert › Equation, LaTeX source, gallery, editor) |
| 2026-11-02 | minor | §13: Solver Sensitivity report: shadow prices, reduced costs and allowable ranges for Simplex LP; Lagrange multipliers and reduced gradients for GRG Nonlinear |
| 2026-11-02 | minor | §4: charts, like every floating object, move and resize from eight handles (#190), so resizing is no longer listed as missing; the evidence is one paragraph again, without the stale "PRs #158, #161 open" |
| 2026-11-01 | minor | §13: the Analysis ToolPak has all 19 of Excel's tools (two-factor Anova with and without replication, z-Test, Fourier Analysis, Random Number Generation, Sampling); its chart output remains. The stale "`data.solver`, `data.analysisToolPak` missing" and "no Forecast Start" sentences removed |
| 2026-11-01 | minor | §4: chart data tables implemented for column, bar, line, area and compatible combo charts, with legend keys and border settings, live source values, XLSX round-trip and print/PDF; other chart gaps remain. |
| 2026-10-31 | minor | §14: page ranges (Pages … to …) in File › Print and Export › Create PDF, and `from`/`to` on `file.print`, `file.exportPdf` and `file.printPreview` (#3016) |
| 2026-10-31 | minor | §13: Solver Options (Max Evaluations, Integer Optimality and the Evolutionary options), saved with the model |
| 2026-10-31 | minor | §13: Solver Load/Save Model (`data.solverSaveModel`, `data.solverLoadModel`) and Reset All (`data.solverReset`), with buttons in the Solver Parameters dialog |
| 2026-10-26 | minor | §1: `packaging/windows/excel-open-check` opens saved workbooks in real Excel and records pass or the exact failure; first run: 24 of 25 open cleanly |
| 2026-10-26 | minor | §5: Arabic PDF output preserves cell direction, joined glyphs and RTL sheet geometry. Other script and UI gaps remain. |
| 2026-10-26 | minor | Arabic shared bidi display/editing and persisted cell reading direction; other script and PDF work remain separate |
| 2026-10-26 | minor | §5: Arabic text renders in cells and the interface: a system Arabic face (Tahoma, Arial or Segoe UI on Windows, Geeza Pro on macOS, Noto Sans or Naskh Arabic on Linux) joins the script fallbacks, fontconfig's Arabic choice, when it has Arabic letters, leads the Arabic fallbacks and draws Arabic wherever the UI or cell font has none, such as the default cell fonts (part of #229; a UI font with Arabic of its own, such as DejaVu Sans in the Flatpak, still draws interface Arabic, left for a follow-up), and craft-fonts' Noto Sans Arabic is a required face allowed on the web. Workbook fonts without Arabic keep every script fallback. Shaping and bidirectional layout remain separate work |
| 2026-10-24 | minor | §14: Normal view shows dashed page breaks (Show page breaks, turned on by Page Break Preview) (#2474) |
| 2026-10-26 | minor | #2: measured with `cargo xtask bench`; 100k-dependent edit around 100 ms, whole-column SUMIFS/XLOOKUP added |
| 2026-10-24 | minor | §8: PivotTable Enable show details: `pivot.options` `enableShowDetails` turns Show Details off for a PivotTable, read and written in XLSX as `enableDrill` |
| 2026-10-24 | trivial | Docs: review fixes: §4 says per-series formatting covers colour, smoothing and trendlines |
| 2026-10-24 | trivial | Docs: §4 (chart PRs #158 and #161 are merged; charts resize from their corner handle, so that is no longer missing), §9 (key tips cover permanent ribbon tabs; contextual tabs remain unbound; estimate from ui-parity's remaining work), §15 (one count, 18 missing and 9 stubs, as function-parity.md has it), §19 (`.xltx` saves with its template type) refreshed; duplicate text removed |
| 2026-10-23 | minor | §14: Print Selection landed in File › Print › Settings (several selected areas print one after the other); "print ranges" removed from the remainder |
| 2026-10-23 | minor | §8: PivotTable Show Details: double-clicking a value cell lists its source records on a new sheet (#2364) |
| 2026-10-22 | minor | §20: a native window per workbook window, New Window on the same workbook and Arrange All on the desktop; left: Arrange All across monitors, the web's one window, pen pressure (estimate 10–14 h → 5–8 h) |
| 2026-10-20 | minor | §11: the Japanese catalog covers the dialogs, messages and menus — 943 keys (~43%), matching the pt-BR coverage; a test keeps the two catalogs in step |
| 2026-10-17 | minor | §6: the five reports it tracked are closed and their PRs merged (#57, #133, #139, #140, #134; PRs #148, #155, #156, #157); the entry stays open for §15's oracle suite |
| 2026-10-17 | minor | Conditional formatting: the 2-/3-colour scale branch of the New Formatting Rule dialog edits per-stop type/value/colour and updates rules in place (part of #1165) |
| 2026-10-15 | minor | §6: Maximum Iterations and Maximum Change in File › Options › Formulas; dropped the stale "no Options dialog yet" |
| 2026-10-15 | minor | §13: Solver prepares reports before committing the solution, model and report sheets together; report refusal preserves the workbook and Undo/Redo (#1050) |
| 2026-10-13 | minor | §8: refresh fidelity for file pivots (sort by value, captions, item order, layout settings) |
| 2026-10-13 | minor | §3: Excel 2010 conditional formats (`x14:conditionalFormattings`, cross-sheet rules) read, evaluated and written back in the extension |
| 2026-10-13 | trivial | §4: multi-level category axes landed |
| 2026-10-12 | minor | §9: next/previous sheet commands retain the current visible sheet and selection when there is no visible destination |
| 2026-10-12 | minor | §8, §15: GETPIVOTDATA added (9 functions missing) |
| 2026-10-12 | minor | rows auto-fit oversized fonts on open and whole-row/column formatting (#833) |
| 2026-10-12 | minor | Page Layout view: dragging margins on the rulers (#792) removed from the §14 remainder |
| 2026-10-12 | minor | §13: Forecast Sheet Forecast Start (hindcast) landed (#785) |
| 2026-10-12 | minor | §17: ink geometry survives XLSX saves; the icon portion of #551 remains |
| 2026-10-12 | minor | §8: values on rows (Σ Values in Rows, `dataOnRows`) laid out, moved and round-tripped |
| 2026-10-12 | minor | Desktop File > Print now discovers printers and submits PDF jobs through pinned craft-print with printer choice, copies, duplex and grayscale; browser printing and PDF export remain available. Remaining print parity includes page ranges and driver-specific tray/options UI; physical printer fidelity needs hardware validation. |
| 2026-10-11 | minor | §6: iterative calculation for circular references landed (Maximum Iterations, Maximum Change) |
| 2026-10-11 | minor | §15: trim-reference operators (`A1:.E10`, `A1.:E10`, `A1.:.E10`) parse and evaluate |
| 2026-10-11 | minor | §4: trendlines (six types, forecast, equation and R²) read, written and drawn |
| 2026-10-11 | minor | §7: password-encrypted workbooks open with their password; saving with one remains (#11) |
| 2026-10-11 | minor | §16: comment navigation, Show Comments, Show All Notes and Convert to Comments landed (#281) |
| 2026-10-11 | minor | §7: `.xls` (BIFF8) import of values, formulas and number formats (#121) |
| 2026-10-24 | minor | §3: query tables attached to tables are kept on save |
| 2026-10-11 | minor | §3: XLSX pass-through keeps custom XML, external links, connections, query tables, printer settings, controls and OLE objects (#330, #324) |
| 2026-10-11 | minor | §13: Forecast Sheet landed (#322) |
| 2026-10-11 | minor | §15: ODDFPRICE, ODDFYIELD, ODDLPRICE, ODDLYIELD added (18 functions missing) |
| 2026-10-11 | minor | §15: PERCENTOF and EUROCONVERT added (20 functions missing) |
| 2026-10-11 | minor | §15: BAHTTEXT added (21 functions missing) |
| 2026-10-11 | minor | §15: TRIMRANGE added (21 functions missing; trim-reference operators still missing) |
| 2026-10-11 | minor | §16: Allow Edit Ranges landed (#307) |
| 2026-10-11 | minor | §8: calculated fields added |
| 2026-10-11 | minor | §8: PivotCharts added |
| 2026-10-11 | minor | §13, §15: FORECAST.ETS family landed (#314) |
| 2026-10-10 | minor | Updated for the 10-10 merges (#17, #31, #38, #62, #82, #104, #116) and the new chart resize bug (#190) |
| 2026-10-10 | minor | Noted that no gap blocks the alpha gate |
| 2026-10-10 | major | Created: 24 ranked gaps with evidence, from the full re-measure and the 60 open issues |

### VBA v12 checkpoint (2026-11-18)

Basic live breakpoints, stepping, run-to-cursor, locals/call-stack inspection, a source
gutter and parsed procedure selection are implemented; see [vba-debugger.md](vba-debugger.md).
Pure expression Watches, paused-frame Immediate and conditional breakpoints/hit counts
are implemented in v20. V21 adds cooperative CPU pause, live fault-frame inspection and
bounded same-block Set Next Statement. V22 adds bounded stored inspection, contextual completion and a project symbol browser.
External type libraries, cross-block relocation, full binary
UserForm editing and broader VBA/Excel/COM acceptance remain open.

### VBA v13 checkpoint (2026-11-18)

Typed UDT records, copy/ByRef storage, checkpoint 5, typed enum names and structured
GoSub/Return/Resume are implemented as documented in [vba-language.md](vba-language.md).
The v14 project-class event/interface and verified native registry subsets are implemented. Host/COM WithEvents, external interfaces, arbitrary Declare ABI, binary record layout, full UDT/Variant
interoperability and general jumps into nested blocks remain open.

VBA v14 adds [bounded project-class events/interfaces, fixed strings and a verified native registry](vba-language-v14.md). Full VBA, host/COM connection-point events, arbitrary native ABI and target-platform acceptance remain open.

V15 closes required ByRef UDT array binding; [binary I/O and broader UDT conformance remain open](vba-udt-arrays.md).

V16 closes the Erase reset/deallocation subset; [remaining array/UDT gaps](vba-erase.md) include temporary locks, binary I/O and broader Variant conformance.

V17 implements the [file I/O, Variant-record and scoped array-lock increment](vba-io-variant-arrays.md). The contract lists tested behavior and remaining numeric/COM/language limits.

V18 adds [hierarchical text UserForms](vba-userform-containers.md) with Frame, MultiPage/Page, fixed collections, inherited interaction state and scoped option groups. Native binary containers/full MSForms remain open.

## VBA custom integration — 2026-12-02 (v32)

The paired craft-vba runtime now exposes worksheet ListObjects, rows, columns,
table ranges, totals and table filtering through existing native commands.
Runtime table identities prevent stale aliases binding to recreated tables.
This does not close the general Excel object-model parity gap. External tables,
multiple workbooks and full printing/chart/pivot VBA remain outside the contract.
See ../../docs/vba-tables-v32.md for supported operations and limits.

## VBA text I/O correction — 2026-12-05

V44 makes Open failure atomic, adds cooperative cross-process sharing leases, preserves CR/LF during Width wrapping and rejects incomplete Input fields at EOF. Runtime stays 21. Next work focuses on VBA language (Lock/Unlock, NLS/BSTR, dynamic invocation and host events). See GridCraft-VBA-v44.md and VALIDATION-v44.md in the source bundle. Excel/native Windows acceptance remains a separate gate.

## Contribution #2739 — scoped notes

> **Last updated:** 2026-11-15 · These notes describe this contribution. The mainline assessment and progress tables above are retained verbatim from `1d0b311b4a94`. The contribution does not revise the mainline readiness estimates.

The behavior described in these scoped notes applies to this branch and supersedes corresponding older baseline statements above. Dated rows below record the contribution history, rather than adding a new claim of general parity.

Topic change: MCP file confinement retained with upstream Arabic PDF progress.

> **Automation confinement update:** 2026-10-30 · Headless MCP accepts operator-selected read/write roots, applied before `--in` and at file I/O. Native reads and atomic saves bind their operations to open authorized directory handles; exclusive random temporary names prevent stale `.sctmp` files from blocking saves. Desktop `--connect` confinement and process-wide OS sandboxing remain outside this change. Readiness estimates unchanged. See [MCP file access](mcp.md#restrict-file-access-to-a-folder).

### Contribution revision history

| Date | Change | Summary |
|---|---|---|
| 2026-10-29 | minor | Align root flags with DeckCraft, cover nested write roots and macOS case aliases; desktop scope and readiness estimates unchanged |
| 2026-10-27 | minor | Headless MCP filesystem roots, initial `--in` confinement and regression tests; desktop control scope and readiness estimates unchanged |
