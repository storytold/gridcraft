//! PivotTable calculated-field syntax shared by report evaluation and XLSX cache validation.

use crate::Expr;

/// Longest formula accepted.
pub const MAX_FORMULA_LEN: usize = 8_192;
const PREFIX: &str = "__pcf";

/// The variable name used for a field slot when evaluating the compiled formula.
pub fn placeholder(i: usize) -> String {
    format!("{PREFIX}{i}")
}

/// A parsed formula: field names replaced by placeholder names `__pcf0`, `__pcf1`, … in the
/// order of `refs`.
#[derive(Clone, Debug)]
pub struct Compiled {
    pub body: Expr,
    /// Canonical names of the fields used.
    pub refs: Vec<String>,
}

/// Parses a calculated-field formula. `field` maps a written name to the canonical name of a
/// source or calculated field.
pub fn compile(formula: &str, field: &dyn Fn(&str) -> Option<String>) -> Result<Compiled, String> {
    let text = formula.trim();
    let text = text.strip_prefix('=').unwrap_or(text).trim();
    if text.is_empty() {
        return Err("The formula is empty.".into());
    }
    if text.len() > MAX_FORMULA_LEN {
        return Err("The formula is too long.".into());
    }
    let chars: Vec<char> = text.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let mut out = String::with_capacity(text.len() + 16);
    let mut refs: Vec<String> = Vec::new();
    let slot = |name: String, refs: &mut Vec<String>| -> String {
        let i = refs.iter().position(|r| r.eq_ignore_ascii_case(&name)).unwrap_or_else(|| {
            refs.push(name);
            refs.len() - 1
        });
        placeholder(i)
    };
    let mut i = 0;
    while let Some(c) = at(i) {
        match c {
            '"' => {
                out.push('"');
                i += 1;
                loop {
                    match at(i) {
                        None => return Err("The formula has an unterminated text value.".into()),
                        Some('"') if at(i + 1) == Some('"') => {
                            out.push_str("\"\"");
                            i += 2;
                        }
                        Some('"') => {
                            out.push('"');
                            i += 1;
                            break;
                        }
                        Some(x) => {
                            out.push(x);
                            i += 1;
                        }
                    }
                }
            }
            '\'' => {
                let mut name = String::new();
                i += 1;
                loop {
                    match at(i) {
                        None => return Err("The formula has an unterminated field name.".into()),
                        Some('\'') if at(i + 1) == Some('\'') => {
                            name.push('\'');
                            i += 2;
                        }
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some(x) => {
                            name.push(x);
                            i += 1;
                        }
                    }
                }
                let canon = field(&name).ok_or_else(|| format!("There's no field named '{name}'."))?;
                // A digit immediately after a quoted field must not extend its slot number.
                if at(i).is_some_and(|c| c.is_ascii_digit()) {
                    return Err("The formula contains an error.".into());
                }
                out.push_str(&slot(canon, &mut refs));
            }
            c if c.is_ascii_digit() || (c == '.' && at(i + 1).is_some_and(|d| d.is_ascii_digit())) => {
                while at(i).is_some_and(|d| d.is_ascii_digit() || d == '.') {
                    out.push(at(i).unwrap_or('0'));
                    i += 1;
                }
                if matches!(at(i), Some('e' | 'E')) {
                    let sign = usize::from(matches!(at(i + 1), Some('+' | '-')));
                    if at(i + 1 + sign).is_some_and(|d| d.is_ascii_digit()) {
                        for _ in 0..=sign {
                            out.push(at(i).unwrap_or('0'));
                            i += 1;
                        }
                        while at(i).is_some_and(|d| d.is_ascii_digit()) {
                            out.push(at(i).unwrap_or('0'));
                            i += 1;
                        }
                    }
                }
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while at(i).is_some_and(|d| d.is_alphanumeric() || d == '_' || d == '.') {
                    i += 1;
                }
                let word: String = chars.get(start..i).map(|w| w.iter().collect()).unwrap_or_default();
                // As in the A1 lexer, only an adjacent '(' makes a function call.
                let is_call = at(i) == Some('(');
                match field(&word) {
                    Some(canon) if !is_call => out.push_str(&slot(canon, &mut refs)),
                    // A real field may be named __pcf0. Reject an unknown one here,
                    // before a typed name becomes indistinguishable from a generated slot.
                    None if !is_call && word.get(..PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(PREFIX)) => {
                        return Err(format!("There's no field named '{word}'."));
                    }
                    _ => out.push_str(&word),
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    let body = crate::parse(&out).map_err(|_| "The formula contains an error.".to_string())?;
    let is_slot = |name: &str| {
        name.strip_prefix(PREFIX).and_then(|suffix| suffix.parse::<usize>().ok()).is_some_and(|i| i < refs.len() && name == placeholder(i))
    };
    let mut problem: Option<String> = None;
    body.walk(&mut |e| {
        if problem.is_some() {
            return;
        }
        match e {
            Expr::Name(n) if is_slot(n) => {}
            Expr::Name(n) => problem = Some(format!("There's no field named '{n}'.")),
            Expr::Ref(_) | Expr::Struct(_) => problem = Some("A calculated field can't refer to cells or tables; use field names.".into()),
            // Evaluated once per group and per report, with only the first value kept: Excel does not
            // allow functions that need arrays in a calculated field, and these build one from scalars.
            Expr::Call(f, _) if matches!(f.as_str(), "SEQUENCE" | "RANDARRAY" | "MAKEARRAY" | "EXPAND" | "MUNIT") => {
                problem = Some(format!("A calculated field can't use {f}: it builds an array."))
            }
            _ => {}
        }
    });
    match problem {
        Some(p) => Err(p),
        None => Ok(Compiled { body, refs }),
    }
}
