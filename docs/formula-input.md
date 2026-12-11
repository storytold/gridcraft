# Formula language

View → Interface language is the existing, persisted language preference. Choose **Español**, **Polski**, or **Italiano** for localized formula entry and display. On first run the preference follows the system language. English and interface languages without a formula catalogue use the English formula table and separators.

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


**Italian** (`FormulaLocale::It`, selected by the Italian interface language) supports the Italian function names currently mapped in GridCraft, based on Microsoft's [Italian Excel function catalogue](https://support.microsoft.com/it-it/excel/excel-functions-alphabetical). The catalogue is not yet implemented exhaustively: functions without an Italian alias keep their English names. For example, `ACOS` is available under its English name; the Italian catalogue name `ARCCOS` is not currently supported. Supported Italian names include `SOMMA`, `MEDIA`, `SE`, `CONTA.NUMERI`, `CONTA.SE`, `SOMMA.SE`, `CERCA.VERT`, `CERCA.X`, `OGGI`, `DATI.ORDINA`, and `DIVIDI.TESTO`. Names that Microsoft lists in English also remain English (for example `MAX`, `COS`, `LET` and `LAMBDA`). English function names remain accepted as input. Boolean literals and function calls display as `VERO` and `FALSO`; English `TRUE`/`FALSE` literals and function names are accepted too. Italian formulas use decimal commas, semicolon argument/reference-union separators, and backslashes between array columns. Error spellings follow Microsoft's Italian help (`#NULLO!`, `#VALORE!`, `#RIF!`, `#NOME?`, `#N/D`, and documented equivalents); error names not documented in Italian remain English. Microsoft's Italian structured-reference examples retain English item tokens such as `#All`, `#Data`, `#Headers`, `#Totals` and `#This Row`, and commas between structured-reference parts, so GridCraft does not translate those tokens.

**Polish** (`FormulaLocale::Pl`, selected by the Polish interface language) follows Polish Excel:
434 Polish function names (`SUMA`, `JEŻELI`, `WYSZUKAJ.PIONOWO`, `X.WYSZUKAJ`…; the other
functions keep their English names there too, e.g. `MAX`, `COS`, `LET`), `PRAWDA`/`FAŁSZ`, the
same separators as Spanish, Polish error values (`#DZIEL/0!`, `#N/D`, `#ARG!`, `#ROZLANIE!`…)
and table specifiers with `;` between parts (`Tabela1[[#Nagłówki];[Kwota]]`). English names and
error values typed in Polish mode are accepted. Cell values (`TRUE`, `#DIV/0!` in the grid) are
still shown in English, as in Spanish.

The cell editor, formula bar, Show Formulas, autocomplete, the Formula ribbon, Insert Function, and argument hints
use the selected formula language. Common Spanish function help is translated; functions
without a Spanish entry retain their English names/help. General interface labels and errors
fall back to English where Spanish translations are not provided. An edit captures its language
when it starts so switching the preference cannot reinterpret unfinished input.

Workbook/sheet names, table names, LET bindings and LAMBDA parameters take precedence over
aliases. Text, sheet names and table column names are unchanged. When a localized spelling
would collide with a name, displayed formulas retain the canonical spelling to preserve meaning.

Stored formulas, XLSX import/export, engine commands, control/API calls, CLI evaluation and
clipboard exchange retain strict English syntax. This also applies to advanced dialogs such as
Name Manager and conditional-format rules. Localization happens at the cell/formula-bar editor
boundary, including filling the selected range with Ctrl+Enter; it does not change the workbook
format or teach the calculation engine ambiguous aliases.
