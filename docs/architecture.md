# Architecture

> **Last reviewed:** 2026-10-10 · **Last updated:** 2026-11-13 · **Change:** minor (paper names and sizes in one table, `model::paper`; earlier: one workbook-wide reference rewrite; formula printer dialects and parsing from tokens; earlier: `numfmt` follows a region; earlier: shared CJK fallback baselines; earlier: Python mode in the formula bar; earlier: Python cells as data; earlier: equations: the `math` crate and the layout cache; earlier: recently used functions kept in the preferences; Function Library module; accent icons; earlier: the hidden names that hold macros) · **Target:** Microsoft Excel (Microsoft 365)

How GridCraft is built today. Rules for contributors are in [`AGENTS.md`](../AGENTS.md).

## Workspace and layering

An engine-first Cargo workspace. Layering is enforced by `cargo xtask layers`; nothing below L6
depends on egui, eframe, winit or rfd, so the UI crate is swappable. Line counts are Rust lines
including tests, 2026-10-10.

| Layer | Crate | Lines | Job |
|---|---|---|---|
| L0 | `core` | ~1.3k | Cell and range addresses (A1, R1C1, sheet-qualified; 1,048,576 × 16,384), `Value`, `CellError`, Excel coercion, 1900/1904 date serials, typed-input parsing |
| L0 | `numfmt` | ~2.1k | Excel number-format codes (sections, conditions, colours, dates, elapsed time, fractions, scientific, fill), General, `TEXT()`; separators, month and day names, AM/PM and the system date and time formats follow a `core::Region` |
| L1 | `formula` | ~1.7k | Tokenizer, parser (also from another syntax's tokens: `parse_tokens`), AST, printer (A1 and R1C1, or any syntax through a `Dialect` and `print_with`), reference adjustment for copy, fill and structural edits |
| L1 | `functions` | ~13.4k | The function library: `FnSpec` registry (name, arity, category, scalar args, signature, description) and pure implementations; automatic array lifting |
| L1 | `math` | ~1.1k | Equations: LaTeX laid out by RaTeX (MIT, pinned) into plain glyph, rule and path data, and LaTeX to Office Math; every entry point capped and panic-guarded |
| L2 | `model` | ~2.2k | Workbook, sheets, copy-on-write cell store (64-row bands behind `Arc`), interned styles, names, tables, CF, validation, comments, charts, shapes, images, sparklines, print settings (paper names and sizes in `paper`, the one table file formats and print layout read), protection |
| L2 | `calc` | ~2.9k | Evaluator (references, names, tables, LET/LAMBDA, special forms like OFFSET/INDIRECT/SUBTOTAL) and dependency-graph recalculation with dynamic arrays, spills and cycle detection; single-threaded |
| L2 | `xlsx` | ~10.7k | XLSX read/write (transitional and strict read), CSV/TSV, XLSB and ODS data import, PivotTable caches, DrawingML charts and drawings; byte slices only (WASM-safe); lenient reader that reports warnings |
| L2 | `pdf` | ~1k | Small PDF 1.7 writer (14 standard fonts, vectors, images) for print and export |
| L3 | `chart` | ~2.9k | Toolkit-free chart layout to drawing primitives, a rasterizer, sparklines |
| L5 | `engine` | ~17.7k | `Session`: open workbooks, selection, history (COW snapshots), clipboard, fill, sort, filter, PivotTables, what-if, print, file I/O (`io.rs`), and the command registry (`cmd/*`, 313 commands) with the Excel ribbon catalog (`catalog.rs`) |
| L6 | `ui-egui` | ~11.6k | Excel-style UI (title bar, QAT, ribbon, formula bar, virtualised grid, editor, tabs, status bar, dialogs, task panes, chart view) and the control channel |
| L6 | `mcp` | ~1.4k | MCP server over stdio (hand-written JSON-RPC), headless or bridged to a running app |
| L7 | `apps/gridcraft`, `apps/gridcraft-cli`, `apps/gridcraft-web` | ~2.2k | Desktop (eframe/wgpu), CLI (`info`, `convert`, `eval`, `cat`, `run`, `commands`, `functions`, `mcp`, `send`), web (WASM via trunk) |
| — | `xtask` | — | `ci`, `parity`, `assets`, `layers`, `wasm`, `version`, `stats` |

## Data flow

1. **Every action is a command.** The UI, CLI, control channel and MCP call
   `Session::execute(id, params)`. Commands are `CommandSpec { id, label, menu, shortcut, params,
   enabled, run, journal, undoable }`; ids follow Excel's ribbon (`home.bold`, `insert.chart`,
   `data.sortAscending`) plus primitives (`cell.set`, `selection.set`, `range.setValues`).
   `Session::execute` catches escaped panics and restores the workbook, its selection and its
   undo and redo history as they were before the command (never-crash guard); a group that was
   open before the command and that the command ended or rolled back stays ended and keeps a
   step from its start to the restored workbook, so Undo still returns to the state before it.
   Only the outermost command is journaled: a command that runs other commands (Subtotal, From
   Text/CSV, Remove Duplicates) is one journal entry, so a recorded script or a replayed journal
   doesn't run its inner steps and then the command again. Run Script is journaled as one
   `automate.runScript` entry that carries the steps it ran (`commands`), so replay keeps its single undo
   step even if the saved script is later deleted. The entry holds no trust: replaying it in a workbook
   whose scripts are untrusted is refused. A script that fails part way is rolled back and not journaled.
2. **Edits** change the model through copy-on-write bands; undo keeps the previous snapshot.
   Undo retains at most 100 steps and trims older steps when its estimated retained cell storage
   exceeds 128 MiB. The newest step remains undoable even if that step alone exceeds the budget.
   The estimate is a history policy, not a measure or hard cap of process memory.
3. **Recalc** marks dependents of changed cells dirty through the dependency graph (with range
   nodes for range dependents), evaluates in topological order, spills dynamic arrays and reports
   `#SPILL!`/cycles. Volatile functions are always dirty.
   Read-only consumers can explicitly call `Calc::recalc_missing`: only formula cells with
   `Value::Empty` results are calculated, with nonempty cached results (including errors, empty
   strings, volatile functions and unknown UDFs) treated as fixed inputs. Formula metadata and
   cached anchors' existing spill values/ranges are retained. Missing formulas use the existing
   evaluator, including its function support and bounded spill/dynamic follow-up rounds;
   unparseable missing formulas return `#NAME?`. This neither validates saved results nor
   reconstructs missing spill data for cached anchors. The full dependency graph is restored
   before return, so later edits recalculate normally rather than continuing to trust caches.
   Cycles detected while evaluating missing formulas remain reported even when dynamic references
   make them invisible to the restored static graph.
4. **Rendering**: the egui grid reads display values (number formats applied in `engine/display.rs`)
   for the visible window only; charts render through `crates/chart` primitives.
5. **Files**: `engine/io.rs` sniffs content (XLSX, XLSB, ODS) before trusting the extension and
   dispatches to `crates/xlsx`; imports that lose data return warnings shown to the user.

### Imported formula results

Default file open refreshes DATEVALUE and TIMEVALUE formulas and their static dependents
under the session region. Other saved results are kept. Explicit cache-only opening keeps
regional results too. Both paths calculate missing values with Calc::recalc_missing and
retain the dependency graph for edits. The source workbook's
`calcPr fullCalcOnLoad` flag requests a full recalculation by default. An explicit
`recalculate: true` or `recalculate: false` always overrides that flag. The open response
and info bar report whether saved results were kept or recalculated; neither notice opens
a modal message box. Calculate Now also performs a full recalculation. Neither policy
makes unsupported functions calculable. The writer still sets `fullCalcOnLoad` when a
formula has no saved result; cache-preserving test fixtures explicitly remove that flag.
Unresolved function calls retain their explicit argument dependencies but are not made
volatile merely because the function is absent. Workbook-defined calls and supported
dynamic references still recalculate normally. Structural edits still use a full recalc.
XLSX import now retains the file's stored legacy/dynamic array follower values in
`Sheet::spill`, with bounded declared ranges in `spill_ranges`. They remain separate from
ordinary cells, so a later full recalculation can spill without colliding with imported caches.
Export walks stored spill rows and matching cached entries rather than expanding the
declared area, so sparse results beyond a million positions survive. Legacy-array edit
protection checks declared ranges even when a follower has no cached value. Formatting
and replacement of the entire array remain allowed. Clear Contents and Clear All validate
the selected footprint before editing, even when the cache has no ordinary follower cells.
A union of selected areas may cover the whole array; filtered-out rows are not cleared and
therefore cannot contribute to full coverage. Only stored values are retained;
absent values are not invented or reconstructed. Missing anchors with explicit legacy/dynamic
array metadata keep their saved followers when evaluation fails, yields no array or a new
array is blocked. A successful replacement array still removes obsolete followers; normal
full/incremental calculation retains its existing cleanup policy. The same retained range is
available to missing dependents during the calculation pass. A follower-only cache also
triggers the generic freshness notice. Accepted multi-cell ranges use their existing scan
count/area/work budgets independently of single-cell metadata saturation; the metadata map
can therefore contain at most twice the 65,536-range cap, with at most 65,536 multi-cell
ranges participating in follower membership checks.
This does not establish cache freshness or reconstruct absent cached spill data. Saved filename-dependent results, including `CELL("filename")`, can also retain a previous file name or an earlier cached error until explicit recalculation.

## UI building blocks

The panels in `crates/ui-egui` share a few pieces, so a new feature reuses them instead of
drawing its own:

- **Colours**: `theme::Tokens`, each with a light and a dark value. The sheet stays white in both
  themes, so colours drawn on it (`sheet_ref_colors`, `sheet_control_*`, icons through
  `icons::paint_on_sheet`) keep their light values. `theme::contrast_tests` holds every
  foreground/background pair to WCAG 2 (4.5:1 for text, 3:1 for glyphs) in both themes; a new
  token pair is added there. Icons (`icons.rs`, drawn in code) take their paper and category
  colours (`theme::Cat`) from the tokens; `icons::paint_accent` gives an icon an accent colour,
  drawn on its coloured part when it has one (the spine and glyph of `Icon::FnBook`).
- **Ribbon widgets**: `widgets.rs` has the buttons every tab is built from (`big_button`,
  `small_button`, `small_button_accent`, `split_button`, `big_split_button`, `toggle_button`),
  translated through `i18n` in one place. Split buttons return the main and arrow responses
  separately, with accessible names (`AutoSum`, `AutoSum options`); big and small buttons
  report their label (an icon-only one its tooltip) as their accessible name. The ribbon card
  scrolls a tab wider than the window, with arrows at its edges; `ribbon::RibbonOverflow` records the groups' size each frame,
  and a test keeps every tab within the card's three rows.
- **Function Library**: `function_library.rs` holds the function categories (engine id and
  label, in the Insert Function dialog's order), the function list built once from
  `cmd::formulas::function_list`, and the menus of Formulas › Function Library, including the
  AutoSum menu that Home › Editing shares. Recently Used and the Insert Function dialog's Most
  Recently Used category list what `formulas.recentlyUsed` returns.
- **Code editor**: `widgets::code_editor(ui, id, &mut text, Lang, max_lines)` (`code_editor.rs`)
  edits code in the monospace font with `Tokens::syntax` colours: Python (keywords, strings
  including triple-quoted ones, numbers, comments, builtins) and LaTeX (commands, scripts,
  comments). Tab indents (every selected line, Shift+Tab dedents), Enter keeps the line's
  indentation (one level more after a Python colon), both applied in input order with the typing
  around them: a pass can carry several events, and the editor's keys that follow an event the
  text field acts on (select all, an arrow) wait for the editor's next pass, which puts them
  ahead of its input, so the field never gets a Tab or an Enter of a focused editor; and it
  scrolls past `max_lines` with the caret in view. The tokenizer and the key edits are pure functions with tests, including
  hostile input.
- **CJK text baselines**: system CJK fallback faces and permitted embedded faces tagged with
  CJK scripts use epaint's baseline fallback alignment in cells, editors and window titles.
  Other scripts, symbols and emoji keep their existing alignment. Baseline alignment can
  increase line height; manual row heights and clipping remain unchanged. Reports:
  [#1265](https://github.com/storytold/gridcraft/issues/1265) and
  [#2621](https://github.com/storytold/gridcraft/issues/2621).
- **Code editor marks**: `code_editor_marked` underlines a byte range in the error colour (the
  equation editor marks the position of a LaTeX error with it).
- **Formula bar**: grows with its content from one line to `formula_bar::MAX_LINES` (five), then
  scrolls; one line is Excel's 30 px unless the font's rows need more (`formula_bar::one_line`;
  the Windows UI font's row is 17.28 px), so every counted line fits whatever the font;
  `formula_bar::BarLayout` records where its parts went each frame, for tests.


## Engine building blocks for multi-command actions

Actions made of many commands (macros, a debugger that runs one step per call) use these parts of
`Session` and the engine:

- **Undo groups.** `Session::grouped(label, f)` runs `f` as one undo step and rolls every change
  back if `f` fails; `group_begin`, `group_end` and `group_rollback` do the same across calls.
  While a group is open on a document, its commands add no undo steps of their own and Undo and
  Redo are disabled there. Groups nest; the outermost one makes the step. A command that opens and
  closes its own groups still makes one undo step for itself, covering its edits inside and outside
  the groups. A command that ends a group open before it leaves the group its step and makes one
  of its own for what it changes after the end; a group a command opens and leaves open starts
  where the command did, but only when the command succeeds: a command that fails rolls back
  every group it opened, as `group_rollback` does. `Session::abort_groups(doc)`, and the command
  `automate.stopAction` on the active workbook, roll back the groups left open on a document (a
  debugger the person abandons, a caller that dropped its token), so Undo works there again. The
  command runs on its own: a step of a script or macro may not stop the action it is part of, and
  a recording leaves it out, so playing the recording back never stops the run. The
  history limit is applied when the outermost command finishes; until then the steps made inside
  it are bounded on their own.
- **Recently used functions** (`recent.rs`). `Prefs::recent_functions` holds the ten functions
  most recently entered in a formula, newest first. `Session::execute` updates it for every
  `cell.*` and `range.*` command it journals, from any source (interface, control channel, MCP,
  script). It reads at most 2,000 of the formulas a command enters, starting from the last one
  (the most recent), so a large paste costs no more than that; `formulas.recentlyUsed` returns
  it. It is kept with the other preferences (`prefs.json`, the browser's storage on the
  web) and read leniently, so a malformed value loses only this list. It does not read the
  journal back, so the journal's trimming does not affect it.
- **Recording buffer** (`record.rs`). `Session::start_recording` collects each successful
  top-level command with the document, sheet and selection it ran in, without secret parameters.
  Commands run by other commands are not recorded, nor is a menu-style call that only opened a
  dialog (the dialog's confirming call is the step; a run that changed the workbook before a step
  of it opened a dialog is recorded), and the buffer is independent of the journal
  (Automate › Record Actions still records through the journal).
- **Document trust.** `DocState::trust` is `Local` for workbooks made in the session and
  `FromFile` for workbooks opened from a file. `Trust` has no default: `DocState::new` takes it,
  so every way of making a document says where its content came from. It is also `FromFile` for
  workbooks that received a paste from one that writes formulas or validation: Paste, Paste
  Special › All, All Except Borders, Formulas, Formulas and Number Formats or Validation, and any
  linked paste other than column widths or notes. Values, formats, column widths and notes carry
  nothing active. Active content in a `FromFile` workbook asks before it runs. This is provenance,
  which no decision changes; `DocState::scripts_trusted` is the separate per-session consent for
  stored `automate.*` scripts (`automate.trustScripts`).
- **Workbook data in hidden names** (`cmd/stash.rs`). An item is split over hidden
  workbook-scope names `_gc_<key>_0`, `_gc_<key>_1`, … of string literals within Excel's 255- and
  8,192-character limits, so it survives an xlsx round trip. Characters XML can't carry (controls
  other than tab, line feed and carriage return, U+FFFE, U+FFFF) are stored as the noncharacter
  U+FDD0 and four hex digits, as is U+FDD0 itself, and read back as they were. `stash::items`
  and `stash::keys` list the items under a key prefix in one pass over the names, at most
  10,000 of them (`stash::MAX_ITEMS`) with a count of the rest, so a caller can say what it did
  not list. The older single-name `_sc_<key>` items are read as well.
  `formulas.defineName` and `formulas.deleteName` refuse a name the workbook holds such an item
  under (a hidden workbook-scope name of either shape; a visible one is the person's own), and
  `formulas.createFromSelection` skips such labels, unless `force: true` is passed.

The macro engine (`engine/src/macros/`, commands in `cmd/macros.rs`, described in
[`macros.md`](macros.md)) is built on these: a run is an undo group, the recorder reads the
recording buffer, the policy asks before a macro in a `FromFile` workbook runs, and xlsx keeps
macros as chunked hidden names (`_gc_macro_<n>_<k>`: macro `n`, chunk `k`).

## Python cells

A Python cell is a `Cell` whose `py` holds a `model::PyCode`: the code, the return type (an Excel
value or a Python object, the `0` or `1` of Excel's `PY(code, return_type)`), the last result and a
stale flag. Its `value` is the cached result, so formulas, display and saving read it like any
other cell. `model::python` has the text forms: `PY("…"&"…",n)` with literals of at most 255
characters (the function's syntax, which some files hold), the `_xlfn._xlws.` prefix, the
8,192-character limit measured on that formula (`PyCode::fits`), and the `xl("…")` literals in
code, which structural edits rewrite like formula references.

Only those edits rewrite them: inserting or deleting cells, rows and columns, a cut and paste, and
renaming or deleting a sheet. An edit that would make a cell's code longer than the limit (a
longer sheet name, `Z1` becoming `AA1`, a cut to another sheet that qualifies the references) is
refused and changes nothing, since code over the limit would be dropped to its value on the next
open. Copying, filling and sorting carry the code unchanged, so an `xl()`
reference acts as an absolute reference. A sort that moves a Python cell to another row leaves its
code reading the cells it named before (a formula moved by the same sort has its relative references
shifted), and references to the sorted cells from other cells, formulas and Python code alike, keep
naming the same positions.

Calc treats a Python cell as a graph node that reads nothing: a pass takes its kept result instead
of evaluating it, so an array result spills, is blocked and unblocked, and reaches its dependents
through the same code as a formula's. The xlsx reader and writer map Python cells to and from
`_xlfn._xlws.PY(index,n)` formulas with cached values and the workbook's Python part, which holds
the code (`xlsx::python_part`, [MS-XLSX] 2.3.10); `io::adopt_python` and `io::enforce_python_limits`
bound what a file can make the app hold (result size, spill ranges, total rebuilt cells, code
size). This build runs no Python: `python.set` stores code, and new or changed code shows
`#BLOCKED!`.

In ui-egui, Python mode is a state of the shared cell editor (`EditState::python`) that edits in
the formula bar only, through `code_editor::code_field`: the code editor's in-order key handling
(`apply_in_order_until`) with stop keys for commit, cancel and leaving the mode. A locked cell on
a protected sheet is refused before a draft exists. Committing a Python edit
(`commit_python_edit`) runs no command when the code is unchanged (no undo step), and none when
sheet protection locked the cell while the draft was open (the draft is dropped with the warning).
With all code deleted it runs `cell.set` with empty input on a Python cell, which clears it, and
nothing on any other cell. Any other commit runs `python.set`; when that refuses, the message
shows and the edit stays open. Drafts, Python or not, follow their sheet by its runtime identity
(`Sheet::uid`, `model::SheetUid`, found again by `EditState::sheet_in`), so a sheet inserted,
deleted or moved while one is open never takes it. After every command the open draft is pointed
at its sheet again, so it is drawn, pointed from and committed there, and its point-mode anchor
(held by sheet index) is let go when the sheet order changed. A draft is dropped then, with a
message, when its sheet is gone, or when it holds Python code (in Python mode, or begun on a Python
cell) that sheet protection now hides, as the Python editor window closes then.

## Reference rewriting

`Workbook::rewrite_references` is the one walker over the places a workbook holds a reference:
cell formulas (keeping their legacy-array range and spill kind), defined names, conditional
formats, data validation, chart series and source blocks, sparklines, PivotTable sources and form
controls' linked cells. It hands the rewrite a `RefHost` (the holding sheet or a name's scope, and
the sheet name unqualified references are on). A formula whose tree the rewrite leaves alone keeps
its stored text. Not visited: table calculated-column and totals formulas, a PivotChart's link to its PivotTable (a sheet rename moves it itself) and a slicer's table. The engine's
reference-moving edits go through it: renaming and deleting
sheets, renaming defined names and tables, inserting and deleting rows, columns and cells, and
cut-and-paste (`engine::cmd::edit::rewrite_all_formulas`, plus Python `xl()` literals); a legacy
array's own range is moved by the caller. Internal hyperlinks keep the place they name as typed,
as Excel's do. A sheet nothing changes on stays shared with undo snapshots.

Conditional-format and validation formulas are written for the top-left cell of all the rule's
ranges. When an edit moves that cell (cuts a range short, or removes the range holding it), the
rule's top-left-relative formulas (`CfRule::relative_formulas_mut`, `Validation::formulas_mut`)
are first re-hosted at the cell that takes its place (`rehost_rule`, given the ranges as they were
before the edit), then moved once by the walker, so deleting a rule's first row leaves its formulas reading
the same cells. A range moved whole or left in place keeps its formulas, and colour-scale, data-bar
and icon-set thresholds are read as written. A rule keeps one formula for all its cells, so when an
edit shifts some of a rule's cells and not others (lines inserted or deleted inside its range, Move
Columns across it), a relative reference read at cells on the far side of the shift lands where the
top-left cell's reference puts it, not on the data that cell read before; rules whose cells read
themselves, and absolute references, are unaffected. A cut, and Move Columns, take the rules on their
cells with them (`move_cut_rules`, on the engine's `Rule` trait, `remove_rule_cells` and
`moved_rule_parts`), so their ranges and formulas move together, once; a cut to another sheet qualifies their references with the source sheet. A cut is
pasted as it is: Paste Special refuses to transpose it, tile it over a larger selection or skip its
blanks, as Excel offers none of those for a cut.

## Equations

An equation is a shape (`ShapeKind::Equation`) whose `text` is its LaTeX source; it selects,
opens and deletes as its own object kind (`ObjKind::Equation`). `gridcraft-math` is the only
code that calls the layout engine (RaTeX), and only through `layout`, `check` and `to_omml`,
which cap the source (4 KB, nesting 32) and run under `catch_unwind`. The result is cached on
the shape (`Shape::math`, never saved); `Workbook::refresh_equations` rebuilds stale layouts when
a document is created and on every commit, so painting only reads the cache and nothing in a
paint path can reach the layout engine. One call lays out at most 128 KB of source
(`MAX_EQUATION_LAYOUT_BYTES`); equations past it keep an error and show their source until edited,
so a file with thousands of equations opens in bounded time. The equation editor's preview and the gallery are the
only other callers, through the same guarded entry points. The gate that admitted RaTeX is
recorded in [`decisions.md`](decisions.md) and re-run by `crates/math/tests/gate.rs`.

## Agent control

- Desktop control channel: `gridcraft --control 7979`, JSON lines on localhost
  (`engine.execute`, `ui.screenshot`, pointer and keyboard input…), see
  [`control-protocol.md`](control-protocol.md).
- MCP: `gridcraft-cli mcp`, headless or `--connect` to a running app, see [`mcp.md`](mcp.md).
- CLI: [`cli.md`](cli.md).

## Platforms and builds

macOS universal, Windows x64/x86/arm64, Linux x86_64/aarch64/riscv64 (AppImage, Flatpak, deb,
rpm, tarball), FreeBSD, and web (WASM; WebGPU or WebGL2). Release workflows in
`.github/workflows/release.yml`; see [`releasing.md`](releasing.md).

## Known architectural gaps

- No threading in calc (see [hardware-parity.md](hardware-parity.md)).
- No string catalog or text shaping (see [localization-parity.md](localization-parity.md)).
- XLSX reader builds the whole workbook in memory; no streaming (#175).
- Unmodelled XLSX parts are not carried through a save.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-11-10 | minor | `numfmt` follows a `core::Region` (no longer en-US only) |
| 2026-11-13 | minor | Paper sizes: `model::paper` (`canonical`, `size_pt`, `for_size`) replaces the engine's `known_paper` and the XLSX alias list; an empty `PrintSettings::paper` means no paper is stated (no reader sets it yet); `for_size` picks the nearest paper; Statement, Envelope #10 and Envelope DL are accepted by Page Setup and Size |
| 2026-11-13 | minor | Reference rewriting: `Workbook::rewrite_references` as the one walker for every reference-moving edit; rule formulas re-hosted by how their ranges moved and moved with a cut |
| 2026-11-13 | minor | Formula printer dialects: a `Dialect` trait states how another syntax spells references, names, functions, booleans, separators and operators, and `print_with` prints through it (`print`/`print_r1c1` are the A1 and R1C1 dialects, output unchanged); `parse_tokens` builds an `Expr` from another tokenizer's tokens, with `Tok::Ref` for a reference it has already read (every accepted tree prints as text that parses back to it: refused off the grid, for a negative or non-finite number, a sheet name empty or holding `:`, a word or function name the A1 tokenizer would not read as one, a word before `(`, a trim operator, tokens after `Eof`, or any other tree whose printed text reads back differently (numbers compared as printed); spaces only intersect between operands; text and nesting bounded as formula text is; `Tok` is `#[non_exhaustive]`) |
| 2026-11-10 | minor | Honour fullCalcOnLoad unless an explicit recalculation parameter overrides it; report the chosen policy in the info bar without a modal; keep the writer's missing-result flag and explicitly unflag cache-preserving fixtures. |
| 2026-11-02 | minor | Python mode in the formula bar: Python mode on the shared editor, `code_field` and its stop keys; drafts follow their sheet by `model::SheetUid` |
| 2026-11-02 | minor | Python cells as data: `model::PyCode`, the file forms, calc laying out kept results, the limits on open, and what copying, filling and sorting do to `xl()` references; edits that would push code past the limit are refused |
| 2026-11-01 | trivial | Equations: the layout cache answers for a source over the cap by its length alone, without hashing it |
| 2026-11-01 | minor | Equations: the `math` crate (L1), the layout cache and code editor marks |
| 2026-10-31 | minor | Recently used functions (`recent.rs`, `Prefs::recent_functions`) behind `formulas.recentlyUsed` |
| 2026-10-31 | minor | Function Library module (`function_library.rs`); accent icons (`icons::paint_accent`, `widgets::small_button_accent`) |
| 2026-10-31 | minor | System and embedded CJK fallback faces share the Latin baseline without changing other script, symbol or emoji alignment |
| 2026-10-30 | trivial | Imported formula results update: 2026-10-30 · Cache-preserving open, missing-result calculation and explicit recalculation build on #2308 by @mrzv. Saved results can be stale; structural edits still perform full recalculation. Readiness estimates unchanged. |
| 2026-10-30 | trivial | Clarify that XLSX fullCalcOnLoad does not override cached open; explicit recalculate: true is required for full recalculation on open. |
| 2026-10-30 | minor | Reject partial Clear Contents/Clear All selections inside legacy arrays using declared ranges, including missing cached followers; allow whole-array selection unions and respect filter-hidden rows. |
| 2026-10-30 | minor | Preserve XLSX legacy/dynamic array follower caches in spill storage and retain bounded ranges, so cached open and save/reopen do not lose stored array results; explicit full recalculation remains supported. |
| 2026-10-30 | minor | Keep stored array followers when a missing anchor cannot produce a replacement; retain accepted multi-cell range metadata after single-cell metadata saturation; include follower-only caches in the freshness notice. |
| 2026-10-30 | minor | Export sparse array caches by stored entries without the million-cell cutoff; protect missing legacy-array followers using declared ranges, including when no follower cache exists. |
| 2026-10-28 | minor | Cache-preserving imported formula open and explicit recalculation, building on #2308; synthetic lifecycle coverage, remaining structural-recalc limitation (#2770). |
| 2026-10-25 | trivial | The hidden names that hold macros are `_gc_macro_<n>_<k>` |
| 2026-10-25 | minor | Retain freshly detected dynamic cycles when cache-preserving calculation restores the full dependency graph |
| 2026-10-24 | minor | Macro engine on the building blocks (`macros/`, `cmd/macros.rs`) |
| 2026-10-24 | minor | Engine building blocks for multi-command actions: undo groups, recording buffer, document trust, chunked hidden-name storage |
| 2026-10-22 | minor | Add the opt-in `Calc::recalc_missing` API for cache-preserving read-only calculation; retain normal incremental editing afterward |
| 2026-10-15 | minor | Data flow: nested commands are one journal entry |
| 2026-10-14 | minor | Document Undo's retained-cell-storage budget and latest-step guarantee |
| 2026-10-10 | major | Created from the code on main: crates, layers, data flow, agent control, known gaps |
