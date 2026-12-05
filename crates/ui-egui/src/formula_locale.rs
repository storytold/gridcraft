//! UI formula syntax boundary. Engine commands, control/API callers and XLSX keep English.
use crate::i18n::Language;
use gridcraft_engine::formula::{self, FormulaLocale, ParseError};
use gridcraft_engine::model::Workbook;

/// The error an edit that would fold a stored boolean-spelled name into a literal reports. Kept
/// a single string so the leading-sign path can recognise and propagate it instead of turning a
/// genuine formula edit into text on a generic failure.
const BOOLEAN_CONFLICT_MSG: &str = "a name spelled as this locale's boolean is not bound; define the name or spell it differently";

pub(crate) fn canonical(
    text: &str,
    locale: FormulaLocale,
    wb: &Workbook,
    sheet: usize,
    cell: gridcraft_engine::core::CellRef,
) -> Result<String, ParseError> {
    // The editor hid the `_xludf.` prefixes of this cell's formula; confirming it unchanged keeps
    // the user-defined calls instead of binding them to the built-ins of the same name.
    if let Some(stored) = wb.sheet(sheet).and_then(|sh| sh.cell(cell)).filter(|c| c.formula.is_some()).map(|c| c.input_text())
        && has_udf_prefix(&stored)
        && text == display(&stored, locale, wb, sheet)
    {
        return Ok(stored);
    }
    if locale == FormulaLocale::En || wb.sheet(sheet).is_some_and(|sh| wb.styles.get(sh.style_id(cell)).num_fmt.as_str() == "@") {
        return Ok(text.to_string());
    }
    let body = text;
    // Decimal-comma number entry follows the same preference, without rewriting text or dates.
    let normalized = body.trim().replace(locale.decimal_separator(), ".");
    let number = normalized.strip_suffix('%').unwrap_or(&normalized);
    let is_number = number.parse::<f64>().is_ok_and(f64::is_finite);
    // Same formula detection as the engine's `input_to_cell` (no trimming: " =1" is text): a `+`
    // or `-` entry is a formula when it reads as one and text when it doesn't, and a signed number
    // in this locale (`-1,5`) is a number. The apostrophe keeps the engine from reading such text
    // again in English syntax.
    if !body.starts_with('=') && !is_number && gridcraft_engine::core::parse::starts_formula(body) {
        return match canonical(&format!("={body}"), locale, wb, sheet, cell) {
            // The stored cell references a name spelled as this locale's boolean and this
            // leading-sign entry would fold it into a literal: refuse the edit exactly as the
            // `=` path does, instead of hurrying it to text.
            Err(e) if e.msg == BOOLEAN_CONFLICT_MSG => Err(e),
            // An entry that only reads as a formula but does not parse (e.g. `--`) is text.
            other => Ok(other.unwrap_or_else(|_| format!("'{body}"))),
        };
    }
    if body.starts_with('=') {
        let known = |name: &str| wb.name(name, sheet).is_some() || wb.table(name).is_some();
        // A file can store a name spelled as this locale's boolean (ИСТИНА in Russian):
        // `parse` keeps the word as a name and `display` shows that spelling, so editing
        // the cell re-submits a word `parse_input` reads as the literal, silently turning
        // the reference into a boolean.
        // Only an edit of a stored alias-spelled name reference is the conflict: a boolean
        // freshly typed into an empty cell is honest local input, and a name the workbook
        // defines (or a LET/LAMBDA parameter binds) keeps its spelling through `parse_input`.
        // The stored formula is canonical — its argument commas hold in every locale — so it is
        // parsed here rather than read through the locale lexer, and the renamed entry is the
        // word `parse_input` would fold.
        let stored_conflict = wb.sheet(sheet).and_then(|sh| sh.cell(cell)).and_then(|c| c.formula.as_ref()).is_some_and(|f| {
            locale != FormulaLocale::En
                && formula::parse(&f.text).ok().is_some_and(|expr| formula::expr_holds_unbound_boolean_alias(&expr, locale, known))
        });
        if stored_conflict && formula::folds_unbound_boolean_alias(body, locale, known) {
            return Err(formula::ParseError { msg: BOOLEAN_CONFLICT_MSG.into(), pos: 1 });
        }

        // Match the engine's existing convenience for missing closing parentheses.
        let expr = formula::parse_closing_parens(body, |text| formula::parse_input(text, locale, known));
        return Ok(format!("={}", formula::print(&expr?)));
    }
    if is_number {
        return Ok(normalized);
    }
    Ok(text.to_string())
}

pub(crate) fn display(text: &str, locale: FormulaLocale, wb: &Workbook, sheet: usize) -> String {
    // English (and every language without a formula table) shows the stored text, `_xludf.`
    // prefixes aside, and skips a parse per frame.
    if locale == FormulaLocale::En {
        return hide_udf_prefix(text, locale);
    }
    let Some(body) = text.strip_prefix('=') else { return text.to_string() };
    let shown = formula::parse(body)
        .and_then(|expr| formula::print_input(&expr, locale, |name| wb.name(name, sheet).is_some() || wb.table(name).is_some()))
        .map(|body| format!("={body}"))
        .unwrap_or_else(|_| text.to_string());
    hide_udf_prefix(&shown, locale)
}

const UDF_PREFIX: &str = "_xludf.";

fn has_udf_prefix(text: &str) -> bool {
    text.to_ascii_lowercase().contains(UDF_PREFIX)
}

/// Excel shows a user-defined call such as `_xludf.EOMONTH()` as `=EOMONTH()`. Only function
/// names lose the prefix: text literals and names keep it.
fn hide_udf_prefix(text: &str, locale: FormulaLocale) -> String {
    let Some(body) = text.strip_prefix('=').filter(|b| has_udf_prefix(b)) else { return text.to_string() };
    let Ok(tokens) = formula::lexer::tokenize_locale(body, locale) else { return text.to_string() };
    let mut out = String::from("=");
    let mut from = 0;
    for t in tokens {
        if matches!(t.tok, formula::lexer::Tok::Func(_))
            && body.get(t.start..t.start + UDF_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(UDF_PREFIX))
        {
            out.push_str(body.get(from..t.start).unwrap_or(""));
            from = t.start + UDF_PREFIX.len();
        }
    }
    out.push_str(body.get(from..).unwrap_or(""));
    out
}

/// A function's argument hint. The name and separators follow the formula syntax; the argument
/// names follow the interface language, all of them or none, so a hint never mixes two languages.
pub(crate) fn signature(name: &str, locale: FormulaLocale, language: Language) -> Option<String> {
    let english = crate::formula_bar::function_signature(locale.canonical_name(name))?;
    let Some((head, args)) = split_signature(&english) else { return Some(english) };
    let separator = format!("{} ", locale.list_separator());
    let args = match args.iter().map(|arg| translate_argument(arg, language)).collect::<Option<Vec<_>>>() {
        Some(translated) => translated.join(&separator),
        None => args.join(&separator),
    };
    Some(format!("{}({args})", locale.function_name(head)))
}

/// A function's description in the interface language (English while untranslated).
pub(crate) fn description(name: &str, locale: FormulaLocale, language: Language) -> Option<String> {
    let english = crate::formula_bar::function_description(locale.canonical_name(name))?;
    Some(language.function_description(&english).map_or(english, str::to_string))
}

/// `SUM(number1, [number2], ...)` -> `SUM` and its arguments as written.
fn split_signature(signature: &str) -> Option<(&str, Vec<&str>)> {
    let (head, rest) = signature.split_once('(')?;
    let inner = rest.strip_suffix(')')?;
    Some((head, if inner.is_empty() { Vec::new() } else { inner.split(", ").collect() }))
}

/// `[number2]` -> `number`. A bracket can open or close on its own (SWITCH's
/// `[default_or_value2, result2]`, LAMBDA's `[parameter1, ...]`).
fn argument_name(arg: &str) -> &str {
    let arg = arg.strip_prefix('[').unwrap_or(arg);
    let arg = arg.strip_suffix(']').unwrap_or(arg);
    arg.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// `[number2]` -> `[número2]`: brackets, index and `...` stay.
fn translate_argument(arg: &str, language: Language) -> Option<String> {
    let name = argument_name(arg);
    if name == "..." {
        return Some(arg.to_string());
    }
    // `arg` is `[`? + `name` + index + `]`?, so the first match is the name itself.
    Some(arg.replacen(name, language.function_argument(name)?, 1))
}

/// Avoid suggesting an alias that would call a workbook/table name instead of the function.
pub(crate) fn completion_name<'a>(name: &'a str, locale: FormulaLocale, wb: &Workbook, sheet: usize) -> &'a str {
    let alias = locale.function_name(name);
    if wb.name(alias, sheet).is_some() || wb.table(alias).is_some() { name } else { alias }
}

/// Engine-generated edit templates use canonical syntax. The only incomplete template is
/// the bare function opening emitted by Insert Function; typed user input never enters here.
pub(crate) fn display_template(text: &str, locale: FormulaLocale, wb: &Workbook, sheet: usize) -> String {
    if let Some(name) = text.strip_prefix('=').and_then(|s| s.strip_suffix('('))
        && !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    {
        return format!("={}(", completion_name(name, locale, wb, sheet));
    }
    display(text, locale, wb, sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::core::CellRef;

    /// The hint for `name`, empty when there is none.
    fn sig(name: &str, locale: FormulaLocale, language: Language) -> String {
        signature(name, locale, language).unwrap_or_default()
    }

    /// Hints keep the formula syntax's name and separators and translate the argument names
    /// only when the interface language has them all.
    #[test]
    fn function_help_follows_the_interface_language_and_the_formula_syntax() {
        use FormulaLocale::{En, Es};
        // Spanish help over English formulas: the name and `,` stay as typed; brackets, indexes
        // and `...` survive.
        assert_eq!(sig("IF", En, Language::Es), "IF(prueba_lógica, [valor_si_verdadero], [valor_si_falso])");
        assert_eq!(sig("SUM", En, Language::Es), "SUM(número1, [número2], ...)");
        assert_eq!(description("IF", En, Language::Es).as_deref(), Some("Devuelve un valor según una condición."));
        // Portuguese help, including brackets that open and close on different arguments.
        assert_eq!(sig("IF", En, Language::PtBr), "IF(teste_lógico, [valor_se_verdadeiro], [valor_se_falso])");
        assert_eq!(description("IF", En, Language::PtBr).as_deref(), Some("Retorna um valor quando uma condição é TRUE e outro quando é FALSE."));
        assert_eq!(sig("SWITCH", En, Language::PtBr), "SWITCH(expressão, valor1, resultado1, [padrão_ou_valor2, resultado2], ...)");
        assert_eq!(sig("LAMBDA", En, Language::PtBr), "LAMBDA([parâmetro1, ...], cálculo)");
        // Spanish names and separators, from a localized name.
        assert_eq!(sig("suma", Es, Language::Es), "SUMA(número1; [número2]; ...)");
        assert_eq!(description("SUMA", Es, Language::Es).as_deref(), Some("Suma los números."));
        // An argument list Spanish covers only in part stays English instead of mixing (the name
        // is whatever the Spanish formula table calls SUMIFS).
        let sumifs = sig("SUMIFS", Es, Language::Es);
        assert!(sumifs.ends_with("(sum_range; criteria_range1; criteria1; ...)"), "{sumifs}");
        assert_eq!(description("SUMIFS", Es, Language::Es).as_deref(), Some("Adds the cells that meet every condition."));
        assert_eq!(sig("IF", En, Language::En), "IF(logical_test, [value_if_true], [value_if_false])");
    }

    /// A stored unbound alias spelled as the locale’s boolean refuses the commit; a bound
    /// name, a `LET` parameter and a freshly typed boolean all still commit.
    #[test]
    fn editing_refuses_to_turn_an_unbound_boolean_spelling_into_a_literal() {
        use gridcraft_engine::model::{Cell, DefinedName, Formula, Sheet};
        let at = CellRef::parse("A1").unwrap();
        let mut wb = Workbook::new();
        wb.sheets.push(std::sync::Arc::new(Sheet::new("Sheet1")));
        let mut sheet = Sheet::new("Sheet1");
        sheet.set_cell(at, Cell::formula(Formula::new("=ИСТИНА+1")));
        wb.sheets[0] = std::sync::Arc::new(sheet);
        // Editing the displayed `=ИСТИНА+1 must not commit =TRUE+2.
        let edited = canonical("=ИСТИНА+2", FormulaLocale::Ru, &wb, 0, at);
        assert!(edited.is_err(), "{edited:?}");
        assert!(edited.unwrap_err().msg.contains("not bound"));
        // A leading-sign entry (Lotus `+`) reads as the same formula and must refuse the fold
        // too, instead of the non-`=` handler hurrying it to the text `'+ИСТИНА+2`.
        let plus = canonical("+ИСТИНА+2", FormulaLocale::Ru, &wb, 0, at);
        assert!(plus.is_err(), "{plus:?}");
        assert!(plus.unwrap_err().msg.contains("not bound"));
        // The workbook defining the name keeps the spelling a safe reference.
        wb.names.push(DefinedName { name: "ИСТИНА".into(), scope: None, formula: "1".into(), comment: String::new(), hidden: false });
        assert_eq!(canonical("=ИСТИНА+2", FormulaLocale::Ru, &wb, 0, at).ok().as_deref(), Some("=ИСТИНА+2"));
        wb.names.clear();
        // A LET parameter bound to the spelling is the language at work, not a conflict.
        assert_eq!(canonical("=LET(ИСТИНА;1;ИСТИНА+2)", FormulaLocale::Ru, &wb, 0, at).ok().as_deref(), Some("=LET(ИСТИНА,1,ИСТИНА+2)"));
        // A call spelled as the alias lexes as a function, not a name, and commits.
        assert!(canonical("=ИСТИНА(2)", FormulaLocale::Ru, &wb, 0, at).is_ok());
        // A boolean freshly typed into an empty cell is honest local input, not a stored
        // reference, so it commits: without the stored alias the conflict never arises.
        let mut empty = Workbook::new();
        empty.sheets.push(std::sync::Arc::new(Sheet::new("Sheet1")));
        assert_eq!(canonical("=ИСТИНА+1", FormulaLocale::Ru, &empty, 0, at).ok().as_deref(), Some("=TRUE+1"));
        // CR: a stored formula keeps canonical commas in every locale, so a LAMBDA stored with
        // `,` separators and an unbound alias body must still refuse an edit that re-submits
        // the alias in Russian `;` separators.
        let mut lambda = Sheet::new("Sheet1");
        lambda.set_cell(at, Cell::formula(Formula::new("=LAMBDA(x,ИСТИНА+1)")));
        wb.sheets[0] = std::sync::Arc::new(lambda);
        let edited = canonical("=LAMBDA(x;ИСТИНА+2)", FormulaLocale::Ru, &wb, 0, at);
        assert!(edited.is_err(), "{edited:?}");
        // A LAMBDA parameter bound to the spelling is the language at work, so the same edit
        // commits when the stored formula binds it rather than referencing it unbound.
        let mut bound = Sheet::new("Sheet1");
        bound.set_cell(at, Cell::formula(Formula::new("=LAMBDA(ИСТИНА,1,ИСТИНА+1)")));
        wb.sheets[0] = std::sync::Arc::new(bound);
        assert_eq!(canonical("=LAMBDA(ИСТИНА;1;ИСТИНА+2)", FormulaLocale::Ru, &wb, 0, at).ok().as_deref(), Some("=LAMBDA(ИСТИНА,1,ИСТИНА+2)"));
        // CR: a bare alias in a stored LET value is an unbound name reference, so an edit that
        // re-submits it in Russian separators refuses rather than committing =LET(x,TRUE,x+2).
        let mut letreflect = Sheet::new("Sheet1");
        letreflect.set_cell(at, Cell::formula(Formula::new("=LET(x,ИСТИНА,x+1)")));
        wb.sheets[0] = std::sync::Arc::new(letreflect);
        let edlet = canonical("=LET(x;ИСТИНА;x+2)", FormulaLocale::Ru, &wb, 0, at);
        assert!(edlet.is_err(), "{edlet:?}");
        // CR: the same edit with the closing parenthesis missing is completed by the commit
        // path, so it must refuse too rather than committing =LET(x,TRUE,x+2).
        let edlet_open = canonical("=LET(x;ИСТИНА;x+2", FormulaLocale::Ru, &wb, 0, at);
        assert!(edlet_open.is_err(), "{edlet_open:?}");
        // The workbook defining the name keeps it a safe reference in a LET value too.
        wb.names.push(DefinedName { name: "ИСТИНА".into(), scope: None, formula: "1".into(), comment: String::new(), hidden: false });
        assert_eq!(canonical("=LET(x;ИСТИНА;x+2)", FormulaLocale::Ru, &wb, 0, at).ok().as_deref(), Some("=LET(x,ИСТИНА,x+2)"));
    }

    #[test]
    fn a_leading_sign_starts_a_formula_in_spanish_too() {
        // #2023: `+5+4` is a formula in every formula language; in Spanish `-1,5` stays the
        // number -1.5 rather than becoming a formula.
        let wb = Workbook::new();
        let at = CellRef::parse("A1").unwrap();
        let entry = |text: &str| canonical(text, FormulaLocale::Es, &wb, 0, at).ok();
        assert_eq!(entry("+5+4").as_deref(), Some("=+5+4"));
        assert_eq!(entry("-5+4").as_deref(), Some("=-5+4"));
        assert_eq!(entry("-SUMA(1;2)").as_deref(), Some("=-SUM(1,2)"));
        assert_eq!(entry("-1,5").as_deref(), Some("-1.5"));
        assert_eq!(entry("+2,5%").as_deref(), Some("+2.5%"));
        assert_eq!(entry("-").as_deref(), Some("-"));
        // An entry that doesn't read as a formula stays text; only `=` entries are refused.
        assert_eq!(entry("--").as_deref(), Some("'--"));
        assert_eq!(entry("+34 612 345 678").as_deref(), Some("'+34 612 345 678"));
        assert_eq!(entry("=--"), None);
    }
}
