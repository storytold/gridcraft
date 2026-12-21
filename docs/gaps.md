# Gaps

> **Last reviewed:** 2026-10-11 · **Last updated:** 2026-11-13 · **Change:** minor (§14: page breaks in Normal view; earlier: `cargo xtask bench`: measured recalc baselines; earlier: File › Print › Settings: Print Selection; earlier: §5: Arabic PDF output preserves cell direction, joined glyphs and RTL sheet geometry; earlier: §17: equations; earlier: §13: Solver Sensitivity report; earlier: §4: chart resizing is no longer a gap; earlier: §13: Analysis ToolPak has all 19 tools; earlier: §4: chart data tables implemented with XLSX round-trip and print/PDF; earlier: §13: Solver Options; earlier: §13: Solver Load/Save Model and Reset All) · **Target:** Microsoft Excel (Microsoft 365)


Every known shortfall against Excel, one entry each, ranked by user impact (what blocks someone
using GridCraft for real work first). This is the work list: pick from the top, check the open
PRs first (50 open on 2026-10-10; several already address entries here), and update the entry
when you land work. Estimates are Opus 5.5 agent-hours. Area detail lives in the linked parity
docs; the summary is in [target-app-parity.md](target-app-parity.md).

Kinds: **F** feature · **U** UI/UX · **FF** file format · **H** hardware · **L** localization ·
**P** performance · **S** stability.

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
  out of memory), PR #151 (current region past 10,000 rows).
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
- **Missing:** cross-platform script coverage, Devanagari/Thai shaping verification, non-Latin PDF outside Arabic and Arabic UI layout.
- **Evidence:** system-font fallback for CJK, Thai and Hebrew landed in #38 (closed #32); #142
  (Chinese text) awaits confirmation; #54 (symbols as boxes on Fedora). Arabic shared shaping/bidi,
  editing and cell Context/LTR/RTL now have focused regressions and full gates. Arabic font
  delivery and PDF output are separate PRs; other script shaping still needs verification.
- **Missing:** CJK font fallback, complex shaping (Arabic, Devanagari, Thai), bidi, non-Latin PDF outside Arabic.
- **Evidence:** system-font fallback for CJK, Thai and Hebrew landed in #38 (closed #32), and for
  Arabic (system, fontconfig and craft-fonts faces); a UI font with Arabic of its own (DejaVu Sans
  in the Flatpak) still draws interface Arabic ahead of fontconfig's choice (#229); #142
  (Chinese text) awaits confirmation; #54 (symbols as boxes on Fedora); no shaping for Arabic or
  Devanagari in the UI. PDF now shapes Arabic with licensed glyph outlines, preserves cell reading direction, and mirrors RTL sheets.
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
  Margins are dragged on the rulers (#792). Normal view shows dashed page breaks after Page Break Preview or with File › Options › Show page breaks (#2474). Remaining: pictures in headers/footers, Different First Page / Odd & Even pages. Desktop now submits directly through craft-print with printer choice, copies, duplex and grayscale; browser printing stays available. Print Selection landed (File › Print › Settings); Set Print Area is in Page Layout. Driver tray/options UI remains. **Estimate:** 5–10 h.

### 15. Remaining functions and an oracle suite (F)
- 9 missing, 9 stubs; no Excel-computed oracle corpus; #137, #138. **Estimate:** 15–25 h.
  [function-parity.md](function-parity.md)

### 16. Collaboration and review (F)
- Co-authoring landed: live sessions through transport plugins on the desktop, and in the
  browser inside Nextcloud Office through craft-live ([collab.md](collab.md#in-nextcloud-craft-live));
  not yet checked in a real browser against a real Nextcloud. Missing: Show Changes, comment
  navigation, notes ↔ comments conversion; cloud storage beyond Nextcloud (#86).
  **Estimate:** 25–40 h.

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
- VBA is out of scope (#6); valid VBA projects are retained on open and written back to `.xlsm`/`.xltm`, but not executed. No Office Scripts compatibility. Plugin host landed
  (out-of-process plugins over JSON-RPC: custom functions, commands, ribbon groups and tabs,
  right-click menu items, Automate › Add-ins, turning plugins off and on in File › Options,
  installing from a GitHub repository;
  [plugins.md](plugins.md)). Office add-ins (Office.js) run on top: manifests as plugins, task panes
  in the system web view on macOS and Windows, GridCraft's own Office.js (a subset of ExcelApi
  1.1–1.4, AddinCommands 1.1 with function commands, DocumentEvents 1.1; Microsoft's own
  `office.js` never runs in the pane; colour names; [officejs.md](officejs.md)). Missing for
  Microsoft's samples: Excel table creation/deletion (existing tables can be read, renamed and
  their ranges accessed), the dialog API, the shared runtime and `Office.addin`,
  keyboard shortcuts, custom functions, the unified JSON manifest. VBA runs through a macro add-in (craft-vba, out of process) and
  the Developer tab: Visual Basic editor, Macros, Record Macro, Macro Security, ribbon buttons that
  run macros (saved as `customUI14.xml`, shown by Excel too) (protocol 1.1,
  [plugins.md](plugins.md#protocol-11-asking-the-host-and-macros)). Missing: live data sources and streams (`STREAM()`, `RTD`, protocol 2),
  asynchronous functions. Plugin functions are suggested while typing and listed in Insert Function
  (category Add-ins). Protocol 1.2 (shared with WordCraft and DeckCraft): host-drawn plugin dialogs
  (lists, forms, messages, chained), opening a file from a command, document events (opened, saved,
  closed), `context.document` ([plugins.md](plugins.md#protocol-12-dialogs-opening-files-document-events)).
  Protocol 2: the push channel and native co-editing (live sessions through transport plugins,
  Yjs schema 1, end-to-end encryption, per-user undo, others' selections, Share and the people in the title bar;
  [collab.md](collab.md)); document chat (protocol 2.1: a Chat pane and a title-bar button with
  the unread count, saved in the file as `/craft/chat.json`, never undone;
  [collab.md](collab.md#document-chat)); the web build edits live inside Nextcloud Office through
  craft-live (its embed contract: y-websocket over the browser's WebSocket, seeding from and
  saving to the Nextcloud file in its own format; [collab.md](collab.md#in-nextcloud-craft-live));
  co-editing still lacks shared cell text (last writer wins per cell) and
  per-element merging of tables, charts and other features. Manifest 1.3 (shared): add-ins require
  other add-ins with Cargo-style version ranges, app versions, protocol and features; unmet ones
  are blocked with the reason, installing the missing ones from their newest GitHub release in
  range (Install Missing); Office add-ins' requirement sets are checked
  ([plugins.md](plugins.md#requirements-manifest-13)). Protocol 2.2 (gaps found by the R add-in,
  gridcraft-r): plugin functions are told the calling workbook (`document {path, name, id}`, results
  kept per workbook), `documentOpened` arrives before an opened workbook's first calculation,
  multi-line and code form fields, `{"empty": true}` blank results, `range.setValues {literal}`,
  and `host/functions/invalidate` ([plugins.md](plugins.md#protocol-22-functions-that-know-their-workbook)).
  Missing: updating installed add-ins (no
  update check), more than one page (100) of a repository's releases.
  **Estimate:** 15–25 h.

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
| 2026-11-03 | minor | §9: key-tip sequences cover permanent ribbon tabs; Table Design, Chart Design and Header & Footer remain unbound |
| 2026-11-02 | minor | §17: equations (Insert › Equation, LaTeX source, gallery, editor) |
| 2026-11-02 | minor | §13: Solver Sensitivity report: shadow prices, reduced costs and allowable ranges for Simplex LP; Lagrange multipliers and reduced gradients for GRG Nonlinear |
| 2026-11-02 | minor | §4: charts, like every floating object, move and resize from eight handles (#190), so resizing is no longer listed as missing; the evidence is one paragraph again, without the stale "PRs #158, #161 open" |
| 2026-11-01 | minor | §13: the Analysis ToolPak has all 19 of Excel's tools (two-factor Anova with and without replication, z-Test, Fourier Analysis, Random Number Generation, Sampling); its chart output remains. The stale "`data.solver`, `data.analysisToolPak` missing" and "no Forecast Start" sentences removed |
| 2026-11-01 | minor | §4: chart data tables implemented for column, bar, line, area and compatible combo charts, with legend keys and border settings, live source values, XLSX round-trip and print/PDF; other chart gaps remain. |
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
| 2026-10-16 | minor | §21: plugin protocol 2.2: `functions/call` carries the calling workbook, `documentOpened` before the opening calculation, multi-line form fields, blank results, literal text in `range.setValues`, `host/functions/invalidate` |
| 2026-10-16 | minor | §16, §21: the web build edits live in Nextcloud Office through craft-live (embed contract, seeding, saving in the file's format, Close); §16 no longer says there's no co-authoring |
| 2026-10-16 | minor | §21: document chat (protocol 2.1): `chat.*` commands, the Chat pane and title-bar button, the XLSX part `/craft/chat.json`, shared in live sessions ([collab.md](collab.md#document-chat)) |
| 2026-10-15 | minor | §21: Office.js compatibility with Microsoft's add-in samples: their `office.js` gets an empty script, colour names, function commands (ExecuteFunction), common-API enums and harmless unsupported calls |
| 2026-10-15 | minor | §21: manifest 1.3: add-ins require other add-ins (version ranges, blocked add-ins with reasons, start order, Install Missing from the newest release in range); Office add-ins' requirement sets checked |
| 2026-10-15 | minor | §21: Share and the live session's people in the title bar (Review › Share group removed) |
| 2026-10-15 | minor | §21: co-editing (plugin protocol 2): the push channel, live sessions through transport plugins, schema 1, encryption, per-user undo, Review › Share ([collab.md](collab.md)) |
| 2026-10-15 | minor | §21: plugin protocol 1.2: host-drawn dialogs, opening files from a command, document events, `context.document` |
| 2026-10-14 | minor | §21: plugin functions are suggested while typing a formula (with their signature hint and description) and listed in Insert Function under Add-ins |
| 2026-10-14 | minor | §21: ribbon buttons that run the workbook's macros (Excel's `customUI14.xml`); macros save as `.xlsm` |
| 2026-10-14 | minor | §21: VBA macros through an external add-in (protocol 1.1 host requests, the Developer tab, Macro Security) |
| 2026-10-14 | minor | §21: Office add-ins (Office.js) on top of the plugins: manifests, task panes, the `office.sync` bridge |
| 2026-10-13 | minor | §21: plugins install from a GitHub repository |
| 2026-10-13 | minor | §21: Options › Add-ins turns plugins off and on |
| 2026-10-13 | minor | §21: plugins add ribbon groups, tabs and menu items |
| 2026-10-13 | minor | §21: plugin host landed (custom functions, commands); live data and streams remain |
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
