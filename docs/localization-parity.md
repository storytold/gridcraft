# Localization parity

> **Last reviewed:** 2026-10-10 · **Last updated:** 2026-12-24 · **Change:** minor (ten Indian interface languages from craft-i18n; earlier: labels GridCraft's catalogs lack come from craft-i18n; Polish formula language; earlier: Paste Special's Add and Text to Columns' Comma get their own keys); previously minor (Ukrainian Chart is Діаграма); previously minor (Diagram and Decorative Text labels, Diagram distinct from Chart); previously minor (CJK fallback baseline alignment); previously minor (Arabic bidi display, editing and cell reading direction; missing translations are listed by `cargo xtask i18n-report` and never fail a check); previously minor (Arabic font fallback; missing translations are listed by `cargo xtask i18n-report` and never fail a check); previously minor (number formats honour the `B1`/`B2` calendar prefixes, checked against Excel; earlier: fill-handle and Home › Fill menu labels in every catalog); previously minor (RaTeX equation parser messages follow the interface language); previously minor (status bar statistics, resize tips, picture-in-cell text, sheet notes, Format Control title, equation errors, Goal Seek and macro toasts follow the interface language); previously minor (Arabic PDF export no longer fails when a character or the Arabic font is missing; Arabic PDF cells keep their reading direction and RTL pages mirror); previously minor (Brazilian Portuguese function help); previously minor (Ukrainian Chart is Діаграма); previously minor (Diagram and Decorative Text labels, Diagram distinct from Chart); previously minor (CJK fallback baseline alignment); previously minor (Arabic bidi display, editing and cell reading direction; missing translations are listed by `cargo xtask i18n-report` and never fail a check); previously minor (Arabic font fallback; missing translations are listed by `cargo xtask i18n-report` and never fail a check); previously minor (number formats honour the `B1`/`B2` calendar prefixes, checked against Excel; earlier: missing translations are listed by `cargo xtask i18n-report` and never fail a check; Arabic text sorts by its letters, not its vowel marks); previously minor (AutoFit estimates Arabic text width from measured glyph widths); previously minor (missing translations are listed by `cargo xtask i18n-report` and never fail a check; Arabic text sorts by its letters, not its vowel marks) · **Target:** Microsoft Excel (Microsoft 365), Excel for Mac 16.113.4

Per-language status against Excel, which ships its UI in dozens of languages (Windows language
packs cover 100+), with localized function names, argument separators, number and date formats,
right-to-left sheets and full complex-script support. Part of
[target-app-parity.md](target-app-parity.md). **Localization: ~10% ready, 100–165 h** (estimated).

Arabic PDF output uses harfrust shaping, Unicode bidi and licensed Noto Arabic glyph outlines with ToUnicode and logical ActualText. Cells, headers and chart labels support marks, digits, rotation and style. Bundled builds use the optional `CRAFT_FONTS_DIR` input; unbundled native builds look for Noto Sans Arabic. Characters the Arabic face lacks fall back to the standard and CID fonts, and without an Arabic face for the text's weight Arabic is set in the CID font, which has no Arabic glyphs, with a message. Cell Context/LTR/RTL direction is carried through measurement, wrapping and drawing. RTL sheet geometry mirrors while text stays readable. Latin-only RTL text uses bidi ordering without requiring an Arabic font.

Cell text now uses shared Unicode bidi layout while retaining logical source indexes for editing, copy and XLSX. Format Cells exposes Context, Left to right and Right to left reading direction, independent of sheet geometry. OOXML Context uses the first non-whitespace character. Optional direction preserves absent versus explicit Context in differential styles. The renderer is pinned to a reviewed egui 0.36.2 backport with real-font, editing, accessibility and WASM checks. Physical screen-reader behavior remains unverified.

## Where we are (measured from source on `main`, after the 2026-10-10 merges)

- **Current state (2026-11-08).** The counts, labels and per-language rows in this section and in
  the Languages table are a snapshot from the dates given there; every language since added a
  catalog of its own (`crates/ui-egui/src/i18n/<code>.rs`, 18 languages besides English), and
  `cargo xtask i18n-report` lists what each one still lacks. The status bar statistics, resize
  tips, sheet notes, Goal Seek and macro toasts and the equation editor's error messages, its own
  and those of the RaTeX equation parser, now follow the interface language (a parser message of
  a shape GridCraft does not know stays English).
  Where an older bullet below says status messages are English literals, this one supersedes it.
- **Shared translations (2026-12-24).** A build with `CRAFT_I18N_DIR=<absolute craft-i18n checkout>`
  embeds the GridCraft and shared catalogs of [craft-i18n](https://github.com/storytold/craft-i18n)
  for each locale that has a `gridcraft.tsv`. GridCraft's own catalogs answer first, craft-i18n fills
  the labels they lack, and the rest show in English. Without the variable the build has GridCraft's
  own catalogs only. CI and releases use the commit in `craft-i18n.rev` and set
  `CRAFT_I18N_REQUIRED=1`, which makes a missing checkout a build error. The ten Indian
  languages (Hindi, Bengali, Marathi, Telugu, Tamil, Gujarati, Kannada, Malayalam, Odia, Punjabi)
  are translated only there, so a build offers one only when it embeds its catalog. New
  translations go to craft-i18n; moving the existing catalogs there is separate work.
- **A first catalog exists, for the ribbon only.** `crates/ui-egui/src/i18n.rs` (merged 10-10 in
  #31, #104, #82; German added 10-11) adds an interface-language preference that defaults to the
  system language (closes #20) and a View-tab switcher, with English-keyed lookup tables:
  Japanese 268 labels, Simplified Chinese, Korean, Russian, Brazilian Portuguese, German and Czech 266
  each. The tables are used by
  the ribbon, sheet tabs and widgets (`ribbon.rs`, `tabs.rs`, `widgets.rs`), the Format Cells
  dialog, every dialog title and the shared OK/Cancel buttons; the other dialogs, menus,
  context menus, task panes, status messages and command labels are still English literals.
  Untranslated labels fall back to English.
- **Function help** (the argument hint, autocomplete, Insert Function and the Formulas-tab
  menus) follows the interface language through per-language tables keyed by the catalog's
  English text (`i18n/<lang>_functions.rs`): descriptions, and argument names from which the
  hint is assembled with the formula syntax's function name and separator. Spanish translates
  the 10 common functions it had help for (SUM, AVERAGE, IF…); other languages show the English
  help.
- **A first catalog exists.** `crates/ui-egui/src/i18n.rs` (merged 10-10 in #31, #104, #82; German
  added 10-11) adds an interface-language preference that defaults to the system language (closes
  #20) and a View-tab switcher, with English-keyed lookup tables: Simplified Chinese, Korean,
  Russian, German and Czech 266–518 labels each, Brazilian Portuguese and Japanese 943 each. The
  tables are used by the ribbon, sheet tabs and widgets (`ribbon.rs`, `tabs.rs`, `widgets.rs`), the
  Format Cells dialog, every dialog title and the shared OK/Cancel buttons; Japanese and Portuguese
  also cover the other dialog labels, message boxes, Backstage/File-view items, template names and
  native menus (Japanese, 10-17: `i18n/ja.rs` keeps the shared 398-label core and adds 545 of those
  strings). The remaining menus, context menus, task panes, status messages, command labels and
  function descriptions are still English literals. Untranslated labels fall back to English.
- **About 2,200 user-visible strings** in all (heuristic source scan: ~1,700 UI and command
  strings plus ~500 function descriptions), so the ribbon-only languages cover **~12%** and
  Japanese and Portuguese **~43%** (measured count / estimated total).
- **en-US formula syntax and display formats.** Function names, `,` argument separator, `.` decimal
  separator, en-US number and date formats (`crates/numfmt` says "en-US only"). Users ask for
  localized function names and `;` separators (#45). German with localized numbers and formulas
  is in PR #163 (open). The `B1` (Gregorian) and `B2` (Hijri) calendar prefixes that Arabic
  Excel writes at the start of a format section are hidden; under `B2` the year, month number,
  day, month names and weekday names (Arabic; `mmm` and `ddd` show the full name) count in the
  tabular Hijri calendar (leap years 2, 5, 7, 10, 13, 15, 18, 21, 24, 26 and 29 of each 30-year
  cycle). Checked against Excel 16.0 (build 20527, en-US) on every serial from 1 to 2,958,465
  and about 1,700 format/value pairs: a `[$...]` locale or currency tag before `B2` keeps the
  date Gregorian; a repeated prefix (`B2B2`) is accepted; any other `B` and digit (`B3`,
  `B12`, `B1B2`, `dd B2`, `\B2`), or a prefix before a number format (`B10.00`), is
  rejected (`TEXT` gives `#VALUE!`, a cell shows General); serial 60 shows `#VALUE!` under `B2`
  for any date or clock part; two-word month names use a no-break space. Differs from Excel:
  in a `B2` section with a weekday and a month name, Excel prints the weekday for
  `mmmm`/`mmmmm` after `ddd`/`dddd`, and the weekday numbered by the month (Saturday from
  month 7) for `ddd`/`dddd` after `mmm`/`mmmm`; a `B2` section showing only the weekday uses
  the real weekday for serials 0–59 and gives `#VALUE!` for the last days of 9999. Excel's
  Buddhist-year `b`/`bb`/`bbbb` tokens are not supported.
- **Desktop number settings.** With no region override, the grid and typed numeric cells use
  the formatting locale, independent of the interface. Windows and macOS use the system's
  decimal and grouping marks; Linux follows the numeric locale (`LC_ALL`, `LC_NUMERIC`, `LANG`),
  using GridCraft's region table where it has the locale and CLDR data otherwise; the C locale
  means en-US. The OS settings are read once per launch. In File › Options › General,
  **Regional format** defaults to **System**; choosing a named region overrides the OS without
  changing the interface language. A `--region TAG` flag overrides the choice for one launch.
  Typed numbers, dates and times are read in the region the grid shows them in (`01/02/2024` is
  1 February in en-GB), including what Ctrl+; and Ctrl+Shift+; insert. GridCraft reads them only
  in the selected convention; it does not guess another one. For example, `1,234` means 1.234
  with a decimal comma, or 1234 with a grouping comma, and `$1.234` stays text where the
  currency isn't `$`. Pasted text is still read the en-US way.
  Formula names and argument punctuation, text coercion, clipboard/CSV formats, XLSX and machine input remain
  on their existing paths. Browser sessions without a host formatting region and headless
  sessions without `--region` still default to en-US.
- **Regional date-text formulas.** `DATEVALUE` and `TIMEVALUE` use the shared
  `Workbook.region` / `parse_input_in` parser from #1524 and `region-typed-input`.
  The `--region TAG` native/CLI flag applies before the first calculation; `app.region`
  changes it in open documents, recalculating dependents while preserving dirty state
  and undo history. Native launch overrides do not overwrite saved preferences; explicit
  `app.region` choices persist. Group rollback keeps the active region, save point and history,
  including nested groups and saves performed inside them. MDY, DMY, YMD and regional month/AM-PM names are covered. The
  default is `auto`: the desktop follows the system's regional format, and a session without a
  host region uses en-US. It is independent of UI language and not stored in XLSX. Formula
  names and separators and programmatic input do not follow the region; API input and generic
  numeric text coercion retain their canonical en-US contracts.
- **en-US formats; formulas en-US outside the formula bar.** Function names, `,` argument
  separator, `.` decimal separator, en-US number and date formats (`crates/numfmt` says "en-US
  only"). Users ask for localized function names and `;` separators (#45). German with localized
  numbers and formulas is in PR #163 (open). Polish formula entry is supported in the formula bar
  (`FormulaLocale::Pl`: 434 Excel-Polish function names, PRAWDA/FAŁSZ, Polish error values and
  table specifiers, `;` argument and `\` array-column separators, decimal comma; see
  `formula-input.md`); the Polish interface language selects it.
  Function help and number and date formats stay English (en-US) in Polish too.
  The `B1` (Gregorian) and `B2` (Hijri) calendar prefixes that Arabic Excel writes at the start
  of a format section are hidden; under `B2` the year, month number, day, month names and
  weekday names (Arabic; `mmm` and `ddd` show the full name) count in the tabular Hijri calendar
  (leap years 2, 5, 7, 10, 13, 15, 18, 21, 24, 26 and 29 of each 30-year cycle). Checked against
  Excel 16.0 (build 20527, en-US) on every serial from 1 to 2,958,465 and about 1,700
  format/value pairs: a `[$...]` locale or currency tag before `B2` keeps the date Gregorian; a
  repeated prefix (`B2B2`) is accepted; any other `B` and digit (`B3`, `B12`, `B1B2`, `dd B2`,
  `\B2`), or a prefix before a number format (`B10.00`), is rejected (`TEXT` gives `#VALUE!`, a
  cell shows General); serial 60 shows `#VALUE!` under `B2` for any date or clock part; two-word
  month names use a no-break space. Differs from Excel: in a `B2` section with a weekday and a
  month name, Excel prints the weekday for `mmmm`/`mmmmm` after `ddd`/`dddd`, and the weekday
  numbered by the month (Saturday from month 7) for `ddd`/`dddd` after `mmm`/`mmmm`; a `B2`
  section showing only the weekday uses the real weekday for serials 0–59 and gives `#VALUE!`
  for the last days of 9999. Excel's Buddhist-year `b`/`bb`/`bbbb` tokens are not supported.
- **Script support.** System-font fallback for CJK, Thai and Hebrew landed in #38 (closes #32;
  #142 is still open pending confirmation). Native CJK fallback also probes Flatpak's read-only
  `/run/host/fonts`, `/run/host/local-fonts` and `/run/host/user-fonts` layouts, so installed
  Noto CJK and WenQuanYi faces can render Chinese without a broad filesystem grant. This does
  not change the installed-font catalogue or add bundled fonts. System CJK fallback faces and
  embedded faces tagged with CJK scripts share the Latin baseline in cells, editors and titles
  (#1265, #2621); other script, emoji and symbol fallbacks retain their alignment.
  Lao falls back to Lao Sangam MN / Lao MN (macOS),
  Leelawadee UI / DokChampa (Windows) or Noto Sans Lao / Phetsarath OT (Linux). Arabic falls back to a system Arabic face, fontconfig's
  Arabic choice or craft-fonts' Noto Sans Arabic; fontconfig's choice leads these fallbacks, but a UI font with Arabic of its
  own (DejaVu Sans in the Flatpak) still draws interface Arabic (#229). Indian scripts fall back to Nirmala UI and the
  per-script faces (Windows), Kohinoor, Noto and Sangam MN (macOS) or Noto Sans and Lohit (Linux, BSD, Flatpak). egui uses
  harfrust shaping and Unicode bidi layout, so conjuncts and reordered vowel signs render wherever a face is present
  (`theme::tests::indic_text_is_shaped_not_drawn_letter_by_letter`). **Sheet Right-to-Left**
  (`view.rightToLeft`, Page Layout › Sheet Options, XLSX `rightToLeft`, `.xls` WINDOW2 fRightToLeft) mirrors the grid (#146):
  column A and the row headers on the right, the vertical scrollbar on the left; hit-testing,
  arrow keys, editor, popups and floating objects follow; text follows its cell reading direction inside its box,
  and the sheet tabs and horizontal scrollbar are not mirrored yet; PDF export mirrors RTL sheets.
  Text boxes and shapes keep their paragraphs' right-to-left direction (`a:pPr rtl`) through XLSX
  save, though GridCraft still draws that text left to right. IME input goes
  through egui/winit and is unverified for Chinese, Japanese and Korean.
- **Names in any script.** Defined names (Define Name, Create from Selection) are limited to
  255 characters, counted as characters rather than UTF-8 bytes, so a 255-letter Arabic name is
  accepted as in Excel. Sheet names already counted characters (31).
- **PDF export** shapes Arabic, Devanagari and Gujarati with embedded glyph outlines (craft-fonts or an installed face that allows embedding; without one, that text is drawn as missing glyphs and export warns); CJK uses a predefined,
  non-embedded Adobe-GB1 CID font (#1912); Thai cannot export yet.

## Languages

UI strings translated are measured counts against the ~2,200 estimate, as a snapshot from when
each row was last measured (Spanish, French and Vietnamese have had catalogs since; see the current
state above and `cargo xtask i18n-report`). Estimates to `full`
include the rest of the catalog work below (10–20 h, counted once), localized function names,
separators, number/date formats, machine translation with agent review, and script work.

| Language | Code | UI strings translated | Dialogs / tooltips / help | Script support | Native review | Status | Estimate to full |
|---|---|---|---|---|---|---|---|
| English | en | ~2,200 / ~2,200 (100%, source) | yes | Latin: yes | yes | full | — |
| Simplified Chinese (Mandarin) | zh-Hans | 266 (~12%) | no | CJK system-font fallback (#38); IME unverified; PDF can't export | no | menus only | 8–13 h |
| Spanish | es | 0 (0%) | no | Latin: yes | no | none | 6–10 h |
| Hindi | hi | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Bengali | bn | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Marathi | mr | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Telugu | te | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Tamil | ta | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Gujarati | gu | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Kannada | kn | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Malayalam | ml | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Odia | or | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Punjabi (Gurmukhi) | pa | 1,362 (~62%), in craft-i18n | dialogs, tooltips, messages | system faces, shaped; web: fetched on demand when the build has the face | no | menus, File view, dialogs, messages | 2–4 h |
| Arabic | ar | 0 (0%) | no | shared shaping/bidi; no Arabic UI catalog or mirrored shell; PDF export: shaped and joined, follows cell direction, mirrors RTL sheets; Sheet RTL mirrors the grid (#146) | no | none | 25–35 h |
| French | fr | 0 (0%) | no | Latin: yes | no | none | 6–10 h |
| Portuguese | pt-BR | 943 (~43%) | dialogs and tooltips (dialogs take effect with #669) | Latin: yes | no | menus, File view, dialogs | 2–4 h |
| Indonesian | id | 0 (0%) | no | Latin: yes | no | none | 5–8 h |
| Japanese | ja | 268 (~12%) | no | CJK system-font fallback; IME unverified; no furigana display, but phonetic runs (ふりがな) survive an XLSX open + save | no | menus only | 8–12 h |
| Japanese | ja | 943 (~43%) | dialogs and messages | CJK system-font fallback; IME unverified; no furigana display | no | menus, File view, dialogs, messages | 3–5 h |
| Japanese | ja | 268 (~12%) | no | CJK system-font fallback; the theme's East Asian typeface (`<a:ea>`) survives open + save (rendering does not use it yet); IME unverified; no furigana display | no | menus only | 8–12 h |
| German | de | 266 (~12%) | no | Latin: yes | no | menus only | 4–8 h |
| Italian | it | 971 (~44%) | dialogs, tooltips, pivot pane | Latin: yes | no | menus, File view, dialogs, pivot pane | 3–5 h |
| Korean | ko | 266 (~12%) | no | Hangul via the CJK fallback; IME unverified | no | menus only | 6–10 h |
| Vietnamese | vi | 1,170 (~53%) | dialogs, PivotTable pane and tooltips | Latin with stacked diacritics: unverified | no | menus, File view, dialogs, pivot pane | 2–4 h |
| Turkish | tr | 382 (~17%) | no | Latin: yes | yes | menus only | 4–8 h |

Other shipped languages: Russian (ru), German (de), Czech (cs), French (fr) and Turkish (tr), menus only.
Other shipped languages: Russian (ru) and German (de), 266 labels each (~12%), menus only; Dutch (nl), 518 labels (~24%): ribbon, context menus, File view, dialog titles and the Options page.

**Total:** catalog work 10–20 h + languages 92–144 h ≈ **100–165 h**. Parallelizes almost fully
once the catalog covers dialogs and commands. **Needs a human:** native-speaker review of every
language (none so far) and of localized function names.

## Infrastructure (do first)

1. Extend the catalog from the ribbon to every user-visible string (dialogs, menus, task panes,
   status and error messages, command labels, function descriptions). A string a catalog lacks
   shows in English and never fails a check: `cargo xtask i18n-report` lists the missing strings
   per language, and `cargo xtask ci` runs it first. Language switching and the system-language default already exist (#31).
2. Locale-aware formulas: localized function-name tables and separators at the formula-bar
   boundary only (files keep en-US invariant names), locale number and date formats, list
   separators in CSV.
3. Text shaping and fallback: a shaping engine for grid, editor and PDF text (Arabic, Devanagari,
   Thai), system font fallback for CJK, bidirectional runs, right-to-left sheet tabs and printing;
   embedded subset fonts in PDF.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-24 | minor | Ten Indian interface languages (Hindi, Bengali, Marathi, Telugu, Tamil, Gujarati, Kannada, Malayalam, Odia and Punjabi in Gurmukhi), started in #581: their system locales, the language pickers and `app.language.set`. The translations are in craft-i18n, and a build offers a language only when it embeds its catalog. Punjabi tags that name another script, or Pakistan without Gurmukhi, stay English. The web app starts in the browser's language when it is one of these only if the build serves a face for its script (#5407). Formulas use the English function names; the regional format is chosen separately. Most are AI-assisted drafts pending native-speaker review |
| 2026-12-24 | minor | Labels GridCraft's own catalogs lack are looked up in craft-i18n, embedded from `CRAFT_I18N_DIR` at the commit in `craft-i18n.rev`; `cargo xtask i18n-report` counts them when the variable is set |
| 2026-11-18 | minor | The fill-handle menus (right-drag menu and Auto Fill Options: Copy Cells, Fill Series, Fill Formatting Only, Fill Without Formatting, Fill Days, Fill Weekdays, Fill Months, Fill Years, and the button's own name) have a row in all 18 non-English catalogs, and Series…, Down and Up from the Home › Fill menu in the nine catalogs that lacked them; the Ukrainian rows that held English are translated. A test fails when one goes missing (#4458). The translations are AI-assisted and not yet reviewed by native speakers |
| 2026-11-15 | minor | The RaTeX equation parser's messages follow the interface language: its 33 fixed messages are catalog keys, and its 33 messages that carry a piece of the source (a command, token, environment name or count) are read back into templates (`i18n::unfill`) whose translation is filled with the same pieces. A message of another shape, such as RaTeX's internal ones or the chemistry parser's, stays English. 66 new keys in every catalog (#4261) |
| 2026-11-10 | minor | Ukrainian Chart is `Діаграма`, matching [craft-i18n#211](https://github.com/storytold/craft-i18n/pull/211) and distinct from Diagram (`Схема`) |
| 2026-11-10 | minor | Diagram and Decorative Text labels in all 18 non-English catalogs; Diagram never repeats the catalog's chart word (German `Schema`, Ukrainian `Схема`, Romanian `Schemă`), see [feature-names.md](feature-names.md) |
| 2026-11-09 | minor | Arabic PDF export no longer fails on a character the Arabic face lacks (it falls back like other text) or when no Arabic font is available (Arabic is set in the CID font, which has no Arabic glyphs, and a message says so) |
| 2026-10-31 | minor | System and embedded CJK text fallbacks share the Latin baseline in cells, editors and window titles; other scripts, symbols and emoji keep their alignment |
| 2026-11-08 | minor | Strings built with `format!` in English now translate their template first and fill it in once (`Language::tr_fill`): status bar statistics and the circular-reference note, the column width / row height drag tip, the formula bar text for a picture in a cell, the Move or Copy and Unhide notes, the Format Control title, the equation editor's error prefix and its own check messages (macro definitions, `%` with a link, nesting, length, matrix-cell and size limits; RaTeX parser errors stay English), and the Goal Seek and macro recorder/runner toasts (#3600, #3602, #3603, #3605, #3607–#3611). 24 new keys in every catalog; Average, Count, Sum and the three existing templates added to the 11 catalogs that lacked them, and Ukrainian's English placeholders for those six replaced. Numbers in these strings keep the `.` decimal point |
| 2026-10-27 | minor | Keep native region overrides transient; preserve active Region, clean/dirty save points and undo/redo during grouped rollback; align CLI checking with main's split modules and document regional contracts |
| 2026-10-26 | minor | Preserve session Region across shared workbook windows and current-main startup while retaining the inherited regional parser and separate implicit-date follow-up |
| 2026-11-02 | minor | Vietnamese catalog (`i18n/vi.rs`) expanded to 1,170 entries (~53%), covering every key across all catalogs (dialogs, File backstage, PivotTable pane, print settings, cell styles, conditional formatting, chart types, macros, context menus and tooltips; 0 missing in `cargo xtask i18n-report`) |
| 2026-10-26 | minor | Arabic PDF cells inherit explicit or contextual direction; wrapped lines retain paragraph direction, and RTL pages mirror cell and object geometry |
| 2026-10-25 | minor | Reconcile the regional preference with the status-bar settings and retain pre-open interpretation, runtime recalculation and CSV text-only import on current main |
| 2026-10-26 | minor | Shared bidi layout supports Arabic clusters, marks, visual cursor navigation and directional accessibility; cell Context/LTR/RTL is stored separately from sheet RTL and round-trips through XLSX |
| 2026-10-26 | minor | Arabic text renders in cells and the interface: a system Arabic face (Tahoma, Arial or Segoe UI on Windows, Geeza Pro on macOS, Noto Sans or Naskh Arabic on Linux) joins the script fallbacks, fontconfig's Arabic choice, when it has Arabic letters, leads the Arabic fallbacks and draws Arabic wherever the UI or cell font has none, such as the default cell fonts (part of #229; a UI font with Arabic of its own, such as DejaVu Sans in the Flatpak, still draws interface Arabic, left for a follow-up), and craft-fonts' Noto Sans Arabic is a required face allowed on the web. Workbook fonts without Arabic keep every script fallback. Shaping and bidirectional layout remain separate work |
| 2026-10-27 | minor | Number formats honour the `B1`/`B2` calendar prefixes: never shown; `B2` renders year, month, day and Arabic month and weekday names in the tabular Hijri calendar (1 Jan 2001 = 6 Shawwal 1421; leap years 2, 5, 7, 10, 13, 15, 18, 21, 24, 26 and 29 of the 30-year cycle, which is what Excel shows). Checked against Excel 16.0 (build 20527, en-US) on every serial and about 1,700 format/value pairs: a locale or currency tag before `B2` keeps the date Gregorian, a misplaced `B` and digit or a prefix before a number format is rejected, serial 60 has no Hijri date, serial 0 shows as serial 1, two-word month names use a no-break space. Not matched: Excel's weekday/month-name mix-ups in one `B2` section and its weekday-only quirks |
| 2026-10-27 | minor | AutoFit column width, wrapped-row height and PivotTable column fit estimate Arabic letters at ~0.48 em (measured 0.36–0.53 em shaped, Noto Sans/Naskh Arabic and DejaVu Sans) instead of 1 em, Arabic-Indic digits as wide as ASCII digits, and give vowel marks and direction marks no width; vowelled Arabic no longer fits ~3.5× too wide |
| 2026-10-26 | minor | Paste Special's Add operation and Text to Columns' Comma delimiter are keyed `Paste Special\|Add` and `Text to Columns\|Comma`, so they can be translated apart from the Solver's Add button and the Comma cell style (Spanish: Sumar vs Agregar, Coma vs Millares); every catalog keeps the text it showed |
| 2026-10-26 | minor | Arabic PDF cells, headers and chart labels support joined letters, combining marks, digits, bold/italic, rotation and grapheme wrapping |
| 2026-10-30 | minor | `FormulaLocale::Pl`: 434 Excel-Polish function names (every function whose Polish Excel name differs), PRAWDA/FAŁSZ, error values (`#DZIEL/0!`, `#N/D`…), table specifiers with `;` between parts, `;` separators and decimal comma; locale tables generalised (`aliases()`, `boolean_names()`); alias matching folds non-ASCII case (`jeżeli` = `JEŻELI`) |
| 2026-10-23 | minor | Missing translations are reported, never a failure: `cargo xtask i18n-report` prints, per language, the strings other catalogs translate and it lacks (plus Spanish function help rows keyed by English the function catalog no longer has) while invalid external catalogs or configuration fail; `cargo xtask ci` runs it first. Coverage and per-language parity tests and tests of one language's exact wording are gone; UI tests take the expected text from the catalog. Duplicate-key, placeholder, context-prefix and line-shape checks stay |
| 2026-10-21 | minor | Romanian interface (`ro`, Română): 970 labels covering every key of the other catalogs (`crates/ui-egui/src/i18n/ro.rs`), `ro-*` system locales, the View-tab switcher and `app.language.set`; context keys show no prefix (File › Options test). English formulas and formats; AI-assisted draft pending native-speaker review |
| 2026-10-21 | minor | Integrate regional date formulas with v0.9.0's file-opening API; CSV text-only import still preserves identifiers and date text before regional formula evaluation. |
| 2026-10-20 | minor | Japanese: furigana (`rPh` phonetic runs and `<phoneticPr>` in `xl/sharedStrings.xml`) is no longer deleted by an open + save; it is kept on the workbook and written back (a `<phoneticPr>` without runs is kept too, while duplicate texts with different readings keep only the first, reported on open). Display of the readings is still missing (`crates/xlsx/src/tests/phonetic_tests.rs`) |
| 2026-10-20 | minor | Japanese catalog (`i18n/ja.rs`) covers every key the Brazilian Portuguese catalog translates: the 398-label shared core moved verbatim plus 545 dialog, message, Backstage and menu strings — 943 keys, ~12% → ~43%. A test parses `pt.rs`'s source, so the two catalogs can't drift apart again. Portuguese re-measured at 943 (was 923) |
| 2026-10-20 | minor | Dutch (nl) interface catalog (`i18n/nl.rs`, 518 labels, ~24%): the shared key set every language must cover (ribbon, context menus, File view, dialog titles, Options page), matching the German, French and Czech catalogs; `nl-NL`, `nl-BE` locale tags resolve to Dutch |
| 2026-10-20 | minor | XLSX: a theme's per-script typefaces (`<a:font script="Arab">`, Hebr, Jpan…) are kept through open + save, so Arabic Excel's theme fonts for shapes, charts and theme-font cells survive a GridCraft save |
| 2026-10-20 | trivial | XLSX: a workbook theme's major/minor East Asian (`<a:ea>`) and complex-script (`<a:cs>`) typefaces are kept through open + save, so a Japanese workbook keeps its theme's East Asian font; rendering does not resolve them yet (follow-up) |
| 2026-10-19 | minor | Text order (Sort, SORT/SORTBY, `<`/`>`, approximate MATCH/XLOOKUP, `"<x"` criteria) compares letters first: Arabic vowel and Quranic marks, tatweel and invisible format characters (bidi marks, embeddings and isolates, ZWJ/ZWNJ, BOM, soft hyphen) no longer decide where text sorts, and Arabic-Indic digits sort as digits. Text with the same letters then sorts letter by letter, unmarked before marked, marks in Excel's order (sukun before shadda) and digits ASCII, Arabic-Indic, Extended Arabic-Indic; checked against Excel 16.0 build 20527 (en-US). Equality is unchanged |
| 2026-10-19 | minor | XLSX fonts retain charset and family metadata so systems can select a substitute font with the intended script when the named font is unavailable |
| 2026-10-19 | minor | Arabic CSV and text imports decode Windows-1256 text; Arabic shaping and bidirectional UI remain unsupported |
| 2026-10-19 | minor | Defined-name length counts characters, not bytes: Arabic names up to 255 letters are accepted, and Create from Selection keeps long Arabic headers |
| 2026-10-19 | minor | Table names are limited to 255 Unicode characters |
| 2026-10-19 | minor | Right-to-left sheets in legacy `.xls` files (common in older Arabic workbooks) open right-to-left |
| 2026-10-19 | trivial | Text boxes and shapes keep right-to-left paragraph direction (`a:pPr rtl`) on XLSX save, so Excel-authored Arabic and Hebrew text boxes reopen right to left |
| 2026-10-19 | minor | Save as Web Page and copied HTML mark right-to-left sheets `dir="rtl"`, let General-aligned Arabic and Hebrew text align by its own direction (`dir="auto"`), and keep numbers on right-to-left sheets left to right and on the left |
| 2026-10-19 | minor | French and Serbian kept the context in three `context\|label` translations ("Options\|Général", "Opcije\|Opšte" for `Options\|General`; also `Options\|Save`, `Sheet Options\|View`). `tr` shows a found translation as it is, so File › Options headings and the Sheet Options "View" checkboxes showed the prefix. Fixed; a test checks that no catalog shows a `\|` |
| 2026-10-18 | minor | DATEVALUE/TIMEVALUE share Region; pre-open flags and runtime recalculation preserve clean/dirty and undo state. Regional display and input remain separate work. |
| 2026-10-17 | minor | Vietnamese catalog (`i18n/vi.rs`, every key in the master table); `vi` locale tags resolve to Vietnamese |
| 2026-10-17 | minor | Lao text falls back to an installed Lao face (`sys-lao`) instead of tofu boxes |
| 2026-10-15 | minor | Function help in the interface language: argument hints, autocomplete, Insert Function (search, categories) and the Formulas-tab menus read per-language tables of descriptions and argument names keyed by the catalog's English text; Spanish keeps its 10 functions in the new format |
| 2026-10-15 | minor | Italian catalog (`i18n/it.rs`, 971 entries, ~44%): every key the Brazilian Portuguese catalog translates plus the PivotTable Fields pane strings; `it` locale tags (it-IT, it-CH…) resolve to Italian. Labels follow Excel's Italian terminology; native-speaker review still pending |
| 2026-10-14 | minor | CJK fallback probes the read-only Flatpak host font mounts with the existing distribution layouts and TTC locale indices; no new sandbox permissions or bundled fonts |
| 2026-10-12 | minor | Turkish ribbon catalog (`i18n/tr.rs`, 382 labels); `tr` locale tags (tr-TR, tr_TR…) resolve to Turkish |
| 2026-10-12 | minor | Format Cells looks up its tabs, labels, options and note through `Language::tr` (Fill tab keyed `Format Cells\|Fill`); dialog titles and OK/Cancel too. Labels already in a table (Number, Currency, Fill…) show translated; the rest fall back to English until the tables add them |
| 2026-10-12 | minor | Brazilian Portuguese catalog (`i18n/pt.rs`) grows from 377 to 923 entries: every key the other catalogs translate, including the dialog strings #669 starts looking up (~42%) |
| 2026-10-11 | minor | German ribbon catalog (`i18n/de.rs`, 266 labels, ~12%); `de` locale tags (de-DE, de-AT, de-CH…) resolve to German. PR #163 (localized German formulas/numbers) still open |
| 2026-10-11 | minor | Sheet Right-to-Left mirrors the grid (#146) |
| 2026-10-11 | minor | Czech (cs) ribbon table: 266 labels (~12%), menus only |
| 2026-10-10 | minor | Re-measured after #31, #104, #82, #38 merged: ribbon translated into ja, zh, ko, pt-BR and ru (266–268 labels, ~12%), system-language default, CJK/Thai/Hebrew font fallback; ~10% ready, 100–165 h |
| 2026-10-10 | major | Created: English only, no catalog, ~2,200 strings, script-support gaps, open language PRs |

### Localization lookup and report contract

Labels use the legacy context/plain row first, then shared context/plain rows in each locale.
For pt-br, a missing regional catalog may fall back to pt; script locales zh-hans and sr-latn
are not generalized to their language parents. Language offering remains controlled by the
upstream embedded app-catalog list (including the Indian-language policy).

Diagnostics use shared exact/message-template matching within each locale before moving to
its parent; a matched identity stops fallback. Runtime and report share the production
MessageCatalog implementation, including quoted-capture guards, plural matching and literal
TSV escaping. Report fixtures also use that implementation. Capture presentation of localized
function names/signatures remains UI policy; report probes test the message translation
channel rather than claiming linguistic correctness of those names.

Import warnings first try an exact full-message row, then the known parameterized warning
families, then contextual/label or generic message lookup. Drawing warnings with suffixes
retain their fixed-prefix channel. Captured document data is kept literally. Open import
notices retain canonical source data so a language change refreshes them.

The aggregate report reference is the union of the explicit interface inventory and the keys
counted in legacy and shared app catalogs. All parameter-help keys are counted in a separate
argument-help metric. They additionally enter the aggregate reference when already inventoried
or present in a counted catalog; a shared common row can supply such a recognized help key.
Consequently, adding a translation can expand the aggregate denominator as well as reduce
missing help. Unrelated common-catalog rows do not expand the aggregate reference. Diagnostic shared
identity can override legacy coverage; ordinary labels retain their legacy-first policy.
Numeric probes follow producer parameter types and dependent counts, check each numeric slot,
and inspect concrete catalog exceptions. Text-capable fields also require text probes. These
bounded probes are not exhaustive over all possible diagnostics.

Missing translations and an absent optional CRAFT_I18N_DIR succeed and fall back to English.
In the default engine-enabled build, an explicitly supplied invalid checkout or invalid catalog
(including placeholder mismatch) fails i18n-report. Without the engine feature the report explicitly leaves shared accounting
out; it does not pretend to validate shared catalog content. This report validation does not
replace the upstream build helper's optional/required build-input policy.
