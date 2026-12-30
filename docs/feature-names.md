# Feature naming

> **Last reviewed:** 2026-12-26 · **Last updated:** 2026-12-26 · **Change:** minor (Highlight Row and Column); previously minor (Ukrainian Chart is Діаграма)

ArtCraft apps use descriptive names for their own features. Product names used to describe compatibility, file formats, attribution or external software remain accurate.

## Naming map

SmartArt → Diagram; WordArt → Decorative Text. These are catalog labels for pending features, not a claim that the features are implemented.

Focus Cell → Highlight Row and Column (View › Show), with Row and Column Highlight Color for its tint. Checked 2026-12-26 with a web search: two unrelated add-ons, Sheets Row Highlighter and Highlighter for Google Sheets, describe the same feature as highlighting the row and column. The trademark registers were not searched. The `view.focusCell` and `view.focusCellColor` command IDs, the stored `focus_cell` fields and the XLSX extension keep their names. The label is English only until craft-i18n translates it.

## Compatibility boundary

The insert.smartArt and insert.wordArt command IDs and pending keytips remain unchanged. OOXML data, imported names and interoperability references are unchanged. No assets, attribution, dependencies or rendering behavior change.

## Localization and verification

Each shipped non-English interface catalog includes the new labels. Diagram uses a word distinct from Chart in every catalog: German (`Schema`), Ukrainian (`Схема`) and Romanian (`Schemă`) avoid their chart word, matching the shared wording in [craft-i18n#211](https://github.com/storytold/craft-i18n/pull/211) for German and Ukrainian. Ukrainian Chart is `Діаграма`, the same term as in that catalog. Regression tests cover the labels, every shipped catalog and stable command identities. The translations are AI-assisted and not yet reviewed by native speakers.

## Regression coverage

The standard-library-only `display_names` integration tests scan production Rust string literals for the retired display names and preserve explicit compatibility exceptions. They also test identifier, comment and raw-string handling. These focused checks do not replace application or visual testing.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-26 | minor | Focus Cell → Highlight Row and Column; command IDs and stored values unchanged |
| 2026-11-10 | minor | Ukrainian Chart is `Діаграма`, matching [craft-i18n#211](https://github.com/storytold/craft-i18n/pull/211) and distinct from Diagram (`Схема`) |
| 2026-11-10 | minor | Diagram no longer repeats the chart word: German `Schema`, Ukrainian `Схема` (as craft-i18n#211), Romanian `Schemă`; a test covers every shipped catalog |
| 2026-11-08 | minor | Created: SmartArt → Diagram and WordArt → Decorative Text as GridCraft's own catalog labels |
