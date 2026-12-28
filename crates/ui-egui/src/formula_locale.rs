//! UI formula syntax boundary. Engine commands, control/API callers and XLSX keep English.
use crate::i18n::Language;
use gridcraft_engine::formula::{self, FormulaLocale, ParseError};
use gridcraft_engine::model::Workbook;

pub(crate) fn canonical(
    text: &str,
    locale: FormulaLocale,
    wb: &Workbook,
    sheet: usize,
    cell: gridcraft_engine::core::CellRef,
    numbers: Option<&gridcraft_engine::core::Region>,
) -> Result<String, ParseError> {
    // The editor hid the `_xludf.` prefixes of this cell's formula; confirming it unchanged keeps
    // the user-defined calls instead of binding them to the built-ins of the same name.
    if let Some(stored) = wb.sheet(sheet).and_then(|sh| sh.cell(cell)).filter(|c| c.formula.is_some()).map(|c| c.input_text())
        && has_udf_prefix(&stored)
        && text == display(&stored, locale, wb, sheet)
    {
        return Ok(stored);
    }
    if wb.sheet(sheet).is_some_and(|sh| wb.styles.get(sh.style_id(cell)).num_fmt.as_str() == "@") {
        return Ok(text.to_string());
    }
    if let Some(region) = numbers
        && let Some(canonical) = gridcraft_engine::core::parse::canonical_typed_input(text, wb.date_system, region)
    {
        return Ok(canonical);
    }
    if locale == FormulaLocale::En {
        return Ok(text.to_string());
    }
    let body = text;
    // Decimal-comma number entry follows the same preference, without rewriting text or dates.
    let normalized = body.trim().replace(locale.decimal_separator(), ".");
    let number = normalized.strip_suffix('%').unwrap_or(&normalized);
    let locale_number = number.parse::<f64>().is_ok_and(f64::is_finite);
    // With regional number marks, the formula language's decimal doesn't make a number (`1,5` and
    // `-1,5` both stay text when the region writes `1.5`).
    let is_number = numbers.is_none() && locale_number;
    // Same formula detection as the engine's `input_to_cell` (no trimming: " =1" is text): a `+`
    // or `-` entry is a formula when it reads as one and text when it doesn't, and a signed number
    // in this locale (`-1,5`) is a number. The apostrophe keeps the engine from reading such text
    // again in English syntax.
    if !body.starts_with('=') && !locale_number && gridcraft_engine::core::parse::starts_formula(body) {
        return Ok(canonical(&format!("={body}"), locale, wb, sheet, cell, numbers).unwrap_or_else(|_| format!("'{body}")));
    }
    if body.starts_with('=') {
        let known = |name: &str| wb.name(name, sheet).is_some() || wb.table(name).is_some();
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

    let body = text.strip_prefix('=').unwrap_or(text);
    let localized_diagnostic = matches!(locale, FormulaLocale::Es | FormulaLocale::Pl);
    let reason = localized_diagnostic.then(|| safe_reason(error)).flatten();
    if let Some(reason) = reason.filter(|reason| reason.has_no_reliable_span(error.pos)) {
        let reason = reason.text(language);
        return language.tr_fill("Formula “{formula}” was rejected: {reason}.", &[("formula", text), ("reason", &reason)]);
    }

    // The parser reports body byte offsets, including the exclusive end for incomplete input.
    // Formula-wide guards returned above. A genuine first-byte error points at character 2 after `=`.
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
    let mut message = language.tr_fill(template, &[("formula", text), ("position", &position), ("separator", &separator)]);
    if let Some(reason) = reason {
        let reason = reason.text(language);
        message.push(' ');
        message.push_str(&language.tr_fill("Reason: {reason}.", &[("reason", &reason)]));
    }
    message
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SafeReason {
    FormulaTooLong,
    FormulaTooManyTokens,
    FormulaTooDeep,
    TooManyArguments,
    ArrayRowsDiffer,
    CannotRoundTrip,
    UnexpectedEnd,
}

impl SafeReason {
    fn has_no_reliable_span(self, pos: usize) -> bool {
        match self {
            Self::UnexpectedEnd => false,
            // The final tree-height check reports zero, but the parser can also flag a specific operator.
            Self::FormulaTooDeep => pos == 0,
            _ => true,
        }
    }

    /// Safe English reason text. New keys use the normal English-keyed translation path and
    /// intentionally fall back to English until the shared translation owner adds a translation.
    fn text(self, language: Language) -> String {
        let limit = formula::MAX_FORMULA_LEN.to_string();
        match self {
            Self::FormulaTooLong => language.tr_fill("The formula exceeds the {limit}-character limit", &[("limit", &limit)]),
            Self::FormulaTooManyTokens => language.tr("The formula is too complex to parse").to_string(),
            Self::FormulaTooDeep => language.tr("The formula is nested too deeply").to_string(),
            Self::TooManyArguments => language.tr("The formula has too many arguments").to_string(),
            Self::ArrayRowsDiffer => language.tr("Array rows must have the same length").to_string(),
            Self::CannotRoundTrip => language.tr("The formula cannot be represented without changing its meaning").to_string(),
            Self::UnexpectedEnd => language.tr("The formula ends before the expression is complete").to_string(),
        }
    }
}

/// Only exact, static parser reasons are safe to show. Other parser messages can contain
/// token/debug representations or user-entered text and keep the generic diagnostic.
fn safe_reason(error: &ParseError) -> Option<SafeReason> {
    let char_limit = format!("formula is longer than {} characters", formula::MAX_FORMULA_LEN);
    let token_limit = format!("formula has more than {} tokens", formula::MAX_FORMULA_LEN);
    match error.msg.as_str() {
        message if message == char_limit.as_str() => Some(SafeReason::FormulaTooLong),
        message if message == token_limit.as_str() => Some(SafeReason::FormulaTooManyTokens),
        "formula is nested too deeply" => Some(SafeReason::FormulaTooDeep),
        "too many arguments" => Some(SafeReason::TooManyArguments),
        "array rows must have the same length" => Some(SafeReason::ArrayRowsDiffer),
        "tokens with no formula text that reads back the same" => Some(SafeReason::CannotRoundTrip),
        "unexpected end of formula" => Some(SafeReason::UnexpectedEnd),
        _ => None,
    }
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
        let error = canonical(formula, FormulaLocale::Es, &workbook, 0, cell, None).unwrap_err();
        let spanish = entry_error(formula, &error, FormulaLocale::Es, Language::Es);
        assert!(spanish.starts_with("Hay un problema con esta fórmula:"), "{spanish}");
        assert!(spanish.contains("“=SUMA(1,2,3)”"), "{spanish}");
        assert!(spanish.contains("“;” entre los argumentos de función"), "{spanish}");
        assert!(spanish.contains("carácter 10"), "the hint points to the rejected comma: {spanish}");
        assert!(!spanish.contains("Number("), "{spanish}");

        let spaced = "=SUMA(1,2,3 )";
        let spaced_error = canonical(spaced, FormulaLocale::Es, &workbook, 0, cell, None).unwrap_err();
        let spaced_message = entry_error(spaced, &spaced_error, FormulaLocale::Es, Language::Es);
        assert!(spaced_message.contains("“;” entre los argumentos de función"), "{spaced_message}");
        assert!(spaced_message.contains("carácter 10"), "whitespace before `)` does not move the hint: {spaced_message}");

        let polish_error = canonical(formula, FormulaLocale::Pl, &workbook, 0, cell, None).unwrap_err();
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
        let error = canonical(decimal, FormulaLocale::Es, &workbook, 0, cell, None).unwrap_err();
        let message = entry_error(decimal, &error, FormulaLocale::Es, Language::Es);
        assert!(message.contains("“=SUMA(1.5)”"), "{message}");
        assert!(!message.contains("entre los argumentos"), "{message}");
        assert_eq!(entry_error("=SUM(1,2)", &error, FormulaLocale::En, Language::En), error.to_string());
    }

    #[test]
    fn localized_formula_guard_reasons_are_safe_and_omit_unreliable_spans() {
        let workbook = Workbook::new();
        let cell = CellRef::parse("A1").unwrap();
        let too_long = format!("={}", "1".repeat(formula::MAX_FORMULA_LEN + 1));
        // Each postfix chain fits separately, but the combined tree exceeds the wrapper limit.
        let too_deep = format!("=(1{}){}", "%".repeat(200), "%".repeat(60));
        let too_many_arguments = format!("=SUMA({})", vec!["1"; 256].join(";"));
        let mismatched_array_rows = "={1;2\\3}";

        for (locale, language) in [(FormulaLocale::Es, Language::Es), (FormulaLocale::Pl, Language::Pl)] {
            let assert_rejection = |message: &str, text: &str, reason: &str| {
                assert!(message.contains(reason), "{message}");
                let fields = [("formula", text), ("reason", reason)];
                assert_eq!(message, language.tr_fill("Formula “{formula}” was rejected: {reason}.", &fields));
            };
            let too_long_error = canonical(&too_long, locale, &workbook, 0, cell, None).unwrap_err();
            assert_eq!(too_long_error.pos, 0);
            let message = entry_error(&too_long, &too_long_error, locale, language);
            let limit = formula::MAX_FORMULA_LEN.to_string();
            let reason = language.tr_fill("The formula exceeds the {limit}-character limit", &[("limit", &limit)]);
            assert_rejection(&message, &too_long, &reason);

            let too_deep_error = canonical(&too_deep, locale, &workbook, 0, cell, None).unwrap_err();
            assert_eq!(too_deep_error.msg, "formula is nested too deeply");
            assert_eq!(too_deep_error.pos, 0);
            let message = entry_error(&too_deep, &too_deep_error, locale, language);
            assert_rejection(&message, &too_deep, language.tr("The formula is nested too deeply"));

            let too_many_error = formula::parse_input(&too_many_arguments, locale, |_| false).unwrap_err();
            assert_eq!(too_many_error.msg, "too many arguments");
            let message = entry_error(&too_many_arguments, &too_many_error, locale, language);
            assert_rejection(&message, &too_many_arguments, language.tr("The formula has too many arguments"));

            let array_error = formula::parse_input(mismatched_array_rows, locale, |_| false).unwrap_err();
            assert_eq!(array_error.msg, "array rows must have the same length");
            let message = entry_error(mismatched_array_rows, &array_error, locale, language);
            assert_rejection(&message, mismatched_array_rows, language.tr("Array rows must have the same length"));
        }
    }

    #[test]
    fn localized_first_character_and_end_of_input_positions_are_distinct() {
        let workbook = Workbook::new();
        let cell = CellRef::parse("A1").unwrap();
        for (locale, language, position_word) in [(FormulaLocale::Es, Language::Es, "carácter"), (FormulaLocale::Pl, Language::Pl, "znaku")] {
            // The unknown character occurs at byte zero or after a two-byte letter.
            for (text, byte, character) in [("=~", 0, 2), ("=é~", 2, 3)] {
                let error = canonical(text, locale, &workbook, 0, cell, None).unwrap_err();
                assert_eq!(error.msg, "unexpected character `~`");
                assert_eq!(error.pos, byte, "{text}");
                let message = entry_error(text, &error, locale, language);
                assert!(message.contains(&format!("{position_word} {character}")), "{message}");
                assert!(!message.contains("unexpected character"), "{message}");
            }

            // The 256th postfix operator exceeds the limit while parsing, before the final tree check.
            for (operand, byte, character) in [("1", 256, 258), ("\"é\"", 259, 260)] {
                let text = format!("={operand}{}", "%".repeat(257));
                let error = canonical(&text, locale, &workbook, 0, cell, None).unwrap_err();
                assert_eq!(error.msg, "formula is nested too deeply");
                assert_eq!(error.pos, byte, "{text}");
                let message = entry_error(&text, &error, locale, language);
                assert!(message.contains(&format!("{position_word} {character}")), "{message}");
                let reason = language.tr("The formula is nested too deeply");
                assert!(message.contains(reason), "{message}");
                let suffix = language.tr_fill("Reason: {reason}.", &[("reason", reason)]);
                assert!(message.ends_with(&suffix), "{message}");
            }

            // Array delimiter errors have their own message and still point past the last character.
            for (text, byte, character) in [("={1;2", 4, 6), ("={\"é\";2", 7, 8)] {
                let error = canonical(text, locale, &workbook, 0, cell, None).unwrap_err();
                assert_eq!(error.msg, "expected `,`, `;` or `}`, found end of formula");
                assert_eq!(error.pos, byte, "{text}");
                let message = entry_error(text, &error, locale, language);
                assert!(message.contains(&format!("{position_word} {character}")), "{message}");
                assert!(!message.contains("end of formula"), "{message}");
            }

            for text in ["=1+", "=é+"] {
                let error = canonical(text, locale, &workbook, 0, cell, None).unwrap_err();
                assert_eq!(error.msg, "unexpected end of formula");
                assert_eq!(error.pos, text.len() - 1, "{text}");
                let message = entry_error(text, &error, locale, language);
                assert!(message.contains(&format!("{position_word} 4")), "{message}");
                let reason = language.tr("The formula ends before the expression is complete");
                assert!(message.contains(reason), "{message}");
                let suffix = language.tr_fill("Reason: {reason}.", &[("reason", reason)]);
                assert!(message.ends_with(&suffix), "{message}");
                assert!(!message.contains("unexpected end of formula"), "{message}");
            }
        }
    }

    #[test]
    fn localized_formula_errors_keep_unicode_character_positions_and_hide_token_details() {
        let error = ParseError { msg: "unexpected Word(\"private\")".into(), pos: 2 };
        let text = "=é+";
        let spanish = entry_error(text, &error, FormulaLocale::Es, Language::Es);
        assert!(spanish.contains("carácter 3"), "{spanish}");
        assert!(!spanish.contains("Word("), "{spanish}");
        assert!(!spanish.contains("private"), "{spanish}");

        let polish = entry_error(text, &error, FormulaLocale::Pl, Language::Pl);
        assert!(polish.contains("znaku 3"), "{polish}");
        assert!(!polish.contains("Word("), "{polish}");
        assert!(!polish.contains("private"), "{polish}");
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

    #[test]
    fn a_leading_sign_starts_a_formula_in_spanish_too() {
        // #2023: `+5+4` is a formula in every formula language; in Spanish `-1,5` stays the
        // number -1.5 rather than becoming a formula.
        let wb = Workbook::new();
        let at = CellRef::parse("A1").unwrap();
        let entry = |text: &str| canonical(text, FormulaLocale::Es, &wb, 0, at, None).ok();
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
