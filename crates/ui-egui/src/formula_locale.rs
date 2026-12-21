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
        let stored_alias = wb
            .sheet(sheet)
            .and_then(|sh| sh.cell(cell))
            .and_then(|c| c.formula.as_ref())
            .map(|f| {
                if locale == FormulaLocale::En {
                    return 0u8;
                }
                formula::parse(&f.text).ok().map(|expr| formula::expr_holds_unbound_boolean_alias(&expr, locale, known)).unwrap_or(0)
            })
            .unwrap_or(0);
        // Only an edit that would fold an alias the stored formula also references is the
        // conflict: replacing a stored `=ИСТИНА+1` with a different boolean spelling
        // (`=ЛОЖЬ+2`) is a fresh reference, while an edit keeping `ИСТИНА` (even alongside a new
        // `ЛОЖЬ`, `=ЛОЖЬ+ИСТИНА+2`) still folds the stored reference.
        if stored_alias & formula::folds_unbound_boolean_alias(body, locale, known) != 0 {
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

/// Presents a failed localized formula entry without exposing parser token internals.
/// The input is the exact text held by the editor, and parse positions are relative to the
/// formula body (after `=` when present).
pub(crate) fn entry_error(text: &str, error: &ParseError, locale: FormulaLocale, language: Language) -> String {
    if locale == FormulaLocale::En {
        return error.to_string();
    }

    // The boolean-fold conflict is a specific actionable reason, not a syntax problem: surface it
    // directly (telling the user to define or rename the name) instead of the generic
    // near-character warning, which stays open on a syntactically valid edit.
    if error.msg == BOOLEAN_CONFLICT_MSG {
        return language
            .tr("A name in this formula reads as TRUE or FALSE in this language. Define it or spell the formula differently.")
            .to_string();
    }

    let body = text.strip_prefix('=').unwrap_or(text);
    let pos = error.pos.min(body.len());
    let separator_position = unexpected_function_argument_start(body, pos, error, locale);
    let display_pos = separator_position.unwrap_or(pos);
    let prefix_chars = body.get(..display_pos).map_or(0, |prefix| prefix.chars().count());
    let equals = if text.starts_with('=') { 1 } else { 0 };
    let char_position = prefix_chars + equals + 1;
    let position = char_position.to_string();

    // The parser uses a comma in its canonical grammar. Only replace that expectation with the
    // active locale's function separator when this is the specific function-argument error;
    // unrelated parse errors must not suggest a delimiter change.
    let template = if separator_position.is_some() && !text.contains(locale.list_separator()) {
        "There's a problem with this formula: “{formula}”. At character {position}, use “{separator}” between function arguments."
    } else {
        "There's a problem with this formula: “{formula}”. Check the formula near character {position}."
    };
    let separator = locale.list_separator().to_string();
    language.tr_fill(template, &[("formula", text), ("position", &position), ("separator", &separator)])
}

/// Finds the comma-led number token consumed before the parser reports an argument error. Return
/// its source start so the diagnostic can point to the actual rejected separator.
fn unexpected_function_argument_start(body: &str, pos: usize, error: &ParseError, locale: FormulaLocale) -> Option<usize> {
    if locale.decimal_separator() == locale.list_separator() {
        return None;
    }
    let found = error.msg.strip_prefix("expected `,` or `)`, found ")?;
    let tokens = formula::lexer::tokenize_locale(body, locale).ok()?;
    let current = tokens.iter().position(|token| token.start == pos)?;
    let offending = tokens[..current].iter().rev().find(|token| !matches!(token.tok, formula::lexer::Tok::Space))?;
    (matches!(offending.tok, formula::lexer::Tok::Number(_))
        && format!("{:?}", offending.tok) == found
        && body.get(offending.start..offending.end).is_some_and(|source| source.starts_with(locale.decimal_separator())))
    .then_some(offending.start)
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

    #[test]
    fn localized_formula_errors_quote_typed_input_and_use_the_active_separator() {
        let formula = "=SUMA(1,2,3)";
        let workbook = Workbook::new();
        let cell = CellRef::parse("A1").unwrap();
        let error = canonical(formula, FormulaLocale::Es, &workbook, 0, cell).unwrap_err();
        let spanish = entry_error(formula, &error, FormulaLocale::Es, Language::Es);
        assert!(spanish.starts_with("Hay un problema con esta fórmula:"), "{spanish}");
        assert!(spanish.contains("“=SUMA(1,2,3)”"), "{spanish}");
        assert!(spanish.contains("“;” entre los argumentos de función"), "{spanish}");
        assert!(spanish.contains("carácter 10"), "the hint points to the rejected comma: {spanish}");
        assert!(!spanish.contains("Number("), "{spanish}");

        let spaced = "=SUMA(1,2,3 )";
        let spaced_error = canonical(spaced, FormulaLocale::Es, &workbook, 0, cell).unwrap_err();
        let spaced_message = entry_error(spaced, &spaced_error, FormulaLocale::Es, Language::Es);
        assert!(spaced_message.contains("“;” entre los argumentos de función"), "{spaced_message}");
        assert!(spaced_message.contains("carácter 10"), "whitespace before `)` does not move the hint: {spaced_message}");

        let polish_error = canonical(formula, FormulaLocale::Pl, &workbook, 0, cell).unwrap_err();
        let polish = entry_error(formula, &polish_error, FormulaLocale::Pl, Language::Pl);
        assert!(polish.starts_with("Wystąpił problem z tą formułą:"), "{polish}");
        assert!(polish.contains("“=SUMA(1,2,3)”"), "{polish}");
        assert!(polish.contains("“;” między argumentami funkcji"), "{polish}");
        assert!(!polish.contains("Number("), "{polish}");
    }

    #[test]
    fn localized_formula_errors_do_not_recommend_a_separator_for_other_parse_errors() {
        let error = ParseError { msg: "unexpected end of formula".into(), pos: 5 };
        let message = entry_error("=SUMA(", &error, FormulaLocale::Es, Language::Es);
        assert!(message.contains("cerca del carácter"), "{message}");
        assert!(!message.contains("entre los argumentos"), "{message}");

        let message = entry_error("=SUMA(", &error, FormulaLocale::Pl, Language::Pl);
        assert!(message.starts_with("Wystąpił problem z tą formułą:"), "{message}");
        assert!(message.contains("Sprawdź tę formułę w pobliżu znaku"), "{message}");

        // A formula that already uses the localized separator may have a different syntax error
        // (for example, a decimal mark); do not tell the user to replace it.
        let error = ParseError { msg: "expected `,` or `)`, found Word(\".5\")".into(), pos: 8 };
        let message = entry_error("=SUMA(1.5;2)", &error, FormulaLocale::Es, Language::Es);
        assert!(message.contains("“=SUMA(1.5;2)”"), "{message}");
        assert!(!message.contains("entre los argumentos"), "{message}");

        // A decimal-dot error with no semicolon must not be diagnosed as an argument separator.
        let workbook = Workbook::new();
        let cell = CellRef::parse("A1").unwrap();
        let decimal = "=SUMA(1.5)";
        let error = canonical(decimal, FormulaLocale::Es, &workbook, 0, cell).unwrap_err();
        let message = entry_error(decimal, &error, FormulaLocale::Es, Language::Es);
        assert!(message.contains("“=SUMA(1.5)”"), "{message}");
        assert!(!message.contains("entre los argumentos"), "{message}");
        assert_eq!(entry_error("=SUM(1,2)", &error, FormulaLocale::En, Language::En), error.to_string());
    }

    #[test]
    fn localized_formula_error_uses_effective_candidate_and_its_character_position() {
        let retained_draft = "=SUMA(1,";
        let effective_candidate = "=SUMA(1,2,3)";
        let error = ParseError { msg: "expected `,` or `)`, found Number(0.3)".into(), pos: 7 };

        let message = entry_error(effective_candidate, &error, FormulaLocale::Es, Language::Es);
        assert!(message.contains("“=SUMA(1,2,3)”"), "{message}");
        assert!(!message.contains(&format!("“{retained_draft}”")), "{message}");
        assert!(message.contains("carácter 9"), "{message}");
        assert_eq!(retained_draft, "=SUMA(1,", "formatting an effective candidate does not mutate the editor draft");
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
        // Only a fold of the *same* stored alias is the conflict: replacing the stored `=ИСТИНА+1`
        // with the other boolean spelling (`=ЛОЖЬ+2`) is a fresh reference, not a fold of `ИСТИНА`.
        let other = canonical("=ЛОЖЬ+2", FormulaLocale::Ru, &wb, 0, at);
        assert_eq!(other.ok().as_deref(), Some("=FALSE+2"));
        // But an edit that keeps the stored alias while adding the other (`=ЛОЖЬ+ИСТИНА+2`) still
        // folds the stored reference, so it is refused rather than committing `=FALSE+TRUE+2`.
        let mixed = canonical("=ЛОЖЬ+ИСТИНА+2", FormulaLocale::Ru, &wb, 0, at);
        assert_eq!(mixed.err().map(|e| e.msg), Some(BOOLEAN_CONFLICT_MSG.to_string()));
        // A stored `=ИСТИНА+TRUE` distinguishes the unbound name from the literal: replacing the
        // *name* and leaving the *literal* (`=1+TRUE`) is safe and committed; keeping the name
        // unchanged is still the conflict.
        let mut wb2 = Workbook::new();
        wb2.sheets.push(std::sync::Arc::new(Sheet::new("Sheet1")));
        let mut s2 = Sheet::new("Sheet1");
        s2.set_cell(at, Cell::formula(Formula::new("=ИСТИНА+TRUE")));
        wb2.sheets[0] = std::sync::Arc::new(s2);
        let safe = canonical("=1+TRUE", FormulaLocale::Ru, &wb2, 0, at);
        assert_eq!(safe.ok().as_deref(), Some("=1+TRUE"));
        let kept = canonical("=ИСТИНА+TRUE", FormulaLocale::Ru, &wb2, 0, at);
        assert_eq!(kept.err().map(|e| e.msg), Some(BOOLEAN_CONFLICT_MSG.to_string()));
        // The workbook defining the name keeps the spelling a safe reference.
        let mut wb_defined = wb.clone();
        wb_defined.names.push(DefinedName { name: "ИСТИНА".into(), scope: None, formula: "1".into(), comment: String::new(), hidden: false });
        assert_eq!(canonical("=ИСТИНА+2", FormulaLocale::Ru, &wb_defined, 0, at).ok().as_deref(), Some("=ИСТИНА+2"));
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
        let mut wb_defined = wb.clone();
        wb_defined.names.push(DefinedName { name: "ИСТИНА".into(), scope: None, formula: "1".into(), comment: String::new(), hidden: false });
        assert_eq!(canonical("=LET(x;ИСТИНА;x+2)", FormulaLocale::Ru, &wb_defined, 0, at).ok().as_deref(), Some("=LET(x,ИСТИНА,x+2)"));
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

    #[test]
    fn entry_error_surfaces_the_boolean_name_conflict() {
        // The fold-conflict edit is refused for a specific reason (the name reads as TRUE/FALSE in
        // the locale); the helper reports that explanation in the active language instead of a
        // generic near-character syntax warning, which would stay open on valid syntax.
        let conflict = ParseError { msg: BOOLEAN_CONFLICT_MSG.into(), pos: 1 };
        let ru = entry_error("=ИСТИНА+2", &conflict, FormulaLocale::Ru, Language::Ru);
        assert!(ru.contains("ИСТИНА") && ru.contains("ЛОЖЬ"), "{ru}");
        assert!(ru.to_lowercase().contains("определите"), "{ru}");
        assert!(!ru.contains("проверьте формулу"), "{ru}");
        // English keeps the raw parse error.
        assert_eq!(entry_error("=ИСТИНА+2", &conflict, FormulaLocale::En, Language::En), conflict.to_string());
        // Ordinary parse errors keep the general near-character formatting.
        let syntax = ParseError { msg: "unexpected end of formula".into(), pos: 6 };
        let ru_syntax = entry_error("=ИСТИНА+", &syntax, FormulaLocale::Ru, Language::Ru);
        assert!(ru_syntax.contains("проверьте формулу"), "{ru_syntax}");
    }
}
