//! Localized aliases accepted at user-entry boundaries; file syntax stays English.

use gridcraft_core::CellError;
use std::collections::HashMap;
use std::sync::OnceLock;

mod de;
mod en;
mod es;
mod fr;
mod it;
mod pl;
mod pt;
mod ru;
mod tr;

use crate::{Expr, ParseError, parser};

/// Formula-entry syntax selected by the interface language. Other interface languages
/// currently use the canonical English function table until a translation table is supplied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormulaLocale {
    #[default]
    En,
    De,
    Es,
    Pl,
    Fr,
    It,
    PtBr,
    Ru,
    Tr,
}

/// Per-locale data consumed by one parser/printer and one UI boundary.
struct LocaleData {
    functions: &'static [(&'static str, &'static str)],
    errors: &'static [(CellError, &'static str)],
    separators: Separators,
    table_items: Option<[&'static str; 5]>,
    fold_alias: fn(&str) -> String,
    aliases: OnceLock<HashMap<String, &'static str>>,
}

#[derive(Clone, Copy)]
struct Separators {
    decimal: char,
    list: char,
    array_column: char,
    array_row: char,
}

const ENGLISH_SEPARATORS: Separators = Separators { decimal: '.', list: ',', array_column: ',', array_row: ';' };
const COMMA_DECIMAL_SEPARATORS: Separators = Separators { decimal: ',', list: ';', array_column: '\\', array_row: ';' };

/// Preserve a token until alias lookup if canonical ASCII casing changes its locale identity.
fn normalize_function_case(name: &str, fold: fn(&str) -> String) -> String {
    let upper = name.to_ascii_uppercase();
    if upper == name || fold(name) == fold(&upper) { parser::normalize_function_name(name) } else { name.to_string() }
}

impl FormulaLocale {
    /// Returns the static syntax tables and alias cache for this formula locale.
    fn data(self) -> &'static LocaleData {
        match self {
            Self::En => &en::DATA,
            Self::De => &de::DATA,
            Self::Es => &es::DATA,
            Self::Pl => &pl::DATA,
            Self::Fr => &fr::DATA,
            Self::It => &it::DATA,
            Self::PtBr => &pt::DATA,
            Self::Ru => &ru::DATA,
            Self::Tr => &tr::DATA,
        }
    }

    /// The English/localized function-name pairs for this locale.
    pub fn aliases(self) -> &'static [(&'static str, &'static str)] {
        self.data().functions
    }

    /// Separates function arguments and reference unions.
    pub fn list_separator(self) -> char {
        self.data().separators.list
    }
    /// Separates the integer and fractional parts of numeric literals.
    pub fn decimal_separator(self) -> char {
        self.data().separators.decimal
    }
    /// Separates columns inside array constants.
    pub fn array_column_separator(self) -> char {
        self.data().separators.array_column
    }
    /// Separates rows inside array constants.
    pub fn array_row_separator(self) -> char {
        self.data().separators.array_row
    }

    /// Whether a character separates either rows or columns in a localized array constant.
    pub(crate) fn is_array_separator(self, character: char) -> bool {
        character == self.array_column_separator() || character == self.array_row_separator()
    }

    /// Case folding for formula aliases only; workbook names keep their own identity.
    pub fn fold_alias(self, name: &str) -> String {
        (self.data().fold_alias)(name)
    }

    /// Normalizes a function token without erasing locale-specific case distinctions.
    pub fn normalize_function_name(self, name: &str) -> String {
        normalize_function_case(name, self.data().fold_alias)
    }

    /// Preferred local spelling of a built-in; unmapped names keep their canonical spelling.
    pub fn function_name(self, canonical: &str) -> &str {
        self.data().functions.iter().find(|(en, _)| en.eq_ignore_ascii_case(canonical)).map_or(canonical, |(_, local)| *local)
    }

    /// Spells a built-in without capturing a workbook name or another localized built-in.
    pub fn unshadowed_function_name<'a>(self, name: &'a str, bound: impl Fn(&str) -> bool) -> std::borrow::Cow<'a, str> {
        let alias = self.function_name(name);
        if !bound(alias) {
            return alias.into();
        }
        if self.canonical_name(name) != name || bound(name) { format!("_xlfn.{name}").into() } else { name.into() }
    }

    /// Resolves a local alias; unmapped names remain unchanged.
    pub fn canonical_name(self, localized: &str) -> &str {
        let data = self.data();
        if data.functions.is_empty() {
            return localized;
        }
        data.aliases
            .get_or_init(|| data.functions.iter().map(|(en, local)| (self.fold_alias(local), *en)).collect())
            .get(&self.fold_alias(localized))
            .copied()
            .unwrap_or(localized)
    }

    /// Localized error spelling at the editor boundary. Files keep CellError's canonical text.
    pub fn error_name(self, error: CellError) -> &'static str {
        self.data().errors.iter().find(|(value, _)| *value == error).map_or(error.as_str(), |(_, text)| *text)
    }

    /// Both a locale's spelling and the canonical spelling identify the same error value.
    pub fn parse_error(self, text: &str) -> Option<CellError> {
        CellError::parse(text).or_else(|| {
            let folded = self.fold_alias(text);
            self.data().errors.iter().find(|(_, spelling)| self.fold_alias(spelling) == folded).map(|(error, _)| *error)
        })
    }

    /// Finds a localized or canonical error literal at the start of input.
    pub fn error_prefix(self, src: &str) -> Option<(CellError, usize)> {
        let aliases = if self == Self::Pl { pl::ERROR_ALIASES } else { &[] };
        let localized = aliases.iter().chain(self.data().errors).map(|(error, spelling)| (*error, *spelling));
        localized.chain(CellError::ALL.iter().map(|error| (*error, error.as_str()))).find_map(|(error, spelling)| {
            let prefix = crate::lexer::spelling_prefix(src, spelling, self);
            (self.fold_alias(prefix) == self.fold_alias(spelling) || crate::same_name(prefix, spelling)).then_some((error, prefix.chars().count()))
        })
    }

    /// Converts the contents of a localized structured reference to canonical syntax.
    pub fn table_reference(self, body: &str, display: bool) -> String {
        let Some(local) = self.data().table_items.as_ref() else { return body.to_string() };
        let (from, to, from_sep, to_sep) =
            if display { (&TABLE_ITEMS, local, ',', self.list_separator()) } else { (local, &TABLE_ITEMS, self.list_separator(), ',') };
        translate_struct(body, from, to, from_sep, to_sep)
    }
}

const TABLE_ITEMS: [&str; 5] = ["#All", "#Data", "#Headers", "#Totals", "#This Row"];

impl FormulaLocale {
    /// Converts localized structured-reference specifiers to canonical parser input.
    pub(crate) fn canonical_struct_body(self, body: &str) -> std::borrow::Cow<'_, str> {
        match self.data().table_items.as_ref() {
            Some(items) => translate_struct(body, items, &TABLE_ITEMS, self.list_separator(), ',').into(),
            None => body.into(),
        }
    }
}

/// Rewrites specifiers (`#Headers` <-> `#Kopfzeilen`) and the separator between bracketed
/// items, leaving column names and `'` escapes alone.
fn translate_struct(inner: &str, from: &[&'static str; 5], to: &[&'static str; 5], from_sep: char, to_sep: char) -> String {
    let item = |text: &str| -> Option<&'static str> { from.iter().position(|f| crate::same_name(text.trim(), f)).and_then(|i| to.get(i).copied()) };
    // Structured references allow spaces around bracketed items (`Tabla1[ [#Datos]; [Col1] ]`).
    if !inner.trim_start().starts_with('[') {
        return item(inner).map_or_else(|| inner.to_string(), str::to_string);
    }
    let mut out = String::with_capacity(inner.len());
    let mut group = String::new();
    let mut depth = 0usize;
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let target = if depth > 0 { &mut group } else { &mut out };
                target.push(c);
                if let Some(escaped) = chars.next() {
                    target.push(escaped);
                }
            }
            '[' => {
                if depth == 0 {
                    group.clear();
                } else {
                    group.push(c);
                }
                depth += 1;
            }
            ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push('[');
                    out.push_str(item(&group).unwrap_or(&group));
                    out.push(']');
                } else {
                    group.push(c);
                }
            }
            c if depth == 0 && c == from_sep => out.push(to_sep),
            c if depth > 0 => group.push(c),
            c => out.push(c),
        }
    }
    if depth > 0 {
        // Unbalanced input: keep what was read so the parser reports the error.
        out.push('[');
        out.push_str(&group);
    }
    out
}

/// Parses UI input using the selected function table and separators. Existing names and
/// LET/LAMBDA bindings take precedence over aliases. File and API syntax uses [`crate::parse`].
pub fn parse_input(src: &str, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Result<Expr, ParseError> {
    let mut expr = parser::parse_syntax(src, locale)?;
    if locale != FormulaLocale::En {
        normalize(&mut expr, locale, &known_name, &mut Bindings::default(), 0, false)?;
    }
    Ok(expr)
}

/// Prints canonical expressions for editing. Name collisions retain the canonical spelling
/// so displaying then committing a formula never changes a defined-name reference.
pub fn print_input(expr: &Expr, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Result<String, ParseError> {
    // Check before cloning/printing. A flat operator chain such as A1+A2+… nests on its left
    // without nesting in the text: cloning, printing and `normalize` follow that left spine in
    // a loop, so it does not count (Excel accepts 4,096 operands, #916). Other nesting does.
    let mut pending = vec![(expr, 0usize)];
    while let Some((node, depth)) = pending.pop() {
        if depth > parser::MAX_DEPTH {
            return Err(ParseError { msg: "formula is nested too deeply".into(), pos: 0 });
        }
        match node {
            Expr::Unary(_, child) | Expr::Paren(child) => pending.push((child, depth + 1)),
            Expr::Binary(_, left, right) => {
                pending.push((left, depth));
                pending.push((right, depth + 1));
            }
            Expr::Call(_, args) => pending.extend(args.iter().map(|e| (e, depth + 1))),
            Expr::Invoke(callee, args) => {
                pending.push((callee, depth + 1));
                pending.extend(args.iter().map(|e| (e, depth + 1)));
            }
            Expr::Array(rows) => pending.extend(rows.iter().flatten().map(|e| (e, depth + 1))),
            _ => {}
        }
    }
    if locale == FormulaLocale::En {
        return Ok(crate::print(expr));
    }
    let mut expr = expr.clone();
    normalize(&mut expr, locale, &known_name, &mut Bindings::default(), 0, true)?;
    let canonical = crate::print(&expr);
    let tokens = crate::lexer::tokenize(&canonical).map_err(|e| ParseError { msg: e.msg, pos: e.pos })?;
    let mut out = String::new();
    let mut array_depth = 0usize;
    for token in tokens {
        use crate::lexer::Tok;
        let text = canonical.get(token.start..token.end).unwrap_or("");
        match token.tok {
            Tok::LBrace => {
                array_depth += 1;
                out.push_str(text);
            }
            Tok::RBrace => {
                array_depth = array_depth.saturating_sub(1);
                out.push_str(text);
            }
            Tok::Struct(body) => {
                if let Some(items) = locale.data().table_items.as_ref() {
                    out.push('[');
                    out.push_str(&translate_struct(&body, &TABLE_ITEMS, items, ',', locale.list_separator()));
                    out.push(']');
                } else {
                    out.push_str(text);
                }
            }
            Tok::Error(error) => out.push_str(locale.error_name(error)),
            Tok::Semicolon if array_depth > 0 => out.push(locale.array_row_separator()),
            Tok::Number(_) => out.push_str(&text.replace('.', &locale.decimal_separator().to_string())),
            Tok::Comma => out.push(if array_depth > 0 { locale.array_column_separator() } else { locale.list_separator() }),
            _ => out.push_str(text),
        }
    }
    Ok(out)
}

/// Resolves a localized Boolean alias; English literals are handled by the canonical parser.
pub(crate) fn boolean_alias(name: &str, locale: FormulaLocale) -> Option<bool> {
    if locale == FormulaLocale::En {
        return None;
    }
    match locale.canonical_name(name) {
        "TRUE" => Some(true),
        "FALSE" => Some(false),
        _ => None,
    }
}

/// The LET/LAMBDA names in scope, with how many times each is bound, so a lookup is one probe
/// instead of a scan of every binding for each call.
#[derive(Default)]
struct Bindings {
    stack: Vec<String>,
    counts: std::collections::HashMap<String, usize>,
}

impl Bindings {
    fn len(&self) -> usize {
        self.stack.len()
    }

    fn push(&mut self, name: &str) {
        let key = crate::fold_name(name);
        *self.counts.entry(key.clone()).or_default() += 1;
        self.stack.push(key);
    }

    fn truncate(&mut self, len: usize) {
        while self.stack.len() > len {
            let Some(key) = self.stack.pop() else { break };
            if let Some(n) = self.counts.get_mut(&key) {
                *n -= 1;
                if *n == 0 {
                    self.counts.remove(&key);
                }
            }
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.counts.contains_key(&crate::fold_name(name))
    }
}

/// Rewrites aliases between canonical and display forms while preserving workbook and local bindings.
/// Bounds nested expressions and walks flat binary chains iteratively; display selects the direction.
fn normalize(
    expr: &mut Expr,
    locale: FormulaLocale,
    known_name: &impl Fn(&str) -> bool,
    bindings: &mut Bindings,
    depth: usize,
    display: bool,
) -> Result<(), ParseError> {
    if depth > parser::MAX_DEPTH {
        return Err(ParseError { msg: "formula is nested too deeply".into(), pos: 0 });
    }
    let bound = |name: &str, bindings: &Bindings| bindings.contains(name) || known_name(name);
    match expr {
        Expr::Bool(value) if display => {
            let alias = locale.function_name(if *value { "TRUE" } else { "FALSE" });
            if !bound(alias, bindings) {
                *expr = Expr::Name(alias.into());
            }
        }
        Expr::Name(name) if !bound(name, bindings) => {
            if display {
                let alias = locale.unshadowed_function_name(name, |alias| bound(alias, bindings));
                if !matches!(parser::parse(&alias), Ok(Expr::Ref(_))) {
                    *name = alias.into_owned();
                }
            } else if let Some(canonical) = name.strip_prefix("_xlfn.") {
                *name = canonical.to_owned();
            } else if let Some(value) = boolean_alias(name, locale) {
                *expr = Expr::Bool(value);
            } else {
                *name = locale.canonical_name(name).to_owned();
            }
        }
        Expr::Call(name, args) if name == "LET" && args.len() >= 3 && !args.len().is_multiple_of(2) => {
            let saved = bindings.len();
            if let Some((body, pairs)) = args.split_last_mut() {
                for pair in pairs.chunks_mut(2) {
                    if let [declaration, value] = pair {
                        // The new name is not in scope in its own value expression.
                        normalize(value, locale, known_name, bindings, depth + 1, display)?;
                        if let Expr::Name(name) = declaration {
                            bindings.push(name);
                        }
                    }
                }
                normalize(body, locale, known_name, bindings, depth + 1, display)?;
            }
            bindings.truncate(saved);
        }
        Expr::Call(name, args) if name == "LAMBDA" => {
            let saved = bindings.len();
            if let Some((body, params)) = args.split_last_mut() {
                for param in params {
                    if let Expr::Name(name) = param {
                        bindings.push(name);
                    }
                }
                normalize(body, locale, known_name, bindings, depth + 1, display)?;
            }
            bindings.truncate(saved);
        }
        Expr::Call(name, args) => {
            if !display && let Some(explicit) = name.strip_prefix("_xlfn.") {
                *name = explicit.to_owned();
            } else if !bound(name, bindings) {
                *name = if display {
                    locale.unshadowed_function_name(name, |alias| bound(alias, bindings)).into_owned()
                } else {
                    parser::normalize_function_name(locale.canonical_name(name))
                };
            }
            for arg in args {
                normalize(arg, locale, known_name, bindings, depth + 1, display)?;
            }
        }
        Expr::Invoke(callee, args) => {
            normalize(callee, locale, known_name, bindings, depth + 1, display)?;
            for arg in args {
                normalize(arg, locale, known_name, bindings, depth + 1, display)?;
            }
        }
        Expr::Unary(_, child) | Expr::Paren(child) => normalize(child, locale, known_name, bindings, depth + 1, display)?,
        Expr::Binary(..) => {
            // Follow the left spine of a flat chain (A1+A2+…) in a loop: it is not nesting.
            // Each call leaves `bindings` as it found them, so the order does not matter.
            let mut node = expr;
            while let Expr::Binary(_, left, right) = node {
                normalize(right, locale, known_name, bindings, depth + 1, display)?;
                node = left;
            }
            normalize(node, locale, known_name, bindings, depth, display)?;
        }
        Expr::Array(rows) if display => {
            for row in rows {
                for child in row {
                    normalize(child, locale, known_name, bindings, depth + 1, display)?;
                }
            }
        }
        // Array elements have already been parsed as literals. Sheet/structured references
        // contain user-defined labels and must not be translated.
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod case_rule_tests {
    use super::{FormulaLocale, normalize_function_case, parse_input, print_input};

    #[test]
    fn canonical_function_remains_unshadowed_when_both_spellings_are_names() {
        let name = FormulaLocale::De.unshadowed_function_name("SUM", |name| name == "SUMME" || name == "SUM");
        assert_eq!(name, "_xlfn.SUM");
    }

    #[test]
    fn bare_function_names_do_not_become_cell_references() {
        for name in ["FVSCHEDULE", "DB"] {
            let formula = format!("MAP(A1:A2,B1:B2,{name})");
            let canonical = crate::parse(&formula).unwrap();
            let displayed = print_input(&canonical, FormulaLocale::De, |_| false).unwrap();
            assert!(displayed.contains(name), "{displayed}");
            let round_trip = parse_input(&displayed, FormulaLocale::De, |_| false).unwrap();
            assert_eq!(round_trip, canonical);
        }
    }

    /// Verifies token normalization preserves distinctions required by a locale-specific case fold.
    #[test]
    fn locale_case_rules_survive_token_normalization() {
        // A data-only example of a case rule where ASCII upper-casing loses information.
        /// Models dotted-I alias folding to exercise a case distinction lost by ASCII uppercasing.
        fn dotted_i_fold(name: &str) -> String {
            name.chars().flat_map(|c| if c == 'i' { 'İ'.to_uppercase() } else { c.to_uppercase() }).collect()
        }
        assert_eq!(normalize_function_case("indis", dotted_i_fold), "indis");
        assert_eq!(normalize_function_case("sum", dotted_i_fold), "SUM");
        assert_eq!(normalize_function_case("sum", str::to_lowercase), "SUM");
        assert_eq!(normalize_function_case("_xlfn.sum", str::to_lowercase), "SUM");
        assert_eq!(normalize_function_case("_XLUDF.sum", str::to_lowercase), "_xludf.SUM");
        assert_eq!(normalize_function_case("İNDİS", dotted_i_fold), "İNDİS");
    }
}

#[cfg(test)]
mod localized_error_input_tests {
    use super::{FormulaLocale, parse_input};
    use crate::Expr;
    use gridcraft_core::CellError;

    #[test]
    fn localized_errors_use_locale_folding_and_full_unicode_prefixes() {
        for text in ["=#sayı!", "=#SAYI!"] {
            assert_eq!(FormulaLocale::Tr.fold_alias("#sayı!"), FormulaLocale::Tr.fold_alias("#SAYI!"));
            assert_eq!(crate::lexer::spelling_prefix("#sayı!", "#SAYI!", FormulaLocale::Tr), "#sayı!");
            assert_eq!(FormulaLocale::Tr.error_prefix(&text[1..]), Some((CellError::Num, 6)), "{text}");
            assert_eq!(parse_input(text, FormulaLocale::Tr, |_| false).unwrap(), Expr::Error(CellError::Num), "{text}");
        }
        let decomposed = "=#veri\u{307}_aliniyor";
        assert_eq!(parse_input(decomposed, FormulaLocale::Tr, |_| false).unwrap(), Expr::Error(CellError::GettingData), "{decomposed}");
    }
}
