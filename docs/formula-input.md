# Formula language

View → Interface language is the existing, persisted language preference, and it also picks the
formula language, as in Excel: function names follow the display language. On first run the
preference follows the system language. Interface languages not listed below use English
formulas.

| Interface | Function names (e.g.) | Local names | Booleans | Errors (e.g.) | Arguments / decimal | Array columns / rows | Table specifiers (e.g.) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| English | `SUM`, `IF`, `VLOOKUP` | — | `TRUE`, `FALSE` | `#VALUE!`, `#N/A` | `,` / `.` | `,` / `;` | `#Headers`, `#This Row` |
| Español | `SUMA`, `SI`, `BUSCARV` | 15 | `VERDADERO`, `FALSO` | `#¡VALOR!`, `#N/D` | `;` / `,` | `\` / `;` | `#Encabezados`, `#Esta fila` |
| Polski | `SUMA`, `JEŻELI`, `WYSZUKAJ.PIONOWO` | 434 | `PRAWDA`, `FAŁSZ` | `#ARG!`, `#N/D` | `;` / `,` | `\` / `;` | `#Nagłówki`, `#Ten wiersz` |
| Français | `SOMME`, `SI`, `RECHERCHEV` | 383 | `VRAI`, `FAUX` | `#VALEUR!`, `#N/A` | `;` / `,` | `\` / `;` | `#En-têtes`, `#Cette ligne` |

The Spanish function names:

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
| `VNA`, `TIR`, `PAGO`, `VA`, `VF` | `NPV`, `IRR`, `PMT`, `PV`, `FV` |
| `VERDADERO`, `FALSO` | `TRUE`, `FALSE` (literals or function calls) |
| `#¡VALOR!`, `#N/D`, `#¿NOMBRE?`… | `#VALUE!`, `#N/A`, `#NAME?`… |
| `[#Todo]`, `[#Datos]`, `[#Encabezados]`, `[#Totales]`, `[#Esta fila]` | `[#All]`, `[#Data]`, `[#Headers]`, `[#Totals]`, `[#This Row]` |

Names, booleans, errors and table specifiers are case-insensitive in any script. Spanish formulas
use decimal commas (`1,5`), semicolon arguments and reference unions, and backslashes between
array columns (`{1\2;3\4}`). For example, `=SI(VERDADERO;SUMA(1,5;2,25);0)` evaluates to 3.75.
English mode retains comma arguments, decimal points and comma array columns; it does not
silently translate Spanish aliases. English names, booleans and errors are accepted in Spanish
too. A worksheet function passed by name (`BYROW(A1:B3;SUMA)`) is spelled like its call.

A formula language is a data file, `crates/formula/src/input/<language>.rs`: its function names,
booleans, errors, table specifiers and separators, each word with its source. Adding a language
means adding that file with its `mod` line in `crates/formula/src/input.rs`, a `FormulaLocale`
variant with its entry in `FormulaLocale::ALL` and its arm in `dialect()`, and the interface
language's arm in `Language::formula_locale` (`crates/ui-egui/src/i18n.rs`). No parsing code
changes: the lexer, parser and printer read every language through the same table.

**Polish** (`FormulaLocale::Pl`, selected by the Polish interface language) follows Polish Excel:
434 Polish function names (`SUMA`, `JEŻELI`, `WYSZUKAJ.PIONOWO`, `X.WYSZUKAJ`…; the other
functions keep their English names there too, e.g. `MAX`, `COS`, `LET`), `PRAWDA`/`FAŁSZ`, the
same separators as Spanish, Polish error values (`#DZIEL/0!`, `#N/D`, `#ARG!`, `#ROZLANIE!`…) and
table specifiers with `;` between parts (`Tabela1[[#Nagłówki];[Kwota]]`). English names and
error values typed in Polish mode are accepted. Cell values (`TRUE`, `#DIV/0!` in the grid) are
still shown in English, as in Spanish.

**French** (`FormulaLocale::Fr`, selected by the French interface language) follows French Excel:
383 French function names (`SOMME`, `SI`, `RECHERCHEV`, `RECHERCHEX`…; the other functions keep
their English names there too, e.g. `MAX`, `COS`, `LET`), `VRAI`/`FAUX`, the same separators as
Spanish and Polish, the French error values that differ from English (`#VALEUR!`, `#NOM?`,
`#NOMBRE!`, `#NUL!`, `#PROPAGATION!` (`#EPARS!` is accepted on entry); `#DIV/0!`, `#REF!`, `#N/A`, `#CALC!` and `#GETTING_DATA` stay
as in English) and table specifiers with `;` between parts
(`Tableau1[[#En-têtes];[Montant]]`). English names and error values typed in French mode are
accepted. Cell values (`TRUE`, `#DIV/0!` in the grid) are still shown in English, as in Spanish
and Polish.

The cell editor, formula bar, Show Formulas, autocomplete, the Formula ribbon, Insert Function, and argument hints
use the selected formula language. Common Spanish function help is translated; functions
without a Spanish entry retain their English names/help. General interface labels and errors
fall back to English where Spanish translations are not provided. An edit captures its language
when it starts so switching the preference cannot reinterpret unfinished input.

Workbook/sheet names, table names, LET bindings and LAMBDA parameters take precedence over
aliases. Text, sheet names and table column names are unchanged. When a localized spelling
would collide with a name, displayed formulas retain the canonical spelling to preserve meaning.
A typed local function name always means the built-in, as its canonical name does in a call:
`LET(SUM;LAMBDA(x;x*2);SUMA(3))` is 3.

Stored formulas, XLSX import/export, engine commands, control/API calls, CLI evaluation and
clipboard exchange retain strict English syntax. This also applies to advanced dialogs such as
Name Manager and conditional-format rules. Localization happens at the cell/formula-bar editor
boundary, including filling the selected range with Ctrl+Enter; it does not change the workbook
format or teach the calculation engine ambiguous aliases.
