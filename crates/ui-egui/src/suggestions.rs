//! What Formula AutoComplete offers at the caret: functions, table names and, inside a structured
//! reference (`Table1[`), the table's columns and special items.

use gridcraft_engine::core::CellRef;
use gridcraft_engine::formula::{FormulaLocale, StructItem, StructRef, printer};
use gridcraft_engine::model::{Table, Workbook};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    Function,
    Table,
    /// A column or a special item such as `#Headers`.
    TablePart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    /// The name as the list shows it.
    pub name: String,
    /// The text that replaces what was typed.
    pub insert: String,
}

impl Suggestion {
    pub(crate) fn function(name: &str) -> Self {
        Self { kind: SuggestionKind::Function, name: name.to_string(), insert: format!("{name}(") }
    }

    fn table(name: &str) -> Self {
        Self { kind: SuggestionKind::Table, name: name.to_string(), insert: name.to_string() }
    }

    fn column(name: &str, place: Place, locale: FormulaLocale) -> Self {
        Self { kind: SuggestionKind::TablePart, name: name.to_string(), insert: column_text(name, place, locale) }
    }

    fn item(name: &str, locale: FormulaLocale) -> Self {
        let name = locale.table_reference(name, true);
        Self { kind: SuggestionKind::TablePart, insert: name.clone(), name }
    }

    /// The inserted text, without the `(` that a function gets.
    fn without_call(&self) -> &str {
        if self.kind == SuggestionKind::Function { self.insert.trim_end_matches('(') } else { &self.insert }
    }

    /// The text after the caret once this is inserted: a `(` already there is not doubled.
    pub(crate) fn rest_of<'a>(&self, after: &'a str) -> &'a str {
        if self.kind == SuggestionKind::Function { after.strip_prefix('(').unwrap_or(after) } else { after }
    }
}

/// What the suggestions are drawn from, and the cell being edited.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub functions: &'a [String],
    pub workbook: Option<&'a Workbook>,
    pub sheet: usize,
    pub cell: CellRef,
    pub locale: FormulaLocale,
}

/// Where in a structured reference a column name is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// `Table1[Qty`
    Alone,
    /// `Table1[@Qty`
    ThisRow,
    /// `Table1[[Qty` or `Table1[[#Headers],[Qty`
    Bracketed,
}

/// The unfinished name that ends the text before the caret.
#[derive(Debug, PartialEq, Eq)]
enum Unfinished<'a> {
    /// A function or table name.
    Name(&'a str),
    /// A column of `table`, or an item when `items` says one may stand here.
    TablePart { table: &'a str, place: Place, items: bool, typed: &'a str },
}

impl<'a> Unfinished<'a> {
    fn typed(&self) -> &'a str {
        match self {
            Self::Name(typed) | Self::TablePart { typed, .. } => typed,
        }
    }

    fn accepts(&self, kind: SuggestionKind) -> bool {
        matches!(self, Self::TablePart { .. }) == (kind == SuggestionKind::TablePart)
    }
}

/// The suggestions for a formula with the caret between `before` and `after`, in the order listed.
pub fn suggestions(before: &str, after: &str, source: Source<'_>) -> Vec<Suggestion> {
    let list = match unfinished(before) {
        Some(Unfinished::Name(typed)) if !typed.is_empty() && !typed.starts_with(|c: char| c.is_ascii_digit()) => {
            let mut list = functions(typed, source);
            if !after.starts_with(is_name_char) && !follows_a_sheet(before, typed) && !is_complete(typed, source) {
                list.extend(tables(typed, source));
            }
            list.sort_by_cached_key(|s| s.name.to_lowercase());
            list
        }
        Some(Unfinished::TablePart { table, place, items, typed }) if !cuts_a_column(after) => {
            find_table(table, source).map(|t| table_parts(t, place, items, &unescaped(typed), source.locale)).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let written = |s: &Suggestion| unfinished(before).is_some_and(|u| same_text(u.typed(), s.without_call()));
    if list.len() == 1 && list.iter().all(written) { Vec::new() } else { list }
}

/// Where the text that a suggestion of `kind` replaces starts in `before`, if one fits there.
pub fn replaced_from(before: &str, kind: SuggestionKind) -> Option<usize> {
    let unfinished = unfinished(before).filter(|u| u.accepts(kind))?;
    Some(before.len() - unfinished.typed().len())
}

/// Whether `name`, at the end of `before`, has a sheet in front (`Sheet1!`). A table is known in
/// the whole workbook, and its columns can't be read after a sheet.
fn follows_a_sheet(before: &str, name: &str) -> bool {
    before.strip_suffix(name).is_some_and(|rest| rest.ends_with('!'))
}

/// Whether `typed` already means a cell or a defined name, so Tab should enter it as it is.
fn is_complete(typed: &str, source: Source<'_>) -> bool {
    CellRef::parse(typed).is_some() || source.workbook.is_some_and(|wb| wb.name(typed, source.sheet).is_some())
}

/// Whether `after` begins with the rest of the column name the caret is in.
fn cuts_a_column(after: &str) -> bool {
    match after.split_once(']') {
        // A space before the bracket belongs to the name too.
        Some((rest, _)) if !rest.contains('[') => !rest.is_empty(),
        _ => after.trim_start().starts_with(is_name_char),
    }
}

fn functions(typed: &str, source: Source<'_>) -> Vec<Suggestion> {
    let typed = typed.to_uppercase();
    source.functions.iter().filter(|name| name.starts_with(&typed)).map(|name| Suggestion::function(name)).collect()
}

fn tables(typed: &str, source: Source<'_>) -> Vec<Suggestion> {
    let sheets = source.workbook.map(|wb| wb.sheets.as_slice()).unwrap_or_default();
    sheets.iter().flat_map(|sheet| &sheet.tables).filter(|t| starts_with(&t.name, typed)).map(|t| Suggestion::table(&t.name)).collect()
}

/// The table called `name`. Without a name it is the one the edited cell is in.
fn find_table<'a>(name: &str, source: Source<'a>) -> Option<&'a Table> {
    let wb = source.workbook?;
    if name.is_empty() {
        return wb.sheet(source.sheet)?.table_at(source.cell);
    }
    let (sheet, table) = wb.table(name)?;
    wb.sheet(sheet)?.tables.get(table)
}

fn table_parts(table: &Table, place: Place, items: bool, typed: &str, locale: FormulaLocale) -> Vec<Suggestion> {
    let columns = table.columns.iter().filter(|c| starts_with(&c.name, typed)).map(|c| Suggestion::column(&c.name, place, locale));
    let offered = [("#All", true), ("#Data", true), ("#Headers", table.header_row), ("#Totals", table.totals_row)];
    let items = offered.into_iter().filter(|&(_, exists)| items && exists).map(|(name, _)| Suggestion::item(name, locale));
    columns.chain(items.filter(|s| starts_with(&s.name, typed))).collect()
}

/// A column name as it is typed at `place`: escaped, and in brackets of its own where it needs them.
fn column_text(name: &str, place: Place, locale: FormulaLocale) -> String {
    let specifiers = match place {
        Place::Alone => Vec::new(),
        Place::ThisRow => vec![StructItem::ThisRow],
        Place::Bracketed => vec![StructItem::All],
    };
    let printed = printer::struct_ref(&StructRef { table: String::new(), specifiers, col_start: Some(name.to_string()), col_end: None });
    let inner = printed.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(name);
    match place {
        Place::Alone => locale.table_reference(inner, true),
        Place::ThisRow => {
            let shown = locale.table_reference(inner, true);
            shown.strip_prefix('@').unwrap_or(&shown).to_string()
        }
        Place::Bracketed => inner.strip_prefix("[#All],[").and_then(|s| s.strip_suffix(']')).unwrap_or(inner).to_string(),
    }
}

/// Reads the unfinished name at the end of `before`. `None` inside a text or a quoted sheet name,
/// and where a structured reference takes no name.
fn unfinished(before: &str) -> Option<Unfinished<'_>> {
    let open = open_brackets(before)?;
    let Some(&outer) = open.first() else { return Some(Unfinished::Name(last_name(before))) };
    let table = last_name(before.get(..outer)?);
    if follows_a_sheet(before.get(..outer)?, table) {
        return None;
    }
    let inner = before.get(outer + 1..)?;
    let part = |place, items, typed| Some(Unfinished::TablePart { table, place, items, typed });
    match open.get(1..)? {
        [] => match inner.trim_start().strip_prefix('@') {
            Some(typed) => part(Place::ThisRow, false, typed),
            // `Table1[[#Headers],` takes a bracket next.
            None if inner.trim_start().starts_with('[') => None,
            None => part(Place::Alone, true, inner),
        },
        [last] => {
            let earlier = with_escapes_masked(before.get(outer + 1..*last)?);
            let columns = earlier.split('[').skip(1).filter(|part| !part.starts_with('#')).count();
            let ends_a_range = columns == 1 && earlier.trim_end().ends_with(':');
            let items = columns == 0 && !earlier.contains('@');
            if columns == 0 || ends_a_range { part(Place::Bracketed, items, before.get(last + 1..)?) } else { None }
        }
        _ => None,
    }
}

/// Where each bracket still open at the end of `before` stands, outermost first. `None` inside a
/// text or a quoted sheet name.
fn open_brackets(before: &str) -> Option<Vec<usize>> {
    let mut open = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in before.char_indices() {
        match c {
            _ if escaped => escaped = false,
            _ if quote.is_some() => quote = quote.filter(|&q| q != c),
            // Inside brackets `'` escapes the next character.
            '\'' if !open.is_empty() => escaped = true,
            '"' | '\'' if open.is_empty() => quote = Some(c),
            '[' => open.push(i),
            ']' => {
                open.pop();
            }
            _ => {}
        }
    }
    quote.is_none().then_some(open)
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')
}

fn last_name(text: &str) -> &str {
    text.rsplit(|c| !is_name_char(c)).next().unwrap_or("")
}

/// A typed column name without its `'` escapes.
fn unescaped(typed: &str) -> String {
    let mut chars = typed.chars();
    std::iter::from_fn(|| chars.next().and_then(|c| if c == '\'' { chars.next() } else { Some(c) })).collect()
}

/// `text` with a `_` for each character that a `'` escapes, so that only real brackets and items are left.
fn with_escapes_masked(text: &str) -> String {
    let mut escaped = false;
    text.chars()
        .filter_map(|c| {
            if std::mem::take(&mut escaped) {
                return Some('_');
            }
            escaped = c == '\'';
            (!escaped).then_some(c)
        })
        .collect()
}

fn starts_with(name: &str, typed: &str) -> bool {
    name.to_lowercase().starts_with(&typed.to_lowercase())
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::Session;
    use serde_json::json;

    /// Table1 in A1:C3 (Qty, Unit Price, [Net] #1) with a totals row, and Tasks in F1:F2.
    fn session() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        let rows = json!([["Qty", "Unit Price", "[Net] #1"], [1, 2, 3], [4, 5, 6]]);
        s.run("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
        s.run("insert.table", json!({"range": "A1:C3", "name": "Table1", "header": true})).unwrap();
        s.run("range.setValues", json!({"range": "F1", "values": [["Done"], [1]]})).unwrap();
        s.run("insert.table", json!({"range": "F1:F2", "name": "Tasks", "header": true})).unwrap();
        s
    }

    fn functions() -> Vec<String> {
        ["AMORDEGRC", "SUM", "SUMIF", "TAN", "TANH", "TEXT"].map(String::from).to_vec()
    }

    /// The names offered at the caret, which is `|` in `formula`.
    fn offered_in(formula: &str, cell: CellRef, locale: FormulaLocale) -> Vec<String> {
        let session = session();
        let workbook = session.active().map(|d| &*d.wb);
        let (before, after) = formula.split_once('|').unwrap();
        suggestions(before, after, Source { functions: &functions(), workbook, sheet: 0, cell, locale }).into_iter().map(|s| s.name).collect()
    }

    fn offered(formula: &str) -> Vec<String> {
        offered_in(formula, CellRef::new(9, 9), FormulaLocale::En)
    }

    #[test]
    fn table_names_are_listed_with_the_functions() {
        assert_eq!(offered("=ta|"), ["Table1", "TAN", "TANH", "Tasks"]);
        assert_eq!(offered("=SUM(1,Tab|)"), ["Table1"]);
        for nothing in [
            "=|",
            "=1|",
            "=\"Tab|",
            "='Tab|",
            "=SUM(\"a\"\"Tab|",
            "=Table1|",
            "=table1|",
            "=1Tab|",
            "=Ta|ble1",
            "=Sheet1!Ta|",
            "=[Book.xlsx]Sheet1!Ta|",
        ] {
            let tables: Vec<String> = offered(nothing).into_iter().filter(|n| n.starts_with("Ta")).collect();
            assert!(tables.is_empty(), "{nothing}: {tables:?}");
        }
        assert_eq!(offered("=\"it's\"&Tab|"), ["Table1"]);
        assert_eq!(offered("='My Sheet'!A1+Tab|"), ["Table1"]);
    }

    /// Tab still enters `=Q1` and `=Rate` as they are, next to tables whose names begin so.
    #[test]
    fn a_cell_or_a_defined_name_is_not_continued_as_a_table_name() {
        let mut s = session();
        s.run("insert.table", json!({"range": "H1:H2", "name": "Q1_Sales", "header": true})).unwrap();
        s.run("insert.table", json!({"range": "J1:J2", "name": "Rates", "header": true})).unwrap();
        s.run("formulas.defineName", json!({"name": "Rate", "refersTo": "=5"})).unwrap();
        let source = Source { functions: &[], workbook: s.active().map(|d| &*d.wb), sheet: 0, cell: CellRef::new(9, 9), locale: FormulaLocale::En };
        for (typed, table) in [("=Q", "Q1_Sales"), ("=Q1", ""), ("=Q1_", "Q1_Sales"), ("=Rat", "Rates"), ("=rate", ""), ("=Rates", "")] {
            let names: Vec<String> = suggestions(typed, "", source).into_iter().map(|s| s.name).collect();
            assert_eq!(names.concat(), table, "{typed}");
        }
    }

    #[test]
    fn a_table_offers_its_columns_and_items() {
        let all = ["Qty", "Unit Price", "[Net] #1", "#All", "#Data", "#Headers"];
        assert_eq!(offered("=SUM(Table1[|"), all);
        assert_eq!(offered("=SUM(table1[|])"), all);
        assert_eq!(offered("=Table1[[|"), all);
        assert_eq!(offered("=Table1[[#Headers],[|"), all);
        assert_eq!(offered("=Table1[u|"), ["Unit Price"]);
        assert_eq!(offered("=Table1[Unit P|"), ["Unit Price"]);
        assert_eq!(offered("=Table1['[N|"), ["[Net] #1"]);
        assert_eq!(offered("=Table1[#|"), ["#All", "#Data", "#Headers"]);
        assert_eq!(offered("=Tasks[|"), ["Done", "#All", "#Data", "#Headers"]);
        // Only columns: after `@`, and at the end of a range of columns.
        for columns_only in [
            "=Table1[@|",
            "=Table1[@[|",
            "=Table1[[Qty]:[|",
            "=Table1[['[Net'] '#1]:[|",
            "=Table1[['#1]:[|",
            "=Table1[['[#1]:[|",
            "=Table1[[#Headers],[Qty]:[|",
        ] {
            assert_eq!(offered(columns_only), all[..3], "{columns_only}");
        }
        assert_eq!(offered("=SUM(Table1[|)+Table1[Qty]"), all);
        // Not inside a finished name, nor after two columns.
        for nothing in ["=Table1[Unit| Price]", "=Table1[| Price]", "=Table1[Qt| ]", "=Table1[[Qty]:[Unit Price],[|", "=Table1[[Qty],[|"] {
            assert_eq!(offered(nothing), [""; 0], "{nothing}");
        }
        for nothing in
            ["=Table1[Qty|", "=Table1[qty|", "=Table1[Am|", "=Other[|", "=Table1[[Qty],|", "=Table1[Q|ty]", "=\"Table1[|", "=[|", "=Sheet1!Table1[|"]
        {
            assert_eq!(offered(nothing), [""; 0], "{nothing}");
        }
    }

    #[test]
    fn only_a_function_counts_as_written_without_its_parenthesis() {
        let mut s = session();
        s.run("cell.set", json!({"cell": "L1", "input": "Qty("})).unwrap();
        s.run("insert.table", json!({"range": "L1:L2", "name": "Odd", "header": true})).unwrap();
        let functions = functions();
        let source =
            Source { functions: &functions, workbook: s.active().map(|d| &*d.wb), sheet: 0, cell: CellRef::new(9, 9), locale: FormulaLocale::En };
        let count = |typed: &str| suggestions(typed, "", source).len();
        assert_eq!((count("=Odd[Qty"), count("=Odd[Qty("), count("=TANH")), (1, 0, 0));
    }

    #[test]
    fn a_reference_without_a_table_name_means_the_table_of_the_cell() {
        assert_eq!(offered_in("=[@|", CellRef::new(1, 2), FormulaLocale::En), ["Qty", "Unit Price", "[Net] #1"]);
        assert_eq!(offered_in("=[@|", CellRef::new(1, 5), FormulaLocale::En), ["Done"]);
    }

    #[test]
    fn items_follow_the_formula_language_and_the_table() {
        let items: Vec<String> = offered_in("=Table1[#|", CellRef::new(9, 9), FormulaLocale::Pl);
        assert_eq!(items, ["#Wszystko", "#Dane", "#Nagłówki"]);
        let mut session = session();
        session.run("table.totalRow", json!({"table": "Table1", "on": true})).unwrap();
        let table = find_table(
            "Table1",
            Source { functions: &[], workbook: session.active().map(|d| &*d.wb), sheet: 0, cell: CellRef::new(0, 0), locale: FormulaLocale::En },
        );
        let parts = table_parts(table.unwrap(), Place::Alone, true, "#t", FormulaLocale::En);
        assert_eq!(parts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["#Totals"]);
    }

    /// Every column name, at every place, reads back as that column in each formula language.
    #[test]
    fn an_inserted_column_name_reads_back_as_the_column() {
        let names = [
            "Qty",
            "Unit Price",
            "[Net] #1",
            "it's",
            "a,b",
            "a;b",
            "a:b",
            " edge ",
            "Qty\n",
            "\tQty",
            "\u{a0}Qty",
            "@home",
            "[x];y",
            "a;[b",
            "#All",
            "Σ",
            "a\nb",
            "a!b",
            "]",
            "'",
        ];
        let places = [(Place::Alone, "=T[", "]"), (Place::ThisRow, "=T[@", "]"), (Place::Bracketed, "=T[[#Headers],[", "]]")];
        for locale in [FormulaLocale::En, FormulaLocale::Es, FormulaLocale::Pl] {
            let headers = if locale == FormulaLocale::Pl { "=T[[#Nagłówki];[" } else { "=T[[#Headers],[" };
            for name in names {
                for (place, open, close) in places {
                    let open = if place == Place::Bracketed { headers } else { open };
                    let formula = format!("{open}{}{close}", column_text(name, place, locale));
                    let parsed = gridcraft_engine::formula::parse_input(&formula, locale, |_| true);
                    let Ok(gridcraft_engine::formula::Expr::Struct(reference)) = &parsed else { panic!("{locale:?} {formula}: {parsed:?}") };
                    assert_eq!(reference.col_start.as_deref(), Some(name), "{locale:?} {formula}");
                    assert_eq!(reference.specifiers.is_empty(), place == Place::Alone, "{locale:?} {formula}");
                }
            }
        }
    }
}
