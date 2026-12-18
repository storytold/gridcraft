# Localization architecture

GridCraft keeps internal command IDs, formula names, JSON keys, and workbook data
in English. User-facing labels are translated at the point where they are drawn
through `Language::tr`, `Language::tr_fill`, or `Language::tr_error`.

The Brazilian Portuguese locale also provides:

- PT-BR ribbon, menus, dialogs, tooltips, status messages, and drawing messages;
- `FormulaLocale::PtBr`, with `;` as the list separator and `,` as the decimal separator;
- localized worksheet-function descriptions and argument names;
- an embedded Hunspell `pt_BR` dictionary, while retaining system and personal
  dictionaries as additional sources;
- translated formula argument-count diagnostics and other dynamic errors.

New interface text should be added to the locale catalogs and rendered through
the language API rather than being written directly into an `egui` widget.
This keeps the interface extensible for the other supported languages.

The Brazilian Portuguese translation was contributed by
[@Atreus171](https://github.com/Atreus171).
