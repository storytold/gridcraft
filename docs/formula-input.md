# Formula language

View → Interface language is the existing, persisted language preference. Choose **Español**
for Spanish, **Polski** for Polish, or **Magyar** for Hungarian formula entry and display. On first run the preference
follows the system language. Other interface languages currently use the English formula table
and separators.

Hungarian uses `SZUM` (`SUM`), `HA` (`IF`) and `FKERES` (`VLOOKUP`), decimal commas and
semicolon arguments: `=HA(IGAZ;SZUM(1,5;2,25);0)` is stored as
`IF(TRUE,SUM(1.5,2.25),0)` and evaluates to 3.75. It uses the same array separators as Spanish.
See [Hungarian coverage and source provenance](localization-parity.md#hungarian-interface-2026-10-18).

| Spanish | Canonical English |
| --- | --- |
| `SUMA` | `SUM` |
| `PROMEDIO` | `AVERAGE` |
| `SI` | `IF` |
| `CONTAR` | `COUNT` |
| `SUMAR.SI` | `SUMIF` |
| `CONTAR.SI` | `COUNTIF` |
| `BUSCARV` | `VLOOKUP` |
| `HOY` | `TODAY` |
| `VERDADERO`, `FALSO` | `TRUE`, `FALSE` (literals or function calls) |

Names are case-insensitive. Spanish formulas use decimal commas (`1,5`), semicolon arguments
and reference unions, and backslashes between array columns (`{1\2;3\4}`). For example,
`=SI(VERDADERO;SUMA(1,5;2,25);0)` evaluates to 3.75. English mode retains comma arguments,
decimal points and comma array columns; it does not silently translate Spanish aliases.

**Polish** (`FormulaLocale::Pl`, selected by the Polish interface language) follows Polish Excel:
434 Polish function names (`SUMA`, `JEŻELI`, `WYSZUKAJ.PIONOWO`, `X.WYSZUKAJ`…; the other
functions keep their English names there too, e.g. `MAX`, `COS`, `LET`), `PRAWDA`/`FAŁSZ`, the
same separators as Spanish, Polish error values (`#DZIEL/0!`, `#N/D`, `#ARG!`, `#ROZLANIE!`…) and
table specifiers with `;` between parts (`Tabela1[[#Nagłówki];[Kwota]]`). English names and
error values typed in Polish mode are accepted. Cell values (`TRUE`, `#DIV/0!` in the grid) are
still shown in English, as in Spanish.

The cell editor, formula bar, Show Formulas, autocomplete, the Formula ribbon, Insert Function, and argument hints
use the selected formula language. Common Spanish and Hungarian function help is translated;
functions without a localized entry retain their English names/help. Ctrl+Shift+A inserts
argument names after accented names too: `=ÁTLAG(` becomes `=ÁTLAG(szám1;szám2;...)`. General interface labels
and errors fall back to English where translations are not provided. An edit captures its language
when it starts so switching the preference cannot reinterpret unfinished input.

When a defined name shadows a Hungarian function alias and the English name would identify a
different function in Hungarian, the editor and completion use an explicit English spelling such as
`_xlfn.VAR.S(1;5)`. The prefix is removed on entry; the saved call remains `VAR.S(1,5)`.

Workbook/sheet names, table names, LET bindings and LAMBDA parameters take precedence over
aliases. Text, sheet names and table column names are unchanged. When a localized spelling
would collide with a name, displayed formulas retain the canonical spelling to preserve meaning.

Stored formulas, XLSX import/export, engine commands, control/API calls, CLI evaluation and
clipboard exchange retain strict English syntax. This also applies to advanced dialogs such as
Name Manager and conditional-format rules. Localization happens at the cell/formula-bar editor
boundary, including filling the selected range with Ctrl+Enter; it does not change the workbook
format or teach the calculation engine ambiguous aliases.
